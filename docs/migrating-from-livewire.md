# Migrating from Livewire

Move one Livewire 4.4.11 component at a time by rewriting its server class in Rust and converting its Blade view with oxblade.

## Start with one component

On PHP, the public field and method live in the component class.

```php
<?php

namespace App\Livewire;

use Livewire\Component;

final class Counter extends Component
{
    public int $count = 0;

    public function increment(): void
    {
        $this->count++;
    }

    public function render()
    {
        return view('livewire.counter');
    }
}
```

On Rust, the field lives in a serializable struct and the method lives in
its action block. This is the runnable demo counter.

```rust
use oxwire::prelude::*;

#[oxwire::component(
    template = r#"<section><h2>Counter</h2><button wire:click="increment">Count: {{ count }}</button></section>"#
)]
#[derive(Serialize, Deserialize, Default)]
pub struct Counter {
    count: i32,
}

#[oxwire::actions]
impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}
```

The mount changes from `<livewire:counter />` to
`<x-oxwire-counter />` or `<oxwire:counter />`. The button's
`wire:click="increment"` stays the same.

## Convert the Blade views

Use the [oxblade migration command](https://github.com/bowerbird-si/oxblade/blob/v0.6.0/docs/cli.md)
to convert the view expressions and write a report of what needs review.

```sh
cargo install --locked oxblade-cli --version 0.6.0
oxblade migrate resources/views --out next/resources/views --preset livewire --report migrate-report.json
```

The preset renames Livewire tags and supported directives. It does not
rewrite PHP classes or change the JavaScript in wire attributes.
Review the report and the output before swapping views. Check receiver
expressions and change any remaining `$this->x` accesses to `this.x`.

| PHP Blade | oxblade with Oxwire |
| --- | --- |
| `<livewire:counter :count="5" />` | `<x-oxwire-counter :count="5" />` or `<oxwire:counter :count="5" />` |
| `<livewire:dynamic-component :is="$name" />` | `<oxwire:dynamic-component :is="name" />` |
| `@livewire('counter', ['count' => 5])` | `@oxwire('counter', {count: 5})` |
| `{{ $this->total }}` | `{{ this.total }}` |
| `@livewireStyles` and `@livewireScripts` | `@oxwireStyles` and `@oxwireScripts`, or auto-injection |
| `@livewireScriptConfig` | `@oxwireScriptConfig` for a bundle you load and start yourself |
| `@persist('player') … @endpersist` | Unchanged |
| `@this`, `@teleport('body') … @endteleport` | Unchanged |
| `@vite([...])` with Livewire navigation tracking | `@oxwireVite([...])` |
| `php artisan livewire:publish --assets` | `oxwire:publish-assets`. See [console commands](console.md) for make, convert and publish. |
| `wire:click="increment"`, `wire:model="title"`, `$wire.increment()` | Unchanged |

Keep dynamic mounts on the reactive component tag. Use
`<livewire:dynamic-component>` in PHP and `<oxwire:dynamic-component>` in
Rust. In both, Blade's `<x-dynamic-component>` rejects targets registered
only with Livewire or Oxwire.

## Move the rest of the server behavior

These pairs show the calls or declarations to change inside a component,
route or test. Follow the links for the surrounding setup. The Oxwire
repository's demo and conformance fixtures compile the Rust patterns.

| Area | Livewire 4 | Oxwire |
| --- | --- | --- |
| Registration and config | `config(['livewire.inject_assets' => false])` | Register `OxwireServiceProvider` and set `inject_assets = false` on `OxwireConfig`. See [getting started](getting-started.md) and [configuration](configuration.md). |
| View data | `return view('livewire.counter', ['label' => 'Count']);` | Return serializable view data from `with` and select the view with the component macro. See [components](components.md). |
| Locked and computed | `#[Locked] public int $owner = 0;`, `#[Computed] public function total(): int` | `#[locked]` on a field and `#[computed]` on a method. Read `this.total` in the view. See [properties](properties.md). |
| URL and session | `#[Url(as: 'q', history: true)] public string $search = '';`, `#[Session] public string $sort = 'name';` | `#[url(as = "q", history)]` and `#[session]` on typed fields. |
| Models | `public Post $post;` | `Model<Post>` restores the row by key. Use separate editable form fields or opt in per model with `LegacyModel`. |
| Actions | `public function incrementBy(int $amount): void` | A public method in `#[oxwire::actions]` with a typed `amount`. Add `#[cx]` for effects or `#[inject]` for an extractor. See [actions](actions.md). |
| Action attributes | `#[Json]`, `#[Renderless]`, `#[Authorize('edit-post')]` | `#[json]`, `#[renderless]`, `#[authorize(check)]`. The Rust callback resolves the current actor and checks the requested operation. |
| Lifecycle | `public function mount(): void`, `public function updatedSearch(): void` | `mount` and a method marked `#[updated(search)]` in the action block. Implement `Hooks` for general callbacks. See [lifecycle](lifecycle.md). |
| Validation | `#[Validate('required')] public string $title = '';`, then `$this->form->validate();` | Derive `Rules` on the form, use `#[rules(required)]` and call `cx.validate(&self.form).prefix("form").await?`. See [validation](validation.md). |
| Events | `$this->dispatch('delivery', 3)->to(EventReceiver::class);`, `#[On('delivery')]` | `cx.dispatch("delivery").with(json!([3])).to::<EventReceiver>()`, `#[on("delivery")]`. See [events](events.md). |
| Nested components | `<livewire:row-card :row-id="$row->id" :wire:key="$row->id" />` | `<x-oxwire-row-card :row-id="row.id" :key="row.id" />`. See [nesting](nesting.md) for slots and modelable children. |
| Lazy components | `#[Lazy]` on a class, `placeholder()` on the component | `#[oxwire::component(lazy)]` and `placeholder()` in the action block. |
| Pages | `Route::livewire('/books', BookTable::class);`, `#[Layout('layouts::app')]` | Add `oxwire::page::<BookTable>().handler()` to the web GET route and put `layout = "layouts::app"` in the component attribute. See [pages](pages.md). |
| Uploads | `use WithFileUploads;`, `$this->photo->store('avatars');`, `$this->photo->temporaryUrl()` | Declare a `#[upload(...)]` field, then use `photo.store("avatars").await?` and `oxwire::temporary_url(photo)?`. See [uploads](uploads.md). |
| Pagination | `use WithPagination;`, `Post::query()->orderBy('id')->paginate(10)` | Use a `Paginators` field and `cx.paginate` with the ordered query in `with`. See [pagination](pagination.md). |
| Islands | `@island(name: 'summary')`, `wire:island="summary"` | Keep the directive and wire attribute in the converted view. Use `cx.render_island` or `cx.stream_island` to target the island from Rust. See [islands](islands.md). |
| Navigation | `$this->redirect('/books', navigate: true);` | `cx.redirect("/books").navigate()`. Keep `wire:navigate` on links. See [navigation](navigation.md). |
| Streaming | `$this->stream(content: e($text), name: 'answer');` | `cx.stream("answer").append(text).await?` escapes text. See [streaming](streaming.md). |
| Testing | `Livewire::test(Counter::class)->call('increment')->assertSet('count', 1);` | Mount `oxwire::test::<Counter>(&app)`, then call `call("increment", ()).await.assert_set("count", 1)`. See [testing](testing.md). |
| Persistent middleware | `Livewire::addPersistentMiddleware([CanEditPost::class]);` | Register the replay check by middleware type with `PersistentMiddleware`. See [security](security.md). |

## Accepted differences

See the [full parity record](../design/parity.md#accepted-differences),
including the notes on [hydration](../design/parity.md#hydration-boundary-differences),
[persistence](../design/parity.md#persistence-boundary-differences), and
[hooks](../design/parity.md#hook-arguments-and-collection-ownership).

## Partial support in 0.1

Use these limits to decide which Livewire components to migrate first. The
[parity ledger](../design/parity.md) links each group to its evidence.

| Group | Remaining gap or migration limit |
| --- | --- |
| Properties | No arbitrary PHP class or global synth registry. Declare Rust codecs and supported types explicitly. |
| Attributes | Tagged computed caches are unavailable. Async scheduling metadata is tested, but overlapping actions lack a differential case. |
| Lifecycle | No automatic PHP trait-hook discovery. Compose features explicitly. Generic `Hooks::updated` omits the incoming value. |
| Nesting | No configurable smart keys or full Illuminate slot and attribute-bag APIs. Supply stable keys and use the native slot and attribute APIs. |
| Loading | Selected island renders do not retire nested children per region. Standalone renders do not capture enclosing Blade locals. |
| Data | No lazy Eloquent hydration or PHP morph-map lookup. Declare identities, relations, and writable paths using the Rust model policy. |
| Request context | HTTP payload-limit and cache behavior intentionally differ. See [decision 0012](../design/decisions/0012-http-and-limit-differences.md). |
| Testing | No Inertia, fluent JSON builder, arbitrary HTTP redirect or download metadata assertions, or Dusk facade. |
| Configuration | No `smart_wire_keys` switch, global `legacy_model_binding`, PHP-specific controls, or differential case for the full default set. |

### Component views and lifecycle

- Wrap sibling root elements in one actual HTML element. Livewire 4.4.11
  diagnoses multiple roots at mount when Laravel debug mode is on.
  Oxwire rejects multiple roots in production too, on both mount and
  update. Do not rely on disabling debug to make the view render.

- For ordinary Blade routes with Oxwire tags, return `oxwire::view(name, data)`
  instead of Laravel's ordinary view response. Full-page `oxwire::page()`
  routes already do this. Move middleware that must cover rendering to the
  web group before the renderer. Route-level middleware finishes before
  a deferred view renders. See [components](components.md).
- Use Rust lifecycle hooks and features in place of PHP trait hooks and
  attribute objects. Generic `Hooks::updated` gets the path and context,
  but not the incoming value. Attributed write hooks can also take the value
  and relative key. `rendered` sees clean HTML before the component's
  snapshot, effects, and render decorations are inserted. Unlike in
  Livewire, generated BLOCK and ENDBLOCK comments are not visible to
  the hook. If a hook needs to inspect a branch, use component state
  or a stable HTML attribute instead of searching for marker comments.
- Livewire can skip an unchanged reactive child before its component update.
  Oxwire runs the child's guard and decodes its state first. A skipped child
  still does not run lifecycle hooks. Keep guards and decoders cheap even
  when a parent update leaves the child unchanged.
- Use explicit child keys. Put keys and slots on component tags rather
  than passing them to `@oxwire(name, props)`. Evaluated props maps and
  spreads can set declared props only. Forward scalar HTML attributes
  on the tag and put passive defaults in `oxwireAttributes`. The latter
  accepts only the names listed in [nesting](nesting.md).
- Use `attributes.wire('model')` to read a forwarded wire directive. Oxwire
  escapes the complete attribute entry when it renders `wire()` or
  `toHtml()`. PHP's Livewire delegates that path to its attribute bag.
  Keep the default escaping and use `value()` if you only need the
  directive value.
- With both `wire:ref` and `wire:model` on a child mount, Oxwire
  intentionally matches Livewire 4.4.11's missing generated root
  model attributes. Use one or the other for a modelable child.
- Run a pending lazy component's resume on its own call. Oxwire rejects
  edits or other calls on that same pending component, but can still
  resume multiple components in one bundle. A lazy child mounts with
  the latest reactive parent values. Applying those mount arguments does
  not call the child's reactive update hooks.
- Use [named layouts and `RenderView`](pages.md) instead of PHP layout
  classes and view macros. On the initial page, Blade stacks and once
  keys are shared across components, and a later yield can see a section
  captured by a child. Updates do not render the outer
  layout again. Do not mount component tags or capture effects from a
  view rendered inside a lifecycle hook.
- Oxwire evaluates an [effect capture](components.md#scripts-assets-and-layout-stacks)
  when it reaches the block. The default script and asset keys identify
  the directive's position, so interpolation does not rerun an already
  delivered block. Avoid nested captures, component mounts inside a
  capture, and effect captures in placeholder views.
- [Islands](islands.md) queue explicit server requests until the action
  or render hook returns. They do not capture surrounding Blade locals
  or framework-shared view data in standalone renders. Use explicit
  view data. Register the defining views, keep them current across workers,
  and remount on expiry. Lazy grants are per occurrence and single-use
  per worker. Selected updates do not track removal of nested component
  IDs per region yet.
- When a declaration is rendered more than once, Livewire may reuse the
  same directive token, even in nested components. Oxwire gives each
  occurrence a distinct token scoped to its component instance. Put an
  action or poll inside a repeated island to target that occurrence.
  For buttons outside the island, use `wire:island="name"` in the
  intended component and give separately addressable regions distinct
  names. Test which occurrence updates after reordering a list. Do not
  store or compare raw comment tokens across backends.
  Oxwire leaves island directives inside `@verbatim` untouched.
  Livewire rewrites them there, so move active directives outside verbatim
  text when migrating.

### State, calls and validation

- A PHP snapshot is not an Oxwire snapshot. Signatures, release identifiers
  and some server metadata differ. Lazy mount and upload handles are
  backend-specific too. Pending lazy mounts from before Oxwire's marked
  slot format also need a fresh page load. Reload open pages on cutover. Do not send an
  in-flight commit from one backend to the other.
- A nullable Rust property retains a signed `None` on hydration. Livewire
  can fall back to a non-null default when it hydrates a null into a typed
  PHP property. Rust writes use declared types and paths. Use `Option<T>`
  where a value can be cleared. Unsigned action arguments use plain JSON
  rather than client-selected synthesizer metadata.
- Computed cache tags are not available. Session values are bound to their
  component instance and session ID. An untouched entry from before session
  ID regeneration expires, and persisted data cannot replace an approved
  model identity. Legacy model binding is opt-in per field and constrained
  by its declared policy. See [properties](properties.md).
- Models passed to actions load by the declared typed key, not an implicit
  secondary route key or a PHP scalar conversion. Rust also binds them in
  JSON calls, which report a missing model as call-local 404. Inject service
  arguments explicitly with `#[inject]`.
- Use named, typed rules and an explicit `ValidationHooks` implementation
  instead of PHP string rules or an Illuminate validator callback. Forms
  use Rust defaults or explicit optional values and keep errors under the
  component's qualified field names. Declare the descendant fields you
  want to persist. Read [validation](validation.md) for how parent values
  are projected and how deferred rule kinds control when checks stop.
- Use explicit event/action pairs for runtime listeners. There is no PHP
  numeric shorthand or arbitrary magic method dispatch. An explicit
  `#[on]` can bind a private listener without exposing it as an action.

### HTTP, storage and browser assets

- Oversized update bodies, too many components or calls, and overly deep
  update paths return 413 instead of Livewire's 500. Oxwire also enforces
  decoding and per-request render budgets. A snapshot signature
  failure returns 419 and counts against an IP quota. Component guards
  and session or strict snapshot binding are Oxwire opt-ins.
  Request budgets (including Blade work ceilings) return 413 before
  commitment. Blade template authoring limits return 500. Check these
  separately in HTTP tests and monitoring. See
  [update endpoint checks](security.md#update-endpoint).
- Turning off the body limit does not remove the fixed framing limits.
  The envelope and call metadata still have a budget of 65,536 values
  and 16 MiB of encoded keys, strings and number tokens. Exceeding either
  returns 413. Keep large payloads out of hook or call metadata.
- If any component disables history caching, Oxwire sends `no-store` for
  the whole update bundle. A sibling cannot turn caching back on for that
  response. In Livewire, the last component can change the request-wide
  setting.
- Custom script paths are literal. A custom update path can use required
  whole-segment parameters, resolved by an explicit callback. The router
  rejects update URLs that resolve to another handler. Persistent middleware
  replays by registered type, not a PHP middleware string or the original
  route handler. See [configuration](configuration.md).
- Published assets do not replace the pinned embedded script response.
  A script URL override stays same-origin with matching bundle bytes.
  Use `@oxwireVite` for tracked assets. It does not change ordinary
  `@vite`. Captured assets and module preloads can render before a
  closing head tag even without a closing HTML tag.
- Temporary uploads default to `oxwire-tmp` and use typed rules. Local
  cleanup sweeps managed entries after a successful finish. Direct S3
  multiple-file uploads return 422 instead of 500. Signed previews go
  through the app for authorization and response headers, unless an app
  signer redirects an allowed preview. See [uploads](uploads.md).
- Downloads require an explicit bounded `Download`, including when
  adapting a file or streamed response. A committed update stream ends
  without a final update on a late failure. Both backends lose writes made
  during a streamed action with a cookie session driver. Use a server-side
  driver for those actions. See [streaming](streaming.md).
- Pass `oxwirePaginationView()` or an explicit view to `links()` to use
  an Oxwire pagination theme. Bare `links()` still uses Oxblade's default.
  Use the same ordering keys and directions on both backends. Ordering by
  `posts.id` on both keeps the cursor key `posts.id`. Ordering by `id` on one
  and `posts.id` on the other does not. Even with matching keys, Rust-specific
  encodings for values such as timestamps can make a cursor non-portable.
  See [cursor pagination](pagination.md#cursor-urls-shared-with-php).

### Development and tests

- Use the standard Laravel for Rust Tokio launcher or `oxwire::build_runtime`.
  Render admission and deadlines apply to pages and update bundles. Use
  a plain `#[test]` and `oxwire::test::run` for in-process component tests.
- The [console](console.md) generates Rust behavior separately from Blade
  files. Published stubs, configuration and Cargo tests are native files.
  Conversion lays out existing view files but does not translate PHP classes.
  Scaffolding, conversion, and file publication require Unix. Run those
  steps in a Unix development environment or CI, then transfer the
  generated files. Serving the embedded browser assets does not require
  publication. When migrating a missing-component fallback, use
  `OxwireServiceProvider::resolve_missing_component` and return the name
  of an already registered Rust component.
- The [test client](testing.md) does not run JavaScript. Lazy mounts show
  their placeholder until you call `load_lazy`, unless you opt out with
  `without_lazy_loading`. Laravel-specific helpers such as Inertia assertions
  and the fluent JSON builder are not forwarded. Component redirect and
  download assertions check Livewire effects, not arbitrary HTTP redirect or
  download metadata. Use the prepared router's response for those assertions.
  Use Playwright for browser
  behavior rather than Dusk's Livewire-specific facade.

Read the [conformance guide](https://github.com/bowerbird-si/oxwire/tree/main/conformance)
for what the browser comparisons check. After porting a page, compare
its initial HTML and run the same actions, validation errors and
navigation steps in both applications.
