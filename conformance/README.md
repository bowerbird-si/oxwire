# Livewire conformance

The reference backend is Laravel 13 with Livewire 4.4.11, pinned by
[Composer](php/composer.lock). The Rust counter runs on Laravel for Rust 0.2 with the Oxwire adapter.
Chromium runs the same user interactions for each backend and bundle. It
gets all snapshots, checksums and session tokens from the backend under test.
A PHP recording is never replayed against Oxwire.

The cart case compares public properties read through the component receiver
(`$this->quantity` and `this.quantity`) and computed properties read repeatedly in
one render. It also checks request-local and shared cache invalidation.

## Native view module oracle

Native goldens consumed by adapter unit tests live in
`crates/oxwire/tests/fixtures/native/` so they are available in the crate
archive. The oracle compares its output directly with those same files.

The WP4 module recording is in `native/view-preparation/`, not `fixtures/`. It records the
exact PHP asset bodies and effect names without a browser scenario. To check
the recording and then compare the Rust router against it:

```sh
php conformance/php/view-preparation-oracle.php > /tmp/oxwire-wp4-view-modules.json
node --input-type=module -e 'import assert from "node:assert/strict"; import {readFileSync as read} from "node:fs"; assert.deepEqual(JSON.parse(read(process.argv[1])), JSON.parse(read(process.argv[2])));' conformance/native/view-preparation/wp4-view-modules.json /tmp/oxwire-wp4-view-modules.json
cargo test --locked -p oxwire --test view_sources module_bodies_and_mount_delivery_match_php_and_generation_reloads_sidecars
```

## Native inline lifecycle oracle

Generate the explicit-key recording in process with PHP 8.5 and the locked
Composer dependencies:

```sh
php conformance/php/inline-order-oracle.php > /tmp/oxwire-inline-order.json
cmp conformance/native/inline-order/explicit-keys.json /tmp/oxwire-inline-order.json
cargo test --locked -p oxwire --features testing --test inline_order
```

The test compares the ordered hook trace, including entries in a discarded
section and a shared once gate. It compares original HTML passed to every
`rendered` hook and the actual HTML output, including the `wire:ref`
decoration on output only. It normalizes generated IDs and decodes snapshot
attributes for comparison of keys, child stubs and memo. The comparison
also checks the order after reuse, skip, a mount failure and a failing
`with()`. This recording uses explicit keys. Generated morph markers are covered by
the separate oracle below.

## Native morph marker oracle

Record the locked Laravel and Livewire responses without a browser:

```sh
php conformance/php/morph-markers-oracle.php > /tmp/oxwire-wp66.json
cmp crates/oxwire/tests/fixtures/native/morph-markers/wp66.json /tmp/oxwire-wp66.json
cargo test --locked -p oxwire --features testing --test morph_markers --test morph_gaps
```

The HTTP test covers mount, an unchanged update, a state-changing update, and
lazy resume. It compares root HTML, slot and island fragments, script bodies,
asset bodies on lazy resume, and child keys. It removes signed transport attributes and substitutes
per-instance fragment IDs and tokens. It does not reserialize or strip HTML
comments. In both marker modes, the slot matrix compares default-slot
presence and exact bytes on mount, retained parent update, and lazy resume.
It also checks the slot names in the child snapshots. The reduced Rust
probes isolate renderer behavior from Oxwire's
lifecycle. The PHP oracle also checks that a Blade comment alone does not
separate adjacent effect directives. See the
[decision record](../design/decisions/0015-morph-markers-and-attributes.md)
for the deliberate differences.

## Native developer tools oracle

With the locked Composer dependencies installed, record Livewire's default
generator options, SFC and MFC file creation and conversion, and its test
helper's lazy and eager initial mounts.

