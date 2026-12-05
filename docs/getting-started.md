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
    })
    .create();
let router = OxwireServiceProvider::router(app).await?;
// Serve `router` with Axum.
```

Serve `OxwireServiceProvider::router(app)` instead of `app.into_router()`. Oxwire
needs the finished route table to replay authorization for each update, and
Laravel for Rust 0.2 does not expose it to handlers. The wrapper boots the app
and passes along the route table. It will no longer be needed once the
framework exposes the table. [laravel/rust-framework#421](https://github.com/laravel/rust-framework/issues/421)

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

Oxwire checks the signed origin and re-matches the original page route before
it hydrates any component. If the route is gone or its URI template or domain
changed, the update returns 404.

The default persistent list runs Laravel's `Authenticate`,
`RequireVerifiedEmail` and `RedirectIfAuthenticated`. Register typed request
guards with `PersistentMiddleware::guard::<G>()` for routes using
`Authenticate::via::<G>()`. Laravel for Rust 0.2 exposes `Request::authorize`
rather than a generic `can` route middleware. Use
`PersistentMiddleware::authorize::<M>(check)` to replay the same policy check
as the original middleware type `M`, or implement `PersistentPolicy` and
register it as `PersistentMiddleware::new::<M>(policy)` through
`OxwireServiceProvider::persistent_middleware`. Use a different middleware
type for each policy configuration, or choose the setting from the matched
route in the replay check. As in Livewire, unlisted route middleware is skipped.
Debug mode logs the skipped type names once per route.

Use the rebuilt `Request` for its user, session and route parameters.
`request.model::<T>(name)` resolves the current record on demand. The listing
doesn't describe the handler's typed arguments, so add a persistent check if
an update must fail when a record bound by the page handler disappears.
The handler, query string and body aren't replayed. Use the matched URI
template or domain, not `request.route_is`, to distinguish page routes in a
check. A child binding is scoped by default
when its URI names a custom key, such as `{post:slug}`. The public route list
doesn't expose `scope_bindings` or `without_scoped_bindings`. Mirror either
setting in the provider until the framework exposes it:

```rust
use laravel::http::Method;
use oxwire::{BindingScope, OxwireServiceProvider};

let provider = OxwireServiceProvider::default().binding_scope(
    Method::GET, "/teams/{team}/posts/{post}", None, BindingScope::Scoped,
);
```

An action's `Cx` extractors still see the update request. Authorize the current
principal in each action that makes a protected change.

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

## Computed values in views

Read a `#[computed]` method named `total` with `{{ this.total }}`. Oxwire runs it
on first use and reuses the result for that request. Bare property access such
as `{{ count }}` still works. `{{ this.count }}` reads the component property
even if `with()` supplies a different bare `count`. The receiver also exposes
`id`, `name`, `page_url`, `attributes`, `slot` and `errors`, unless a property
of the same name takes precedence.

## Cursor pagination

When a cursor URL must work in both Laravel for Rust and PHP Laravel, use an
unqualified ordering column if it is unambiguous. For example, use
`Post::query().order_by("id")` with `cx.cursor_paginate(...)`. The typed
`Post::id` column encodes `posts.id` in Laravel for Rust, while Eloquent encodes
`id`.

## Testing components

Enable Oxwire's `testing` feature only in your dev-dependencies. Do not enable
it in production builds. Start a test with
the application, configure the simulated browser, then mount with props or
`()`. Each subsequent step goes through your app's real web middleware and
uses the previous signed snapshot, cookies and CSRF token. `acting_as(&user)`
logs in through the configured Laravel session guard, so the guard's provider
must be able to reload the supplied user. `with_cookies` sends the initial
values through Laravel's cookie middleware before mounting.

```rust
use oxwire::test;

let mut counter = test::<Counter>(&app).mount(()).await;
counter.call("increment", ()).await
    .assert_set("count", 1)
    .assert_see_text("1");

counter.cross_site_commit().await.assert_csrf_rejected();
```

Use `set_many` or `fill` to set several paths in order, one update per path. Use
`response()` to inspect the last HTTP status, headers or body. The helper does
not follow redirects, so you can assert their destinations directly.
