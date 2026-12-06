# Testing

Exercise your component with an in-process browser that sends requests through Laravel's web middleware and checks the resulting state and effects.

Enable `testing` on Oxwire only in your dev-dependencies. It adds
a mount route to the application, so do not enable it in production.
The client is not a browser engine and does not run JavaScript.

Use plain `#[test]` and run the test body with `oxwire::test::run`.
The stock `#[tokio::test]` and `#[laravel::test]` runtimes are unsupported
and get a configuration error on the first render. The helper builds a
supported runtime and drives the test from a spawned request task.

```rust
#[test]
fn increments() {
    oxwire::test::run(async {
        let app = make_test_app();
        oxwire::test::<Counter>(&app).mount(()).await
            .call("increment", ()).await.assert_set("count", 1);
    });
}
```

Start with `oxwire::test::<Counter>(&app)`, configure the test browser,
then call `.mount(()).await` or pass serializable props. Call
`.call("increment", ()).await.assert_set("count", 1)` on the test
instance. For positional arguments use a tuple or array, and for
named arguments use a serializable map or struct.

Use `acting_as(&user)` to log in through the configured Laravel session
guard. Its provider must be able to reload that user. Use
`with_query_params` (or `with_url_params`), `with_cookies`, and
`with_headers` to seed browser state. Mounts are eager in the test client.
`without_lazy_loading` makes that intent explicit but does not change it.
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

These assertions belong to Oxwire's prepared-router client. It does not
forward all Laravel `TestResponse` assertions, such as JSON structure or
cookie checks. Inspect `response()` for those details.
