# Security

Authorize protected operations with the current request and treat every browser argument and component field as untrusted input.

A signed snapshot proves that the server wrote it. It does not prove that
the current user can still act on the data. A record may have been deleted,
or the user's role may have changed since mount. Load the current record,
check ownership and authorize the action before changing anything.
Validate inputs even when the form or button constrains them in the browser.

## Locked state

Use `#[locked]` to prevent browser writes at any depth under a field.
A write to a sibling such as `form.city` can succeed beside a locked
`form.owner`. A whole `form` write may omit a protected field or echo
its current value, but changing it rejects the write. A keyed list can
reorder existing entries without letting the browser change their
identities or protected fields. Unkeyed lists and maps with protected
descendants reject whole replacements.

Locking is not authorization or encryption. Snapshot state is visible
to the browser. Use server storage for secrets, and use `#[wire(skip)]`
for server-only fields that do not need to survive requests.

## JavaScript in attributes

Blade's `{{ … }}` escapes HTML. A `wire:click` or `x-on:click`
attribute contains JavaScript, and the browser decodes HTML entities
before evaluating it. Quoting an HTML-escaped name inside that expression
is not sufficient. Pass an ID or use `@js` to emit a JavaScript value.

```blade
<button wire:click="select(@js(name))">Select</button>
```

Do not add quotes around the result of `@js`. Never insert user input
as code in `cx.js` or return it as a `#[js]` action body.

## Persistent middleware and component guards

Oxwire verifies the snapshot and matches its signed page origin against
the current route table. A missing route or a changed URI template or
domain returns 404. Built-in replay covers Laravel's `Authenticate`,
`RequireVerifiedEmail` and `RedirectIfAuthenticated`. Register typed
request guards using `PersistentMiddleware::guard::<G>()` for routes
using `Authenticate::via::<G>()`.

For application policy middleware, add
`PersistentMiddleware::authorize::<M>(check)` to
`OxwireServiceProvider::persistent_middleware`. Implement
`PersistentPolicy` for checks that need to return a response.
Replay is keyed by middleware type. Use distinct types for distinct
policy settings, or derive the setting from the matched route in the
check. Unlisted route middleware is skipped. Use
`OxwireServiceProvider::set_persistent_middleware` to replace the entire
allowlist, including the built-ins. Replay follows the page route's
middleware order, not the allowlist registration order.

Middleware added via `update_middleware` runs on the real update request,
not during original-route replay. A custom update path replaces the
default, so clients cannot choose the original path to skip this middleware.
The header signal is not authentication.

A replay check reads the current user, session and matched route
parameters. The page handler does not run again, and its body and query
string are not replayed. Load bound records with `request.model::<T>(name)`
when their continued existence matters. If you use explicit scoped or
unscoped route model binding, mirror the page setting with
`OxwireServiceProvider::binding_scope`. Action context extractors see
the update request, not the rebuilt page request.

By default Oxwire does not carry arbitrary request extensions into replay.
Implement `ReplayExtension` for each app-owned type and register it with
`OxwireServiceProvider::replay_extension::<T>()`. Rust's orphan rules prevent
apps from implementing the trait for framework types.
The value is cloned from the current update request, not the page mount
or the snapshot. An extension missing on the update stays missing on replay.
Register only trusted context produced by your server. Do not register body,
transport or route-match state. Derive or revalidate identity on every update,
and still apply the original route's authorization checks.

The request and response hooks are trusted application code. Do not copy
untrusted input into HTML effects or weaken a gate from a request hook.
Request hooks never bypass snapshot authentication or replay.

Action-specific authorization runs before executing the action or its
interceptor. Use `#[authorize(check, id)]` to pass the already decoded
`id` to a policy function taking `(&mut Cx, &Id)`. Policies run in declaration
order. Use `cx.authorize(Policy::ability, args)` for a typed Laravel gate.

Use a component guard to deny access before component models load or any
component hook or render runs. A guard runs on initial mount, including
lazy placeholders, and on every update after persistent middleware.

Set `guard = can_view_project` in the component attribute to call an async
function taking `&mut GuardCx` and returning `oxwire::Result<()>`.
For example, the [component guard fixture](../crates/oxwire/tests/security.rs)
authenticates the user and passes the signed project key to a policy.

`key_of` reads a
top-level model field without loading it. On update the key is signed.
On mount, supply the key in an explicit server-selected prop if the guard
needs it. A guard cannot read an identity that the component's mount hook
only assigns later. Use Laravel's matched route parameters for a full-page
guard when the key is in the route.

`GuardCx::request()` exposes the bodyless request and `page_url()` gives
the original origin and path. Full-page handlers capture route middleware
state automatically. For a component embedded in a Blade view, put
`CaptureGuardContext` after route middleware that sets the request
extensions used by the guard. On updates, register that middleware for
persistent replay so it resolves the current values again.

