# Configuration

Set Oxwire options through Laravel's typed configuration section and use the defaults below when deciding which values to change.

Change `config.section_mut::<OxwireConfig>()` in your
`Application::configure().with_config(...)` hook.
The dotted names below describe fields, not environment variable names.

## Adapter

| Field | Default | Use |
| --- | --- | --- |
| `oxwire.path` | `"/oxwire"` | Default update, upload, preview and component module endpoint prefix. |
| `oxwire.update_uri` | `None` | Update route override, for example `/{tenant}/actions`. |
| `oxwire.script_tag_attributes` | Empty | Additional data attributes and safe script metadata. |
| `oxwire.script_uri` | `None` | Literal path for the pinned Livewire JavaScript, for example `/assets/wire.js`. |
| `oxwire.view_path` | `"oxwire"` | Default component view prefix. |
| `oxwire.component_locations` | `resources/views/components`, `resources/views/livewire` | Ordered roots for the view-first component catalogue. |
| `oxwire.component_namespaces` | `layouts`, `pages` under `resources/views` | Roots for named catalogues, such as `pages::inbox`. |
| `oxwire.component_aliases` | Empty | Public alias to registered Rust component name. |
| `oxwire.component_view_bindings` | Empty | Map a discovered view name to registered Rust behavior. |
| `oxwire.component_placeholder` | `None` | Named Blade skeleton fallback for lazy/deferred mounts. |
| `oxwire.component_layout` | `"layouts::app"` | Default full-page layout. |
| `oxwire.release` | `"a"` | Deployment identifier. Change it to expire old snapshots. |
| `oxwire.timezone` | `"UTC"` | Application timezone used for local date and datetime edits. Set it to the same IANA zone as the app. |
| `oxwire.bind` | `BindMode::Off` | Snapshot binding mode (`off`, `session`, or `strict`). |
| `oxwire.csp` | `false` | Use Livewire's CSP bundle. |
| `oxwire.inject_assets` | `true` | Inject styles and scripts into qualifying HTML documents. |
| `oxwire.show_progress_bar` | `true` | Show the navigation progress bar. |
| `oxwire.progress_bar_color` | `"#2299dd"` | Navigation progress bar color. |
| `oxwire.render_on_redirect` | `false` | Render before returning a redirect effect. |
| `oxwire.max_mounts` | `200` | Total mounts in a request, including nested mounts. |
| `oxwire.max_mount_depth` | `10` | Maximum nested mount depth. |
| `oxwire.render_concurrency` | Half the runtime's blocking pool, capped by worker headroom | Maximum admitted pages or update bundles. Set an explicit cap with `Some(n)`. |
| `oxwire.admission_timeout` | 5 seconds | Time a request can wait for admission before returning 503. |
| `oxwire.render_timeout` | 30 seconds | Deadline from admission. Returns 504, or clean EOF if an update already streamed a frame. |
| `oxwire.work_limit` | `None` (unlimited) | Optional request-wide limit on Blade evaluation work. Zero is rejected at boot. |
| `oxwire.max_output_bytes` | `8388608` (8 MiB) | Request-wide Blade output allowance, including intermediate output. Nested output is charged again at each enclosing level. The same value independently caps final HTML and total encoded stream frames. Zero is rejected at boot. |
| `oxwire.max_blade_iterations` | `100000` | Total Blade loop iterations per request. Zero is rejected at boot. Each single render is still capped by the Blade engine's own limit (100,000 by default), so raising this above it raises only the request-wide total. |
| `oxwire.max_blade_expansions` | `100000` | Total Blade collection expansion entries per request. Zero is rejected at boot. Each single render is still capped by the Blade engine's own limit (100,000 by default), so raising this above it raises only the request-wide total. |
| `oxwire.max_download_bytes` | `10485760` (10 MiB) | Maximum unencoded bytes per collected download. Livewire has no equivalent cap. |
| `oxwire.pagination_theme` | `PaginationTheme::Tailwind` | Selects the view returned by `oxwirePaginationView()` and `oxwirePaginationView(true)`. |
| `oxwire.payload` | `Limits::default()` | Update envelope limits below. |
| `oxwire.temporary_file_upload` | `UploadConfig::default()` | Temporary file settings below. |

