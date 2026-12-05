# 4. A transport encoding instead of plain JSON

Date: 2026-12-05

## Context

Livewire encodes non-primitive values as `[value, {"s": synthKey, …meta}]` tuples. The client unwraps them with
`extractData`, but its tuple test is loose: any two-element array whose second element is an object with an own
`s` key is taken for a tuple, and a two-element array ending in `null` throws (`Object.keys(null)`), both when a
component is constructed and when a response is merged (`js/utils.js:402-424`, `js/component.js:29-39`).

So plain JSON state is not safe. A user's `vec![x, None]` would break the page, and `[x, {"s": …}]` would lose
data. Copying PHP's tuples with class names is not acceptable either: reading types from the wire is the root of
CVE-2025-54068.

## Decision

The server writes every array and every object below the top level of `data` as `[value, {"s":"arr"}]`. The meta
is a constant; it never carries a type or class, and Oxwire never reads it to choose a decoder. The verified
snapshot is decoded against the Rust struct, which expects the wrapping at every container. Leaves are plain JSON.
Integers outside ±(2⁵³ − 1) are a dehydrate error unless the field is `#[wire(as_string)]`.

Two field kinds follow PHP's client-visible semantics: a model is `[null, {"s":"mdl","key":…}]` (the key is the
one meta value Oxwire reads, from the verified snapshot only, as that field's key type), and an upload is an
opaque handle string.

## Consequences

- Any user data round-trips through the client, whatever its shape. The tests prove it with tuple-shaped data at
  several depths.
- `$wire` sees the same values as in Livewire, including `null` for models.
- Snapshots are a little larger than plain JSON.
- The differential suite compares snapshots after unwrapping, with model and upload meta on the list of intended
  differences.