```sh
php conformance/php/devtools-oracle.php > /tmp/oxwire-devtools.json
cmp crates/oxwire/tests/fixtures/native/devtools/wp7.json /tmp/oxwire-devtools.json
php conformance/php/http-assertions-oracle.php > /tmp/oxwire-http-assertions.json
cmp crates/oxwire/tests/fixtures/native/devtools/http-assertions.json /tmp/oxwire-http-assertions.json
cargo test --locked -p oxwire --features testing --lib
```

The Rust console and test-browser cases read the same recording. Source file
extensions, standalone Cargo smoke tests, and generated Rust code are
native to Oxwire and are not compared byte for byte. The HTTP oracle records
the pinned Laravel `TestResponse` verdicts for fragment members and missing
paths. The Rust suite applies the same assertions to real test-router responses.

## Install and record

Use PHP 8.4 with PDO SQLite and the extensions required by Composer, Composer 2 and Node 22
or newer. From the repository root:

```sh
composer install --working-dir=conformance/php --no-interaction
npm ci --prefix conformance/driver
PLAYWRIGHT_SKIP_BROWSER_GC=1 npm exec --prefix conformance/driver -- playwright install --only-shell chromium
PHP_BIN=php8.4 node conformance/driver/record-php.mjs conformance/fixtures/counter.json
cargo build --locked -p oxwire --features database-sqlite --example counter
node conformance/driver/record-rust.mjs /tmp/oxwire-rust-counter.json
node conformance/driver/compare.mjs conformance/fixtures/counter.json /tmp/oxwire-rust-counter.json
PHP_BIN=php8.4 node conformance/driver/record-php.mjs conformance/fixtures/lifecycle.json lifecycle
node conformance/driver/record-rust.mjs /tmp/oxwire-rust-lifecycle.json target/debug/examples/counter lifecycle
node conformance/driver/compare.mjs conformance/fixtures/lifecycle.json /tmp/oxwire-rust-lifecycle.json
PHP_BIN=php8.4 node conformance/driver/record-php.mjs conformance/fixtures/preferences.json preferences
node conformance/driver/record-rust.mjs /tmp/oxwire-rust-preferences.json target/debug/examples/counter preferences
node conformance/driver/compare.mjs conformance/fixtures/preferences.json /tmp/oxwire-rust-preferences.json
npm test --prefix conformance/driver
```

Omit `PHP_BIN` if `php` already points to PHP 8.4. The recorder starts and
stops a native PHP server on loopback with an isolated file session directory.
Use `OXWIRE_ORACLE_PORT` to change the default port (19813), or set it to
`0` for an available port. Use the default when updating the tracked recording
to keep the recorded origin and its signatures stable.

To run the oracle separately, start `php artisan serve --host=127.0.0.1 --port=19813`
in `conformance/php/`. This app uses a public fixture key, a frozen Laravel clock
and deterministic component IDs. It is for local tests only.
For the data fixtures, set `OXWIRE_ORACLE_CASE` to `model`, `legacy`,
`pagination` or `pagination-local` when starting the standalone PHP server
so it seeds the appropriate in-memory database.

The Rust recorder starts two loopback-only instances, one per bundle, and stops
them after the recording. It checks the served bytes, script integrity, versioned
cache policy and conditional 304 response for both assets.

For a separate backend, run the recorder against its fixture origin:

```sh
node conformance/driver/record.mjs --base http://127.0.0.1:19813 --php --out /tmp/oxwire-php-counter.json
node conformance/driver/record.mjs --base http://127.0.0.1:3000 --csp-base http://127.0.0.1:3001 --out /tmp/oxwire-rust-counter.json
node conformance/driver/compare.mjs /tmp/oxwire-php-counter.json /tmp/oxwire-rust-counter.json
```

The `--php` flag records PHP, Laravel and Livewire versions, the Composer
lock hash and oracle settings, read from `/fixture-provenance`. Each recording
contains the original initial component markup, the browser's JSON exchanges
in request order, the served bundle hash and the invalid-input statuses.
The recorder redacts CSRF tokens, drops endpoints and headers specific to the
session, and does not save cookies or error bodies.

