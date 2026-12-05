# 14. Blade compilation and component discovery

Date: 2026-12-05. GIN-4853 (WP4). Oxwire design accepted. The three new engine APIs are pending oxblade agreement.

## Context and decision

[WP4 in the parity audit](../parity-gaps.md#proposed-work-packages) and the [oxblade dependency table](../SPEC.md#oxblade-integration)
split responsibilities imperfectly. Oxwire should own component lookup, source packaging, render scope
and Livewire's key policy. oxblade should own structural lowering, evaluated attributes and the
connection from the compiler to the renderer. Do not regex-rewrite ordinary views into new Blade
directives and do not expose the engine AST or ask oxblade to implement Livewire.

Keep the async mount boundary and owned collector from [0008](0008-two-pass-render.md), and the shared
stack/once state and prepared-tree replay from [0011](0011-laravel-stack-order.md). A lazy skeleton is
not the nonce-protected comment used internally by the collector. A smart child key is not a replay
address, region token, script key, or authorization token.

## Discovery and preparation

| Gap | Oxwire today | Proposed behavior and owner |
| --- | --- | --- |
| Locations, namespaces, aliases and misses | `provider.rs` builds an inventory map. `page.rs` handles explicit names and dynamic tags. `view_path` is a conventional Blade view prefix, not a component finder. | Oxwire lookup normalizes slash to dot and strips Livewire's optional ⚡ plus variation selector. Support ordered `component_locations` (defaults `resources/views/components`, `resources/views/livewire`), `component_namespaces` (defaults `layouts`, `pages` rooted at their view folders), aliases and ordered missing resolvers. `ns::name` stays in its configured namespace, with no global fallback. Follow class registration/convention before multi-file before single-file, and invoke missing resolvers last. Match the finder candidate sequence within each root: name, name/index, name/name for each format, with the zap spellings in upstream order (all decorated variants before plain). Explicit view paths participate at their format's turn. Expose configured view roots to the ordinary Blade finder as well, as Livewire's service provider does, without resolving ordinary includes through the component registry. A resolver may return an existing native definition, never a request-selected filesystem path or executable source. |
| View-first single- and multi-file components | `#[component]` supports an inline template, embedded `template_file` or named `view`, but discovery starts at a Rust type. The generator does not supply a view-first compile path. | Introduce one owned definition used by lookup, render and asset routing. Single-file means one discoverable Blade source, with an explicit optional binding to a Cargo-compiled behavior type and extracted placeholder and module ranges. Multi-file means a discoverable folder with a same-stem Blade view, optional registered Rust behavior and module sidecars. A behavior-free definition uses a native no-action component with the same mount and snapshot contract. Both formats can select Cargo-compiled behavior through the app's `component_view_bindings` map, as decided below. Load both forms through the same Blade source pipeline as class views, retaining distinct diagnostic names for the view and extracted ranges. |
| Dynamic views | Async `with()` adds data, but `page.rs::view` chooses the registered inline or static name. Full-page layout options are separate. | Add a typed, optional per-render view selection before rendering hooks. Return a named view, or a separately identified trusted inline source, with explicit view data. Default to the registration and then the conventional view. Match Livewire's render/provided/default resolution and the overlay order selected view data → public properties → `with()` data. Prepare the resolved view, data and supported metadata once per mount/update, then replay them unchanged. Carry layout/section/title metadata to the page adapter, with WP5 owning page response semantics. A view name is a loader name, never a path taken from the client. A view switch does not change `memo.name` or select a different action table. |
| Placeholder extraction and `component_placeholder` | `Component::placeholder()` supplies static inline markup, defaulting to `<div></div>`. No extracted or global named view. | For discoverable files, split the first component-level `@placeholder … @endplaceholder` from the main view before compilation. Ignore island placeholders and literal regions, and report ambiguous additional top-level blocks with a source span. Render the extracted body as a separate view with the component's allowed fields and mount parameters, not locals from the main template. Precedence is explicit component hook, extracted source, configured global view (default none), then `<div></div>`. Keep the lazy/defer envelope and root checks, and do not run the main view to obtain the skeleton. |
| Module discovery | `modules.rs` already emits the three module effects, serves declared JS/scoped CSS/global CSS, and supports preloads. Inputs are explicit macro metadata. | A multi-file definition probes `<stem>.js`, `<stem>.css`, `<stem>.global.css`. A single-file definition extracts the last eligible column-zero `<script>`, `<style>` and `<style global>` in the view source, preserving nested and verbatim content and leaving `@script`/`@assets` scripts to their handlers. Match the upstream trimming and supported import hoisting into `export function run($wire, $js)`, scoped CSS wrapper and empty-module behavior. Pass discovered bytes through the existing effects, preload and route machinery. Explicit native declarations keep precedence when present. |

Ground truth for that table is Livewire 4.4.11's [Finder](https://github.com/livewire/livewire/blob/v4.4.11/src/Finder/Finder.php),
[Factory](https://github.com/livewire/livewire/blob/v4.4.11/src/Factory/Factory.php),
[config](https://github.com/livewire/livewire/blob/v4.4.11/config/livewire.php),
[Compiler and parsers](https://github.com/livewire/livewire/tree/v4.4.11/src/Compiler),
[render resolution](https://github.com/livewire/livewire/blob/v4.4.11/src/Mechanisms/HandleComponents/HandleComponents.php),
[`with()` overlay](https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportWithMethod/SupportWithMethod.php)
and [lazy view selection](https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportLazyLoading/SupportLazyLoading.php).
Upstream generates PHP classes and Blade/placeholder/module files. A Rust definition replaces the generated
class. Upstream calls a component's placeholder method when present, otherwise uses its compiled
placeholder view or the global fallback. Its file compiler can inject a placeholder method. Oxwire
uses one explicit precedence rule when both native forms are present. The global placeholder is rendered as a named view before it is treated as fallback markup.

Discover only app-approved roots at boot, or build the same catalogue ahead of time. Validate name
segments, reject traversal and symlink escapes, bound reads and report collisions deterministically.
Preserve the resolved public name consistently in snapshots, nested mounts, alias lookups and asset
routes. At request time, make an immutable catalogue generation the source of truth for a mount and its
replay. A development reload publishes a new generation atomically, including added or deleted
sidecars. Key extraction by source identity, content and extraction version, not mtime alone. Reuse
the Blade cache for the actual prepared view and skeleton, and invalidate them with the catalogue
reload/clear path. There is no PHP-style generated class cache to clear.

### PR 2 decision: bind view files to registered Rust behavior

Both formats use native `.blade.html` files. A discovered file is view-only by
default, with no server action table. To give it state, lifecycle hooks or actions,
set `component_view_bindings` from its discovered name to a different
inventory-registered Rust component name. The binding selects the behavior and
snapshot shape, not the registered type's template. The discovered view supplies
the default template and public name, and a typed per-render selection can override
it. A class or alias at the same name still wins. The source loader does not parse a
Rust or PHP class embedded in a Blade view, compile code at runtime, or accept a
binding from mount parameters.

A native multi-file directory supplies same-stem `.js`, `.css`, and `.global.css`
sidecars. Explicit module declarations on a bound Rust component win per module.
The catalogue reads source and assets at application boot and publishes the prepared
sources together. Restart the application to pick up source or sidecar additions,
changes, and deletions. A running process does not reopen those files on asset requests.

## What the compiler must reproduce

### Markers

Oxwire currently depends on hand-authored comments in the counter fixtures and demo. Livewire's
[precompiler](https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportMorphAwareBladeCompilation/SupportMorphAwareBladeCompilation.php)
emits these exact strings, with no whitespace added by the markers themselves:

```html
<!--[if BLOCK]><![endif]-->
<!--[if ENDBLOCK]><![endif]-->
```

It wraps the whole structure for `if`, `unless`, `error`, `isset`, conditional `empty(…)`, `auth`,
`guest`, registered Blade conditions, `switch`, `foreach`, `forelse`, `for` and `while`. It does
not mark else/case branches or the bare `@empty` of `@forelse`. Zero iterations and untaken
conditionals still emit the outer pair. Each taken `break` or `continue` emits one close at
the exit site before control transfers, including a switch break. A false conditional exit emits
nothing. This is not a balanced-comments algorithm: an exit may skip an inner closer or be
followed by another closer. PHP numeric depths (including 0/negative coerced to 1 by the
precompiler) are a source spelling issue, separate from the marker emitted at a supported exit.

The marker flag is independent of smart keys. Both default to true in Livewire. The same compiled
view can emit comments under component render and omit them as a plain page. Includes rendered by
the active component inherit its scope. Plain-text output, tag/attribute interiors, script/style
and protected literal regions do not receive these HTML writes.

**Native recording.** Booted `conformance/php/bootstrap/app.php` with PHP CLI and its installed
Composer lock (Livewire 4.4.11, `53f6c77b796cd7eb310300875afa877cfdf86bf5`). Registered one
component rendering temporary Blade files inside a `<main>`, flushed Livewire state between cases,
and called `app('livewire')->mount(...)`. The ordinary render of the same compiled file used
`view()->file(...)->render()`. No server or Docker. The table strips the root's protocol attributes
only. `O` and `C` each stand for the full literal above, and quoted fragments preserve spaces.

| Source case | Recorded content of `main` |
| --- | --- |
| Same `if(false)` / `elseif(true)` file, ordinary view | `"B "` |
| Same file, component | `O "B " C` |
| Populated foreach, empty foreach, empty forelse, populated forelse separated by pipes | `O "abc" C "|" O C "|" O " E " C "|" O "Y " C` |
| Two for iterations, empty while, switch with taken break, custom condition | `O "F F " C "|" O C "|" O "S " C C "|" O " C " C` |
| Foreach over a/b/c, continue at b before the echo, break at c after it | `O "a" C "c" C C` |
| Foreach with a nested if wrapping a taken continue at b | `O O C "a" O C O C "c" C` |
| Conditional attribute with `title=">"`, conditional body, script/style, escaped directive and verbatim | `'<b title=">">' O "H " C '</b><script>J </script><style>S </style>\|@if(true)\| @if(true) @endif '` |

### Smart keys

Today explicit scalar tag keys populate `Pending.key`. A site plus occurrence is used for replay,
not a stable item identity or the automatic wire key. `@oxwire` currently reads the name and props
only. Neither caller path tracks PHP's loop/counter or wrapper state.

[Tag preprocessing](https://github.com/livewire/livewire/blob/v4.4.11/src/Mechanisms/CompileLivewireTags/LivewireTagPrecompiler.php)
turns tags into mount directives. [RenderComponent](https://github.com/livewire/livewire/blob/v4.4.11/src/Mechanisms/RenderComponent.php)
assigns every compiled mount a base, including mounts with explicit keys. The explicit key
(`key` before `wire:key` on a tag, or the directive's third argument) bypasses generation unless
null. Empty string and zero are explicit. For an implicit key:

1. Build `lw-<unsigned decimal CRC32>-<decimal compilation counter>`. The CRC32 input is the
   Blade compiler's pathname bytes, or the content passed to its deterministic-key precompiler when
   no path is set. SFC/MFC Blade normally has a generated view path, not the original component path.
   The counter starts at zero per path hash and advances on each compiled mount in compiler order,
   including explicit keys. This order includes tag lowering (paired tags mount after their slots),
   not every opening tag in lexical order. The upstream singleton counts recompiles until flush.
2. With smart keys on, maintain a current frame `(count, index, key)`, initially all null, and
   ancestors outermost first. Opening a loop increments the current frame's count (null → 0),
   saves it, and enters a fresh frame. Each entered iteration increments its zero-based index
   (null → 0). A keyed ordinary HTML element sets the frame key when the attribute executes.
   A keyed Blade component does so after the effective attribute bag is set. Neither scopes it
   to the element's descendants. Append the current frame's key if non-null, otherwise its index
   if set, then its count if set, each preceded by a literal hyphen. Do this for every ancestor
   and then the current frame, with no escaping or delimiter encoding at concatenation time.
3. Normal loop-body completion clears key and nested-loop count, retaining the index. The close
   restores the saved frame. Bare forelse `@empty` does the close before the empty branch.
   A taken continue can skip the reset, as the probe below shows. On an exit that leaves nested
   loops, owned frames still unwind at the actual render boundary. The root frame's loop count
   can affect a later mount outside a loop. A synchronous include has its own compile base
   and inherits the executing loop state. A `foreach` map key or row ID is **not** the fallback.
   Reordering *unkeyed* rows is positional. For stable identity, author a per-row wrapper or
   explicit child key. With smart keys off, keep the compile base and explicit-key handling,
   but do not record the wrapper or loop suffix.
4. Apply the key consistently to child lookup, signed `memo.children`, new child roots and
   stubs. The memo stores the key before HTML attribute escaping (subject to the upstream store's
   append behavior for falsey keys including `''` and `'0'`, and PHP's numeric array-key coercion). Blade wrapper echoes already contribute their own
   escaped bytes to that key. Attribute escaping is another step at the root, not part of
   concatenation. Keep a safe writer for both mounts and stubs, even though Livewire formats
   the existing-child stub by interpolation.

The frame algorithm comes from [SupportCompiledWireKeys](https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportCompiledWireKeys/SupportCompiledWireKeys.php).
The base comes from [DeterministicBladeKeys](https://github.com/livewire/livewire/blob/v4.4.11/src/Mechanisms/ExtendBlade/DeterministicBladeKeys.php).
With the same native harness, one probe used a source path with CRC32 `864942991`. The two top-level
unkeyed forms emitted `lw-864942991-0` and `lw-864942991-1`, then explicit `fixed` and an empty
`wire:key`. The next two call sites inside the first foreach emitted `lw-864942991-4-0-row-a`
and `lw-864942991-5-0-row-a`, including the mount **after** the keyed wrapper closed. The inner
foreach emitted `lw-864942991-6-1-0-0-0` then `lw-864942991-6-1-0-0-1`; the empty forelse
branch emitted `lw-864942991-7-2`. These suffixes include the saved frames' loop counts.

In a separate include case, the first iteration's `wire:key="row-{{ $r }}"` with `$r = 'a&b'`
gave included memo key `lw-1323306957-0-0-row-a&amp;b`, raw mounted attribute
`wire:key="lw-1323306957-0-0-row-a&amp;amp;b"`, and the same key suffix in the parent
call site with a different CRC32. With no wrapper executed in the second iteration the suffix
was `-0-1`. With a taken continue before the ordinary body tail, the next iteration instead kept
`-0-row-a` (separate probe `lw-3554016502-0-0-row-a`). Assert both memo and literal HTML in
differential tests, not just DOM equivalence or child count. A paired mount probe confirmed that
the child in the slot took ordinal 0, the paired mount itself 1 and the following self-closing
mount 2. The slot child appeared in the caller's memo even when the paired component did not echo
the slot.

Use the same calculated key in discovery, update and replay. Index the prepared tree by the
existing call-site/occurrence address, and validate the resolved name and effective key against
discovery. Never mount again during replay to repair a mismatch. Preserve loop state into includes
and caller-side slots. Do not let separately mounted async children mutate their parent's active
loop state. A Rust child starts with its own local frame, carrying any ambient identity needed
for the suffix as an owned snapshot, not by sharing an evaluator across an await.

### Attribute bags and directive scope

Oxwire forwards scalar attributes from prefix callbacks but does not expose
`attributes.wire("model")` as a template method. [SupportBladeAttributes](https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportBladeAttributes/SupportBladeAttributes.php)
selects the first entry in bag order whose name starts with `wire:<name>` (not a dot-boundary
match). [WireDirective](https://github.com/livewire/livewire/blob/v4.4.11/src/WireDirective.php)
exposes `name()`, `directive()`, `value()`, `modifiers()`, `hasModifier()` and HTML/text
conversion. Names/values/modifiers are data. Match the prefix and first-match behavior, split
dot modifiers after removing the prefix, preserve order, and use the oracle's false/empty results for
absence. In the native harness a bag ordered `wire:model-other="x"` before `wire:model.live.blur`
returned directive `wire:model-other`, value `x` and modifiers `["-other"]`. For a miss the
oracle returned the requested name, false directive/value, no modifiers, and empty HTML and text.
Preserve those false/empty distinctions. Escaped echo forwards a validated, escaped one-entry bag. Explicit text conversion returns only the value. Derive bags with the
existing filter/except/merge behavior, retaining source order and original value types. Test
prefix collisions, duplicates, flag/null/empty values, direct echo and forwarding, modifier
round-trips and quotes/markup in names or values.

[`ExtendBlade`](https://github.com/livewire/livewire/tree/v4.4.11/src/Mechanisms/ExtendBlade)
temporarily installs component-only compiler extensions, binds view evaluation to the current
component, and signals `view:compile` when entering a view in component scope. Oxwire already
has a scoped `FRAME`, a `CurrentComponent` object, and global registrations whose handlers can
check scope. Its unkeyed `prepare_source` injects the receiver and substitutes inline source while
the active frame is present. Use fallible boot registration, immutable directive/signature
tables, and typed render-local scope for page, component and standalone fragment entry. Resolve
the innermost scope at runtime, inherit it deliberately through includes, and restore it on
success, failure or nested render. Reject component-only handlers before any side effect outside
scope, including before evaluating a lazy block body. Use the same typed arguments for both
mount syntaxes (name, props, optional key and slots), and never let a template mutate
registrations or the host's symbol table. Expose a package hook with a view identity and typed
component context at Oxwire's render entry if needed, not a PHP binder or a mutable compiled
program event. WP5 owns the semantics of `@this`, `@entangle` and `@teleport`.

## Smallest oxblade contract

Structural markers, smart-key instrumentation and the attribute-bag method are **pending oxblade agreement**. The existing APIs listed below are available for the independent work.

The baseline is [v0.3.2](https://github.com/bowerbird-si/oxblade/tree/v0.3.2), not the 0.3.0
column of the spec. The in-progress 0.3.3 baseline is [`c9f25a2`](https://github.com/bowerbird-si/oxblade/tree/c9f25a240060ecdc070e838bfb61a54d6becbd4c).
Its WP62 `SharedBudget`, `RenderBudget::from_shared` and `BladeEngine::shared_budget` can replace
0011's interim discovery budget without changing the compiler design. WP63's separate
work-allowance branch is not a dependency. WP64 preserves the 0.3.2 nested render and block
contracts. No WP65 decision or separate API was present at the inspected baseline. The Livewire
migration-preset branch is a source migration tool, not a runtime implementation of these hooks.

| Surface | Shipped or already in progress | Smallest addition and semantics |
| --- | --- | --- |
| Markers | No structural write hook in either baseline. Versioned `prepare_source_with_registration` and `precompiler_with_registration` exist in 0.3.2 (WP61), but receive text, not parsed control transfer or an output channel. | Opt-in structural decorations (e.g. `block_markers(registration, open, close, scope)`). Lower one conditional HTML write at each listed start, end and taken exit, using parser spans and HTML-context classification. No runtime HTML scan. Statically exclude protected/text-only regions. Execute through the normal metered writer, preserving captures and control flow. Package registration, marker bytes, eligible kinds and lowering revision partition `CompileConfig` and shared loader caches. The active HTML/component flag is per render, not part of the cache key. The checker shares classification/lowering and validates the original AST and spans. Generated writes add no symbols or type errors. |
| Smart-key lowering | `DirectiveContext::site()` and `ComponentContext::site()` ship in 0.3.2. Their opaque revision/offset digest cannot reveal source identity or compile ordinal. `ComponentContext::attributes()` is a prefix callback's bag, not a hook on ordinary tags or on every Blade component. Neither baseline exposes the required current loop frames. | One opt-in, versioned mount-site/structural instrumentation registration, sharing the structural walk above. Select prefix IDs and inline directive names. Expose a borrowed source identity and zero-based compile ordinal at marked mount sites, without changing `Site::key()`. Supply structured enter, iteration-start, normal-tail and leave events for supported loops (including the forelse transition), and evaluated authored `wire:key` events for ordinary HTML and effective Blade component bags. Offer read-only access to the active frame snapshot from both contexts before dispatch. Retain only current frames, not an event log. Include/slot handling must preserve live caller state and the callee's own source metadata. Use actual evaluation/control events and existing limits, with no new template variable or I/O. Oxwire computes the PHP-compatible string and owns the frame policy. Registration identity, target selection and lowering revision partition `CompileConfig`; traces and wrapper values never do. The checker visits key expressions once with their existing scopes and types, uses the same compiled ordinal plan and does not execute hooks. |
| Attribute-bag method | 0.3.2 has `AttributeBag` filtering, ordered values and bounded writers. The renderer's native `Bag` owns its method dispatch and forwarding semantics. `Value::object` and `Object::method` can represent a directive result but cannot attach `wire()` to existing bags. | Add a named, signature-bearing bag method registration receiving a read-only bag and evaluated args. No override of built-ins, no implicit promotion to trusted HTML, and preserve the extension on derived bags. Let it return an ordinary `Value`, including a small directive object that writes via the bounded one-entry bag path. Reuse forwarding from Blade components in the first implementation. No public native bag constructor is requested. Revisit only if an Oxwire root demonstrably needs one. Runtime-only dispatch leaves program cache identity unchanged. Feed the receiver signature and its directive result's method signatures into checker configuration, with ordinary unknown-method errors when the extension is absent. |
| Views, discovery, modules and placeholder extraction | 0.3.2 has named `Source` / `Loader`, `BladeEngine::location` and `BladeEngine::namespace`, `compile_source` / `parse_source`, and the raw/protected source pipeline. `component_prefix`, `tag_namespace`, `PrefixComponentRender::Direct`, `Output::raw` and `render_view_with_request` already cover rendering and mount collection. | None. Build the prepared catalogue in Oxwire. Do not confuse a component finder namespace with a Blade view namespace or the `oxwire:` lexer spelling. Use the same prepared logical source, checker input and source identity at runtime. Key cached programs on source/compile configuration, not registry lookup results or per-call view data. For embedded sources reuse `BladeEngine::catalogue_view`. For runtime-owned sources drive `parse_source` and `Checker::check` from Oxwire's catalogue rather than requiring the static registration API to accept owned text. Do not invoke dynamic resolvers in the checker. |
| Directive and render scope | 0.3.2 has `try_register_blade_extensions`, `directive_fn_with_signature`, eager/lazy block registration, labels/spans on `DirectiveArgs`, `request()` and `RequestContext::with_extension`, bounded writers and `plain_text()`. WP43 regions and early completion serve islands, not component skeleton extraction. WP57/60/64 provide `RenderState`, `RecordedView` and invocation-safe replay. | None for WP4 beyond the scoped structural instrumentation above. Keep any frame-dependent source prep unkeyed until the binding is independent of the frame. Use a versioned transform only for deterministic text and retain the exact prepared bytes and file ID in shared lookup (WP54/61). Checker and runtime use the same registered names and signatures. Labels stay positional to the checker, with Oxwire validating any labels it owns. Scope-dependent behavior is checked at render time, not inferred from a warm cache or by running application callbacks during checking. |

Engine source pointers: [extension APIs](https://github.com/bowerbird-si/oxblade/blob/v0.3.2/crates/oxblade/src/extend.rs),
[prefix context and output](https://github.com/bowerbird-si/oxblade/blob/v0.3.2/crates/oxblade/src/render/components/registration.rs),
[builder](https://github.com/bowerbird-si/oxblade/blob/v0.3.2/crates/oxblade/src/engine.rs),
[Laravel package registration](https://github.com/bowerbird-si/oxblade/blob/v0.3.2/crates/oxblade-laravel/src/packages.rs),
[compile config](https://github.com/bowerbird-si/oxblade/blob/v0.3.2/crates/oxblade/src/loader.rs)
and [native attribute dispatch](https://github.com/bowerbird-si/oxblade/blob/v0.3.2/crates/oxblade/src/render/components/attributes.rs).
Relevant extension decisions are WP40/41 and WP43 (namespaced tags, block callbacks, regions
and labels); WP47/48 are corpus/migration evidence, including condition closer and attribute
interpolation mismatches. Neither defines an extra compiler hook.

## Reviewable PRs

PRs 1–2 use shipped APIs and land in sequence from `main`, without stacking. PRs 3–5 are on hold until the new oxblade APIs are agreed and released or otherwise available on the supported engine baseline.

1. **Finder and catalogue.** Add registration, aliases, roots, namespaces, resolver order and
   source identity. Test collisions and precedence (class, folder, single file), namespace misses,
   path containment, and identical lookup across dynamic tags, page routes and hydrate.
2. **View preparation.** Add typed per-render selection and single/multi-file definitions, extracted
   placeholders and module discovery on the catalogue. Test the fallback chain, island exclusion,
   sidecar add/change/delete, imports and CSS scoping, and dynamic view switches on update and replay.
   Compare the asset response bodies, effects and preload behavior to PHP.
3. **Scoped compiler integration.** Adopt the oxblade marker registration, test an identical cached
   view with and without component scope, include/slot/capture handling and scope cleanup after an
   error, and remove manual fixture/demo comments where equivalent. Record native marker bytes and
   verify stock and CSP browser branch/loop morphs.
4. **Smart identities and mount arguments.** Adopt the ordinal/loop/attribute trace. Pass explicit key
   and slots through the directive. Test the byte-level key recipe, explicit precedence and null,
   included and paired tags, nested loops, wrapper precedence, forelse, taken exits, keyed reorder,
   positional unkeyed reorder, child reuse and replay rejection on a mismatch.
5. **Bag methods and handoff.** Add `wire()` through the registered bag method, test chained filters
   and safe output, and provide the directive result object for WP5. Update the spec dependency
   table and parity ledger as each verified row lands. None of these PRs changes the client bundle.

## Accepted differences and remaining questions

- **Native sources and stable identity.** No PHP evaluation, anonymous class extraction, class
  autoloading, or shared PHP compiler cache. Use a stable app-relative logical source identity
  and a deterministic per-compilation ordinal in production, not an absolute deployment path,
  generated PHP cache filename, or process-history counter. Thus the CRC32 input and some
  ordinals can differ between deployments of Livewire and Oxwire even when their suffix bytes
  and child-reuse behavior match. Map the source identity to PHP’s CRC32 path input only in the conformance fixture loader for exact key tests. Test default identities separately across cache hits, clears and workers.
  Do not normalize the entire key away.
- **Renderer boundaries.** Rust expressions, directive spellings, and supported loop exits are
  native syntax. Preserve structural events for supported forms, not PHP regex false positives,
  leakage after interrupted multi-level loops, or cross-component mutable frame state. Retain
  scope isolation, bounded evaluation and safe escaping in stubs even where PHP interpolates
  directly. Report source conflicts instead of silently consuming multiple placeholders. Do not
  add a second evaluation of a Rust wrapper-key expression just to imitate PHP source rewriting.
- **Assets.** Keep content-based module versions, not Livewire's CRC32 of the file mtime. The
  stock client still sees the same effects and cache-busting behavior. Identical bytes get a
  stable version across deploys. Follow the existing replay differences in 0011.

Before PRs 3–5, confirm the shape of the structural registration and trace with the
oxblade owner, especially ordinary HTML attribute evaluation, loop-tail/early-transfer events,
and an extension signature that the checker can follow through derived bags. Check repeated cold
compiles and mixed inline/paired tags against the oracle before freezing ordinal rules.
Pin the minimum supported engine version only after those APIs land.
