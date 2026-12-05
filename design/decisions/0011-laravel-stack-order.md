# 11. Laravel stack order across async component mounts

Date: 2026-12-05. Supersedes the splice part of [decision 0008](0008-two-pass-render.md). Linear GIN-4847 part 2.

## Decision

We use shape B′ below, as agreed with the oxblade owner:
- **Two phases:** discovery runs async; then the whole tree renders once, synchronously, with the response's `RenderState`.
- **Budget:** the whole discovery phase shares one dedicated `RenderBudget` with the response's limits, across all levels. The final render uses the response budget, so total work stays at about twice the limits, and a page that fits the limits once never fails only because of the second pass.
- **Tag matching:** a tag that doesn't match between discovery and the final render fails closed with a clear error. A fresh child is never rendered silently.
- **`rendered($html)`:** it gets the discovery HTML, while Livewire passes the final HTML. Hide the difference if that's cheap; otherwise it's a listed known difference.
- **Performance:** component templates render twice on a full page load. That's documented as a performance note.
- **oxblade's part (0.3.2):** a guarantee test that a nested render from a `Direct` prefix handler is byte-identical in stack and once output to the equivalent `@include`, plus one sentence in WP57.

### Interim discovery budget

Until oxblade WP62 provides a sharable request budget, the agreed interim
`discovery_budget = "per_render"` policy replaces the discovery-budget clause
above. Each discovery render gets its own limits. `RecordedView` uses the
engine defaults for its initial render. Oxwire's request caps for mounts,
depth and aggregate output still apply, but discovery engine work can reach
roughly `max_mounts` times the per-render limits, plus the outer views. It is
not bounded to twice the final pass. The final render still shares one
budget and one render state.

Use `oxwire::view(name, data)` for ordinary Blade pages with component tags.
Without a recipe, debug builds report the missing wrapper and release builds
log a warning and keep the original splice without layout-stack sharing.
Replay runs Blade creators and composers twice.

## Problem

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

## Shapes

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

## Recommendation

**B′.** It's the only shape that reproduces Laravel for both stacks *and* `@once` bodies across component
instances, and it adds no engine API, no markers in output and no replay surface. Its cost, a second
synchronous render of each template on the initial page load, is the price of async mounts. It's paid only
on full page loads, not on updates. B is a strict subset with one more engine API and a remaining `@once`
gap. A has the largest surface and the same gap.

**Work if accepted:**
- **oxblade (0.3.2, small):** the guarantee test above, plus a sentence in WP57 that prefix-handler nested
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