## Native value codecs

The PHP CLI can record the tuple bytes, numeric conversions, date edits
and path updates without starting either application. The Rust
`crates/oxwire/tests/value_codecs.rs` test compares the exact signed data
projection against this independently generated fixture. CI checks the PHP
fixture with the same Composer pins, allowing only PHP 8.4 patch-version
differences.

~~~sh
php8.4 conformance/php/record-value-codecs.php > conformance/native/value-codecs.json
cargo test --locked -p oxwire --test value_codecs
~~~

## What the comparator checks

It compares requests (including `updates`, `calls` and their metadata),
HTTP status, the initial component region and update HTML, plus the decoded
snapshots and effects. The only transformations are:

- Remove `wire:id`, `wire:snapshot` and `wire:effects` from HTML start tags
  after decoding and retaining their contents for structured comparison. Keep
  every other byte, including HTML comments.
- Match component IDs in discovery order and replace references in snapshot
  IDs, child descriptors and markup. Compare a snapshot's own request origin
  as a fixture-relative value. An unrelated origin is not normalized.
- Match slot instance references and verify each fragment's pairing CRC
  before replacing its backend-specific token. Compare the remaining slot
  markup, content and mode. Retain the component ID on skipped responses.
- Match opaque island tokens across opening and closing markers, snapshots,
  call metadata and fragment effects. Names inferred from tokens are mapped
  too. Validate the shape and component binding of Oxwire's lazy island
  grants and the per-occurrence IDs before omitting them from the comparison.
- Decode lazy mount containers to compare the target component name and mount
  props. PHP and Oxwire sign different container envelopes and encode an
  empty prop bag as `[]` and `{}`, respectively. The comparator
  checks the Oxwire target ID against the pending snapshot on the request.
- Ignore the opaque snapshot `checksum` and `memo.release`. Normalize
  empty `memo.children` as `{}` or `[]`, but compare nonempty child maps.
  Ignore only Oxwire's `memo.bind` and `memo.kids`.
- Project snapshot `data` through Livewire's client tuple rule, recursively
  taking the value from `[value, {s: …}]`. This drops synthesizer metadata,
  including model keys and upload metadata inside those tuples. It does not
  ignore client-visible model or upload values, request arguments, or effect
  fields. Requests are not tuple-decoded.

The `blade-effects` case checks initial CSS, CSS delivered on an update,
and that interpolated script and asset blocks are not sent again when their
rendered content changes on the next update.
It also checks that the standard bundle runs byte-identical scripts from
different template positions. The pinned CSP bundle delivers the same
effects but does not execute these expressions.
The comparator maps opaque block keys consistently across signed memos
and effects. It compares effect order and trims leading and trailing
whitespace from the captured script and asset bodies.

The `islands-inline` case compares mount output, root-update preservation,
nested targets, lazy and deferred resume, `always`, `skip`, and runtime
overlays. It also checks append/prepend, stock-client polling, and the
ordered stream frames and DOM they produce. The Oxwire-only
`islands-repeated` case uses the same pinned client in both bundles and
asserts that a group update reaches both ranges after a root refresh.
The Oxwire-only `islands-nested` case asserts that a parent and a nested
component can update their own ranges without changing one another, even
when they use the same declaration in a shared partial. Livewire 4.4.11
gives repeated visits the same token, so these are not differential cases.

The `island-effects` case renders a shared inclusion in two different named
islands, both on mount and in a single update. The two rendered bodies differ,
so the recordings can check that the last script body wins per component and
that the first asset body wins per request. A second update still morphs both
ranges, but neither previously delivered site is resent. The in-process
`php conformance/php/island-effects-oracle.php` records the script and asset
bodies, memo keys and fragment order independently of Chromium.

The `layout-stacks` case checks two component instances contributing pushes
and prepends to the same layout stack, with shared `@once` and `@pushOnce`
keys. A component update changes its own HTML without changing the stack
already shown on the page.

