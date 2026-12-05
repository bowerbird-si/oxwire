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

Use `<x-oxwire-book-table />` or `<oxwire:book-table />` in a page.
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
modules. This is separate from the pending Livewire `@script` and
`@assets` support.

The demo's counter shows an inline view. Its book table uses a named
view and an async `with` query. See [getting started](getting-started.md).
