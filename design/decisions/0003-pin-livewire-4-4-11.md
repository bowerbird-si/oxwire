# 3. Pin Livewire 4.4.11, and the re-pin policy

Date: 2026-12-05

## Context

Oxwire follows Livewire's wire protocol and ships its bundle ([decision 2](0002-livewire-js-unchanged.md)), so
it must follow one exact version. Diffing 4.0.0 to 4.4.11 shows the envelope, checksum scheme, call shape,
`returnsMeta`, signed upload paths and lazy loading unchanged across 4.x. The changes were server-side hardening
and one additive response form (`{"skip": true, "id"}` in 4.3.0). 4.4.11 (commit `53f6c77`, 1 December 2026)
was the latest tag when the design was written.

## Decision

- Pin Livewire **4.4.11**: the vendored bundle and the PHP oracle's Composer lock name the same tag.
- **A new 4.x patch or minor:** bump the Composer lock and the vendored bundle together, regenerate the
  fixtures, and review the protocol surface diff and the fixture diffs. If every change is additive and the
  differential and browser suites pass, it ships as an Oxwire patch release.
- **Livewire 5:** a new Oxwire minor (breaking under the 0.x rule), after its own protocol study.
- The kit's central daily run reports a new 4.x tag. There is no per-repository schedule.

## Consequences

- Drift can happen in exactly one place: a deliberate re-pin, caught by the differential suite.
- The protocol surface fixture is a review aid only; it can't see a changed predicate behind an unchanged
  name, so the differential suite is the gate.
- Apps get Livewire fixes with an Oxwire patch release, not on their own schedule.
