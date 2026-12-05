# oxwire

<!-- kit:badges -->
[![CI](https://img.shields.io/github/actions/workflow/status/bowerbird-si/oxwire/ci.yml?branch=main&style=flat&logo=githubactions&logoColor=white&label=CI)](https://github.com/bowerbird-si/oxwire/actions/workflows/ci.yml) [![status: pre-release](https://img.shields.io/badge/status-pre--release-orange?style=flat)](#status-and-licence) [![docs](https://img.shields.io/badge/docs-guide-blue?style=flat&logo=readthedocs)](docs/index.md) [![MSRV 1.99](https://img.shields.io/badge/MSRV-1.99-blue?style=flat&logo=rust)](#compatibility) [![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue?style=flat)](LICENSE)
<!-- /kit:badges -->

Server-driven, reactive components for Laravel for Rust, rendered with oxblade and driven by Livewire's own JavaScript (not affiliated with Livewire). Community package, not affiliated with Laravel.

**Status:** in development, not released yet.

## Quick start

```toml
[dependencies]
oxwire = { git = "https://github.com/bowerbird-si/oxwire" }
```

```rust
//! Quick start: the README shows this program, and CI builds and runs it.

fn main() {
    println!("oxwire {}", oxwire::version());
}
```

The same program is [`crates/oxwire/examples/quickstart.rs`](crates/oxwire/examples/quickstart.rs);
CI builds and runs it.

## Installation and configuration

See the [guide](docs/index.md).

## Compatibility

<!-- kit:compatibility -->
| Crate | Framework | MSRV |
| --- | --- | --- |
| `oxwire` | none | 1.99 |
<!-- /kit:compatibility -->

<!-- kit:counts -->
1 tests (counted by `kit readme`)
<!-- /kit:counts -->

## Contributing

Issues and pull requests are welcome, of any size: bug reports, failing test cases, docs fixes, new
features. Contributions written with AI coding agents are welcome too; please say what you checked. Run
`scripts/kit ci` before opening a pull request, and see [CONTRIBUTING.md](CONTRIBUTING.md). If you aren't
sure, open an issue first.

## Credits

The [Livewire](https://github.com/livewire/livewire) client drives Oxwire.
See the [third-party notices](NOTICE) for the bundled code and
the [conformance guide](conformance/README.md) to check protocol compatibility.

## Status and licence

Maintenance status: active. MIT licensed, see [LICENSE](LICENSE).
