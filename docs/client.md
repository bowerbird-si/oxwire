# The client

Oxwire serves the unmodified Livewire 4.4.11 browser bundles and provides the routing and state updates those bundles expect.

Oxwire bundles both the standard and CSP builds from
[livewire/livewire](https://github.com/livewire/livewire) under the MIT
licence. Keep existing `wire:` markup, Alpine interactions and
`$wire` calls when they target an implemented server feature.
Livewire's PHP component classes and server-side Blade directives do
not run on Oxwire.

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

The client being unchanged does not mean server parity is complete.
See [migration differences](migrating-from-livewire.md#accepted-differences)
before carrying over directives that depend on the PHP backend.
