# Livewire 4 parity matrix

See the [Livewire 4.4.11 source audit](parity-gaps.md) for individual features, configuration defaults and remaining work.

**Covered** means that both backends match the PHP oracle in Chromium with both
pinned bundles. Server-side tests cover invariants the browser can't observe.
The counter view spells its morph markers explicitly until oxblade has a
compile hook. Oversized bodies return 413 in Oxwire and 500 in the oracle, a
difference in HTTP status but not in the client's reaction.

| Area | Livewire feature | Oxwire spelling | Case IDs | Status |
| --- | --- | --- | --- | --- |
| Counter | Typed scalar state, `wire:model.live`, `wire:click`, and a conditional morph | `#[oxwire::component]`, `#[oxwire::actions]` | `counter` | Covered |
| Components | Class components; single- and multi-file components, with component-local `<script>` and `<style>` served as modules (`scriptModule`, `styleModule`, `globalStyleModule`); `render()`/inline templates, `with()`; placeholders; dynamic and recursive components; registration, namespaces and locations; `oxwire:make`, `oxwire:form`, `oxwire:layout`, `oxwire:stubs`, `oxwire:convert` console commands | Async `with()`, compiled modules, scoped and global CSS, and module preloading | `lifecycle`, `modules` | Partial (view-first discovery, dynamic views and generator options are incomplete) |
| Properties | Public state and all value kinds (scalars, enums, dates, collections, nested structs, forms, `Wireable`-style custom types via a `Synth`-like trait); nested paths and bracket notation; `__rm__`; type coercions; `fill`, `reset`, `reset_except`, `pull`, `only`, `except`, `all` | `Wire`, `Properties` | `counter`, `cart` | Partial |
| Attributes | `#[Locked]`, `#[Computed]` (lazy, `persist`, `cache`, `unset`), `#[Url]` (`as`, `history`, `keep`, `except`, nullable), `#[Session]`, `#[Reactive]`, `#[Modelable]`, `#[Validate]`, `#[Renderless]`, `#[Async]`, `#[Js]`, `#[Json]`, `#[Isolate]`, `#[Lazy]`, `#[Defer]`, `#[Title]`, `#[Layout]`, `#[On]`, `#[Authorize]`, `#[Transition]` | `#[renderless]`, `#[async_action]`, `#[js]`, `#[json]`, `#[isolate]`, `#[title]`, `#[layout]`, `#[on]`, `#[authorize]`, `#[transition]` plus property attributes | `counter`, `preferences`, `cart`, `events`, `action-effects`, `page-context` | Partial (computed cache tags are rejected until the framework supports them) |
| Actions | Positional and named params, injection, return values, magic actions (`$refresh`, `$set`, `$toggle`, `$commit`, `$sync`, `$parent`, `$dispatch*`), `skip_render`, `$this->js()`, exceptions hook, lifecycle names blocked | `#[actions]`, `#[inject]`, `cx.skip_render()`, `cx.js()`, `Hooks::exception` | `lifecycle`, `action-effects` | Partial (JSON calls preserve explicit HTTP statuses in call-local metadata) |
| Lifecycle | `boot`, `booted`, `mount`, `hydrate`, `hydrate<Prop>`, `updating`, `updated` (and per-path), `rendering`, `rendered`, `dehydrate`, `dehydrate<Prop>`, `exception`; trait-style hooks as composable `Hooks` impls; custom attributes as Oxwire `Feature`s | `Hooks`, `Feature`, `#[hydrate]`, `#[dehydrate]`, `#[updating]`, `#[updated]` | `lifecycle` | Partial (core hooks and the pre-finisher `rendered` argument are compared against PHP; some trait hook behavior still differs) |
| Validation | Rules on fields and forms, `validate`, `validate_only`, live validation, messages, attribute names, `add_error`, `reset_validation`, error bag in views and `$wire.$errors`; form objects | `Rules`, `cx.validate`, `cx.validate_only`, `live`, `validate_on_update` | `checkout` | Partial (checkout flow covered, dynamic rules and full form/error-bag APIs incomplete) |
| Events | `dispatch` with `to`, `self`, `ref`, `el`; `#[On]` with dynamic names; `getListeners`; Echo channel names (`echo:`, `echo-private:`, `echo-presence:`); `@event` on child tags | `cx.dispatch()`, `#[on]`, `@event` on component tags | `events` | Partial (dynamic listener lists beyond attribute patterns and lazy hydrate remain pending) |
| Nesting | Props, keys, stubs, reactive props and `skip`, modelable, slots, attribute forwarding, `wire:ref`, parent access | Inline child mounts, authenticated stubs, parent-first bundle updates, `#[reactive]`, `#[modelable]`, parent-owned slots, forwarded scalar attributes and dynamic tags | `nesting`, `reactivity`, `modelable`, `slots`, `events` | Partial (listed flows have browser cases; smart keys, slot APIs and attribute bags remain incomplete) |
| Layout stacks | Child `@push` / `@prepend` into layout `@stack`, with shared `@once` keys | Native Blade directives on initial pages, with `oxwire::view()` for ordinary Blade routes | `layout-stacks` | Covered. Updates do not replay outer stacks. |
| Loading | `lazy`, `lazy="on-load"`, `defer`, `.bundle`, isolation, page-route `lazy()`/`defer()`, placeholders; islands with `lazy`, `defer`, `always`, `skip`, `with`, append/prepend, nested islands, island polling | Authenticated lazy and deferred resumes, tag and page defaults, isolated or bundled loads, placeholders and listener effects | `lazy`, `lazy-bundle`, `action-effects`, `islands-inline` | Covered on the mounting worker. See [island differences](#island-differences). |
| Pages | Full-page components on routes, layouts and titles, layout slots, route model binding into `mount`, `redirect` to a component | `page::<T>()`, `#[layout]`, `#[title]`, layout slots, `#[route_model]`, `cx.redirect_page()` | `page-context` | Partial (page redirects also exercised server-side) |
| Navigation | `wire:navigate`, `@persist`, `data-navigate-once`/`-track`, `redirectUsingNavigate`, progress bar settings | `cx.redirect().navigate()` | `action-effects` | Partial |
| Data | Models and model collections as fields (key only, `$wire` sees `null`), `WireModel` for custom stores; legacy model binding (opt-in, as Livewire's `legacy_model_binding`) | `Model<T>`, `Models<T>`, batched identity maps, `WireModel` and opt-in `LegacyModel<T, Policy>` | `model`, `legacy` | Partial (identity and legacy model cases cover a subset of model and collection synthesis) |
| Pagination | Length-aware, simple and cursor; several paginators; `#[Url]` page; Tailwind and Bootstrap views; `WithoutUrlPagination` equivalent; page hooks | `Paginators`, framework query results with the original path, page hooks, Livewire action links and optional URL history | `pagination`, `pagination-local` | Done (qualified scalar cursor keys tested in both directions) |
| Files | Uploads (single, multiple, local and S3 direct), previews, removal, cancellation events, rules, cleanup; downloads (including streamed downloads) | `#[upload]`, `TemporaryUpload`, signed previews, and capped `Download` | `uploads`, `uploads-s3`, `action-effects`, `streaming` | Done with documented storage, preview, cleanup and download differences |
| Streaming | `stream()` to `wire:stream` targets by name, element and ref; `replace`; island streams | `cx.stream`, `StreamTarget`, and ASCII-only JSON frames | `streaming`, `islands-inline` | Covered. See [island differences](#island-differences). |
| Blade effects | `@script` and `@assets` on mount and update | `@script` and `@assets` | [`blade-effects`](../conformance/cases/blade-effects.json) | Partial (capture and delivery covered for fixture blocks; replay evaluation and capture edges remain) |
| Assets | `@oxwireStyles`, `@oxwireScripts`, `@oxwireScriptConfig`, auto-injection, `@this`, `@entangle`, `@teleport`, CSP build and nonces, `data-no-progress-bar` | Oxwire asset directives and auto-injection | — | Partial |
| Request context | Persistent middleware and `persistent_middleware([..])`, custom update route and middleware, locale in the memo, back-button cache headers, release tokens, payload limits with Livewire's defaults (1 MB, 200 components, 50 calls, depth 10) | `PersistentMiddleware`, replaceable allowlist, `update_uri`, `update_middleware`, signed locale and release, cache headers, `Limits` | `counter`, `page-context`, `lifecycle` | Partial (see [decision 0012](decisions/0012-http-and-limit-differences.md)) |
| Testing | `oxwire::test` with every `Livewire::test` helper and assertion listed in 2.9 (property, snapshot, render, see/dont-see, dispatched, errors, redirects, JS, downloads, returns, status) and `acting_as`, `with_query_params`, `with_cookies`, `with_headers`, `without_lazy_loading` | Feature-gated in-process test browser, component assertions and HTTP status checks | `test::tests` | Partial (all mounts eager, no specialized framework response assertions) |
| Configuration | Every `config/livewire.php` key with a meaning on the server side, under `oxwire.*`, with the same defaults | See [configuration audit](parity-gaps.md#configuration) | — | Partial (typed defaults exist; discovery, compiler, console and other controls differ) |

### Laravel HTTP response assertions

Component assertions and the common HTTP status checks are implemented. The following
specialized Laravel `TestResponse` assertions are not forwarded by the prepared-router
test client. Use Oxwire's `assert_redirect(destination)` in place of
Laravel's `assert_redirect_to(destination)`.

| Area | Laravel assertions | Status |
| --- | --- | --- |
| Headers and cookies | `assert_header`, `assert_header_missing`, `assert_header_present`, `assert_header_contains`, `assert_cookie`, `assert_cookie_expired`, `assert_cookie_present`, `assert_cookie_missing` | planned |
| HTTP redirects and downloads | `assert_redirect_back`, `assert_redirect_back_with_errors`, `assert_redirect_back_without_errors`, `assert_redirect_to_signed_route`, `assert_download` | planned |
| JSON | `assert_json`, `assert_exact_json`, `assert_similar_json`, `assert_json_count`, `assert_json_count_at`, `assert_json_path`, `assert_json_path_where`, `assert_json_missing_path`, `assert_json_fragment`, `assert_json_missing`, `assert_json_structure`, `assert_exact_json_structure`, `assert_json_matches` | planned |
| Views and body | `assert_view_is`, `assert_view_has`, `assert_view_present`, `assert_view_where`, `assert_view_missing`, `assert_fragment_is`, `assert_head`, `assert_inertia`, `assert_see_in_order`, `assert_body_failed` | planned |
| HTTP validation and session | `assert_invalid`, `assert_invalid_in`, `assert_invalid_messages`, `assert_valid`, `assert_session_has`, `assert_session_missing`, `assert_session_present`, `assert_session_where`, `assert_session_has_input`, `assert_session_missing_input` | planned |
| Auth and error reporting | `assert_authenticated`, `assert_guest`, `assert_authenticated_as`, `assert_error`, `assert_error_where`, `assert_reported`, `assert_not_reported`, `assert_nothing_reported` | planned |

## Upstream behaviours matched on purpose

| Behaviour | Upstream | Oxwire |
| --- | --- | --- |
| A child tag with both `wire:ref` and `wire:model` renders its root without the generated `wire:model` and `x-modelable` attributes, although the snapshot still records the binding | [livewire/livewire#10937](https://github.com/livewire/livewire/issues/10937) | Matched for parity. A re-pin to a Livewire release that fixes it changes this row. |

## Accepted differences

Each difference here is deliberate. Component guards and snapshot binding are off unless the app opts in. Rows are reviewed again at every re-pin.

| Area | Livewire 4.4.11 | Oxwire | Why |
| --- | --- | --- | --- |
| Oversized update body | HTTP 500 | HTTP 413, with bounded reads | The client shows the error dialog on both. The negative case preserves the original codes. |
| Component guards | No equivalent | Opt-in preflight on mount and update | Rust integration tests assert the denial status and ordering versus persistent middleware, model loads and hooks. |
| Snapshot binding | No session or principal binding | `off` preserves parity, `session` and `strict` can expire a snapshot with 419 | Rust integration tests exercise the opt-in modes. Browser conformance runs with `off`. |
| Upload rules, disk and directory | PHP rules, environment disk override and `livewire-tmp` prefix | Typed replacement rules, explicit config and `oxwire-tmp` prefix | Ingress still requires real files. Explicit Rust field rules and direct staging verification are additive. |
| Temporary upload cleanup | Sweep the entire temporary prefix before finishing each local upload | Sweep only managed entries after a successful local finish, once a minute per instance, plus console cleanup | Avoid repeated scans and keep unrelated files. Both use a one-day local cutoff and S3 lifecycle rules. |
| Temporary preview URLs | Disk temporary URL for S3, GCS or a custom adapter. Local fallback is a relative signed preview. | Signed session-bound preview gateway. A trusted app hook can redirect to a provider URL after validation. | Laravel for Rust 0.2 has no GCS disk or per-URL Content-Disposition override. Active types stay on the gateway with attachment, sandbox and no-sniff headers. |
| Direct S3 multiple files | HTTP 500 | HTTP 422 | Neither creates a signed PUT for the request. The direct-upload wire case checks rejection. |
| Inline downloads | Recognizes file and streamed response implementations automatically, with no Livewire byte limit | Explicit bounded `Download`, including `from_response`, with 413 over the byte limit | Never expose a partial download effect or suppress a producer error. |
| Stream response boundaries | HTTP status can only change before streaming. Afterward exception content can follow already-delivered frames. No Livewire frame budget. | Same status boundary and frames, but late errors end the body cleanly without a final update. Over-budget first frame is 413 and an over-budget later frame is not sent. | The pinned reader needs clean EOF to handle failure and finish the request, and receives no diagnostic page from a committed Oxwire stream. |
| Pagination view selection | `links()` uses the component override or Livewire theme | Pass `oxwirePaginationView()` or an explicit app view to `links()` | No process-wide or framework paginator view override. Both ship publishable Tailwind and Bootstrap views. |
| Cursor type encoding | PHP primitive values | Matching scalar keys and directions, including qualified columns. Some non-JSON native Rust types use tagged values. | Preserve Laravel for Rust's typed SQL binding. |
| Sections captured in a child component's view | Visible to later `@yield`s in the parent and layout (one view factory) | Not visible | Oxblade 0.3.3 shares stacks and once keys, not sections. Planned for oxblade 0.3.5; see [oxblade #86](https://github.com/bowerbird-si/oxblade/issues/86) and decision 0011. |
| Runtime | PHP, one request per worker | Requires a multi-thread Tokio runtime from the standard launcher or Oxwire's runtime-builder helper. A current-thread runtime gets a configuration error. `LocalSet` hosts are unsupported and may panic, because they can't be detected. Tests use a plain `#[test]` with `oxwire::test::run`, which builds a supported runtime. Hooks must not block synchronously. | Inline mounts block the request task with `block_in_place`. See decision 0011. |
| Middleware around page rendering | View rendering occurs in the route pipeline | Deferred component pages render in web-group middleware after route-level middleware has returned | Put transaction, tenant, locale and response-cache middleware that needs the rendered page in the web group before the renderer. |
| Component tags and effects in a view rendered by a lifecycle hook | Native mounts a tag inline | Oxwire returns a descriptive render error for tags and effects in a synchronous hook view | Avoid reentering the asynchronous lifecycle from a blocking stage or capturing effects for the wrong component. |
| Output, iteration, expansion and work limits across component renders | No equivalent Blade budget shared across the response | One fresh Blade allowance per admitted page or update bundle. Layouts, inline descendants and views rendered with `oxwire::render_hook_view` charge it. Iteration and expansion each default to 100,000 per request and are configurable. Work is unlimited unless `oxwire.work_limit` is set. | Exhaustion returns 413 before commitment, or ends a committed stream without a final update. The deadline is distinct. |
| Concurrent full-page and update renders | Bounded by PHP workers | Bounded by `oxwire.render_concurrency` admission permits, one per top-level render. Waiting requests get a 503 after `oxwire.admission_timeout`, before any component code runs. Admitted renders get a 504 at `oxwire.render_timeout`. A streamed update that has already committed 200 ends with a clean EOF and no final update instead. | Each render in flight holds one Tokio blocking slot. See decision 0011. |
| Session writes during a streamed update on the cookie session driver | Lost: the session cookie can't be sent after the stream starts | Lost, for the same reason | Not a difference: both stacks behave the same. Other session drivers keep the writes. It's listed here so nobody mistakes it for a bug. |

### Hydration boundary differences

Oxwire enforces an internal edit-depth ceiling even when the configurable
path limit is disabled. Synthesized ancestors and incoming subtrees share
that ceiling. Unsigned action arguments decoded as dynamic PHP values are
plain JSON, not rich values selected by metadata. Signed snapshots may still
restore the closed set of builtin dynamic variants. Narrow Rust floats
reject overflow during assignment, and opaque numbers whose serialized
integer token exceeds the JavaScript-safe range do not produce a snapshot.

### Persistence boundary differences

Oxwire will not let a persisted session value replace an identity already
approved at mount. A conflicting model value fails before its loader or
lifecycle hooks run. Session envelopes bind the current session ID and
the originating component instance as well as the declared property.
Untouched entries from an old session ID expire on regeneration. The
framework does not expose a trusted old-to-new session-ID migration hook.
Parent-owned reactive fields ignore runtime URL contributions. A declared
URL or session binding on a reactive root is a configuration error.
URL JSON uses the bounded strict reader and falls back to literal text
when decoding fails. Bracket query containers that exceed the configured entry budget
are discarded. The update reader applies the entry ceiling only to updates
and call parameters, and uses the separate component and call limits for
protocol framing.
Reset-all restores writable named descendants while
retaining protected values, and rejects protected containers it cannot reset
safely rather than silently skipping their writable state.


Session restore determines model identity from the declared Wire shape,
including key-only model fields. Only an approved matching identity may
load on a remount. Plain persisted values restore even when only their
key order changed. Reset-all can restore keyed collections whose default
projection has compatible membership and protected values.

### Update framing ceiling

Even with the configured body limit disabled, the update reader rejects
unknown framing members and malformed framing types. It separately bounds
retained framing and call metadata to 65,536 values and 16 MiB of encoded
keys, strings, and number tokens. The configurable update and argument
container budgets still apply only to payloads.

### Form and legacy model review differences

Declared legacy relation IDs are read-only even when a rule exposes them
for display or validation. Form replacement expands only into writable
members of an existing form. An unchanged locked member is a no-op echo;
a changed one is rejected. Livewire's locked update hook rejects direct
writes unconditionally. Literal strings in a consolidated form value are
not dotted removal operations.

Locked float echoes use browser numeric equality and are discarded
without writing. A numeric string is not a numeric echo.

### Sequential property updates

Oxwire validates request grammar, types and bounds before lifecycle hooks.
Each write checks locks against the current live path before its own
updating hook, then writes by path. Updated hooks run in order after all
writes succeed, as in Livewire 4.4.11. A write denied by its lock check
never reaches its updating hook or state. Earlier allowed hooks can run
before a later denial. A setter can also fail after its own hook changes
the target. For example, a protected collection approval cannot follow a
position to a different keyed owner. Either failure returns no snapshot
and skips the deferred updated hooks.
### Island differences

- **Engine affinity.** Livewire can regenerate extracted island views on
  another worker. Oxblade 0.3.4 requires a process-local
  `Region::bound_selection()` from the exact live engine/finder. A miss in
  the bounded Oxwire registry returns HTTP 419 for incoming targets,
  before component actions and without a full view fallback. If an old selection is passed to the
  rebuilt adapter, it rejects it with a Blade load error, `missing or stale
  region selection`. A compile-only operation to re-mint from an
  authenticated source identity, full revision, kind and entry is needed
  before removing worker affinity.
- **Edited views.** Before running incoming targeted actions, Oxwire checks
  the signed occurrence's revision-bearing token against its pinned
  selection. It then opens the defining source through the adapter's
  finder and verifies the full source and compiled revision without
  evaluating the island body. A stale selection returns HTTP 419 before
  component code runs. This also covers a defining include or slot, not
  just the root view. A concurrent edit after this check, or an edit in a
  dependency only opened by the body, can still fail after a targeted
  write has finished. Retrying can repeat the write. Use immutable view
  assets for deploys and update the application release when they change.
  Oxblade's dedicated `check_selection` preflight
  ([oxblade #108](https://github.com/bowerbird-si/oxblade/issues/108),
  planned for 0.3.5) will replace the temporary no-output region entry.
  Explicit renders chosen inside an action remain outside this check.
- **View scope and sources.** Register named defining keys for partials,
  Blade component views and runtime-selected named sources. Framework
  view-shared data does not enter the standalone region scope. Directive
  tokens use an Oxblade site revision and an occurrence suffix. Livewire
  4.4.11 repeats the same token when a declaration runs more than once.
  Its client finds the fragment by token, so Oxwire gives each occurrence
  its own token while preserving name-based targeting. Script and asset
  capture keys are Oxblade site keys, not PHP path hashes. Oxwire protects
  authored text in `@verbatim`, while Livewire rewrites the text of island
  directives there.
- **Server actions.** Rust queues explicit island renders and streams at
  the end of the current action. Livewire renders or streams at the point
  of the call. Rust preserves their relative order, but not state changes
  or timing between enqueueing and action completion, nor their order
  relative to ordinary stream calls made during that action.
- **Nested components.** Nested island declarations are supported.
  Child keys inside islands are scoped to each declaration occurrence to
  keep reactive props and slots from crossing into a sibling. Root skips
  preserve identities only in skipped subtrees. Omitted islands and
  rendered bodies that no longer contain a child retire those child IDs.
  Deletion after selected morphs is not yet tracked per region.
- **Lazy authorization.** Oxwire requires an independently signed
  occurrence grant, claims it once on the mounting worker, and does not
  turn previously consumed or eager same-name occurrences into mounts.
  Re-entering a lazy parent's placeholder prefix preserves previously
  visited occurrences and does not issue replacement grants.
  Livewire relies on the authenticated mounted-name list. Ordinary
  snapshot replay rules are unchanged.
