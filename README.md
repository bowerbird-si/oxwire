# oxwire

<!-- kit:badges -->
[![CI](https://img.shields.io/github/actions/workflow/status/bowerbird-si/oxwire/ci.yml?branch=main&style=flat&logo=githubactions&logoColor=white&label=CI)](https://github.com/bowerbird-si/oxwire/actions/workflows/ci.yml) [![status: alpha](https://img.shields.io/badge/status-alpha-orange?style=flat)](#status-and-licence) [![crates.io](https://img.shields.io/crates/v/oxwire?style=flat&logo=rust&label=crates.io)](https://crates.io/crates/oxwire) [![docs.rs](https://img.shields.io/docsrs/oxwire?style=flat&logo=docsdotrs&label=docs.rs)](https://docs.rs/oxwire) [![MSRV 1.99](https://img.shields.io/badge/MSRV-1.99-blue?style=flat&logo=rust)](#compatibility) [![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue?style=flat)](LICENSE) [![Discord](https://img.shields.io/badge/community-Discord-5865F2?style=flat&logo=discord)](https://bowerbird.si/community)
<!-- /kit:badges -->

Oxwire renders server-driven Blade components in Laravel for Rust. It implements
the Livewire 4.4.11 wire protocol in Rust, so the browser runs Livewire's
unchanged JavaScript.

## Quick start

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.5" }
oxblade-laravel = "0.8"
oxwire = "0.6"
serde = { version = "1", features = ["derive"] }
```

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

Mount it with `<x-oxwire-counter />` in a Blade view. This component needs a
Laravel for Rust app with the Blade and Oxwire service providers. It is not
a standalone program.

The same code is in the [demo](https://github.com/bowerbird-si/oxwire/blob/main/examples/demo/counter.rs), built and checked
in CI. Run `cargo run --locked --example demo` and open the printed URL.

## Installation and configuration

See [getting started](https://github.com/bowerbird-si/oxwire/blob/main/docs/getting-started.md) for the application setup,
[configuration](https://github.com/bowerbird-si/oxwire/blob/main/docs/configuration.md) for defaults, and
[migrating from Livewire](https://github.com/bowerbird-si/oxwire/blob/main/docs/migrating-from-livewire.md) for what carries over.

Components mount inline as Blade reaches their tags. Return `oxwire::view(...)`
for ordinary Blade pages with component tags. Axum requests must run on
Laravel's standard Tokio launcher or a runtime built through
`oxwire::build_runtime`. Each admitted page or update bundle shares one Blade
budget. Blade applies its own finite work ceiling by default. Set
`oxwire.work_limit` to also cap work across the whole request.
See [runtime and render capacity](https://github.com/bowerbird-si/oxwire/blob/main/docs/configuration.md#tokio-runtime-and-render-capacity).

## Compatibility

Oxwire uses crates.io releases of `oxblade` and `oxblade-laravel` 0.8.
Keep any direct Blade dependencies in your application on the same minor version.
Oxwire disables default features on both crates and requests only `structural`
(for morph markers) and `check` (for `blade:check` static template checks).
Native attribute-bag methods use `oxblade::extend::Signature`.

<!-- kit:compatibility -->
| Crate | Framework | Lowest supported | Latest tested | MSRV |
| --- | --- | --- | --- | --- |
| `oxwire` | `laravel-rust` 0.5 | 0.5.0 | 0.5.0 | 1.99 |
| `oxwire-core` | none | — | — | 1.99 |
| `oxwire-macros` | none | — | — | 1.99 |
<!-- /kit:compatibility -->

<!-- kit:counts -->
411 tests · 13 fuzz targets (counted by `kit readme`)
<!-- /kit:counts -->

<!-- kit:related -->
## Related packages

- [`oxblade`](https://github.com/bowerbird-si/oxblade) ([docs](https://oss.bowerbird.si/oxblade/)): the Blade template engine underlying every oxwire component.
- [`oxblade-icons`](https://github.com/bowerbird-si/oxblade-icons) ([docs](https://oss.bowerbird.si/oxblade-icons/)): inline SVG icons inside reactive component templates.
- [`oxblade-matice`](https://github.com/bowerbird-si/oxblade-matice): share Laravel translations with JavaScript alongside live updates.
- [`laravel-rust-format`](https://github.com/bowerbird-si/laravel-rust-format) ([docs](https://oss.bowerbird.si/format/)): format numbers, currencies and dates inside component views.
<!-- /kit:related -->

## Contributing

Issues and pull requests of any size are welcome. Please say what you checked.
Run `scripts/kit ci` and see [CONTRIBUTING.md](CONTRIBUTING.md). If you are unsure
where to start, open an issue.

## Credits

The JavaScript bundles come unchanged from
[`livewire/livewire` 4.4.11](https://github.com/livewire/livewire/tree/v4.4.11)
(MIT). See [NOTICE](NOTICE) for bundled code and
[the conformance guide](conformance/README.md) for the browser checks.
Oxwire is not affiliated with Livewire.

## Status and licence

Oxwire is in alpha and actively maintained. It does not claim full Livewire parity.
See the [migration guide](https://github.com/bowerbird-si/oxwire/blob/main/docs/migrating-from-livewire.md#partial-support-in-01)
for gaps and [islands](https://github.com/bowerbird-si/oxwire/blob/main/docs/islands.md) for
lazy fragments, targeted rendering and how updates resume on another worker.
[Layout stacks](https://github.com/bowerbird-si/oxwire/blob/main/docs/components.md#scripts-assets-and-layout-stacks) work across initial component renders.

Community package, not affiliated with Laravel. Licensed under the [MIT licence](LICENSE).
