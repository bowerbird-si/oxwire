# Threat model

What Oxwire protects, where untrusted input enters, the threats and their mitigations, what stays with the
application, and how the parsers are tested. Written before implementation and brought up to date with the code
on 5 December 2026; it is final before the first release. The design is in [`SPEC.md`](SPEC.md).
[Risks, code and checks](#risks-code-and-checks) points each risk to the code that handles it and to the test
or fuzz target that checks it. Paths are relative to the repository root.

Oxwire takes untrusted JSON and turns it into calls on application code, so it is security-sensitive
(`security_sensitive = true`). Before each release it needs this threat model, fuzz targets for every parser of
untrusted input with committed corpora, and an independent `review-port` audit and security review of the
release candidate.

## The model

- **The browser is untrusted.** Every byte of an update request, an upload, a preview or module request and a
  navigation request may be chosen by an attacker, including one who has read a valid page and its snapshots.
- **The application's code and templates are trusted.** Components, actions, hooks, views and the routes the
  app registers are code the app's authors wrote. The static template checker (`blade:check`, registered via
  `OxwireServiceProvider`) inspects trusted component views for developer diagnostics only; it never runs on
  ordinary HTTP requests and grants no runtime authority.
- **`APP_KEY` and its previous keys are secret.** The threat model also covers the case where one leaks.
- **The framework is trusted** for CSRF, sessions, authentication, the encrypter, the rate limiter and the
  storage drivers.

## Assets

- **Integrity of component state.** Locked fields, model keys, upload handles, server-only fields and the
  server's own memo (component name, route, origin, children, islands, slots, JSON and async method lists).
- **Which code runs.** Only declared actions, listeners and the magic methods Livewire defines may be called,
  and nothing on the wire may choose a type to decode into.
- **Authorization context.** The original page's route, its persistent middleware and, when binding is on, the
  session, user and tenant a snapshot belongs to.
- **Secrets.** `APP_KEY` and the keys derived from it; the session's binding secret.
- **Uploaded files.** The temporary files and the stored objects, and what the app's origin serves from them.
- **The page.** Its HTML, against injection through protocol attributes, streamed content and `wire:`
  expressions.
- **Availability.** Server CPU, memory and output for each request.

Page directives are not an authorization surface. `@this` contains only the
active component ID and resolves the existing client proxy. `@entangle`
checks the declared write policy before writing a path into JavaScript.
The update endpoint still verifies the snapshot and authorizes edits and
actions. `@persist` keys and `@teleport` selectors are escaped as HTML
attribute values. Escaping protects the HTML syntax, not the destination.
The stock client resolves teleport selectors against the whole document with
`document.querySelector`, so a client-derived selector can move trusted
template markup into another component's DOM. Persist keys share a
document-wide namespace and can collide across components and navigation
destinations. Livewire does not scope either argument, and Oxwire preserves
that behavior. Apps that need component or tenant isolation must select or
allowlist teleport targets and namespace persist keys on the server. These
operations do not change the update endpoint's authorization, and persisted
DOM is not an authority for access to private data.

Asset publication assumes only trusted users can write to the configured
public directory and its asset subdirectories. Keep the destination
directory and staging entries stable until the command finishes.
Directory-relative operations and atomic installation do not stop a
concurrent writer with filesystem permissions from moving the destination
or replacing the staging entry.

Console generators and conversion are developer tools for a trusted project
directory. Concurrent adversarial renames within that tree are out of scope.
Rollback and source deletion rely on exclusive access to staging contents and
stable parent directory entries. A concurrent writer with filesystem permissions
can invalidate a reported recovery path or replace an empty staging directory
before it is removed. Cleanup does not recursively remove directories or follow
symlinks.

## Trust boundaries

| Boundary | What crosses it | Authority on the far side |
| --- | --- | --- |
| Update request (`POST /oxwire/update`) | the envelope: snapshots, updates, calls, the `_token` | the snapshot's MAC, the compile-time registry and action tables, the generated write policies |
| The `children` splice | the client's live map `{key: [tag, id]}` inside the snapshot | signed `memo.kids` only; the client map selects among known children |
| Lazy containers (`__lazyLoad`) | a signed container with mount parameters | the lazy key, the named instance and its pending state |
| Lazy islands (`__lazyLoadIsland`) | a name and a mode | a signed lazy grant and matching mounted entry inside the verified component snapshot |
| Upload endpoint (`POST /oxwire/upload`) | multipart files, the signed URL, `X-CSRF-TOKEN` | the signed URL's scope, the ingress rules |
| `_finishUpload`, `_removeUpload` | upload handles | full-length MACs scoped to session, instance, field and expiry |
| S3 direct upload | bytes PUT straight to the bucket | signed exact length at ingress and validation of the stored object at `_finishUpload` |
| Preview route | a signed file name | the signed URL; the sniffed type |
| Module routes (`/oxwire/js`, `/oxwire/css`) | a component name | a manifest generated at build time |
| Persistent middleware | the signed `memo.route`, path, method and origin | the **current** route table and middleware |
| Session properties and computed caches | keys derived from component data | Livewire's key schemes, inside a namespace Oxwire owns |
| Rendered HTML | snapshots, effects, streamed text | the escaping rules below |

## The CVE-2025-54068 lesson