A 403 denial produces Livewire's normal error dialog. Missing login through
`require_auth::<User>()` gets Laravel's normal login redirect or 401.
Use `OxwireServiceProvider::default_guard` for an optional app-wide check
that runs before a component's own check. Continue to authorize each
protected action and listener against the current data and principal.

## Session binding

The default `off` mode preserves Livewire behavior. Set `OxwireConfig::bind`
to `BindMode::Session` (recommended when opting in) to reject snapshots
from another session with 419. The session keeps a private binding secret
across ID and CSRF regeneration, so logging in does not expire the page.
Invalidating the session drops the secret and expires its snapshots.

`BindMode::Strict` additionally checks the resolved user ID and the
tenant ID returned by the optional provider tenant resolver. Configure the
provider with the application's authentication user type. A login, user
switch, or tenant switch expires pages carrying the old identity. The
snapshot also signs the exact update path and its decoded route parameters.
Oxwire checks the actual POST identity against every snapshot, then replays
the original page authorization and checks its identity. Any mismatch rejects
the bundle before component guards, hooks, or actions run. Supply the trusted
tenant on both the actual POST and the page, including replay. See
[configuration](configuration.md#guards-and-snapshot-binding).

Binding does not prevent replay of an older snapshot within the same
session and identity. Authorize actions and make one-shot side effects
idempotent. Laravel's cookie session driver cannot revoke a copied older
cookie on the server. An old cookie and its matching snapshot may still
work until the cookie expires. Use a server-side driver for revocation.
Two tabs that already share a session cookie can initialize the binding
concurrently. Requests sent before any session cookie is issued cannot be
identified as the same session.

## Update endpoint

The update response producer starts before the application middleware.
The order matters when more than one check could reject an update.

1. Prepended application global middleware can run before Oxwire ingress
   and return its own response. A matched update needs the provider's
   router (500 if missing). Ingress requires
   the Livewire header and a JSON media type (404). It reads the body within
   the byte limit (413) before the web session and CSRF check (419 on the update
   endpoint, mapped from Laravel for Rust 0.3's 403 `X-CSRF-Error: token-mismatch`
   while preserving the header; 403 on `/oxwire/upload`).
   Custom update middleware runs after CSRF and can return its own response.
2. The handler checks the client's snapshot failure quota (429), then parses
   the envelope. Malformed input returns 404, or 500 for a bad call shape in
   debug mode. This includes edit-path syntax: a malformed browser edit
   path returns 404 here, before signature verification. Decoding budgets
   return 413, including the configurable component count, per-component
   call count and path depth limits.
   Ingress turns a 400 for invalid JSON into 404 on the way out.
3. The handler waits for render admission (503 on timeout). This is before
   signature verification. Once admitted, the render deadline applies
   (504 on timeout before the response is committed). Missing admission
   setup or the wrong Tokio runtime returns 500.
4. Oxwire authenticates each snapshot and, in strict mode, checks its
   signed update path and route parameters against the actual POST (419).
   Bad signature framing or a bad signature returns 419 and counts against
   the failure quota. A malformed signed snapshot also returns 419.
   Once those checks pass for the bundle, Oxwire checks the signed origin
   (404 on mismatch). It then resolves each component name and checks
   release and binding-mode compatibility (419 for an unknown component
   or mismatch). Application name resolvers can run here, before binding
   or page authorization. They get an authenticated name, not an
   authorized request.
5. Oxwire checks the actual POST binding for every snapshot (419 on
   mismatch). Strict mode resolves the user and trusted tenant. Then, in
   bundle order, Oxwire checks each pending lazy resume (419 if invalid),
   rematches and authorizes the original page route, and checks strict
   binding again against the replayed request (419). A missing or changed
   route returns 404. Prepended global middleware can run again before the
   replay branch. Replayed route middleware can return its own response.
6. Oxwire validates bundle relationships (419), pins every signed island
   occurrence and checks lazy island grants and their ancestry (419 if
   invalid). It computes parent-first order (419 for a cycle), checks
   [island selections](islands.md#view-registration-and-worker-restarts)
   (419 if stale), removes intended grants from working memo copies, and
   reserves those grants (419 if no longer available).
7. Oxwire checks that each JSON action being called is in both the
   snapshot's signed JSON and async action lists (419 if missing). It
   checks each browser edit path again and the depth of each path and
   value together (500 if too deep).
8. Request hooks run once and can return an application error. If they
   rewrite the envelope, Oxwire parses it again and repeats preflight.
   It can reuse unchanged route authorization. A 419 error from repeated
   preflight becomes 500. An original 419 stays 419.
   Middleware responses and other errors keep their status.
9. Oxwire checks built-in integer ranges and typed list indices for the
   final bundle without calling application code (419 on failure).
   It then processes each component in order, with parents before dependent
   children. The default guard runs before the component guard under the
   authorized request context. A denial normally returns 403. Both guards
   run before deferred shape and value checks, state decoding and model
   loading. A missing model returns 404. After decoding it can skip an
   unchanged reactive child. Otherwise it runs lifecycle hooks, applies
   browser edits, spends reserved island grants before dispatching calls,
   renders and signs the next snapshot. A pending lazy render decodes its
   slot bodies from the authenticated memo at render time. A corrupt or
   old-format record returns 419. A slot that exceeds the budget returns
   413. Validation charges the concrete path count and UTF-8 bytes before
   copying paths, across rules, forms and components in the admitted
   request. Exhaustion returns 413, including in a JSON action. Neither
   limit can override a guard denial. A later error does not
   roll back earlier writes.
10. Oxwire clears newly flashed values if no component redirected. It
    assembles the response in the original bundle order, runs response
    hooks and applies cache headers. The middleware unwinds before the
    final payload is sent. A response hook can return an application error.

See the [full update sequence](../design/parity.md#bundle-admission-and-component-order)
for the lifecycle, rendering and response steps.

The stock client prompts for a reload on 419. Other failures use its normal
error dialog. An ordinary action denied by policy usually returns 403, a
missing model returns 404, and a direct lifecycle method call returns 500.
An action's validation errors normally return 200 with the component error
bag. A `#[json]` action can return a call-local error status or validation
errors inside a successful HTTP response.

Request-wide budget exhaustion prevents Oxwire from starting the next
application callback. A streaming update can return 413 only before its
first frame commits the response. After that, the stream closes without a
final update. See [render capacity](configuration.md#tokio-runtime-and-render-capacity)
and [streaming](streaming.md).

## Uploads

Use private temporary storage, limited upload rules and a dedicated
prefix. Local ingress requires a signed URL and is rate limited. By default
(`UploadSessionBinding::SessionId`), temporary upload tickets, file handles,
previews and S3 upload rate limits are scoped to Laravel's storage session ID.
When `temporary_file_upload.session_binding` is set to
`UploadSessionBinding::SessionBinding` (requiring `BindMode::Session` or
`BindMode::Strict`), Oxwire instead scopes upload tickets, file handles,
previews, storage seals and S3 upload rate limits to a SHA-256 digest of the
session's `_oxwire_bind` secret and CSRF token (plus the resolved authenticated
principal in `BindMode::Strict`). This supports cookie-free `SessionSeed`
embedded hosts and ensures session invalidation, CSRF rotation, binding
rotation or a `Strict` user switch revokes Oxwire-verified tickets, handles,
previews and retained `TemporaryUpload` storage operations (`bytes`, `store`,
`delete`) on requests carrying the updated session. Under `BindMode::Strict`,
custom non-update page routes that call `TemporaryUpload` storage operations
must attach `CaptureGuardContext` after authentication middleware (such as
`Authenticate::via`) so the storage check sees the post-authentication request;
routes without it fail closed with 403. As with snapshot binding, a
copied, still-valid cookie-backed session cookie can replay the old session
values until it expires; use a server-side session driver when server-side
revocation of copied cookies is required. Changing `session_binding` on a
running cluster changes the signed handle input, so drain in-flight uploads or
restart them across the switch. Because standalone `/upload` and
`/preview/{filename}` routes do not run `update_middleware` or carry
parameterized `update_uri` segments, they do not evaluate `binding_tenant`: a
tenant switch rejects every component upload action (`_startUpload`,
`_finishUpload`, `_removeUpload`, and typed `TemporaryUpload` arguments)
through strict snapshot verification, while already-issued standalone ingress
tickets and preview URLs remain valid for the same user, binding secret and
CSRF token until expiry unless the app rotates the CSRF token or session
binding on tenant change. Already-issued direct S3 PUT URLs and provider
preview redirect URLs remain bearer capabilities until their own expiration.
Temporary upload action arguments, including files nested inside other
arguments, are references. Oxwire checks the component, field and session
and reads the accepted file's metadata from private storage. The browser
cannot supply the size, detected type or generated storage extension.

Direct S3 upload URL issuance is rate limited per session. Oxwire checks
the declared length against the upload rules and signs the exact
`Content-Length`. Finalization rechecks the length and detects the type
from the stored bytes. See [direct S3 uploads](uploads.md#direct-s3-uploads)
for the lifecycle policy that expires abandoned files. Do not trust a
browser filename, declared content type or supplied object path.
Restrict previews to the types you need. Treat a signed preview URL
as a temporary credential, and store accepted files under names chosen
by the server. Keep temporary-file cleanup enabled.

To report a vulnerability, follow the [security policy](../SECURITY.md).
