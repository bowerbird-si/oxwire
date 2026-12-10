# The client

Oxwire serves the unmodified Livewire 4.4.11 browser bundles and provides the routing and state updates those bundles expect.

Oxwire bundles both the standard and CSP builds from
[livewire/livewire](https://github.com/livewire/livewire) under the MIT
licence. Keep existing `wire:` markup, Alpine interactions and
`$wire` calls when they target an implemented server feature.
Livewire's PHP component classes do not run on Oxwire. The migration
guide lists the supported Blade directives and their Rust equivalents.

Use Livewire's own documentation for client syntax, modifiers and API
details.

- [Click actions](https://livewire.laravel.com/docs/4.x/wire-click)
- [Form submission](https://livewire.laravel.com/docs/4.x/wire-submit)
- [Property binding](https://livewire.laravel.com/docs/4.x/wire-model)
- [The JavaScript API and `$wire`](https://livewire.laravel.com/docs/4.x/javascript)
- [Navigation](https://livewire.laravel.com/docs/4.x/navigate)

Complete HTML responses with mounted components receive the CSS and
selected script by default. To place them yourself, use `@oxwireStyles`
in the head and `@oxwireScripts` before the body closes. If you load and
start the pinned bundle yourself, use `@oxwireScriptConfig` instead of
`@oxwireScripts`. Do not start a second Livewire or Alpine instance.
The script includes the update URI, module URL and CSRF token.
Use `OxwireConfig::csp` to select the CSP build.

```blade
<!doctype html>
<html lang="en">
<head>
    <title>App</title>
    @oxwireStyles
</head>
<body>
    <x-oxwire-counter />
    @oxwireScripts
</body>
</html>
```

Pass `nonce: "value"` to any of the three placement directives to
override the framework nonce. `@oxwireScripts(url: "/assets/wire.js")`
can point at a same-origin copy of the exact selected minified bundle.
For manual ESM startup, supply Livewire's matching ESM build separately.
The `oxwire:publish-assets` command copies the pinned classic bundles,
manifest and notices to `public/vendor/oxwire` for static serving. No
publish step is required for embedded delivery. Use `--force` when an
upgrade replaces existing bundles. The public directory and its asset
subdirectories must not be writable by untrusted users. Deploy tooling
must leave the destination directory and temporary files in place while
publication runs.

Use `@entangle('message')` or `@entangle('message').live` in a
double-quoted Alpine expression. For a Blade attribute bag, use
`@entangle(attributes, 'model')` to read `wire:model` or
`wire:model.live`. Oxwire rejects ambiguous or non-writable bindings.
`@this` resolves the current component's existing JavaScript proxy.
Neither directive grants new access to server state. Use `@teleport('body')`
and `@endteleport` to wrap content in Alpine's teleport template.

## Component scripts

Scripts attached to a component with `#[oxwire::component(script = "...")]`,
single-file `<script>` blocks, or sidecar `*.js` files are served as ES
modules under `{path}/js/{name}.js` with a version query parameter and
automatically wrapped inside `export function run($wire, $js) { ... }`.

- Write module body statements directly using `$wire` (for example `$wire.$el`
  and `$wire.on(...)`) and `$js`; Livewire invokes `run` with `this` bound to
  the component's `$wire` proxy.
- Top-level static ES `import` declarations are hoisted above
  `export function run($wire, $js)`, leaving dynamic `import(...)`,
  `import.meta`, and statements following the declaration inside `run`.
- Do not write top-level `export` declarations inside component scripts:
  Oxwire already exports `run($wire, $js)` and rejects top-level `export`
  declarations when compiling or loading the script. Put reusable ES module
  exports in a separate static script and import them instead.

```js
import { formatCount } from '/assets/format.js';

// Runs inside Oxwire's generated `export function run($wire, $js)`:
$wire.on('counted', ({ count }) => {
    $wire.$el.dataset.label = formatCount(count);
});
```

The client being unchanged does not mean server parity is complete.
See [migration differences](migrating-from-livewire.md#accepted-differences)
before carrying over directives that depend on the PHP backend.
