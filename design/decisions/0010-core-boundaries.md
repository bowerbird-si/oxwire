# 10. Core transport and write boundaries

Date: 2026-12-05

## Context

The core authenticates snapshots and updates typed state without an application
or a renderer. This requires precise rules for numbers, object fields, and
rendered HTML.

## Decision

- Use JavaScript's safe integer range, from −(2⁵³ − 1) to 2⁵³ − 1, for integer
  tokens. Use decimal strings for wider integers. The values ±2⁵³ themselves
  are representable but cannot safely participate in adjacent integer changes.
- Reject duplicate decoded JSON keys. Reject serde_json's reserved internal
  number marker as an object key, so passing the value to a typed serde decoder
  cannot change its shape.
- Reject protected changes before decoding the protected value, and stage all
  edits for a single path write before committing any. A protected field may be
  omitted or echoed unchanged during a parent struct merge. Keyed list
  replacements preserve all existing protected elements and match exact scalar
  identities. Newly supplied entries cannot set protected fields.
- Splice the root without rewriting the surrounding HTML. Require explicit
  closing tags for non-void HTML elements. The scanner preserves comments,
  quoted attributes, raw-text elements, and foreign self-closing tags. It is
  not a browser tree builder or an HTML sanitizer.

## Consequences

The application adapter still owns CSRF, rate limiting, release or session
checks, model lookups, and upload validation. Keep rendered templates balanced.
Future support for implicit HTML end tags must preserve the HTML bytes and
should be backed by differential browser cases.
