# Livewire 4 parity matrix

See the [Livewire 4.4.11 source audit](parity-gaps.md) for individual features, configuration defaults and remaining work.

**Implemented** means the listed Oxwire behavior is available, not that every
PHP API or observable result is identical. **Partial** names a missing behavior
or a material limit. Browser cases compare the pinned stock and CSP bundles
against PHP unless otherwise specified. Native tests and recordings cover
server behavior the browser does not observe.

| Area | Livewire feature | Oxwire spelling | Case IDs | Status |
| --- | --- | --- | --- | --- |
| Counter | Typed scalar state, `wire:model.live`, `wire:click`, and a conditional morph | `#[oxwire::component]`, `#[oxwire::actions]` | [`counter`](../conformance/cases/counter.json), [automatic morph markers](../crates/oxwire/tests/morph_markers.rs) | Implemented |
| Components | Class components; single- and multi-file components, with component-local `<script>` and `<style>` served as modules (`scriptModule`, `styleModule`, `globalStyleModule`); `render()`/inline templates, `with()`; placeholders; dynamic and recursive components; registration, namespaces and locations; `oxwire:make`, `oxwire:form`, `oxwire:layout`, `oxwire:stubs`, `oxwire:convert` console commands | Class and view-first components, async view selection, module preloading, and native Rust scaffolding | [`lifecycle`](../conformance/cases/lifecycle.json), [`modules`](../conformance/cases/modules.json), [view sources](../crates/oxwire/tests/view_sources.rs), [view selection](../crates/oxwire/tests/view_selection.rs), [inline order](../crates/oxwire/tests/inline_order.rs), [console oracle](../crates/oxwire/tests/fixtures/native/devtools/wp7.json), [finder and resolver tests](../crates/oxwire/tests/adapter.rs) | Implemented with native Rust behavior in place of PHP classes |
| Properties | Public state and all value kinds (scalars, enums, dates, collections, nested structs, forms, `Wireable`-style custom types via a `Synth`-like trait); nested paths and bracket notation; `__rm__`; type coercions; `fill`, `reset`, `reset_except`, `pull`, `only`, `except`, `all` | `Wire`, `Properties` | [`counter`](../conformance/cases/counter.json), [`cart`](../conformance/cases/cart.json), [value codecs](../crates/oxwire/tests/value_codecs.rs), [domain codecs](../crates/oxwire/tests/domain_codecs.rs), [persisted state](../crates/oxwire/tests/persisted_state.rs) | Partial. No arbitrary PHP class or global synth registry. Declare Rust codecs and supported types explicitly. |
| Attributes | `#[Locked]`, `#[Computed]` (lazy, `persist`, `cache`, `unset`), `#[Url]` (`as`, `history`, `keep`, `except`, nullable), `#[Session]`, `#[Reactive]`, `#[Modelable]`, `#[Validate]`, `#[Renderless]`, `#[Async]`, `#[Js]`, `#[Json]`, `#[Isolate]`, `#[Lazy]`, `#[Defer]`, `#[Title]`, `#[Layout]`, `#[On]`, `#[Authorize]`, `#[Transition]` | `#[renderless]`, `#[async_action]`, `#[js]`, `#[json]`, `#[isolate]`, `#[title]`, `#[layout]`, `#[on]`, `#[authorize]`, `#[transition]` plus property attributes and the legacy computed accessor convention | [`counter`](../conformance/cases/counter.json), [`preferences`](../conformance/cases/preferences.json), [`cart`](../conformance/cases/cart.json), [`events`](../conformance/cases/events.json), [`action-effects`](../conformance/cases/action-effects.json), [`page-context`](../conformance/cases/page-context.json), [computed accessors and persistence](../crates/oxwire/tests/persisted_state.rs) | Partial. Tagged computed caches are unavailable. Async scheduling metadata is tested, but overlapping actions lack a differential case. |
| Actions | Positional and named params, injection, return values, magic actions (`$refresh`, `$set`, `$toggle`, `$commit`, `$sync`, `$parent`, `$dispatch*`), `skip_render`, `$this->js()`, exceptions hook, lifecycle names blocked | `#[actions]`, `#[inject]`, `Model<T>`, `cx.skip_render()`, `cx.js()`, `Hooks::exception` | [`lifecycle`](../conformance/cases/lifecycle.json), [`action-effects`](../conformance/cases/action-effects.json), [`request-followups`](../conformance/cases/request-followups.json) | Implemented, with [call-local HTTP metadata](#accepted-differences) |
| Lifecycle | `boot`, `booted`, `mount`, `hydrate`, `hydrate<Prop>`, `updating`, `updated` (and per-path), `rendering`, `rendered`, `dehydrate`, `dehydrate<Prop>`, `exception`; trait-style hooks as composable `Hooks` impls; custom attributes as Oxwire `Feature`s | `Hooks`, `Feature`, `#[hydrate]`, `#[dehydrate]`, `#[updating]`, `#[updated]` | [`lifecycle`](../conformance/cases/lifecycle.json) | Partial. No automatic PHP trait-hook discovery. Compose features explicitly. Generic `Hooks::updated` omits the incoming value. |
| Validation | Rules on fields and forms, `validate`, `validate_only`, live validation, messages, attribute names, `add_error`, `reset_validation`, error bag in views and `$wire.$errors`; form objects | `Rules`, `cx.validate`, `cx.validate_only`, `live`, `validate_on_update` | [`checkout`](../conformance/cases/checkout.json), [validation oracle](../conformance/php/validation-issue-oracle.php) | Implemented |
| Events | `dispatch` with `to`, `self`, `ref`, `el`; `#[On]` with dynamic names; `getListeners`; Echo channel names (`echo:`, `echo-private:`, `echo-presence:`); `@event` on child tags | `cx.dispatch()`, `#[on]`, `@event` on component tags | [`events`](../conformance/cases/events.json) | Implemented, with [documented differences](#accepted-differences) |
| Nesting | Props, keys, stubs, reactive props and `skip`, modelable, slots, attribute forwarding, `wire:ref`, parent access | Inline child mounts, authenticated stubs, parent-first bundle updates, `#[reactive]`, `#[modelable]`, parent-owned slots, forwarded scalar attributes and dynamic tags | [`nesting`](../conformance/cases/nesting.json), [`reactivity`](../conformance/cases/reactivity.json), [`modelable`](../conformance/cases/modelable.json), [`slots`](../conformance/cases/slots.json), [`events`](../conformance/cases/events.json) | Partial. No configurable smart keys or full Illuminate slot and attribute-bag APIs. Supply stable keys and use the native slot and attribute APIs. |
| Layout stacks | Child `@push` / `@prepend` into layout `@stack`, with shared `@once` keys | Native Blade directives on initial pages, with `oxwire::view()` for ordinary Blade routes | [`layout-stacks`](../conformance/cases/layout-stacks.json) | Implemented on initial page renders |
| Loading | `lazy`, `lazy="on-load"`, `defer`, `.bundle`, isolation, page-route `lazy()`/`defer()`, placeholders; islands with `lazy`, `defer`, `always`, `skip`, `with`, append/prepend, nested islands, island polling | Authenticated lazy and deferred resumes, tag and page defaults, isolated or bundled loads, placeholders and listener effects plus independently targeted island occurrences | [`lazy`](../conformance/cases/lazy.json), [`lazy-bundle`](../conformance/cases/lazy-bundle.json), [`action-effects`](../conformance/cases/action-effects.json), [`islands-inline`](../conformance/cases/islands-inline.json), [repeated islands (Rust)](../conformance/native/browser/islands-repeated.json), [nested islands (Rust)](../conformance/native/browser/islands-nested.json) | Partial. Selected island renders do not retire nested children per region. Standalone renders do not capture enclosing Blade locals. |
| Pages | Full-page components on routes, layouts and titles, layout slots, route model binding into `mount`, `redirect` to a component | `page::<T>()`, `#[layout]`, `#[title]`, layout slots, `#[route_model]`, `cx.redirect_page()` | [`page-context`](../conformance/cases/page-context.json), [`page-effects`](../conformance/cases/page-effects.json) | Implemented, with [documented differences](#accepted-differences) |
| Navigation | `wire:navigate`, `@persist`, `data-navigate-once`/`-track`, `redirectUsingNavigate`, progress bar settings | `cx.redirect().navigate()`, `@persist`, `@oxwireVite` | [`action-effects`](../conformance/cases/action-effects.json), [`page-effects`](../conformance/cases/page-effects.json) | Implemented, with [documented differences](#accepted-differences) |
| Data | Models and model collections as fields (key only, `$wire` sees `null`), `WireModel` for custom stores; legacy model binding (opt-in, as Livewire's `legacy_model_binding`) | `Model<T>`, `Models<T>`, batched identity maps, `WireModel` and opt-in `LegacyModel<T, Policy>` | [`model`](../conformance/cases/model.json), [`legacy`](../conformance/cases/legacy.json), [domain codecs](../crates/oxwire/tests/domain_codecs.rs) | Partial. No lazy Eloquent hydration or PHP morph-map lookup. Declare identities, relations, and writable paths using the Rust model policy. |
| Pagination | Length-aware, simple and cursor; several paginators; `#[Url]` page; Tailwind and Bootstrap views; `WithoutUrlPagination` equivalent; page hooks | `Paginators`, framework query results with the original path, page hooks, Livewire action links and optional URL history | [`pagination`](../conformance/cases/pagination.json), [`pagination-local`](../conformance/cases/pagination-local.json) | Implemented |
| Files | Uploads (single, multiple, local and S3 direct), previews, removal, cancellation events, rules, cleanup; downloads (including streamed downloads) | `#[upload]`, `TemporaryUpload`, signed previews, and capped `Download` | [`uploads`](../conformance/cases/uploads.json), [`uploads-s3`](../conformance/cases/uploads-s3.json), [`action-effects`](../conformance/cases/action-effects.json), [`streaming`](../conformance/cases/streaming.json) | Implemented, with [documented differences](#accepted-differences) |
| Streaming | `stream()` to `wire:stream` targets by name, element and ref; `replace`; island streams | `cx.stream`, `StreamTarget`, and ASCII-only JSON frames | [`streaming`](../conformance/cases/streaming.json), [`islands-inline`](../conformance/cases/islands-inline.json) | Implemented, with [documented differences](#accepted-differences) |
| Blade effects | `@script` and `@assets` on mount and update | `@script` and `@assets` | [`blade-effects`](../conformance/cases/blade-effects.json), [`page-effects`](../conformance/cases/page-effects.json), [`island-effects`](../conformance/cases/island-effects.json) | Implemented, with [documented differences](#accepted-differences) |
| Assets | `setScriptRoute`, `@oxwireStyles`, `@oxwireScripts`, `@oxwireScriptConfig`, auto-injection, `@this`, `@entangle`, `@teleport`, CSP build and nonces, `data-no-progress-bar` | Oxwire asset directives, auto-injection and custom bundle route | [`request-followups`](../conformance/cases/request-followups.json), [`page-effects`](../conformance/cases/page-effects.json), [page injection oracle](../conformance/php/page-injection-oracle.php), [asset publication oracle](../conformance/php/page-assets-oracle.php) | Implemented, with [documented differences](#accepted-differences) |
| Request context | Persistent middleware and `persistent_middleware([..])`, custom update route, parameters and middleware, locale in the memo, back-button cache headers, release tokens, payload limits with Livewire's defaults (1 MB, 200 components, 50 calls, depth 10) | `PersistentMiddleware`, replaceable allowlist, `update_uri`, `update_route_parameter`, `update_middleware`, signed locale and release, cache headers, `Limits` | [`counter`](../conformance/cases/counter.json), [`page-context`](../conformance/cases/page-context.json), [`lifecycle`](../conformance/cases/lifecycle.json), [`request-followups`](../conformance/cases/request-followups.json) | Partial. HTTP payload-limit and cache behavior intentionally differ. See [decision 0012](decisions/0012-http-and-limit-differences.md). |
| Testing | Component test helpers and assertions, with a subset of Laravel HTTP assertions | Feature-gated in-process test browser, component assertions and HTTP status checks | [test client](../crates/oxwire/src/test/tests.rs), [HTTP assertion oracle](../conformance/php/http-assertions-oracle.php) | Partial. No Inertia, fluent JSON builder, arbitrary HTTP redirect or download metadata assertions, or Dusk facade. |
| Configuration | Livewire server settings and defaults | See [configuration audit](parity-gaps.md#configuration) | [native config tests](../crates/oxwire/src/config.rs), [morph marker switch](../crates/oxwire/tests/morph_markers.rs) | Partial. No `smart_wire_keys` switch, global `legacy_model_binding`, PHP-specific controls, or differential case for the full default set. |

### Client-only behavior

The pinned bundles include confirm prompts, offline and dirty state, preserve
scroll, and form submission disabling. The matrix has no dedicated differential
assertions for those interactions.

### Laravel HTTP response assertions

The prepared-router test client reads the last actual response rather than a
Laravel `TestResponse`. Use Oxwire's `assert_redirect(destination)` for the
component redirect effect.

| Area | Oxwire HTTP assertions | Status |
| --- | --- | --- |
| Headers and cookies | `assert_header`, `assert_header_missing`, `assert_header_present`, `assert_header_contains`, `assert_cookie`, `assert_cookie_expired`, `assert_cookie_present`, `assert_cookie_missing` | Covered |
| HTTP redirects and downloads | Component redirect and download effect assertions do not check arbitrary HTTP redirect or download metadata. | Partial |
| JSON | `assert_json`, `assert_exact_json`, `assert_similar_json`, `assert_json_count`, `assert_json_count_at`, `assert_json_path`, `assert_json_path_where`, `assert_json_missing_path`, `assert_json_fragment`, `assert_json_missing`, `assert_json_structure`, `assert_exact_json_structure`, `assert_json_matches` | Path lookup, exact structure, missing paths, and per-member fragment verdicts are checked against the [pinned Laravel recording](../crates/oxwire/tests/fixtures/native/devtools/http-assertions.json). Fragment sorting follows PHP 8.4’s comparison sequence and uses input position to break ties. Comparisons of mixed values or associative arrays with different keys can still differ from PHP. `assert_json_matches` takes a predicate over `&Value`, not Laravel's fluent builder. |
| Views and body | `assert_view_is`, `assert_view_has`, `assert_view_present`, `assert_view_where`, `assert_view_missing`, `assert_fragment_is`, `assert_head`, `assert_see_in_order`, `assert_body_failed` | Covered for standard Blade/HTTP output. Inertia assertions are not available. |
| HTTP validation and session | `assert_invalid`, `assert_invalid_in`, `assert_invalid_messages`, `assert_valid`, `assert_session_has`, `assert_session_missing`, `assert_session_present`, `assert_session_where`, `assert_session_has_input`, `assert_session_missing_input` | Covered. HTTP errors are separate from Livewire component error effects. |
| Auth and error reporting | `assert_authenticated`, `assert_guest`, `assert_authenticated_as`, `assert_error`, `assert_error_where`, `assert_reported`, `assert_not_reported`, `assert_nothing_reported` | Covered for the web session and errors seen by Laravel's request handler. |

## Upstream behaviours matched on purpose

| Behaviour | Upstream | Oxwire |
| --- | --- | --- |
| A child tag with both `wire:ref` and `wire:model` renders its root without the generated `wire:model` and `x-modelable` attributes, although the snapshot still records the binding | [livewire/livewire#10937](https://github.com/livewire/livewire/issues/10937) | Matched for parity. A re-pin to a Livewire release that fixes it changes this row. |
| Page assets in a view rendered by a lifecycle hook | [FrontendAssets](https://github.com/livewire/livewire/blob/v4.4.11/src/Mechanisms/FrontendAssets/FrontendAssets.php) sets request-wide rendered flags when the directives run. | As in Livewire, `@oxwireStyles` and `@oxwireScripts` in a hook view claim the page's styles or scripts, even if the hook discards its HTML. Keep the directives in the layout if the hook view is not included in the page. |

## Accepted differences

Each difference here is deliberate. Component guards and snapshot binding are off unless the app opts in. Rows are reviewed again at every re-pin.

| Area | Livewire 4.4.11 | Oxwire | Why |
| --- | --- | --- | --- |
| Custom routes | Route callbacks can configure arbitrary Laravel route options. The update URL uses Laravel URL defaults. | `update_uri` accepts literal segments and required whole-segment placeholders. `update_route_parameter` supplies request-local defaults. `script_uri` is literal. Both accept route-specific middleware. | Covers the tenant-prefix case without exposing arbitrary route constraints or domain routes in Oxwire's typed configuration. |
| Custom script delivery | Laravel can substitute published assets and serves the build chosen by config and debug mode. | The custom path serves the embedded pinned minified bundle with SRI and private revalidation. | Keep bytes and integrity in sync and ensure the route's middleware runs. |
| Page layout presentation | View macros configure component classes, inherited sections, slots and a response callback. Attribute metadata can override view selection. | `RenderView` options select a named layout, layout data, one inherited section or a slot, and a Rust response mutator. A selected component layout inherits the route slot unless the view selects a slot after choosing the layout. Earlier layout data wins, including the first of repeated `title()` calls. | Rust does not instantiate PHP layout classes. |
| Blade effect capture | Native buffering can run nested captures and child mounts. | Capture bodies run once at every visit, even when delivery deduplicates. Repeated script sites within one capture pass keep the last output and repeated asset sites claim the first visit. Separate selected island renders can still stage the first newly visited script before a later render of the same site. Oxwire rejects nested captures, component mounts inside captures, and effect capture in hooks and placeholders. | A capture has bounded output and does not become an alternate component mount or lifecycle path. |
| Client directive arguments | PHP's `WireDirective` can come from the attribute bag. Livewire interpolates the requested property. | `@entangle(attributes, 'model')` reads one matching wire attribute. Existing writable paths include nested dynamic PHP values. Invalid evaluated paths (including locked, reactive, protected and ambiguous paths) return 422 from an active component render. Path segments allow only ASCII letters, digits, underscores and hyphens. `@this` still accesses only the stock proxy. | Oxblade's attribute bag has no package method extension. Strict path validation keeps the generated expression safe in HTML and script contexts. |
| Vite tracking | Livewire changes Laravel Vite's script and stylesheet tag attributes globally. | `@oxwireVite(entries)` marks the Vite output for the default build directory. Lists charge the active Blade expansion budget. Use `oxwire::view()` for an ordinary route that renders a tracked list. Ordinary `@vite` is unchanged. | Laravel for Rust's Vite API exposes rendered HTML and nonce support, but no tag attribute callback. |
| Published frontend assets | `livewire:publish --assets` overwrites all files from `dist`. A published manifest can select those bytes. | `oxwire:publish-assets` exports the two pinned classic bundles, manifest and notices. Expect matching bytes at the default URL or a same-origin directive override. Publishing rejects symlinks below the canonical public root and installs each complete file atomically. The command needs Unix directory-relative file operations and fails closed elsewhere. An upgrade requires `--force` if the destination has different bytes. Bring ESM builds separately. | Embedded delivery does not require publishing. Bundle integrity remains pinned to the app build. Keep tooling-only publish modes outside frontend delivery. |
| Asset placement without a closing HTML tag | The response listener requires a literal `</html>` before inserting any assets. | Without that marker, captured assets and module preloads still go before an explicit `</head>`. Automatic client styles and scripts keep the native gate. | Preserve existing Oxwire head asset delivery when the optional HTML end tag is omitted. |
| Asset directive options | PHP arrays can override nonce and the script URL, including external origins. A script config tag is emitted on each explicit call. | Use labeled Blade arguments. Script URL overrides stay same-origin and maintain the pinned SRI. Duplicate config directives do not start another client. Safe metadata attributes may be set through `script_tag_attributes`. | Do not accept inline handler attributes or override update/CSRF metadata. |
| Action model keys | Eloquent uses implicit route binding and may coerce PHP scalar values. | Direct `Model<T>` binds the typed `WireModel::Key` with its declared loader. Missing rows are 404 on both backends for ordinary actions. Oxwire also binds models in `#[json]` calls, where a missing row becomes call-local 404. Native `#[Json]` calls the method with raw parameters. | Rust does not infer a secondary route key or coerce mismatched JSON types. An optional Rust model treats a null key as absence, rather than looking it up. |
| Oversized update body | HTTP 500 | HTTP 413, with bounded reads | The client shows the error dialog on both. The negative case preserves the original codes. |
| Component guards | No equivalent | Opt-in preflight on mount and update | Rust integration tests assert the denial status and ordering versus persistent middleware, model loads and hooks. |
| Custom update URL precedence | Laravel may match a more specific route than the named route used by the URL generator. | Oxwire samples common route shadows at router preparation and verifies the concrete host, path and POST handler before advertising the URL. | A more specific path in the generic host can hide the POST even if it is GET-only. Both clients use the script-tag URI first and fall back to the script config URI. |
| Snapshot binding | No session or principal binding | `off` preserves parity, `session` and `strict` can expire a snapshot with 419. Strict snapshots also sign the resolved update path, which every component in a bundle must match. | Rust integration tests cover the opt-in modes and cross-tenant POSTs. Browser conformance runs with `off`. |
| Upload rules, disk and directory | PHP rules, environment disk override and `livewire-tmp` prefix | Typed replacement rules, explicit config and `oxwire-tmp` prefix | Ingress still requires real files. Explicit Rust field rules and direct staging verification are additive. |
| Temporary upload cleanup | Sweep the entire temporary prefix before finishing each local upload | Sweep only managed entries after a successful local finish, once a minute per instance, plus console cleanup | Avoid repeated scans and keep unrelated files. Both use a one-day local cutoff and S3 lifecycle rules. |
| Temporary preview URLs | Disk temporary URL for S3, GCS or a custom adapter. Local fallback is a relative signed preview. | Signed session-bound preview gateway. A trusted app hook can redirect to a provider URL after validation. | Laravel for Rust 0.2 has no GCS disk or per-URL Content-Disposition override. Active types stay on the gateway with attachment, sandbox and no-sniff headers. |
| Direct S3 multiple files | HTTP 500 | HTTP 422 | Neither creates a signed PUT for the request. The direct-upload wire case checks rejection. |
| Inline downloads | Recognizes file and streamed response implementations automatically, with no Livewire byte limit | Explicit bounded `Download`, including `from_response`, with 413 over the byte limit | Never expose a partial download effect or suppress a producer error. |
| Stream response boundaries | HTTP status can only change before streaming. Afterward exception content can follow already-delivered frames. No Livewire frame budget. | Same status boundary and frames, but late errors end the body cleanly without a final update. Over-budget first frame is 413 and an over-budget later frame is not sent. | The pinned reader needs clean EOF to handle failure and finish the request, and receives no diagnostic page from a committed Oxwire stream. `request-followups` records the late missing-model tail separately from its committed 200 status and preserved frame. The pinned PHP fixture also ends cleanly for this missing-model error. |
| Validation rule definitions and customization | PHP string rules and Illuminate validator, including translated custom values, conditional registration, and arbitrary validator methods | Typed Laravel for Rust rules, named message and label overrides, a typed preparation hook and an after-callback facade | Laravel for Rust does not expose Illuminate's validator or its rule parser. Custom rule values/messages can be implemented in typed rules. |
| Component update hooks | The generic updated hook and property hooks receive the incoming value and a path or relative key | Attributed write hooks and features can read the incoming value, and attributed hooks can name the relative key. Generic `Hooks::updated` still receives only the path and context. | Preserve the existing generic Rust trait signature. The reactivity recording compares actual attributed hook values and keys on nested, batched and top-level writes. |
| Validated parent containers | Illuminate omits array/list parent values when expanded descendant rules exist, but other parent rules can still return the entire value | A container with descendant rule definitions does not copy siblings, even when those definitions expand to no keys | Fail closed when projecting data for persistence. Laravel for Rust does not expose a rule kind that can distinguish an array/list rule from other rules. |
| Form objects | Reflection initializes uninitialized form fields, with trait-style property hooks and a PHP-owned error bag | Rust defaults or explicit optional forms, typed boot and relative update hooks, and one error bag with qualified field names | Rust has no uninitialized typed fields or implicit method discovery. Components can inspect hook paths to implement additional form methods. |
| Event listener API | Public listeners can be called by method name. Runtime array maps include numeric shorthand. Only public methods or magic actions can receive dispatches. | Explicit event/action pairs for public Oxwire actions or refresh/commit. Explicit `#[on]` still allows a private listener. | Runtime declarations are resolved through the generated action table. No reflective call, implicit numeric shorthand, or arbitrary magic method dispatch. |
| Calls on pending lazy components | Other calls may share the same component request as the resume call | An authenticated lazy container resumes through a single `__lazyLoad` call. Different components can still resume in a bundle. | Preserve Oxwire's existing authenticated resume boundary. On both backends the browser subscribes after mount, not while showing the placeholder. |
| Forwarded HTML attribute bag | View gets an Illuminate bag with method calls and Htmlable values | Safe `attributes` markup and `oxwireAttributes(defaults)` for merging. Attribute values crossing the Oxwire snapshot are scalars. | Laravel for Rust view data admits JSON and trusted markup, not an Oxblade bag value. The renderer encodes attribute values before output. Defaults maps may come from hydrated state, so they accept only allowlisted passive names. Oxwire returns 422 for rejected names in evaluated mount and defaults maps. Native Blade does not enforce these name restrictions. |
| Pagination view selection | `links()` uses the component override or Livewire theme | Pass `oxwirePaginationView()` or an explicit app view to `links()` | No process-wide or framework paginator view override. Both ship publishable Tailwind and Bootstrap views. |
| Cursor type encoding | PHP primitive values | Matching scalar keys and directions, including qualified columns. Some non-JSON native Rust types use tagged values. | Preserve Laravel for Rust's typed SQL binding. |
| Runtime | PHP, one request per worker | Requires a multi-thread Tokio runtime from the standard launcher or Oxwire's runtime-builder helper. A current-thread runtime gets a configuration error. `LocalSet` hosts are unsupported and may panic, because they can't be detected. Tests use a plain `#[test]` with `oxwire::test::run`, which builds a supported runtime. Hooks must not block synchronously. | Inline mounts block the request task with `block_in_place`. See decision 0011. |
| Middleware around updates | Laravel runs the request pipeline in-process. | Oxwire runs the entire Laravel kernel inside the update stream producer, including globals prepended by the app. | Global middleware task-local state stays available to loaders and actions, including after the first frame. Body checks still run only for the matched Oxwire route. |
| Middleware around page rendering | View rendering occurs in the route pipeline | Deferred component pages render in web-group middleware after route-level middleware has returned | Put transaction, tenant, locale and response-cache middleware that needs the rendered page in the web group before the renderer. |
| Component tags and effects in a view rendered by a lifecycle hook | Native mounts a tag inline | Oxwire returns a descriptive render error for tags and effects in a synchronous hook view | Avoid reentering the asynchronous lifecycle from a blocking stage or capturing effects for the wrong component. |
| Output, iteration, expansion and work limits across component renders | No equivalent Blade budget shared across the response | One fresh Blade allowance per admitted page or update bundle. Layouts, inline descendants and views rendered with `oxwire::render_hook_view` charge it. Iteration and expansion each default to 100,000 per request and are configurable. Blade applies its engine work ceiling to each render. An optional `oxwire.work_limit` caps work across the request. | Exhaustion returns 413 before commitment, or ends a committed stream without a final update. The deadline is distinct. |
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

### Bundle admission and component order

This is the update endpoint's check order, including application callbacks
that can run before the first component guard.

```text
A candidate POST starts the response producer before the application middleware
  ↓ Prepended application global middleware can enter before Oxwire ingress
  ↓ Ingress checks the matched update route, Livewire header, JSON media type and bounded body
  ↓ Web session and CSRF, then custom update middleware
  ↓ Snapshot rate limit, envelope validation and render admission
  ↓ Bundle preflight
      Authenticate every snapshot and strict POST route; check origin
      Look up each registration (may invoke application component-name resolvers)
        Check release and binding-mode compatibility
      Check actual POST session binding for every snapshot (#50)
        Strict mode resolves the authenticated user and trusted tenant
      In bundle order: validate lazy component containers, authorize by replaying the original
        route middleware (prepended global middleware can reenter before the replay branch),
        then recheck strict binding against the replayed request
      Validate topology, then pin signed island occurrences and validate requested lazy grants
        and their ancestry
      Compute parent-first order → preflight authenticated island selections
        → remove intended grants from working memo copies → reserve those grants
      Check signed JSON action declarations and bound edit paths and depth
  ↓ Request hooks, once
      If rewritten: parse and repeat bundle preflight; reuse unchanged route authorization
  ↓ Callback-free integer range checks on the final authenticated bundle (#51)
  ↓ For each component to completion (parents before dependent children)
      Default guard, then component guard, under the authorized request context
      Deferred shape, validator and codec checks (#51), then decode state
      Shortcut for a reactive child with a parent seed, no bindings or browser edits,
        and only $commit calls (or none). Every reactive value must be unchanged and scalar or null.
        → return a skip response without lifecycle hooks
      Otherwise restore locale and errors; seed changed reactive props and the bound modelable field
      If the parent removed this child, suppress its root and island renders, not its actions
      Ordinary path: boot → initialize → hydrate → per-property hydrate → booted
        Then for each changed reactive prop: restore old value → updating → new value → updated
      Lazy resume: fold changed reactive props and the model seed into the mount arguments
        → apply mount props → boot → initialize → mount → booted
        Draining the pending reactive updates bypasses their reactive updating/updated hooks
      Expand browser form replacements against the live state
        For each browser edit: validate/decode → capture old parent-seeded modelable value if bound
          → updating → write
        After all browser writes, finish each write in order:
          restore its captured modelable value if any → updated
      Commit this component's reserved island grants immediately before dispatching calls
        An early exit releases reservations that never reached this boundary
      Resolve and run actions in order, including any application writes
        An ordinary stream can commit the response inside an action or hook
        After each action: flush explicit island renders/streams and implicit append/prepend
          Each fragment body can call with() again → island Blade → deliver HTML or commit stream
        Defer implicit morphs, coalescing by island name
      Flush any remaining explicit island requests from earlier hooks
      Unless skipped: capture fields → await with() and take selected view → rendering
        → its explicit islands → root Blade (inline islands can call with() again)
        → apply captures and child map → rendered
        Within root or island Blade, child tags seed retained children or synchronously resolve,
          guard and mount new ones
      Flush islands requested by rendered and deferred implicit morphs
      Component and per-property dehydrate hooks → check reactive immutability → gather effects
      Mark old children omitted or replaced by the root render as removed for later bundle entries
      Serialize and sign the next snapshot
  ↓ Clear newly flashed values if no component redirected
  ↓ Assemble responses in original bundle order and collect assets
      → application response hooks → cache headers as needed
  ↓ Unwind update middleware and web session, ingress, then outer middleware
      On ordinary ingress unwind, translate a 400 for invalid JSON to 404
  ↓ Return the ordinary response, or send the final payload on a committed stream
      A later error closes a committed stream without the final payload
```

[Livewire 4.4.11's HandleRequests](https://github.com/livewire/livewire/blob/v4.4.11/src/Mechanisms/HandleRequests/HandleRequests.php)
validates the envelope and runs the request event and its finisher before
the component loop. Its
[HandleComponents](https://github.com/livewire/livewire/blob/v4.4.11/src/Mechanisms/HandleComponents/HandleComponents.php)
verifies each checksum before the `snapshot-verified` event (which replays
persistent middleware), then hydrates, updates properties, calls actions,
renders and dehydrates that component before processing the next one.
Oxwire likewise runs request hooks before component guards and dispatches
components sequentially. Native has no Oxwire binding, request-wide island
pinning or component guard. Oxwire deliberately moves snapshot verification,
route authorization and island preflight ahead of the hook for the whole
bundle so callbacks do not receive unauthenticated, denied or stale
snapshots. Consecutive snapshots with the same signed replay identity
share its authorization, as in native.

Missing-component resolvers receive an authenticated component name, not an
authorized request. They run synchronously before actual POST binding and
original-route authorization. Each lookup tries at most the registered
callbacks, and a request-hook rewrite can repeat the lookup.

In Livewire 4.4.11, [BaseReactive](https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportReactiveProps/BaseReactive.php)
seeds changed props during hydration. [SupportReactiveProps](https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportReactiveProps/SupportReactiveProps.php)
fires their updating/updated hooks after hydration, before browser edits.
A reactive updated hook reading a sibling field therefore still sees its
pre-edit value in both implementations. Native checks for an unchanged
reactive child in HandleRequests before invoking the component update.
Oxwire deliberately runs bundle preflight, the child guard and state
decoding before that shortcut. Oxwire excludes decoded arrays and objects.
Native compares the encoded snapshot against the parent value, so a plain
array usually differs from its synthesized snapshot tuple. Native also has
a separate identity and freshness check for Eloquent models.

Lazy resume differs from the ordinary reactive path in both timing and
arguments. In [Livewire 4.4.11's lazy loader](https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportLazyLoading/SupportLazyLoading.php),
the lazy flag suppresses the component hydrate lifecycle, not
`BaseReactive::hydrate`. A reactive attribute recorded in the placeholder
snapshot can still seed from the parent and run its update hooks in an
after-hydrate listener. Native replays the original captured mount
arguments in the `__lazyLoad` call, after browser writes. Oxwire instead
mounts before browser writes, passes the latest parent seeds as mount
arguments, and does not fire reactive update hooks for those seeds.

Both implementations run the response hooks on the assembled payload
after snapshot signing. The first stream frame can precede that boundary.
In Oxwire, the producer still unwinds middleware before sending the
final payload.

Native [SupportIslands](https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/SupportIslands.php)
renders implicit append/prepend in the action's call finisher and flushes
coalesced implicit morphs before dehydrate. Oxwire follows those boundaries.
Native [explicit renders and streams](https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/HandlesIslands.php)
render at the call site. Oxwire queues them until the current action or
render hook returns, so a change later in that action is visible to the
fragment. Explicit requests do not suppress the root render. An eligible
implicit island target does.

Typed values decode at their individual write after hydration. A plain
scalar assignment can fail after its updating hook, while a value that
fails a custom decoder never reaches it. Oxwire checks locks against the
live state before each updating hook. Ordinary method lookup and argument
binding happen at each call, after the property hooks. An earlier
component can write before a later guard denies. An earlier property or
action can also complete before a later failure in the same component.
An error response is not a rollback.

The `security` traces cover global middleware before ingress, component-name
resolution before binding, replay versus island preflight, request hooks,
sequential guards and writes, and mixed reactive/browser writes. They also
pin rewrite replay, deferred application callbacks, lazy reactive mount
arguments, and the final payload after stream commitment. The `islands`
tests pin when fragment view data is prepared and verify a grant can be
retried after restoring the defining view or after a rejected edit before
dispatch, but not after a rejected action. The
`adapter` tests cover form replacement, modelable restoration before
`updated`, and mounting or suppressing a child in a bundle. The
`domain_codecs` tests cover callback-free integer checks on a rewritten
bundle.

For nested directive options, Livewire's
[HandleComponents::mount](https://github.com/livewire/livewire/blob/v4.4.11/src/Mechanisms/HandleComponents/HandleComponents.php)
passes the parameters to PHP's array iteration, which rejects a scalar or
null during view rendering. Oxwire requires an object (named options) and
returns 422 for a non-object instead of exposing an internal render error.

### Hook arguments and collection ownership

A protected collection approval cannot follow a position to a different
keyed owner after an updating hook moves rows. This binding covers owner rows
only. A hook may move children into the approved collection without
changing its owner, and the replacement drops omitted children as it
does in Livewire. If a container on the path has no uniquely keyed owner,
Oxwire enforces membership again after the hook. An append by the hook
then fails the replacement if the write omits the appended row, whereas
Livewire would drop that row. Either failure returns no snapshot and
skips the deferred updated hooks.

Livewire 4.4.11 hydrates an incoming hook argument from authenticated
snapshot metadata first. Without metadata, it looks for a declared type
on an existing PHP object property. Plain PHP array slots (including
plain nested Wire structs) therefore receive submitted numeric text.
Direct numeric properties of the component, a form or a struct-backed
Wireable receive the typed hook value. For a struct-backed custom synth,
Oxwire assumes its typed representation fields correspond to declared
PHP properties. Use an opaque field such as `serde_json::Value` for an
untyped PHP projection. Children of array fields inside a Wireable still
have array semantics.

A declared backed enum, or an array slot with enum metadata in the signed
snapshot, is exposed to hooks as its JSON backing value rather than as
a PHP enum object. PHP's weak enum conversion applies to the submitted
value. For example, the number `1.5` selects string backing `"1"`,
while the string `"1.5"` keeps that exact backing and `false` selects
`"0"`. Clearing a nullable enum in either case passes null.
A plain array slot with a previous null and no enum metadata still
receives the submitted value. A whole array replacement uses the prior
metadata by wire slot, not by keyed Rust row identity.

For admitted typed numeric updates, hook hydration follows Livewire's
numeric string comparison, including the double rounding of decimal and
exponent text. Admission and storage still use Rust's declared types
and snapshot limits. Oxwire can reject malformed, out-of-range or
non-finite values before hooks that PHP would reach. Integer assignment
keeps Rust's exact decimal decoding for wide values. In particular,
a browser update of `"18446744073709551615"` to a
`#[wire(as_string)] u64` succeeds and the snapshot carries the same text.
A native PHP `int` property rejects that update with 419 in production.
Oxwire retains this extension so explicitly string-encoded fields can
round-trip the full Rust integer range without JavaScript number
rounding. Finite `f32` assignments round to single precision. Typed Rust
array elements can also coerce a submitted string at assignment where PHP
keeps it as text.

The authenticated bundle's range preflight checks raw integer tokens and
declared integer positions after request transformations and before component
guards and lifecycle hooks. This includes integer-typed keys in standard
maps of built-in types. Numeric-looking text remains valid in string keys and
values. If a custom opaque type makes wide decimal text ambiguous, Oxwire
checks its serde representation after binding, route authorization and
component guards, but before lifecycle hooks or writes. Opaque types must
use a consistent serde representation for browser writes: encode integer
keys as integers, not through an asymmetric custom text adapter.

The generic `updated` signature stays path-only. During that callback,
`Cx::updated_value()` exposes the same incoming JSON value that the
generic `updating` hook received. It is not a read of the property after
assignment or of the final state after the batch. The native oracle
records both hook arguments, including their PHP types.

### Island differences

- **Cold workers and edited views.** Oxwire re-mints selections from
  signed descriptors using the receiving worker's Blade finder. Named
  views and registered component templates can resume without a previous
  page render. Runtime-selected inline strings still need the mounting
  worker's cached source. Oxwire does not fall back to rendering a full
  view, invoking a lifecycle hook or trusting a template sent by a client.
  Compile-only preflight checks the source and compiled revision of every
  signed occurrence, including a lazy parent's previously visited
  descendants. A missing or stale selection returns HTTP 419 before
  request hooks, component guards, property decoding, hydration or actions.
  Route replay and session binding still apply. The selected render
  rechecks freshness. A concurrent edit after preflight or a change to an
  include opened only by the body can still fail after a targeted write.
  Use immutable view assets and change the application release on deploy.
  Hooks, features and actions can choose a target at runtime. A selected
  render or stream uses the bundle’s pins even if the registry evicts the
  entries after preflight. Dropping a committed streamed response cancels
  a suspended update and releases its permit and any island pins.
  Synchronous Blade work is not interrupted. A failed island stream
  write ends the update at that boundary.
- **View scope and sources.** Register named defining keys for partials,
  Blade component views and runtime-selected named sources. Framework
  view-shared data does not enter the standalone region scope. Directive
  tokens use an Oxblade site revision and an occurrence suffix. Livewire
  4.4.11 repeats the same token when a declaration runs more than once.
  Its client finds the fragment by token even inside nested components.
  Oxwire includes the component instance in the suffix so every occurrence
  has its own token while preserving name-based targeting. Script and asset
  capture keys are Oxblade site keys, not PHP path hashes. Oxwire protects
  authored text in `@verbatim`, while Livewire rewrites the text of island
  directives there.
- **Server callbacks.** Livewire renders or streams at the point of the
  call. Oxwire queues explicit island requests until the end of the action
  or render hook. During an update, requests from `rendering` run before the
  root view and those from `rendered` run after it, before implicit morphs
  and dehydration. Explicit requests do not suppress the root render.
  Within a callback Oxwire preserves their relative queue order, but not
  intermediate state changes or their order relative to ordinary stream
  writes. Dehydration is past the queue cutoff. Livewire also collects
  fragment effects before the component's `dehydrate` hook, but can still
  write a stream directly there. Oxwire does not flush island requests
  from that hook.
- **Nested components.** Nested island declarations are supported.
  Child keys inside islands are scoped to each declaration occurrence to
  keep reactive props and slots from crossing into a sibling. Root skips
  preserve identities only in skipped subtrees. Omitted islands and
  rendered bodies that no longer contain a child retire those child IDs.
  Deletion after selected morphs is not yet tracked per region.
- **Lazy authorization.** Oxwire requires an independently signed
  occurrence grant, claims it once per worker, and does not
  turn previously consumed or eager same-name occurrences into mounts.
  Re-entering a lazy parent's placeholder prefix preserves previously
  visited occurrences and does not issue replacement grants.
  Livewire relies on the authenticated mounted-name list. Ordinary
  snapshot replay rules are unchanged.
