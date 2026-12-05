# Getting started

Register Oxwire in a Laravel for Rust application to mount Blade components and handle updates from the unmodified Livewire client.

Use Laravel for Rust 0.2 and oxblade-laravel 0.2. Register the Blade and Oxwire service providers in your application:

```rust
use laravel::Application;
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireConfig, OxwireServiceProvider};

let app = Application::configure()
    .with_providers(|providers| {
        providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        providers.add(OxwireServiceProvider::default());
    })
    .with_config(|config, _| {
        config.section_mut::<OxwireConfig>().csp = true;
    });
```

Declare the component and the actions the client may call:

```rust
use oxwire::prelude::*;

#[oxwire::component(template = r#"<div><button wire:click="increment">{{ count }}</button></div>"#)]
#[derive(Serialize, Deserialize, Default)]
struct Counter {
    count: i32,
}

#[oxwire::actions]
impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}
```

In a Blade view served from the `web` middleware group, use
`<x-oxwire-counter />` or `@oxwire('counter')`. On complete HTML pages,
Oxwire injects the stylesheet and selected bundle once by default. To place
them manually, use `@oxwireStyles` and `@oxwireScripts`. Use
`@oxwireScriptConfig` instead of `@oxwireScripts` if you load the bundle yourself.

Use a separate view by omitting `template`. The default for `Counter` is
`oxwire.counter`. Override it with `#[oxwire::component(view = "widgets.counter")]`.

## Authorization on updates

Oxwire re-matches the original page route before it hydrates any component.
It replays the route's supported auth middleware and any policies registered
through `OxwireServiceProvider::persistent_middleware`. Create one `PersistentMiddleware::new(policy)` and clone
it into both the page route and the provider. Give separate policy
configurations distinct middleware types. A route with unknown middleware
fails closed. Use request-parts extractors and the rebuilt request's route
parameters in replay policies. The overlay cannot replay page handlers,
reconstruct their handler identity or recover the original query string.
Routes with multiple parameters are denied because Laravel 0.2 does not
expose their scoped route binding settings. Authorize the current principal in each action that makes a protected
change. An action's `Cx` extractors see the update request, not the rebuilt page
request.

This milestone covers basic components, mounts, typed writes, plain actions
and the counter browser round trip. It does not claim full Livewire parity.
Features such as automatic morph markers, full composition and slots, session
binding modes, model hydration and uploads are not yet available.

## Declaring state

Derive `Serialize` and `Deserialize` on a component. The component macro
implements `Wire`; for standalone state, derive `oxwire::Wire` explicitly. A
field must implement `Wire` unless it is skipped or marked as an opaque leaf.

| Attribute | Effect |
| --- | --- |
| `#[locked]` | Disallows writes to the field and all its descendants. |
| `#[wire(skip)]` | Keeps the field on the server. With the standalone derive, also add `#[serde(skip)]`. The component attribute adds it for you. |
| `#[wire(leaf)]` | Decodes a serde type as a whole value and disallows paths into it. Use this only for opaque values without nested write policy. |
| `#[wire(as_string)]` | Sends an integer or optional integer as decimal text, so wide values round-trip without JavaScript number coercion. |
| `#[wire(key = "id")]` | Declares a struct's identity for matching existing elements when replacing a list with protected fields. Apply it to the element type, using the serde field name. |

An edit to `form.city` can succeed beside a locked `form.owner`. A whole
`form` update can omit `owner` or echo its current value, but changing it
rejects the whole write. A keyed list may reorder existing entries. It may add
entries whose protected fields are initialized by Rust defaults, but it may
not drop existing protected entries. A direct browser write to a declared
identity is rejected. Unkeyed lists and maps with protected descendants refuse
whole replacements. A path through an existing map value still works.

Lists append at the next index only. The exact string `"__rm__"` requests a
removal, and `null` clears an unprotected `Option`. Numeric fields coerce
numeric text without rounding integer values. Option-wrapped numbers treat an
empty string as `None`.
