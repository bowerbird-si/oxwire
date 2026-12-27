# Changelog

All notable changes to this package. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow the package standards'
versioning rules: while the version is `0.x`, a minor release may break, a patch never does.

## [Unreleased]

## [0.7.0] - 2026-12-27

Requires `laravel-rust` 0.7 and `oxblade` / `oxblade-laravel` 0.9.

### Changed

- **Breaking:** Update framework and template dependencies to `laravel-rust` 0.7 (was 0.5) and
  `oxblade` / `oxblade-laravel` 0.9 (was 0.8). Public APIs now re-export and accept
  `laravel-rust` 0.7 and `oxblade` 0.9 types.

### Migration from 0.6
Upgrade `laravel-rust`, `oxblade`, `oxblade-laravel`, and `oxwire` together:
Before:

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.5" }
oxblade-laravel = "0.8"
oxwire = "0.6"
```

After:

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.7" }
oxblade-laravel = "0.9"
oxwire = "0.7"
```

## [0.6.0] - 2026-12-24

Requires `laravel-rust` 0.5 and `oxblade` / `oxblade-laravel` 0.8.

### Changed

- **Breaking:** Update framework and template dependencies to `laravel-rust` 0.5 (was 0.4) and
  `oxblade` / `oxblade-laravel` 0.8 (was 0.7). Public APIs now re-export and accept
  `laravel-rust` 0.5 and `oxblade` 0.8 types.
- Preserve literal `:Other`, `:OTHER`, `:Value`, and `:VALUE` placeholders in `present_unless` and
  `missing_unless` validation messages when rendered through `laravel-rust` 0.5's `lang::replace`,
  which expands titlecase and uppercase placeholder variants for every parameter, and charge
  `:Key` / `:KEY` (and `:Index` / `:INDEX` / `:Position` / `:POSITION`) placeholder expansion in
  `oxwire::reject_with`'s validation budget.

### Added

- A Discord community badge, a "Questions and help" contact in the issue chooser and `SUPPORT.md`
  (package kit v0.3.31).

### Migration from 0.5

Upgrade `laravel-rust`, `oxblade`, `oxblade-laravel`, and `oxwire` together:

Before:

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.4" }
oxblade-laravel = "0.7"
oxwire = "0.5"
```

After:

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.5" }
oxblade-laravel = "0.8"
oxwire = "0.6"
```

## [0.5.0] - 2026-12-17

Requires `laravel-rust` 0.4 and `oxblade` / `oxblade-laravel` 0.7.

### Changed

- **Breaking:** Update framework and template dependencies to `laravel-rust` 0.4 (was 0.3) and
  `oxblade` / `oxblade-laravel` 0.7 (was 0.6.4). Public APIs now re-export and accept
  `laravel-rust` 0.4 and `oxblade` 0.7 types.
- Disable default features on `oxblade` and `oxblade-laravel` inside `oxwire`, requesting only
  `check` and `structural` so applications do not inherit optional Blade dependencies (such as
  Markdown or proc-macro derives) through `oxwire`, and switch native attribute-bag method
  signatures to `oxblade::extend::Signature`.
- Match `laravel-rust` 0.4's per-method routing and `HEAD`-over-`GET` specificity rules during
  route replay and update-route shadow checks, and adapt validation helpers to `laravel-rust` 0.4's
  opaque `InputValue` accessors and `RuleValue` representation.

### Migration from 0.4

Upgrade `laravel-rust`, `oxblade`, `oxblade-laravel`, and `oxwire` together:

Before:

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.3" }
oxblade-laravel = "0.6"
oxwire = "0.4"
```

After:

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.4" }
oxblade-laravel = "0.7"
oxwire = "0.5"
```

If you disabled default features on `oxblade-laravel` in your application, `oxwire` no longer
re-enables `oxblade`'s `markdown`, `format`, or `derive` features on your behalf; enable any Blade
features your application uses directly.

## [0.4.0] - 2026-12-14

Requires `laravel-rust` 0.3 and `oxblade` / `oxblade-laravel` 0.6.4 or later in the 0.6 series.

### Changed

