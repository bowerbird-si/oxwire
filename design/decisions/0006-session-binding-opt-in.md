# 6. Session binding is opt-in and off by default

Date: 2026-12-05

## Context

Livewire's snapshots are bound to nothing but the key. Binding a snapshot to the session would stop replay
across sessions, but any default binding creates an observable difference from Livewire: a 419 "page expired"
after logout, even on a public page. Oxwire's v0.1 promise is that everything a user or the browser can observe
behaves as in Livewire 4.4.11 ([decision 9](0009-full-parity-idiomatic-rust.md)). Hardening may only reject
input Livewire would also treat as forged, stale or malformed.

## Decision

`oxwire.bind` defaults to `"off"`. Two modes are opt-in:

- `"session"` adds `memo.bind`, an HMAC of a per-session secret. The secret survives `regenerate()`, so logging
  in on the page keeps working, and is dropped by `invalidate()`, which logout calls.
  On first mount, derive the secret from the established session ID and its CSRF token under a separate
  HKDF purpose, then persist it in the session's normal save. Parallel first mounts that read the same
  session values derive the same secret. A new CSRF token makes an empty session under an old ID
  derive a different secret after server-side invalidation.
- `"strict"` also binds the user and the configured tenant, compared after the framework resolves
  authentication and tenancy and before any component hook. Strict mode also signs the page's resolved update
  path and compares it with the POST path for every component in the bundle before original-route replay.
  This prevents page authorization in one tenant from being used on an update route for another.

The security docs recommend `"session"`.

## Consequences

- With the default, Oxwire behaves as Livewire: a snapshot stays valid across sessions and after logout.
- Apps that want binding turn it on and accept the one observable difference.
- No mode stops replay of an older snapshot from the same session. The rule stays: authorize the current
  principal in every action and make one-shot side effects idempotent.
- Both modes are tested for login, logout, session and tenant switches, and two pages mounting at once.
- Strict mode requires the application's Laravel user type until the framework exposes a type-erased
  principal through its public facade ([laravel/rust-framework#920](https://github.com/laravel/rust-framework/issues/920)).
