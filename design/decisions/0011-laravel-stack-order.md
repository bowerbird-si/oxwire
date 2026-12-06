# 11. Laravel stack order across async component mounts

Date: 2026-12-05. Supersedes the splice part of [decision 0008](0008-two-pass-render.md). Linear GIN-4847 part 2.

## Decision

**Amended 6 December 2026: components mount inline, in native execution order.** This replaces shape B′ and
the two-pass renderer of [decision 0008](0008-two-pass-render.md) for every path: full pages, ordinary views
with component tags, and updates. There is no fallback.
- The original B′ decision and the analysis of shapes A, B and B′ are kept below as history.
- Linear: GIN-4853.
- Evidence: the native-inline spike (branch `spike/native-inline-mount`, d97234c), which was compared against
  the pinned Livewire 4.4.11 app.

### Why

Every Oxwire layer that kept mounting (async, ahead of the render) separate from rendering (sync) only
approximated native order:
- discovery passes;
- tag matching between passes;
- update restarts;
- nonce placeholders;
- post-order finalisation.

Each review found new edges in them. The #46 review found five high findings, all from that one split.
Livewire mounts a child synchronously when the parent's template reaches the tag. It renders the child,
finishes it, and then resumes the parent. When Oxwire does the same, the evaluation order is native by
construction, without any reconciliation.

The spike showed:
- the same hook order, `@once` claims, keys, child reuse and update stubs as the native app;
- five levels of nested suspending mounts;
- the request's Laravel context (auth, session, config, locale, pooled SQL) with no re-scoping;
- a mount that joins the request's open database transaction on the same Tokio task;
- p95 latency 2–5× better than two-pass at 50 concurrent requests.

### The model

1. **Admission.** A full-page render or an update bundle first takes one permit from the Oxwire render
   semaphore. It awaits the permit asynchronously, before any component code runs: before the first mount on a
   page, and before the first hydrate hook, update or action of an update bundle. So an admission failure means
   nothing ran, and a client retry repeats nothing.
2. **Blocking on the request task.** The render then runs inside `tokio::task::block_in_place` on the request's
   own task. The worker thread stays on that task, so Laravel's task-local context and transaction ownership
   stay valid, and nothing is recaptured or transferred.
3. **Mounting a child inline.** When the template reaches `<oxwire:…>`, the handler:
   1. computes the key from the live frame;
   2. decides reuse against the previous memo, as Livewire's `pre-mount` does;
   3. for a new child, runs the mount lifecycle (`boot`, `mount`, `booted`) through
      `Handle::current().block_on`. A child first reached on an update is newly mounted too: it gets the mount
      lifecycle, not `hydrate`, as in Livewire;
   4. prepares the render as Livewire's `render()` does: checks `skipRender` first and, only if the component
      renders, runs `with()` and then `rendering` (through `block_on`), in Livewire's feature order. If `with()` fails, `rendering` doesn't run. A skipped child runs neither `with()` nor
      `rendered`;
   5. renders the child's template synchronously, nested in the same oxblade render, with the request's shared
      `RenderState`, budget and work allowance;
   6. runs `rendered`, the dehydrate hooks and snapshot signing through `block_on`;
   7. writes the finished markup;
   8. resumes the parent.

   Every `block_on` stage runs under the render's deadline (see below).

   A `block_on` stage never starts another component render. The stages alternate,
   so nesting works at any depth without a second blocking slot. A hook can
   render a separate synchronous Blade view, but that view cannot mount Oxwire
   components or capture Oxwire effects.
4. **Order.** Mount, render, `rendered`, dehydrate, errors and panics happen in Livewire's order:
   - Siblings run one after another. A sibling's mount sees what an earlier sibling's dehydrate wrote.
   - A failing child stops the parent's render before any later sibling mounts.
   - A child with `skip_render` doesn't call `rendered`, as in Livewire.
5. **Keys, markers, once and stacks.** The order is native, so these come out as in Livewire:
   - smart keys and morph markers (oxblade WP66), from live frames;
   - `@once` claims and bodies;
   - stack pushes and prepends, with depth grouping.

   The final keys are the only keys: no pass computes them before the real render.

### Admission and blocking capacity

