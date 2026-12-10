# Properties

Component fields are serialized into a browser snapshot, then restored and updated as Rust types on the next request.

Bind an editable field with `wire:model="title"` or a path such as
`wire:model="form.title"`. A nested struct must implement `Wire`.
The component macro implements it for the top-level struct.

| Attribute | Effect |
| --- | --- |
| `#[locked]` | Disallows browser writes to the field and all its descendants. |
| `#[wire(skip)]` | Keeps the field out of the snapshot. With a standalone `Wire` derive, also add `#[serde(skip)]`. The component macro adds it for you. |
| `#[wire(leaf)]` | Decodes a serde value as a whole and disallows paths into it. Use only for opaque values without nested write policy. |
| `#[wire(as_string)]` | Sends an integer or optional integer as decimal text to avoid JavaScript number coercion. |
| `#[wire(key = "id")]` | Identifies list elements when replacing a list with protected fields. Apply it to the element type and use its serde field name. |

```rust
use oxwire::prelude::*;

#[oxwire::component(template = "<div>{{ title }} ({{ this.char_count }})</div>")]
#[derive(Default, Serialize, Deserialize)]
pub struct Editor {
    pub title: String,
    #[locked]
    pub owner_id: i64,
    #[wire(as_string)]
    pub external_id: Option<i64>,
    #[wire(skip)]
    pub request_cache: Vec<String>,
}

#[oxwire::actions]
impl Editor {
    #[computed]
    pub fn char_count(&self) -> usize {
        self.title.chars().count()
    }
}
```

A field marked `skip` is recreated on each request. Keep durable data in
a server store. For authorized changes, assign a locked field in Rust.
See [security](security.md) for whole-value updates.

`Properties` provides `fill`, `reset`, `reset_except`, `pull`, `only`,
`except` and `all`. Reset uses Rust defaults rather than rerunning
`mount`. Numeric fields accept numeric text. Integer fields truncate finite
fractional inputs toward zero as Livewire's typed assignment does. Rust
bounds still apply. Integers outside JavaScript's safe range require
`#[wire(as_string)]`. Wrap a number or backed enum in `Option<T>` to let
a user clear it. Clearing a required numeric field is an error. Numeric
properties on components, forms and struct-backed Wireables hydrate the
incoming hook value. For a numeric field in a plain nested struct or
array slot, the hook receives the submitted string while assignment still
converts it to the declared Rust type.

## Update order

Oxwire checks the batch's structure and size before lifecycle hooks. Typed
values are handled one write at a time, after hydration.
It checks locks against the current state before each individual
`updating` hook, then assigns that write. A later write can be denied
after an earlier hook has run. The setter can also fail after its own
hook changes the target. For example, moving a different keyed row into
the path does not transfer approval to replace its protected collection.
This binding covers moves of the owner row, not its children. If the
hook moves children into the approved collection without changing its
owner, replacement drops any of those children omitted from the update,
as in Livewire. If Oxwire cannot establish a unique keyed owner along a
container path, it rechecks membership strictly. A hook that appends a row
there causes the replacement to fail if the write omits that row.
The `updated` hooks run only after all assignments succeed. Use
`cx.updated_value()` during an updated callback to read the same incoming
value that `updating` received, even when assignment converted it.

## PHP-compatible value types

Use ordinary Rust types for plain values. These types emit Livewire's
typed snapshots when you need the PHP value semantics:

~~~rust
#[derive(oxwire::BackedEnum)]
#[wire(php_class = "App\\Enums\\Status")]
enum Status {
    #[wire(value = "draft")]
    Draft,
    #[wire(value = "published")]
    Published,
}
~~~

Derive `BackedEnum` instead of deriving serde for this enum. Its cases must
have distinct nonempty string backings or distinct signed integer
backings. The class label is optional and defaults to the enum name.
It never controls which Rust type is loaded.

- `PhpArray<T>` and `Collection<T>` preserve sparse numeric keys, strings
  and insertion order. Removing a numeric entry does not move its
  neighbors. Use `Vec<T>` for a Rust list that renumbers entries on removal.
- `StdObject<T>` keeps stdClass semantics in Rust. An empty object
  projects as a JavaScript list, as it does in Livewire. If it contains more
  than one value type, use `PhpValue` for the fields.
- `WireString` matches Laravel's Stringable. Use `String` for plain snapshot text.
- `Date` emits ATOM with the UTC offset and whole seconds. Local date and
  datetime inputs use `oxwire.timezone`. Date inputs support ISO offset or
  Z values, dates such as `2026-07-12`, and local inputs such as
  `2026-07-12T10:20`. Use `WireTime` for a time-only field. PHP relative
  phrases and overflowing dates are not accepted.

