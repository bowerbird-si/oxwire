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

Use `page::<T>().lazy()` or `.defer()` before `.handler()` for a
lazy or deferred page component. Use `cx.redirect_page::<T>(params)`
to redirect to a registered page; see [navigation](navigation.md) for
client-side redirects. Protect the original page route and its update
requests as described in [security](security.md).
