# 13. PHP value types in Rust

Date: 2026-12-05

Status: Accepted (GIN-4851).

## Context and decision

Oxwire runs Livewire 4.4.11's JavaScript unchanged. The parity audit's
[Properties, attributes and data](../parity-gaps.md#properties-attributes-and-data)
section identifies where serde JSON alone loses a PHP value's shape or type.
The current [spec](../SPEC.md#transport-encoding) uses recursive `arr` tuples
for general containers and special model/upload shapes. At the base of this
note, the state implementation is in `component.rs`, the generated component
impl and `oxwire-core/{wire,transport}.rs`, not a separate adapter `state.rs`.

**Use typed codecs behind `Wire`, with separate operations for projection,
verified snapshot decoding, and browser edits.** A field's Rust declaration
picks its codec. Compound codecs recurse through declared child codecs rather
than first flattening everything to ordinary serde JSON. Keep serde for ordinary
Rust use and views, and keep the path policy in `Wire`. A native-only component
can use existing plain Rust types without adopting PHP wrappers. Add wrappers
where PHP semantics differ.

- A verified snapshot is still verified over its original bytes before any
  state decoding. Within the selected state descriptor, check the exact tuple
  shape, the expected `s`, any constant labels and the allowed payload. A
  class label, even from a signed snapshot, is never a Rust type lookup.
  Accept only application-declared variants for a heterogeneous value, never
  instantiate by string. Model keys and optional model metadata get their own
  typed checks. Bump the release token for incompatible snapshot or storage
  formats. Old snapshots are rejected, and obsolete persisted envelopes are
  discarded without an untyped fallback. No change to `snapshot.rs` signing, the `protocol.rs` envelope,
  limits or the unsigned children exception.
- An edit contains **plain data**, not a tuple. Livewire uses the previous
  verified snapshot's metadata or a declared property type as context. Oxwire
  uses the declared Rust codec and, for an explicitly dynamic value, the
  already hydrated variant at that path. Never inspect a submitted `s`,
  `class`, model key or upload handle to choose a decoder. New untyped
  children become plain values. New typed children use the schema, including
  when Livewire would have had no prior child metadata. Keep array-shaped
  synthesis from treating a scalar replacement as an array, so it reaches
  normal assignment checks. Bad typed values are rejected at the edit boundary.
- Check locks against each live path before its updating hook, including
  ancestors covering locked descendants. Whole replacements do not evade those checks. Use
  existing keyed-identity rules for protected entries, and stage a single
  protected merge before committing it. A compatibility label never confers
  permission. Keep the existing depth and size bounds when decoding nested
  values or synthesizing missing containers.

### What matches on the wire

The raw tuple is in `wire:snapshot` and the returned snapshot string. Although
stock `extractData` discards the metadata, JS hooks and DOM or network readers
can see it. Use the same recursive tuple keys, class/type spellings, metadata
order (`s` last), payload order, JSON array-versus-object shape, and PHP scalar
JSON spelling in the compatibility projection. Declare an optional static type attribute such as
`#[wire(php_class = "App\\Enums\\Status")]` when matching a PHP class name.
Application-defined types default to the Rust type name. Builtin equivalents
use their pinned Livewire labels. Never copy a label or loader name from input.
Golden-test exact UTF-8 bytes of each encoded value before the outer HTML/JSON
escaping, including slash and Unicode escaping, integral/exponent floats and
negative zero. Also test the decoded `$wire` value and ensuing JS commit.
Nested wrapping remains mandatory even for a list `[1,null]` or a list whose
second value looks like tuple metadata.

The whole snapshot is **not** PHP-byte compatible. The memo layout, instance
IDs, MAC, signing keys and defined upload metadata remain Oxwire's. PHP
snapshots are not imported. Internal Rust types, memory identity, lock
implementation, stores and query batching are not wire artifacts. If an
internal choice changes HTML, hooks, errors or `$wire` on a round trip, it is
observable and needs a parity case or an explicit difference. This note
refines decisions [0004](0004-transport-encoding.md) and
[0009](0009-full-parity-idiomatic-rust.md) without changing [0005](0005-byte-exact-snapshot-mac.md).
The spec's “no class names” invariant should become “no class-selected hydration”
when this is implemented.

## Native PHP evidence

Captured in the conformance app with PHP 8.5.12, Laravel 13.39.0 and
[Livewire 4.4.11](https://github.com/livewire/livewire/tree/v4.4.11) at
`53f6c77b796cd7eb310300875afa877cfdf86bf5` from `conformance/php/composer.lock`.
No HTTP server, database or Docker was needed. A temporary PHP CLI script
bootstrapped `conformance/php/bootstrap/app.php` via the console kernel, created
a `ProbeComponent` and its `ComponentContext`, registered the builtin feature
synths on `HandleSynths`, and printed
`json_encode($s->dehydrate($value, $ctx, $path), JSON_THROW_ON_ERROR)`.
It used a separate synth registry to simulate `legacy_model_binding`, so the
runtime-type lookup cache did not leak between modes. The sample Eloquent
rows used `setRawAttributes` and `exists = true`, not seed data. The labels at
left are not JSON. These are native observations, not committed CI fixtures.

~~~text
enum ["published",{"class":"ProbeStatus","s":"enm"}]
int-enum [2,{"class":"ProbePriority","s":"enm"}]
date-native ["2026-07-12T10:20:30+02:00",{"type":"native","s":"cbn"}]
date-nativeImmutable ["2026-07-12T10:20:30+02:00",{"type":"nativeImmutable","s":"cbn"}]
date-carbon ["2026-07-12T10:20:30+02:00",{"type":"carbon","s":"cbn"}]
date-carbonImmutable ["2026-07-12T10:20:30+02:00",{"type":"carbonImmutable","s":"cbn"}]
date-illuminate ["2026-07-12T10:20:30+02:00",{"type":"illuminate","s":"cbn"}]
collection [{"2":"rust","status":["published",{"class":"ProbeStatus","s":"enm"}]},{"class":"Illuminate\\Support\\Collection","s":"clctn"}]
collection-empty [[],{"class":"Illuminate\\Support\\Collection","s":"clctn"}]
stringable ["caf\u00e9\/path",{"s":"str"}]
std [{"a":[[1,null],{"s":"arr"}],"status":["published",{"class":"ProbeStatus","s":"enm"}]},{"s":"std"}]
std-empty [[],{"s":"std"}]
std-numeric [["zero"],{"s":"std"}]
array [[1,null],{"s":"arr"}]
array-mixed [{"1":"one","01":"leading","0":"zero"},{"s":"arr"}]
array-empty [[],{"s":"arr"}]
int 42
float 3.25
float-integral 2
float-exp 1.0e-7
float-negative-zero 0
enum-null null
wireable [{"name":"Jane","flags":[[true],{"s":"arr"}]},{"class":"ProbeWireable","s":"wrbl"}]
form [{"title":"Hello","tags":[["rust"],{"s":"arr"}]},{"class":"ProbeForm","s":"form"}]
model [null,{"class":"ProbePost","key":12,"s":"mdl"}]
model-empty [null,{"class":"ProbePost","s":"mdl"}]
models [null,{"keys":[12,3,12],"class":"Illuminate\\Database\\Eloquent\\Collection","modelClass":"ProbePost","s":"elcln"}]
models-empty [null,{"keys":[],"class":"Illuminate\\Database\\Eloquent\\Collection","modelClass":null,"s":"elcln"}]
model-morph [null,{"class":"probe-post","key":12,"s":"mdl"}]
models-morph [null,{"keys":[12,3,12],"class":"Illuminate\\Database\\Eloquent\\Collection","modelClass":"probe-post","s":"elcln"}]
legacy-post [{"title":"Hello"},{"key":12,"class":"ProbePost","connection":null,"s":"elmdl"}]
legacy-posts [[[{"title":"Hello"},{"key":12,"class":"ProbePost","connection":null,"s":"elmdl"}],[{"title":"Bye"},{"key":3,"class":"ProbePost","connection":null,"s":"elmdl"}],[{"title":"Hello"},{"key":12,"class":"ProbePost","connection":null,"s":"elmdl"}]],{"keys":[12,3,12],"class":"Illuminate\\Database\\Eloquent\\Collection","modelClass":"ProbePost","connection":null,"s":"elcl"}]
legacy-untouched [[],{"key":12,"class":"ProbePost","connection":null,"s":"elmdl"}]
legacy-keyless [[],{"class":"ProbePost","connection":null,"s":"elmdl"}]
file ["livewire-file:7969666d:probe.txt",{"s":"fil"}]
~~~

## Mapping and semantics

| Livewire synth | Rust surface | Decode and edit |
| --- | --- | --- |
| `EnumSynth` / `enm` | `#[derive(oxwire::BackedEnum)]` on a fieldless enum, explicit unique string or i64 values, one backing kind and a static PHP class label | Hydrate by backing value, not variant name. Both PHP synth routes use weak `BackedEnum::from` semantics. Normalize incoming string/int (and weak PHP numeric/bool conversions to the declared backing kind), then require an actual case. Unknown backing values fail, not null. PHP maps null and the empty string to null even if the enum defines an empty backing value. The Rust derive rejects an empty-string backing at compile time. Signed tuples accept emitted values only. No child paths. |
| `CarbonSynth` / `cbn` | `Date` over `jiff`, with a static named flavor or explicit five-variant `DateKind` if the field is truly dynamic | Emit DateTime ATOM, including `+00:00`, with whole seconds and signed offset. The probe input included microseconds and an IANA zone. Neither survives this wire format, so hydrate the snapshot with the represented fixed offset, not the original zone or the server zone. Clear null/empty on edits. Accept ISO 8601/ATOM with offset or Z, date-only (YYYY-MM-DD), local datetime (YYYY-MM-DDTHH:mm[:ss]), and time-only for a time-typed field. Interpret local values in the app timezone. Reject relative phrases, PHP overflow normalization and other constructor syntax with a validation-style error. Builtin variants match the five exact tags. PHP subclasses without an exact `type` emit false and cannot rehydrate as that class. No reflective subclass loading. No child paths. |
| `ArraySynth` / `arr` | `PhpArray<T>` as insertion-ordered `ArrayKey::Int(i64) / String` entries, plus an opt-in closed dynamic value type for heterogeneous arrays. `Vec<T>` stays dense and string maps stay maps. | Recurse through children. Emit a list iff keys are exactly `0..len` **in insertion order**, including the empty list. Otherwise emit an object with stringified keys. Use PHP canonical signed decimal key conversion within i64 (e.g. `1` → int, `01` and `+1` stay strings), not a lossy index cast. Mixed, negative and sparse keys survive. |
| `CollectionSynth` / `clctn` | `Collection<T>` over `PhpArray<T>`, default class `Illuminate\Support\Collection`, optional static class alias | Same array and child rules, not `Vec<T>` renumbering. Whole plain array/object is rebuilt with the same collection type. Deep set/unset mutates its entries. A replacement scalar bypasses the array-shaped synth in PHP, then must pass the parent type check. Strictly typed Rust fields reject it. |
| `StringableSynth` / `str` | `WireString` newtype over `String` with display, string access and explicit conversions | Construct like `str($value)` for accepted plain scalars using PHP string casts, including null/false → empty string, true → `"1"`. Arrays/objects fail. This synth has no declared-type fallback when the previous snapshot value was null. The typed Rust wrapper can reconstruct from its declared type in that case, an explicit Rust extension. No child paths. |
| `StdClassSynth` / `std` | `StdObject<V>` as an ordered map, commonly with the closed dynamic value type | Keep the object type on the server, but serialize the cast-to-array payload. Empty and contiguous numeric property names can therefore appear as a JS list (probe above). Recurse through fields, allow field set and deep writes into children. The synth has no unset method for an immediate object member. Match that error, while permitting removal inside an array member. |
| `IntSynth` / `int`, `FloatSynth` / `float` | Rust integers and floats, with `Option<T>` for nullable state. See scalar policy below. | **No tuple** for numbers. These synths only supply declared-type edit conversion. Bool/string/null stay primitive too. |
| `WireableSynth` / `wrbl` | Opt-in `Synth` trait (or derive for field-preserving types), with a static key/label, typed associated `Repr`, and fallible conversion in both directions. `wrbl` uses an array-shaped representation. | Analogous to `toLivewire`/`fromLivewire`. Encode and restore recursive child values using `Repr`, then validate the domain value. Permit deep edits only on declared projections. Use setters for fields that correspond to PHP object's properties; projected-only or computed fields are not automatically writable. The Wireable-compatible codec has no immediate-member unset; a separately declared custom synth may supply one. Unknown classes, malformed reprs and impossible domain values fail before committing an edit. |
| `FormObjectSynth` / `form` | Typed form struct with existing validation metadata, a proposed `#[oxwire::form]` marker, a static PHP class label, and `Default` | Serialize public form data recursively. Bind form attributes to the prefixed field path. For a fresh restore, establish form context, populate fields, then run form boot. A consolidated update on a top-level existing form expands in field order before update hooks, not a reconstruction that drops attributes. Unsubmitted fields remain unchanged. Preserve validation prefixes and registration on reuse. A form does not implement immediate-member unset through this synth. Typed nonnullable PHP form properties unset via a null **set** are dealt with by the scalar policy below, not by accepting arbitrary removal. |
| Modern model synths / `mdl`, `elcln` | `Model<T>`, `Models<T>`, `WireModel`, explicit keyless model state and static class/morph aliases | Identity-only, both project to null, automatically protected from writes, nested traversal and calls. See model policy below. |
| Legacy model synths / `elmdl`, `elcl` | Opt-in `LegacyModel<T, Policy>` and `LegacyModels<T, Policy>` | Rule-filtered attributes and relations, not a generic JSON blob edit. See model policy below. |
| `FileUploadSynth` / `fil` | Existing `TemporaryUpload`, outside WP2 | Capture included for completeness. PHP recognizes signed temporary file tokens. Oxwire keeps its own authenticated handle and upload lifecycle. A generic synth must not create handles or change that policy. |

The custom registration unit is a Rust type bound to a codec at the field or
at a declared sum type, not a global map from a payload key to arbitrary code.
Reserve builtin keys, detect duplicate custom descriptors at registration, and
validate the key of a custom tuple after choosing the codec. A custom type can
define a different static synth key and approved repr via the same interface.
For native dynamic state, provide an explicit closed sum of scalar,
array/object and registered application variants. Do not silently interpret a
user-authored JSON array as a custom value.

### Scalars, null and paths

`IntSynth::hydrateFromType` and `FloatSynth::hydrateFromType` return null for
exactly null and the empty string. Otherwise each returns its cast result if
loosely equal, or returns the input unchanged. PHP then does **weak property
assignment**. The probe ran both steps and observed `  +2e1 ` → 20, `2.5`
and 2.5 → 2 for int and 2.5 for float, true → 1, `oops` → 419 in production
and `1e100` rejected for int but accepted for float. It even observed
`9223372036854775808` → PHP_INT_MAX through the synth's loose comparison.
Implement those two semantic steps for representable Livewire-mode inputs,
not “parse Rust integer text”. Golden-test decimal/exponent grammar, PHP
ASCII whitespace, signed zero, numeric string boundaries, and conversion
for weak enum backings. For the probe's int-backed enum, 2.5 and
`2e0` both selected the case with backing 2, true did not match a case,
and empty/null produced null. Then enforce Rust bounds and the existing JS safe
integer check; do not make wrapped/truncated unsigned out-of-range values
or lossy wide PHP numbers visible. Existing `#[wire(as_string)]` keeps its
explicit string wire representation. Nonfinite numeric output is an error,
never silently a JSON null. Untyped numbers stored in a PHP array do not get
declared-property coercion simply because their old value was numeric.

For PHP top-level fields, a decoded null in a snapshot is skipped for *any*
typed property, including nullable ones with non-null defaults. On edits,
null assigned to a nullable field stays null, but empty numeric inputs or
null can unset a required PHP scalar. Form restore skips null for a typed
*uninitialized* member, not every typed member. Keep Rust `Option::None`
on verified restore. Use `Option<T>` where clearing is part of the component's
contract. Required Rust scalars reject null or empty input that clears the field, with
a production 500. No compatibility slot. In PHP the assignment TypeError
is caught and the required property is unset. A native production probe
returned 500 if the render hook then read it (in the probe,
`PropertyNotFoundException`), but 200 if render did not read it. Oxwire
rejects even that unread case, a deliberate difference. Keep both cases in
the conformance oracle so the error timing is not mistaken for universal PHP
behavior. Keep the edit,
restore and URL conversion rules separate. For example, a nullable URL enum
can use `tryFrom`, while an invalid case in a normal update is not a clear.

`__rm__` is a path operation on a **nested update entry**, before any child
conversion at that leaf. PHP's plain top-level string stores it literally,
and a top-level enum expects a valid backing case. Treat it as literal also
in server-side `fill` and when it is simply an ordinary string inside a new
plain value, not a separate removal entry. Call unset on the selected parent
codec, not on the leaf's scalar type. Do not compact a `PhpArray` or
`Collection`. Starting with two rows, the probe changed `rows.0.name` to
`Z`, removed `rows.0` and got a keyed object with only `"1"`, then wrote
`rows.4.name` and got another entry under `"4"`. PHP creates missing array
ancestors. Do the same where the declared child shape admits it, not
through a scalar or a protected child. Preserve existing dense `Vec` limits
and compaction as a Rust-native choice. Explicitly document that a `Vec` is
not the sparse PHP array type.

Use Livewire's dot segments at the HTTP boundary. The bundled JS recognizes
bracket syntax in local `dataGet`/`dataSet`, but the PHP server splits on
dots. The probe rejected a raw `rows[1].name` update. Keep that distinction:
normalize supported local/helper notation to dot paths before sending if
needed, never treat a malformed raw path as an alternate route through the
lock check. For array-shaped consolidations, use the incoming keys and order,
and restore corresponding children before applying the normal setter. Expand
only the supported form updates and preserve `updating` per successful path,
then all `updated` callbacks in order after the batch as in the spec.

### Models and legacy binding

- **Modern single.** Emit `[null,{class,key?,s}]`. `key` is the primary
  key, not the route key. A persisted `Model<T>` cannot lose its typed key.
  A keyless new/deleted PHP model needs an explicit Rust unsaved variant
  carrying application-supplied defaults or a constructor. That variant
  emits the model tuple without `key`, unlike `Option<Model<T>>::None`
  which emits plain null. Validate alias and key shape against the declared
  model before lookup. Never accept model metadata in updates.
- **Modern collection.** Emit `[null,{keys,class,modelClass,s}]` with
  homogeneous model type, keys in input order and duplicates preserved.
  `modelClass` is null for the empty collection. Batch distinct keys and
  rebuild in original order, dropping missing rows rather than aborting
  the whole collection. Resolve modern models eagerly during Oxwire hydration,
  before application hooks or synchronous render. Keep `get()` synchronous
  over preloaded rows and return 404 for a missing single row. Retain the
  request identity map and reuse compatible route-bound rows where available.
  This is a timing difference on PHP 8.4+ (including the conformance runtime):
  Livewire calls `firstOrFail` *inside* the lazy-proxy initializer. A native
  probe returned an uninitialized proxy from hydrate and raised
  `ModelNotFoundException` only on access. Untouched lazy collections forward
  their old keys, while Oxwire removes missing keys during preload. PHP below
  8.4 executes the initializer immediately. No lazy Rust accessor is required.
- **Legacy single and collection.** Emit the actual filtered payload and
  the metadata in the order shown, including optional connection and
  relation paths. PHP writes `connection` when it differs from the
  class default, including null if that is the difference. Legacy single
  uses the morph alias, legacy collection uses the actual model class.
  Relations are registered loaders, never arbitrary method names read
  off the wire. Restore the selected model/collection and declared loaded
  relations, reuse child instances already loaded through the parent,
  then overlay signed editable attributes. Model/class keys are identity
  only, a legacy collection keeps element positions and the rule-filtered
  child tuples, and no rules means `[]`, not `{}`. In PHP a single legacy
  loader uses `first()`, unlike modern `firstOrFail()`. Exercise deleted
  rows with and without a populated overlay before choosing a Rust error.
- Keep the explicit wrapper opt-in, not an app-wide switch that unlocks
  modern models. Compile the rule tree once per component request from
  `LegacyPolicy`, support numeric wildcard segments like `posts.*.title`,
  and share that tree between projection, edit permission and validation.
  Include declared missing editable attributes as null when PHP does.
  Match known enum casts clearing on empty input, preserve raw numeric
  input for validation where PHP would cast it lossily, and make the
  model/relationship projection explicit for custom casts. Neither edits
  nor hydration save a database row. Allow-list connection aliases and
  loaders in server metadata. Reject unsupported casts/relations with a
  configuration error rather than dump an entire model. Declared relations,
  casts and an explicit connection are supported. Implicit or undeclared ORM
  behavior is a documented difference. No browser
  writes to identities, unchecked relations or attributes lacking rules.

## Computed and session storage

The persistence boundary must preserve the types behind the browser projection.
Do not cache only the result of `Wire::read` or reconstitute a model from its
projected null. Give each persisted method/field a generated typed encode,
decode and view-projection descriptor. Reuse the codec structure but not the
browser payload as the storage format. For example, a date can retain its
zone/precision in typed storage, while snapshot hydration only has the ATOM
string. A modern model uses typed identity and explicit re-resolution for
session restore, not its editable browser projection. A computed result can
use a typed, storage-only serializable representation where a PHP cache would
retain a value copy, rather than automatically turning it into a live row
lookup. Unsupported persisted types need an explicit storage codec.

Use an Oxwire-owned, versioned storage envelope with an expected, stable type
identifier and bounded decoding. Include the current persistence format in
the release token and reject obsolete storage versions. Reject colliding
storage key declarations at compile time where knowable, otherwise at
registration. For dynamic session keys, register the key template and
check collisions as concrete keys are resolved. Reuse by instances of the
same declaration is intentional and is not a collision. Authenticate rich
persisted values with a
separate HKDF/HMAC purpose, bound to store kind, logical key and version.
If a cached value is stale, incompatible, invalid or fails authentication,
forget it and recompute on demand. A stale session field is forgotten and
keeps its pre-restore value. Distinguish invalid stored data from infrastructure
errors. No PHP class deserialization or cross-runtime storage compatibility.
Livewire's `PersistedValueCodec` signs synthesized values for JSON sessions
when synthesis is needed. The pinned **computed** `BaseComputed` instead uses
Laravel Cache's native serialization, and recomputes when a cached value
contains a `__PHP_Incomplete_Class`. It does not use `PersistedValueCodec`.
Cache repair on a bad entry is an Oxwire storage choice, not a feature of that
PHP fallback.

### Computed

- `#[computed]` is lazy and request-local. Cache a **non-null** result once
  per component request, not across state changes or requests. PHP's `??=`
  (and the legacy lookup's `isset`) re-evaluates null on each read. Do not
  conflate false, zero or an empty array with null.
- `#[computed(persist, seconds = 3600)]` uses
  `lw_computed.{instanceId}.{camelProperty}`. `#[computed(cache)]` uses
  `lw_computed.{componentName}.{camelProperty}`, shared across instances
  and users. An explicit truthy key wins verbatim for either mode (empty
  string and "0" are false in PHP). If both flags are accepted, persist
  wins as in PHP. TTL defaults to 3600 seconds from a miss/write, not a
  sliding window. Expiry is a miss. Zero or negative TTL means no retained
  entry, not forever; keep the Rust API nonnegative and accept zero.
  Cache a non-user-specific value under shared keys unless the application
  deliberately scopes a custom key. PHP permits different computed
  declarations to alias a key; Oxwire rejects collisions instead. A key
  is not an authorization boundary.
- Keep asynchronous prefetch before synchronous rendering. Prefetch only
  fetches persisted entries, never executes unused methods. Decode at the
  typed boundary, project for Blade when first used and stage writes for
  the async phase. Keep local invalidation and pending writes coherent
  across replay renders. `cx.forget_computed` drops request state,
  prefetched hit or miss and pending write, and forgets the backend key.
  The next read recomputes. Tag support is tracked in the separate defects
  work; for an untaggable store use the untagged fallback. Do not claim
  tagged invalidation matches merely because the macro accepts `tags`.
- Legacy `getXxxProperty()` becomes an explicitly enrolled
  `#[computed(legacy, name = "xxx")]` Rust accessor. Support a
  `get_xxx_property` name inference only inside this opt-in if useful.
  Keep request-only read/unset behavior. Resolve camel-case aliases to
  the declared accessor and give a normal computed attribute priority
  over a legacy registration of the same name. Do not discover methods
  by reflection or expose accessors as actions. A PHP public legacy
  method's accidental action surface is not a Rust compatibility goal.

### Session

`#[session]` reads when the mount attribute runs, after construction and
prop priming, before the user mount hook. It does not restore again on
updates. It writes the resulting typed value at each real dehydrate,
including mount, not at each individual property mutation. Explicit null
counts as a present entry. Absent or incompatible values leave the mount
value intact. A session storage error is handled at the store boundary,
not disguised as absent component state.

The logical default is `lw` followed by unsigned decimal CRC32 of
`componentName + propertyPath` without a delimiter. The probe returned
`lw2271286191` for `probe` and `optionalInt`. `key = "sort.{account.id}"`
uses dot-path interpolation, once on restore and again on dehydrate, so a
changed account writes a different slot. Multiple substitutions proceed
left to right. The probe resolved `sort.{account.id}.{user}` to
`sort.12.Jane`. PHP stringifies scalar leaves (null and false become empty,
true becomes "1"). Resolve only declared readable values in Rust, allow
explicit safe Stringable-to-string conversion, and report unknown or invalid
placeholder paths instead of walking private state or accepting arbitrary
containers. An empty or "0" custom key selects the default. Keep the existing
`_oxwire_session.k<base64url>` storage namespace to treat the finished logical
key as one segment. PHP's internal dot storage traversal is not a migration
contract. No read-before-write lock is implied.

## URL-bound properties

`#[url(as = "q", history, keep, except = ... , nullable = ...)]` binds a
public path, including a declared form field. Emit exactly on mount
(including deferred mounts and children mounted during updates):

~~~json
{"url":{"search":{"as":"q","use":"push","alwaysShow":true,"except":null}}}
~~~

Without an explicit alias, emit `as:null` and use the field name. A form
field defaults its alias to the member name but uses the prefixed path as
the effect key. `history` defaults to false (`replace`). Push mode compares
the canonical value after successful commits and uses popstate to restore
the corresponding value. Replace mode tracks the reactive value. `keep`
defaults to false and becomes `alwaysShow`. Unless kept, the client can
omit a value that returns to the initially absent seed or matches `except`
under its JSON equality rules. Preserve `except` as typed JSON (false, null,
0 and "0" are distinct) and let the existing JS choose the initial seed
and do history writes. `nullable` is not in the effect.

On mount, read the current request query. For a component mounting during
a Livewire update, read the originating page's Referer query, not the
update endpoint's query. Do not reread on regular hydrate. Keep absent
distinct from a present empty value. Normal Laravel request middleware
presents a normalized empty as null, so null becomes `None` for nullable
fields or an empty string otherwise. In the actual Referer branch
`parse_str` produced `""` for both `?q` and `?q=`, not null. Leave that
string to assignment semantics there. Infer nullability from `Option`
unless explicitly overridden. In particular with `nullable = false`,
a PHP nullable string can receive `""`, not null; do not indiscriminately
feed URL inputs to the numeric edit synth.

Parse repeated scalars last-wins, and match PHP bracket/mixed key handling
including append at the next numeric key, sparse keys without null padding
and scalar/container conflicts. The probe resolved
`?q%5B2%5D=rust&q%5B%5D=go&q%5Btag%5D=php` to
`{"2":"rust","3":"go","tag":"php"}`. Match the query path lookup and
normalization of the corresponding request source. Associative JSON query
values and bracket arrays merge recursively by key into existing arrays,
without appending duplicates or replacing unspecified defaults. JSON
decode uses big integers as strings; a decoded null or nonfinite number
falls back to the original input. For JSON-shaped string input, preserve
the literal if the declared type prefers a string or the PHP untyped
default is a string. Ignore invalid typed assignments covered by PHP's
`TypeError` fallback. For enum URLs, PHP uses `tryFrom` when nullable
(unknown case becomes null), otherwise `from` (invalid case fails).
Use generated URL assignment with browser path policy, never trusted
snapshot/storage decode or a lock bypass.

For the legacy `queryString()`/property API, use explicit feature
contributions at mount. Merge trait-equivalent contributors in registration
order, then the component's method (or its static registration) wins for
duplicate keys. Legacy defaults differ: alias defaults to the registered
path, history defaults to push, and `alwaysShow` takes precedence over
`keep`. Model runtime registrations as attribute entries, not a parallel
URL writer. In PHP both declared `Session` and `Url` run from the same
`SupportAttributes::mount` loop in reflected declaration order. There is
no independent `SupportSession` mount hook that always wins. The native
probe confirmed `#[Session] #[Url]` ends at the query value and
`#[Url] #[Session]` ends at the session value when both are present. An
absent source does not overwrite the earlier value. The earlier
`SupportQueryString` hook appends legacy URL bindings to the reflected
attributes, so a legacy URL beat declared Session in the probe. Form
attributes are also appended before `SupportAttributes` runs. Preserve
each form field's declaration order and keep the last registered URL effect
for the same path. Pagination's own effect timing stays intact. Generated
and request-local attributes share one ordered list of property descriptors.
Method/component extensions do not select codecs from wire data.

## Property helpers

Use `Properties` for path-based helpers over typed/defaultable state and
forms. Keep app-side mutation policy: trusted Rust can change an owned
field directly, but dynamic path helpers cannot mutate a protected path.
These helpers do not simulate browser update hooks, and read projections
are plain values, not tuples. Servers that need native values should use
typed field reads and copies instead of reconstructing a model or form
from these projections.

| PHP helper | Rust contract |
| --- | --- |
| `fill` | Apply in input order. Ignore unknown top-level properties. Accept dot paths and a map or explicit server-side model projection. For a model port with casts, allow supplying typed attribute values rather than round-tripping `toArray` (PHP retries the actual model attribute on a type error). Forbid dynamic access to protected descendants; do not treat `__rm__` as deletion here. |
| `reset` | No paths means all writable fields. Use fresh `Default` values, not values set by mount, URL/session or prior snapshot. For a nested component array key absent in defaults, remove it without reindexing PHP arrays. Reset a form in place, preserving mounted form context and its rules. Delegate nested form paths to the form default: PHP form reset uses null for a missing nested default rather than removing the key. Uninitialized PHP typed values map to explicit optional/clearable state or a documented difference. A protected descendant is preserved. |
| `resetExcept` | `reset_except` excludes exact top-level field names. An empty set of fields left to reset is a no-op, not reset-all. A nested exclusion does not protect the root (PHP uses key difference). |
| `pull` | Read before resetting. `pull_one("form.title")` returns one value; `pull(&["form.title"])` returns a map with a literal dotted key. With no paths the map contains all exposed fields and reset applies to writable fields. Unknown or invalid reset paths stay errors where they cannot denote optional/missing array entries. |
| `only` | Requested plain values in request order, keyed by the exact path string, null for a missing path. Do not reinterpret a dotted key as a nested output field. |
| `except` | Top-level key subtraction from `all`, not deep deletion. |
| `all` | Insertion-ordered projection of declared exposed fields, including null values as appropriate, no computed or skipped fields and no raw model keys. Unlike PHP's mixed return objects, the Rust map is plain data; use the typed state for object/model access. |

## Laravel for Rust 0.2 gaps and boundaries

- **Cache tags** are not exposed by the framework cache store contract.
  Untagged get/put with expiry and forget are sufficient for this slice.
  Synchronous Blade cannot perform async cache reads. Oxwire can handle that
  with prefetch and deferred writes as it already does; it is not a need for
  a blocking framework cache API.
- **Session locking** is absent (see [SPEC](../SPEC.md)). Retain existing
  last-write-wins across overlapping requests. Session JSON get/put/forget
  are enough for typed envelopes and for distinguishing absent from stored
  null when read as a JSON value. No framework PHP codec is needed.
- **Restoring arbitrary ORM graphs from a list of serialized relation names**
  is not a contract provided by the currently pinned model adapter. Rust has
  typed relations and morphs. Use configured `WireModel` loaders, batch
  primary-key reads, and explicitly register relation projections and bound-row
  reuse. Check whether a general bound-row identity handoff is available
  before requesting a framework hook. Do not infer that the framework lacks
  polymorphic relations or eager loading.
- **Legacy dynamic rule trees** need wildcard and request-aware model
  validation, beyond the generic `Rules::validate` path documented in the
  spec. Oxwire's allow-list can match wildcard paths independently; validation
  itself must use a supported validator or an explicit application policy.
- **Query and date compatibility** belong to Oxwire, not new framework
  traits. The native request API exposes the URI and Referer. It does not
  impose PHP `parse_str` keys or Laravel PHP's query normalization.
  `jiff` can represent the chosen date value but its parser is not PHP's
  DateTime constructor.

## Implementation and conformance

Land this note first. Submit three implementation PRs, each with its own
conformance fixtures. Merge the codec core first, then the two consumers
in either order.

1. Typed codec dispatch, scalars and `enm`, `cbn`, `arr`, `clctn`,
   `str`, `std`. Cover the observed tuple bytes, numeric conversions and
   required clears, timezone and DST under a frozen clock/zone, invalid
   dates, deep removal, sparse inserts and unsupported replacements.
2. Custom `Synth`, forms and modern/legacy models. Cover consolidated
   form hooks and validation, identity aliases and missing-row timing on
   PHP 8.4+, including the eager Rust difference and missing collection
   member filtering.
3. Computed request null misses, cache TTL and explicit forget, session
   remount and changed dynamic key, typed storage corruption, URL mount
   precedence and popstate with nested query values, and property helpers.

Assert `extractData` and exact encoded value/effect bytes with explicit
exceptions for MAC, memo and upload state. Keep policy tests for protected
paths and caller-supplied tuple metadata separate from byte comparisons.
Close each parity row only with a passing case or an accepted documented
difference.

### Boundary review amendments

The audited edit boundary has a hard internal ceiling even with path limits
disabled. Check path depth plus incoming subtree depth before synthesizing
ancestors. Decode unsigned action arguments as the declared Rust type, with
plain JSON for dynamic PHP values at every depth. Signed snapshot restore
can use a builtin discriminator only inside the declared closed sum.
Reject narrow float overflow in every assignment path, and reject unsafe
opaque numbers based on the token that will actually be signed.

### Persistence review amendments

Session restore is not a second authority for model identity. A model-bearing
value cannot replace a different guard-approved mount value. The comparison
runs before any persisted model loader. Bind session MACs to the session ID
and authenticated originating component instance, with no cross-session
fallback. Until the framework exposes a trusted ID migration hook, untouched
entries do not survive session regeneration. Computed sharing is unchanged.

Parent-owned reactive paths never take values from a URL binding. URL JSON
is subject to the same strict grammar and limits as edit input. Invalid JSON
remains literal, even if PHP would accept the duplicate key. Reset-all keeps
protected values and resets writable named descendants, or fails explicitly
if it cannot do so without replacing a protected container.


Identity-bearing session fields are identified by their declared wire shape,
including key-only and legacy models. A remount may resolve an unloaded row
using the approved current representation, never a conflicting session
representation. Unprotected persisted values are restored even when only
iteration order changed.

### Form and legacy model review amendments

Rule visibility does not grant writes to declared legacy relation IDs. Signed
relation keys take precedence over their projections. Hydration rejects a
carrier whose visible ID contradicts the signed key.

A consolidated update of an existing form, including an optional form that is
present, assigns writable fields individually. An identical locked echo runs
no hook and a different value is rejected before that field's hook or write.
Literal removal marker strings embedded in a consolidated value are assignments,
not explicit dotted removals.

Structural validation covers the whole request before model loading or lifecycle
hooks. This includes typed completeness for unconditional replacements, path
syntax and depth, and the maximum entry count across possible form expansions.
A partial merge is checked member by member. The structural pass does not
consult locks, live membership, or the identity of a positional row.

Updates then follow Livewire 4.4.11's live, sequential path semantics. Each
write checks its own lock and protected descendants before its updating
hook. A named struct that contains a keyed descendant merges rather than
reconstructing that descendant from serde defaults. Protected echoes keep
their exact stored values and are not passed to hooks. An ordered map must also
echo its key order. Hook arguments for declared numeric leaves use Livewire's
numeric hydration before weak assignment. A plain array slot has no
typed numeric property, so its hook receives the submitted scalar even
when assignment to a Rust container coerces it. Collection replacements
deliver selectors alongside writable fields and omit protected non-selector
values. A new named row keeps its approved creation selector through
both the hook and setter projections.

The setter resolves the writable input against the live path again after
the hook. Like a native whole-list assignment, an approved collection
replacement does not retain extra members appended by its own updating hook.
The pre-hook approval still refuses to omit an existing protected member.
This exception is bound to the same uniquely identified collection owner.
Native PHP assigns at the position left after the hook. Oxwire denies the
assignment if that position now names a different keyed owner, rather than
reusing the first owner's approval. When an owner cannot be established,
the setter uses the strict membership policy. The setter preserves
protected fields of matching rows and can also fail if the hook makes the
path unwritable. Updated callbacks run in input order after all
writes finish.

A denial during approval reaches neither its own updating hook nor the state.
A later denial can follow earlier writes and updating hooks. A setter failure
can also follow its own hook. Neither failure returns a snapshot or runs the
deferred updated callbacks. The PHP recorder covers both replacement after a
hook appends a row and setter failure after a hook invalidates the target.