Each `block_in_place` hands the worker's scheduler core to a replacement worker. Tokio starts that replacement
with `spawn_blocking`, so every render in flight holds one slot of the runtime's blocking pool. Mounts that call
`spawn_blocking` themselves (file I/O, sync drivers) need slots too. In the spike, with no limit, a pool capped
at 8 stalled on 50 concurrent pages, even with timer-only mounts. The admission semaphore is the fix.

- **One permit per top-level render, never per mount.**
  - The permit is taken once, when the request's render starts, and is owned by the request future.
  - Nested inline mounts and child renders within that render reuse it and never acquire again.
  - If any mount took its own permit, every permit could end up held by a parent waiting for a child's permit,
    and the pool would deadlock.
  - A render that reaches the inline dispatcher without a permit is an internal error, failing closed.
- **Sizing comes from the runtime Oxwire knows, never from a declared number.** Tokio doesn't expose
  `max_blocking_threads` at runtime, so admission only trusts a value that was actually set:
  - **Standard launcher.** Laravel for Rust's `Application::run` and serve command build the runtime with
    `Runtime::new()`, so the pool has Tokio's default of 512.
  - **Custom runtimes** must be built with Oxwire's runtime-builder helper. It **sets** `max_blocking_threads`
    on the Tokio builder and records the same value for admission, so the two can't disagree. A runtime built
    any other way is unsupported.
  - `oxwire.render_concurrency` defaults to half of the pool, capped to leave the worker headroom below, so at least half stays free for replacement
    workers and the mounts' own blocking work.
  - Boot fails with a configuration error if `render_concurrency` is 0, or if it leaves fewer than
    `worker_threads + 1` slots free.
- **Blocking jobs count until they exit.** A timed-out render can leave a blocking job running: Tokio can't
  abort a `spawn_blocking` closure. So admission counts outstanding blocking work as reserved capacity until
  the closure returns, not until the render ends:
  - Oxwire's own `spawn_blocking` wrapper, which Oxwire's code and documented hooks use, takes a capacity
    token from the same headroom accounting. The token is released when the closure exits.
  - Admission admits a render only while render permits plus outstanding tokens leave the required headroom.
    While timed-out jobs still occupy headroom, new requests get a 503 at admission.
  - Blocking calls Oxwire can't see (driver-internal `spawn_blocking`) must be bounded: the supported-host
    contract requires statement and connect timeouts on database and other drivers.
- **Hosts that can't reserve capacity are unsupported.** Admission can only reserve capacity Oxwire owns. A
  host that runs requests from inside `spawn_blocking`, or shares the blocking pool with unrelated long-running
  jobs, can exhaust the pool outside admission's view, so the docs list it as unsupported, with that reason.
- **Queueing.** A request waiting for a permit is an ordinary pending future: it holds no thread, and it can be
  cancelled. The permit wait is bounded by `oxwire.admission_timeout`. When the timeout passes, the request
  fails with a 503, and no component code has run.

### Runtime requirements

- **A multi-thread Tokio runtime is required.** `block_in_place` panics on a current-thread runtime. So the
  first render checks `Handle::current().runtime_flavor()`. On a current-thread runtime, it fails with a
  configuration error that names the cause and the fix. It doesn't panic, and it never falls back to another
  model.
- **The standard path qualifies:**
  - Laravel for Rust's standard launcher (`Application::run` and the serve command) builds a multi-thread
    runtime;
  - Axum spawns each connection as an ordinary `Send` task.
- **Unsupported: `LocalSet` hosts.** A host that serves requests from a `LocalSet` or another `!Send`
  executor is unsupported. Tokio forbids `block_in_place` there, and Tokio offers no reliable public check
  for it, so Oxwire can't detect it. On a multi-thread runtime, a render under a `LocalSet` passes the flavour
  check and **may panic** inside Tokio. The docs and the parity table say exactly this.
- **Tests:**
  - `#[tokio::test]` and `#[laravel::test]` build runtimes Oxwire doesn't support: current-thread by default,
    and even with `flavor = "multi_thread"`, a runtime admission didn't size. Laravel's test macro has no
    option to change that.
  - Tests use a plain `#[test]` with Oxwire's test runtime helper (`oxwire::test::run`). The helper builds the runtime
    through the runtime-builder helper and runs each render on a spawned request task, as the server does.
    Its docs show that pattern.
  - A test that renders on a current-thread runtime gets the configuration error, not a silent different
    model.

