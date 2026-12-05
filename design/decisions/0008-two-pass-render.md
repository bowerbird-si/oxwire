# 8. A two-pass render for async child mounts

Date: 2026-12-05

Status: superseded by the 6 December amendment of [decision 0011](0011-laravel-stack-order.md), which mounts components inline in native execution order.

## Context

oxblade renders synchronously by design: no I/O while rendering. A child component's `mount` may hit the
database, so it can't run inside the parent's render. oxblade's `component_prefix` with
`PrefixComponentRender::Direct` and `Output::raw` already lets a handler see the evaluated props, the attribute
bag and the rendered slots, and write raw output.

## Decision

[Decision 0011](0011-laravel-stack-order.md) supersedes the final placeholder splice for recorded and full-page initial renders. Discovery, updates, and the unrecorded release fallback still use the splice described here.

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

Default keys come from `DirectiveContext::site().key()` and identify the
opener by template revision and position, not rendered content. As in
[Livewire 4.4.11](https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportScriptsAndAssets/SupportScriptsAndAssets.php),
the template key is the same across component instances. The signed
component memo tracks which scripts that instance has seen. Asset keys
remain shared for page-level deduplication. Explicit keys still use their
own prefixed digest.

See [decision 0011](0011-laravel-stack-order.md) for shared stacks and once keys on initial pages. Use `@assets` for head markup on updates.
