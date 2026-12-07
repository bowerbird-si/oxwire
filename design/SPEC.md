# Oxwire: specification

The authority on what Oxwire does. Change it in the same pull request as the behaviour.

Written 5 December 2026. The parity matrix tracks which features have been verified. The threat model
is in [`threat-model.md`](threat-model.md) and the open choices are decided in [`decisions/`](decisions/).

## Contents

- [Purpose](#purpose)
- [Decisions at a glance](#decisions-at-a-glance)
- [What Rust adds over Livewire](#what-rust-adds-over-livewire)
- [Borrowed behaviour: the Livewire 4 protocol](#borrowed-behaviour-the-livewire-4-protocol)
- [Parity: what "drop-in" means](#parity-what-drop-in-means)
- [Public API](#public-api)
- [Configuration](#configuration)
- [Behaviour at the edges](#behaviour-at-the-edges)
- [Crates and integration](#crates-and-integration)
- [The JavaScript bundle](#the-javascript-bundle)
- [Docs and demo](#docs-and-demo)
- [Build order](#build-order)
- [Framework gaps](#framework-gaps)
- [Out of scope](#out-of-scope)
- [Appendix: one round trip](#appendix-one-round-trip)

## Purpose

Server-driven, reactive components for Laravel for Rust, rendered with oxblade and driven by Livewire's own
JavaScript, and not affiliated with Livewire. Community package, not affiliated with Laravel.

Oxwire implements the server side of Livewire 4's wire protocol in Rust. The browser runs Livewire's prebuilt
`livewire.min.js` from tag v4.4.11, byte for byte. A component is a plain Rust struct; its view is an oxblade
template; `wire:click`, `wire:model`, `$wire` and the rest of Livewire's client work as they do in a Laravel
app.

**For whom.**

- Teams moving a Livewire 4 app to Laravel for Rust, who want their views, their Alpine code and their users'
  experience to stay the same.
- Rust developers who want server-driven interactivity without writing a JavaScript front end.
- Authors of UI kits built on Livewire, whose CSS and Alpine code carry over unchanged.

**What v0.1 is.** A drop-in replacement for Livewire 4, written as idiomatic Rust rather than ported line by
line ([decision 0009](decisions/0009-full-parity-idiomatic-rust.md)). Every Livewire 4 feature is in v0.1, and
everything a user or the browser can observe behaves as in Livewire 4.4.11. [Parity](#parity-what-drop-in-means)
defines that and how each feature is proven.

**What it does not do.**

- It doesn't ship its own client, fork Livewire's or compile one to WASM
  ([decision 0002](decisions/0002-livewire-js-unchanged.md)).
- It doesn't run PHP or read PHP component classes. Components are rewritten in Rust; Blade views migrate with
  oxblade's migration tool.
- It doesn't accept the `<livewire:…>` tag or `@livewire` directives. Those names belong to Livewire; Oxwire's
  spellings are `<oxwire:…>` and `@oxwire`.
- It doesn't follow Livewire 5 (see [out of scope](#out-of-scope)).

## Decisions at a glance

| Topic | Decision |
| --- | --- |
| Client | Livewire's prebuilt `livewire.min.js` and `livewire.csp.min.js`, byte for byte, from tag v4.4.11 (commit `53f6c77`, 1 December 2026). No WASM, no fork ([0002](decisions/0002-livewire-js-unchanged.md), [0003](decisions/0003-pin-livewire-4-4-11.md)). |
| Protocol | Livewire 4's envelope, snapshot, memo, effects, markers and status codes. Oxwire's own checksum, which the client never reads. |
| State | A plain Rust struct with serde. Types come from the struct, never from the wire. Containers go out in the `[value, {"s":"arr"}]` shape the client expects, with constant meta that Oxwire never reads ([0004](decisions/0004-transport-encoding.md)). |
| Updates | A derive generates a typed setter and a write policy per field path. After batch structural validation, each write checks the live path and protected descendants before its own updating hook. |
| Actions | A compile-time table of the `pub` methods in `#[oxwire::actions]`. Nothing else is callable. |
| Signing | HMAC-SHA256 over the exact snapshot bytes ([0005](decisions/0005-byte-exact-snapshot-mac.md)), with keys derived from `APP_KEY` by HKDF, one label per purpose. Previous keys accepted, constant-time compare, failures rate-limited. |
| Binding | Session binding is opt-in (`session`, `strict`) and off by default, for parity ([0006](decisions/0006-session-binding-opt-in.md)). |
| Authorization on updates | Persistent middleware re-runs the listed policies on the original route on updates, as in Livewire, through executable route matching ([0007](decisions/0007-persistent-middleware-route-matching.md)). Component guards are an optional extra. |
| Templates | oxblade. `<oxwire:counter :count="5" />` and `@oxwire('counter', {count: 5})`. Morph markers from an oxblade compile hook. Child mounts use a two-pass render ([0008](decisions/0008-two-pass-render.md)). |
| Crates | `oxwire` (the Laravel for Rust adapter), `oxwire-core` (protocol, signing, paths; framework-free), `oxwire-macros`. One repository, lockstep versions. |
| Drift | A differential suite drives the pinned JavaScript against a pinned Laravel 13 and Livewire 4.4.11 app and against Oxwire, with the same user interactions, and compares requests, HTML, snapshots, effects and status codes. A browser suite runs on every pull request. |
| Scope | v0.1 is full Livewire 4 parity: every row of the parity matrix, each proven by a differential case. |

## What Rust adds over Livewire

Oxwire keeps Livewire's client and behaviour. On the server, Rust adds the following. The performance points
are design expectations until `kit bench` measures them; the README makes no speed claim without numbers.

**Safety by construction**

- **No wire-selected hydration.** Snapshots carry no class names. Types come from the struct, so the class of
  bug behind CVE-2025-54068 can't occur, even with a leaked `APP_KEY` ([threat model](threat-model.md#the-cve-2025-54068-lesson)).
- **Only declared actions are callable.** Each component has a compile-time action table. In Livewire every
  public method is an endpoint, including a forgotten helper.
- **Locked fields at any depth** (`form.owner_id`, `items[n].price`). Livewire's `#[Locked]` only works on
  top-level properties.
- **A separate key per purpose**, derived from `APP_KEY` with HKDF, and optional session binding.

**Mistakes caught before deploy**

- **Typed state.** Renaming a field, changing its type or adding an enum variant is checked by the compiler.
  Enums with data are allowed; Livewire only supports backed enums.
- **The `wire:` lint (v0.1).** Oxwire exports each component's action names, listener names and writable paths
  to oxblade's `blade:check`, building on
  [bowerbird-si/oxblade#40](https://github.com/bowerbird-si/oxblade/issues/40). The check then reports, before
  deploy:
  - `wire:click="incremnt"` (no such action);
  - `wire:model="form.titel"` (no such path);
  - `wire:model` on a locked or model field;
  - `$wire.$set` on an unknown path;
  - props that a component's `mount` doesn't take;
  - `{{ }}` inside `wire:` and `x-` attribute values (the [escaping trap](#templates-and-directives)).

  Livewire can't check any of these, because PHP has no static view of a component.

**Runtime**

- **No per-request framework boot.** PHP rebuilds the app on every request unless it runs Octane. Reading state
  is serde decoding, not reflection.
- **Concurrency inside one request.** Child mounts run in parallel, models load in batches, and independent
  components in a bundled request can be processed at the same time. Livewire does all of it one after another.
- **Native async streaming.** Livewire's `stream()` flushes output buffers and doesn't work under Octane. In
  Oxwire it is an ordinary async response.
- **Lower memory per connection**, which matters for polling and `wire:model.live` traffic.

**Deployment**

- **One binary.** The Livewire JavaScript is embedded, so there is no npm, no Node and no `vendor:publish`.
- **Clean reloads after a deploy.** A deploy that changes a component's state struct produces a "page expired"
  reload through the release token, instead of a type error halfway through an update.

**Where Rust doesn't help.** The docs say this plainly:

- Speed as users feel it is dominated by the network round trip.
- Changing component code needs a recompile. Template edits still hot-reload.
- Livewire 4's PHP-in-Blade single-file components become Rust code next to a view.

## Borrowed behaviour: the Livewire 4 protocol

Oxwire follows [Livewire](https://github.com/livewire/livewire) (MIT, copyright Caleb Porzio) at tag v4.4.11:
its PHP in `src/`, its client in `js/` and its built bundle in `dist/`. File references below are to that tag.
The repository's `docs/the-livewire-protocol.md` is stale (it still shows v3's `"s":"array"` and `path` in
calls), so this spec follows the source. The README and `NOTICE` credit Livewire.

### Which version, and why

Livewire 4.0.0 shipped on 14 January 2026; 4.4.11 is the latest tag (1 December 2026). Diffing 4.0.0, 4.1.0,
4.2.0, 4.3.0, 4.4.0, 4.4.5 and 4.4.11 shows the envelope, the checksum scheme, the call shape, `returnsMeta`,
signed upload paths and lazy loading unchanged across 4.x. The changes inside 4.x were server-side hardening (a
header guard in 4.2.0; `origin`, `route` and `parent` memo checks after 4.4.5) and one additive response form
(`{"skip": true, "id"}` in 4.3.0). Oxwire pins 4.4.11 and expects only additive changes until Livewire 5
([decision 0003](decisions/0003-pin-livewire-4-4-11.md)).

### Endpoints

The client never derives URLs. It reads them from the script tag or `window.livewireScriptConfig`
(`js/utils.js:430-520`), so Oxwire picks its own paths.

| Endpoint | Livewire 4 | Oxwire default |
| --- | --- | --- |
| Update | `POST /livewire-{hash8}/update` | `POST /oxwire/update` |
| Client JavaScript | `GET /livewire-{hash8}/livewire.min.js?id={hash}` | `GET /vendor/oxwire/livewire.min.js?id={hash}` (the framework's asset route) |
| Source map | `…/livewire.min.js.map` | not shipped; debug builds link to the tag on GitHub |
| Upload | `POST /livewire-{hash8}/upload-file` (temporary signed URL) | `POST /oxwire/upload` |
| Upload preview | `GET /livewire-{hash8}/preview-file/{filename}` (signed) | `GET /oxwire/preview/{filename}` |
| Component script and style modules | `GET …/js/{name}.js`, `…/css/{name}.css`, `…/css/{name}.global.css` | `GET /oxwire/js/{name}.js`, `/oxwire/css/{name}.css`, `/oxwire/css/{name}.global.css` |

Livewire's `{hash8}` (the first 8 hex digits of `sha256(APP_KEY . "livewire-endpoint")`) only avoids
collisions; it isn't a security control. A configurable prefix does the same job.

**Update request guards**, matching Livewire's `RequireLivewireHeaders` and `HandleRequests`:

- The request needs an `X-Livewire` header and `Content-Type: application/json`, otherwise 404.
- The route runs in the `web` middleware group.
- The CSRF token travels only as `_token` in the JSON body. The client sends no CSRF header on updates
  (`js/request/index.js:296-321`). Laravel for Rust's `PreventRequestForgery` already reads `_token` from a JSON
  body first, so the stock middleware works.
- Empty strings and whitespace reach the server unchanged: the framework's global `TrimStrings` and
  `ConvertEmptyStringsToNull` middleware must not touch this route's body. Oxwire reads the raw body itself,
  capped at the payload limit, after the stock CSRF check.

**Script tag** (`FrontendAssets.php:181-236`), which `@oxwireScripts` and auto-injection emit:

```html
<script src="https://app.test/vendor/oxwire/livewire.min.js?id=5b639a71" data-csrf="…" data-update-uri="https://app.test/oxwire/update" data-module-url="https://app.test/oxwire" data-navigate-once="true"></script>
```

**Styles.** `@oxwireStyles` emits Livewire's small `<style>` block verbatim. It hides `[wire:loading]`,
`[wire:cloak]`, `[wire:offline]` and `[wire:dirty]` until the JavaScript takes over, and styles the error dialog
and the progress bar.

**Auto-injection** follows Livewire's `SupportAutoInjectedAssets`: only for status 200 `text/html` responses
that rendered a component and contain `</html>`. Styles go before `</head>`, scripts before `</body>`.

### Request envelope

```json
{ "_token": "<csrf>",
  "components": [
    { "snapshot": "<the snapshot, as a JSON string>",
      "updates":  { "form.address.city": "Ghent", "count": "5" },
      "calls":    [ { "method": "save", "params": [1, "x"], "metadata": { "type": "model.live" } } ] } ] }
```

- `components` holds one entry per component, never two for the same component. The client decides the
  grouping: isolated and lazy components travel alone; children with reactive or modelable bindings ride along
  with their parent as `$commit` calls; `wire:model.live` and `#[Async]` requests may overlap
  (`js/request/interactions.js`).
- `snapshot` is the exact string the server sent, with one edit: the client regex-replaces the first
  `"children":{…}` with its live map `{key: [tag, childId]}` (`js/component.js:242-255`). The regex is
  `"children":\{[^}]*\}` and the result is passed as a JavaScript replacement string. So it only matches an
  object, stops at the first `}`, and treats `$` specially. That is why `memo.children` is excluded from the
  checksum, and why Oxwire always writes the snapshot as `{"memo":{"children":{…}`, with the children object
  first even when it is empty (`{}`, where PHP writes `[]`), so that the client's first match is always that
  one. Child keys that contain anything outside `[A-Za-z0-9_.:-]` are emitted in an encoded form (`k-` plus a
  hex digest), so a key can't contain `}` or `$`. [Signing](#signing) relies on this.
- `updates` is a flat map of dot paths to plain JSON values. The client strips the encoding tuples before
  diffing (`extractData`), so a legitimate client never sends type metadata. The string `"__rm__"` means
  "unset this nested key".
- `calls[i]` is `{method, params, metadata}`. `params` is a JSON list, or an object with only string keys
  (named arguments); anything else is 404. Metadata keys: `type` (`model.live`, `poll`; client scheduling
  only), `renderless`, `island`, `async`.
- Magic methods the server accepts: `$refresh`, `$commit`, `$sync` and `$set` (no-ops; the re-render does the
  work), `__dispatch` (incoming events), `__lazyLoad` (lazy mount), `__lazyLoadIsland`, and the upload methods
  `_startUpload`, `_finishUpload`, `_uploadErrored` and `_removeUpload`.

### Snapshot and memo

```json
{ "memo": { "children": {}, "id": "Xq2b6Yk1PdN4cWzR8tLm", "name": "counter", "path": "counter", "method": "GET",
            "origin": "https://app.test", "route": {"uri": "counter", "domain": null}, "release": "o1-a-1",
            "scripts": [], "assets": [], "errors": [], "locale": "en", "islands": [] },
  "data": { "count": 0 },
  "checksum": "<64 hex>" }
```

Oxwire's key order is fixed: `memo` first, with `children` first inside it, then `data`, then `checksum` last.

**Memo keys the client reads:** `id`, `name`, `children`, `errors` (for `$wire.$errors`), `isolate`,
`lazyLoaded`, `lazyIsolated`, `props`, `bindings`, `bindingsDirectives`, `async`, `json`, `islands`, `scripts`,
`assets`. Everything else (`path`, `method`, `origin`, `route`, `release`, `locale`, `parent`, `slots`,
`attributes`) is server bookkeeping that the client passes back untouched. Oxwire adds its own keys, which the
client ignores: `kids` (signed child descriptors), `bind` (only when session binding is on),
`oxwireUpdatePath` (the resolved update path in strict mode) and `guard` (only
when a component has a guard).

Two client details shape the defaults:

- `assets` must be a list when present.
- An empty `props` or `bindings` object is truthy and makes the client bundle the child with its parent, so
  Oxwire omits those keys when they would be empty.

### Transport encoding

Livewire encodes non-primitive values as `[value, {"s": synthKey, …meta}]` tuples (`arr`, `clctn`, `cbn`,
`enm`, `mdl`, `elcln`, `form`, `wrbl`, `fil`, `std`, `str`), with PHP class names in the meta. The client
unwraps them with `extractData` and never reads the meta. But its tuple test is loose: any two-element array
whose second element is an object with an own `s` key is taken for a tuple, and a two-element array ending in
`null` throws (`Object.keys(null)`), both when a component is constructed and when a response is merged
(`js/utils.js:402-424`, `js/component.js:29-39`, confirmed in the minified bundle). So plain JSON isn't safe: a
user's `vec![x, None]` would break the page ([decision 0004](decisions/0004-transport-encoding.md)).

Oxwire's transport encoding therefore mirrors PHP's shape, generated purely by the server:

- Every array and every object below the top level of `data` is emitted as `[value, {"s":"arr"}]`, which the
  client unwraps exactly as it unwraps PHP's.
- The meta is a constant. It never carries a type or a class, and Oxwire never reads it to decide how to decode
  anything: the verified snapshot is decoded against the Rust struct, which expects the wrapping at every
  container.
- Leaves are plain JSON: strings, numbers, booleans and null. Dates are ISO 8601 strings; enums are their serde
  form.
- Integers outside JavaScript's safe range (±(2⁵³ − 1)) are a dehydrate error naming the field, unless the field is
  marked `#[wire(as_string)]`.

Two field kinds follow PHP's client-visible semantics:

- A **model** field is `[null, {"s":"mdl","key":12}]`, so `$wire.post` is `null` as in Livewire, and the key
  lives in the signed meta. This is the one meta value Oxwire reads, only from the verified snapshot, and only
  decoded as that field's key type.
- An **upload** field is an opaque handle string in Oxwire's own format ([threat model](threat-model.md#uploads)).
  The client never parses PHP's `livewire-file:` prefix; it only forwards `paths` and `tmpFilenames`.

### Signing

Livewire's checksum is `hash_hmac('sha256', json_encode(snapshot minus checksum minus memo.children), APP_KEY)`,
compared with `hash_equals`, with 10 failures per IP per 10 minutes allowed before a 429 (`Checksum.php`). The
release token (`memo.release`) is checked first; a mismatch is a 419, which makes the client offer a reload.

Oxwire keeps the properties of this scheme (an HMAC, a constant-time compare, a rate limit) but not its bytes.
It MACs the exact bytes it sent instead of a re-serialization
([decision 0005](decisions/0005-byte-exact-snapshot-mac.md)):

- **Keys.** Oxwire never uses the raw `APP_KEY` for MACs. It derives one key per purpose with HKDF-SHA256
  (`salt = "oxwire"`, `info` = `"oxwire/snapshot/v1"`, `"oxwire/bind/v1"`, `"oxwire/upload/v1"`,
  `"oxwire/lazy/v1"` or `"oxwire/child/v1"`). A MAC made for one purpose can't be replayed as another, and
  Oxwire's MACs never collide with the framework's encrypter or signed URLs. Keys are derived once at boot from
  `Encrypter::keys()`.
- **What is MACed: the exact bytes.** Oxwire writes every snapshot string as
  `{"memo":{"children":{…},…},"data":{…},"checksum":"<64 hex>"}`. To verify, it checks that the string starts
  with `{"memo":{"children":{` and ends with `,"checksum":"<64 hex>"}`, cuts the checksum suffix, replaces the
  children object (found exactly as the client's regex finds it, at that fixed position) with `{}`, and computes
  HMAC-SHA256 over those bytes. No JSON is re-serialized, so canonicalization questions (key order, duplicate
  keys, float formatting, `\u` escapes) don't arise. Only after the MAC verifies is the rest parsed, with a
  parser that rejects duplicate keys. The children object is parsed separately and treated as untrusted. The
  tag is compared in constant time.
- **Rotation.** The framework's `APP_PREVIOUS_KEYS` is honoured: verification tries the current key, then each
  previous key. Every response is re-signed with the current key, so open pages migrate during routine
  rotation. A compromised key is removed from the accepted list at once, which invalidates its snapshots (users
  see "page expired").
- **Failure rate limit.** 10 MAC failures per client IP per 10 minutes, then 429, through the framework's rate
  limiter, as in Livewire. Failures are logged without the payload.
- **Release token.** `memo.release` joins Oxwire's protocol version, the app's `oxwire.release` setting and an
  optional per-component `RELEASE` constant. It is checked after the MAC, against the compile-time registry, so
  probing it costs nothing. Changing it turns stale pages into a clean "page expired" reload.

The full order of checks is under [behaviour at the edges](#order-of-checks).

### Response

```json
{ "components": [ { "snapshot": "<JSON string>", "effects": { … } }, { "skip": true, "id": "<child id>" } ],
  "assets": { "<key>": "<html>" } }
```

The client matches entries to components by `memo.id`, so the order is free.

| Effect | Shape | v0.1 |
| --- | --- | --- |
| `html` | root HTML with `wire:id` and `wire:name`; absent when the render was skipped | yes |
| `returns` | one value per call, in call order | yes |
| `returnsMeta` | `{index: {errors} \| {status}}` for `#[json]` methods | yes |
| `dispatches` | `[{name, params, self?, component?, ref?, el?}]` | yes |
| `listeners` | event names; on mount and lazy load only | yes |
| `redirect`, `redirectUsingNavigate` | a URL; `true` | yes |
| `download` | `{name, content: base64, contentType}` | yes |
| `js`, `xjs` | `{method: body}`; `[{expression, params}]` | yes |
| `url` | `{path: {as, use: push\|replace, alwaysShow, except}}` | yes |
| `scripts` | `{key: "<script>…</script>"}` for `@script` blocks not yet run | yes |
| `transition` | `{type?, skip?}` | yes |
| `islandFragments`, `slotFragments` | fragment HTML | yes |
| `scriptModule`, `childScriptModules`, `styleModule`, `globalStyleModule` | component script and style modules | yes |

Errors are not an effect in Livewire 4: they live in `memo.errors`.

**Status codes** the client reacts to (`js/request/index.js:372-402, 536-625`):

- **419** shows "This page has expired" and reloads. Livewire uses it for a bad checksum, a release mismatch, a
  locked property, an unknown method and type errors.
- Every other non-2xx status shows the body in an error dialog.
- A followed redirect sets `window.location`.
- An empty 2xx body triggers a confirm.

Oxwire maps its errors to the same codes, so the client behaves the same. The table is under
[behaviour at the edges](#errors-and-status-codes).

### HTML contract

- **Mount.** The root element gets `wire:snapshot`, `wire:effects`, `wire:id` and `wire:name`, in that order,
  escaped like PHP's `htmlspecialchars(ENT_QUOTES)`. `wire:effects` is always present (`[]` when empty),
  because the client parses both attributes unconditionally (`js/component.js:21-31`).
- **One root element.** Livewire finds the first tag with a regex and throws when there is none
  (`Drawer/Utils.php:13-33`). Oxwire checks for one balanced top-level element before splicing the attributes
  immediately after its tag name. Non-void HTML elements require explicit end tags in the core scanner.
- **Updates.** `effects.html` carries the root with `wire:id` and `wire:name` only; the client sets the
  snapshot and effects attributes itself. Morph keys are `wire:id`, then `wire:key`, then `id`.
- **Children on re-render.** A child already in `memo.children` under the same key is not mounted again. The
  parent emits a stub, `<{tag} wire:id="{id}" wire:name="{name}" wire:key="{key}"></{tag}>`, and the client
  keeps the live child. A stubbed child's `memo.parent` must equal `[parentId, key]` when it is hydrated later
  (419 otherwise).
- **Morph markers.** `<!--[if BLOCK]><![endif]-->` before and `<!--[if ENDBLOCK]><![endif]-->` after every
  `@if`, `@unless`, `@isset`, `@empty`, `@auth`, `@guest`, `@error`, `@switch`, `@for`, `@foreach`, `@forelse`,
  `@while` and custom condition, with an extra ENDBLOCK before `@break` and `@continue`
  (`SupportMorphAwareBladeCompilation.php`). Alpine's morph uses them to keep conditional and loop content
  aligned.
- **Islands and slots.** `<!--[if FRAGMENT:type=island|name=…|token=…|mode=…]><![endif]-->` … `ENDFRAGMENT`
  markers, and `type=slot|id=…|parent=…`. Values may not contain `|` or `=`. Unchanged islands re-render as
  empty `mode=skip` fragments.
- **Lazy placeholder.** The placeholder root gets `x-intersect` (lazy) or `x-init` (defer) set to
  `$wire.__lazyLoad('<base64>')`. The argument is a signed snapshot of a throwaway container holding the mount
  parameters.

### Subsystem flows

- **Events.** Server to client: `effects.dispatches`. Client to server: the call `__dispatch` with
  `[name, params]`. The server checks the name against the component's listeners and calls the listener with
  the params. Params may be a positional list or named arguments; both bind.
- **Validation.** A validation failure inside an action is not an HTTP error. The error bag goes into
  `memo.errors`, rendering continues, and `@error` reads it.
- **Uploads.** `_startUpload(name, [{name,size,type}], multiple)` → the server self-dispatches
  `upload:generatedSignedUrl {name, url}` with a temporary signed URL → the client POSTs multipart `files[]`
  with `X-CSRF-TOKEN` → the server validates, stores under random names in a temporary directory and returns
  `{"paths": [handle, …]}` → `_finishUpload(name, paths, multiple, append)` → the server checks each handle,
  sets the property (update hooks fire) and dispatches `upload:finished`. Errors go through `_uploadErrored`;
  removal through `_removeUpload`. S3 uses a presigned PUT instead ([threat model](threat-model.md#uploads)).
- **Lazy loading.** Mount skips the user's `mount`, renders the placeholder and sets `memo.lazyLoaded = false`.
  The follow-up request calls `__lazyLoad('<b64>')`. The server verifies the container snapshot, checks that it
  names this component, then mounts for real. Oxwire binds the container to the target instance (its id) and
  accepts it only while that instance's signed state says it is still pending.
- **Navigation.** `wire:navigate` is a plain GET with `X-Livewire-Navigate: 1`; the server returns the full
  page. The server's part is `data-navigate-once` on the script tag, `@persist(name)` →
  `<div x-persist="name">`, and the `redirectUsingNavigate` effect.
- **Streaming.** `Content-Type: text/event-stream`, `X-Livewire-Stream: 1`, `X-Accel-Buffering: no`. Each
  chunk is single-line JSON, `{"stream":true,"body":{id,type,content,mode,name,el,ref},"endStream":true}`,
  flushed with no separator; the normal response JSON follows at the end of the same body. The client splits
  the body with a regex over text it decodes with a fresh `TextDecoder` for each network read, so a multi-byte
  character split across reads would be corrupted. Oxwire therefore writes the whole streamed body, the final
  JSON included, as ASCII-only JSON (`\uXXXX` escapes). The client inserts streamed content as HTML, so
  `cx.stream(..)` escapes text by default and takes trusted markup only as `oxblade::Html`.
- **Pagination.** A public property `paginators` (`{"page": 1}`), ordinary actions (`nextPage`,
  `gotoPage(n, 'page')`) and a URL binding on `paginators.page`. Its `url` effect can be published after mount
  too, when a paginator first appears.
- **Client-only features.** Polling, `wire:loading`, `wire:dirty`, `wire:offline`, `wire:confirm`,
  `wire:ignore`, teleport, transitions, `$wire.$set`, `$toggle`, `$parent` and Echo run in the client. The
  server sees ordinary updates and calls.

### Pinning and drift detection

The client can only change when Oxwire re-pins it, so drift happens in exactly one place: a deliberate upgrade.
Three layers catch it.

1. **The vendored bundle, with provenance.** `crates/oxwire/assets/livewire/` holds `livewire.min.js`,
   `livewire.csp.min.js` and `manifest.json` from the tag, byte for byte, plus `PROVENANCE.toml` (tag, commit,
   SHA-384 of each file, licence). CI fetches the tag's `dist/` and fails if a hash differs.
2. **The differential conformance suite** (`conformance/`). A Composer project pins Laravel 13 and
   `livewire/livewire` 4.4.11 by lock file. It runs in the kit's pinned PHP image with a fixed `APP_KEY`, a
   frozen clock, deterministic component ids (`Str::createRandomStringsUsing`) and production error handling
   (Livewire answers some errors differently in debug mode).
   - Each case is a PHP component and view, the equivalent Rust component and oxblade view, and a script of
     **user interactions** (type into this input, click that button, wait), not of raw requests. A recorded PHP
     request can't be replayed against Oxwire: it carries PHP's checksum, ids and lazy or upload credentials,
     which Oxwire deliberately issues differently.
   - A Playwright driver runs the script with the pinned bundle against each backend separately, each from its
     own previous response and its own session, and records every request and response.
   - The comparison checks:
     - **the requests the client sent:** the same `updates` and `calls` from both runs, which proves the two
       backends put the client in the same state;
     - **HTML** (the initial render and `effects.html`) **byte for byte**, morph markers included, after the
       protocol attributes (`wire:snapshot`, `wire:effects`, `wire:id`) are cut out and component ids
       normalized. oxblade already matches Blade's bytes, so a difference is a real bug;
     - **protocol attributes and snapshots, decoded:** PHP's tuples unwrapped as `extractData` does, then every
       memo key and value compared, except a short, written list of intentional differences (`checksum`,
       `release`, `children` as `{}`, model and upload meta, and Oxwire's own `bind`, `kids` and `guard` keys);
     - **effects**, key for key;
     - **negative cases:** each backend's own fresh, valid response is mutated (flip a checksum byte, set a
       locked path, call a hook, send a tuple in an update, oversize the body), and both must answer with the
       same status code, under production error handling.
   - Each parity row has three parts: the upstream observable result, which both backends must produce; an
     Oxwire security assertion checked on the server (for example "the denied JSON method wrote nothing to the
     database" or "S3 served exactly the validated bytes"), which a browser can't see; and any divergence the
     maintainers have accepted, written next to the row. The differential driver compares only the first part,
     so intended hardening can never pass as a parity failure, or the reverse.
   - Every behavioural case runs with both the normal and the CSP bundle.
3. **The browser suite.** The same Playwright scenarios, with assertions on what the page shows, run against
   Oxwire's example app: typing, clicking, validation messages, nested children, lazy load, upload, navigation,
   events between components, streaming and the 419 flow. This is the end-to-end proof that the unchanged client
   works. It runs on every pull request; the differential suite runs on pull requests that touch protocol code
   and in the kit's central daily run.

**The protocol surface fixture.** A small script extracts the protocol strings from the bundle (memo keys,
effect keys, header names, magic method names, marker formats) into `conformance/surface.json`. On a re-pin its
diff is a review aid, nothing more: it can't see a changed predicate, ordering or default behind an unchanged
name. The differential suite catches those.

**Re-pin policy** ([decision 0003](decisions/0003-pin-livewire-4-4-11.md)). A new 4.x patch or minor: bump the
Composer lock and the vendored bundle together, regenerate, and review the surface diff and the fixture diffs.
If every change is additive and the suites pass, it ships as an Oxwire patch release. Livewire 5 would be a new
Oxwire minor (breaking under the 0.x rule) with its own study. The kit's central daily run reports a new 4.x
tag; there is no per-repository schedule.

## Parity: what "drop-in" means

**Definition.** For a Livewire 4.4.11 app moved to Oxwire (PHP classes rewritten as Rust components, Blade views
migrated with oxblade's tool), the following hold:

1. The pinned JavaScript sees the same protocol.
2. The page renders the same HTML.
3. Every `wire:` attribute, `$wire` call, JavaScript hook and event behaves the same.
4. Every server feature has a Rust equivalent with the same semantics.
5. Error and status behaviour matches under production error handling.

What differs is the server-side spelling: Rust types, attributes and a context parameter instead of PHP classes,
magic method names and the container ([decision 0009](decisions/0009-full-parity-idiomatic-rust.md)).

**The matrix** lives in `design/parity.md`, generated from the feature inventory of the protocol study, like
oxblade's Blade parity table. Each row names the Livewire feature, the Oxwire spelling and the differential case
ids that prove it. A row is done only when its cases pass against both backends. v0.1 ships when every row is
done. The matrix has no "not applicable" rows.

| Area | Livewire 4 features (all in v0.1) |
| --- | --- |
| Components | Class components; single- and multi-file components, with component-local `<script>` and `<style>` served as modules (`scriptModule`, `styleModule`, `globalStyleModule`); `render()` and inline templates, `with()`; placeholders; dynamic and recursive components; registration, namespaces and locations; the `oxwire:make`, `oxwire:form`, `oxwire:layout`, `oxwire:stubs` and `oxwire:convert` console commands |
| Properties | Public state and all value kinds (scalars, enums, dates, collections, nested structs, forms, `Wireable`-style custom types through a `Synth`-like trait); nested paths and bracket notation; `__rm__`; type coercions; `fill`, `reset`, `reset_except`, `pull`, `only`, `except`, `all` |
| Attributes | `#[Locked]`, `#[Computed]` (lazy, `persist`, `cache`, `unset`), `#[Url]` (`as`, `history`, `keep`, `except`, nullable), `#[Session]`, `#[Reactive]`, `#[Modelable]`, `#[Validate]`, `#[Renderless]`, `#[Async]`, `#[Js]`, `#[Json]`, `#[Isolate]`, `#[Lazy]`, `#[Defer]`, `#[Title]`, `#[Layout]`, `#[On]`, `#[Authorize]`, `#[Transition]` |
| Actions | Positional and named params, injection, return values, magic actions (`$refresh`, `$set`, `$toggle`, `$commit`, `$sync`, `$parent`, `$dispatch*`), `skip_render`, `$this->js()`, the exception hook, lifecycle names blocked |
| Lifecycle | `boot`, `booted`, `mount`, `hydrate`, `hydrate<Prop>`, `updating`, `updated` (and per path), `rendering`, `rendered`, `dehydrate`, `dehydrate<Prop>`, `exception`; trait-style hooks as composable `Hooks` impls; custom attributes as Oxwire `Feature`s |
| Validation | Rules on fields and forms, `validate`, `validate_only`, live validation, messages, attribute names, `add_error`, `reset_validation`, the error bag in views and `$wire.$errors`; form objects |
| Events | `dispatch` with `to`, `self`, `ref`, `el`; `#[On]` with dynamic names; `getListeners`; Echo channel names (`echo:`, `echo-private:`, `echo-presence:`); `@event` on child tags |
| Nesting | Props, keys, stubs, reactive props and `skip`, modelable, slots, attribute forwarding, `wire:ref`, parent access |
| Loading | `lazy`, `lazy="on-load"`, `defer`, `.bundle`, isolation, page-route `lazy()` and `defer()`, placeholders; islands with `lazy`, `defer`, `always`, `skip`, `with`, append and prepend, nested islands, island polling |
| Pages | Full-page components on routes, layouts and titles, layout slots, route model binding into `mount`, `redirect` to a component |
| Navigation | `wire:navigate`, `@persist`, `data-navigate-once` and `-track`, `redirectUsingNavigate`, progress bar settings |
| Data | Models and model collections as fields (key only; `$wire` sees `null`), `WireModel` for custom stores; legacy model binding (opt-in, as Livewire's `legacy_model_binding`) |
| Pagination | Length-aware, simple and cursor; several paginators; `#[Url]` page; Tailwind and Bootstrap views; a `WithoutUrlPagination` equivalent; page hooks |
| Files | Uploads (single, multiple, local and S3 direct), previews, removal, cancellation events, rules, cleanup; downloads, including streamed downloads |
| Streaming | `stream()` to `wire:stream` targets by name, element and ref; `replace`; island streams |
| Assets | `@oxwireStyles`, `@oxwireScripts`, `@oxwireScriptConfig`, auto-injection, `@script`, `@assets`, `@this`, `@entangle`, `@teleport`, the CSP build and nonces, `data-no-progress-bar` |
| Request context | Persistent middleware and `persistent_middleware([..])`, a custom update route and middleware, the locale in the memo, back-button cache headers, release tokens, payload limits with Livewire's defaults |
| Testing | `oxwire::test` with every `Livewire::test` helper and assertion (see [testing](#testing)), plus `acting_as`, `with_query_params`, `with_cookies`, `with_headers`, `without_lazy_loading` |
| Configuration | Every `config/livewire.php` key with a meaning on the server, under `oxwire.*`, with the same defaults |

## Public API

Rust first: the struct is the state, the macros generate the protocol glue, and nothing is reflective at run
time. Livewire's names and habits carry over where they fit Rust. Each example shows PHP Livewire first, then
Oxwire.

### A component

```php
// app/Livewire/Counter.php
class Counter extends Component
{
    public int $count = 0;
    #[Locked] public int $step = 1;

    public function mount(int $start = 0) { $this->count = $start; }
    public function increment() { $this->count += $this->step; }
    public function render() { return view('livewire.counter'); }
}
```

```rust
// src/oxwire/counter.rs
use oxwire::prelude::*;

#[oxwire::component]                    // name "counter", view "oxwire.counter"; also derives Wire
#[derive(Serialize, Deserialize, Default)]
pub struct Counter {
    pub count: i64,
    #[locked] pub step: i64,
}

#[oxwire::actions]
impl Counter {
    pub fn mount(&mut self, start: Option<i64>) {
        self.count = start.unwrap_or(0);
        self.step = 1;
    }

    pub fn increment(&mut self) {
        self.count += self.step;
    }
}
```

```blade
{{-- resources/views/oxwire/counter.blade.html --}}
<div>
    <span>{{ count }}</span>
    <button wire:click="increment">+</button>
    <input type="text" wire:model.live="count">
</div>

{{-- on any page --}}
<oxwire:counter :start="5" />
```

- `#[oxwire::component]` registers the type (through `inventory`, like oxblade's components) under a
  kebab-case name, generates its state metadata and its `Wire` implementation, and implements
  `oxwire::Component`. Options: `name = "…"`, `view = "…"`, `template = "…"` for an inline view, `lazy`,
  `isolate`, `guard = …`, `validate_on_update`. Components can't be generic in v0.1, and the macro says so.
- **Component-local script and style** (Livewire 4's single- and multi-file components): a root-level
  `<script>` and `<style>` (or `<style global>`) in the component's view, or `script.js` and `style.css` next
  to it, are extracted at compile time from `template = "..."` or `template_file = "..."`. The latter
  takes a crate-relative file path and finds `script.js`, `style.css` and `style.global.css` next to it.
  The `script`, `style` and `global_style` options accept explicit crate-relative companion paths.
  They are served as modules at `/oxwire/js/{name}.js` and
  `/oxwire/css/{name}.css` and announced with the `scriptModule` and `styleModule` effects. The component's Rust
  code stays in Rust. `oxwire:make counter` generates the struct, the view and a test; `oxwire:convert` switches
  between the inline-template and separate-file layouts.
- Every field is public state unless it is marked `#[wire(skip)]`: server-only, rebuilt from `Default` on each
  request, like Livewire's protected properties. The macro adds the matching `#[serde(skip)]`, so a skipped
  field never reaches the snapshot.
- `#[oxwire::actions]` generates one dispatch table per type. Each `pub fn` and `pub async fn` in that block is
  an action, except the reserved names (`mount`, `placeholder`, `with`, `render`). Hooks (`#[updated]`),
  listeners (`#[on]`) and computed values (`#[computed]`) go into their own tables and are never callable as
  actions, even when `pub`. Helpers belong in an ordinary `impl` block: that block boundary is the explicit
  list of what the browser can call. Generic methods and unsupported signatures are compile errors, with a span
  on the offending item.
- Each table entry is a function pointer returning `Pin<Box<dyn Future<Output = Result<Value>> + Send + 'a>>`.
  It borrows `&'a mut Self` and `&'a mut Cx` separately and serializes the return value inside the shim.
  Component state must be `Send` (and `Sync` when `with` is async), the same contract Laravel for Rust puts on
  handlers.
- **Mount parameters** are the tag's props, matched by name (kebab-case `:start-at` matches `start_at`).
  Missing `Option` parameters are `None`; a missing required one is a render error naming the prop. Unmatched
  scalar attributes named on a template tag become the component's `attributes` bag. Evaluated mount maps
  and tag spreads can supply declared props, but their keys cannot become attributes or mount directives.

### Actions, arguments and the context

```php
public function delete(int $id, PostRepository $posts)
{
    $this->authorize('delete', $post = $posts->find($id));
    $post->delete();
    $this->dispatch('post-deleted', id: $id);
}
```

```rust
#[oxwire::actions]
impl PostList {
    pub async fn delete(&mut self, id: u64, #[cx] cx: &mut Cx) -> oxwire::Result<()> {
        let post = Post::find_or_fail(id).await?;
        cx.authorize(policies::delete_post, &post).await?;
        post.delete().await?;
        cx.dispatch("post-deleted").with(json!({ "id": id }));
        Ok(())
    }
}
```

- Client arguments are ordinary parameters with `Deserialize` types, bound by position or by name (events
  bind by position or by name). A value that doesn't decode into the parameter's type is a 419, as in Livewire.
- `#[cx] cx: &mut Cx` (in any position, optional) is the request context:
  - `cx.extract::<T>().await` for any framework extractor that reads only request parts (`Inject<T>`,
    `Session`, `Auth<U>`), and `#[inject] posts: Inject<PostRepository>` as a shorthand for it;
  - `cx.user::<U>()`, `cx.session()`, `cx.authorize(..)`, `cx.dispatch(..)`, `cx.redirect(..)`, `cx.js(..)`,
    `cx.validate(..)`, `cx.stream(..)`, `cx.skip_render()`, `cx.forget_computed(..)`, `cx.page_url()`.

  The parameter is marked `#[cx]` rather than detected by type, so aliases and re-exports work.
- Extractors see the **update request** (`POST /oxwire/update`), not the original page. The page's route
  parameters and route-bound models aren't available to them; the docs say so plainly. The page's path is in
  `cx.page_url()`. Body extractors can't be used: the update envelope is the body.
- Return values: `()`, `oxwire::Result<()>` or `oxwire::Result<impl Serialize>`. The value goes to
  `effects.returns` (`let r = await $wire.save()`). Errors that aren't validation errors propagate as the HTTP
  error, through the component's `exception` hook first.
- Method attributes: `#[renderless]`, `#[async_action]` (Livewire's `#[Async]`; `async` is a Rust keyword),
  `#[js]`, `#[json]`, `#[transition("forward")]`. Use `#[transition(skip)]` or
  `cx.skip_transition()` to skip a transition. A `#[js]` method returns trusted
  JavaScript source and is not a callable server action.
- `#[authorize(policy)]` runs an async policy receiving `&mut Cx` before binding and calling the action.
  The policy returns a Laravel authorization decision (`bool`, `Access` or `Result` of either).
  A denial is a 403 for an ordinary action. JSON calls report it at the call's
  index in `returnsMeta` instead. See the [threat model](threat-model.md).

### Lifecycle

```rust
impl oxwire::Hooks for Profile {
    fn hydrate(&mut self, cx: &mut Cx) -> oxwire::Result<()> { Ok(()) }
    fn updating(&mut self, path: &Path, value: &Value, cx: &mut Cx) -> oxwire::Result<()> { Ok(()) }
    fn updated(&mut self, path: &Path, cx: &mut Cx) -> oxwire::Result<()> { Ok(()) }
    fn rendering(&mut self, cx: &mut Cx) {}
    fn dehydrate(&mut self, cx: &mut Cx) {}
    fn exception(&mut self, error: &laravel::Error, cx: &mut Cx) -> Handled { Handled::No }
}

#[oxwire::actions]
impl Profile {
    #[updated(email)]                     // Livewire's updatedEmail()
    pub(crate) async fn email_changed(&mut self, #[cx] cx: &mut Cx) -> oxwire::Result<()> {
        self.email_verified = false;
        Ok(())
    }
}
```

The order follows Livewire's:

- **Mount:** `boot` → `mount` → `booted` → `rendering` → render → `rendered` → `dehydrate` → per-property dehydration.
- **Update:** `boot` → `hydrate` → per-property hydration → `booted` → each `updating` followed immediately by
  its write → all `updated` hooks in write order → calls → `rendering` → render → `rendered` → `dehydrate` →
  per-property dehydration. The second `updating` hook sees the first write, and the first `updated` hook
  sees all the writes.

Per-field hooks are explicit non-public methods in the actions block. Use `#[hydrate(field)]` and
`#[dehydrate(field)]` on top-level properties, and `#[updating(path)]` and `#[updated(path)]` on a path or path
prefix. Matches are by whole path segments, from the least specific to the most specific. These methods take
no browser parameters and are never actions. Every hook defaults to a no-op. Use
`#[oxwire::component(features(Audit, Metrics))]` to compose `Feature` implementations. The component's callback
runs first, then its features in declaration order, then the attributed callbacks for the property.
`exception` handles errors returned by application callbacks. `Handled::Yes` stops propagation and resumes the
lifecycle at the next callback. It does not intercept protocol failures.

### Properties

**Paths.** `wire:model="form.address.city"`, `items.0.name` and `tags.php` all work through a generated
`oxwire::Wire` implementation:

```rust
pub trait Wire {
    fn get(&self, path: &Path) -> Result<Value, PathError>;
    fn set(&mut self, path: &Path, value: Value) -> Result<(), PathError>;   // decodes into the field's type
    fn unset(&mut self, path: &Path) -> Result<(), PathError>;               // "__rm__"
    fn locked(path: &Path) -> bool;                                           // static
}
```

- The derive recurses through the `Wire` trait, never by guessing from type names: named struct fields of types
  that implement `Wire`, `Vec<T>` by index, `IndexMap`, `BTreeMap` and `HashMap<String, T>` by key, and
  `Option<T>`. Primitives, `String`, dates and `Deserialize` enums implement `Wire` as leaves. A third-party
  serde type is marked `#[wire(leaf)]` and is then only ever replaced whole.
- Livewire's coercions are reproduced at the leaves: `""` for an `Option` of a number is `None`, a numeric
  string for a number is parsed, and `"true"` or `"1"` for a `bool` is `true` (as `.boolean` sends).
- An unknown path, or a path into a leaf, is rejected before anything is decoded.

**A generated write policy protects descendants.** Otherwise serde would rebuild `form` from attacker JSON and
overwrite `form.owner_id` without its setter ever running. Livewire 4 sends whole arrays and objects as one
consolidated update when keys, size or order change, so whole-value writes are normal traffic.

- A container with no protected descendants (`#[locked]`, model, upload, `#[wire(skip)]`): the setter decodes
  the value into the container's type and assigns it.
- A struct with protected descendants: the setter merges field by field and keeps every protected field's
  current value.
- A list whose elements have protected fields: the element type must declare an identity
  (`#[wire(key = "id")]`), and elements are matched by it. New elements may not set protected fields. Without an
  identity, any resize or reorder is refused (419).
- The same policy covers `"__rm__"` removals.
- Indices: writing at `len` appends; writing past `len` is refused. Map keys may be inserted. `null` sets an
  `Option` to `None`, and anything else decodes into `Some`.

Decoding the **verified** snapshot is a separate, trusted path: a plain `Deserialize` of the whole struct. It is
never used for browser input.

```php
#[Computed] public function total() { return $this->items->sum('price'); }
#[Url(as: 'q', history: true)] public string $search = '';
#[Session] public string $sort = 'name';
public PostForm $form;
public Post $post;                     // only the key goes to the browser
```

```rust
#[oxwire::component]
#[derive(Serialize, Deserialize, Default)]
pub struct Shop {
    #[url(as = "q", history)] pub search: String,
    #[session] pub sort: Sort,                          // Livewire's #[Session]
    pub form: CheckoutForm,                             // a nested struct with its own rules
    pub post: Option<Model<Post>>,                      // key only; locked; reloaded each request
    pub tags: Models<Tag>,                              // keys only; one query
    #[wire(skip)] cache: Option<Totals>,                // server-only
}

#[oxwire::actions]
impl Shop {
    #[computed]                                         // lazy, memoized per request
    pub fn total(&self) -> Money { self.form.items.iter().map(|i| i.price).sum() }

    pub async fn with(&self, #[cx] cx: &mut Cx) -> oxwire::Result<impl Serialize> {   // Livewire's with()
        Ok(json!({ "categories": Category::all().await? }))
    }
}
```

- **Computed values** are synchronous and lazy, as in Livewire: evaluated on first use in the request (from an
  action or the view) and memoized. Read them with `cx.computed(self, "total").await?` in Rust or
  `{{ this.total }}` through oxblade's render-local component object. Bare public properties
  remain available as `{{ count }}`, and `this.count` reads the component value. Use
  `cx.forget_computed("total").await?` for Livewire's `unset($this->total)`.
  `#[computed(persist, seconds = 3600)]` and `#[computed(cache, key = "…")]` use the framework
  cache with Livewire's key scheme. Cache reads are prepared before synchronous Blade rendering, but an
  unused method is never evaluated. The framework cache does not support tags, so the `tags` option is
  rejected at compile time. Use `cache` only for results that can be shared across users. For results
  unique to a mounted component, use `persist` instead.
- **Property helpers** come from the `Properties` trait on `Wire + Default` state. Use `fill`, `reset`,
  `reset_except`, `pull`, `pull_one`, `only`, `except` and `all`. These path-based helpers respect the
  write policy even in actions, so change locked fields directly in Rust.
- **`with()`** supplies async data a view needs. It runs before the render. Both follow oxblade's synchronous
  rendering (no I/O while rendering). View data is built separately from wire data, so a view can see values
  the browser never gets.
- **Models.** Field types are `Model<T>` or `Option<Model<T>>`. The `Option` form is the one a `Default`
  component uses; a model field never has a made-up default key. `Model<T>` goes to the browser as
  `[null, {"s":"mdl","key":…}]`, so `$wire.post` is `null`, as in Livewire, and the key sits in the signed
  snapshot. It is locked automatically. `T` implements `oxwire::WireModel`:

  ```rust
  pub trait WireModel: Sized + Send + Sync + 'static {
      type Key: Serialize + DeserializeOwned + Clone + Eq + Hash + Send + Sync;
      fn wire_key(&self) -> Self::Key;                           // the database key, not a route key
      fn load(key: Self::Key) -> impl Future<Output = laravel::Result<Option<Self>>> + Send;
      fn load_many(keys: Vec<Self::Key>) -> impl Future<Output = laravel::Result<Vec<Self>>> + Send { … }  // default: one by one
  }
  ```

  `#[derive(oxwire::WireModel)]` implements it on a framework `#[model]` type with `find` and `find_many`.
  The derive reads `id` by default. For another primary-key field, declare
  `#[wire_model(key = account_number)]`. The route key does not participate.
  Hydration runs in two phases: first decode the keys, then resolve every model field in one async pass through
  a per-request identity map. A missing row is a 404, as Livewire's `firstOrFail` is. `Models<T>` keeps keys in
  order and calls `load_many`. As in Livewire, a model can't be a `wire:model` target; editable model data goes
  in a form struct.
- **Legacy model binding** (Livewire's `legacy_model_binding`) is opt-in and a separate policy from the model
  lock ([threat model](threat-model.md#trust-rules-for-the-composition-features)). Use
  `LegacyModel<Post, PostEdits>` with a `LegacyPolicy` whose `LegacyRules` declare validation and exactly
  which attribute and relation paths may be shared. Read unsaved changes with `attributes()` and the
  original record with `record()`. Persisting changes is an explicit application action.
- **URL binding** emits `effects.url` on mount and reads the query on mount (from `Referer` when the component
  mounts inside an update, as Livewire does for lazy children).
- **Session properties** (`#[session]`) use Livewire's logical default key, `lw` plus the CRC32 of the component
  name and property. Use `#[session(key = "sort.{account.id}")]` for a key derived from state. Placeholders
  are resolved on restore and again on write. Keys are encoded as single entries in the Oxwire session
  namespace. An incompatible stored value is forgotten instead of overwriting the initial typed value.
- URL attributes go through the browser write policy, including locks on descendants. A signed Rust
  `Option` retains `None` on hydration. Livewire skips assigning a snapshot's null to a typed PHP property,
  so a nullable PHP property with a non-null default can revert to that default on the next request.

### Validation and forms

```php
class PostForm extends Form {
    #[Validate('required|min:5')] public string $title = '';
    #[Validate('required|email')] public string $email = '';
}
public function save() { $this->form->validate(); Post::create($this->form->all()); }
```

```rust
#[oxwire::form]
#[derive(Serialize, Deserialize, Default, oxwire::Rules)]
pub struct PostForm {
    #[validate(required, min_length(5))] pub title: String,
    #[validate(required, email)]         pub email: String,
}

#[oxwire::actions]
impl CreatePost {
    pub async fn save(&mut self, #[cx] cx: &mut Cx) -> oxwire::Result<()> {
        cx.validate(&self.form).prefix("form").await?;      // errors land under form.title, form.email
        Post::create().title(&self.form.title).email(&self.form.email).await?;
        cx.redirect(route!(posts::index)?).navigate();
        Ok(())
    }
}
```

```blade
<form wire:submit="save">
    <input wire:model.blur="form.title">
    @error('form.title') <p>{{ message }}</p> @enderror
    <button>Save</button>
</form>
```

- `#[rules(...)]` takes the names of Laravel for Rust's `Rule` constructors (`required`, `min_length(5)`,
  `max_value(100)`, `email`, `one_of("a", "b")`, …) and builds the framework's runtime `Rules`, so every rule,
  message and label is the framework's. There are no string rules like `"required|min:5"`: Laravel for Rust
  doesn't have them.
- Supported rules include presence (`required`, `filled`, `present`, `missing`, `accepted`, `declined` and
  the required-if, unless, with and without variants), strings (`string`, `min_length`, `max_length`,
  `alpha`, `alpha_num`, `alpha_dash`, `ascii`, `lowercase`, `uppercase`, `starts_with`, `ends_with`),
  `email`, `ip`, `ipv4`, `ipv6`, `json`, `list`, `distinct`, and `one_of` / `not_one_of`.
  Comparisons include `confirmed`, `same`, `different`, `min_value`, `max_value`, `between`, `lt`,
  `lte`, `gt`, `gte`, plus `date`, `datetime`, `before`, `before_or_equal`, `after`, `after_or_equal`
  and `date_equals`. Use `bail` to stop on the first failure for a field, `nullable` to permit null,
  `label("email address")` for `:attribute` and `message(required, "Enter your email.")` for an override.
  Unsupported constructors are rejected at compile time. Runtime rules receive JSON, not the
  request or files, so `current_password` is unavailable and file rules run at upload ingress.
- The struct-level `#[validate(authenticated)]` authorization of the framework's `Validate` derive doesn't
  apply; components authorize in actions.
- **Live validation** is the default with `#[validate(...)]`. Use `manual` to opt out. The
  component-wide `validate_on_update` and per-field `#[rules(..., live)]` spellings also work.
  Validation runs on the edited path after the writes in the batch, with access to the full input
  for cross-field rules. `path("items.*.name")` declares a rule for each entry.
- `ValidationHooks` provides runtime rules, message and display-name overrides, and input preparation.
  `cx.with_validator` can add a one-shot after callback. `validate_with` and
  `validate_only_with` use explicit rules. All variants return validated values.
- A failure inside an action stops the action and fills `memo.errors` (rebased under the prefix, in oxblade's
  `default` bag), and the render continues. A validator that fails for another reason (a database rule's query
  error) is an error, not invalid input.
- `validate_component` composes form and root rules. Only validated values are returned. The form
  validators run first and their errors are qualified under the owning property. `FormHooks` can
  observe boot and relative update paths.
- `cx.add_error`, `get_error_bag`, `set_error_bag`, `reset_validation()`, and
  `reset_error_bag(&["items.*.name"])` manage the bag. The view sees the whole bag, but only
  errors whose root is a component property survive in `memo.errors`.

### Events

```php
$this->dispatch('post-created', title: $post->title)->to(Dashboard::class);
#[On('post-created')] public function refreshList(string $title) { … }
#[On('post-updated.{post.id}')] public function postUpdated() { … }
```

```rust
cx.dispatch("post-created").with(json!({ "title": post.title })).to::<Dashboard>();

#[oxwire::actions]
impl Dashboard {
    #[on("post-created")]
    pub fn refresh_list(&mut self, title: String) { … }

    #[on("post-updated.{post}")]            // filled from the component's data at dehydrate
    pub fn post_updated(&mut self) { … }
}
```

`.to::<T>()`, `.to_self()`, `.to_ref("name")` and `.to_el("#id")` map to the `dispatches` fields. A listener
must be declared with `#[on]`. `__dispatch` with an event this component doesn't list is rejected, as in
Livewire. Echo channel names (`echo:`, `echo-private:`, `echo-presence:`) are listener names like any other.

### Nesting, lazy loading and pages

```blade
{{-- parent view --}}
<div>
    @foreach (post in posts)
        <oxwire:post-row :post="post" wire:key="post.id" />
    @endforeach
    <oxwire:revenue-chart lazy />
</div>
```

```rust
#[oxwire::component(lazy)]
#[derive(Serialize, Deserialize, Default)]
pub struct RevenueChart { pub points: Vec<Point> }

#[oxwire::actions]
impl RevenueChart {
    pub async fn mount(&mut self, #[cx] cx: &mut Cx) -> oxwire::Result<()> {
        self.points = Revenue::last_year().await?;
        Ok(())
    }
    pub fn placeholder() -> &'static str { r#"<div class="skeleton h-64"></div>"# }
}

// a full-page component (Livewire's Route::livewire)
pub fn routes(r: &mut Router) {
    r.get("/dashboard", oxwire::page::<Dashboard>().layout("layouts.app").title("Dashboard").handler());
}
```

- Full-page routes bind scalar mount arguments by name. Mark a mount argument with
  `#[route_model]` to use the framework's named model binding. Component defaults
  use `#[layout("layouts.app")]` and `#[title("Dashboard")]` below the component
  macro. A route can override both. A page component view can supply named
  layout slots with `<x-oxwire-layout-slot name="heading">…</x-oxwire-layout-slot>`.
  The main markup goes in `slot` unless overridden with `.slot("content")`.
- Children are keyed. A re-rendering parent emits stubs for the children it already has (see the
  [HTML contract](#html-contract)), so a child's own state survives its parent's updates.
- `lazy`, `lazy="on-load"` and `defer` work on the tag, on the component and on page routes. Lazy components
  are isolated by default, as in Livewire.
- **`#[reactive]`** (a child field the parent keeps in sync, with `memo.props`, bundling with the parent and
  `{"skip": true}` responses when nothing changed) and **`#[modelable]`** (a child bound with `wire:model`, with
  `memo.bindings` and `x-modelable` on the root) behave as in Livewire 4, mutation errors included.
  A child tag with both `wire:ref` and `wire:model` retains its binding memo, but the ref render hook
  replaces the generated root markup from the model render hook, as in Livewire 4.4.11.
- **Slots** (`<oxwire:comment :comment="comment">…<oxwire:slot name="actions">…</oxwire:slot></oxwire:comment>`,
  rendered in the parent's scope and sent as `slotFragments` when the child is stubbed), **attribute
  forwarding** (unclaimed template attributes as `attributes`, `memo.attributes`), **`@event` listeners on child tags**
  (`<oxwire:edit-post @saved="$refresh" />`), **`wire:ref`**, **dynamic components**
  (`<oxwire:dynamic-component :is="name" />`) and **recursive components** behave as in Livewire 4.
  With the current Oxblade tag spelling, pass named slots as `<x-oxwire-slot name="actions">` and
  render them as `{{ slot_actions }}` in the child view. The default slot is `{{ slot }}`.
- **Islands** (`@island(name: 'revenue', lazy: true) … @endisland`, `wire:island`, `.append` and `.prepend`,
  `$wire.$island`) use oxblade regions with an explicit component body scope. Inline regions do not see outer
  template locals. Bundle admission pins every signed island occurrence on the worker that mounted it.
  A missing binding returns 419 before component code, even when the request names no island. See
  [island differences](parity.md#island-differences) for current adapter limits.
- Child mounts are async, inside oxblade's synchronous render, in native execution order.
  See [decision 0011](decisions/0011-laravel-stack-order.md).

### Component commands

Run these commands through the application's Laravel console, for example
`cargo run -- oxwire:make status-card`.

- `oxwire:make status-card` creates `src/components/status_card.rs`,
  `resources/views/oxwire/status-card.blade.html` and `tests/status_card.rs`.
  Add the generated Rust module to your application. Pass `--inline` to embed the view instead.
- `oxwire:form signup` generates a form with a sample validation rule.
- `oxwire:layout dashboard` writes a layout with the component slot and Livewire assets.
- `oxwire:stubs` exports the view and layout stubs to `stubs/oxwire/`.
  Edit them to change what `oxwire:make` and `oxwire:layout` generate.
- `oxwire:convert status-card --to inline` embeds the generated component's separate template.
  `--to separate` extracts it again. Other attributes and the Rust component code stay in place.
  The command does not overwrite an existing destination view or remove a custom template path.


### Uploads, pagination, downloads and streaming

```rust
#[oxwire::component]
#[derive(Serialize, Deserialize, Default, oxwire::Rules)]
pub struct Avatar {
    #[upload(image, max_kilobytes(1024))] pub photo: Option<TemporaryUpload>,
}

#[oxwire::actions]
impl Avatar {
    pub async fn save(&mut self, #[cx] cx: &mut Cx) -> oxwire::Result<()> {
        cx.validate(self).await?;
        let Some(photo) = self.photo.take() else { return Ok(()) };
        let path = photo.store("avatars").disk("public").await?;
        cx.user::<User>().await?.update_avatar(path).await?;
        Ok(())
    }
}
```

```blade
<input type="file" wire:model="photo">
@if (photo) <img src="{{ oxwire::temporary_url(photo) }}"> @endif
<div wire:loading wire:target="photo">Uploading…</div>
```

```rust
#[oxwire::component]
#[derive(Serialize, Deserialize, Default)]
pub struct Users {
    #[url(as = "q")] pub search: String,
    pub paginators: Paginators,                         // Livewire's WithPagination state
}

#[oxwire::actions]
impl Users {
    pub async fn with(&self, #[cx] cx: &mut Cx) -> oxwire::Result<impl Serialize> {
        let users = cx.paginate(&self.paginators, User::query().filter(name_like(&self.search)), 15).await?;
        Ok(json!({ "users": users }))                   // {{ users.links() }} renders Oxwire's pagination view
    }
    #[updated(search)] pub(crate) fn search_changed(&mut self) { self.paginators.reset("page"); }
}
```

- **`TemporaryUpload`** is Oxwire's own type (the framework's `UploadedFile` has no public constructor), with
  `client_name`, `size`, `content_type` (sniffed), `store`, `store_as` and `delete`. Templates get a preview URL
  from the `oxwire::temporary_url(..)` helper.
- **File rules run at ingress.** `Rules::validate` can't see files, so the upload endpoint validates the real
  framework `UploadedFile`s with the framework's own `file`, `image`, `mimes` and `max_kilobytes` rules,
  against the global upload rules plus the target property's `#[upload(..)]` rules (the signed upload URL names
  the component and the property). The verified size, the sniffed type and the rule outcome are stored in the
  upload's metadata sidecar, and `cx.validate` re-checks them from there at save time without re-reading the
  file. `#[rules(required)]` still applies to the field as a whole.
- **Direct S3 uploads.** Enable the `s3` feature and select a private S3 disk. The browser uploads a
  single file to a staging key. Oxwire checks the stored object's size and validates the captured
  bytes before copying them to a private key that the staging URL cannot change. Signed previews
  use the Oxwire preview route so it can set the same hardened headers for local and S3 storage.
  Run `oxwire:configure-s3-upload-cleanup` to install a one-day rule for Oxwire's prefix without
  replacing the bucket's unrelated lifecycle rules. Run or schedule `oxwire:clean-uploads` for local disks.
- **Pagination.** Enable the Oxwire feature matching your Laravel database driver (`database-sqlite`,
  `database-postgres` or `database-mysql`). `cx.paginate(&self.paginators, query, per_page)` calls the
  framework's paginator with the page from `paginators` and the **original page path** (the update request's
  own path is `/oxwire/update`). The
  result is the framework's paginator. In Blade use `users.links('oxwire-pagination::tailwind')` or
  `users.links('oxwire-pagination::bootstrap')` to emit Livewire actions instead of navigation links. For simple
  and cursor pagination, use the corresponding `simple-tailwind` or `simple-bootstrap` view. Pass
  `{ page_name: 'users' }` as the second argument when using a named paginator. `Paginators` provides `next_page`,
  `previous_page`, `goto_page(n, name)`, `set_page` and `reset_page` as built-in actions. Length-aware, simple
  and cursor paginators are supported, as are several paginators per component. Use
  `#[oxwire::component(without_url_pagination)]` to skip history synchronization. Page actions run
  `#[updating(paginators)]` and `#[updated(paginators)]` hooks and the corresponding named hooks, such as
  `#[updated(paginators.page)]`.
  When accepting cursor URLs created by Eloquent, order by an unqualified column (for example
  `.order_by("id")`). A typed Laravel for Rust column produces a qualified key in the encoded cursor.
- **Downloads.** Returning `oxwire::Download::new(name, bytes)` from an action sets `effects.download`, capped
  by `oxwire.download.max_bytes`, because the file travels base64-encoded inside JSON. `Download::stream`
  and `Download::try_stream` read a producer incrementally under the same cap. The unchanged client
  still receives the resulting bytes in the download effect.
- **Streaming.** `cx.stream("answer").append(chunk).await?` switches the response to Livewire's streamed format
  through the framework's `Streamed::channel`. That producer must be owned (`Send + 'static`), so a request with
  a streaming action moves the whole update run (state, `Cx`, the remaining calls, the render) into the
  producer. Oxwire runs the whole Laravel request pipeline inside the producer, including global middleware
  that establishes task-local state. The framework writes the session once after the update, before the final
  JSON payload. Streaming starts sending bytes before that save. With the
  cookie driver the new session payload cannot reach the client, because the headers are already sent.
  Streamed actions also cannot send a regenerated session cookie or other late response headers.

### Testing

```php
Livewire::test(Counter::class, ['start' => 5])
    ->call('increment')
    ->assertSet('count', 6)
    ->assertSee('6')
    ->set('count', 'abc')
    ->assertHasErrors(['count']);
```

```rust
#[laravel::test(app = create)]
async fn counter_increments(app: Application) {
    oxwire::test::<Counter>(&app)
        .mount(serde_json::json!({ "start": 5 })).await
        .call("increment", ()).await
        .assert_set("count", 6)
        .assert_see("6")
        .set("count", "abc").await
        .assert_status(419);                // a type error, as in Livewire
}

#[laravel::test(app = create)]
async fn save_validates(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    oxwire::test::<CreatePost>(&app)
        .acting_as(&user)
        .mount(()).await
        .set("form.title", "").await
        .call("save", ()).await
        .assert_has_errors(["form.title"])
        .assert_not_dispatched("post-created")
        .assert_no_redirect();
    Ok(())
}
```

As with Livewire's `Testable`, each step is a real in-process request. The provider
registers a test page when the `testing` feature is on, and only requests carrying
a private in-process extension can use it. The helper drives the prepared router
from `OxwireServiceProvider::router(app)` with `tower::ServiceExt::oneshot`.
Laravel for Rust 0.2's own test client uses the unwrapped router, which cannot
replay the originating route. Updates carry the signed snapshot, cookies and
CSRF token. `cross_site_commit().await.assert_csrf_rejected()` submits a request
without a token and checks the stock middleware's 419 response. Test-only
setup logs in through the configured session guard and seeds cookies through
the public Laravel response API. Do not enable `testing` in production builds.

The component assertions use snake case:

- Properties: `assert_set` (a value or a predicate, with a strict variant), `assert_not_set`, `assert_count`,
  `assert_snapshot_set` and `assert_snapshot_not_set` (with strict variants).
- Rendering: `assert_render_skipped`, `assert_render_not_skipped`.
- Output: `assert_see`, `assert_dont_see`, `assert_see_html`, `assert_dont_see_html`,
  `assert_see_html_in_order`, `assert_see_text`, `assert_dont_see_text`.
- Return values: `assert_returned`.
- Events: `assert_dispatched` (with params or a predicate), `assert_not_dispatched`, `assert_dispatched_to`.
- Validation: `assert_has_errors` (keys, rules or messages), `assert_only_has_errors`,
  `assert_has_no_errors`.
- Redirects: `assert_redirect`, `assert_redirect_contains`, `assert_redirect_to_route`, `assert_no_redirect`.
- JavaScript: `assert_js`, `assert_no_js`.
- Downloads: `assert_file_downloaded`, `assert_no_file_downloaded`.
- Responses: HTTP status helpers (`assert_status`, `assert_forbidden`, …) and `response()`
  for the raw headers and body. The framework cannot construct a `TestResponse` from
  this router, so its specialized assertions are not forwarded.

The helpers mirror Livewire's: `set` (one path), `set_many` (a map), `toggle`, `call`, `refresh`, `commit`, `fill`, `upload`,
`dispatch`, `get`, `html`, `instance`, `view_data`, `id`, `acting_as`, `with_query_params`, `with_url_params`,
`with_cookies`, `with_headers`, `without_lazy_loading`. Page responses get `assert_see_oxwire::<T>()` and
`assert_dont_see_oxwire::<T>()`.

### Templates and directives

| Livewire Blade | Oxwire (oxblade) |
| --- | --- |
| `<livewire:counter :count="5" />` | `<oxwire:counter :count="5" />` |
| `@livewire('counter', ['count' => 5])` | `@oxwire('counter', {count: 5})` |
| `@livewireStyles`, `@livewireScripts`, `@livewireScriptConfig` | `@oxwireStyles`, `@oxwireScripts`, `@oxwireScriptConfig`, plus auto-injection |
| `@persist('player')` | `@persist('player')` |
| `@teleport('body')` | `@teleport('body')` |
| `@script`, `@assets` | `@script`, `@assets` |
| `{{ $this->total }}` | `{{ this.total }}` |
| `@this`, `@entangle('x')` | `@this`, `@entangle('x')` |
| `@island … @endisland`, `@placeholder` | `@island … @endisland`, `@placeholder` |
| `wire:*`, `x-*`, `$wire` | unchanged: plain attributes, read by the client |

All of these are in v0.1. oxblade's migration tool learns to rewrite `<livewire:…>` and `@livewire…` to the
Oxwire forms and component property reads from `$this->name` to `this.name`.
Oxwire doesn't accept the `livewire:` tag itself: the name belongs to Livewire.

**The escaping trap**, documented prominently (it exists in Livewire too). `{{ }}` HTML-escapes, but a
`wire:click` value is JavaScript. `wire:click="select('{{ name }}')"` is an injection when `name` holds
`'); alert(1); ('`: the browser decodes `&#039;` back to `'` before Alpine evaluates it. The docs teach
`wire:click="select(@js(name))"` or passing ids, and `blade:check` gets a lint for `{{ }}` inside `wire:` and
`x-` attribute values.

### Component guards

Component guards are an Oxwire extra, not a replacement for persistent middleware.
`#[oxwire::component(guard = …)]` runs an async check on mount and on every update, before models load, hooks
run or anything renders:

```rust
#[oxwire::component(guard = guards::can_view_project)]
pub struct ProjectBoard { pub project: Model<Project>, … }

async fn can_view_project(cx: &mut GuardCx) -> oxwire::Result<()> {
    cx.require_auth::<User>().await?;
    cx.authorize(policies::view_project, cx.key_of("project")?).await
}
```

### Setup

```rust
// src/app.rs
let app = Application::configure()
    .with_providers(|p| {
        p.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        p.add(oxwire::OxwireServiceProvider::default());
    })
    .with_routing(|routing, _| { routing.web(routes::web::routes); })
    .create();
let router = OxwireServiceProvider::router(app).await?;
```

`OxwireServiceProvider` registers its Blade extensions in the provider's `config` hook
(`register_blade_extensions`), and its routes, middleware and asset route in `register`.
`OxwireServiceProvider::default().persistent_middleware([..])` is Livewire's `addPersistentMiddleware`.

## Configuration

Every `config/livewire.php` key with a meaning on the server is available under `oxwire.*`, with Livewire
4.4.11's default. Oxwire adds a few keys of its own, marked below.

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `oxwire.path` | string | `"/oxwire"` | Oxwire only. The prefix of the update, upload, preview and module routes. |
| `oxwire.component_layout` | string | `"layouts::app"` | The layout of full-page components. |
| `oxwire.component_placeholder` | string or none | none | The default lazy placeholder view. |
| `oxwire.component_locations`, `oxwire.component_namespaces` | lists | Livewire's | Where view-based components and the `layouts` and `pages` namespaces are found. |
| `oxwire.view_path` | string | `"oxwire"` | The view prefix of components without an explicit `view`. |
| `oxwire.make_command` | table | `type = "sfc"`, `emoji = true`, `with = {js, css, test} = false` | Defaults of `oxwire:make`. |
| `oxwire.temporary_file_upload.disk` | string | the default disk | |
| `oxwire.temporary_file_upload.rules` | rules | `required`, `file`, `max_kilobytes(12288)` | Global upload rules, checked at ingress. |
| `oxwire.temporary_file_upload.directory` | string | `"oxwire-tmp"` | Livewire's is `livewire-tmp`. |
| `oxwire.temporary_file_upload.middleware` | middleware | throttle 60 per minute | |
| `oxwire.temporary_file_upload.preview_mimes` | list | Livewire's list (`png`, `gif`, `bmp`, `svg`, `wav`, `mp4`, `mov`, `avi`, `wmv`, `mp3`, `m4a`, `jpg`, `jpeg`, `mpga`, `webp`, `wma`) | Previews of active types are served as attachments. |
| `oxwire.temporary_file_upload.max_upload_time` | minutes | `5` | The lifetime of the signed upload URL. |
| `oxwire.temporary_file_upload.cleanup` | bool | `true` | Removes temporary files older than 24 hours. |
| `oxwire.render_on_redirect` | bool | `false` | |
| `oxwire.legacy_model_binding` | bool | `false` | |
| `oxwire.inject_assets` | bool | `true` | Auto-injection of styles and scripts. |
| `oxwire.navigate.show_progress_bar` | bool | `true` | |
| `oxwire.navigate.progress_bar_color` | string | `"#2299dd"` | |
| `oxwire.inject_morph_markers` | bool | `true` | |
| `oxwire.smart_wire_keys` | bool | `true` | |
| `oxwire.pagination_theme` | string | `"tailwind"` | `"tailwind"` or `"bootstrap"`. |
| `oxwire.release` | string | `"a"` | Livewire's `release_token`. Part of `memo.release`. |
| `oxwire.csp` | bool | `false` | Livewire's `csp_safe`. Serves `livewire.csp.min.js`. |
| `oxwire.payload.max_size` | bytes | `1048576` (1 MiB) | |
| `oxwire.payload.max_nesting_depth` | integer | `10` | Path segments. |
| `oxwire.payload.max_calls` | integer | `50` | Calls per request. |
| `oxwire.payload.max_components` | integer | `200` | Components per request. |
| `oxwire.bind` | `"off"`, `"session"` or `"strict"` | `"off"` | Oxwire only. [Decision 0006](decisions/0006-session-binding-opt-in.md). |
| `oxwire.download.max_bytes` | bytes | 10 MB | Oxwire only. |

Oxwire also caps the length of each string and array in an update value, and, for the two-pass render, the
number of children, the nesting depth, the concurrent mounts and the output bytes of one request. Each of these
is configurable. Their defaults are set during implementation and recorded here; they stay above what any
request within Livewire's payload limits needs. The initial limits are 200 mounts,
10 nested levels, eight simultaneous mount invocations and 8 MiB of rendered output per request.

## Behaviour at the edges

### Errors and status codes

| Situation | Status | Note |
| --- | --- | --- |
| Missing `X-Livewire` header or wrong content type | 404 | as Livewire |
| Malformed envelope, or `params` neither a list nor a string-keyed object | 404 | |
| Body over `payload.max_size`, too many components or calls, a path too deep, an update value over its caps | 413 | |
| Too many MAC failures from one IP | 429 | checked before any MAC work |
| Bad CSRF token | 419 | the framework's `PreventRequestForgery` |
| Bad MAC, release mismatch, binding mismatch, unknown component | 419 | "page expired" |
| Snapshot data that no longer decodes into the struct (a deploy changed it) | 419 | |
| A locked, model or upload path written, or a container over them replaced | 419 | |
| Unknown path, path into a leaf, a value that doesn't decode into the field or parameter type | 419 | as Livewire's type errors |
| A call to something that isn't an action | 419 | as Livewire's unknown method |
| Dispatch of an event the component does not listen to | 500 | error dialog, as Livewire's `EventHandlerDoesNotExist` |
| Dispatch with malformed event parameters | 404 | |
| Ordinary action policy denies | 403 | fails the whole request |
| A direct call to the reserved `mount` lifecycle method | 500 | pinned Livewire rejects lifecycle calls separately |
| Bad child or parent descriptors in a bundle: duplicate ids, a different component at a key, reordering | 419 | |
| Origin mismatch, or the original route no longer resolves | 404 | as Livewire's persistent middleware |
| Persistent middleware or a guard denies | its own response (often 403 or a redirect) | |
| Missing model row | 404 | as `firstOrFail` |
| Bad upload handle | 403 | |
| `#[json]` method denied | 200, with `returnsMeta[i].status = 403` | inside a successful response |
| Validation failure in a `#[json]` method | 200, with `returnsMeta[i].errors` | leaves the component error bag unchanged |
| `#[json]` method fails another way | 200, with `returnsMeta[i].status = 500` | without the message |
| Validation failure in an action | 200 | errors in `memo.errors` |
| Any other application error | the framework's error response | after the `exception` hook |

The client shows 419 as "This page has expired" and every other non-2xx in its error dialog, so production error
pages carry no internals.

### Order of checks

For each request: the IP's failure quota (429, before any MAC work) → envelope structure and limits (404, 413)
→ for each component: MAC (419, counted against the quota) → parse → component name, release token, and
strict update path (419) → session binding,
when in session mode (419) → origin and route (404), persistent middleware → strict binding, if enabled (419) →
the optional app-wide and component guards → child and parent descriptors (419) → decode data into the struct (419) → load models
→ hooks → updates → calls → render.

### Limits

- Payload limits are Livewire's: 1 MiB body, 200 components, 50 calls, 10 path segments. serde_json's recursion
  limit bounds nesting inside values; per-string and per-array caps bound update values.
- Integers outside ±(2⁵³ − 1) fail at dehydrate unless the field is `#[wire(as_string)]`.
- Downloads are capped at `oxwire.download.max_bytes`.
- The two-pass render has request-wide caps on child count, nesting depth, concurrent mounts and output bytes.

### Empty input

- An empty `updates` map and an empty `calls` list are a plain re-render, as `$refresh`.
- Empty strings and whitespace in updates reach the setter unchanged; `""` for an `Option` of a number is
  `None`.
- A component with no fields still has a snapshot with `"data":{}`.

### Concurrency

- Requests from one page may overlap (`wire:model.live`, `#[async_action]`). The framework has no session
  locking and saves the session after every request, so overlapping requests can lose flash or session writes,
  as with Livewire on a non-locking session driver. The docs say so.
- Within one request, child mounts, model loads and independent components run concurrently, bounded by the
  caps above. Each effect body evaluates at its directive visit. Component assets finalize in dehydrate order, followed by ordinary view assets.
- Replaying an older snapshot from the same session is possible in every binding mode. Actions must authorize
  the current principal and make one-shot side effects idempotent ([threat model](threat-model.md)).

## Crates and integration

### Crates

One repository, `bowerbird-si/oxwire`, kind `original`, `security_sensitive = true`. Lockstep versions.

| Crate | Contents | Depends on |
| --- | --- | --- |
| `oxwire-core` | Protocol types (request, snapshot, memo, effects), the transport encoding and snapshot writer, signing and key derivation, the `Wire` trait and the path type, limits, root-attribute splicing, the stream chunk format. No framework, no I/O. Most fuzz targets live here. | `serde`, `serde_json`, `hmac`, `sha2`, `hkdf`, `subtle` |
| `oxwire-macros` | `#[component]`, `#[actions]`, `#[derive(Wire)]`, `#[derive(Rules)]`, `#[derive(WireModel)]` | `syn`, `quote` |
| `oxwire` | The Laravel for Rust adapter: service provider, routes, middleware, `Cx`, the component registry, the lifecycle runner, models, validation, uploads, pagination, events, the oxblade integration (tag namespace, directives, block markers), assets and auto-injection, `oxwire::test` (feature `testing`) | `oxwire-core`, `oxwire-macros`, `laravel-rust = "0.2"`, `oxblade-laravel = "0.3"`, and `oxblade` and `inventory` where it uses their APIs |

### oxblade integration

What Oxwire needs from oxblade, against what oxblade 0.3.0 has:

| Need | oxblade 0.3.0 | Change needed | For |
| --- | --- | --- | --- |
| `<oxwire:name …/>` tags | `tag_namespace("oxwire", "oxwire")` maps both tag spellings to the same prefix handler | none | — |
| The handler records a mount and writes a placeholder | `component_prefix` with `PrefixComponentRender::Direct` and `Output::raw` does this; its callback gets the evaluated props, the attribute bag and the rendered slots | nothing | — |
| Component views rendered with the component's own data | Oxwire renders them itself through the engine after the async phase | `PrefixComponentRender::ViewWith(name, data)` would allow a synchronous fast path for children without `mount` (additive; the enum is `non_exhaustive`) | later |
| Block directives whose body Oxwire wraps | `block_directive_fn` captures the rendered body for `@script` and `@assets` and `DirectiveContext::site()` gives them stable default keys | none | v0.1 |
| Request facts in the handler (session, errors, user, locale) | `DirectiveContext::request()` and `ComponentContext::request()` | none | — |
| Per-render state for the handler (the child collector) | none | a `RequestContext` extensions slot, or a Tokio task-local set by Oxwire's middleware and visible during the render | v0.1 |
| Root attributes and a single-root check | none | a static single-root lint for `blade:check`. The definitive check runs on the rendered HTML in Oxwire, which also splices the attributes into the first tag | lint later |
| Morph markers | none | `EnvironmentBuilder::block_markers(open, close)`, inserting static text around conditional, loop, `while` and `switch` nodes, and an end marker before `@break` and `@continue` that is emitted only when that exit runs. Never inside a tag's attributes or a `<script>` or `<style>` body, and only while rendering an Oxwire component (Livewire's rules, `SupportMorphAwareBladeCompilation.php:167-246`). Part of the compile cache key | v0.1 |
| Child `@push` / `@prepend` into layout stacks and shared `@once` keys | Shared `RenderState` during the final initial page render | See [decision 0011](decisions/0011-laravel-stack-order.md) | v0.1 |
| `blade:check` knows package registrations | — | [bowerbird-si/oxblade#40](https://github.com/bowerbird-si/oxblade/issues/40) | v0.1 (the `wire:` lint) |
| Island fragments rendered independently | `region_fn`, labeled arguments, lazy blocks and early region completion in oxblade 0.3.2 | render a trusted `RegionSelection` through the registered Laravel engine with an explicit request | v0.1 |
| Lazy computed values and methods from the view | class components have `#[expose]`; no public way for a package to hand the renderer an object with callable methods | a public object bridge for package values, with method calls | v0.1 |

**Async mounts inside a synchronous render** ([decision 0008](decisions/0008-two-pass-render.md)). oxblade
renders synchronously by design, but a child's `mount` may hit the database. Oxwire renders in two passes, with
the API oxblade has today:

1. The prefix handler mounts nothing. It records an owned `(name, props, key, slot HTML)` in a per-render
   collector, writes a placeholder comment carrying a per-request random nonce and a unique id with
   `Output::raw`, and returns `PrefixComponentRender::Direct`.
2. After the render, Oxwire mounts the recorded children (concurrently, bounded), renders them and splices them
   in, recursing for grandchildren.

Details:

- Slots render before the parent's callback, so a tag inside a slot is recorded first and replaced inside the
  slot HTML; the splice handles that order.
- Each placeholder is consumed exactly once. Anything else that looks like a placeholder is left alone, so user
  content can't forge one.
- Children already known to the parent never reach the collector: the handler emits their stub directly.
- Nothing borrowed from a render crosses an `.await` (oxblade's budget holds an `Rc`, and slots borrow the
  render context). Only owned inputs go into the async phase.
- A nonce authenticates a placeholder but doesn't bound fan-out, and the adapter gives each render a fresh
  output budget. So Oxwire enforces request-wide caps on child count, nesting depth, concurrent mounts and total
  output bytes.
- `@script` and `@assets` evaluate at each visited site. Script delivery is last capture per
  component and site, and asset delivery is first claim per request, in component dehydrate
  order followed by ordinary view assets.

For initial pages, the splice is discovery only when the controller returns `oxwire::view()` or uses
an Oxwire full-page route. The final body uses the prepared tree and shared render state as described in
[decision 0011](decisions/0011-laravel-stack-order.md). The async phase runs in Oxwire's
middleware, appended to the `web` group so that it runs inside `StartSession`. Mounts that write the session
(the binding secret, flash data) finish before the session is saved. The same middleware does asset
auto-injection.

**Performance.** oxblade's adapter re-runs every `prepare_source` and precompiler on every render (only the
final compile is cached), and template-defined directives aren't cached at all. So Oxwire registers only
`directive_fn` directives and compile-time hooks, never a text precompiler.

### Framework integration

- **Routes.** The update, upload, preview and module routes are registered by the provider, in the `web`
  group. The JavaScript is served through the framework's asset route ([the JavaScript bundle](#the-javascript-bundle)).
- **CSRF.** The stock `PreventRequestForgery`: `_token` in the JSON body on updates, `X-CSRF-TOKEN` on uploads.
- **Keys.** HKDF from `Encrypter::keys()`, with `APP_PREVIOUS_KEYS` honoured.
- **Persistent middleware** ([decision 0007](decisions/0007-persistent-middleware-route-matching.md)). At mount,
  Oxwire's page middleware records in the signed memo the route identity (`memo.route`: URI and domain, from
  `request.current_route()`), the page path, method and origin. On update, Oxwire resolves that route again
  against the **current** routes and runs the persistent middleware it has against a request rebuilt from the
  memo, before anything is hydrated. A route that no longer resolves, or a different origin, is a 404, as in
  Livewire. The default list covers session authentication, email verification, and guest redirects.
  Register typed request guards and authorization policies explicitly. The matcher uses the public
  `Application::routes()` listing until native matching is available
  ([laravel/rust-framework#860](https://github.com/laravel/rust-framework/issues/860)).
  A handler-free router built with public APIs gives replay Laravel's route model binding and auth responses
  without invoking the page handler. The route listing doesn't expose explicit binding scopes
  ([laravel/rust-framework#911](https://github.com/laravel/rust-framework/issues/911)), so mirror overrides
  with `binding_scope`. By default, a child with a custom key is scoped.
- **Sessions.** Session binding uses the session store; streamed runs save it at the end of the producer.
- **Validation.** The framework's `Rules` and `Rule` constructors.
- **Pagination.** The framework's paginators, with the original page path.
- **Cache.** The framework cache for `#[computed(persist)]` and `#[computed(cache)]`. The cache is async and
  views render synchronously, so a cached computed value used from a view is prefetched before the render when
  it can't be read lazily.

## The JavaScript bundle

[Decision 0002](decisions/0002-livewire-js-unchanged.md) explains why the bundle ships unchanged.

- **In the crate:** `crates/oxwire/assets/livewire/livewire.min.js` (262,250 bytes; 86,179 gzipped),
  `livewire.csp.min.js` (304,587 bytes), `manifest.json` (`{"/livewire.js":"5b639a71"}`), `PROVENANCE.toml`
  and `LICENSE-livewire.md`. Source maps (about 1.1 MB each) stay out of the crate to keep it small; debug builds
  link to the tag on GitHub instead. The crate stays well under crates.io's 10 MB.
- **Byte for byte.** The files are never edited or minified again. CI compares their SHA-384 against the tag.
- **Serving.** Through the framework's asset route, `app.routing().assets("oxwire", embed!("assets/livewire"))`,
  at `/vendor/oxwire/livewire.min.js?id=<hash>`. The framework picks the bytes by path and computes the `id`
  hash itself (`url::vendor_asset`). A matching `id` gets `Cache-Control: public, max-age=31536000, immutable`,
  and every response gets an `ETag` and answers 304 when it matches. An app can override the file in
  `public/vendor/oxwire/`.
- **The CSP build.** `oxwire.csp = true` points the script tag at the other file,
  `/vendor/oxwire/livewire.csp.min.js?id=<its hash>`. A query suffix can't select different bytes, so it is a
  separate path.
- **The script tag** carries the request's CSP nonce when there is one, and the `integrity="sha384-…"` of the
  file it actually names. Bytes, integrity, ETag and cache policy are tested together for both files.
- **Licences.** The bundle is MIT: Livewire (copyright Caleb Porzio) plus the MIT libraries it bundles: Alpine.js
  and its plugins, `@vue/reactivity`, `nprogress`, and the floating-ui and SortableJS code inside the Alpine
  anchor and sort plugins. The list is confirmed from the tag's lock file when the bundle is vendored. `NOTICE`
  keeps each notice exactly as written. The minified file carries no licence banner, and Oxwire doesn't add one,
  since that would break byte identity. Instead the crate ships `LICENSE-livewire.md`, and the asset route serves
  `/vendor/oxwire/THIRD-PARTY-NOTICES.txt`, which the docs mention.
- **No npm, no Node, no build step** for users. Maintainers re-pin with one script.

## Docs and demo

`docs/` (published at oss.bowerbird.si/oxwire): Getting started (a counter in five minutes), Components,
Properties, Actions, Lifecycle, Validation and forms, Events, Nesting and lazy loading, Pages and layouts,
Uploads, Pagination, Navigation, Streaming, Testing, Security (the authorize-in-actions rule, locked state, the
escaping trap), Migrating from Livewire (a side-by-side table like this spec's), and The client (what is
Livewire's, with links to Livewire's own docs for `wire:` attributes and `$wire`, credited). Every Rust snippet
compiles in CI, as a doc test or in `examples/`.

**Demo** (`examples/demo`): a counter, a todo list with validation, a searchable paginated contacts table with
URL state, an avatar upload with a preview, a lazy dashboard tile, two components talking through events, and a
streaming "typing" response. The browser suite runs against this app.

## Build order

Each milestone's exit criterion includes its security cases.

1. **Groundwork.** The oxblade extension points above, documented in oxblade's spec with tests. Executable route
   matching passes five cases: a policy added after mount, a route that rematches differently, a record whose
   ownership changed, middleware that redirects, and a bundled request whose components come from different
   original routes. The two-pass render, the task-local collector, the middleware inside `StartSession` and the
   raw-body read are prototyped. A cached computed value is read from a synchronous view. Streamed-session
   persistence is settled per session driver.
2. **Protocol core.** `oxwire-core` (transport encoding, byte-exact signing, binding, the `Wire` derive with
   write policies, limits, root splice), the update endpoint, mount and render, persistent middleware, assets
   (both bundles) and auto-injection, the differential driver and PHP image, the browser suite skeleton, and
   `design/parity.md`. Exit: the counter works in a browser with the unchanged bundle; differential cases pass for
   mount, update, call, magic actions and the negative cases; tuple-shaped user data round-trips at several
   depths; a sibling edit next to a locked field succeeds and a parent replacement over it fails; login, logout,
   tenant switch and concurrent first mounts pass in each binding mode.
3. **Component model.** Actions, `Cx`, all lifecycle hooks and `Feature`s, every property attribute,
   validation and forms, events, redirects, `js` and `xjs`, `#[json]`, `#[async_action]`, isolation,
   `#[authorize]`, transitions, `@script`, `@assets`, `@teleport`, `@persist`, pages, layouts and titles, and
   `oxwire::test` with the full assertion set.
4. **Composition and data.** Nested children with signed descriptors and stubs, the two-pass async mount with
   request-wide caps, reactive and modelable, slots, attribute forwarding, `@event` on tags, `wire:ref`, dynamic
   and recursive components, lazy, defer and bundles, islands, `Model` and `Models`, legacy model binding, and
   pagination.
5. **Files, streams and modules.** Uploads (local and S3 direct, including a real S3-compatible PUT and
   finalize), previews, cleanup, downloads, streaming, component script and style modules, and the console
   commands.
6. **Parity sweep and release.** Every parity row done, the threat model final, a fuzzing campaign, the docs
   and the migration guide, the README, and an independent `review-port` audit and security review.

## Framework gaps

Found while reading Laravel for Rust 0.2.0. Each has a workaround in this spec.

- No API matches a path to its route and middleware stack, which persistent middleware needs. Open upstream as
  [laravel/rust-framework#860](https://github.com/laravel/rust-framework/issues/860). Oxwire builds a
  registration-time route table until it lands.
- The framework's HMAC helpers are hidden and not re-exported, and no constant-time compare is exported. Oxwire
  uses `hmac` and `subtle` directly.
- `UploadedFile` has no public constructor and no fake, so a stored temporary upload can't be turned back into
  one and validated with the file rules. Oxwire validates at ingress and keeps the result in a sidecar.
- `Rules::validate` on a JSON map can't validate files and runs without the request (so `current_password` and
  similar rules can't work); there are no `items.*` wildcard rules; `Rules` isn't `Clone`.
- There is no session locking: concurrent requests from one session race, and the last write wins.
- There are no named routes; `signed_route` only signs registered handlers, and `sign_path` isn't re-exported.

The session is saved before a `Streamed` body is produced. That is documented framework behaviour and matches
PHP, not a gap; Oxwire saves the session at the end of the producer.

## Out of scope

- **Livewire 5.** When it ships, it gets its own protocol study and a new Oxwire minor
  ([decision 0003](decisions/0003-pin-livewire-4-4-11.md)).

Nothing else in Livewire 4 is out of scope for v0.1.

## Appendix: one round trip

Initial render in Livewire 4.4.11, with `APP_KEY = base64:` plus 32 zero bytes. Oxwire's output has the same
shape, with `memo` first, `"children":{}` first inside it and its own checksum:

```html
<div wire:snapshot="{&quot;data&quot;:{&quot;count&quot;:0},&quot;memo&quot;:{&quot;id&quot;:&quot;Xq2b6Yk1PdN4cWzR8tLm&quot;,&quot;name&quot;:&quot;counter&quot;,&quot;path&quot;:&quot;counter&quot;,&quot;method&quot;:&quot;GET&quot;,&quot;origin&quot;:&quot;https:\/\/app.test&quot;,&quot;route&quot;:{&quot;uri&quot;:&quot;counter&quot;,&quot;domain&quot;:null},&quot;release&quot;:&quot;a-a-a&quot;,&quot;children&quot;:[],&quot;scripts&quot;:[],&quot;assets&quot;:[],&quot;errors&quot;:[],&quot;locale&quot;:&quot;en&quot;,&quot;islands&quot;:[]},&quot;checksum&quot;:&quot;7d72cdc1…57f8&quot;}" wire:effects="[]" wire:id="Xq2b6Yk1PdN4cWzR8tLm" wire:name="counter">
    <input type="text" wire:model.live="count">
    <button wire:click="increment">+</button>
    <span>0</span>
</div>
```

Typing `5` (after the 150 ms debounce):

```text
POST /oxwire/update   Content-Type: application/json   X-Livewire: 1
{"_token":"…","components":[{"snapshot":"{…count 0…}","updates":{"count":"5"},"calls":[{"method":"$commit","params":[],"metadata":{"type":"model.live"}}]}]}
```

Response:

```json
{"components":[{"snapshot":"{…\"count\":5…, \"checksum\":\"…\"}","effects":{"returns":[null],"html":"<div wire:id=\"Xq2b6Yk1PdN4cWzR8tLm\" wire:name=\"counter\">\n    <input type=\"text\" wire:model.live=\"count\">\n    <button wire:click=\"increment\">+</button>\n    <span>5</span>\n</div>"}}],"assets":[]}
```

`"5"` arrives as a string; the `i64` field's setter parses it, as Livewire's `IntSynth::hydrateFromType` does.
Clicking `+` sends `updates: {}` and `calls: [{"method":"increment","params":[],"metadata":{}}]` and gets
`count: 6` back.