Only the configured update route handles updates. It keeps the web group
and the Livewire header, JSON media type and CSRF checks. Append
route-specific middleware with `OxwireServiceProvider::update_middleware`.

A custom update route accepts required, whole-segment parameters such as
`/{tenant}/actions`. Supply a value for each name when rendering a page.
Like Laravel URL defaults, this is explicit. Livewire's JavaScript reads
the rendered URL as-is and does not infer a tenant from the browser's
location. To copy same-named parameters from the page route, register:

```rust
let provider = OxwireServiceProvider::default()
    .update_route_parameter(|request, name| request.route(name).map(str::to_owned));
```

The callback can also read a trusted tenant or locale from earlier web
middleware. It gets the page request, not the later update request. Both
`@oxwireScripts` and `@oxwireScriptConfig` advertise the resolved URI.
Rendering either fails if a required value is missing or is not a valid
single path segment.

Laravel selects a path within each domain before checking its methods.
A GET-only literal route such as `/reports/actions` can hide the update
POST in the domain-free route group. In a named domain, a more specific
GET-only route can stop a broader POST from taking over the update. Laravel
does not retry the broader path in that domain.

At startup, Oxwire checks a small, fixed set of sample paths per competing
route, up to 1,024 route records. This catches common shadows, including
literal routes, without trying every possible parameter combination. Passing
startup is not a guarantee that every resolved URL is safe.

