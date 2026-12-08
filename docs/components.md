# Components

A component is a Rust struct for state, an implementation block for behavior, and an oxblade view with one root element.

Put `#[oxwire::component]` above the struct and derive `Default`,
`Serialize` and `Deserialize`. The macro implements `Wire` and registers
the component when its containing module is linked into the app. A struct
named `BookTable` registers as `book-table`. Use `name = "catalog.books"`
to give it an explicit wire name.

Choose one source for the view.

| Option | Source |
| --- | --- |
| Omitted | The `oxwire` view prefix and wire name, for example `oxwire.book-table` |
| `view = "catalog.books"` | A named Blade view, such as `resources/views/catalog/books.blade.html` |
| `template = "..."` | An inline Blade string |
| `template_file = "..."` | A Blade file compiled into the crate, relative to its Cargo manifest |

Use `<oxwire:book-table />` in a page. The equivalent `<x-oxwire-book-table />` spelling still works.
`@oxwire('book-table')` mounts the same component. Use a single root
element. Put loops and conditional blocks inside it.

Use `with(&self, #[cx] cx: &mut Cx)` in the `#[oxwire::actions]` block
to supply extra view data. It can be async and return serializable data or
a `Result`. It runs when the component renders. Values from `with` are
not writable state and are not kept in the snapshot. Use `this.field`
to refer to a component field if the view data shadows its bare name.

A compiled template can include component-local `<script>` and `<style>`
modules. A file-based template can also have sibling `script.js`,
`style.css` and `style.global.css` files. Oxwire serves these as component
modules. These are separate from the Blade directives below.

## Scripts, assets and layout stacks

Put component initialization in an `@script` block. Livewire runs it once
per component instance. If a render first reaches the block on an update,
Oxwire sends it in that component's `scripts` effect.

```blade
@script
<script>
    $wire.$el.classList.add('book-table-ready')
</script>
@endscript
```

Use `@assets` for shared scripts or styles. Oxwire adds initial assets to the
page's `<head>` and sends new assets with update responses. The Livewire client
does not load the same asset twice on a page. Put one script in each
`@script` block. For strict CSP deployments, prefer compiled component
modules or external scripts that your policy allows.

```blade
@assets('book-table-styles')
<link rel="stylesheet" href="/css/book-table.css">
@endassets
```

Without an explicit key, Oxwire identifies each block by its opener's
position in the template. Interpolation does not change the key, and
identical blocks at different positions have different keys. An explicit
key overrides the default. Reuse an asset key only for the same asset.

On the initial page load, a child can use `@push` or `@prepend` to add
markup to a layout's `@stack`. Blade includes contributions evaluated before
the yield and shares `@once` and `@pushOnce` keys across component instances.
Use `@assets` or `@script` for markup or scripts that need to reach the
browser on an update. Updates do not rerender the outer layout.

Return `oxwire::view("dashboard", data)` instead of Laravel's ordinary view
helper for Blade routes that embed Oxwire tags. Apply `.with_status()`,
`.with_header()`, and `.fragment()` to that response. Laravel view-test
metadata stays on the response. Full-page routes made with `oxwire::page()`
already use the inline renderer. An ordinary Laravel view cannot mount an
Oxwire tag without admission.

Place transaction, tenant, locale, and response-cache middleware that must
cover rendering in the web group before Oxwire's render middleware.
Route-level middleware around `oxwire::view()` and `oxwire::page()` sees
a deferred response and finishes before Blade runs, so it cannot scope
component mounts or cache the rendered body.

Do not render component tags or Oxwire effect blocks from inside lifecycle
hooks. Return view data from the hook and put those tags and blocks in the
component template.

A child mounts and finishes where Blade reaches its tag, before the next
sibling runs. Templates, creators, and composers run once per view render.
`rendered` receives the original HTML with the component's `wire:id` and
`wire:name`. It sees completed children and reused children as empty stubs.
The component's own snapshot, effects, key, and render decorations such as
`wire:ref` are not in the hook argument. Stacks and once keys are shared across
components on initial pages. An enclosing view or layout can yield a
section captured by a child if it yields after the child has rendered.

The demo's counter shows an inline view. Its book table uses a named
view and an async `with` query. See [getting started](getting-started.md).


## Select a view per render

Call `cx.select_view(RenderView::named("inbox.compact"))` from `with()` to
choose a Blade view for this render. The component retains its name, state, and
action table. View data supplied with `RenderView::with` is a default. Component
fields take precedence, followed by the data returned from the component's
`with()` method.

Pass server-rendered or sanitized markup as Laravel `Html` with
`RenderView::with_html`. To supply trusted markup from `with()` without
selecting a view, return `oxwire::ComponentViewData` and call its `with_html`
builder. Blade renders these values as HTML, never as template source. They
are available in islands and are not writable or stored in snapshots. Ordinary string data
remains untrusted, even in a raw echo.

`RenderView::inline(identity, source)` is for trusted inline templates. Give it
a stable, app-relative identity and supply user input as view data. On full-page
mounts, `RenderView::layout` and `RenderView::title` override the route defaults.
Oxwire retains that selection for its synchronous layout replay without calling
the component's `with()` method again.
