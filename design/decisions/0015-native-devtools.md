# 15. Native developer tools

Date: 2026-12-07

Match the Livewire 4.4.11 console's source formats, defaults, module migration
and publish selection using Laravel for Rust's commands. The base formats
are Blade-only SFC and MFC views and Cargo-compiled Rust components. A conversion
keeps Rust behavior compiled and never moves it into a Blade file. Publishing
uses explicit Oxwire commands because Laravel for Rust 0.2 has no common vendor
publish registry. It preserves edited destinations unless asked to overwrite.

Configuration keeps a separate path for class view scaffolding and the existing
lookup prefix. The legacy model wrapper stays typed. Uploads keep a dedicated
Oxwire storage prefix so cleanup cannot claim a colocated PHP application's
temporary files by default. Automatic morph markers and compiler-generated
loop keys require changes in Oxblade. Do not expose configuration switches
that silently do nothing.

The in-process test browser drives a prepared Axum router. Laravel for Rust
0.2 exposes neither a way to dispatch its test request through this router
nor a public constructor for its `TestResponse`. Keep the actual response
headers and test metadata so Oxwire can assert against the existing request
instead of issuing another request to the wrong router. JSON predicates take a
decoded value, while JavaScript and browser interactions remain the job of
the browser runner.
