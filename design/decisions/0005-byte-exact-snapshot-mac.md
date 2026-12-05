# 5. MAC the exact snapshot bytes instead of a re-serialization

Date: 2026-12-05

## Context

Livewire's checksum is an HMAC over `json_encode` of the snapshot without `checksum` and `memo.children`.
Verifying it means re-serializing the parsed snapshot and trusting that the result matches what was signed. That
raises canonicalization questions: key order, duplicate keys, float formatting, `\u` escapes and map reordering
on removal. The client edits exactly one part of the string it was sent: it regex-replaces the first
`"children":{…}` with its live child map.

## Decision

- Oxwire writes every snapshot as `{"memo":{"children":{…},…},"data":{…},"checksum":"<64 hex>"}`, with the
  children object first even when empty, and child keys outside `[A-Za-z0-9_.:-]` encoded so they can't contain
  `}` or `$`.
- To verify, it checks the fixed prefix and the `,"checksum":"<64 hex>"}` suffix, cuts the suffix, replaces the
  children object (found as the client's regex finds it) with `{}`, and computes HMAC-SHA256 over those bytes
  with the snapshot key derived from `APP_KEY` by HKDF.
- Only after the MAC verifies is the rest parsed, with a parser that rejects duplicate keys. The children object
  is parsed separately and treated as untrusted. The tag is compared in constant time.

## Consequences

- No canonicalization rules to get right, and no way for two different documents to share a MAC through
  serialization differences.
- Oxwire's checksum differs from Livewire's. The client never reads it, so this is invisible to the browser; the
  differential suite lists `checksum` as an intended difference.
- Golden vectors pin the MAC input: literal versus escaped Unicode, negative zero, exponents, integer boundaries,
  nested containers, a `children` key inside `data`, keys with `}` and `$`.
