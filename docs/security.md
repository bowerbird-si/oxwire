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
check. Unlisted route middleware is skipped.

A replay check reads the current user, session and matched route
parameters. The page handler does not run again, and its body and query
string are not replayed. Load bound records with `request.model::<T>(name)`
when their continued existence matters. If you use explicit scoped or
unscoped route model binding, mirror the page setting with
`OxwireServiceProvider::binding_scope`. Action context extractors see
the update request, not the rebuilt page request.

A component-wide `guard` callback is planned but not available. Use
persistent middleware for page-level replay and `#[authorize(check)]`
or an explicit policy check in every protected action and event listener.
Check access at mount before exposing any protected data.

## Session binding

The current adapter checks the signature and the request's CSRF token,
but does not bind snapshots to a particular session. The proposed
`off`, `session` and `strict` modes are not selectable yet.
`session` would tie a snapshot to its issuing session.
`strict` would also bind it to the principal and tenant.
Do not rely on a change of login or tenant to invalidate component state.
Keep authorization checks tied to the current principal.

## Uploads

Use private temporary storage, limited upload rules and a dedicated
prefix. Local ingress requires a signed URL and is rate limited.
Direct S3 uploads are staged and checked before use. Do not trust a
browser filename, declared content type or supplied object path.
Restrict previews to the types you need. Treat a signed preview URL
as a temporary credential, and store accepted files under names chosen
by the server. Keep temporary-file cleanup enabled.