### Cancellation, panics and deadlines

- **Deadline.** Every admitted render has a deadline, `oxwire.render_timeout` from admission.
  - Every async wait inside the render is wrapped in a timeout derived from that deadline. That covers each
    inline `block_on` stage, and so everything a mount or hook awaits, including DB pool acquisition.
  - The dispatcher checks the deadline between stages and again when the synchronous render returns.
  - On expiry the render fails with a 504 and its permit is released. A render never returns success after
    its deadline.
  - **Streamed updates:** the 504 applies only before the response is committed. Once a streamed update has
    committed its 200 and sent frames, deadline expiry ends the stream with a clean EOF and no final update,
    per the existing stream contract.
  - Synchronous Blade work can't be interrupted. The Blade budget, its opt-in
    work allowance and Oxwire's request caps (`max_mounts`, depth, aggregate
    output) bound it.
  - **Hooks must yield.** The deadline acts only at await points and between stages. A hook that blocks
    synchronously inside its poll (a sync driver call, `std::thread::sleep`, a busy loop) holds the thread and
    the permit until it returns. The 504 comes at the next deadline check. Synchronous blocking inside hooks is
    documented as unsupported, next to the other unsupported patterns. Blocking work goes through Oxwire's
    `spawn_blocking` wrapper.
  - The deadline also breaks wait cycles. A mount awaiting a DB connection held by a request still queued for
    admission fails at the deadline and frees the permit, and the queued request proceeds.
- **Client disconnect.** A request future can only be dropped between polls. A render that has entered
  `block_in_place` is inside one poll, so it keeps running until it finishes or its deadline expires. Then the
  request future yields and the server drops it. No mount future is abandoned half-polled, and the response is
  discarded. The permit is an RAII guard owned by the request future, so it's released on drop. A dependency
  that never resolves can't hold the permit past the deadline.
  For updates holding island pins, a disconnect also ends a pending inline async stage so the pins
  can drop before the deadline. Synchronous Blade code still runs to the next stage or completion.
- **Disconnect before admission.** A request dropped while waiting for a permit never acquires one.
- **Panics.** A panic in a mount, hook or template unwinds through `block_in_place`. The permit guard drops
  during the unwind. The server's existing panic handling turns it into a 500, and the next request is served.

### Native-observable work

- **Runs once per component:**
  - `mount`, and `with()` with the view data (only when the component renders);
  - computed properties, memoised per instance;
  - `rendered` and the dehydrate hooks;
  - snapshot signing.
- **Runs once per view render, as in Laravel:** Blade view creators and composers, and side effects inside
  template expressions.
- **Mounts:** an unrendered branch mounts nothing, and a discarded section's children mount exactly when
  native's do.
- **Concurrency:** sibling mounts within a page run one after another, as in Livewire.

### The `rendered` argument

`rendered($view, $html)` receives exactly what Livewire 4.4.11 passes: the **original** rendered view markup,
taken after `wire:id` and `wire:name` are inserted and before any render finisher changes it. A finisher
that decorates the HTML through `$replaceHtml` (for example `wire:ref`) changes what the render returns, not
what `rendered` receives. Oxwire reproduces both values. Its root element:
- **has** `wire:id` and `wire:name`;
- **doesn't have** `wire:snapshot`, `wire:effects` or the mount-added `wire:key`. Livewire adds those after
  dehydration and in the mount finisher.

Nested children inside it are complete, with their own snapshot, effects and key. They finished before the
parent's render returned. Reused children appear as their empty stubs, carrying `wire:id`, `wire:name` and
`wire:key`.

The differential harness records the `rendered` argument for each component on the initial render and on
updates. It compares it byte for byte with the native app, with generated IDs and snapshot encoding normalised.
A `wire:ref` fixture asserts both values: the undecorated argument to `rendered` and the decorated render
output.

### Request-wide Blade budget