Before advertising an update URL, Oxwire checks that the real page host
and resolved path select the Oxwire handler for POST. If they do not, the
page cannot advertise that URL or issue an update snapshot. The incoming
request must still reach the actual Oxwire handler and pass its normal
security checks. Until Laravel exposes a public route matcher, Oxwire
mirrors the framework's dispatch against the registered routes without
running their handlers. See [laravel/rust-framework#860](https://github.com/laravel/rust-framework/issues/860).

Update-route parameters are routing inputs, not proof of access. Strict
binding signs the exact update path and its decoded route parameters.
A mismatch in any snapshot rejects the whole bundle with 419 before
component guards run. Still validate the tenant
in middleware and authorize the component and the records it acts on.

`OxwireConfig::update_path()` returns the configured pattern.
`is_update_route(request)` checks the method and matched route when
available, or the path pattern before routing.
`oxwire::has_livewire_header(request)` checks the header separately.

Setting `script_uri` replaces the default Oxwire bundle route. Add
middleware with `OxwireServiceProvider::script_middleware`. The custom GET
route runs global and supplied middleware, without the web group. It
serves the embedded normal or CSP bundle selected by config, keeps the
script's SRI and CSP nonce, and uses private revalidation so cached
responses cannot bypass route middleware. Published files do not
override the custom endpoint.

## Component lookup

Use `component_aliases` to preserve an old component name after a rename. Targets must
be inventory-registered Rust components. Tags, `oxwire::page_named(name)` and signed
component updates retain the alias as the public name. Pointing an alias at a different
component invalidates its old snapshots. Slash-separated names normalize to
dots. The optional lightning prefix is ignored in names and recognized in discovered files.

Oxwire indexes view-first files at boot in configured roots without following symlinked
descendants. Relative roots must resolve under the app base path. Use an explicit absolute
path for trusted external roots. Within a namespace it never falls back to an unnamespaced root. The catalogue
recognizes `.blade.html` files and multi-file directories with a same-stem Blade view.
Existing Rust components and their aliases still resolve first.

A view-first source defaults to a component with no actions or state. To attach a
compiled Rust component, set the discovered name in `component_view_bindings` with
the registered behavior name as its value. This does not change the discovered
component's public name or default view. Do not put Rust or PHP source in the Blade file.

A file can declare one component-level `@placeholder … @endplaceholder` skeleton.
An explicit component hook takes precedence, then the extracted skeleton, then
`component_placeholder`, then an empty `<div>`. Island skeletons stay in the
original view. The separately rendered skeleton has the declared component fields
and a `params` map containing its mount inputs.

A single file can declare source-level trailing script and style modules. A multi-file
directory uses same-stem `.js`, `.css`, and `.global.css` files. These sources are read
with the catalogue at boot. Restart the app to pick up changes and deletions.
Explicit Rust module declarations win over discovered modules of the same kind.

A provider can add ordered, deterministic resolvers with `resolve_missing_component`.
Resolvers run only after lookup misses and can return an existing Rust component name,
not a file path. Keep their mapping consistent across workers and releases.
For ordinary Blade includes, configure additional unnamespaced directories explicitly
with `BladeEngine::location`.

## Guards and snapshot binding

Binding is opt-in. Set the typed configuration field in the application's
configuration hook.

```rust
.with_config(|config, _| {
    config.section_mut::<OxwireConfig>().bind = BindMode::Session;
})
```

For `BindMode::Strict`, use `OxwireServiceProvider::binding_user::<User>()`
to select the application's Laravel user type. Optionally add
`binding_tenant(|request| ...)`, returning `Result<Option<String>>` with a
stable tenant identifier read from trusted request state. Return an error if
a required tenant is missing. For route-level authentication or tenancy,
register those middleware for replay and capture their extensions on mount
as described in [security](security.md#persistent-middleware-and-component-guards).
Also make the same identity available on the actual POST, for example through
`update_middleware`. A shared update URL still requires the correct trusted
tenant. Changing modes expires snapshots issued in a different mode.
Strict snapshots issued before update parameters were signed also expire.

An app-wide component guard is optional and independent of binding.
Register it on the provider with `default_guard(|cx| Box::pin(check(cx)))`,
where `check` is an async function taking `&mut GuardCx` and returning
`oxwire::Result<()>`. An app-wide guard and a component-specific guard
both have to allow the request.

## Payload limits

| Field | Default | Use |
| --- | --- | --- |
| `oxwire.payload.max_body_bytes` | `1048576` (1 MiB) | Raw update body size. |
| `oxwire.payload.max_components` | `200` | Components in one update. |
| `oxwire.payload.max_calls` | `50` | Action calls per component in an update. |
| `oxwire.payload.max_path_depth` | `10` | Segments in an update path. |
| `oxwire.payload.max_string_bytes` | `1048576` (1 MiB) | Bytes in a decoded string or object key. |
| `oxwire.payload.max_container_entries` | `16384` | Entries in an update or call parameter container. |

The body, component count, calls and path depth limits are independent
`Option<usize>` settings. Defaults are wrapped in `Some`. Set an individual
limit to `None` to disable it, not to zero. Oxwire still checks decoded
value sizes, JSON recursion and render budgets. Above the byte budget,
Oxwire stops reading and returns 413. Other Livewire limit violations
return 500.

`OxwireServiceProvider::on_request` can observe the raw request or transform
the decoded envelope. Oxwire first verifies the incoming bundle, including
any mounted island selections it needs. If a hook changes the envelope,
Oxwire verifies it again before component guards or dispatch. A rewrite that
fails a snapshot or island expiry check is a server error, not a stale-page
response. `on_response` can transform a successful update payload, including
its effects. Both run their callbacks in registration order.

Call `cx.enable_back_button_cache()` to omit the history-cache headers on
the current component response if no sibling needs them, or `cx.disable_back_button_cache()` to request
them. Oxwire does not remove any header your application has set.

## Temporary uploads

| Livewire key | Livewire 4.4.11 default | Oxwire equivalent |
| --- | --- | --- |
| `disk` | `LIVEWIRE_TEMPORARY_FILE_UPLOAD_DISK`, falling back to Laravel's default disk | `disk: None` uses Laravel's default. Set `LIVEWIRE_TEMPORARY_FILE_UPLOAD_DISK` or override the field in your configuration hook. Uploads require a private local or S3 disk. |
| `directory` | `livewire-tmp` | `directory` defaults to `oxwire-tmp`. Keep it dedicated to temporary uploads. |
| `rules` | `required\|file\|max:12288` for each file | Assign a typed `Vec<UploadRule>` to replace the defaults. The default 12 MiB size check can be replaced. Required multipart parts must still be files, and rules on a component field remain additive. |
| `middleware` | Laravel web middleware plus `throttle:60,1` | The default is web middleware plus `requests_per_minute: 60` per IP. `OxwireServiceProvider::upload_middleware` replaces the throttle with app middleware without removing the web or signed-upload checks. Local multipart only. |
| `preview_mimes` | `png, gif, bmp, svg, wav, mp4, mov, avi, wmv, mp3, m4a, jpg, jpeg, mpga, webp, wma` | Same default list. Entries match detected extensions, not the name or MIME type supplied by the browser. The set of formats recognized by Laravel for Rust's detector can differ. |
| `max_upload_time` | `5` minutes to use a signed upload URL | `max_upload_time`, also defaults to 5 minutes (zero falls back to 5). Independent of the one-day file reference lifetime. |
| `cleanup` | `true`, deleting local temporary files older than 24 hours on finish | `true`, sweeping managed local files after a successful finish at most once per minute per app instance. The console cleanup command also respects this flag. S3 uses bucket lifecycle rules. |

These keys are fields on `OxwireConfig::temporary_file_upload`. Oxwire
also sets `max_direct_bytes` to 12 MiB by default, an independent cap on
the bytes it reads back from a staging object when validating a direct upload.

Livewire's `navigate` table is flat here. Legacy model binding is an explicit
wrapper. Automatic morph markers and compiler-generated smart wire keys are not available in the pinned Oxblade version. Use explicit keys and markers where required.

## Tokio runtime and render capacity

Serve `OxwireServiceProvider::router(app)` through Axum so mounts can check the
update route. If you configure a custom multi-thread Tokio runtime, use
`oxwire::build_runtime(builder, max_blocking_threads)` to set and register the
actual blocking pool size. Tokio defaults to 512 blocking threads. Enable Tokio's I/O and time
drivers on the builder. Boot rejects a zero render cap or one that leaves fewer
than `worker_threads + 1` blocking slots free.

Both timeouts must be positive. Waiting renders are admitted in arrival
order. Apps on the same runtime share the in-flight render count and
blocking capacity, even if they configure different admission caps.
They also share one admission queue, so a queued request from an app with
a lower concurrency cap can delay requests from an app with a higher cap.

Each admitted request holds one permit. Children reuse it. Waiting requests do
not block a thread, and a 503 from admission means no component code ran. Await
blocking code through `oxwire::spawn_blocking` in hooks. A blocking job still
counts against capacity if its render times out before the job exits. Set
statement and connect timeouts on database and other drivers whose internal
blocking work is not visible to Oxwire.

Each admitted page or update bundle starts a fresh Blade budget. The parent,
layout, nested components and every component in an update bundle spend from
the same output, iteration and collection-expansion allowances. Intermediate
Blade output counts even if it is later discarded. Oxwire also caps the final
HTML and encoded stream frames separately.

To opt in, start with 1,073,741,824 work units, available as
`oxwire::RECOMMENDED_WORK_LIMIT`.

```rust
.with_config(|config, _| {
    config.section_mut::<OxwireConfig>().work_limit = Some(oxwire::RECOMMENDED_WORK_LIMIT);
})
```

Evaluation work measures engine operations, not elapsed time or the cost of
application callbacks. Leaving the setting unset keeps work unlimited without
disabling the other limits. Tighter limits set on the Blade engine still apply.

For a Blade view rendered in a lifecycle hook or action, call
`oxwire::render_hook_view(&view)` so it spends from the same allowance.
Laravel's ordinary `View::render()` does not accept a request budget. Hook views
cannot mount Oxwire tags or capture Oxwire effects. During a page render,
`@oxwireStyles` or `@oxwireScripts` in a hook view claims that asset for the
page, as in Livewire. This happens even if you discard the returned HTML.
Keep these directives in the layout when the hook view is not part of the
final page.

Blade budget exhaustion returns 413 before the response is committed. Template
limits such as source size, directive expansion and structural nesting are
logged as server errors and return 500 before commitment. A committed stream
ends with a clean EOF and no final update. A deadline still returns 504 before
commitment.

Current-thread runtimes fail at the first render. `LocalSet` hosts cannot be
detected and may panic inside Tokio. Serving from a blocking job, sharing the
pool with unrelated long-running work, and blocking synchronously in hooks
are unsupported. The render deadline cannot interrupt synchronous Blade or
a hook that does not yield. It rejects the response when control returns.

Use a plain `#[test]` and wrap the test body with
`oxwire::test::run(async { /* boot and exercise the app */ })`. It builds a
supported runtime and drives the test from a spawned request task.

## Console scaffolds

Run the following through your app's Laravel console. Here `cargo run --`
passes each command to the app.

```shellscript
cargo run -- make:oxwire status-card
cargo run -- oxwire:make pages::reports.summary --mfc --js --css --test
cargo run -- oxwire:convert pages::reports.summary --sfc
cargo run -- make:oxwire summary-total --class --test
```

By default, the generator makes a single-file Blade component under the first
configured component location. For namespaced components it uses that
namespace's root. `--emoji=false` drops the lightning prefix. `--mfc` creates a
same-stem view directory and can add JS and CSS sidecars. Use `--test` on an
existing scaffold to add its smoke test without rewriting it. For
`--class` include the generated Rust module in the app. Use `--inline`
to embed a compiled component's view rather than creating a separate file.

| Field | Default | Use |
| --- | --- | --- |
| `oxwire.make_command.kind` | `MakeFormat::Sfc` | Generator format. Livewire calls this key `type`. |
| `oxwire.make_command.emoji` | `true` | Lightning prefix for generated view-first components. |
| `oxwire.make_command.with.js`, `.css`, `.test` | All `false` | Optional JS and CSS sidecars for multi-file components and optional Cargo test. |
| `oxwire.class_path` | `src/components` | Root for compiled Rust component scaffolds. |
| `oxwire.class_view_path` | `resources/views/livewire` | Filesystem path for compiled component view scaffolds. Separate from the `view_path` lookup prefix. |

`oxwire:convert` toggles between view-first formats unless you pass `--sfc` or
`--mfc`. It keeps the lightning prefix unless you override it, moves component
modules and adjacent test files, and leaves unrelated files alone.
`--to inline` and `--to separate` switch the view declaration of native Rust
scaffolds without translating their Rust logic.

Run generators and conversion only in a trusted project directory. Keep
source, destination and staging entries stable until the command finishes.
Cleanup relies on exclusive access to the staging directory and a stable
parent. A concurrent rename can make a recovery path stale or cause cleanup
to remove a different empty directory.

Conversion stages an old view or sidecar in a private directory and checks its
identity there before deleting it. If a replacement is already visible,
cleanup leaves it in place and warns. If it detects a replacement after the
move, it reports the recovery path instead of overwriting the original name.
Conversion installs the new files before cleaning up the old ones. If an
install fails and rollback retains a file, the command prints the recovery path
along with the install error. Component discovery ignores the reserved
`.oxwire-cleanup-*` entries, so a private recovery directory does not hide
other components.

- `oxwire:form signup` writes a Rust form. `oxwire:attribute track-updates`
  writes a native lifecycle feature that you can attach with
  `#[oxwire::component(features(TrackUpdates))]`.
- `oxwire:layout` writes the configured component layout. Pass `--stub compact`
  to select `stubs/oxwire/compact/layout.blade.html`.
- `oxwire:stubs` exports the templates under `stubs/oxwire` for customization.
- `oxwire:config` writes `config/oxwire.rs`. Include it as a module in your
  application, then pass its configuration function to the application builder.
  For example, from `src/main.rs` use `#[path = "../config/oxwire.rs"] mod oxwire_config;`
  and `Application::configure().with_config(oxwire_config::configure)`.
- `oxwire:publish` writes the config and pagination views. Use `--config`,
  `--pagination` or `--assets` to publish only that group.

Publishers, layout, form and feature generators preserve existing files unless
you pass `--force`. Conversion refuses ambiguous source names and existing
destinations. The console tools run on Unix and write only within the application
directory, without following symlinks. You can still configure external catalogues
for reading at runtime. Conversion never translates PHP classes into Rust.
