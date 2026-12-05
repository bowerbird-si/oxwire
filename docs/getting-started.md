# Getting started

Use the Oxwire core to sign component state, verify incoming snapshots, and apply typed browser updates without a framework.

Add the crate:

```toml
[dependencies]
oxwire = { git = "https://github.com/bowerbird-si/oxwire" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

Then follow the quick start in the [README](https://github.com/bowerbird-si/oxwire#quick-start).

The protocol core does not register Laravel routes or serve a browser bundle. Use
`UpdateRequest::parse` with `Limits` before verifying any component snapshot.
`SnapshotKeys` takes the decoded application key bytes and any previous keys.
Sign with the current key. Hydrate only from `VerifiedSnapshot` and only into a
type selected by the application.

## Declaring state

Derive `Serialize`, `Deserialize`, and `oxwire::Wire` on a named struct. A
field must implement `Wire` unless it is skipped or marked as an opaque leaf.

| Attribute | Effect |
| --- | --- |
| `#[locked]` | Disallows writes to the field and all its descendants. |
| `#[wire(skip)]` | Keeps the field on the server. With the standalone derive, also add `#[serde(skip)]`. The future component attribute can inject that attribute before the derives expand. |
| `#[wire(leaf)]` | Decodes a serde type as a whole value and disallows paths into it. Use this only for opaque values without nested write policy. |
| `#[wire(as_string)]` | Sends an integer or optional integer as decimal text, so wide values round-trip without JavaScript number coercion. |
| `#[wire(key = "id")]` | Declares a struct's identity for matching existing elements when replacing a list with protected fields. Apply it to the element type, using the serde field name. |

An edit to `form.city` can succeed beside a locked `form.owner`. A whole
`form` update can omit `owner` or echo its current value, but changing it
rejects the whole write. A keyed list may reorder existing entries. It may add
entries whose protected fields are initialized by Rust defaults, but it may
not drop existing protected entries. A direct browser write to a declared
identity is rejected. Unkeyed lists and maps with protected descendants refuse
whole replacements. A path through an existing map value still works.

Lists append at the next index only. The exact string `"__rm__"` requests a
removal, and `null` clears an unprotected `Option`. Numeric fields coerce
numeric text without rounding integer values. Option-wrapped numbers treat an
empty string as `None`.
