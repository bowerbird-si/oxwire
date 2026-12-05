# 2. Ship Livewire's prebuilt JavaScript unchanged

Date: 2026-12-05

## Context

Oxwire needs a browser client that morphs the DOM, handles `wire:` attributes and `$wire`, and talks to the
server. The options were: write a new client, fork Livewire's, compile a Rust client to WASM, or run Livewire's
own prebuilt bundle against a server that speaks its protocol.

Livewire's client never derives URLs; it reads them from the script tag. Its protocol is a stable, observable
contract across 4.x. Apps and UI kits built on Livewire depend on its exact client behaviour, including Alpine,
morphing and the 419 flow.

## Decision

Oxwire ships Livewire's prebuilt `livewire.min.js` and `livewire.csp.min.js` from the pinned tag, byte for
byte, embedded in the `oxwire` crate. It never edits, re-minifies or forks them, and there is no WASM client.
CI compares each file's SHA-384 against the tag. The licences of Livewire and the libraries it bundles are kept
in `LICENSE-livewire.md`, `NOTICE` and a served `THIRD-PARTY-NOTICES.txt`; no banner is added to the file.

## Consequences

- Everything a user or the browser sees is Livewire's own client, so "drop-in" is a server-side promise only.
- The server must match the client's contract exactly, including its quirks (the loose tuple test, the
  `children` regex, the streamed-body decoding). Those quirks shape the transport encoding and signing.
- Users need no npm, Node or build step; maintainers re-pin with one script.
- Client changes arrive only when Oxwire re-pins ([decision 3](0003-pin-livewire-4-4-11.md)).
- A client-side extra (such as validation in WASM) could come later, beside the unchanged bundle, never as a
  replacement for it.
