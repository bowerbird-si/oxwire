# oxwire

<!-- kit:badges -->
[![CI](https://img.shields.io/github/actions/workflow/status/bowerbird-si/oxwire/ci.yml?branch=main&style=flat&logo=githubactions&logoColor=white&label=CI)](https://github.com/bowerbird-si/oxwire/actions/workflows/ci.yml) [![status: pre-release](https://img.shields.io/badge/status-pre--release-orange?style=flat)](#status-and-licence) [![docs](https://img.shields.io/badge/docs-guide-blue?style=flat&logo=readthedocs)](docs/index.md) [![MSRV 1.99](https://img.shields.io/badge/MSRV-1.99-blue?style=flat&logo=rust)](#compatibility) [![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue?style=flat)](LICENSE)
<!-- /kit:badges -->

Server-driven, reactive components for Laravel for Rust, rendered with oxblade and driven by Livewire's own JavaScript (not affiliated with Livewire). Community package, not affiliated with Laravel.

**Status:** the framework-free protocol core and `Wire` derive are in development. The Laravel adapter and browser bundle are not included yet.

## Quick start

```toml
[dependencies]
oxwire = { git = "https://github.com/bowerbird-si/oxwire" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

```rust
//! Sign, verify and hydrate a component's state without a framework.

use oxwire::{Memo, Path, SnapshotKeys, Wire, dehydrate};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Wire)]
struct Counter {
    count: i32,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut counter = Counter { count: 0 };
    counter.set(&Path::parse("count")?, serde_json::json!("5"))?;

    let keys = SnapshotKeys::new(&[7; 32], &[])?;
    let snapshot = keys.sign(&Memo::default(), &Default::default(), &dehydrate(&counter)?)?;
    let restored: Counter = keys.verify(&snapshot)?.hydrate()?;
    assert_eq!(restored.count, 5);
    Ok(())
}
```

The same program is [`crates/oxwire/examples/quickstart.rs`](crates/oxwire/examples/quickstart.rs);
CI builds and runs it.

## Installation and configuration

The Laravel adapter supports async mounts, typed state updates and plain actions
with the unchanged Livewire bundle. See the [getting started guide](docs/getting-started.md)
for provider registration and current limitations.

## Compatibility

<!-- kit:compatibility -->
| Crate | Framework | MSRV |
| --- | --- | --- |
| `oxwire` | `laravel-rust` =0.2.0 | 1.99 |
| `oxwire-core` | none | 1.99 |
| `oxwire-macros` | none | 1.99 |
<!-- /kit:compatibility -->

<!-- kit:counts -->
27 tests · 3 fuzz targets (counted by `kit readme`)
<!-- /kit:counts -->

## Contributing

Issues and pull requests are welcome, of any size: bug reports, failing test cases, docs fixes, new
features. Contributions written with AI coding agents are welcome too; please say what you checked. Run
`scripts/kit ci` before opening a pull request, and see [CONTRIBUTING.md](CONTRIBUTING.md). If you aren't
sure, open an issue first.

## Credits

Oxwire speaks the update and snapshot protocol of [Livewire 4.4.11](https://github.com/livewire/livewire/tree/v4.4.11), and the unmodified Livewire client drives it.
See the [notices](NOTICE) for the bundled code and provenance, and the
[conformance guide](conformance/README.md) to check protocol compatibility.

## Status and licence

Maintenance status: active. MIT licensed, see [LICENSE](LICENSE).
