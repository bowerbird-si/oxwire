# Islands in Oxwire

## Status

Oxwire renders inline and selected islands through the Laravel adapter in
oxblade 0.3.5. The selected path uses the same admitted request and shared
Blade budget as root view renders. Selections for reproducible views can
be re-minted on another worker (see [parity notes](parity.md#island-differences)).

## Context

An island is a view the same Livewire component can render inline or update on its own. This is a
design for matching [Livewire 4.4.11][upstream] (MIT) with the unmodified Livewire client, not a claim
of current support. The [oxblade region contract][wp43] provides independent body entry, fresh
evaluation scope and ordinary block directives. Oxwire owns the wire format, compatibility pass,
mounted-entry lookup and request lifecycle.

## Protocol rules

### Source and wire identity

Livewire uses a short source-path hash and a one-based island ordinal. Oxwire
uses the opaque `DirectiveContext::site().key()` of a compiler-inserted
directive at the island opener. The key is stable per defining source revision
and position. The key is the default name. Each wire token adds a suffix
derived from the owning component's signed instance ID, the parent
occurrence and the visit index at the site. The unchanged client can find
each DOM range independently even when nested components use the same site. Conformance normalizes them consistently.
The wire token is never the engine selection.

Oxwire's compatibility pass runs after protecting verbatim and comments.
It does not reproduce Livewire's pre-mask rewrite of islands inside verbatim.
Those bytes remain literal in Oxwire.

### Entry and scope

Outside a Livewire component the directive produces nothing and evaluates nothing. Inside one,
inline execution evaluates the whole opener in the caller, including `with`. Use the caller-side
name or default it to the site key. On mount, record each reached inline island. On later root renders,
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
effects, render and emit the first reached placeholder capture, then call
`DirectiveContext::complete_region()`. If markers exist but none is reached, ordinary control flow continues.
If there is no placeholder, check at the start of the region body, after the prologue, and emit the
effective placeholder value and complete without running authored body code. The usual mount
sentinel is the empty string. Oxwire can insert that check as a package-owned block in prepared
source. The compatibility pass tracks exact placeholder directives in each owning island, excluding nested island bodies.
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

Bind each occurrence to an engine selection. At mount, encode its opaque
descriptor as base64 in the signed memo, with a 16 KiB cap on the descriptor
bytes. Decode only after snapshot authentication. Do not accept loader keys,
paths, ordinals or revisions from call metadata. Oxblade reopens registered
sources and validates the descriptor without rendering the caller or body.

The worker registry holds live selections and, for inline strings, their
trusted source. For re-minting, recover source text only from server-owned
registrations or the boot catalogue. A runtime-selected inline string that
is not cached or recoverable fails closed. Prefer a registered named view
for a dynamically selected template that must survive a worker restart.

Do not emit a mounted entry, placeholder trigger or grant without a bound selection.
An island in an unregistered defining view fails at mount with a registration error.

Pin every occurrence in every signed component snapshot before component
hydration, hooks or calls. Hooks, features and actions can choose a target
using live state, including in an update that contains no calls.
The pins are shared references and outlive cache eviction during a render
or stream. A missing occurrence expires the bundle even if the request
names no island. Bindings minted by the update itself are pinned when the
render registers them, so a rendered hook can target a newly declared island
without a second cache lookup. A disconnected update releases its pins at
the next async stage, including waits inside inline rendering. Synchronous
Blade evaluation still runs without interruption.

Before a lazy call, verify the grant MAC, exact occurrence ID, defining site
revision, signed snapshot membership and parent chain. When a parent can
resume, check every previously visited descendant against its own live
defining view, including descendants in separate partials and islands
without an outstanding grant. A missing or stale selection expires the
bundle before application request hooks, component guards, property decoding
or hydration. The original route's security checks still apply.

Reserve the authorized occurrences atomically before those callbacks.
A rejected preflight, guard or property update does not spend that component’s grant.
Once admitted, remove the grants from the returned snapshot. Consumption is
single-use per worker, even with an older valid snapshot. Eviction retires
the local grant without preventing re-minting for ordinary targeted renders.
If the bounded retired-grant history fills, do not rearm uncached grants
on that worker. This is not a distributed replay ledger.
A failure after consumption requires a new page mount. Only claimed
occurrences enter the mount path. Other occurrences in the group render
normally. The signed inventory records visits even after a grant is spent.
A retraced placeholder prefix reuses recorded occurrences rather than
advertising them again.

Children inside islands use keys scoped to the owning declaration occurrence and its
ancestor scopes. Inline and selected evaluation share the same scope and local child
counters, including for authored keys. An island skipped by a root render keeps its child
identities for later selection, including those in nested skipped scopes.
Omitted scopes and children that disappear from rendered bodies are not kept.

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
   and union their claimed occurrence IDs. For a render by name, visit every matching entry from the list as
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

The `islands-inline` browser case runs both pinned bundles and covers root
preservation, nesting, `with`, `always`, `skip`, lazy/defer resume, append and
prepend, polling, unknown targets, runtime overlays and streamed fragments.
The Oxwire-only `islands-repeated` and `islands-nested` recordings check that
one defining site produces distinct DOM ranges within and across components.
Rust tests independently exercise grant validation and reject unbound and
cross-engine selections. The list below also records edge coverage still
needed beyond that browser case.

Use pinned Livewire 4.4.11 on pinned Laravel 13 as the oracle. Compare exact HTML, ordered
response and stream fixtures, action and hook traces, errors, effects and DOM updates.
Inline/targeted equality alone is not a parity test.

- Pin wire tokens for nested and same-name islands, unrelated directives, Blade comments,
  escaped directives, verbatim, source transforms, true pathless strings and materialized
  views. Assert that a site token is stable within a source revision, and that edited revisions are not silently reused.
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
