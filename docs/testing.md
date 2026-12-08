# Testing

Exercise your component with an in-process browser that sends requests through Laravel's web middleware and checks the resulting state and effects.

Enable `testing` on Oxwire only in your dev-dependencies. It adds
a mount route to the application, so do not enable it in production.
The client is not a browser engine and does not run JavaScript.

Use plain `#[test]` and run the test body with `oxwire::test::run`.
The stock `#[tokio::test]` and `#[laravel::test]` runtimes are unsupported
for rendering Oxwire. Oxwire rejects a current-thread runtime when you build
its router. The helper builds a supported runtime and drives the test from a
spawned request task. In an existing current-thread Tokio test, await
`tokio::task::spawn_blocking(move || oxwire::test::run(async move { /* ... */ }))`
with application creation, router build and all Oxwire requests inside that
async block. Keep the existing test runtime for unrelated setup and assertions.

For a complete example that mounts a component and checks an update, see
[JSON response assertions](#json-response-assertions).

Start with `oxwire::test::<Counter>(&app)`, configure the test browser,
then call `.mount(()).await` or pass serializable props. Call
`.call("increment", ()).await.assert_set("count", 1)` on the test
instance. For positional arguments use a tuple or array, and for
named arguments use a serializable map or struct.

Use `acting_as(&user)` to log in through the configured Laravel session
guard. Its provider must be able to reload that user. Use
`with_query_params` (or `with_url_params`), `with_cookies`, and
`with_headers` to seed browser state. Use `with_cookie` for one cookie.
Lazy or deferred components initially show their placeholder. Use
`is_lazy_pending()` to check that state and `load_lazy().await` to send the
same signed resume call as the browser. Use `without_lazy_loading()` before
`mount` to render eagerly, including nested components.
For a parameterized update route whose resolver reads `request.route(name)`,
seed the synthetic page route with `.with_route_params([("tenant", "orchard")])`.
The mount fails if the resolver cannot produce a valid update URL.

Common steps include `set`, `set_many` or `fill`, `toggle`, `call`,
`commit`, `refresh`, `dispatch`, `upload` and `cross_site_commit`.
`set_many` and `fill` send one update per path. `upload` simulates
the local upload flow, not an S3 PUT. Access the last HTTP status, headers
and body through `response()`. The test client does not follow redirects.

## Component and page assertions

| Check | Methods |
| --- | --- |
| Hydrated properties | `assert_set`, `assert_not_set`, `assert_set_strict`, `assert_not_set_strict`, `assert_set_where`, `assert_count` |
| Client-visible snapshot data | `assert_snapshot_set`, `assert_snapshot_not_set`, `assert_snapshot_set_strict`, `assert_snapshot_not_set_strict`, `assert_snapshot_set_where`, `assert_snapshot_not_set_where` |
| Render effect | `assert_render_skipped`, `assert_render_not_skipped` |
| Escaped output | `assert_see`, `assert_dont_see` |
| Raw HTML and order | `assert_see_html`, `assert_dont_see_html`, `assert_see_html_in_order` |
| Visible text | `assert_see_text`, `assert_dont_see_text` |
| Action return | `assert_returned`, `assert_returned_where` |
| Events | `assert_dispatched`, `assert_dispatched_with`, `assert_dispatched_where`, `assert_not_dispatched`, `assert_dispatched_to` |
| Validation | `assert_has_errors`, `assert_only_has_errors`, `assert_has_no_errors` |
| Redirects | `assert_redirect`, `assert_redirect_contains`, `assert_redirect_to_route` (async), `assert_no_redirect` |
| JavaScript effects | `assert_js`, `assert_no_js` |
| Download effects | `assert_file_downloaded`, `assert_file_downloaded_with`, `assert_no_file_downloaded` |
| Component mounted on a page | `assert_see_oxwire::<T>`, `assert_dont_see_oxwire::<T>` through `oxwire::test::PageAssertions` |

For validation use `ErrorExpectation::Field`, `Message` or `Rule`
to match a path, human-readable message or rule name. For properties,
strict comparisons require the expected JSON type. Loose comparisons
allow conversions such as a numeric string matching a number.
Use the snapshot assertions when the client-visible type matters.
Use a real browser test for DOM morphing, lazy trigger behavior,
navigation and JavaScript handlers.

## HTTP assertions

| Check | Methods |
| --- | --- |
| Exact or general status | `assert_status`, `assert_successful`, `assert_client_error`, `assert_server_error`, `assert_csrf_rejected` |
| Success | `assert_ok` (200), `assert_created` (201), `assert_accepted` (202), `assert_no_content` (empty 204) |
| Redirect and cache status | `assert_moved_permanently` (301), `assert_found` (302), `assert_not_modified` (304), `assert_temporary_redirect` (307), `assert_permanent_redirect` (308) |
| Client errors | `assert_bad_request` (400), `assert_unauthorized` (401), `assert_payment_required` (402), `assert_forbidden` (403), `assert_not_found` (404), `assert_method_not_allowed` (405), `assert_not_acceptable` (406), `assert_request_timeout` (408), `assert_conflict` (409), `assert_gone` (410), `assert_unsupported_media_type` (415), `assert_unprocessable` (422), `assert_failed_dependency` (424), `assert_too_many_requests` (429) |
| Server errors | `assert_internal_server_error` (500), `assert_service_unavailable` (503) |

The last HTTP response also supports `assert_header`, `assert_cookie` and
the related presence and expiry assertions.

## JSON response assertions

`assert_json_path` compares the value at a dot path without coercing types.
Use `assert_json_path_where` to decode the result for a typed predicate.
Array indices are zero-based. A `*` segment collects values in response
order. `{first}` and `{last}` select the first or last item of an array
or the first or last value of an object in response order. Escape a
special segment with a backslash for a literal key, as in
`r"items.\{first}"` or `r"items.\*"`.

`assert_json_structure` checks that the named keys exist. Use
`assert_exact_json_structure` to reject extra keys at each level where
you describe the structure. Both take key lists or nested objects.
A `"*"` with a nested structure checks every item. A key listed
without a nested structure checks presence, not the value.

```rust,standalone_crate
use laravel::{Application, config::Env};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireServiceProvider, prelude::*};
use serde_json::json;

#[oxwire::component(template = "<div>{{ count }}</div>")]
#[derive(Default, Serialize, Deserialize)]
struct Counter {
    count: u32,
}

#[oxwire::actions]
impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}

oxwire::test::run(async {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("APP_ENV", "testing")
        .with_env("SESSION_DRIVER", "memory")
        .with_env("APP_URL", "https://test.example")
        .with_env("APP_KEY", laravel::str::random(32))
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(OxwireServiceProvider::default());
        })
        .create();

    oxwire::test::<Counter>(&app)
        .mount(()).await
        .call("increment", ()).await
        .assert_set("count", 1)
        .assert_json_path_where("components.{first}.snapshot", |snapshot: String| !snapshot.is_empty())
        .assert_json_path_where("components.{last}.effects.html", |html: String| html.contains('1'))
        .assert_exact_json_structure(json!({
            "components": {"*": ["snapshot", "effects"]},
            "assets": null
        }));
});
```

JSON assertions use the original response bytes and reject malformed UTF-8
or JSON. An absent value can compare equal to null with `assert_json_path`.
To test absence, use `assert_json_missing_path`. In
`assert_json_missing_path("items.*.secret")`, any matching item makes the
assertion fail, even if its value is null. The missing-path matcher uses
dot paths and wildcards, not the `{first}` and `{last}` selectors.

`assert_json_fragment` requires each supplied member somewhere in the
response, even across different objects. `assert_json_missing` requires
each supplied member to be absent. Use `assert_json_matches(|body| ...)`
for a predicate over a `serde_json::Value`, not Laravel's fluent JSON builder.

Use `assert_view_has` for data in the last rendered view and `assert_see_in_order`
for ordered text in the HTTP body. Use the component HTML assertions when
you need the retained component markup after a renderless update. In the
HTTP update the HTML may instead be nested under `components.0.effects.html`.

Use `assert_invalid` and `assert_valid` for Laravel's HTTP validation response
or session error bags. Use `assert_has_errors` for validation captured as
component effects. The HTTP helpers also inspect saved session data, the
web guard's authenticated user, handled errors and reports. A failed
response body can be checked with `assert_body_failed`.

Oxwire prepares a separate router for replay. Laravel for Rust 0.2 only
constructs `TestResponse` through its own client, so helpers tied to its
client, such as Inertia assertions, aren't forwarded.

## Browser tests

Use Playwright when the assertion depends on Livewire's JavaScript or a real
browser. Register a test-only page in your fixture app's web routes.

```rust
use oxwire::prelude::*;

#[oxwire::component(template = r#"<div>
    <output id="count">{{ count }}</output>
    <button type="button" wire:click="increment">Increment</button>
</div>"#)]
#[derive(Default, Serialize, Deserialize)]
struct CounterProbe { count: u32 }

#[oxwire::actions]
impl CounterProbe {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}

let app = laravel::Application::configure().with_routing(|routes, _| {
    routes.web(|web| {
        web.get("/test/counter", || async { oxwire::view("counter-probe", ()) });
    });
});
```

Create `resources/views/counter-probe.blade.html` in the fixture app.

```blade
<!doctype html>
<html lang="en">
<head><title>Counter test</title></head>
<body><oxwire:counter-probe /></body>
</html>
```

Serve the fixture with the prepared Oxwire router. Point Playwright's
`use.baseURL` at that server, then write a test that waits for both the
HTTP update and the changed DOM.

```javascript
import { expect, test } from '@playwright/test';

test('increments after the Livewire update', async ({ page }) => {
    await page.goto('/test/counter');
    const root = page.locator('[wire\\:name="counter-probe"]');
    await expect(root.locator('#count')).toHaveText('0');
    await page.waitForFunction(() => window.Livewire?.all().length === 1);

    const update = page.waitForResponse(response =>
        response.request().method() === 'POST'
        && response.request().headers()['x-livewire'] !== undefined
    );
    await root.getByRole('button', { name: 'Increment' }).click();
    expect((await update).ok()).toBe(true);
    await expect(root.locator('#count')).toHaveText('1');
});
```

For lazy components, register the response wait before scrolling or navigating
to a deferred mount. Then assert the replacement DOM with a retrying locator
assertion. The repository's [lazy conformance case](../conformance/cases/lazy.json)
also checks that a listener receives events after mount. Oxwire does not bundle
Playwright or extend its locator API.
