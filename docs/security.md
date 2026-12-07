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

The order matters when more than one check could reject an update.

1. Once the update route matches, Oxwire requires the Livewire header and
   a JSON media type (404). It reads the body within the byte limit (413)
   before Laravel's web CSRF check (419).
2. The handler checks the client's snapshot failure quota (429), then parses
   the update envelope. Malformed input normally returns 404. Exceeding a
   decoded value budget returns 413. The Livewire component count, per-component
   call count and path depth limits return 500.
3. Oxwire authenticates the signed snapshots before replaying any page route.
   A bad signature returns 419 and counts against the client's failure quota.
   Strict mode also checks the actual update path and its parameters. A
   different origin returns 404. An unknown component or mismatched release
   or snapshot binding returns 419. Binding checks use the actual POST
   before any original page middleware is replayed.
4. Oxwire checks pending lazy resume arguments, replays the original page
   middleware and checks the replayed identity in strict mode. A missing or
   changed route returns 404. Middleware can return its own response.
   Bundle relationships and [island selections](islands.md#view-registration-and-worker-restarts)
   must also pass preflight. An expired selection returns 419 even on an
   ordinary update.
5. Request hooks run after preflight. If a hook rewrites the envelope, Oxwire
   checks it again. Oxwire then checks built-in integer ranges without
   calling application code. It processes each component in order, with
   parents before dependent children. The default guard and component guard
   run before that component's custom decoding, model loading and hydration.
   After hydration, Oxwire runs hooks, applies browser writes, dispatches
   calls and renders. A later error does not roll back earlier writes.

The stock client prompts for a reload on 419. Other failures use its normal
error dialog. An ordinary action denied by policy usually returns 403, a
missing model returns 404, and a direct lifecycle method call returns 500.
An action's validation errors normally return 200 with the component error
bag. A `#[json]` action can return a call-local error status or validation
errors inside a successful HTTP response.

Request-wide render budget exhaustion returns 413 before the response is
committed. Admission timeout returns 503 and render timeout returns 504.
Once streaming has started, a late failure cannot change the status. The
stream ends without a final update. See [render capacity](configuration.md#tokio-runtime-and-render-capacity)
and [streaming](streaming.md).

## Uploads

Use private temporary storage, limited upload rules and a dedicated
prefix. Local ingress requires a signed URL and is rate limited.
Direct S3 uploads are staged and checked before use. Do not trust a
browser filename, declared content type or supplied object path.
Restrict previews to the types you need. Treat a signed preview URL
as a temporary credential, and store accepted files under names chosen
by the server. Keep temporary-file cleanup enabled.

To report a vulnerability, follow the [security policy](../SECURITY.md).