Admission creates one Oxblade 0.3.3 `SharedBudget` for the page or update
bundle. Each synchronous root borrows from that allowance through its
`RequestContext`. Inline descendants inherit the local handle, including its
active view depth and `RenderState`. Separate update roots share the allowance
but keep separate depth, stacks and once keys.

A hook or action renders a separate HTML view with `oxwire::render_hook_view`,
which borrows from the same allowance. Laravel's ordinary `View::render` has no
budget handoff, and Oxblade 0.3.3 inherits only active evaluation work for an
implicit nested call. The explicit helper also covers hooks that run before
any Blade renderer is active.

`oxwire.work_limit` is opt-in. The suggested value is
`oxblade::engine::RECOMMENDED_WORK_LIMIT`. Blade budget exhaustion uses
Oxwire's render-limit status (413), distinct from the deadline (504).

### Sections across components

In Livewire, a section that a child's view captures is visible to a later `@yield` in the parent or layout,
because all views share one view factory. Oxblade 0.3.3's `RenderState` shares stacks and once keys, but not
sections ([oxblade #86](https://github.com/bowerbird-si/oxblade/issues/86)). Until #86 ships in oxblade 0.3.5:
- this is a listed difference in the parity doc;
- Oxwire makes no cross-component section promise.

When #86 ships, Oxwire attaches the shared section store to the request's `RenderState`. The spike's
discarded-section case becomes a conformance test.

### Superseded

The following are removed, together with their caps and parity notes:
- the 0008 placeholder splice;
- B′ discovery and the prepared-component tree;
- site-and-occurrence tag matching;
- the interim discovery budget (`discovery_budget = "per_render"`);
- update restarts;
- nonce placeholders for signed attributes;
- post-order finalisation;
- `RecordedView` replay for component pages.

`oxwire::view(name, data)` stays as the entry point for ordinary Blade pages with component tags. It
defers the view to the inline dispatcher before the first render, and keeps Laravel's response status,
headers, fragments and view-test metadata.

### Verification

- **The differential harness** lives in Oxwire and compares against native Livewire 4.4.11 for initial renders
  and updates:
  - the ordered mount-entry sequence, duplicates included;
  - hook order;
  - markers and keys;
  - memo contents and child reuse;
  - the `rendered` argument.

  Its seeds:
  - WP66's named fixtures;
  - the spike's discarded-section, `@once` gate and skip-render cases, with the skip fixture asserting that
    the `with()` counter stays 0, and a throwing `with()` that leaves the `rendering` counter at 0;
  - a reused child followed by a newly rendered one;
  - a new child whose own `wire:key` shifts a later sibling;
  - a first-child mount failure that stops later siblings;
  - a dehydrate write read by a later sibling's mount.
- **Admission tests:**
  - N concurrent pages, each with three nested levels: the permits in use never exceed the cap, and every page
    completes with no stall.
  - **Acceptance criterion:** the spike's cap-8 stall (`max_blocking_threads = 8` set through
    the runtime-builder helper, 50 concurrent pages, timer mounts) completes under admission. Run the
    `cap8_acceptance_fifty_three_level_timer_pages` regression under an external watchdog.
  - A mount awaiting `spawn_blocking` at the minimum allowed headroom completes.
  - Repeated render timeouts while long blocking calls (through Oxwire's wrapper) keep running never exhaust
    the headroom. New requests get a 503 until the jobs exit and capacity returns, then succeed.
  - A boot with too little headroom fails with the configuration error.
  - An update rejected by admission (503) leaves an action counter untouched, and nothing ran.
- **Runtime tests:**
  - a current-thread runtime gets the configuration error, not a panic;
  - the real-server test serves the Oxwire router through Axum over TCP;
  - a mount joins the middleware's open transaction.
- **Cancellation tests:**
  - a client disconnects while a render is blocked: the render completes, the permit count returns to its
    starting value, and the next request is served;
  - a client disconnects while a mount awaits a dependency with no timeout of its own: the permit is released
    at the deadline;
  - a mount awaits a DB connection held by a request queued for admission: it fails with a 504 at the
    deadline, the queued request completes, and nothing stalls;
  - a render whose synchronous part runs past the deadline returns a 504, not success;
  - a streamed update whose deadline expires before it commits returns a 504; one that expires after
    committing 200 ends with a clean EOF and no final update;
  - a request is dropped while waiting for admission: no permit is consumed;
  - a mount panics: the response is a 500, the permit is released, and the next request is served.

### Follow-ups

- **Test runtime flavour.** Laravel for Rust (`laravel/rust-framework`) isn't one of our packages. A generic
  upstream request for a runtime flavour option on `#[laravel::test]` goes through the OSS orchestrator.
- **Release-build measurements.** Measure with realistic DB, auth and session mixes before 0.1.0, and record
  the default `render_concurrency` guidance in the docs.

## History: the original B′ decision

The rest of this record is the 5 December analysis and decision, superseded by the amendment above.

### Problem

Laravel's view factory shares stacks and `@once` keys across every view in a request, in **evaluation
order**. In a Livewire page, `<livewire:x>` mounts and renders synchronously when the parent reaches the tag.
A page section is evaluated before its layout's `@stack` runs, so the stack sees every push from components
evaluated before it, wherever their markup ends up.

Oxwire can't mount inside a render, because `mount` and `with` are async and oxblade renders synchronously.
It renders in two passes (Oxwire decision 0008): the `<oxwire:…>` handler records the tag and writes a nonce
placeholder; after the render, children mount concurrently and are spliced in. By then the layout's `@stack`
has already run, and WP57 deliberately doesn't backfill. Filling stacks after the fact is wrong too: it would
include pushes from components evaluated *after* the `@stack`.

What has to be reproduced, from Laravel:

1. **Stack contents:** a stack yields the pushes and prepends evaluated before it, grouped by view depth as
   oxblade's `stacks.rs` already does (Laravel's `renderCount` keys).
2. **`@once` across components:** when two component instances render the same `@once` body, the second is
   skipped in *its own HTML*, not only in stacks. The same applies to `@pushOnce` and explicit once keys.
3. **No change without opt-in,** and plain text stays separate from HTML (the WP57 trust rules).

Point 2 matters for choosing a shape: any design that renders children independently and fixes their HTML
before seeing the shared once state gets it wrong.

### Shapes

### A. Deferred yields (position-tagged contributions, resolved markers)

`RenderState::reserve_position()` at each placeholder; position-tagged child contributions; `@stack` emits a
per-handle-nonce marker; `resolve_stacks(html)` fills each marker with the contributions evaluated before it.

- **Engine surface:** large.
  - a position allocator;
  - tagged contributions;
  - unforgeable markers, never valid in plain text;
  - a mandatory-resolution output type (`Unresolved` → `Html` only via `resolve`), so a stray marker can't
    reach the client;
  - bounded and charged markers and tags;
  - resolve-once handles;
  - fragment and region composition.
- **Fidelity:** point 1 yes. Point 2 **no**: child HTML is rendered concurrently, so each instance renders its
  own `@once` body. Fixing that means also deferring `@once` bodies as markers in child HTML, which makes A
  larger still.
- **Cost:** one render per template.

### B. Render the page twice and replay child contributions (owner's sketch)

- **Pass 1:** render the page with placeholders and mount children async, each child rendering with its own
  fresh `RenderState`.
- **Pass 2:** re-render the page; at each placeholder, replay that child's recorded contributions into the
  shared state through the #41 stacks API, then emit the child's HTML.

- **Engine surface:** a read-only, ordered export of a `RenderState`'s contributions, plus a replay that
  keeps depth grouping. Replaying through `cx.stacks().push` at the handler's depth would put a child's pushes
  in the parent's depth group. Laravel keys them under the child's own `renderCount`, so for example a parent
  push written *after* the tag still yields *before* the child's push. So the replay has to open fresh depth
  groups as if the child view were rendering there. It's small, but it's real API.
- **Fidelity:** point 1 yes, with grouping-aware replay. Point 2 **no**, for the same reason as A: child HTML
  is fixed in pass 1 with fresh state. Once claims can be replayed for stacks, but a duplicated `@once` body in
  a child's own HTML stays.
- **Cost:** the page renders twice; each child renders once.

### B′. Discover, then render the whole tree once with shared state (recommended)

This is B taken one level further: re-render the children too, inline, in the final pass. Rendering is
synchronous, and only mounting and data loading are async, so once every component in the tree is mounted
and its view data prepared, the whole tree can render synchronously in a single shared `RenderState`. That's
exactly what Laravel does.

1. **Discovery (async, per level, as today):** render the page with a throwaway `RenderState`. The handler
   records tags and writes placeholders. Mount the recorded children concurrently (bounded): `mount`, then
   `with` (`view_data`). Render each child with a throwaway state to discover its children. Recurse. Run the
   async `rendered` hook here. The result is a tree of **prepared components**: template, owned view data,
   memo and effects. Discovery output and discovery stack effects are discarded.
2. **Final render (sync, once):** render the page with the response's shared `RenderState` (WP57). When the
   `<oxwire:…>` handler reaches a tag, it looks up the prepared child, renders the child's template inline as
   a nested render with the same request (WP57: same state, nested depth), wraps it with the root attributes
   (`mount_html`, `wire:key`) and writes it.
   - Grandchildren resolve the same way inside that nested render.
   - Stacks, prepends, depth grouping and `@once`, both bodies and pushes, then follow Laravel's evaluation
     order by construction.

- **Engine surface: none new.** It needs:
  - nested renders from a `Direct` prefix handler that share the request's `RenderState` and nest at view
    depth (WP57 already says so);
  - `site()` (#61) for tag identity.

  oxblade should add one **guarantee test**: a component rendered by a nested render from a prefix handler
  produces exactly the same stack and once output as the equivalent `@include` would, including
  parent-push-after-tag grouping.
- **Fidelity:** points 1–3 all yes, including `@once` bodies across instances. Plain text stays separate,
  because the final render is one HTML render. Lazy and deferred children render their placeholder only, so,
  as in Livewire, their pushes don't reach the layout on the initial render.
- **Matching tags between discovery and final render:** key each tag by `(site().key(), occurrence index of
  that site within the parent render, component name)`.
  - A missing match or a name mismatch is a render error, failing closed. A template whose tag structure
    depends on non-deterministic values fails loudly instead of mounting twice.
  - The final render's evaluated props are ignored: the child is already mounted with the discovery props,
    as Livewire mounts once. Logged in debug builds if they differ.
- **Costs and trade-offs:**
  - **Double rendering:** every component template renders twice on the initial page render. Mount, `with`
    and hooks run once. The render budget is charged for both. Discovery could use its own `RenderBudget` with
    the same limits, so a page near its limit doesn't fail only because of the double render; the owner
    decides.
  - **Updates are unaffected:** an update re-renders one component with child stubs and no layout, which
    matches Livewire. Livewire 4.4.11 doesn't send layout stack captures on updates; `@assets` and `@script`
    have their own delivery paths.
  - **`rendered($html)`** receives the HTML from the discovery render. That differs from the final HTML only
    where shared once state or a stack *inside the component* changes its own output. Document it.
  - **Determinism:** templates must evaluate to the same tag structure twice. Blade has no I/O, so only
    explicitly non-deterministic helpers could break that, and they fail closed.
  - **`@script` and `@assets`:** the existing anchors keep working. The final render emits them in document
    order, so the current anchor splice can become a plain in-order emit later.

### Recommendation

**B′.** It's the only shape that reproduces Laravel for both stacks *and* `@once` bodies across component
instances, and it adds no engine API, no markers in output and no replay surface. Its cost, a second
synchronous render of each template on the initial page load, is the price of async mounts. It's paid only
on full page loads, not on updates. B is a strict subset with one more engine API and a remaining `@once`
gap. A has the largest surface and the same gap.

**Work if accepted:**
- **oxblade (0.3.3, small):** the guarantee test above, plus a sentence in WP57 that prefix-handler nested
  renders are the supported way to compose components with shared state.
- **Oxwire (GIN-4847 part 2):**
  - split `mount` into prepare and final render;
  - match tags by site and occurrence;
  - a single final render with one `RenderState` per page response;
  - remove the pending notes;
  - tests: child push to the layout, prepend order, `@once` body across two instances, nested children, a
    push after the `@stack` not seen, a parent push after the tag grouped as in Laravel, a non-deterministic
    tag structure failing closed;
  - a conformance case against the pinned Livewire app;
  - a new decision (now 0011) superseding the splice part of 0008.
