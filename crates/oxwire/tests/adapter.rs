//! Integration through Laravel's compiled web router, with stock CSRF enabled.

use axum::{
    body::{Body, to_bytes},
    http::{Request as HttpRequest, StatusCode, header},
};
use laravel::{
    Application,
    config::Env,
    http::{Middleware, Next, Request, Response},
    view::Html,
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireServiceProvider, PersistentMiddleware, prelude::*};
use tower::ServiceExt as _;

const ORIGIN: &str = "http://app.test";
type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

#[oxwire::component(name = "test-panel", template = "<div>{{ note }}|{{ amount }}</div>")]
#[derive(Serialize, Deserialize, Default)]
struct Panel {
    amount: i32,
    note: String,
    #[wire(skip)]
    cache: Vec<i32>,
}

#[oxwire::actions]
impl Panel {
    pub async fn mount(&mut self, #[cx] cx: &mut Cx, initial_amount: Option<i32>) -> Result<()> {
        self.amount = initial_amount.unwrap_or_default();
        self.cache.push(10);
        cx.extract::<laravel::session::Session>()
            .await?
            .put("mounted", true);
        tokio::task::yield_now().await;
        Ok(())
    }

    pub async fn add(&mut self, #[cx] cx: &mut Cx, value: i32, more: Option<i32>) -> Result<Value> {
        let session = cx.extract::<laravel::session::Session>().await?;
        self.amount += value + more.unwrap_or_default();
        Ok(json!({
            "amount": self.amount,
            "cache": self.cache,
            "mounted": session.get::<bool>("mounted"),
            "page": cx.page_url(),
        }))
    }
}

#[derive(Clone, Copy)]
enum Policy {
    Deny,
    Redirect,
    CheckParameter,
}

impl Middleware for Policy {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        match self {
            Self::Deny => Err(laravel::abort(403)),
            Self::Redirect => Ok(Response::new(laravel::http::Redirect::to("/login"))),
            Self::CheckParameter => {
                if request.route("record") != Some("9") {
                    return Err(laravel::abort(403));
                }
                Ok(next.run(request).await)
            }
        }
    }
}

async fn router(policy: Option<Policy>, static_route: bool, use_directive: bool) -> TestResult<axum::Router> {
    let policy = policy.map(PersistentMiddleware::new);
    let provider = OxwireServiceProvider::default().persistent_middleware(policy.clone());
    let application = Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", ORIGIN)
        .with_env("APP_ENV", "production")
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(provider);
        })
        .with_routing(move |routing, _| {
            routing.web(move |routes| {
                let page = move || async move {
                    // A stored HTML template exercises the exact same Blade engine
                    // and task-local collector as a controller's view.
                    let name = if use_directive { "directive" } else { "tag" };
                    laravel::view::view(format!("oxwire-test::{name}"), ())
                };
                let record = routes.get("/one/{record}", page);
                if let Some(policy) = policy {
                    record.middleware(policy);
                }
                routes.get("/two", page);
                routes.get("/scoped/{team}/{record}", page).scope_bindings();
                if static_route {
                    routes.get("/one/9", page);
                }
                routes.get("/non-html", || async { Html::raw("<div>No component</div>") });
            });
        })
        .with_views(|views, _| {
            views.namespace("oxwire-test", laravel::embed!("tests/views"));
        })
        .try_create()?;
    application.boot().await.map_err(|error| error.to_string())?;
    Ok(application.into_router())
}

struct Page {
    token: String,
    snapshot: String,
    cookies: String,
}

fn attribute(html: &str, name: &str) -> TestResult<String> {
    let (_, tail) = html
        .split_once(&format!("{name}=\""))
        .ok_or_else(|| format!("{name} missing from {html}"))?;
    let (value, _) = tail.split_once('"').ok_or("end of attribute")?;
    Ok(value
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&"))
}

async fn page(router: &axum::Router, path: &str, cookies: Option<&str>) -> TestResult<Page> {
    let mut request = HttpRequest::builder().uri(format!("{ORIGIN}{path}"));
    if let Some(cookies) = cookies {
        request = request.header(header::COOKIE, cookies);
    }
    let response = router.clone().oneshot(request.body(Body::empty())?).await?;
    let status = response.status();
    let cookies = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok()?.split(';').next())
        .collect::<Vec<_>>()
        .join("; ");
    let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
    assert_eq!(status, StatusCode::OK, "{html}");
    Ok(Page {
        token: attribute(&html, "data-csrf")?,
        snapshot: attribute(&html, "wire:snapshot")?,
        cookies,
    })
}

fn component(page: &Page, updates: Value, calls: Value) -> Value {
    json!({ "snapshot": page.snapshot, "updates": updates, "calls": calls })
}

async fn send(
    router: &axum::Router,
    page: &Page,
    token: &str,
    components: Vec<Value>,
) -> TestResult<axum::response::Response> {
    // No X-CSRF-TOKEN or Sec-Fetch-Site header. The CSRF check must get
    // its token from the JSON body.
    let request = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
        .header(header::COOKIE, &page.cookies)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-livewire", "1")
        .body(Body::from(
            json!({ "_token": token, "components": components }).to_string(),
        ))?;
    Ok(router.clone().oneshot(request).await?)
}

