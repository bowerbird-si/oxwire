# Threat model

What Oxwire protects, where untrusted input enters, the threats and their mitigations, what stays with the
application, and how the parsers are tested. Written 5 December 2026, before implementation; it is final before
the first release. The design is in [`SPEC.md`](SPEC.md).

Oxwire takes untrusted JSON and turns it into calls on application code, so it is security-sensitive
(`security_sensitive = true`). Before each release it needs this threat model, fuzz targets for every parser of
untrusted input with committed corpora, and an independent `review-port` audit and security review of the
release candidate.

## The model

- **The browser is untrusted.** Every byte of an update request, an upload, a preview or module request and a
  navigation request may be chosen by an attacker, including one who has read a valid page and its snapshots.
- **The application's code and templates are trusted.** Components, actions, hooks, views and the routes the
  app registers are code the app's authors wrote.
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

## Trust boundaries

| Boundary | What crosses it | Authority on the far side |
| --- | --- | --- |
| Update request (`POST /oxwire/update`) | the envelope: snapshots, updates, calls, the `_token` | the snapshot's MAC, the compile-time registry and action tables, the generated write policies |
| The `children` splice | the client's live map `{key: [tag, id]}` inside the snapshot | signed `memo.kids` only; the client map selects among known children |
| Lazy containers (`__lazyLoad`) | a signed container with mount parameters | the lazy key, the named instance and its pending state |
| Upload endpoint (`POST /oxwire/upload`) | multipart files, the signed URL, `X-CSRF-TOKEN` | the signed URL's scope, the ingress rules |
| `_finishUpload`, `_removeUpload` | upload handles | full-length MACs scoped to session, instance, field and expiry |
| S3 direct upload | bytes PUT straight to the bucket | validation of the stored object at `_finishUpload` |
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
4. **Bounded decoding.** A body cap (1 MiB by default), at most 200 components and 50 calls per request, 10
   path segments, serde_json's recursion limit, and per-string and per-array caps on update values, all
   configurable. Limits fail with 413.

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

**Session binding (opt-in, off by default).** Livewire's snapshots are bound to nothing but the key. CSRF is
checked per request, so a current token, or the framework's same-origin Fetch Metadata check, can carry an older
snapshot. Any default binding creates at least one observable difference: a 419 after logout, even on a public
page. So the default is off ([decision 0006](decisions/0006-session-binding-opt-in.md)), and two modes are
available:

- **`oxwire.bind = "session"`** adds `memo.bind = HMAC(bind key, per-session secret)`. The secret
  (`_oxwire_bind`) is created under the session's own write and survives `regenerate()`, so logging in on the
  page keeps working. It is dropped by `invalidate()`, which logout calls. A snapshot from another session, or
  from before a logout, is a 419.
- **`"strict"`** also binds the user and the configured tenant. The comparison runs after the framework has
  resolved authentication and tenancy, and before any component hook.

