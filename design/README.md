# Design

Internal notes for maintainers: the spec, decisions, the threat model, plans. Not published on the docs
site.

- `decisions/`: one file per decision (`0001-<slug>.md`): context, decision, consequences.
- `threat-model.md`: required for security-sensitive packages before a release.

## Contents

- [`SPEC.md`](SPEC.md): what Oxwire does, its API, the Livewire 4 protocol it follows, and parity.
- [`threat-model.md`](threat-model.md): assets, trust boundaries, threats, mitigations and residual risks.
- Decisions:
  1. [Record decisions](decisions/0001-record-decisions.md)
  2. [Ship Livewire's prebuilt JavaScript unchanged](decisions/0002-livewire-js-unchanged.md)
  3. [Pin Livewire 4.4.11, and the re-pin policy](decisions/0003-pin-livewire-4-4-11.md)
  4. [A transport encoding instead of plain JSON](decisions/0004-transport-encoding.md)
  5. [MAC the exact snapshot bytes](decisions/0005-byte-exact-snapshot-mac.md)
  6. [Session binding is opt-in and off by default](decisions/0006-session-binding-opt-in.md)
  7. [Persistent middleware through route matching](decisions/0007-persistent-middleware-route-matching.md)
  8. [A two-pass render for async child mounts (superseded)](decisions/0008-two-pass-render.md)
  9. [Full Livewire 4 parity in v0.1, as idiomatic Rust](decisions/0009-full-parity-idiomatic-rust.md)
  10. [Core transport and write boundaries](decisions/0010-core-boundaries.md)
  11. [Laravel stack order across async component mounts](decisions/0011-laravel-stack-order.md)