async fn update(router: &axum::Router, page: &Page, components: Vec<Value>) -> TestResult<Value> {
    let response = send(router, page, &page.token, components).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 2_000_000).await?;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    Ok(serde_json::from_slice(&bytes)?)
}

#[tokio::test]
async fn raw_updates_stock_csrf_and_action_shims() -> TestResult {
    let router = router(Some(Policy::CheckParameter), false, false).await?;
    let page = page(&router, "/one/9", None).await?;
    let snapshot: Value = serde_json::from_str(&page.snapshot)?;
    assert_eq!(snapshot["data"], json!({ "amount": 4, "note": "" }));
    let invalid = component(&page, json!({}), json!([]));
    let denied = send(&router, &page, "not-the-session-token", vec![invalid]).await?;
    assert_eq!(denied.status(), 419);

    let result = update(
        &router,
        &page,
        vec![component(
            &page,
            json!({"note": "  x  "}),
            json!([
                {"method": "add", "params": {"value": 2}, "metadata": {}},
                {"method": "add", "params": [3, 5], "metadata": {}},
                {"method": "$refresh", "params": [], "metadata": {}},
                {"method": "$commit", "params": [], "metadata": {}},
                {"method": "$sync", "params": [], "metadata": {}},
                {"method": "$set", "params": [], "metadata": {}},
            ]),
        )],
    )
    .await?;
    let effects = &result["components"][0]["effects"];
    assert_eq!(
        effects["returns"][0],
        json!({
            "amount": 6, "cache": [], "mounted": true, "page": "http://app.test/one/9",
        })
    );
    assert_eq!(effects["returns"][1]["amount"], 14);
    assert_eq!(effects["returns"].as_array().map(Vec::len), Some(6));
    let updated = effects["html"].as_str().ok_or("missing update HTML")?;
    assert!(updated.ends_with(">  x  |14</div>"), "{updated}");

    let result = update(
        &router,
        &page,
        vec![component(&page, json!({"note": ""}), json!([]))],
    )
    .await?;
    assert!(
        result["components"][0]["effects"]["html"]
            .as_str()
            .ok_or("missing HTML")?
            .ends_with(">|4</div>")
    );
    Ok(())
}

#[tokio::test]
async fn current_route_policy_rematch_and_redirect() -> TestResult {
    let original = router(None, false, false).await?;
    let page = page(&original, "/one/9", None).await?;
    for (policy, static_route, expected) in [
        (Some(Policy::Deny), false, StatusCode::FORBIDDEN),
        (Some(Policy::Redirect), false, StatusCode::FOUND),
        (None, true, StatusCode::NOT_FOUND),
    ] {
        let current = router(policy, static_route, false).await?;
        let response = send(
            &current,
            &page,
            &page.token,
            vec![component(&page, json!({}), json!([]))],
        )
        .await?;
        assert_eq!(response.status(), expected);
        if expected == StatusCode::FOUND {
            assert_eq!(
                response
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|v| v.to_str().ok()),
                Some("/login")
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn scoped_route_settings_that_cannot_be_rebuilt_fail_closed() -> TestResult {
    let router = router(None, false, false).await?;
    let page = page(&router, "/scoped/1/9", None).await?;
    let response = send(
        &router,
        &page,
        &page.token,
        vec![component(&page, json!({}), json!([]))],
    )
    .await?;
    assert_eq!(response.status(), 404);
    Ok(())
}

#[tokio::test]
async fn a_bundle_checks_both_original_routes() -> TestResult {
    let original = router(None, false, true).await?;
    let first = page(&original, "/one/9", None).await?;
    let second = page(&original, "/two", Some(&first.cookies)).await?;

    let call = json!([{"method": "add", "params": [1], "metadata": {}}]);
    let bundle = vec![
        component(&second, json!({}), call.clone()),
        component(&first, json!({}), call),
    ];
    let current = router(Some(Policy::Deny), false, true).await?;
    let response = send(&current, &second, &second.token, bundle.clone()).await?;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let current = router(Some(Policy::CheckParameter), false, true).await?;
    let response = update(&current, &second, bundle).await?;
    assert_eq!(
        response["components"][0]["effects"]["returns"][0]["page"],
        "http://app.test/two"
    );
    assert_eq!(
        response["components"][1]["effects"]["returns"][0]["page"],
        "http://app.test/one/9"
    );
    Ok(())
}

#[tokio::test]
async fn headers_and_snapshot_failure_quota_precede_protocol_work() -> TestResult {
    let router = router(None, false, false).await?;
    let request = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::empty())?;
    assert_eq!(router.clone().oneshot(request).await?.status(), 404);

    let page = page(&router, "/two", None).await?;
    let invalid = json!({"snapshot": "not signed", "updates": {}, "calls": []});
    for _ in 0..10 {
        let response = send(&router, &page, &page.token, vec![invalid.clone()]).await?;
        assert_eq!(response.status(), 419);
    }
    let valid = component(&page, json!({}), json!([]));
    let limited = send(&router, &page, &page.token, vec![valid]).await?;
    assert_eq!(limited.status(), 429);
    Ok(())
}