## Forms and custom values

Mark a named form struct with `#[oxwire::form]` and derive `Default` and
serde. An optional `php_class` argument matches the PHP form label.
Consolidated browser edits are delivered as individual form property
hooks. To initialize request-local form behavior, implement `FormHooks`.
It runs once after the form is populated and before the component boot
hook, not each time a field changes.

For Wireable-style application types, implement `Synth` with a typed
array-shaped `Repr` and store the value in `SynthValue<T>`. The representation
controls which paths can be edited. `from_wire` can reject an invalid domain
value without modifying the current state. The default wire key is `wrbl`.
A custom key and class label are static metadata, never input to a loader.

## Computed values

Add `#[computed]` to a method and read it with `{{ this.total }}` for a
method named `total`. Non-null values are memoized until the end of the
request. Null is recomputed on the next read, as in Livewire. For ported
legacy accessors, mark a `get_total_property`-style method
`#[computed(legacy)]` or specify `name = "total"`. A normal computed
declaration takes priority over a legacy accessor of the same name.

Use `#[computed(persist, seconds = 3600)]` for cache entries scoped to
the mounted component ID, and `#[computed(cache)]` for a value shared
between all instances of the component. Expiry is counted from the
write, and zero seconds does not retain an entry. Use `key = "…"` to
override the logical key. Different declarations cannot use the same
key. Persisted methods need concrete serde-serializable and deserializable
return types. Don't share user-specific values through a shared cache
key. Cache tags are not supported by the framework cache. Call `cx.forget_computed("total").await` to clear both the cached
entry and the request-local value.

## URL and session

Use `#[url(as = "q", history)]` to initialize a field from `q` and push
changes into browser history. Without `history`, the client replaces the
current history entry. `keep` retains the parameter for its initial value,
`except = "all"` omits that value, and `nullable` controls how a present
empty query value is assigned. A missing parameter does not overwrite the
field. Sparse bracket keys merge without renumbering. A child mounted
during an update reads the originating Referer rather than the update URL.

Use `#[url(raw)]` on a `String` or `Option<String>` to bind literal
query text instead. Keys and values use standard form URL decoding
(including `+` as a space), with no PHP key rewriting, trimming, JSON
decoding, or scalar coercion. For duplicate exact keys, the last occurrence
among the first 1,000 pairs wins. Later pairs are ignored. If the whole raw
query exceeds `OxwireConfig::payload.max_string_bytes`, no query values are read.
Both `?q` and `?q=` give an empty string (or `Some(String::new())`);
an absent key leaves the property unchanged. `nullable` does not change
this mode. You can combine `raw` with `as` or `history`; browser effects
are unchanged.

For legacy query-string configuration, implement `QueryString` to
supply `QueryBinding` entries at mount. Component entries override feature
entries for the same path. A legacy binding defaults to push history.

Use `#[session]` to carry a typed property across visits in the Laravel
session. `#[session(key = "direction.{group}")]` builds a key from the
`group` property on restore and again on dehydrate. When a field has both
`#[session]` and `#[url]`, they run in declaration order. The last present
value wins. A legacy query binding runs after declared attributes.
Authenticated storage preserves the declared type. Stale values are
discarded, not decoded as untyped state. A session-backed property is
still component state and can be visible or writable in the browser.
Session-backed properties are distinct from snapshot binding.

## Models

Use `Model<T>` or `Models<T>` for models that implement `WireModel`.
The snapshot carries identity, not the record's columns as writable
properties. The client's projected value is null. Use `Model::get`
for the restored row and `Model::key` for its key. Supply a custom
`WireModel` loader for other stores. Models preload on hydration. Missing
single rows return 404 immediately, while collections drop missing rows
without reordering the survivors. This is intentionally eager even on
PHP versions where Livewire's proxy doesn't load until it is accessed.
`ModelState::Unsaved` uses an explicit `WireModel::new_unsaved` constructor
and emits a model tuple with no key. `Option<Model<T>>::None` remains
plain null. Set static PHP labels on `WireModel` (or use
`#[wire(php_class = "...", morph_alias = "...")]` with the derive).

Use a separate form for editable fields. For older apps that need direct
model field binding, the opt-in `LegacyModel<T, Policy>` wrapper takes a
`LegacyPolicy` that lists writable paths. `LegacyModels<T, Policy>` uses
the same policy per row and keeps collection identity server-owned.
Configure any connection or loaded relations on the policy and implement
`WireModel::load_legacy` for them. Add a `LegacyRelation` descriptor in
`RELATION_CODECS` for a declared relation's class label, row key and optional
collection label. Its identity stays separate from the editable projection.
Cast helpers do not change raw input or bypass authorization. Legacy binding is not a global switch.
