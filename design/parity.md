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
| Lifecycle | `boot`, `booted`, `mount`, `hydrate`, `hydrate<Prop>`, `updating`, `updated` (and per-path), `rendering`, `rendered`, `dehydrate`, `dehydrate<Prop>`, `exception`; trait-style hooks as composable `Hooks` impls; custom attributes as Oxwire `Feature`s | `Hooks`, `Feature`, `#[hydrate]`, `#[dehydrate]`, `#[updating]`, `#[updated]` | `lifecycle` | Partial (core hook trace covered, trait-style initialize and call intercepts missing) |
| Validation | Rules on fields and forms, `validate`, `validate_only`, live validation, messages, attribute names, `add_error`, `reset_validation`, error bag in views and `$wire.$errors`; form objects | `Rules`, `cx.validate`, `cx.validate_only`, `live`, `validate_on_update` | `checkout` | Partial (checkout flow covered, dynamic rules and full form/error-bag APIs incomplete) |
| Events | `dispatch` with `to`, `self`, `ref`, `el`; `#[On]` with dynamic names; `getListeners`; Echo channel names (`echo:`, `echo-private:`, `echo-presence:`); `@event` on child tags | `cx.dispatch()`, `#[on]`, `@event` on component tags | `events` | Partial (dynamic listener lists beyond attribute patterns and lazy hydrate remain pending) |
| Nesting | Props, keys, stubs, reactive props and `skip`, modelable, slots, attribute forwarding, `wire:ref`, parent access | Authenticated stubs, parent-first renders, `#[reactive]`, `#[modelable]`, parent-owned slots, forwarded scalar attributes and dynamic tags | `nesting`, `reactivity`, `modelable`, `slots`, `events` | Partial (listed flows have browser cases; smart keys, slot APIs and attribute bags remain incomplete) |
| Layout stacks | Child `@push` / `@prepend` into layout `@stack`, with shared `@once` keys | Native Blade directives on initial pages, with `oxwire::view()` for ordinary Blade routes | `layout-stacks` | Covered. Updates do not replay outer stacks. |
| Loading | `lazy`, `lazy="on-load"`, `defer`, `.bundle`, isolation, page-route `lazy()`/`defer()`, placeholders; islands with `lazy`, `defer`, `always`, `skip`, `with`, append/prepend, nested islands, island polling | Authenticated lazy and deferred resumes, PHP-truthy tag flags and page defaults, isolated or bundled loads, placeholders and listener effects | `lazy`, `lazy-bundle`, `action-effects` | Partial (islands pending) |
| Pages | Full-page components on routes, layouts and titles, layout slots, route model binding into `mount`, `redirect` to a component | `page::<T>()`, `#[layout]`, `#[title]`, layout slots, `#[route_model]`, `cx.redirect_page()` | `page-context` | Partial (page redirects also exercised server-side) |
| Navigation | `wire:navigate`, `@persist`, `data-navigate-once`/`-track`, `redirectUsingNavigate`, progress bar settings | `cx.redirect().navigate()` | `action-effects` | Partial |
| Data | Models and model collections as fields (key only, `$wire` sees `null`), `WireModel` for custom stores; legacy model binding (opt-in, as Livewire's `legacy_model_binding`) | `Model<T>`, `Models<T>`, batched identity maps, `WireModel` and opt-in `LegacyModel<T, Policy>` | `model`, `legacy` | Partial (identity and legacy model cases cover a subset of model and collection synthesis) |
| Pagination | Length-aware, simple and cursor; several paginators; `#[Url]` page; Tailwind and Bootstrap views; `WithoutUrlPagination` equivalent; page hooks | `Paginators`, framework query results with the original path, page hooks, Livewire action links and optional URL history | `pagination`, `pagination-local` | Partial (qualified cursor keys and theme/view selection differ) |
| Files | Uploads (single, multiple, local and S3 direct), previews, removal, cancellation events, rules, cleanup; downloads (including streamed downloads) | `#[upload]`, `TemporaryUpload`, signed previews, and capped `Download` | `uploads`, `uploads-s3`, `action-effects`, `streaming` | Partial (tested file flows exist, but cleanup, provider previews and general download handling differ) |
| Streaming | `stream()` to `wire:stream` targets by name, element and ref; `replace`; island streams | `cx.stream`, `StreamTarget`, and ASCII-only JSON frames | `streaming` | Partial (islands pending) |
| Blade effects | `@script` and `@assets` on mount and update | `@script` and `@assets` | [`blade-effects`](../conformance/cases/blade-effects.json) | Partial (capture and delivery covered for fixture blocks; replay evaluation and capture edges remain) |
| Assets | `@oxwireStyles`, `@oxwireScripts`, `@oxwireScriptConfig`, auto-injection, `@this`, `@entangle`, `@teleport`, CSP build and nonces, `data-no-progress-bar` | Oxwire asset directives and auto-injection | — | Partial |
| Request context | Persistent middleware and `persistent_middleware([..])`, custom update route and middleware, locale in the memo, back-button cache headers, release tokens, payload limits with Livewire's defaults (1 MB, 200 components, 50 calls, depth 10) | `PersistentMiddleware`, replaceable allowlist, `update_uri`, `update_middleware`, signed locale and release, cache headers, `Limits` | `counter`, `page-context` | Partial |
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
| Oversized update body and lifecycle-hook calls | HTTP 500 | 413 for an oversized body, 500 for a direct mount call | The client shows the same error dialog for every non-419 failure, so the page behaves the same. The negative conformance cases compare by client reaction class. |
| Component guards | No equivalent | Opt-in preflight on mount and update | Rust integration tests assert the denial status and ordering versus persistent middleware, model loads and hooks. |
| Snapshot binding | No session or principal binding | `off` preserves parity, `session` and `strict` can expire a snapshot with 419 | Rust integration tests exercise the opt-in modes. Browser conformance runs with `off`. |
| S3 upload previews | A bucket temporary URL | A signed Oxwire preview route that streams the object | Laravel for Rust 0.2 can't set per-URL response headers on a temporary URL. Oxwire needs `nosniff`, a sandbox CSP and attachment disposition for active types, so it serves the preview itself. The preview still works the same way in a page. |
| HTML passed to `rendered` on a full page load | Final component HTML | Discovery HTML | Shared once keys and local stack yields can change the final component HTML. |
| Session writes during a streamed update on the cookie session driver | Lost: the session cookie can't be sent after the stream starts | Lost, for the same reason | Not a difference: both stacks behave the same. Other session drivers keep the writes. It's listed here so nobody mistakes it for a bug. |
