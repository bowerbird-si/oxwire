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

By default, the rendered block identifies the script or asset. Give a block
a stable, distinct key, as above, if it interpolates values that can change
or if byte-identical blocks should run independently. Reuse an asset key
only for the same asset.

To push markup from a child into the initial page layout, wrap it in
`@oxwirePush('head') … @endoxwirePush` and place `@oxwireStack('head')` where
the layout should print the stack. Oxwire gathers the pushes in document
order after the children render. Use `@assets` if an update needs to add
markup to the head. Native Blade `@push` and `@stack` still share a stack
only within one oxblade render.

The demo's counter shows an inline view. Its book table uses a named
view and an async `with` query. See [getting started](getting-started.md).
