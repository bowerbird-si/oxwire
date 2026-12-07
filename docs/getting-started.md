# Getting started

Install Oxwire and register its service provider to serve your first Laravel for Rust component with the Livewire client.

Use Rust 1.99 or later, Laravel for Rust 0.2 and oxblade-laravel 0.3.5.
Oxwire is pre-release. Pin a checked revision when you add the Git dependency.

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.2" }
oxblade-laravel = "0.3.5"
oxwire = { git = "https://github.com/bowerbird-si/oxwire" }
serde = { version = "1", features = ["derive"] }
```

## Register the providers

Add Blade and Oxwire where you configure your application. If you already
register Blade, keep that registration and add Oxwire after it. In
`with_providers`, call `providers.add(BladeServiceProvider::new(|_| BladeEngine::new()))`
and then `providers.add(OxwireServiceProvider::default())`.

See the [demo's application
setup](https://github.com/bowerbird-si/oxwire/blob/main/examples/demo/main.rs)
for the provider registrations and a complete Axum entry point.

Serve the router from `OxwireServiceProvider::router(app).await`
instead of calling `app.into_router()`. Oxwire's wrapper gives the update
handler the finished route table so it can replay authorization from the
original page. Laravel for Rust 0.2 does not expose that table to handlers.
See [laravel/rust-framework#421](https://github.com/laravel/rust-framework/issues/421).

Set Laravel's `APP_KEY` and configure the `web` middleware group with sessions
and CSRF protection. Serve your Blade page from that group.

## Mount a counter

Put this component in a module linked into your application.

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

Place the tag in your page's `.blade.html` view. The default wire name for
`Counter` is `counter`.

```blade
<x-oxwire-counter />
```

Open the page and click **Count: 0**. The client calls `increment`, then updates
the button with the HTML returned by Oxwire. Complete HTML pages that mount
a component receive the styles and bundle automatically. See [the
client](client.md) for manual placement.

## Run the demo

From an Oxwire checkout, run:

```sh
cargo run --locked --example demo
```

Open the loopback URL printed at startup. The page has a counter, a task
form, a searchable book table, an avatar upload, a lazy tile, an event
sender and receiver, and a streamed countdown. The database is in memory.
Uploads stay in a private temporary directory while the demo runs.