- **Breaking:** `blade:check` now fails for unknown literal actions, invalid or non-writable
  literal model paths, and incompatible file-input upload bindings in named Oxwire component
  views (#83). This requires `oxblade` and `oxblade-laravel` 0.6.4 or later in the 0.6 series.

### Fixed

- Ignore space-only top-level HTTP query keys after trimming leading spaces, matching PHP
  `parse_str`.

### Migration from 0.3

Correct the action name to match a public method declared in the component's
`#[oxwire::actions]` impl. Bind `wire:model` to a writable public property or a
writable field of a nested form. For example, if the component declares `save`
and a writable `form.title`, use those names in the view.

Before

```blade
<button wire:click="saev">Save</button>
<input wire:model="form.titel">
```

After

```blade
<button wire:click="save">Save</button>
<input wire:model="form.title">
```

If the binding points to a locked or computed property, bind to an editable
property. Bind `<input type="file">` to a `#[upload]` field, and use
`Vec<TemporaryUpload>` (or drop `multiple`) when the input sets `multiple`.
Dynamic values, including Blade or Alpine input types determined at runtime,
are reported as unchecked. Unchecked findings alone leave `blade:check`
successful, so keep valid client and parent expressions in their runtime syntax.

## [0.3.0] - 2026-12-11

`oxwire` requires `laravel-rust` 0.3 and `oxblade` / `oxblade-laravel` 0.6.

### Changed

- **Breaking:** Update framework and template dependencies to `laravel-rust` 0.3 (was 0.2) and `oxblade` / `oxblade-laravel` 0.6 (was 0.5). Public APIs now re-export and accept `laravel-rust` 0.3 and `oxblade` 0.6 types.
- **Breaking:** `laravel-rust` 0.3's `PreventRequestForgery` middleware rejects invalid CSRF tokens with HTTP `403` and header `X-CSRF-Error: token-mismatch` instead of HTTP `419`. On the Livewire update endpoint (`/oxwire/update` or a custom `update_uri`), Oxwire maps pre-handler `TokenMismatch` responses back to HTTP `419` while keeping `X-CSRF-Error: token-mismatch` so the unchanged Livewire browser client continues to prompt to reload on session expiry and ordinary `403` authorization denials stay `403`. `Testable::assert_csrf_rejected()` now requires both HTTP `419` and `X-CSRF-Error: token-mismatch`. The multipart upload route (`/oxwire/upload`) keeps `laravel-rust` 0.3's native `403` + `X-CSRF-Error: token-mismatch` response on invalid CSRF tokens.

### Migration from 0.2

Upgrade `laravel-rust`, `oxblade`, `oxblade-laravel`, and `oxwire` together:

Before:

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.2" }
oxblade-laravel = "0.5"
oxwire = "0.2"
```

After:

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.3" }
oxblade-laravel = "0.6"
oxwire = "0.3"
```

If tests assert the status code of a rejected CSRF token directly on `/oxwire/upload`, update the expected status from `419` to `403` (with header `X-CSRF-Error: token-mismatch`). Tests using `Testable::assert_csrf_rejected()` or hitting the update endpoint continue to observe `419`.

## [0.2.2] - 2026-12-11

### Added

- Add `TemporaryUpload::bytes(max_bytes)` to read verified temporary upload
  bytes in memory under an explicit byte ceiling, returning HTTP 403 for an
  invalid seal, HTTP 404 once deleted or expired, and HTTP 422 on size limit
  or metadata mismatch (#111).
- Add `UploadSessionBinding` (`temporary_file_upload.session_binding`) with
  `SessionId` (the 0.2.x default, preserving two-way wire compatibility with
  0.2.1) and `SessionBinding` (scoping temporary upload tickets, handles,
  previews, storage seals and S3 upload rate limits to a SHA-256 digest of
  `_oxwire_bind` and CSRF token, plus the authenticated principal in
  `BindMode::Strict`, for cookie-free `SessionSeed` hosts and revocation of
  Oxwire-verified upload credentials on requests carrying an invalidated,
  rotated or switched session; as with snapshot binding, server-side session
  storage is required to revoke a copied cookie) (#111).

### Fixed

- Reject top-level `export` declarations in component `<script>` blocks using
  a token-aware ES module scanner (#109).
- Propagate non-403 operational errors during temporary upload action-argument
  resolution instead of treating them as invalid arguments (#111).

## [0.2.1] - 2026-12-09

### Fixed

- Validate forwarded mount props with Oxblade 0.5.1's per-tag record. Tags
  generated by custom Blade directives now mount and apply the same spread
  checks as tags written directly in a template (#97). Requires `oxblade` and
  `oxblade-laravel` 0.5.1 or later.
- Return HTTP 500 for Blade template errors raised while constructing a
  spread bag, including invalid attribute names. Oxwire still returns 422
  for undeclared mount props in a valid bag.
- Reject component state that contains a serde_json reserved map key
  (`$serde_json::private::…`) when the snapshot is built, with the same
  dehydrate error that signing raised before. Found by fuzzing.

## [0.2.0] - 2026-12-09

### Changed

- **Breaking:** Public APIs now use Oxblade 0.5 types, including `Html`, `MarkedHtml` and
  `oxblade::error::Error`. If your application uses Blade directly, change its
  `oxblade` and `oxblade-laravel` dependency versions from `"0.4"` to `"0.5"`:

  ```toml
  # before
  oxblade = "0.4"
  oxblade-laravel = "0.4"
  oxwire = "0.1"
  # after
  oxblade = "0.5"
  oxblade-laravel = "0.5"
  oxwire = "0.2"
  ```
- **Breaking:** Mounts on aliases registered only through `BladeEngine::tag_namespace`
  now validate and render instead of rejecting forwarded attributes outright.
  Register aliases through `OxwireServiceProvider::tag_namespace` or directly on
  Blade; both now behave like `oxwire:` tags:

  ```rust
  // Registering the alias directly on Blade, as before:
  let engine = BladeEngine::new().tag_namespace("widgets", "oxwire");
  // 0.1: <widgets:counter {{ attributes }} /> was rejected with a logged error.
  // 0.2: it renders; spread keys must name declared mount props, as on oxwire: tags.
  ```

  Component tags produced by a custom Blade directive are rejected with a logged
  error, because their spread provenance can't be proven (#97). Write the
  component tag directly in the template instead. The built-in `@oxwire`
  directive is not affected:

  ```blade
  {{-- before: a custom directive that expands to <widgets:counter /> --}}
  @counterCard
  {{-- after --}}
  <widgets:counter />
  ```

### Added

- Set explicit engine limits for positive and negative regex rules and keep custom
  builder flags when sharing a matcher across wildcard fields (#89).

### Fixed

- Share bodyless request snapshots across guards and binding lookups instead of
  cloning the extension map on each lookup (#90).
- Dispatch each custom URL shape factory through the request gate (#92).
- Count only unescaped dots toward the validation declaration depth limit (#91).
- Apply the same mount-prop checks to bound bags and echo spreads on Blade-only aliases
  as on `oxwire:` tags. Fail closed if a mount's spread provenance is unavailable,
  including tags emitted by Blade template directives, or if a spread does not yield a
  verified native attribute bag (#85).

## [0.1.0] - 2026-12-08

- **Breaking:** Build `OxwireConfig`, `UploadConfig`, `MakeCommand` and
  `MakeWith` from defaults and set the fields you need instead of writing
  a struct literal. Use `Limits::default().with(...)` for protocol budgets,
  `QueryBinding::new` for custom URL bindings, and `LegacyRelation::one`
  or `LegacyRelation::many` for relation metadata. For example, replace
  `OxwireConfig { csp: true, ..Default::default() }` with
  `OxwireConfig::default().with(|config| config.csp = true)`.
  Matches on `UploadRule` and the extensible config, stream, island, model
  and test-helper enums now need a wildcard arm.

- **Breaking:** Requires `oxblade` and `oxblade-laravel` 0.4 from crates.io.
  Update the Blade dependencies in your application's manifest to `"0.4"`.
- **Breaking:** Blade now defaults to 1,073,741,824 work units per render.
  Oxwire deliberately leaves the request-wide work allowance uncapped when
  `oxwire.work_limit` is unset, without disabling Blade's own ceiling.
  A configured Oxwire allowance still caps combined work across the request.
  Work exhaustion at either ceiling returns HTTP 413 before commitment.
  For trusted views that need more work per render, raise the Blade engine's
  work ceiling separately.

- **Breaking:** Component responses emit structural morph markers by default.
  Set `config.inject_morph_markers = false` to opt out. The default is on.
- **Breaking:** Component and island views expose forwarded scalar HTML
  attributes through the native `attributes` bag. Use
  `attributes.wire('model')` to inspect a directive. Rendering the directive
  as HTML escapes the full attribute entry.
- **Breaking:** Blade's `<x-dynamic-component>` no longer mounts Oxwire
  targets, matching Laravel's handling of Livewire-only components. Replace
  `<x-dynamic-component :component="name" />` with
  `<oxwire:dynamic-component :is="name" />` and remove any `oxwire-` prefix
  from the name.
- Register extra Oxwire tag namespaces through `OxwireServiceProvider::tag_namespace`.
  Their attribute spreads validate against declared mount props just like `oxwire:`.
  Oxwire rejects aliases registered only with Blade because they cannot prove which
  attributes came from a spread.
- Named mount slots with the same name now use the last body instead of
  returning a duplicate-slot error, matching Laravel and Livewire.
- **Breaking:** Pending lazy components with old-format slot snapshots need
  a page reload after deployment. Remount them to get the new signed slot
  records.

- **Breaking:** Mount child components inline on the request task. Use
  `oxwire::view` for ordinary Blade pages with component tags. Set status,
  headers, and fragments on that response instead of using `recorded_view`.
  Custom hosts must use `oxwire::build_runtime`. Render admission and deadlines
  replace the old per-mount concurrency and discovery budget settings.
  Replace `#[tokio::test]` and `#[laravel::test]` with plain `#[test]`
  and wrap the test body in `oxwire::test::run`.
- Set `config.script_uri` to serve the script at a custom path. Leave it
  unchanged for the bundled route.
- **Breaking:** `oxwire:make` defaults to a single-file Blade component.
  Use `--class --test` to scaffold compiled Rust behavior and a Cargo test.
  Generated class views now default to `resources/views/livewire`.

- **Breaking:** Pass a `DeferredRuleKind` after the message name in manual
  `field_with_paths` declarations. Derived rules need no change.

- **Breaking:** Evaluated mount maps and attribute spreads accept declared props only.
  Move forwarded HTML attributes, keys and mount directives onto the
  component tag. Existing signed snapshots expire with HTTP 419 so they
  cannot replay attributes admitted by the previous policy. Reload open
  pages after deploying to mount fresh components.

- **Breaking:** Blade template authoring limits now log and return HTTP 500.
  Update assertions and monitoring that treated all Blade limit failures as
  HTTP 413. Exhausting a request budget still returns HTTP 413 before the
  response is committed.

### Added

- Document embedding Oxwire in an existing app, including raw updates,
  host-owned sessions and CSRF, mounted CSP assets, signing keys and runtime setup.

- Opt in to cloning trusted request extensions from the actual update into
  original-route replay with `OxwireServiceProvider::replay_extension::<T>()`.
  Only app-owned types implementing `ReplayExtension` can be registered.

- Opt into literal decoded query text on `String` and `Option<String>`
  fields with `#[url(raw)]`, without changing browser history effects.

- Pass trusted Laravel HTML to component views with `RenderView::with_html`
  or return `ComponentViewData` from `with()`. Selected-view markup is also
  available in islands on mount and update. Neither stores markup in snapshots.

- Select full-page layouts and sections with `RenderView`, pass layout-only
  data, and mutate the initial response after the layout.
- Render `@persist`, `@teleport`, `@entangle` and `@this`; track Vite tags
  with `@oxwireVite` and export the pinned bundles with `oxwire:publish-assets`.
- Evaluate captured script and asset blocks once per visit. Deliver the last
  script body at a repeated site and the first asset body, in component
  dehydrate order followed by ordinary view assets.

- Resolve required segments in a custom update route from request-local defaults.
  Choose a custom path and middleware for the pinned client bundle.
- Bind `Model<T>` action arguments from browser-supplied keys with the model's
  loader. Missing rows return 404 for ordinary actions. Record authorization
  remains the application's responsibility.
- Validate components and their forms together, or validate one wildcard
  path with runtime rules, message and label overrides, and after callbacks.
- Declare runtime event listeners and merge component attributes with
  `oxwireAttributes(defaults)`.

- Add the opt-in `oxwire.work_limit` and `oxwire::render_hook_view` for Blade views
  rendered inside lifecycle hooks and actions.
- Configure request-wide Blade iteration and collection expansion limits with
  `oxwire.max_blade_iterations` and `oxwire.max_blade_expansions`.
- Publish the bundled Tailwind and Bootstrap pagination views with
  `oxwire:publish-pagination`. Choose a theme in app config or a view per component.
- Replace local upload throttling with app middleware and opt into provider preview
  signing behind the authorized Oxwire preview route.
- Adapt a Laravel file or streamed response explicitly with `Download::from_response`.

- Typed authenticated computed and session persistence, legacy computed
  accessors and runtime query-string bindings. URL attributes and session
  restores run in declaration order.

- Typed custom synthesizers and form objects, static model class and morph
  labels, keyless modern model state and rule-filtered legacy collections.

- Typed Livewire codecs for backed enums, dates, Stringable, PHP arrays,
  collections and stdClass. Ordered PHP arrays preserve sparse keys.

- Add request and response hooks, component initialization and action interception,
  typed action policies, replacement markup for renderless actions and history-cache controls.

- Configure a single custom update URI and its middleware while preserving
  the web and CSRF stack. Replace the persistent middleware allowlist when needed.
- Render inline and selected Blade islands, including nested lazy and deferred
  resumes, polling, append and prepend, runtime data, and island streams.
  Oxblade 0.3.5 lets a fresh worker resume islands in registered views and
  static templates from a signed descriptor. Existing island snapshots
  without descriptors expire and need a fresh page mount.

- Mount components and named slots with `<oxwire:…>` tags. The legacy
  `<x-oxwire-…>` spelling remains supported.
- Capture `@script` and `@assets` blocks and finalize their effects in
  document order after child renders.
- Share Blade stacks, once keys and captured sections across components on
  initial pages. An enclosing view or layout can yield a child's section.
  Updates still use `@assets` and `@script` to send markup and scripts to the
  browser.
- The package scaffold.
- Framework-free Livewire 4.4.11 request types, signed snapshots, state
  transport, payload limits, and root attribute insertion.
- The `Wire` derive, typed path updates, and protected-state merge policies.
- Laravel for Rust integration for mounting Blade components, typed updates,
  action dispatch, persistent route middleware and embedded browser assets.
- Differential browser coverage for the counter with the standard and CSP bundles.
- Event dispatch and listeners, action authorization and JSON returns, JavaScript,
  redirects, view transitions, and capped file downloads.
- Full-page component routes with layout slots, route-model binding, and
  request locale and history-cache handling.
- In-process component testing through the prepared web router with the
  opt-in `testing` feature.

### Changed

- **Breaking:** The date APIs now use `jiff` 1 types. This affects `Date`
  construction, parsing and `zoned()`, `WireTime::civil()`, and
  `with_date_timezone`. Snapshot signatures and value formats are unchanged.
- **Breaking:** **Security.** Public `#[on]` listeners are client-callable
  actions, matching Livewire 4.4.11. A caller can invoke the method without
  dispatching its event, so authorize inside the listener or attach
  `#[authorize(...)]`. Remove `pub` to keep an existing listener event-only.
- **Breaking:** Awaiting `Cx::validate` or `Cx::validate_only` now returns
  a map of validated values. Use `.await.map(|_| ())` if returning directly
  from an action that still returns `Result<()>`.
- **Breaking:** `ValidationErrors` is insertion-ordered. Construct it with
  `ValidationErrors::from([...])` or convert an existing map with
  `into_iter().collect()`. Errors without a component property no longer
  survive into the next snapshot.
- **Breaking:** Manual `Rules` implementations replace `__rules` and
  `__tagged_rules` with `definitions() -> ValidationRules`. Stored validation
  builders borrow their input until awaited or dropped. Bind temporary inputs
  to a local and move state mutations outside that borrow.
- **Breaking:** Explicit validation now requires `Rules` on the input so
  preparation, messages and labels are available. For plain data, wrap it
  in a named struct that derives `Serialize` and `Rules`.
- **Breaking:** Feature hooks that match `Lifecycle::Updated(path)` now
  match `Lifecycle::Updated(path, value)`. The `Hooks::updated` signature
  is unchanged. Attributed write hooks can opt into the incoming value and
  relative key.
- **Breaking:** `oxwireAttributes` defaults accept only `class`, `id`,
  `role`, `title` and `tabindex`. Move `data-*`, `aria-*` and other names
  to trusted template markup or a component tag. Omit the argument or
  pass an empty map or list for no defaults. Scalars (including null) and
  populated lists return HTTP 422.
- Validated list results no longer retain unchecked siblings.
- **Breaking:** Blade limits now span the entire update bundle instead of resetting
  for each root. Before the response is committed, Blade limit errors return 413
  where they previously returned 500.
- The default pagination theme is `PaginationTheme::Tailwind`. Set
  `config.pagination_theme` to choose another theme.
- With cleanup enabled, successful local upload finalization opportunistically
  sweeps expired files and their metadata. The console cleanup command remains available.
- End failed, already-committed streams cleanly without a final update, preserving
  earlier frames and allowing the stock client to handle the request error.

- **Breaking:** Pre-envelope computed cache and session values are treated
  as stale. Snapshot release tokens include the persistence format.

- **Breaking:** Snapshot release token advances for the typed value codec
  format. Refresh open components after deployment. Required numeric fields
  reject empty or null edits. Use `Option<T>` to support clearing a field.

- **Breaking:** The four Livewire payload limits use `Option<usize>`. Wrap
  nondefault numeric values in `Some(value)` or use `None` to disable an
  individual limit. Calls are capped per component, not across the batch.

- **Breaking:** Return `oxwire::view()` on ordinary Blade routes with
  component tags. Debug builds reject an unrecorded view. Release builds
  log a warning and mount the children without sharing layout stacks.

- **Breaking:** Requires `oxblade` and `oxblade-laravel` 0.3 instead of 0.2.
  Update direct dependencies and add `?` after custom directive and
  condition registrations in fallible setup code.

- **Breaking:** Component views read computed properties with `{{ this.total }}`
  in place of `{{ oxwire().total() }}`. Bare public properties are unchanged.
- **Breaking:** Serve the application with `OxwireServiceProvider::router` to
  prepare replay from the public route list. Register app checks as
  `PersistentMiddleware::new::<OriginalMiddleware>(policy)`.
- Updates replay only listed policies and use Laravel's default nested model
  binding, with explicit per-route overrides for custom scoping.
- Snapshot checksums, lazy containers and upload handles accept only the
  lowercase hex Oxwire writes, as Livewire's checksum comparison does, so a
  signed value has one spelling.
- Update values, call parameters and signed state refuse serde_json's reserved
  `$serde_json::private::RawValue` key, as they already refused its number
  key, so client data is never read as embedded JSON text.

- **Breaking:** `#[computed(tags = [...])]` now fails to compile. Remove
  `tags` from the attribute to keep using the untagged cache while the
  framework cache has no tag support.

### Fixed

- Dates with an offset that has seconds (local mean time before standardised
  zones, or an explicit `+HH:MM:SS`) parse, and serde and wire edits keep the
  exact offset. The snapshot string matches Livewire's PHP `DATE_ATOM`: the
  offset's seconds are dropped and the wall time kept.
- A signed snapshot number past the `f64` range no longer hydrates as
  infinity, which `dehydrate` then refused.
- Match Livewire 4.4.11 in both marker modes. Paired component tags always
  pass a default slot with its captured bytes unchanged, even if empty or
  whitespace-only. Self-closing tags pass no default slot. With markers off,
  Oxwire previously trimmed the capture, omitted blank defaults, and sorted
  retained slots by name. Retained slots now follow Livewire's capture order,
  with the default last.
- Trim full-page component markup for the layout slot with PHP's `trim()`
  rules, as Laravel does.

- Report unsupported Tokio runtime flavor or identity when building the HTTP router, before the first render.

- Inject root attributes when a descendant has a browser-tolerated empty
  attribute such as `class=`, as in Livewire. Root markup errors log the tag
  and byte offset when available.

- Match Laravel's bail and implicit-stop order when a literal dotted field
  and a nested field share an error key, even if a deferred rule's message
  name differs from its native kind.

- Reject non-object `@oxwire` options with HTTP 422 instead of 500.
- Release suspended streamed updates when the client disconnects, including
  updates with no islands. Synchronous Blade rendering is not interrupted.

- Strict snapshots bind to the resolved update path, preventing cross-tenant
  updates even when the same user has access to both tenants.
- Keep application global middleware in scope throughout ordinary and streamed
  updates. Refuse update URLs shadowed by application routes.

- Preserve HTTP action error statuses in JSON call metadata and apply
  PHP truthiness to bound lazy and defer flags, matching Livewire 4.4.11.

- Key `@script` and `@assets` by template position by default, as Livewire
  does. Interpolated blocks no longer rerun when their content changes, and
  identical blocks at different positions have distinct keys. Explicit
  keys are unchanged.

### Security

- Limit the total count and bytes of expanded validation paths before copying field names.
  Requests that exceed either configurable limit return HTTP 413.
- Resolve temporary upload arguments against server-side metadata. Use the detected
  extension from accepted metadata when generating permanent filenames.
- Check direct S3 upload lengths before issuing URLs and sign the exact PUT length.
  Rate-limit issuance per session and revalidate the stored object's size and type before use.

### Migration for date APIs

If you pass or receive `jiff` types through Oxwire, update your application's
`Cargo.toml`. Calls such as `Date::new(zoned)` and `Date::parse(input, &zone)`
still have the same form, but the arguments must come from `jiff` 1.
Rename explicit `jiff::Zoned` annotations to `jiff::ZonedDateTime`.

Before:

```toml
jiff = "0.2"
```

After:

```toml
jiff = "1"
```
