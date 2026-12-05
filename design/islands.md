# Islands in Oxwire

## Context

An island is a view the same Livewire component can render inline or update on its own. This is a
design for matching [Livewire 4.4.11][upstream] (MIT) with the unmodified Livewire client, not a claim
of current support. The [oxblade region contract][wp43] provides independent body entry, fresh
evaluation scope and ordinary block directives. Oxwire owns the wire format, compatibility pass,
mounted-entry lookup and request lifecycle.

## Protocol rules

### Source and wire identity

Use the path seen by Livewire's Blade compiler, not the oxblade logical name. Map renamed and
generated sources to their equivalent paths, including generated component views and strings that
Laravel materializes as files. If the oracle has no path, use the decimal `crc32` of the input bytes
at the island pass. The token is the first eight lowercase hex characters of
`md5(Str::after(signature, base_path()))`, a hyphen, and the one-based island opener ordinal. Count
nested island openers in source order. Other region kinds do not count.
[Precompiler][prepass], [path hash][hash], [string views][strings].

The island-only statement pass runs before Blade masks `@verbatim`. It sets aside Blade comments
and consumes foreign directive statements, then restores them. It extracts nested islands
inside out. For example, put one balanced island pair in a Blade comment, a second in a
`@verbatim` block, and a third in normal markup. The comment contributes no ordinal, the
verbatim pair consumes ordinal 1, and the island in normal markup gets `-2`. A lazy body callback
can't see either masked pair or reproduce the rewrite inside verbatim. Keep this pass in Oxwire
using the existing pre-mask `prepare_source` stage, not the masked `precompiler` or the normal
lexer. Keep source origin mappings for rewrites. The wire token is never the engine selection.
[Island statement pass][scan], [foreign directive handling][statements].

### Entry and scope

Outside a Livewire component the directive produces nothing and evaluates nothing. Inside one,
inline execution evaluates the whole opener in the caller, including `with`. Use the caller-side
name or default it to the token. On mount, record each reached inline island. On later root renders,
an inline island without `always` emits empty markers with `mode=skip` and never enters its body.
[Directive guard][guard], [inline render][inline].

For a body or placeholder render, start with shared view data, the component receiver
(`__livewire`), its public properties and applicable defining-source imports. Add invocation view
data, then run the per-island view hooks. These include the component's `with()`, the Livewire
`slot` and `slots` proxies, forwarded attributes and validation errors. Do not copy caller
locals or data attached only to the outer `render()` view, includes or Blade component props.
[Island view and render hook][view], [imports][imports], [with hook][with],
[slots hook][slots], [attribute hook][attributes], [validation hook][validation].

In that fresh scope, evaluate the entire authored argument list again and extract only its
`with`. Discard the second name and options, not their effects or errors. Apply authored `with`
over the scope, then read the current `__runtimeWith` and apply it last if it is a nonempty
array. Keep `__runtimeWith` and `__placeholder` template-visible and preserve their overwrite
order. A targeted entry uses its mounted name and evaluates only in the body scope. Explicit
non-null content bypasses the view and its hooks altogether. [Generated prologue][scope],
[targeted renders and streams][target].

### Placeholders and mount output

Register `@placeholder … @endplaceholder` as a lazy block directive. It uses the effective
placeholder mode in `RegionState`, derived from `isset(__placeholder)` after the prologue overlays.
In normal mode, skip the body and continue. In placeholder mode, keep prefix bytes, locals and
effects, render and emit the first reached placeholder capture, then return
`Exit::CompleteRegion`. If markers exist but none is reached, ordinary control flow continues.
If there is no placeholder, check at the start of the region body, after the prologue, and emit the
effective placeholder value and complete without running authored body code. The usual mount
sentinel is the empty string. Oxwire can insert that check as a package-owned block in prepared
source. Keep absence detection in the compatibility pass, after nested island extraction.
Livewire's check and replacements operate on literal bytes. For example,
`@placeholderSuffix … @endplaceholderSuffix` is rewritten into a placeholder with leftover
`Suffix` bytes, not two unrelated directives. Cover literal matches at the source stage rather
than teaching the block hook to rewrite text.
[Placeholder extraction][placeholder].

