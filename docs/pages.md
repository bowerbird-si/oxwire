# Pages and layouts

Route directly to a component when it owns the whole page, and wrap its root HTML in a Blade layout.

Add `oxwire::page::<T>().handler()` to a GET route in the `web` group.
Use `layout = "layouts::app"` and `title = "Books"` on
`#[oxwire::component(...)]` to set defaults, or use the page builder's
`layout` and `title` methods to override them on a route.
Without an override, the layout comes from `OxwireConfig::component_layout`.

```blade
<!doctype html>
<html lang="en">
<head>
    <title>{{ title }}</title>
</head>
<body>
    <main>{{ slot }}</main>
</body>
</html>
```

Use the builder's `slot("content")` with `{{ content }}` if the layout
uses a different slot name. Route parameters go to the corresponding
mount arguments. Annotate a typed route model argument with
`#[route_model]`. The page-context example shows both a bound model
and a scalar route parameter. A component can supply a named layout
slot with `<x-oxwire-layout-slot name="heading">…</x-oxwire-layout-slot>`
in its view. Read it as `{{ heading }}` in the layout.

To select a layout from the component, call `cx.select_view` from
`with()`. Layout data goes to the layout, not the component view.
Use `.layout(name).slot(name)` for a layout that reads a variable, or
`.extends(name).section(name)` for one that uses Blade's `@yield`.

```rust
fn select_layout(cx: &mut oxwire::Cx) {
    cx.select_view(
        oxwire::RenderView::named("books.index")
            .extends("layouts.library")
            .section("main")
            .layout_data(serde_json::json!({"heading": "Books"}))
            .response(|response| {
                response.headers_mut().insert(
                    "x-section",
                    laravel::http::HeaderValue::from_static("books"),
                );
            }),
    );
}
```

The response callback runs only on an initial full-page render, after
the layout and before automatic asset injection. Updates render only the
component. Inheritance fills the selected section with the component
root. An enclosing view or layout can yield a child section captured
earlier in the same initial render.

Use `page::<T>().lazy()` or `.defer()` before `.handler()` for a
lazy or deferred page component. Use `cx.redirect_page::<T>(params)`
to redirect to a registered page; see [navigation](navigation.md) for
client-side redirects. Protect the original page route and its update
requests as described in [security](security.md).
