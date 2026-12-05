# Livewire 4 parity matrix

**Covered** means that both backends match the PHP oracle in Chromium with both
pinned bundles. Server-side tests cover invariants the browser can't observe.
The counter view spells its morph markers explicitly until oxblade has a
compile hook. Oversized bodies return 413 in Oxwire and 500 in the oracle, a
difference in HTTP status but not in the client's reaction.

| Area | Livewire feature | Oxwire spelling | Case IDs | Status |
| --- | --- | --- | --- | --- |
| Counter | Typed scalar state, `wire:model.live`, `wire:click`, and a conditional morph | `#[oxwire::component]`, `#[oxwire::actions]` | `counter` | Covered |
| Components | Class components; single- and multi-file components, with component-local `<script>` and `<style>` served as modules (`scriptModule`, `styleModule`, `globalStyleModule`); `render()`/inline templates, `with()`; placeholders; dynamic and recursive components; registration, namespaces and locations; `oxwire:make`, `oxwire:form`, `oxwire:layout`, `oxwire:stubs`, `oxwire:convert` console commands | Async `with()` is implemented | `lifecycle` | Partial |
| Properties | Public state and all value kinds (scalars, enums, dates, collections, nested structs, forms, `Wireable`-style custom types via a `Synth`-like trait); nested paths and bracket notation; `__rm__`; type coercions; `fill`, `reset`, `reset_except`, `pull`, `only`, `except`, `all` | `Wire`, `Properties` | `counter`, `cart` | Partial |
| Attributes | `#[Locked]`, `#[Computed]` (lazy, `persist`, `cache`, `unset`), `#[Url]` (`as`, `history`, `keep`, `except`, nullable), `#[Session]`, `#[Reactive]`, `#[Modelable]`, `#[Validate]`, `#[Renderless]`, `#[Async]`, `#[Js]`, `#[Json]`, `#[Isolate]`, `#[Lazy]`, `#[Defer]`, `#[Title]`, `#[Layout]`, `#[On]`, `#[Authorize]`, `#[Transition]` | `#[locked]`, `#[url]`, `#[session]`, `#[computed]` | `counter`, `preferences`, `cart` | Partial |
| Actions | Positional and named params, injection, return values, magic actions (`$refresh`, `$set`, `$toggle`, `$commit`, `$sync`, `$parent`, `$dispatch*`), `skip_render`, `$this->js()`, exceptions hook, lifecycle names blocked | TBD | — | Pending |
| Lifecycle | `boot`, `booted`, `mount`, `hydrate`, `hydrate<Prop>`, `updating`, `updated` (and per-path), `rendering`, `rendered`, `dehydrate`, `dehydrate<Prop>`, `exception`; trait-style hooks as composable `Hooks` impls; custom attributes as Oxwire `Feature`s | `Hooks`, `Feature`, `#[hydrate]`, `#[dehydrate]`, `#[updating]`, `#[updated]` | `lifecycle` | Covered |
| Validation | Rules on fields and forms, `validate`, `validate_only`, live validation, messages, attribute names, `add_error`, `reset_validation`, error bag in views and `$wire.$errors`; form objects | `Rules`, `cx.validate`, `cx.validate_only`, `live`, `validate_on_update` | `checkout` | Covered |
| Events | `dispatch` with `to`, `self`, `ref`, `el`; `#[On]` with dynamic names; `getListeners`; Echo channel names (`echo:`, `echo-private:`, `echo-presence:`); `@event` on child tags | TBD | — | Pending |
| Nesting | Props, keys, stubs, reactive props and `skip`, modelable, slots, attribute forwarding, `wire:ref`, parent access | TBD | — | Pending |
| Loading | `lazy`, `lazy="on-load"`, `defer`, `.bundle`, isolation, page-route `lazy()`/`defer()`, placeholders; islands with `lazy`, `defer`, `always`, `skip`, `with`, append/prepend, nested islands, island polling | TBD | — | Pending |
| Pages | Full-page components on routes, layouts and titles, layout slots, route model binding into `mount`, `redirect` to a component | TBD | — | Pending |
| Navigation | `wire:navigate`, `@persist`, `data-navigate-once`/`-track`, `redirectUsingNavigate`, progress bar settings | TBD | — | Pending |
| Data | Models and model collections as fields (key only, `$wire` sees `null`), `WireModel` for custom stores; legacy model binding (opt-in, as Livewire's `legacy_model_binding`) | TBD | — | Pending |
| Pagination | Length-aware, simple and cursor; several paginators; `#[Url]` page; Tailwind and Bootstrap views; `WithoutUrlPagination` equivalent; page hooks | TBD | — | Pending |
| Files | Uploads (single, multiple, local and S3 direct), previews, removal, cancellation events, rules, cleanup; downloads (including streamed downloads) | TBD | — | Pending |
| Streaming | `stream()` to `wire:stream` targets by name, element and ref; `replace`; island streams | TBD | — | Pending |
| Assets | `@oxwireStyles`, `@oxwireScripts`, `@oxwireScriptConfig`, auto-injection, `@script`, `@assets`, `@this`, `@entangle`, `@teleport`, CSP build and nonces, `data-no-progress-bar` | TBD | — | Pending |
| Request context | Persistent middleware and `persistent_middleware([..])`, custom update route and middleware, locale in the memo, back-button cache headers, release tokens, payload limits with Livewire's defaults (1 MB, 200 components, 50 calls, depth 10) | TBD | — | Pending |
| Testing | `oxwire::test` with every `Livewire::test` helper and assertion listed in 2.9 (property, snapshot, render, see/dont-see, dispatched, errors, redirects, JS, downloads, returns, status) and `acting_as`, `with_query_params`, `with_cookies`, `with_headers`, `without_lazy_loading` | TBD | — | Pending |
| Configuration | Every `config/livewire.php` key with a meaning on the server side, under `oxwire.*`, with the same defaults | TBD | — | Pending |