At mount, `skip` wins and emits the placeholder without a trigger. Otherwise `lazy` wins over
`defer`. Finalize the rendered view, including leading byte trimming, and apply the render hook's
HTML replacement before injecting the trigger. Insert `wire:intersect.once="__lazyLoadIsland"`
for lazy or `wire:init="__lazyLoadIsland"` for defer immediately after the tag name of the first
byte match of `<([a-zA-Z][a-zA-Z0-9-]*)(\s|>|\/>)`, including in the prefix. If there is no
match, put a `span` with that attribute around the output, even when it is empty.
[Mount branches][inline], [hook finish][view], [trigger insertion][inject].

Wrap last with `<!--[if FRAGMENT:{metadata}]><![endif]-->` and
`<!--[if ENDFRAGMENT:{metadata}]><![endif]-->`. Both markers carry the same pipe-delimited
metadata in `type=island`, `name`, `token`, `mode` order. Mount-time `skip` uses `morph`
markers, unlike the empty `skip` fragment on a later root render. [Marker encoding][markers].

### Mounted-entry authorization

Preserve the ordered mounted list, including repeats. Its public `islands` memo contains only
`{name, token}` entries. Verify the snapshot before using the memo. Match the requested name
strictly against the current component instance's authenticated mounted list. An unknown
target adds no island render and does not suppress the ordinary update. An unmounted declaration
is not a target. [Snapshot verification][verify], [target check][calls], [memo][memo].

Bind each authenticated mounted occurrence to a private selection of trusted loader key, full
source revision hash, region kind and entry. Store the binding server-side or resolve it through a
trusted manifest for that component. A generated or string source must reopen on a cold worker
through an Oxwire loader that wraps the app loader and serves the source under a reserved key.
Do not take a key, path, ordinal or source revision from the request or select a view globally by
wire name or short hash. An ambiguous, missing or stale binding fails closed unless a trusted
mapping proves the same entry in the current revision. Never silently retarget by ordinal after
an edit. This is an Oxwire trust rule, not a copy of the oracle's token-based file lookup.
[Oracle lookup and regeneration][lookup].

The defining view selects the source, not the owning component. For an island in a slot, use the
slot's defining caller source. A Blade component view can define islands of its own. In each
case, the active Livewire component still supplies the mount state, scope and effects.

### Update ordering and effects

1. On initial mount, or lazy component hydration that has not mounted yet, reached inline
   islands register in order. Other hydration restores mounted state and the ordered memo.
   [Hydration][memo], [mount registration][inline].
2. Apply updates, then run calls in order. A valid implicit target suppresses the root render
   after its action. A renderless call adds no implicit render. Append and prepend render after
   their individual actions with that action's state. Queue morphs by name in first-seen order
   and OR their mount flags. For a render by name, visit every matching entry from the list as
   it stood at the start of that render. A `__lazyLoadIsland` call with island metadata bypasses
   the user action. Render its selected body normally, temporarily enabling mount for nested
   islands, and restore the old flag even on failure. [Update loop][update], [call hook][calls],
   [queue and renders][queue], [mount flag][mount].
3. Honor explicit render and stream calls, including supplied content, runtime data, modes
   and stream order. The client routes polling like other actions to the nearest island in the
   component unless an explicit `wire:island` target takes precedence. [Explicit calls][target],
   [poll action][poll], [client routing][client].
4. Capture keyed `@script` and `@assets` output through the request context, not Blade stacks.
   Reproduce the extracted-view compile-time keys (decimal `crc32` of that view path and a
   zero-based shared directive counter), per-component script history, request-wide asset
   deduplication and the upstream memo history. Flush queued morphs before dehydrate hooks.
   Then finalize scripts, assets and mounted-child memo from all the island renders. Always
   emit the public island memo. Emit the ordered `effects.islandFragments` list only when
   nonempty. Streams carry the component `id`, `type: island` and one `islandFragment`, not
   the queued list. [Effect capture and history][effects], [child memo][children],
   [dehydrate hook][dehydrate], [stream envelope][target].

