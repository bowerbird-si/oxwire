# Embedding oxwire in an existing app

Mount Oxwire under an existing app path, keep your host in charge of the browser session, and use the same routes and credentials in HTTP tests.

## Send a raw update request

Use `oxwire::test().call(...)` when you only need to exercise a component.
When your fixture sends HTTP through the host router, mount a real page
first. Keep its cookies and read the CSRF token from the script's `data-csrf`
and the signed snapshot from the component's `wire:snapshot`. Use the decoded
HTML attribute values. The snapshot is a JSON **string** in the envelope,
not a nested JSON object. Forward its contents unchanged.

```rust
use oxwire::{Limits, UpdateRequest};
use serde_json::json;

fn update_body(csrf: &str, snapshot: &str) -> String {
    json!({
        "_token": csrf,
        "components": [{
            "snapshot": snapshot,
            "updates": {},
            "calls": [{
                "method": "apply_filters",
                "params": ["approved"],
                "metadata": {}
            }]
        }]
    }).to_string()
}

// This only checks framing. The HTTP handler would require a real signed snapshot.
let body = update_body("fixture-token", "fixture-snapshot");
assert!(UpdateRequest::parse(body.as_bytes(), &Limits::default()).is_ok());
```

POST these bytes to the advertised update URI with `Content-Type: application/json`,
`X-Livewire: 1` and the session cookie. Each call has a `method`, `params` and
optional `metadata`. Do not send `path`. The current client does not send it,
and unrecognized framing fields produce a generic 404 so the endpoint does
not disclose parser details. The header does not authenticate a caller.
A stock CSRF `TokenMismatch` rejection on the update endpoint produces 419 with `X-CSRF-Error: token-mismatch` before framing is checked (Oxwire maps Laravel for Rust 0.3's 403 `TokenMismatch` response to 419 while preserving that header so the unchanged Livewire client prompts to reload).

## Keep the host in charge of the session

If you already use Laravel's web session, use it for the page and update.
If a separate host owns the session, keep its cookie as the only browser
session cookie. Resolve it on both mount and update. Bridge only the values
the inner Laravel app needs from the trusted, server-side host session.

1. For an update, read the body within a size limit and verify the submitted
   JSON `_token` with the host's normal CSRF check. Forward the original bounded
   bytes and Livewire header after that check. Seed the inner session with the
   server's expected token, **never** the raw submitted token. Keep Laravel's
   web group so that it independently checks CSRF before Oxwire handles the
   update.
2. Seed Laravel before its `StartSession` middleware. In Laravel for Rust 0.3,
   import `SessionSeed` from `laravel_http::session`, using the direct
   `laravel-rust-http` dependency. Seed only server-derived values, and don't
   forward an independently supplied Laravel session cookie. The next example
   shows the token and binding portion of that bridge.
3. After the inner request, save the allowlisted session projection back to
   the current host session and discard the inner session's `Set-Cookie`.
   Read the Laravel session inside the inner web pipeline, after
   `StartSession` has run. In `BindMode::Session` or `BindMode::Strict`,
   preserve Oxwire's `_oxwire_bind` value exactly. Do not copy the whole inner
   session or store the binding in a client-readable cookie. If your app also
   uses Laravel session-backed data, explicitly allowlist what it needs.
4. Enable `BindMode::Session` as shown below. This ties each signed snapshot
   to the session binding, so a valid signature alone does not let a snapshot
   from a previous session pass. Discard the projection when the host
   invalidates or replaces the session, logs out, or changes the authenticated
   identity. Do not let an in-flight request write the old projection into the
   replacement session. Only a fresh mount can create a new binding. An update
   with the old snapshot fails even if the request has the new session's valid
   CSRF token. Binding does not replace CSRF checks or route authorization.

```rust
use axum::{body::Body, http::Request};
use laravel::session::Session;
use laravel_http::session::SessionSeed;
use serde_json::{Map, Value};

fn seed_inner(request: &mut Request<Body>, expected_csrf: &str, host_binding: Option<String>) {
    let mut trusted = Map::new();
    trusted.insert("_token".into(), Value::String(expected_csrf.into()));
    if let Some(binding) = host_binding {
        trusted.insert("_oxwire_bind".into(), Value::String(binding));
    }
    request.extensions_mut().insert(SessionSeed(trusted));
}

fn binding_to_persist(session: &Session) -> Option<String> {
    session.get("_oxwire_bind")
}
```

To make app-owned context available to replayed route policies, register its
type on the provider. The host should populate it from current, validated
request context before calling the inner router. Unregistered extensions
stay absent. The replay receives a clone from the actual update, not the
mount or the snapshot. Registration does not replace authorization or
enable replay for unlisted route middleware. Implement `ReplayExtension`
for your own type. Rust's orphan rules prevent opting framework types such
as route-match metadata into replay.

```rust
use oxwire::{OxwireServiceProvider, ReplayExtension};

#[derive(Clone)]
struct ActorContext {
    account_id: u64,
}

impl ReplayExtension for ActorContext {}

let provider = OxwireServiceProvider::default().replay_extension::<ActorContext>();
```

## Route the client and modules under the same prefix

Use the public paths in the inner router's configuration. If the outer
router strips the prefix, restore the configured path before forwarding.
Use the configured, trusted application origin for the inner request, not
an unchecked incoming Host header.

```rust
use oxwire::{BindMode, OxwireConfig};

fn configure_wire(config: &mut OxwireConfig) {
    config.path = "/settings/wire".into();
    config.update_uri = Some("/settings/wire/actions".into());
    config.script_uri = Some("/settings/wire/client.js".into());
    config.csp = true;
    config.bind = BindMode::Session;
}

let mut config = OxwireConfig::default();
configure_wire(&mut config);
assert_eq!(config.update_path(), "/settings/wire/actions");
assert_eq!(config.bind, BindMode::Session);
```

Call `configure_wire(config.section_mut::<OxwireConfig>())` from the
application's `with_config` callback. Forward the update POST and the script
GET, including its version query. Also forward module GETs at
`/settings/wire/js/{filename}` and `/settings/wire/css/{filename}`. If your
components use `#[upload]`, also forward `POST /settings/wire/upload` and
`GET /settings/wire/preview/{filename}` with their full query strings (which
carry the route signature and upload ticket), configure a private temporary
upload disk, and set
`config.temporary_file_upload.session_binding = UploadSessionBinding::SessionBinding`.
With `UploadSessionBinding::SessionBinding` (under `BindMode::Session` or
`BindMode::Strict`), Oxwire scopes upload tickets, handles and previews to a
SHA-256 digest of the seeded `_oxwire_bind` secret and CSRF token (plus the
authenticated user in `Strict` mode) rather than the inner request's ephemeral
session ID, so seeded hosts do not need to share Laravel session cookies for
uploads. The script tag advertises the update URI
and the module base independently. Changing just `script_uri` does not move
your update, upload or module routes.

For CSP, have the host generate one fresh nonce per HTML response. Use that
same value in the outer CSP header and pass it to the inner request as a
trusted extension. Install middleware before rendering in the Laravel
pipeline to set the request's view nonce. The injected Oxwire script and
style tags read it from that view context. If you place the directives
yourself, don't supply a different nonce.

```rust
use laravel::http::{Middleware, Next, Request, Response};

#[derive(Clone)]
struct HostNonce(String);

struct ApplyHostNonce;

impl Middleware for ApplyHostNonce {
    async fn handle(&self, request: Request, next: Next) -> oxwire::Result<Response> {
        if let Some(nonce) = request.extension::<HostNonce>() {
            laravel::view::use_csp_nonce(&nonce.0);
        }
        Ok(next.run(request).await)
    }
}
```

The host sets `Content-Security-Policy` on the outer response, for example
`script-src 'nonce-<nonce>' 'strict-dynamic'; style-src 'self' 'nonce-<nonce>';
connect-src 'self'`, with the generated value substituted in both places.
Keep any additional directives your host needs. Use the CSP bundle and
the provider's matching script bytes so the emitted integrity hash applies.
Check a mount, update, script GET and real module GET through the mounted
router. See [the client guide](client.md) for asset placement options.

## Share a signing key and a runtime

Set a stable, valid `APP_KEY` for the Laravel app and share it across workers
and restarts. Oxwire derives its snapshot signing key from Laravel's encrypter.
An unset key is a boot error unless the host explicitly supplies one in the
Laravel configuration. A host-provided random fallback is for a
single-process embed only. Its snapshots expire when that runtime's app
is recreated with a new key and cannot be shared with another worker.
The key is separate from the per-session binding projection.

Build the router with `OxwireServiceProvider::router` and serve it on the
same multi-thread Tokio runtime used for boot. Use Laravel's normal launcher
or `oxwire::build_runtime` with a multi-thread builder for a custom host.
Current-thread runtimes are rejected before the first render. If an existing
Tokio test needs to stay current-thread, let the Oxwire test harness own the
router and its requests on a separate runtime.

```rust
use axum::{body::Body, http::Request};
use laravel::Application;
use oxwire::OxwireServiceProvider;
use tower::ServiceExt as _;

// Call from the existing async test. Create the app but do not boot it first.
async fn mount_from_current_thread(
    app: Application,
    request: Request<Body>,
) -> oxwire::Result<axum::response::Response> {
    tokio::task::spawn_blocking(move || {
        oxwire::test::run(async move {
            let router = OxwireServiceProvider::router(app).await?;
            Ok(router.oneshot(request).await.unwrap_or_else(|never| match never {}))
        })
    })
    .await
    .map_err(|error| laravel::Error::new(500, error))?
}
```

For an update test, boot once inside that harness and use the same router for
the mount and subsequent POSTs. Keep session, replay middleware and key
configuration identical to the embed you are testing.
