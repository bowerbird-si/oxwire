# 8. A two-pass render for async child mounts

Date: 2026-12-05

## Context

oxblade renders synchronously by design: no I/O while rendering. A child component's `mount` may hit the
database, so it can't run inside the parent's render. oxblade's `component_prefix` with
`PrefixComponentRender::Direct` and `Output::raw` already lets a handler see the evaluated props, the attribute
bag and the rendered slots, and write raw output.

## Decision

Oxwire renders in two passes, with oxblade's current API:

1. The `<oxwire:…>` handler mounts nothing. It records an owned `(name, props, key, slot HTML)` in a per-render
   collector and writes a placeholder comment carrying a per-request random nonce and a unique id. Children the
   parent already has get their stub directly and never reach the collector.
2. After the render, Oxwire mounts the recorded children concurrently (bounded), renders them and splices them
   in, recursing for grandchildren. Each placeholder is consumed exactly once; anything else that looks like one
   is left alone.

Only owned inputs cross an `.await`. Request-wide caps bound child count, nesting depth, concurrent mounts and
output bytes. `@script`, `@assets` and response headers are finalized once, after every child has
rendered, in document order. For normal pages the splice runs in Oxwire's middleware inside `StartSession`, so
mounts that write the session finish before it is saved.

## Consequences

- Child mounts can be async and run in parallel, which Livewire can't do.
- User content can't forge a placeholder: it doesn't know the nonce, and unknown placeholders are ignored.
- A nonce doesn't bound fan-out, so the request-wide caps are required, not optional.
- Tags inside slots are recorded before their parent; the splice handles that order.
- A synchronous fast path for children without `mount` (`PrefixComponentRender::ViewWith`) would be an additive
  oxblade change later.

## Oxblade 0.3 integration

Both tag spellings reach the same prefix handler through `tag_namespace`.
Block callbacks capture owned HTML and put nonce-scoped anchors at the
directive's position. After child splicing, the component signs its script
and asset keys and emits newly seen scripts. Page and update finalization
consume the remaining asset anchors in order, independently of the order
in which async mounts complete. Slot anchors travel at the caller's mount
tag instead of becoming part of a signed slot payload.

Until oxblade exposes the opener's source site, Oxwire uses a digest of the
rendered block or its explicit key. An explicit key is the stable choice
for dynamic blocks. Default keys will switch to `DirectiveContext::site()`,
a stable key per template revision and opener position, once available.

A child's native `@push` or `@prepend` into a layout's `@stack` is pending
oxblade shared render state. Oxblade will share stacks, prepends and
`@once` keys across renders via `RequestContext`, like Laravel's view factory.
Use `@assets` for head markup on updates.
