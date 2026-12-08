# 15. Morph markers and component attribute bags

Date: 2026-12-08. GIN-3088. Uses the marked render APIs from
[Oxblade #148](https://github.com/bowerbird-si/oxblade/pull/148).

## Decision

1. Mounts, updates, lazy Blade placeholders and resumes, and page components
   render through `render_view_marked_with_request_and_values`. The top-level
   `attributes` value is the unclaimed scalar tag attributes as a native
   `AttributeBag`. Ordinary includes inherit it through a lexical binding
   and can override it explicitly. Laravel's trusted HTML layer remains
   separate.
2. Inline islands forward a marked region body. Selected islands render
   through `render_region_marked_with_request_and_values`. Streaming and
   ordinary selected island effects share the same render and finalizer.
3. Register the Livewire 4.4.11 block comment pair in Oxblade, and request it
   through the request budget only when `inject_morph_markers` is on. The
   option defaults on. Structural sites never become template strings.
   Root transport attributes are inserted on a carrier before finalization.
   Slot and island fragment wrappers remain a separate Livewire protocol.
   Detached `@script` and `@assets` bodies use `Body::render_marked` and
   finalize into their own effects using the same request budget.
4. Register `attributes.wire(name)` once. The result prints the complete
   attribute and `.toString()` returns only its value. Match Livewire's first
   prefix match in tag order. Keep Oxblade's stronger entity escaping for
   whole-attribute output.
5. Register the Oxwire prefix with `preserve_slots` in both modes. A paired
   tag passes its captured default body unchanged, even when empty, and a
   self-closing tag passes no default. Blade dynamic dispatch cannot mount
   Oxwire components, matching the Laravel oracle. The Oxwire dynamic tag
   uses the same slot rules as a direct tag. Named slots are separate from that
   capture. A repeated name keeps the later body in either mode, and both
   bodies spend the shared render budget. Keep capture order, with the
   default last. Marked renders also preserve paired closing newlines.
   Use `forward_copy` when assembling a separate slot fragment. A skipped
   mount stores the opaque v1 record as
   base64 only in its HMAC-signed snapshot. Restore only from a
   `VerifiedSnapshot`. Invalid or unsupported records expire the snapshot
   (419). Records above 16 MiB or exceeding a shared Blade allowance fail
   with 413. Outstanding lazy snapshots from before this format change may
   need a fresh page mount.
6. Let Oxblade's paginator return a marked value for links. Finalize the
   page component HTML and named layout slots before inserting them into the
   unmarked layout. For an extending view, pass finalized page HTML as the
   section body.
7. Remove hand-authored structural comments from bundled pagination views,
   fixture component views, and the demo. Retain the output comments in
   native recordings as evidence.

## Verification

The exact-byte PHP recording in `crates/oxwire/tests/fixtures/native/morph-markers/wp66.json`
is generated with pinned Laravel and Livewire. The Rust test exercises a real
GET and three update requests. It compares root markup, slot and island
fragments, pagination, script and asset bodies, and retained child keys.
The only substitutions in the HTML are transport attributes and opaque
fragment IDs and tokens. Oxwire's effect directives reproduce the literal indentation before
Livewire's generated PHP tags. The opener contributes four spaces to the
enclosing HTML and the closer contributes four to the effect. The shared
templates cover LF, CRLF and tabs with markers on and off.

The reduced regression tests cover adjacent slots and directives, authored
slot names and whitespace, paired closing newlines, `@parent` in marked
regions, and detached capture. The HTTP tests also cover Laravel view
fragments, full-page layout slots, island streaming, markers-off output,
and rejection of tampered and unsupported slot records. A separate
signed-record test covers the 413 size limit.

A Blade comment on its own does not separate `@endscript` and an implicit
`@assets` opener. Both engines treat the adjacency as leaving `@assets`
literal. Keep actual whitespace between the directives.

## Deliberate differences

The lifecycle `rendered` callback receives clean HTML before response
finalization. In native Livewire, that HTML can contain generated BLOCK
comments. Oxwire keeps them sealed on the carrier and emits them only at
the response boundary.

`attributes.wire(name)` escapes quotes, ampersands and angle brackets in
whole-attribute output. Native Livewire can emit those bytes raw when the
bag itself was built with raw values. In Oxwire, use the whole result in
the tag and `.toString()` to read only the value.
