# 9. Full Livewire 4 parity in v0.1, as idiomatic Rust

Date: 2026-12-05

## Release scope amendment (2026-12-08)

For 0.1.0, full parity remains a design goal, not a release claim. The first
release is alpha and ships the documented subset in the [parity ledger](../parity.md).
Each partial group must state its remaining gap in the
[migration guide](../../docs/migrating-from-livewire.md#partial-support-in-01).
The original decision is kept below as the compatibility target.

## Context

Earlier drafts of the design split Livewire's features between v0.1 and later releases. A partial
implementation is not a drop-in replacement: an app that uses one missing feature can't move. A line-by-line
port of Livewire's PHP would carry PHP's dynamic habits (every public method callable, magic method names,
reflection) into Rust, where they are neither natural nor safe.

## Decision

v0.1 is a 100% drop-in replacement for Livewire 4, written as idiomatic Rust. Every Livewire 4 feature is in
v0.1, and everything a user or the browser can observe behaves as in Livewire 4.4.11. "Drop-in" means: the pinned
JavaScript sees the same protocol, the page renders the same HTML, every `wire:` attribute, `$wire` call,
JavaScript hook and event behaves the same, every server feature has a Rust equivalent with the same semantics,
and error and status behaviour matches under production error handling.

The server-side spelling differs: Rust types, attributes and a context parameter instead of PHP classes, magic
method names and the container. Each parity row in `design/parity.md` is proven by differential cases against the
pinned Livewire app. The matrix has no "not applicable" rows. Livewire 5 is the only thing out of scope.

## Consequences

- v0.1 takes longer than a core-only release, and its scope is the whole matrix.
- Each row carries the upstream observable result, an Oxwire security assertion checked on the server, and any
  divergence the maintainers accepted, so hardening can't pass as a parity failure, or the reverse.
- Oxwire adds safety Livewire can't (typed state, compile-time action tables, nested locked fields) without
  changing what the browser sees.
