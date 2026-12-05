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
output bytes. `@script`, `@assets`, stacks and response headers are finalized once, after every child has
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

Oxblade does not expose the opener's source site to block callbacks. Use
a digest of an explicit key when given, or of the rendered block otherwise.
Dynamic bodies that should run once must supply stable keys.

Native stacks are local to an Oxblade render. `@oxwirePush` and
`@oxwireStack` declare cross-render contributions and yields on the initial
page. Oxwire feeds those contributions into the Rust stack API in document
order and resolves the yields in one final Blade render.