## Test plan

Use pinned Livewire 4.4.11 on pinned Laravel 13 as the oracle. Compare exact HTML, ordered
response and stream fixtures, action and hook traces, errors, effects and DOM updates.
Inline/targeted equality alone is not a parity test.

- Pin wire tokens for nested and same-name islands, unrelated directives, Blade comments,
  escaped directives, verbatim, source transforms, true pathless strings and materialized
  views. Compare equivalent paths across releases and body edits.
- Count opener evaluations with a loop-local fallback and a shadowed component property.
  Cover outside-component and skipped inline paths, named options, second-pass errors and
  missing-safe reads, hook data versus outer-only data and both overlay orders.
- Pin leading whitespace, newlines, control markers, and hook replacement before trigger
  insertion. Cover text and markup prefixes, prefix locals and effects, conditional and
  repeated placeholders, no reached placeholder, no markers and literal substring matches.
  Check lazy, defer and skip precedence and the empty or text-only `span`.
- Check repeats and grouped names, append/prepend per action, coalesced morphs, mixed renderless
  calls, nested lazy mount and restoration on error, explicit content, streams and polling.
  Compare scripts, assets, child memo and the observable stacks and once behavior.
- Reopen includes, component views, caller slots and distinct strings on a cold worker. Reject
  forged snapshots, unknown or unmounted entries, wrong component or region kind, short-token
  collisions with ambiguous bindings and stale revisions. Verify that an unknown target leaves
  the normal update path intact and that prepared-source errors map to the authored view.

[upstream]: https://github.com/livewire/livewire/tree/v4.4.11
[wp43]: https://github.com/bowerbird-si/oxblade/pull/50
[prepass]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/SupportIslands.php#L31-L42
[hash]: https://github.com/livewire/livewire/blob/v4.4.11/src/Compiler/CacheManager.php#L65-L68
[strings]: https://github.com/livewire/livewire/blob/v4.4.11/src/Drawer/Utils.php#L164-L188
[scan]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/Compiler/IslandCompiler.php#L33-L85
[statements]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/Compiler/IslandCompiler.php#L220-L268
[guard]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/SupportIslands.php#L24-L28
[inline]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/HandlesIslands.php#L52-L108
[view]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/HandlesIslands.php#L202-L248
[imports]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/Compiler/IslandCompiler.php#L126-L148
[with]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportWithMethod/SupportWithMethod.php#L32-L52
[slots]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportSlots/SupportSlots.php#L33-L43
[attributes]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportHtmlAttributeForwarding/SupportHtmlAttributeForwarding.php#L15-L18
[validation]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportValidation/SupportValidation.php#L44-L53
[scope]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/Compiler/IslandCompiler.php#L150-L179
[target]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/HandlesIslands.php#L138-L200
[placeholder]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/Compiler/IslandCompiler.php#L64-L84
[inject]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/HandlesIslands.php#L330-L350
[markers]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/HandlesIslands.php#L302-L328
[verify]: https://github.com/livewire/livewire/blob/v4.4.11/src/Mechanisms/HandleComponents/HandleComponents.php#L247-L264
[calls]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/SupportIslands.php#L45-L79
[memo]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/SupportIslands.php#L81-L103
[lookup]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/HandlesIslands.php#L202-L212
[update]: https://github.com/livewire/livewire/blob/v4.4.11/src/Mechanisms/HandleComponents/HandleComponents.php#L211-L241
[queue]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/HandlesIslands.php#L110-L168
[mount]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/HandlesIslands.php#L352-L365
[poll]: https://github.com/livewire/livewire/blob/v4.4.11/js/directives/wire-poll.js#L5-L30
[client]: https://github.com/livewire/livewire/blob/v4.4.11/js/features/supportIslands.js#L5-L78
[effects]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportScriptsAndAssets/SupportScriptsAndAssets.php#L43-L169
[children]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportNestingComponents/SupportNestingComponents.php#L98-L109
[dehydrate]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportIslands/SupportIslands.php#L13-L22