The security docs recommend `session`. Both modes are tested for login, logout, a tenant switch, and two pages
mounting at once (so that one page can't be stranded with a discarded secret).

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

**Component guards** are an optional extra: an async check on mount and on every update, before models load,
hooks run or anything renders.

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
  the temporary prefix. The app never sees those bytes on the way in, so `_finishUpload` validates the stored
  object itself, and the app then reads, previews or saves only that validated version:
  1. `HEAD` the object for size and content type;
  2. read the first bytes for sniffing;
  3. apply the field's `#[upload]` rules;
  4. pin the result: the object version where the bucket supports versioning, otherwise a copy to an immutable
     private key.

  The framework's S3 signer sets only bucket and key, so content type and size are checked after the upload
  instead of in the signature.
- Temporary files older than 24 hours are removed by a scheduled job (`oxwire:clean-uploads`) on local disks.
  `oxwire:configure-s3-upload-cleanup` sets the bucket lifecycle rule, as Livewire's command does.

## Trust rules for the composition features

Each rule says where the authority comes from. In every case it is the signed snapshot or the server's own
templates and manifest, never request data.

- **Islands.** The browser sends only an island **name** and a **mode**. The server finds the matching entries in
  the component's signed `memo.islands` inventory and takes each compiled token from there. An unknown name is a
  no-op, as in Livewire. Incoming modes are limited to `morph`, `append` and `prepend`. `__lazyLoadIsland` is an
  internal render step, accepted only for an island the inventory marks as lazy and not yet loaded. Marker values
  (`name`, `token`, `id`) are restricted to `[A-Za-z0-9_.-]`, so they can't contain `|`, `=` or `-->`.
- **Slots.** Slot target ids come from the verified parent-child relationship in `memo.kids`. Lazy slot HTML is
  restored only from the authenticated `memo.slots`. The CRC tokens in slot markers only pair markers in the DOM
  and carry no authority.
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
| Losing access while a page is open | Persistent middleware re-run on every update through executable route matching, origin and route checks, optional component guards |
| Snapshot replay across sessions | Opt-in `memo.bind` (`session`, `strict`), off by default for parity and recommended in the docs; current-principal authorization in actions |
| Replay of an older snapshot in the same session | Documented: authorize in actions, make side effects idempotent; the release token for deploys |
| Child-component substitution or stub injection | Signed `kids` descriptors; the client map only selects; the tag from trusted data; the bundle checked as a whole |
| Lazy container moved to another instance | The container names the instance and is accepted only while pending |
| CSRF on updates and uploads | The framework's `PreventRequestForgery` (`_token` in the body; `X-CSRF-TOKEN` on uploads) |
| XSS through `wire:snapshot` and `wire:effects` | Attribute escaping identical to `htmlspecialchars(ENT_QUOTES)`, fuzzed |
| XSS through `wire:` expressions built with `{{ }}` | Docs, `@js`, a `blade:check` lint |
| XSS through streamed content | Escaped text by default; trusted HTML only as `oxblade::Html` |
| Secrets in public state | Everything public is visible in the page; `#[wire(skip)]`; docs, and a debug warning for fields named like secrets |
| Upload abuse (path traversal, oversized, executable or active content) | Signed scoped URL, throttle, ingress validation, random names, a private directory, full MAC handles; S3 objects validated and pinned before use; previews with `nosniff`, a sandbox CSP and attachment disposition for active types |
| Client-chosen islands, slots, reactive skips, JSON calls, session keys, cache keys, module paths, legacy model attributes | Authority only from the signed snapshot or the server's templates and manifest |
| Denial of service by payload or by fan-out | Body, component, call, depth and value caps (413); request-wide caps on child count, depth, mount work and output bytes for the two-pass render; a forged placeholder is ignored |
| Concurrent updates racing on the session | Documented: the framework has no session locking and saves after every request, so overlapping requests (`wire:model.live`, async actions) can lose flash or session writes |
| Leaked or compromised `APP_KEY` | Forged snapshots can set any state but can't choose code; remove the key from the accepted list at once |
| Open redirect | Redirects come only from server code (`cx.redirect`), never from request data |

## Residual risks

What Oxwire doesn't solve, and the docs say so:

- **Replay within a session.** No binding mode stops replay of an older snapshot from the same session.
  Authorize the current principal in every action, never trust component state for authority, and make one-shot
  side effects idempotent.
- **Binding is off by default.** Without it, a snapshot stays valid across sessions and after logout, as in
  Livewire. In `session` mode, a guest's snapshot stays valid after that guest logs in, as in Livewire.
- **The cookie session driver** makes revocation weak, and streamed runs can't persist session writes with it:
  the headers are already sent.
- **Session races.** Overlapping requests from one session can lose writes.
- **Public state is public.** Every field not marked `#[wire(skip)]` is readable in the page.
- **A leaked `APP_KEY`** lets an attacker forge any state of any component until the key is removed. It doesn't
  let them choose code.
- **`#[computed(cache)]`** is shared across users by design.
- **Application code** (actions, hooks, `Deserialize` impls) still runs on untrusted values.
- **The `wire:` escaping trap** is the template author's to avoid; the lint catches the common form.

## Fuzz targets and golden vectors

**Fuzz targets**, with committed corpora:

- snapshot verification and parsing, including the children splice;
- the update path parser and the generated write policies, on sample components;
- call parameter binding;
- the root-element scanner and the attribute splicer;
- the upload handle parser;
- the stream chunk writer.

**Golden vectors** for the MAC: literal versus escaped Unicode, negative zero, exponents, integer boundaries,
nested containers, a `children` key inside `data`, and keys containing `}` and `$`.

**Differential negative cases**, run against both Livewire and Oxwire under production error handling: a flipped
checksum byte, a locked path set, a hook called, a tuple sent in an update, an oversized body. Both must answer
with the same status code.

## Reporting

Report vulnerabilities privately, as [`SECURITY.md`](../SECURITY.md) says. An issue that also affects Livewire
is reported to Livewire's maintainers through their own security policy.
