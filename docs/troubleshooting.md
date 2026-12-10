# Troubleshooting

Diagnose HTTP update status codes, 419 snapshot expirations, router and runtime misconfiguration, persistent middleware gaps and script errors in Oxwire.

## Update endpoint status codes

Every browser interaction posts to Oxwire's update endpoint (`POST /livewire/update` by default). Use the status code to pinpoint which stage rejected the request:

| Status | Stage | Typical cause and fix |
| --- | --- | --- |
| `401` | Replay / guard | Unauthenticated request on an `Authenticate` route or `require_auth::<User>()`. Redirect or prompt for login. |
| `403` | Component guard / `#[authorize]` | Policy or guard denied access on the current principal or loaded model. Verify user permissions and replay middleware. |
| `404` | Ingress / route replay / `Model<T>` | Missing `X-Livewire` header or JSON media type, malformed JSON/edit path, original page route changed or missing from the route table, or a `Model<T>` key did not resolve. |
| `413` | Budgets / limits | Body exceeded byte limit, component/call/path depth budget exceeded, lazy slot budget exceeded, validation path budget exceeded, or `oxwire.work_limit` exhausted. |
| `419` | CSRF / snapshot / binding | Missing/expired session or CSRF token, tampered or malformed snapshot signature, `BindMode::Session`/`BindMode::Strict` mismatch, unknown component, stale release or stale island selection. |
| `429` | Failure quota / upload rate limit | Client exceeded the snapshot signature failure quota or temporary upload / S3 signing rate limit. |
| `500` | Setup / runtime / action | Router was built with `app.into_router()` instead of `OxwireServiceProvider::router(app).await`, missing render admission/Tokio runtime setup, direct call to a lifecycle hook, or unhandled action error. |
| `503` | Admission | Waiting for a render admission permit timed out under load. Tune concurrency or reduce per-request Blade work. |
| `504` | Render deadline | Component update exceeded the configured render deadline before committing the response. |

## Common issues and fixes

### Every update returns `500` after mounting a page

**Symptom:** Initial GET pages render components, but clicking any `wire:click` button returns `500`.

**Fix:** Check two startup requirements:
1. Build the Axum router with `OxwireServiceProvider::router(app).await` rather than `app.into_router()`. Oxwire's wrapper gives the update handler the finished route table needed to replay original-page authorization.
2. Build the Tokio runtime with `oxwire::build_runtime(builder, capacity)` (or configure render admission as documented in [Configuration](configuration.md#tokio-runtime-and-render-capacity)).

### Browser prompts "This page has expired" (`419`) on the first click

**Symptom:** Submitting a form or clicking an action triggers a `419` response immediately.

**Fix:**
- Set a stable `APP_KEY` across restarts and application nodes so snapshot MAC signatures verify.
- Serve the page route through the `web` middleware group with sessions and CSRF enabled.
- If `OxwireConfig::bind` is `BindMode::Session` or `BindMode::Strict`, verify the browser received a session cookie before the update and (in strict mode) that the same authenticated user and trusted tenant resolver run on both the POST update and the replayed page request.
- If the app uses islands and restarted with changed templates, reload the page so the browser picks up the new island selection checksum.

### Request extensions or custom auth middleware are missing during updates

**Symptom:** Route middleware ran on the initial GET request, yet an action or component guard cannot see the authenticated guard, tenant, or request extension during `POST /livewire/update`.

**Fix:** Oxwire only replays allowlisted middleware on updates:
- Built-in replay covers `Authenticate`, `RequireVerifiedEmail` and `RedirectIfAuthenticated`.
- For typed guards (`Authenticate::via::<G>()`), register `PersistentMiddleware::guard::<G>()`.
- For custom policy middleware, register `PersistentMiddleware::authorize::<M>(check)` on `OxwireServiceProvider::persistent_middleware`.
- For app-owned request extensions, implement `ReplayExtension` and register `OxwireServiceProvider::replay_extension::<T>()`.
- For components embedded inside a Blade view with a component `guard`, place `CaptureGuardContext` after the route middleware that populates the extensions.

### Component script fails to compile or load with an `export` error

**Symptom:** Compiling a `#[oxwire::component(script = "...")]`, inline `<script>` block or sidecar `*.js` file fails saying top-level `export` declarations are rejected.

**Fix:** Oxwire wraps component scripts inside `export function run($wire, $js) { ... }` and hoists static `import` statements above `run`. Remove top-level `export` statements from the component script; put reusable module exports in a separate static JavaScript file and `import` them from the component script.

### Browser write to a property fails or is rejected

**Symptom:** Updating a `wire:model` input returns an error or leaves the property unchanged.

**Fix:** Check property rules in [Properties](properties.md):
- Fields with `#[locked]` reject browser writes to the field and all descendants.
- Clearing a numeric or backed-enum field requires `Option<T>` in Rust; clearing a non-optional number fails.
- 64-bit integers outside JavaScript's safe integer range (`±(2^53 - 1)`) require `#[wire(as_string)]`.
- Replacing a `Vec` whose elements contain `#[locked]` fields requires `#[wire(key = "id")]` on the element type.

### Public `#[on("...")]` listener is callable directly by clients

**Symptom:** Security review flags that a browser can invoke an event listener method by name even without the event firing.

**Fix:** In Livewire 4.4.11 (and Oxwire), `pub` `#[on("...")]` methods are callable as actions. Remove `pub` to keep the listener event-only (an Oxwire extension that checks the active event name), or add `#[authorize(...)]` to protect both entry points.

### Livewire JavaScript fails to start or mounts twice

**Symptom:** Clicking `wire:click` does nothing, or every click fires twice.

**Fix:**
- Complete HTML pages with mounted components receive the CSS and bundle automatically; do not also manually import and start a second Livewire or Alpine instance.
- If placing assets manually, use `@oxwireStyles` in `<head>` and `@oxwireScripts` (or `@oxwireScriptConfig` when loading the pinned bundle yourself) before `</body>`.
- When using `oxwire:publish-assets` after an upgrade, pass `--force` so the static copies in `public/vendor/oxwire` match the pinned server version.