Livewire 3 before 3.6.4 let an unauthenticated attacker run code on the server: CVE-2025-54068, advisory
[GHSA-29cq-5w36-x7w3](https://github.com/livewire/livewire/security/advisories/GHSA-29cq-5w36-x7w3) (critical;
CVSS 4.0 score 9.2). The advisory credits its finders,
[remsio-syn](https://github.com/remsio-syn) and [worty-syn](https://github.com/worty-syn) of Synacktiv.
Exposure depended on a component having a suitable property. The fix is commit
[`ef04be7`](https://github.com/livewire/livewire/commit/ef04be759da41b14d2d129e670533180a44987dc) (17 July 2025,
"Fix property update hydration"), released in 3.6.4.

How it worked:

- Property **updates** aren't covered by the checksum, by design.
- For a property whose snapshot meta named a synthesizer (an array, a collection, a form), Livewire decoded the
  update recursively. For every nested value shaped like a tuple, it trusted that value's own `{s, class}` meta,
  which came from the unsigned update.
- `CollectionSynth` then ran `new $meta['class']($value)`: arbitrary instantiation with attacker-chosen
  constructor arguments, which gadget chains turn into code execution.
- A leaked `APP_KEY` made it worse, since forged checksums reach the same gadgets.

Livewire 4.4.11 now treats updates as a trust boundary (meta only from the verified snapshot), keeps a denylist of
dangerous classes, and adds `is_a` checks. It still decodes an update's value before checking that the path is
public and unlocked.

**What Oxwire removes, by construction, is wire-selected hydration:** nothing on the wire chooses which code
decodes a value. Application code still runs (its `Deserialize` impls, hooks and actions). So this is not a claim
that untrusted input can't reach application code; it is a claim that it can't choose a type.

1. **No type information is read from the wire.** The tuple meta Oxwire emits never selects a decoder. The only
   value read from it is a model key, from the verified snapshot, decoded as that field's key type. The only names
   that select behaviour are the component name (a compile-time registry, inside the MAC) and action names (a
   compile-time `match`). There is no string-to-type lookup for values, so even a forged checksum can't reach a
   gadget.
2. **Typed decoding only.** The verified snapshot decodes into the component struct. Each update decodes into
   the exact type of the field its path names. An update that contains something shaped like a tuple is just
   data for that type, and usually a decode error (419).
3. **Check before decode, descendants included.** The generated write policy resolves the path against the
   struct's static shape first, and refuses:
   - unknown segments;
   - paths into leaves or `#[wire(skip)]` fields;
   - `#[locked]`, model and upload fields, and anything under them;
   - whole-value replacements, removals or list reorders of a container that has protected descendants, unless
     the container's generated merge keeps every protected descendant. Struct fields are merged field by
     field; list elements with protected fields need a declared identity (`#[wire(key = "id")]`) and are
     matched by it.

   The same policy guards the magic writers (`$set`, `_finishUpload`, `_removeUpload`). The client consolidates
   nested changes into whole-object writes when keys, size or order change (`js/utils.js:277-336`), so the tests
   prove that a legitimate sibling edit next to a locked field still succeeds.
4. **Bounded decoding.** A body cap (1 MiB by default), at most 200 components and 50 calls per component, 10
   path segments, serde_json's recursion limit, and per-string and per-array caps on update values, all
   configurable. See the [endpoint check order](../docs/security.md#update-endpoint)
   for the statuses.
5. **Bounded validation plans.** Concrete field expansion spends a shared request budget for path count
   and joined UTF-8 bytes, including separators. The traversal borrows map keys and charges before copying
   a path. Declarations and partial selectors have a 64-segment cap before traversal. Multiple rule
   declarations and forms use the same budget. Exhaustion after guards returns 413 until a stream
   commits its first frame. After commitment, exhaustion closes the body without a final update.

   The source allocation audit only detects selected spellings and exact line counts. A changed
   input, a removed reservation, a helper, or allocations inside a formatter or dependency can
   escape it. A counting-allocator test measures the validation heap high-water mark for wildcard
   fan-out, long keys, many errors, regex matching and metered custom rejections. Neither test is
   a process-wide memory bound. The budget does not constrain arbitrary application code. Custom
   rules must use `reject_with` for input-derived message text, because native `Field::reject`
   renders inside the callback. Native regex rules retain the engine limits chosen when declared.

## Signing

- **Keys.** One key per purpose, derived from `APP_KEY` with HKDF-SHA256 (`salt = "oxwire"`; `info` =
  `"oxwire/snapshot/v1"`, `"oxwire/bind/v1"`, `"oxwire/upload/v1"`, `"oxwire/lazy/v1"`, `"oxwire/child/v1"`).
  A MAC made for one purpose can't be replayed as another, and none collides with the framework's encrypter or
  signed URLs.
- **The exact bytes.** The MAC covers the snapshot string exactly as sent, with only the children object
  replaced by `{}` at its fixed position. Nothing is re-serialized, so key order, duplicate keys, float
  formatting and escapes can't make two different documents share a MAC. Parsing happens only after the MAC
  verifies, with a parser that rejects duplicate keys. The tag is compared in constant time.
- **Rotation.** `APP_PREVIOUS_KEYS` is honoured for verification; responses are always signed with the current
  key. A compromised key is removed from the accepted list at once.
- **Failures.** 10 MAC failures per client IP per 10 minutes, then 429, checked before any MAC work. Failures
  are logged without the payload.
- **Release token.** Checked after the MAC, against the compile-time registry.

## Binding, persistent middleware and replay

**Drop-in first.** Hardening may only reject input that Livewire would also treat as forged, stale or malformed.
Anything a normal page does (log in on the page, regenerate the session, keep working) behaves as in Livewire.

**Session binding (opt-in).** Livewire's snapshots are bound to nothing but the key.
CSRF is checked per request, so a current token, or the framework's same-origin Fetch Metadata check, can carry an
older snapshot. Any default binding creates at least one observable difference: a 419 after logout, even on a
public page. The default is off ([decision 0006](decisions/0006-session-binding-opt-in.md)).
An unbound app rejects snapshots carrying binding tags rather than accepting them unbound.

- **`oxwire.bind = "session"`** adds `memo.bind = HMAC(bind key, per-session secret)`. The secret
  (`_oxwire_bind`) survives session regeneration but is dropped by invalidation. A snapshot from another
  session or from before logout is a 419.
- **`"strict"`** also binds the user and configured tenant, checked in the authorized original page context.
  The memo separately signs the resolved update path. All snapshots in the bundle must match the actual POST
  path before any component guard, model loader or lifecycle hook runs. Without both checks, a user with
  different roles in two tenants could authorize in one and execute in the other.

The security docs recommend `session` for apps that opt in. Tests cover login, logout, a tenant switch, a
cross-tenant POST, a bundle with mixed update paths, and two pages mounting at once.

**Persistent middleware, as in Livewire** ([decision 0007](decisions/0007-persistent-middleware-route-matching.md)).
Livewire re-runs the original page route's middleware on every update. It first checks that the signed origin
matches and that the original route still resolves (`PersistentMiddleware.php:113-199`), then re-applies only the
middleware on its persistent list (authentication, `can`, bindings, plus anything the app adds) that the route
actually has. Without that, a user who loses access to a record keeps acting on it through an open page. Oxwire
does the same:

- At mount, the signed memo records the route identity (`memo.route`: URI and domain), the page path, method and
  origin.
- On update, Oxwire matches that method and path against the **current** routes, compares the URI template and
  domain, and replays registered policy checks in route order before anything is hydrated. Middleware
  configuration isn't in the public route list, so an app must register the check with the same configuration
  as its original route. Unlisted middleware is not a guard on updates. Model binding uses the original
  route parameters. An explicit scope setting on the page must also be set on the provider until the framework
  exposes it.
- A route that no longer resolves, or a different origin, is a 404, as in Livewire. If the original context
  can't be rebuilt, the update fails closed.

A record of which middleware ran at mount would not be enough: it misses a policy added since, a route that now
matches differently, and middleware configuration, and it can't build the route that model binding needs. So
matching is executable: the framework's matcher once
[laravel/rust-framework#860](https://github.com/laravel/rust-framework/issues/860) lands, and until then a
registration-time copy of the route table, kept equal to the framework's routing by tests. The tests cover a
policy added after mount, a route that rematches differently, a record whose ownership changed, middleware that
redirects, and a bundled request whose components come from different original routes.

**Per-action policies.** `#[authorize(policy)]` on an action runs the policy before the action's arguments are
bound or its body runs; a denial is a 403 (`crates/oxwire-macros/src/component.rs`, `shim`). A component-wide
guard on every update is not built; put such checks in persistent middleware.

**Action models.** A browser-supplied action key is not a signed model
identity. Only a declared `Model<T>` or optional equivalent invokes a
loader, and only after the whole argument envelope decodes. Context-only
authorization runs first. Authorize the current user against each loaded
row with a typed policy or inside the action before exposing or changing it.
A dynamic update path selects a route, not a grant of access. The original signed route and configured security
checks still apply. The model loader must enforce tenant and soft-delete visibility. Treat scoped-out records as
missing (404) to avoid disclosing their existence through a later 403.

## Locked state, children and lazy containers

- `#[locked]` makes a path and everything under it immutable from the client. Server code can still change the
  field. Model and upload fields are always locked. Setting a locked path, or replacing its parent, is a 419.
- **Children.** The `children` map the client splices into the snapshot is untrusted: it only *selects* among
  children the server already knows. The server's own record is `memo.kids`, inside the MAC:
  `{key: {id, name, tag}}`. When a parent re-renders, a stub is emitted only for an entry that is in both maps
  with the same id. The tag comes from `kids`, never from the client, and every attribute is escaped. A child's
  own snapshot carries `memo.parent = [parentId, key]`, checked against the parent's `kids` whenever both are in
  one request. Bundled requests are checked as a whole before any update or call runs: duplicate ids, a different
  component at the same key, reordering.
- **Lazy containers** are signed with the lazy key, name the target instance id, and are accepted only while that
  instance's signed `lazyLoaded` is `false`. One placeholder's parameters can't be loaded into another instance.

## Uploads

- The upload URL is a temporary signed URL (5 minutes by default) from the framework's
  `temporary_signed_route`, scoped to the component instance and the field, behind `web` (CSRF through
  `X-CSRF-TOKEN`) and a throttle (60 per minute). The signature is checked on receipt, and the field must be a
  writable upload field of that component.
- Files are validated at ingress with the framework's file rules, the global upload rules and the field's
  `#[upload(..)]` rules. They are stored in a private temporary directory under random names, with a metadata
  sidecar, never under the client's name.
- The client forwards `paths` opaquely, so Oxwire doesn't copy PHP's 8-hex-digit token. Each path is a
  **full-length MAC'd handle** (upload key) binding the stored name, the session, the component instance, the
  field and an expiry. `_finishUpload` checks it in constant time (403 on failure). `_removeUpload` may only
  remove a file that is currently in that field.
- **Action arguments** use only the upload reference. The component, field and session must match, and
  the file and its ingress metadata must still be present under the current rule policy. The same check
  supplies metadata for nested file arguments. Authenticated component snapshots still hydrate their
  protected upload fields. Permanent copies reread the sidecar and use its detected extension for
  generated names.
- **Previews** follow Livewire: the types in `preview_mimes` (Livewire's list), from a signed URL that expires 30
  minutes ahead, rounded up to the hour. Hardening that a normal `<img>` or `<video>` can't observe:
  - `Content-Type` from sniffing, `X-Content-Type-Options: nosniff` and
    `Content-Security-Policy: sandbox; default-src 'none'`;
  - active types (SVG, anything HTML-like) also get `Content-Disposition: attachment`, so a navigation to them
    can't run script on the app's origin.

  On S3, Livewire returns a bucket URL. Oxwire serves a separately signed preview from
  the pinned private object with attachment disposition and the same protection headers.
  The framework's public S3 temporary URL API cannot attach those response headers.
- **S3 direct uploads** follow Livewire's contract. `_startUpload` answers with
  `upload:generatedSignedUrlForS3 {name, payload: {path, url, headers}}` for a single file and rejects multiple
  files, as Livewire does. `path` is Oxwire's full-length handle; the URL is a presigned PUT to a random key in
  the temporary prefix. Issuance is rate limited per session. Oxwire caps the declared length with
  both the global and field limits and signs that exact length for the PUT. The browser sets
  `Content-Length` from its file body. On `_finishUpload`, Oxwire checks the length from HEAD, reads a bounded
  body, and validates its length and detected type against the current rules. It pins the validated bytes
  under a new private key and deletes the staging object. A bucket lifecycle policy expires abandoned
  staging objects, their sidecars and temporary pinned files.
- Temporary files older than 24 hours are removed by a scheduled job (`oxwire:clean-uploads`) on local disks.
  `oxwire:configure-s3-upload-cleanup` sets the bucket lifecycle rule, as Livewire's command does.

## Trust rules for the composition features

Each rule says where the authority comes from. In every case it is the signed snapshot or the server's own
templates and manifest, never request data.

- **Islands.** The ordered `memo.islands` inventory is covered by the
  component snapshot MAC. Its opaque site tokens pair DOM markers and are
  never loader keys or client-supplied selectors. Names cannot contain
  marker delimiters, angle brackets or control characters.
  An additional lazy grant uses the lazy MAC and carries the name, site
  token, opaque occurrence ID and parent chain under the `island-load`
  discriminator. Its envelope binds the component id and type. The browser
  sends only name and mode. Invalid grants and missing or stale bindings
  fail with 419 before component hooks or actions. Oxwire checks every signed
  occurrence, since hooks, features and actions can choose a target at runtime.
  The bundle holds its bindings through rendering even if the worker cache
  evicts them. A live engine selection never leaves the server. Its capped
  descriptor travels under the component snapshot MAC and is decoded only
  after that MAC is verified. Re-minting verifies it against the current
  registered source. Lazy grants are claimed once per occurrence on each
  worker and removed from the returned snapshot. Local eviction does not
  let an older snapshot redeem the same grant on that worker. When the
  retired-grant history fills, the worker rejects uncached grants even on
  their first local presentation. Grant replay across workers or restarts
  is not tracked. If single use is a security requirement, enforce it in
  the application with an atomic claim in durable storage shared by workers.
- **Slots.** Slot target ids come from the verified parent-child relationship in
  `memo.kids`. Lazy slot HTML and its opaque Oxblade marker records are restored
  only from the HMAC-authenticated `memo.slots`. Record checksums detect
  corruption, not forgery. Record and request budgets apply before replay. The
  CRC tokens in slot fragments only pair DOM boundaries and carry no authority.
- **Reactive skip.** A child is answered with `{"skip": true}` only when all of these hold:
  - its updates are empty;
  - its calls are none, or only `$commit`;
  - it has no modelable bindings;
  - its reactive props equal those the already-rendered parent supplied in this same request.

  A skip never suppresses a real call. Pending props and bindings are request-local and scoped to the verified
  child.
- **Modelable.** The outer path comes from the parent's template and the inner field from the child's declared
  binding. When the parent seeds a value in the same request, that value wins over a stale child update, as in
  Livewire. Cases cover a bundled parent reset and a standalone child.
- **`#[json]` methods.** Only methods the server declares as JSON (listed in the signed `memo.json` and
  `memo.async`) take this path:
  - authorization runs before the call; a denial skips the method, puts `null` at its return index and sets
    `returnsMeta[i].status = 403`, inside a successful response;
  - validation errors go in `returnsMeta[i].errors`; any other error becomes `status: 500` without its message;
  - the render is skipped.

  Tests include a bundle that mixes calls, and assert that a denied method had no side effect.
- **Session properties.** `#[session]` uses Livewire's default key, `lw` plus the CRC32 of the component name and
  property, shared per session by design. Custom keys may interpolate component values and are evaluated again on
  write. All of them live under one namespace that can never reach the framework's authentication, CSRF or flash
  keys or `_oxwire_bind`. Stored values are restored by type: a corrupt or stale value is dropped and the default
  kept, as Livewire's `PersistedValueCodec` does.
- **Computed cache keys.** `persist` keys by instance id and property; `cache` keys by component name and
  property **across users**; an explicit key overrides either, as in Livewire. The docs warn that `cache` must
  never hold user-specific results. Tests cover sharing, expiry and `forget_computed` with two users.
- **Legacy model binding (opt-in).** A separate policy from the model lock:
  - only declared legacy model fields take part;
  - outgoing attributes and relations are filtered by the component's rules, so unlisted attributes are never
    disclosed;
  - writes are checked on the full path against the same rules, including collection wildcards, relations,
    whole-container writes and removals;
  - model identity stays in the signed meta.

  Tests: an allowed edit succeeds, and an adjacent unlisted attribute is neither sent nor assignable.
- **Component modules.** `/oxwire/js/{name}.js` and the CSS routes decode Livewire's name encoding, look up the
  exact name and asset kind in a manifest generated at build time, and serve only declared assets. Unknown names,
  missing kinds and anything path-like are 404. Cases: a namespaced component, scoped and global CSS, and a
  rejected path-like name.

## Threats and mitigations

| Threat | Mitigation |
| --- | --- |
| Forged or tampered snapshot | HMAC over the exact bytes with a derived key, constant-time compare, rate-limited failures |
| Client changes a locked field, a model key or an upload, directly or by replacing a parent | A static write policy over descendants, checked before decode; generated merges keep protected data |
| Type confusion or object injection through updates (the CVE-2025-54068 class) | No types read from the wire; typed decode per field; no string-to-type registry for values |
| Calling a method that isn't an action (hooks, helpers, `mount`) | A per-type compile-time action table; hooks, listeners and computed values in separate tables |
| Losing access while a page is open | Persistent middleware re-run on every update through executable route matching, origin and route checks, per-action `#[authorize]` policies |
| Snapshot replay across sessions | Not prevented in v0.1, as in Livewire; current-principal authorization in actions. Opt-in `memo.bind` is designed (decision 0006) |
| Replay of an older snapshot in the same session | Documented: authorize in actions, make side effects idempotent; the release token for deploys |
| Child-component substitution or stub injection | Signed `kids` descriptors; the client map only selects; the tag from trusted data; the bundle checked as a whole |
| Lazy container moved to another instance | The container names the instance and is accepted only while pending |
| CSRF on updates and uploads | The framework's `PreventRequestForgery` (`_token` in the body; `X-CSRF-TOKEN` on uploads) |
| XSS through `wire:snapshot` and `wire:effects` | Attribute escaping identical to `htmlspecialchars(ENT_QUOTES)`, fuzzed |
| XSS through `wire:` expressions built with `{{ }}` | Docs and `@js`; no lint yet |
| XSS through streamed content | Escaped text by default; trusted HTML only as `oxblade::Html` |
| Secrets in public state | Everything public is visible in the page; `#[wire(skip)]`; docs |
| Upload abuse (path traversal, oversized, executable or active content) | Signed scoped URL, throttle, ingress validation, random names, a private directory, full MAC handles; S3 objects validated and pinned before use; previews with `nosniff`, a sandbox CSP and attachment disposition for active types |
| Client-chosen islands, slots, reactive skips, JSON calls, session keys, cache keys, module paths, legacy model attributes | Authority only from the signed snapshot or the server's templates and manifest |
| Denial of service by payload or by fan-out | Body, component, call, depth and value caps (413); request-wide caps on child count, depth, Blade work and output bytes for inline rendering |
| Render admission exhaustion by slow requests | One permit per page or update bundle and FIFO admission. Queued requests hold no thread and get 503 at the admission timeout. Admitted requests have a shared render deadline. Tracked blocking tokens count until their closures exit, even after render timeout. Rate-limit expensive public routes, choose a render timeout suited to the app, and bound driver statement/connect waits. Synchronous code that does not yield cannot be interrupted. |
| Concurrent updates racing on the session | Documented: the framework has no session locking and saves after every request, so overlapping requests (`wire:model.live`, async actions) can lose flash or session writes |
| Leaked or compromised `APP_KEY` | Forged snapshots can set any state but can't choose code; remove the key from the accepted list at once |
| Open redirect | Redirects come only from server code (`cx.redirect`), never from request data |

## Residual risks

What Oxwire doesn't solve, and the docs say so:

- **Replay within a session.** No binding mode, built or planned, stops replay of an older snapshot from the same
  session. An attacker who kept an earlier snapshot can send it again with fresh updates and calls. Authorize the
  current principal in every action, never trust component state for authority, and make one-shot side effects
  idempotent.
- **No session binding by default.** A snapshot stays valid across sessions and after logout in the default
  mode, as in Livewire. In `session` mode a guest's snapshot stays valid after that guest logs in.
- **The cookie session driver** (the framework's default) keeps the whole session in the browser. Revocation is
  weak: a copy of an old session cookie still works after logout, and any session-based binding would inherit
  that. Streamed runs can't persist session writes with it, because the headers are already sent. Use a
  server-side session store for anything security-relevant.
- **A leaked `APP_KEY`** (or a previous key still listed in `APP_PREVIOUS_KEYS`) lets an attacker forge any state
  of any component, any lazy container and any upload handle, until the key is removed. It doesn't let them choose
  code: types are fixed at compile time, so the CVE-2025-54068 gadget route stays closed. Actions still run on the
  forged state, so this falls back on the next point.
- **Application-level authorization is the application's.** Oxwire decides *which* code may run (declared
  actions, listeners and hooks) and *which* fields may change. It can't decide whether the current user may do
  what an action does: actions, hooks and `Deserialize` impls run on untrusted values. Check the current
  principal in every action, or with `#[authorize]` or persistent middleware.
- **Interim framework gaps.** Three workarounds stand in for missing public framework API, each fails closed and
  each is kept equal to the framework by tests:
  - [laravel/rust-framework#421](https://github.com/laravel/rust-framework/issues/421): handlers can't read the
    finished route table, so apps must serve `OxwireServiceProvider::router(app)`. An app that serves
    `app.into_router()` instead gets a 500 on every update (fails closed), never an unauthorized update.
  - [laravel/rust-framework#860](https://github.com/laravel/rust-framework/issues/860): no public route matcher,
    so persistent middleware replay matches against a registration-time copy of the route table
    (`crates/oxwire/src/routes.rs`, `Matcher`), checked against the real router by
    `public_matcher_agrees_with_the_framework_router`. A divergence would make replay check a different route's
    middleware.
  - [laravel/rust-framework#911](https://github.com/laravel/rust-framework/issues/911): the route listing doesn't
    expose middleware configuration or explicit binding scopes, so apps must register persistent checks and
    `binding_scope` overrides with the same settings as the original route. A mismatch is the app's to avoid;
    unlisted middleware doesn't run on updates.
- **Matched upstream behaviour:** [livewire/livewire#10937](https://github.com/livewire/livewire/issues/10937).
  A child tag with both `wire:ref` and `wire:model` renders its root without the generated `wire:model` and
  `x-modelable` attributes, although the snapshot still records the binding. Oxwire matches it for parity
  ([`parity.md`](parity.md)). It affects rendering only: the binding's writes still go through the child's
  write policy.
- **Session races.** Overlapping requests from one session can lose session or flash writes.
- **Public state is public.** Every field not marked `#[wire(skip)]` is readable in the page.
- **`#[computed(cache)]`** is shared across users by design.
- **The `wire:` escaping trap** is the template author's to avoid; there is no lint for it yet.

## Risks, code and checks

Each row names the code that handles the risk and what checks it. "Fuzz" names a target in `fuzz/fuzz_targets/`;
"test" names a test function (`git grep -n 'fn <name>'` finds it); "conformance" names the differential cases in
`conformance/`.

| Risk | Code | Checks |
| --- | --- | --- |
| Forged or tampered snapshot | `crates/oxwire-core/src/snapshot.rs` (`SnapshotKeys::verify`, `decode_tag`: lowercase hex only, constant-time compare) | Fuzz `snapshot`, `snapshot_roundtrip` (any changed byte that still verifies carries the signed memo and data), `update_request` (a forged snapshot reaches no callback); tests `independent_hkdf_and_mac_golden_vectors`, `no_byte_normalization_or_parsing_before_mac`, `signed_values_have_one_spelling`; conformance invalid-input cases |
| Duplicate keys and parser differentials behind the MAC | `crates/oxwire-core/src/json.rs` (strict reader, depth 128, refuses serde_json's reserved `$serde_json::private::Number` and `RawValue` keys), `wire.rs` (`decode_new` refuses them too) | Fuzz `snapshot`, `stream`, `lazy`; tests `duplicate_keys_rejected_after_successful_mac_including_unescaped_aliases`, `serde_json_reserved_keys_are_never_client_data` |
| A valid snapshot that doesn't round-trip | `crates/oxwire-core/src/transport.rs` (`dehydrate`, tuple decoding) | Fuzz `snapshot_roundtrip`, `update_path`, `snapshot` (typed hydration re-encodes to the same state); tests `transport_round_trip_keeps_tuple_collisions_and_model_keys`, `verified_hydration_rejects_missing_or_wrong_tuple_and_bad_model_keys` |
| Client-chosen children (stub injection, substitution) | `snapshot.rs` (`retained_children`), `crates/oxwire-core/src/protocol.rs` (`validate_bundle`), `crates/oxwire/src/endpoint.rs` (`render_order`) | Fuzz `snapshot_roundtrip`, `update_request` (bundles, reordering, duplicates); tests `child_hints_select_only_signed_descriptors_and_bundles_validate_before_use`, `child_bundle_checks_identity_before_calls_and_renders_parents_first` |
| Client changes a locked field, model key, upload or skipped field | `crates/oxwire-core/src/wire.rs` (`Shape::check_path`, `decode_new`, `keyed_edit`), `crates/oxwire-macros/src/lib.rs` (generated guards and merges), `endpoint.rs` (live approval before each write’s own updating hook) | Fuzz `update_path` (refused writes are atomic; protected fields never change), `update_request` (returned snapshots keep locked values); tests in `state.rs`, `reactive_values_reject_local_action_and_browser_mutations`, `legacy_rules_filter_and_protect_adjacent_fields_in_whole_writes_and_relations` |
| Type confusion or object injection (CVE-2025-54068 class) | `wire.rs` (typed decode per field), `transport.rs` (tuple meta never selects a type) | Fuzz `update_path`, `snapshot`, `update_request` (tuple-shaped values everywhere); conformance invalid typed value case |
| Calling something that isn't an action | `crates/oxwire-macros/src/component.rs` (`__OXWIRE_ACTIONS`, `reserved`), `endpoint.rs` (`mount` is refused) | Fuzz `update_request` (hooks, lifecycle and magic names as methods); tests `lifecycle_callbacks_are_not_actions`, `raw_updates_stock_csrf_and_action_shims` |
| Malformed action or event arguments | `crates/oxwire/src/component.rs` (`Arguments`, `event_params`) | Fuzz `arguments` (no extra arguments accepted, numeric keys never named), `update_request`; test `listener_binding_and_download_effects`; conformance event cases |
| Oversized or deep requests | `protocol.rs` (`Limits`, `UpdateRequest::parse`), `endpoint.rs` (`Ingress` body cap), `crates/oxwire/src/page.rs` (`Budget`), `crates/oxwire/src/stream.rs` (`Writer::chunk`) | Fuzz `snapshot` (the envelope), `update_request`; tests `request_shape_and_budgets_are_validated_across_the_whole_envelope`, `recursive_tags_in_parent_owned_slots_respect_the_request_depth` |
| MAC brute force | `endpoint.rs` (`update`: 10 failures per IP per 10 minutes, checked before MAC work) | Test `headers_and_snapshot_failure_quota_precede_protocol_work` |
| Losing access while a page is open | `crates/oxwire/src/routes.rs` (`Replay::authorize`, `Matcher`), `endpoint.rs` (origin check) | Tests `current_route_policy_rematch_and_redirect`, `model_binding_and_ownership_are_checked_again_on_replay`, `a_bundle_checks_both_original_routes`, `a_snapshot_from_a_different_origin_is_rejected`, `public_matcher_agrees_with_the_framework_router` |
| Lazy container moved or altered | `snapshot.rs` (`sign_lazy`, `verify_lazy`), `endpoint.rs` (`lazy_container`, pending check) | Fuzz `lazy` (loads only into its own instance, with exactly its parameters), `update_request`; tests `lazy_containers_bind_the_target_id_and_use_a_separate_key`, `lazy_containers_bind_to_each_instance_and_page_mounts_restore_the_route`; conformance lazy checksum case |
| Upload handle forgery, reuse in another scope, expiry | `crates/oxwire/src/upload.rs` (`handle`, `parse_handle`, `verify_at`, `Guard`) | Fuzz `upload` (a handle verifies only exactly as issued, in its scope, before expiry); tests `upload_handles_only_authenticate_in_their_original_scope`, `temporary_files_are_scoped_and_served_as_attachments` |
| Active content from uploads and previews | `upload.rs` (`looks_like_svg`, `preview`, `preview_allowed_extension`), `crates/oxwire/src/upload/s3.rs` (`finalize`) | Fuzz `upload`; test `temporary_files_are_scoped_and_served_as_attachments`; conformance `uploads`, `uploads-s3` |
| Header injection through an S3 client file name | `upload.rs` (`valid_client_name`, `multipart_head`) | Fuzz `upload` (an accepted name stays inside its quoted `filename`) |
| Module paths | `crates/oxwire/src/modules.rs` (`decode_name`, manifest lookup) | Fuzz `module_name`; tests `exact_module_codec`, `module_routes_only_serve_the_manifest_entry_and_kind` |
| XSS through `wire:snapshot`, `wire:effects` and root attributes | `crates/oxwire-core/src/html.rs` (`escape_attribute`, `splice_root`) | Fuzz `root` (no raw `"`, `'`, `<`, `>` or bare `&`; the template is untouched); test `root_splicing_preserves_original_markup_and_php_escaping` |
| XSS or frame spoofing through streamed content | `stream.rs` (`frame`, `final_payload`; text escaped by `Stream::append`) | Fuzz `stream` (single-line ASCII JSON chunks; returned data never carries the stream marker); tests `returned_data_cannot_be_interpreted_as_a_stream_frame`, `streaming_persists_session_and_only_trusted_content_reaches_the_frame` |
| Client-chosen JSON calls, session keys, cache keys, legacy attributes | `endpoint.rs` (JSON calls need the signed `memo.json` and `memo.async`), `crates/oxwire/src/session.rs`, `crates/oxwire/src/computed.rs`, `crates/oxwire/src/legacy.rs` | Tests `bundled_json_denial_cannot_run_the_action_or_shift_returns`, `session_properties_are_typed_and_isolated_between_browser_sessions`, `computed_keys_scope_by_instance_or_component_share_and_expire`, `legacy_rules_filter_and_protect_adjacent_fields_in_whole_writes_and_relations` |
| CSRF | The framework's `PreventRequestForgery` on the web group; `endpoint.rs` (`Ingress` keeps the raw body for it) | Test `raw_updates_stock_csrf_and_action_shims`; fuzz `update_request` (wrong tokens) |

## Fuzz targets

`fuzz/` is a cargo-fuzz workspace with a committed, minimised seed corpus per target in `fuzz/corpus/<target>`.
Every target turns a guarantee into an assertion, so a failure is a crash, not just a panic in a parser. Internal
entry points are exposed only to `cargo fuzz` builds, through `oxwire::fuzzing` (compiled with `--cfg fuzzing`).

| Target | Input | Asserts |
| --- | --- | --- |
| `snapshot` | raw bytes, as an update envelope, a snapshot and signed `data` | no panic; retained children are signed kids; typed hydration re-encodes to the same state |
| `snapshot_roundtrip` | typed state, kids, a children splice, one changed byte | valid snapshots round-trip; well-formed hints are accepted; nothing that verifies differs from what was signed |
| `update_path` | `path` / JSON value pairs on a sample with locked, model, upload, skipped, keyed-list, map and `as_string` fields | refused writes change nothing; locked paths are refused; protected fields never change; new rows and entries hold defaults; the result round-trips |
| `arguments` | positional and named parameters, event dispatches | binding never panics; extra arguments are refused; event names stay positional |
| `root` | HTML and an attribute value | escaping is complete and reversible; insertion leaves the template untouched; the root tag is stable |
| `upload` | handles, scopes, times, file names, first bytes, extensions | handles are canonical and verify only as issued, in scope and in time; names stay in their header; previews only for configured types |
| `stream` | frame fields and returned values | chunks are single-line ASCII JSON; the final payload is ASCII and never carries the stream marker |
| `lazy` | containers, parameters, target instances, one changed byte | unsigned containers fail; signed ones load only into their own instance with exactly their parameters |
| `island` | malformed grants, names and tokens, altered envelope, recipient instance | wrong-purpose, altered and cross-instance grants fail |
| `date_input` | a zone selector byte and date or time input text | no panic in any zone; an accepted date formats to PHP's ATOM string (wall time kept, offset to the minute) that parses back to the same string; serde keeps the exact instant; the typed wire edit agrees with `Date::parse`; an accepted time round-trips |
| `module_name` | module route names | decoded names are valid component names that re-encode exactly; every valid name decodes |
| `query` | HTTP query strings (nested-bracket, literal, and JSON-bearing values) under default and tight limits | no panic; byte, pair-count, nesting-depth and container-entry limits hold; normalized top-level keys and trimmed normal-request leaves |
| `update_request` | whole update requests against an in-process app (sessions, CSRF, rate limits, replay) | nothing panics; a forged snapshot reaches no application callback; returned snapshots keep locked values and never carry skipped fields |

Run one with `cargo +nightly fuzz run <target>`. CI builds every target and runs each for a few seconds on its
corpus (`.github/workflows/fuzz.yml`). Before a release, run each for 15 minutes or more and commit new
minimised inputs (`cargo fuzz cmin`).

### Pre-release run, 8 December 2026

All twelve targets ran for 15 minutes 42 seconds each, as two 471-second runs (`-max_total_time=470`) on a persistent
work corpus, one target at a time. The toolchain was `nightly-2026-11-15` (the one CI pins) with `cargo-fuzz` 0.13.2,
`cargo fuzz run -O`, AddressSanitizer, `-timeout=10` and `-rss_limit_mb=4096`. There were **no crashes, timeouts or
out-of-memory stops** at the counted commits. The work corpora began as the corpora of earlier runs on older bases, so
the `cov` and `ft` numbers include what those runs found; only the runs at the commits below count as evidence.

Two commits are recorded, because Livewire parity changed how a date is written after the first pass:
- `c756b56` (`c47feae` plus the offset-with-seconds and out-of-range-float fixes) for seven targets;
- `8277521` (that plus the wire spelling below) for the five whose input reaches date or snapshot-value decoding:
  `date_input`, `snapshot`, `snapshot_roundtrip`, `update_path` and `update_request`.

The `8277521` change only affects how a date is written to the wire (`date::atom`) and what `is_atom` accepts when a
tuple of type `cbn` is checked. The seven targets left at `c756b56` have no date field or date tuple in their input
(`root`, `arguments`, `upload`, `stream`, `lazy`, `module_name` and `island` are string, handle or HTML parsers; none
builds a `Date`, a `cbn` tuple or a `ScalarCodec::Date`). The two state-shaped targets that could reach it
(`update_path`, `update_request`) were re-run too, even though their sample state has no date field.

| Target | Commit | Run time | Executions | Edges (`cov`) | Features (`ft`) | Work corpus | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| `snapshot` | `8277521` | 15m 42s | 7.76M | 4,278 | 13,980 | 2,138 | clean |
| `snapshot_roundtrip` | `8277521` | 15m 42s | 0.25M | 10,732 | 24,105 | 1,477 | clean |
| `update_path` | `8277521` | 15m 42s | 0.53M | 4,930 | 15,945 | 1,876 | clean |
| `update_request` | `8277521` | 15m 42s | 0.07M | 46,035 | 95,782 | 1,387 | clean |
| `date_input` | `8277521` | 15m 42s | 25.39M | 2,739 | 4,425 | 353 | clean |
| `root` | `c756b56` | 15m 42s | 8.38M | 1,105 | 5,800 | 1,678 | clean |
| `arguments` | `c756b56` | 15m 42s | 1.63M | 2,266 | 8,409 | 956 | clean |
| `upload` | `c756b56` | 15m 42s | 8.38M | 991 | 2,104 | 228 | clean |
| `stream` | `c756b56` | 15m 42s | 0.64M | 1,824 | 9,636 | 815 | clean |
| `lazy` | `c756b56` | 15m 42s | 0.45M | 2,290 | 12,153 | 798 | clean |
| `module_name` | `c756b56` | 15m 42s | 19.06M | 302 | 1,221 | 104 | clean |
| `island` | `c756b56` | 15m 42s | 2.23M | 1,485 | 3,529 | 295 | clean |

Executions are the sum of the two runs and include each run's replay of the work corpus. The work corpus is the
coverage-minimal set (`cargo fuzz cmin`) after the runs. Only `date_input` has a refreshed seed corpus: 64 inputs
spread across the size range, together with the hand-written seeds and the inputs of the findings below. The other
committed corpora are unchanged.

Findings of this campaign, all fixed with regression tests:
- `date_input`: an offset with seconds, such as the local mean time of Lord Howe before 1895 (`+10:36:20`) or an
  explicit `+02:03:59`, was refused by the parser, and the serde and wire-edit strings rounded it to whole minutes, so
  the instant moved by the dropped seconds. Offsets with seconds now parse, and serde and wire edits keep them exactly.
  The snapshot string follows PHP's `DATE_ATOM`, as Livewire 4.4.11 does for all five date classes: the seconds are
  dropped and the wall time kept, and a negative offset under a minute prints as `-00:00`. The PHP value-codecs oracle
  (`conformance/php/record-value-codecs.php`) covers three such inputs
  (`date::tests::offsets_with_seconds_follow_php_on_the_wire_and_stay_exact_inside`).
- `snapshot`: a signed snapshot number with an exponent past the `f64` range (`1E1534901638`) hydrated as infinity,
  a state that `dehydrate` then refused. Hydration now refuses it
  (`transport::tests::out_of_range_floats_do_not_hydrate`).

Under ASan, `arguments`, `stream`, `lazy` and `update_request` grow by a few kilobytes of RSS per execution, up to
about 3 GB in 16 minutes. This is the sanitizer's bookkeeping, not Oxwire:
- replaying one input 100,000 times stays flat;
- the same `arguments` run built without a sanitizer stays at 40 MB for 1M executions, at about 17,000 per
  second, against about 2,000 per second under ASan.

Earlier out-of-memory stops in this target had the same cause: 31 MB of live heap against 4 GB of RSS. Use
`-rss_limit_mb=4096` or more for long runs.

The earlier campaign's fixes are in #27 and its `CHANGELOG.md` entries.

**Golden vectors** for the MAC (`crates/oxwire-core/tests/golden/`): literal versus escaped Unicode, negative
zero, exponents, integer boundaries, nested containers, a `children` key inside `data`, and keys containing `}`
and `$`.

**Differential negative cases** (`conformance/`), run against both Livewire and Oxwire under production error
handling: a flipped checksum byte, a locked path set, a hook called, a typed value refused, an oversized body and
a corrupted lazy container. A case Livewire answers with 419 must also be 419.

### Release run for 0.2.0, 9 December 2026

All twelve targets ran again at `ebf52f1`, the 0.2.0 release candidate, for 15 minutes 42 seconds each: two 471-second
runs (`-max_total_time=470`) on the persistent work corpus, one target at a time and in the foreground. The toolchain,
`cargo-fuzz` version and flags are those of the 0.1.0 run (`nightly-2026-11-15`, `cargo-fuzz` 0.13.2,
`cargo fuzz run -O`, AddressSanitizer, `-timeout=10`, `-rss_limit_mb=4096`). There were **no crashes, timeouts or
out-of-memory stops**.

Every target was re-run, including the ones the delta does not seem to reach. The delta since `v0.1.0` (`e81412d`)
moves oxblade to 0.5 for every binary, bumps serde to 1.0.230, and changes wire shapes, the component spread
provenance, validation and URL-factory gating in `oxwire-core` and `oxwire`. The fuzz binaries link all of it, so no
target is left at its 0.1.0 row. The one `update_request` run that the 590-second limit cut short is not counted; it
was repeated in full.

| Target | Commit | Run time | Executions | Edges (`cov`) | Features (`ft`) | Work corpus | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| `snapshot` | `ebf52f1` | 15m 42s | 8.74M | 4,324 | 14,334 | 2,202 | clean |
| `snapshot_roundtrip` | `ebf52f1` | 15m 42s | 0.26M | 10,748 | 24,446 | 1,581 | clean |
| `update_path` | `ebf52f1` | 15m 42s | 0.57M | 5,025 | 16,584 | 1,978 | clean |
| `update_request` | `ebf52f1` | 15m 42s | 0.07M | 46,560 | 97,048 | 1,571 | clean |
| `date_input` | `ebf52f1` | 15m 42s | 27.82M | 2,744 | 4,430 | 348 | clean |
| `root` | `ebf52f1` | 15m 42s | 9.01M | 1,113 | 5,880 | 1,714 | clean |
| `arguments` | `ebf52f1` | 15m 42s | 1.94M | 2,308 | 8,543 | 1,049 | clean |
| `upload` | `ebf52f1` | 15m 42s | 8.16M | 1,000 | 2,331 | 250 | clean |
| `stream` | `ebf52f1` | 15m 42s | 0.58M | 1,827 | 9,761 | 925 | clean |
| `lazy` | `ebf52f1` | 15m 42s | 0.51M | 2,289 | 12,331 | 957 | clean |
| `module_name` | `ebf52f1` | 15m 42s | 21.74M | 302 | 1,221 | 140 | clean |
| `island` | `ebf52f1` | 15m 42s | 1.96M | 1,485 | 3,532 | 297 | clean |

Executions are the sum of the two runs and include each run's replay of the work corpus. The work corpus is the
coverage-minimal set (`cargo fuzz cmin`) after the runs. The committed seed corpora are unchanged. The ASan memory
growth described below showed again in `arguments`, `stream` and `lazy` (about 3.5 GB RSS), under the 4 GB limit.

### Release run for 0.2.1, 9 December 2026

All twelve targets ran at `474e2e6`, the 0.2.1 release candidate, for 15 minutes 42 seconds each: two 471-second runs
(`-max_total_time=470`) on the persistent work corpus, one target at a time and in the foreground. The toolchain,
`cargo-fuzz` version and flags are those of the 0.2.0 run (`nightly-2026-11-15`, `cargo-fuzz` 0.13.2,
`cargo fuzz run -O`, AddressSanitizer, `-timeout=10`, `-rss_limit_mb=4096`). There were **no timeouts or out-of-memory
stops**, and **no crashes at `474e2e6`**. One crash was found on the way, at `95527da`, and fixed in this commit.

The run was planned at `95527da` (`v0.2.0` plus #101: oxblade 0.5.1 and component spread provenance validated through
`ComponentContext::forwarded_keys`). The candidate moved twice:
- `980764b` (#105) maps one Blade error to a different HTTP status in `crates/oxwire/src/page/inline.rs` and
  `page.rs`. That is HTTP error mapping only. It adds a `MountInputError` type and no input parser;
- `474e2e6` (this branch) adds the fix below.

The `474e2e6` commit contains both, so every target was re-run in full there, rather than only the ones that reach
`page.rs`. That includes `update_request`, the one target that renders pages and maps their errors. The `95527da` runs
of `snapshot` (two clean runs, 8.70M executions) and the first `snapshot_roundtrip` run (clean) are not counted. The one
`snapshot` run that the 590-second limit cut short while the fuzz binary was built is also not counted.

**Crash, `snapshot_roundtrip`, at `95527da`.** In the second run, after about 118,000 executions, `KEYS.sign(..)`
returned `Err(Dehydrate)` and the target's `unwrap` panicked (`crash-39d2f0c0…`). The state held a map entry whose key
was `$serde_json::private::RawValue` (the fuzzer took it from serde_json's own strings). `dehydrate` accepted the
state, but the strict JSON reader that `sign` uses to check its own output refuses serde_json's reserved keys, so
signing failed. The failure was already closed (an error, never a bad or unsigned snapshot), and `json.rs` is unchanged
since 0.2.0. The bug was the late, surprising failure: `dehydrate`
now refuses a reserved key anywhere in the data with `Error::Dehydrate`. Regression test:
`dehydrate_rejects_serde_json_reserved_map_keys` in `crates/oxwire-core/tests/protocol.rs`. The target accepts that
error only when the typed state holds such a key, and the input is kept as a seed in `fuzz/corpus/snapshot_roundtrip`.
After the fix `snapshot_roundtrip` ran clean twice.

| Target | Commit | Run time | Executions | Edges (`cov`) | Features (`ft`) | Work corpus | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| `snapshot` | `474e2e6` | 15m 42s | 7.90M | 4,373 | 14,951 | 2,386 | clean |
| `snapshot_roundtrip` | `474e2e6` | 15m 42s | 0.24M | 10,972 | 25,698 | 1,754 | clean |
| `update_path` | `474e2e6` | 15m 42s | 0.53M | 5,073 | 17,058 | 2,080 | clean |
| `update_request` | `474e2e6` | 15m 42s | 0.07M | 46,296 | 98,201 | 1,666 | clean |
| `date_input` | `474e2e6` | 15m 42s | 27.22M | 2,744 | 4,433 | 346 | clean |
| `root` | `474e2e6` | 15m 42s | 9.15M | 1,114 | 5,904 | 1,726 | clean |
| `arguments` | `474e2e6` | 15m 42s | 2.23M | 2,486 | 8,873 | 1,151 | clean |
| `upload` | `474e2e6` | 15m 42s | 8.09M | 1,001 | 2,333 | 249 | clean |
| `stream` | `474e2e6` | 15m 42s | 0.62M | 1,827 | 9,820 | 965 | clean |
| `lazy` | `474e2e6` | 15m 42s | 0.51M | 2,291 | 12,383 | 1,008 | clean |
| `module_name` | `474e2e6` | 15m 42s | 22.48M | 302 | 1,221 | 155 | clean |
| `island` | `474e2e6` | 15m 42s | 2.41M | 1,485 | 3,531 | 300 | clean |

Executions are the sum of the two runs and include each run's replay of the work corpus. The work corpus is the
coverage-minimal set (`cargo fuzz cmin`) after the runs. The only committed seed change is the regression input above.
The ASan memory growth described below showed again in `arguments`, `stream` and `lazy` (about 3.6 GB RSS), under the
4 GB limit.

### Release run for 0.4.0, 14 December 2026

All thirteen targets (the original twelve plus the new `query` target covering `url::component_query`,
`url::literal_query`, and `url::decode`) ran at `3e8f773`, the 0.4.0 release candidate, for 15 minutes 42 seconds each:
two 471-second runs (`-max_total_time=470`) on the persistent work corpus, one target at a time and in the foreground.
The toolchain, `cargo-fuzz` version and flags are those of earlier releases (`nightly-2026-11-15`, `cargo-fuzz` 0.13.2,
`cargo fuzz run -O`, AddressSanitizer, `-timeout=10`, `-rss_limit_mb=4096`). There were **no crashes, timeouts or
out-of-memory stops** across 75.1M total executions.

| Target | Commit | Run time | Executions | Edges (`cov`) | Features (`ft`) | Work corpus | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| `query` | `3e8f773` | 15m 42s | 2.16M | 2,403 | 11,708 | 2,128 | clean |
| `snapshot` | `3e8f773` | 15m 42s | 7.05M | 4,127 | 13,422 | 1,893 | clean |
| `snapshot_roundtrip` | `3e8f773` | 15m 42s | 0.20M | 10,973 | 25,114 | 1,376 | clean |
| `update_path` | `3e8f773` | 15m 42s | 0.48M | 4,700 | 13,117 | 1,320 | clean |
| `update_request` | `3e8f773` | 15m 42s | 0.06M | 45,689 | 93,733 | 1,115 | clean |
| `date_input` | `3e8f773` | 15m 42s | 26.45M | 2,760 | 4,441 | 301 | clean |
| `root` | `3e8f773` | 15m 42s | 6.62M | 1,076 | 5,594 | 1,483 | clean |
| `arguments` | `3e8f773` | 15m 42s | 1.33M | 2,078 | 8,081 | 771 | clean |
| `upload` | `3e8f773` | 15m 42s | 7.63M | 991 | 2,091 | 216 | clean |
| `stream` | `3e8f773` | 15m 42s | 0.61M | 1,827 | 9,550 | 807 | clean |
| `lazy` | `3e8f773` | 15m 42s | 0.47M | 2,294 | 12,065 | 814 | clean |
| `module_name` | `3e8f773` | 15m 42s | 20.10M | 302 | 1,221 | 106 | clean |
| `island` | `3e8f773` | 15m 42s | 2.00M | 1,489 | 3,535 | 301 | clean |

Executions are the sum of the two runs and include each run's replay of the work corpus. The work corpus is the
coverage-minimal set (`cargo fuzz cmin`) after the runs. `fuzz/corpus/query` includes 64 minimised inputs spread across
the size range alongside the 8 hand-written seeds; the other twelve committed seed corpora are unchanged.

## Reporting

Report vulnerabilities privately, as [`SECURITY.md`](../SECURITY.md) says. An issue that also affects Livewire
is reported to Livewire's maintainers through their own security policy.
