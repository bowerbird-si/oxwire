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

A field marked `skip` is recreated on each request. Keep durable data in
a server store. For authorized changes, assign a locked field in Rust.
See [security](security.md) for whole-value updates.

`Properties` provides `fill`, `reset`, `reset_except`, `pull`, `only`,
`except` and `all`. Reset uses Rust defaults rather than rerunning
`mount`. Numeric fields accept numeric text. Integer fields truncate finite
fractional inputs toward zero as Livewire's typed assignment does. Rust
bounds still apply. Integers outside JavaScript's safe range require
`#[wire(as_string)]`. Wrap a number or backed enum in `Option<T>` to let
a user clear it. Clearing a required numeric field is an error.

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

## Computed values

Add `#[computed]` to a method and read it with `{{ this.total }}` for a
method named `total`. Oxwire evaluates it on first use and reuses the result
for the request. Use `persist` for a cache tied to this component instance
or `cache` for a shared value. Do not share user-specific values through
a shared cache key. Call `cx.forget_computed("total").await` to invalidate
the entry. The cart fixture shows all three cache scopes. The framework cache
does not support tags. Leave `tags` out of `#[computed(...)]`.

## URL and session

Use `#[url(as = "q", history)]` to initialize a field from `q` and push
changes into browser history. Without `history`, the client replaces the
current history entry. `keep` retains the parameter for its initial value,
`except = "all"` omits that value, and `nullable` supports an empty query
value for an optional field. The demo uses this for its search box.

Use `#[session]` for a field that should carry across visits in the Laravel
session. `#[session(key = "direction.{group}")]` builds a key from the
`group` property. A session-backed property is still component state
and can be visible or writable in the browser. Session-backed properties
are distinct from snapshot binding.

## Models

Use `Model<T>` or `Models<T>` for models that implement `WireModel`.
The snapshot carries identity, not the record's columns as writable
properties. The client's projected value is null. Use `Model::get`
for the restored row and `Model::key` for its key. Supply a custom
`WireModel` loader for other stores.

Use a separate form for editable fields. For older apps that need direct
model field binding, the opt-in `LegacyModel<T, Policy>` wrapper takes a
`LegacyPolicy` that lists writable paths. It is not a global config switch.
