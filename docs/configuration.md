# Configuration

Set Oxwire options through Laravel's typed configuration section and use the defaults below when deciding which values to change.

Change `config.section_mut::<OxwireConfig>()` in your
`Application::configure().with_config(...)` hook.
The dotted names below describe fields, not environment variable names.

## Adapter

| Field | Default | Use |
| --- | --- | --- |
| `oxwire.path` | `"/oxwire"` | Default update, upload, preview and component module endpoint prefix. |
| `oxwire.update_uri` | `None` | Optional literal update path, such as `Some("/account/actions".into())`. |
| `oxwire.view_path` | `"oxwire"` | Default component view prefix. |
| `oxwire.component_locations` | `resources/views/components`, `resources/views/livewire` | Ordered roots for the view-first component catalogue. |
| `oxwire.component_namespaces` | `layouts`, `pages` under `resources/views` | Roots for named catalogues, such as `pages::inbox`. |
| `oxwire.component_aliases` | Empty | Public alias to registered Rust component name. |
| `oxwire.component_layout` | `"layouts::app"` | Default full-page layout. |
| `oxwire.release` | `"a"` | Deployment identifier. Change it to expire old snapshots. |
| `oxwire.bind` | `BindMode::Off` | Snapshot binding mode (`off`, `session`, or `strict`). |
| `oxwire.csp` | `false` | Use Livewire's CSP bundle. |
| `oxwire.inject_assets` | `true` | Inject styles and scripts into qualifying HTML documents. |
| `oxwire.show_progress_bar` | `true` | Show the navigation progress bar. |
| `oxwire.progress_bar_color` | `"#2299dd"` | Navigation progress bar color. |
| `oxwire.render_on_redirect` | `false` | Render before returning a redirect effect. |
| `oxwire.max_mounts` | `200` | Total mounts in a request, including nested mounts. |
| `oxwire.max_mount_depth` | `10` | Maximum nested mount depth. |
| `oxwire.concurrent_mounts` | `8` | Maximum simultaneous mount invocations. |
| `oxwire.max_output_bytes` | `8388608` (8 MiB) | Aggregate rendered HTML budget. |
| `oxwire.discovery_budget` | `PerRender` (`"per_render"`) | Give each discovery render its own Blade limits. |
| `oxwire.max_download_bytes` | `10485760` (10 MiB) | Maximum unencoded download bytes in one response. |
| `oxwire.payload` | `Limits::default()` | Update envelope limits below. |
| `oxwire.temporary_file_upload` | `UploadConfig::default()` | Temporary file settings below. |

With a custom `update_uri`, only that path handles updates. Oxwire advertises
it in both its script tag and script config. Add route-specific middleware
with `OxwireServiceProvider::update_middleware`. The update route still uses
the web group and requires the Livewire header and a JSON media type.

Use `OxwireConfig::update_path()` to read the resolved path and
`is_update_route(request)` to check the method and path. The
`oxwire::has_livewire_header(request)` helper checks header presence separately.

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
Rendering those entries is separate from catalogue discovery. Existing Rust components and
their aliases still resolve first.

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
Changing modes expires snapshots issued in a different mode.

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
the decoded envelope. Oxwire validates the transformed envelope again
before verification. `on_response` can transform a successful update payload,
including its effects. Both run their callbacks in registration order.

Call `cx.enable_back_button_cache()` to omit the history-cache headers on
the current component response if no sibling needs them, or `cx.disable_back_button_cache()` to request
them. Oxwire does not remove any header your application has set.

## Temporary uploads

| Field | Default | Use |
| --- | --- | --- |
| `oxwire.temporary_file_upload.disk` | `None` | Use Laravel's default disk unless set. |
| `oxwire.temporary_file_upload.directory` | `"oxwire-tmp"` | Dedicated temporary prefix. |
| `oxwire.temporary_file_upload.rules` | `File`, `MaxKilobytes(12288)` | Checks applied to all uploads. |
| `oxwire.temporary_file_upload.requests_per_minute` | `60` | Multipart requests per client IP per minute. |
| `oxwire.temporary_file_upload.preview_mimes` | `png, gif, bmp, svg, wav, mp4, mov, avi, wmv, mp3, m4a, jpg, jpeg, mpga, webp, wma` | Previewable detected extensions. |
| `oxwire.temporary_file_upload.max_upload_time` | `5` | Lifetime in minutes for signed upload ingress. |
| `oxwire.temporary_file_upload.max_direct_bytes` | `12582912` (12 MiB) | Maximum bytes read from a staged direct upload. |
| `oxwire.temporary_file_upload.cleanup` | `true` | Let the cleanup command remove expired local files. |

These tables list the fields of the current public configuration structs.
Livewire's `navigate` table is flat here. Choose a pagination theme per
view. Legacy model binding is an explicit wrapper. Global component
locations, a default placeholder, automatic morph markers and smart wire keys are not configurable.

## Discovery budget

`OxwireConfig::discovery_budget` currently supports only
`DiscoveryBudget::PerRender` (`"per_render"`). Each discovery render gets
its own Blade budget. For a recorded route, the initial render uses the
Blade engine's defaults. Component discovery renders use the response
limits, capped by the engine's settings. Oxwire still enforces the request's
mount count, mount depth, and aggregate output limits. Engine work during
discovery can therefore reach roughly `max_mounts` times the per-render
limits, plus the outer views. The final pass shares one response budget.
This is interim until oxblade's WP62 shared discovery budget is available.