The uploads case checks real multipart requests through the pinned browser bundles,
single and multiple files, append, preview, removal, invalid content, and client-side
cancellation. Comparisons validate the shape of signed URLs and handles before
normalizing them. File identities are matched consistently across calls, effects and
snapshots. The preview check also requests the signed URL and verifies its MIME type.

For each invalid-input case, the recorder makes a valid control update,
takes its fresh snapshot within that same browser session, and checks only
the next response status. It never writes the invalid requests or error
bodies into the fixtures. Livewire currently returns 419 for the checksum,
locked property and invalid typed value checks, and 500 for the lifecycle
hook and body limit checks. Statuses are compared by the client's
reaction, which is all a page can observe: `ok` (2xx), `expired` (419, the
"page expired" prompt) and `error-dialog` (every other non-2xx status, shown in
Livewire's error dialog). So Oxwire may answer an oversized body with 413 where
Livewire answers 500, but a case that Livewire answers with 419 must also be 419.
The fixtures keep the raw codes.

The event fixture checks unlisted events (500) and malformed dispatch parameters
(404). The action-effects fixture checks that a denied ordinary action fails the
request with 403, while a JSON call missing a required argument returns HTTP
200 with a null result and a call-local 500 status, without an HTML effect.
A JSON action that aborts with 404 also returns HTTP 200 but reports 404 for
that call. The recorder checks those JSON effects before comparing the HTTP reaction class.

The `request-followups` fixture sets Laravel URL defaults from the fixture's
current tenant and compares the advertised and requested update URLs. It
also loads both pinned bundles through a custom script route with middleware
and a CSP nonce. After lazy resume it binds a model argument from a browser
key and records the exact 404 for a missing row without recording the error
page. It also checks the same custom URL with only `livewireScriptConfig.uri`
and probes missing models before and after the first frame. The recorder tracks
the late stream ending separately from HTTP status.

The `lazy-bundle` fixture also checks that PHP-falsy bound loading flags leave
an ordinary component eager without adding a resume request.

## Add a case

1. Add a component, Blade view and route to the PHP app. Give mounted
   components literal keys so the HTML is independent of checkout paths.
2. Add `cases/<id>.json` with that ID, a path and an ordered list of steps.
   A step can type into a selector, click a selector, visit another page on the
   same origin, wait for idle with the expected cumulative update count, or
   assert exact text, a detached element or a query parameter. A
   `callTogether` step groups client action calls in the same browser turn.
   See [counter.json](cases/counter.json) for examples. The runner appends
   `?bundle=normal` or `?bundle=csp`. Both fixture routes must serve the
   pinned script in a `script[src][data-update-uri]` tag and put their
   component markup inside one `data-oxwire-case="<id>"` region. The shell
   and script URLs aren't compared.
3. For an invalid-input case, configure a trigger that sends a single
   successful action, the fixture's locked and typed paths, a no-op lifecycle
   hook and the body cap. This part of the driver requires loopback.
   The lazy checksum case uses the initial successful browser resume as its
   control, then corrupts only the captured lazy container's checksum.
4. Record with `record-php.mjs conformance/fixtures/<id>.json <id>`. Add the
   matching Oxwire fixture route, and update the
   [parity matrix](../design/parity.md). Add server-side assertions for any
   invariants the browser can't observe.

## Compare direct S3 uploads

The native MinIO recorder starts a loopback-only bucket with disposable credentials
and storage. It stops the server and removes the bucket data on exit. It compares
both bundles, including single-file upload and rejection of multiple files.
The Rust run also tests a spoofed object, an oversized object and a second PUT
to the staging key after finalization. It checks that installing the bucket
cleanup rule twice does not add a duplicate rule.

```sh
cargo build --locked -p oxwire --features database-sqlite,s3 --example counter --example console
MINIO_BIN=/path/to/minio PHP_BIN=php8.4 node conformance/driver/record-s3.mjs \
  /tmp/uploads-s3-php.json /tmp/uploads-s3-rust.json target/debug/examples/counter target/debug/examples/console
```

## Compare console commands

Console commands use no client bundle. This check runs the native Laravel for Rust
console and the PHP oracle in disposable application directories, compares the
generated artifact kinds, and converts the same component in both directions.

```sh
cargo build --locked -p oxwire --example console
PHP_BIN=php8.4 node conformance/driver/console.mjs target/debug/examples/console
```

## Re-pin Livewire

Update the Composer lock, vendored assets and their [provenance](../crates/oxwire/assets/livewire/PROVENANCE.toml),
and notices together. Run `scripts/verify-livewire-assets` to compare SHA-384
with the tag, then `node conformance/driver/surface.mjs` to regenerate the
client surface inventory and re-record the cases. The surface extraction
looks for static property references and strings in both bundle ASTs.
It is a review aid and cannot detect arbitrary behavioral changes or
server-only keys.

The events, action-effects and page-context fixtures cover nested event
listeners and dispatch targeting, server action effects, full-page routing and
layout slots, and locale and history-cache handling. The page case can assert a
document title and the cache headers on both page and update responses.

The pagination fixture checks Bootstrap selected by config, an app override
of the simple view, and qualified multi-column cursors in both directions.
The native upload recorders seed stale fixtures in the selected temporary
disk and verify they are gone after finalization. They also check custom
middleware and ingress expiry. The Oxwire recording verifies that a provider
redirect only happens for the session that owns the file.

The streaming case probes the raw response before and after commitment and
checks the pinned client's recovery from a late error. It checks the response
headers, delivered frames, final envelope (or its absence), and exact status
for oversized frames and downloads under each backend's policy. Error bodies
and the large payloads used for the limits are not saved.

## Pages and asset effects

The `page-effects` case checks selected layout data and a Blade inheritance
section, the initial response mutator, teleport, tracked Vite output,
explicit nonce and tag attributes, repeated script and asset sites, and a
component-free navigation destination with forced asset injection. Both
bundles render the same client expressions. The standard bundle also
evaluates the captured script and sends an Alpine entanglement update.

```sh
PHP_BIN=php8.4 node conformance/driver/record-php.mjs conformance/fixtures/page-effects.json page-effects
node conformance/driver/record-rust.mjs /tmp/oxwire-rust-page-effects.json target/debug/examples/counter page-effects
node conformance/driver/compare.mjs conformance/fixtures/page-effects.json /tmp/oxwire-rust-page-effects.json
php8.4 conformance/php/page-injection-oracle.php > /tmp/oxwire-injection.json
cmp crates/oxwire/tests/fixtures/native/page-effects/injection.json /tmp/oxwire-injection.json
php8.4 conformance/php/page-assets-oracle.php > /tmp/oxwire-published.json
cmp crates/oxwire/tests/fixtures/native/page-effects/published.json /tmp/oxwire-published.json
```

The publishing oracle runs Livewire's publish command into an isolated
directory and records only digests. The Rust test checks publication
against those digests, including stale-file refusal and forced replacement.

The page injection oracle dispatches Laravel's `RequestHandled` event
with the locked Livewire installation. It records exact placement of
captured assets, a preload and normalized client tags, including
matches inside comments. The Rust test checks that placement and the
one existing Oxwire exception: head assets still reach an explicit
`</head>` when the HTML end tag is omitted.

## Root attribute injection

Regenerate the Livewire 4.4.11 root splicing cases after installing the PHP dependencies.

```sh
php8.4 conformance/php/root-attributes-oracle.php > conformance/native/root-attributes/cases.json
```

The `oxwire-core` protocol test compares the exact injected HTML. It separately checks
that Oxwire still rejects missing or multiple roots and collisions with injected attributes.
