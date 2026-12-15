//! Integration through Laravel's compiled web router, with stock CSRF enabled.

use axum::{
    body::{Body, to_bytes},
    http::{Request as HttpRequest, StatusCode, header},
};
use laravel::{
    Application,
    auth::{Auth, Authenticatable, Authenticate, RememberToken, UserProvider},
    config::{Env, database::ConnectionConfig},
    db,
    foundation::ApplicationBuilder,
    hash::PasswordHash,
    http::{Middleware, Next, Request, Response},
    view::Html,
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{BindingScope, OxwireServiceProvider, PersistentMiddleware, PersistentPolicy, prelude::*};
use tower::ServiceExt as _;

const ORIGIN: &str = "http://app.test";
type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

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

    #[updated(note)]
    fn note_changed(&mut self) {}

    #[expect(
        dead_code,
        reason = "an inherent lifecycle name is deliberately excluded from dispatch"
    )]
    pub fn rendering(&mut self) {}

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

#[oxwire::component(template = "<div>{{ order }}|{{ amount }}</div>")]
#[derive(Serialize, Deserialize)]
struct StoredPanel {
    #[url]
    bucket: String,
    #[session]
    order: String,
    #[session(key = "{bucket}")]
    amount: u32,
}

impl Default for StoredPanel {
    fn default() -> Self {
        Self {
            bucket: "one".into(),
            order: "new".into(),
            amount: 1,
        }
    }
}

#[oxwire::component(template = "<div>@if(show)<x-oxwire-stored-panel />@endif</div>")]
#[derive(Serialize, Deserialize, Default)]
struct RevealPanel {
    show: bool,
}

static NESTING_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static REPLACEMENT_MOUNTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[oxwire::component(template = r#"<main>
@if(hidden)<x-oxwire-bundle-child wire:key="replacement" :replacement="true" />
@else<x-oxwire-bundle-child />@endif
</main>"#)]
#[derive(Serialize, Deserialize, Default)]
struct BundleParent {
    hidden: bool,
}

#[oxwire::actions]
impl BundleParent {
    pub fn hide(&mut self) {
        self.hidden = true;
    }
}

#[oxwire::component(template = "<aside>{{ count }}</aside>")]
#[derive(Serialize, Deserialize, Default)]
struct BundleChild {
    count: i32,
}

#[oxwire::component(lazy, template = "<section>{{ amount }}</section>")]
#[derive(Serialize, Deserialize, Default)]
struct LazyPanel {
    amount: i32,
}

#[oxwire::actions]
impl LazyPanel {
    fn placeholder() -> &'static str {
        "<section>Loading</section>"
    }

    fn mount(&mut self, amount: i32) {
        self.amount = amount;
    }

    #[on("lazy-notice")]
    fn received(&mut self) {}
}

#[oxwire::actions]
impl BundleChild {
    fn mount(&mut self, replacement: Option<bool>) {
        if replacement == Some(true) {
            REPLACEMENT_MOUNTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.count = 10;
        }
    }

    pub fn increment(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;

        assert_eq!(
            REPLACEMENT_MOUNTS.load(Relaxed),
            1,
            "the parent renders and mounts first"
        );
        NESTING_CALLS.fetch_add(1, Relaxed);
        self.count += 1;
    }
}

#[oxwire::form]
#[derive(Serialize, Deserialize, Default, oxwire::Rules)]
struct ConfirmForm {
    email: String,
    #[rules(
        live,
        label("email confirmation"),
        message(same("email"), "The :attribute must match.")
    )]
    confirmation: String,
}

#[oxwire::component(template = "<div>@error('form.confirmation'){{ message }}@enderror</div>")]
#[derive(Serialize, Deserialize, Default)]
struct ConfirmPanel {
    form: ConfirmForm,
    saved: bool,
}

#[oxwire::actions]
impl ConfirmPanel {
    pub fn seed_errors(&mut self, #[cx] cx: &mut Cx) {
        cx.add_error("form.email", "An independent error.");
    }

    pub async fn save(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.validate_only("confirmation", &self.form)
            .prefix("form")
            .await?;
        self.saved = true;
        Ok(())
    }
}

#[oxwire::component(template = "<div>{{ this.personal }}|{{ this.shared }}</div>")]
#[derive(Serialize, Deserialize, Default)]
struct CachedPanel {
    #[url]
    units: u32,
}

#[oxwire::actions]
impl CachedPanel {
    #[computed(persist, seconds = 5)]
    fn personal(&self) -> u32 {
        self.units
    }

    #[computed(cache, seconds = 5)]
    fn shared(&self) -> u32 {
        self.units
    }

    #[computed]
    fn unused(&self) -> std::result::Result<u32, laravel::Error> {
        Err(laravel::abort_with(500, "an unread computed value must not run"))
    }

    pub async fn wipe(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.forget_computed("personal").await?;
        cx.forget_computed("shared").await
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

#[derive(Debug)]
struct NotAnAttributeBag;

impl<'a> oxblade::value::Object<'a> for NotAnAttributeBag {
    fn type_name(&self) -> &'static str {
        "attribute bag"
    }
}

fn application(provider: OxwireServiceProvider) -> ApplicationBuilder {
    Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", ORIGIN)
        .with_env("APP_ENV", "production")
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new()
                    .tag_namespace("blade-only", "oxwire")
                    .unwrap_or_else(|error| panic!("invalid test namespace: {error}"))
                    .extend(|builder| {
                        builder
                            .directive(
                                "generatedOxwireMount",
                                r#"<blade-only:attribute-child :attributes="attributes" />"#,
                            )
                            .unwrap_or_else(|error| panic!("invalid test directive: {error}"))
                            .directive(
                                "mountAttributeChild",
                                r#"<widgets:attribute-child label="declared" />"#,
                            )
                            .unwrap_or_else(|error| panic!("invalid test directive: {error}"))
                    })
                    .component_prefix("ordinary", |_, _, _, output| {
                        output.raw("<span>ordinary Blade component</span>")?;
                        Ok(oxblade::extend::PrefixComponentRender::Direct)
                    })
                    .helper(
                        "testAttributeObject",
                        std::sync::Arc::new(|_| Ok(oxblade::value::Value::object(NotAnAttributeBag))),
                    )
            }));
            providers.add(provider);
        })
        .with_views(|views, _| {
            views.namespace("oxwire-test", laravel::embed!("tests/views"));
        })
}

fn tag_page() -> oxwire::PageView {
    oxwire::view("oxwire-test::tag", ())
}

struct CheckParameter;

impl PersistentPolicy for CheckParameter {
    async fn check(&self, request: &Request) -> Result<Option<Response>> {
        if request.method() != "GET" || request.path() != "/one/9" || request.route("record") != Some("9") {
            return Err(laravel::abort(403));
        }
        Ok(None)
    }
}

struct Unlisted;

impl Middleware for Unlisted {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        // The real page does have a query. The reconstructed replay doesn't.
        if request.uri().query() != Some("page=yes") {
            return Err(laravel::abort(403));
        }
        Ok(next.run(request).await)
    }
}

async fn router(policy: Option<Policy>, static_route: bool, use_directive: bool) -> TestResult<axum::Router> {
    let configured = policy.map(|policy| match policy {
        Policy::CheckParameter => PersistentMiddleware::new::<Policy>(CheckParameter),
        _ => PersistentMiddleware::native(policy),
    });
    let provider = OxwireServiceProvider::default().tag_namespace("widgets")?;
    let application = application(provider.persistent_middleware(configured))
        .with_routing(move |routing, _| {
            routing.web(move |routes| {
                let page = move || async move {
                    // A stored HTML template exercises the exact same Blade engine
                    // and task-local collector as a controller's view.
                    let name = if use_directive { "directive" } else { "tag" };
                    oxwire::view(format!("oxwire-test::{name}"), ())
                };
                let record = routes.get("/one/{record}", page);
                if let Some(policy) = policy {
                    record.middleware(policy);
                }
                routes.get("/two", page);
                routes.get("/unlisted", page).middleware(Unlisted);
                if static_route {
                    routes.get("/one/9", page);
                }
                routes.get("/confirm", || async { oxwire::view("oxwire-test::confirm", ()) });
                routes.get("/reveal", || async { oxwire::view("oxwire-test::reveal", ()) });
                routes.get("/bundle", || async { oxwire::view("oxwire-test::bundle", ()) });
                routes.get("/lazy-pair", || async {
                    oxwire::view("oxwire-test::lazy-pair", ())
                });
                routes.get(
                    "/lazy-page/{amount}",
                    oxwire::page::<LazyPanel>()
                        .layout("oxwire-test::lazy-layout")
                        .defer()
                        .handler(),
                );
                routes.get("/attribute-parent", || async {
                    oxwire::view("oxwire-test::attribute-parent", ())
                });
                routes.get("/stored", || async { oxwire::view("oxwire-test::stored", ()) });
                routes.get(
                    "/stored/corrupt",
                    |session: laravel::session::Session| async move {
                        let key = oxwire::__adapter::session_key(
                            &StoredPanel::default(),
                            StoredPanel::NAME,
                            "amount",
                            Some("{bucket}"),
                        )?;
                        session.put(&key, json!({"stale":true}));
                        Ok::<_, laravel::Error>(oxwire::view("oxwire-test::stored", ()))
                    },
                );
                for (path, modern) in [("/namespace-new", true), ("/namespace-old", false)] {
                    routes.get(path, move || async move {
                        oxwire::view("oxwire-test::namespace", json!({ "modern": modern }))
                    });
                }
                routes.get("/non-html", || async { Html::raw("<div>No component</div>") });
            });
        })
        .try_create()?;
    Ok(OxwireServiceProvider::router(application)
        .await
        .map_err(|error| error.to_string())?)
}

#[derive(Clone)]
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
    let cookies = response_cookies(&response);
    let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
    assert_eq!(status, StatusCode::OK, "{html}");
    Ok(Page {
        token: attribute(&html, "data-csrf")?,
        snapshot: attribute(&html, "wire:snapshot")?,
        cookies,
    })
}

fn response_cookies(response: &axum::response::Response) -> String {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok()?.split(';').next())
        .collect::<Vec<_>>()
        .join("; ")
}

fn component(page: &Page, updates: Value, calls: Value) -> Value {
    json!({ "snapshot": page.snapshot, "updates": updates, "calls": calls })
}

fn update_request(page: &Page, token: &str, components: Vec<Value>) -> TestResult<HttpRequest<Body>> {
    // No X-CSRF-TOKEN or Sec-Fetch-Site header. The CSRF check must get
    // its token from the JSON body.
    Ok(HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
        .header(header::COOKIE, &page.cookies)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-livewire", "1")
        .body(Body::from(
            json!({ "_token": token, "components": components }).to_string(),
        ))?)
}

async fn send(
    router: &axum::Router,
    page: &Page,
    token: &str,
    components: Vec<Value>,
) -> TestResult<axum::response::Response> {
    Ok(router
        .clone()
        .oneshot(update_request(page, token, components)?)
        .await?)
}

async fn update(router: &axum::Router, page: &Page, components: Vec<Value>) -> TestResult<Value> {
    let response = send(router, page, &page.token, components).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 2_000_000).await?;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    Ok(serde_json::from_slice(&bytes)?)
}

fn lazy_argument(html: &str, directive: &str) -> TestResult<String> {
    let value = attribute(html, directive)?;
    Ok(value
        .strip_prefix("$wire.__lazyLoad('")
        .and_then(|value| value.strip_suffix("')"))
        .ok_or("missing lazy argument")?
        .to_owned())
}

#[test]
fn lazy_containers_bind_to_each_instance_and_page_mounts_restore_the_route() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let response = router
            .clone()
            .oneshot(HttpRequest::get(format!("{ORIGIN}/lazy-pair")).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), 200);
        let cookies = response_cookies(&response);
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        let (a, b) = html.split_once("</section>").ok_or("missing first placeholder")?;
        let first = Page {
            token: attribute(&html, "data-csrf")?,
            snapshot: attribute(a, "wire:snapshot")?,
            cookies,
        };
        let second: Value = serde_json::from_str(&attribute(b, "wire:snapshot")?)?;
        let first_memo: Value = serde_json::from_str(&first.snapshot)?;
        assert_eq!(first_memo["memo"]["lazyIsolated"], true);
        assert_eq!(second["memo"]["lazyIsolated"], false);
        let spoofed = component(
            &first,
            json!({}),
            json!([action("__lazyLoad", json!([lazy_argument(b, "x-init")?]))]),
        );
        assert_eq!(
            send(&router, &first, &first.token, vec![spoofed]).await?.status(),
            419
        );

        let response = router
            .clone()
            .oneshot(HttpRequest::get(format!("{ORIGIN}/lazy-page/12")).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), 200);
        let cookies = response_cookies(&response);
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        let page = Page {
            token: attribute(&html, "data-csrf")?,
            snapshot: attribute(&html, "wire:snapshot")?,
            cookies,
        };
        let resume = action("__lazyLoad", json!([lazy_argument(&html, "x-init")?]));
        let loaded = update(&router, &page, vec![component(&page, json!({}), json!([resume]))]).await?;
        let loaded = &loaded["components"][0];
        let snapshot: Value =
            serde_json::from_str(loaded["snapshot"].as_str().ok_or("missing loaded snapshot")?)?;
        assert_eq!(snapshot["memo"]["lazyLoaded"], true);
        assert!(snapshot["memo"].get("lazyIsolated").is_none());
        assert_eq!(snapshot["data"]["amount"], 12);
        assert_eq!(loaded["effects"]["listeners"], json!(["lazy-notice"]));
        Ok(())
    })
}

#[test]
fn child_bundle_checks_identity_before_calls_and_renders_parents_first() -> TestResult {
    oxwire::test::run(async {
        use std::sync::atomic::Ordering::Relaxed;

        let router = router(None, false, false).await?;
        let response = router
            .clone()
            .oneshot(HttpRequest::get(format!("{ORIGIN}/bundle")).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), 200);
        let cookies = response_cookies(&response);
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        let (parent_html, child_html) = html.split_once("<aside").ok_or("missing child")?;
        let parent = Page {
            token: attribute(&html, "data-csrf")?,
            snapshot: attribute(parent_html, "wire:snapshot")?,
            cookies,
        };
        let child = json!({
            "snapshot": attribute(child_html, "wire:snapshot")?,
            "updates": {},
            "calls": [action("increment", json!([]))]
        });

        let duplicate = send(
            &router,
            &parent,
            &parent.token,
            vec![child.clone(), child.clone()],
        )
        .await?;
        assert_eq!(duplicate.status(), 419);
        assert_eq!(NESTING_CALLS.load(Relaxed), 0);

        let untouched = update(&router, &parent, vec![component(&parent, json!({}), json!([]))]).await?;
        let stub = untouched["components"][0]["effects"]["html"]
            .as_str()
            .ok_or("missing stub")?;
        assert!(stub.contains("<aside wire:id=\""));
        assert!(stub.contains("wire:key=\"bundle-child-0\"></aside>"));

        let result = update(
            &router,
            &parent,
            vec![
                child,
                component(&parent, json!({}), json!([action("hide", json!([]))])),
            ],
        )
        .await?;
        assert!(result["components"][0]["effects"].get("html").is_none());
        let next_child: Value = serde_json::from_str(
            result["components"][0]["snapshot"]
                .as_str()
                .ok_or("missing child snapshot")?,
        )?;
        assert_eq!(next_child["data"]["count"], 1);
        assert_eq!(NESTING_CALLS.load(Relaxed), 1);
        let parent_html = result["components"][1]["effects"]["html"]
            .as_str()
            .ok_or("missing parent HTML")?;
        let new_child: Value = serde_json::from_str(&attribute(parent_html, "wire:snapshot")?)?;
        assert_ne!(new_child["memo"]["id"], next_child["memo"]["id"]);
        assert_eq!(new_child["data"]["count"], 10);
        Ok(())
    })
}

#[test]
fn raw_updates_stock_csrf_and_action_shims() -> TestResult {
    oxwire::test::run(async {
        let router = router(Some(Policy::CheckParameter), false, false).await?;
        let page = page(&router, "/one/9", None).await?;
        let snapshot: Value = serde_json::from_str(&page.snapshot)?;
        assert_eq!(snapshot["data"], json!({ "amount": 4, "note": "" }));
        let invalid = component(&page, json!({}), json!([]));
        let denied = send(&router, &page, "not-the-session-token", vec![invalid]).await?;
        assert_eq!(denied.status(), 419);
        assert_eq!(
            denied
                .headers()
                .get("x-csrf-error")
                .and_then(|value| value.to_str().ok()),
            Some("token-mismatch")
        );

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
    })
}

#[test]
fn current_route_policy_rematch_and_redirect() -> TestResult {
    oxwire::test::run(async {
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
    })
}

#[test]
fn an_unlisted_middleware_does_not_run_on_replay() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let page = page(&router, "/unlisted?page=yes", None).await?;
        update(&router, &page, vec![component(&page, json!({}), json!([]))]).await?;
        Ok(())
    })
}

#[test]
fn a_snapshot_from_a_different_origin_is_rejected() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let page = page(&router, "/two", None).await?;
        let request = HttpRequest::post("http://different.app.test/oxwire/update")
            .header(header::COOKIE, &page.cookies)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-livewire", "1")
            .body(Body::from(
                json!({
                    "_token": page.token,
                    "components": [component(&page, json!({}), json!([]))],
                })
                .to_string(),
            ))?;
        assert_eq!(router.oneshot(request).await?.status(), 404);
        Ok(())
    })
}

#[test]
fn a_bundle_checks_both_original_routes() -> TestResult {
    oxwire::test::run(async {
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
    })
}

#[test]
fn headers_and_snapshot_failure_quota_precede_protocol_work() -> TestResult {
    oxwire::test::run(async {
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
    })
}

#[derive(Clone, Authenticatable)]
struct Member {
    id: i64,
    password: Option<PasswordHash>,
    remember_token: Option<RememberToken>,
}

struct Members;

impl UserProvider for Members {
    type User = Member;

    async fn find(&self, id: &i64) -> Result<Option<Member>> {
        Ok((*id == 1).then(member))
    }

    async fn find_for_login(&self, _: &str) -> Result<Option<Member>> {
        Ok(Some(member()))
    }

    async fn update_password(&self, _: &Member, _: &PasswordHash) -> Result<()> {
        Ok(())
    }

    async fn update_remember_token(&self, _: &Member, _: &str) -> Result<()> {
        Ok(())
    }
}

fn member() -> Member {
    Member {
        id: 1,
        password: None,
        remember_token: None,
    }
}

#[laravel::auth::page(login)]
async fn login_form() -> &'static str {
    "Log in"
}

async fn sign_in(auth: Auth<Member>) -> Result<laravel::http::Redirect> {
    auth.login(&member()).await?;
    Ok(laravel::http::Redirect::intended(login_form, ()))
}

fn auth_app(provider: OxwireServiceProvider) -> ApplicationBuilder {
    application(provider)
        .with_services(|services| {
            services.instance(Members);
        })
        .with_auth(|auth, _| {
            auth.discover(env!("CARGO_CRATE_NAME")).session::<Members>();
        })
        .with_routing(|routing, _| {
            routing.web(|routes| {
                routes.get("/login", login_form);
                routes.get("/test-sign-in", sign_in);
            });
        })
}

#[test]
fn native_authentication_redirects_like_the_real_route() -> TestResult {
    oxwire::test::run(async {
        let build = |protected| {
            auth_app(OxwireServiceProvider::default())
                .with_routing(move |routing, _| {
                    routing.web(move |routes| {
                        let route = routes.get("/private", || async { tag_page() });
                        if protected {
                            route.middleware(Authenticate);
                        }
                    });
                })
                .try_create()
        };
        let original = OxwireServiceProvider::router(build(false)?)
            .await
            .map_err(|error| error.to_string())?;
        let page = page(&original, "/private", None).await?;
        let current = OxwireServiceProvider::router(build(true)?)
            .await
            .map_err(|error| error.to_string())?;
        let direct = current
            .clone()
            .oneshot(HttpRequest::get(format!("{ORIGIN}/private")).body(Body::empty())?)
            .await?;
        let replay = send(
            &current,
            &page,
            &page.token,
            vec![component(&page, json!({}), json!([]))],
        )
        .await?;
        assert_eq!(direct.status(), 302);
        assert_eq!(replay.status(), direct.status());
        assert_eq!(
            replay.headers()[header::LOCATION],
            direct.headers()[header::LOCATION]
        );
        let intended = current
            .oneshot(
                HttpRequest::get(format!("{ORIGIN}/test-sign-in"))
                    .header(header::COOKIE, response_cookies(&replay))
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(intended.headers()[header::LOCATION], format!("{ORIGIN}/private"));
        Ok(())
    })
}

#[laravel::model::model]
struct Team {
    id: i64,
}

#[laravel::model::model]
struct Record {
    id: i64,
    team_id: i64,
    owner_id: i64,
    slug: String,
    #[belongs_to]
    team: laravel::model::BelongsTo<Team>,
}

struct MayEdit;

#[laravel::auth::policy]
impl MayEdit {
    fn edit(member: &Member, record: &Record) -> bool {
        member.id == record.owner_id
    }
}

async fn authorize_edit(request: &Request) -> Result<()> {
    let record = request.model::<Record>("record").await?;
    request.authorize(MayEdit::edit, &record).await
}

impl Middleware for MayEdit {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        authorize_edit(&request).await?;
        Ok(next.run(request).await)
    }
}

#[test]
fn model_binding_and_ownership_are_checked_again_on_replay() -> TestResult {
    oxwire::test::run(async {
        let provider = OxwireServiceProvider::default()
            .persistent_middleware([PersistentMiddleware::authorize::<MayEdit>(|request| {
                Box::pin(authorize_edit(request))
            })])
            .binding_scope(
                laravel::http::Method::GET,
                "/scoped/{team}/{record}",
                None,
                BindingScope::Scoped,
            )
            .binding_scope(
                laravel::http::Method::GET,
                "/unscoped/{team}/{record:slug}",
                None,
                BindingScope::Unscoped,
            );
        let app = auth_app(provider)
            .with_config(|config, _| {
                let mut connection = ConnectionConfig::new("sqlite::memory:");
                connection.max_connections = 1;
                config.database.default = "test".into();
                config.database.add_connection("test", connection);
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    let page = || async { tag_page() };
                    routes
                        .get("/default/{team}/{record:slug}", page)
                        .middleware(MayEdit);
                    routes.get("/plain/{team}/{record}", page).middleware(MayEdit);
                    routes
                        .get("/scoped/{team}/{record}", page)
                        .scope_bindings()
                        .middleware(MayEdit);
                    routes
                        .get("/unscoped/{team}/{record:slug}", page)
                        .without_scoped_bindings()
                        .middleware(MayEdit);
                });
            })
            .try_create()?;
        app.scope(async || -> Result<()> {
        db::query!("CREATE TABLE teams (id INTEGER PRIMARY KEY)").statement().await?;
        db::query!("CREATE TABLE records (id INTEGER PRIMARY KEY, team_id INTEGER NOT NULL, owner_id INTEGER NOT NULL, slug TEXT NOT NULL)").statement().await?;
        db::query!("INSERT INTO teams (id) VALUES (1), (2)").statement().await?;
        db::query!("INSERT INTO records (id, team_id, owner_id, slug) VALUES (9, 1, 1, 'first')").statement().await?;
        Ok(())
    }).await.map_err(|error| error.to_string())?;
        let router = OxwireServiceProvider::router(app.clone())
            .await
            .map_err(|error| error.to_string())?;
        let login = router
            .clone()
            .oneshot(HttpRequest::get(format!("{ORIGIN}/test-sign-in")).body(Body::empty())?)
            .await?;
        let session = response_cookies(&login);
        assert!(!session.is_empty(), "login did not issue a session cookie");
        let mut pages = Vec::new();
        for (path, status) in [
            ("/default/1/first", StatusCode::NOT_FOUND),
            ("/plain/1/9", StatusCode::OK),
            ("/scoped/1/9", StatusCode::NOT_FOUND),
            ("/unscoped/1/first", StatusCode::OK),
        ] {
            let page = page(&router, path, Some(&session)).await?;
            update(&router, &page, vec![component(&page, json!({}), json!([]))]).await?;
            pages.push((page, status));
        }

        app.scope(async || {
            db::query!("UPDATE records SET team_id = 2 WHERE id = 9")
                .statement()
                .await
        })
        .await
        .map_err(|error| error.to_string())?;
        for (page, status) in &pages {
            let response = send(
                &router,
                page,
                &page.token,
                vec![component(page, json!({}), json!([]))],
            )
            .await?;
            assert_eq!(response.status(), *status);
        }
        app.scope(async || {
            db::query!("UPDATE records SET owner_id = 2 WHERE id = 9")
                .statement()
                .await
        })
        .await
        .map_err(|error| error.to_string())?;
        let (page, _) = &pages[1];
        let response = send(
            &router,
            page,
            &page.token,
            vec![component(page, json!({}), json!([]))],
        )
        .await?;
        assert_eq!(response.status(), 403);
        Ok(())
    })
}

struct HeaderGuard;

impl laravel::auth::RequestGuard for HeaderGuard {
    type User = Member;

    async fn user(&self, request: &mut Request) -> Result<Option<Member>> {
        Ok((request.header("x-test-member") == Some("present")).then(member))
    }
}

struct RequireMember;

impl Middleware for RequireMember {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        require_member(&request).await?;
        Ok(next.run(request).await)
    }
}

async fn require_member(request: &Request) -> Result<()> {
    match request.user::<Member>().await? {
        Some(member) if member.id == 1 => Ok(()),
        _ => Err(laravel::abort(403)),
    }
}

#[test]
fn replayed_request_guard_supplies_the_principal_to_later_policies() -> TestResult {
    oxwire::test::run(async {
        let build = |protected| {
            let provider = OxwireServiceProvider::default().persistent_middleware([
                PersistentMiddleware::guard::<HeaderGuard>(),
                PersistentMiddleware::authorize::<RequireMember>(|request| Box::pin(require_member(request))),
            ]);
            auth_app(provider)
                .with_services(|services| {
                    services.instance(HeaderGuard);
                })
                .with_routing(move |routing, _| {
                    routing.web(move |routes| {
                        let route = routes.get("/guarded", || async { tag_page() });
                        if protected {
                            route
                                .middleware(Authenticate::via::<HeaderGuard>())
                                .middleware(RequireMember);
                        }
                    });
                })
                .try_create()
        };
        let original = OxwireServiceProvider::router(build(false)?)
            .await
            .map_err(|error| error.to_string())?;
        let page = page(&original, "/guarded", None).await?;
        let current = OxwireServiceProvider::router(build(true)?)
            .await
            .map_err(|error| error.to_string())?;
        let payload = vec![component(&page, json!({}), json!([]))];
        let denied = send(&current, &page, &page.token, payload.clone()).await?;
        assert_eq!(denied.status(), 302);

        let authenticated = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
            .header(header::COOKIE, &page.cookies)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-livewire", "1")
            .header("x-test-member", "present")
            .body(Body::from(
                json!({ "_token": page.token, "components": payload }).to_string(),
            ))?;
        assert_eq!(current.oneshot(authenticated).await?.status(), 200);
        Ok(())
    })
}

#[test]
fn lifecycle_callbacks_are_not_actions() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let page = page(&router, "/two", None).await?;
        for (method, status) in [("mount", 500), ("rendering", 500), ("note_changed", 419)] {
            let request = component(
                &page,
                json!({}),
                json!([{
                    "method": method, "params": [], "metadata": {}
                }]),
            );
            let response = send(&router, &page, &page.token, vec![request]).await?;
            assert_eq!(response.status(), status, "{method}");
        }
        Ok(())
    })
}

#[test]
fn session_properties_are_typed_and_isolated_between_browser_sessions() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let alice = page(&router, "/stored", None).await?;
        let bob = page(&router, "/stored", None).await?;

        let updated = send(
            &router,
            &alice,
            &alice.token,
            vec![component(
                &alice,
                json!({"bucket":"_token","order":"old","amount":42}),
                json!([]),
            )],
        )
        .await?;
        assert_eq!(updated.status(), 200);
        let alice_cookies = response_cookies(&updated);
        let remount = page(&router, "/stored?bucket=_token", Some(&alice_cookies)).await?;
        let snapshot: Value = serde_json::from_str(&remount.snapshot)?;
        assert_eq!(
            snapshot["data"],
            json!({"bucket":"_token","order":"old","amount":42})
        );
        assert_eq!(
            remount.token, alice.token,
            "property storage must not overwrite the CSRF token"
        );

        let remount_bob = page(&router, "/stored?bucket=_token", Some(&bob.cookies)).await?;
        let snapshot: Value = serde_json::from_str(&remount_bob.snapshot)?;
        assert_eq!(
            snapshot["data"],
            json!({"bucket":"_token","order":"new","amount":1})
        );

        let corrupt = page(&router, "/stored/corrupt", Some(&remount.cookies)).await?;
        let snapshot: Value = serde_json::from_str(&corrupt.snapshot)?;
        assert_eq!(snapshot["data"], json!({"bucket":"one","order":"old","amount":1}));
        Ok(())
    })
}

#[test]
fn child_mount_during_update_reads_referer_query() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let parent = page(&router, "/reveal?bucket=original", None).await?;
        let request = HttpRequest::post(format!("{ORIGIN}/oxwire/update?bucket=endpoint"))
            .header(header::COOKIE, &parent.cookies)
            .header(header::REFERER, format!("{ORIGIN}/reveal?bucket=referer"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-livewire", "1")
            .body(Body::from(
                json!({
                    "_token": parent.token,
                    "components": [component(&parent, json!({"show":true}), json!([]))]
                })
                .to_string(),
            ))?;
        let response = router.oneshot(request).await?;
        assert_eq!(response.status(), 200);
        let response: Value = serde_json::from_slice(&to_bytes(response.into_body(), 2_000_000).await?)?;
        let html = response["components"][0]["effects"]["html"]
            .as_str()
            .ok_or("missing child HTML")?;
        let child: Value = serde_json::from_str(&attribute(html, "wire:snapshot")?)?;
        assert_eq!(child["data"]["bucket"], "referer");
        let effects: Value = serde_json::from_str(&attribute(html, "wire:effects")?)?;
        assert_eq!(effects["url"]["bucket"]["use"], "replace");
        Ok(())
    })
}

#[test]
fn live_form_rules_see_siblings_and_keep_unrelated_errors() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let mut page = page(&router, "/confirm", None).await?;
        let result = update(
            &router,
            &page,
            vec![component(
                &page,
                json!({"form":{"email":"same"}}),
                json!([{"method":"seed_errors","params":[],"metadata":{}}]),
            )],
        )
        .await?;
        page.snapshot = result["components"][0]["snapshot"]
            .as_str()
            .ok_or("snapshot missing")?
            .into();

        let result = update(
            &router,
            &page,
            vec![component(
                &page,
                json!({"form.confirmation":"different"}),
                json!([{"method":"save","params":[],"metadata":{}}]),
            )],
        )
        .await?;
        page.snapshot = result["components"][0]["snapshot"]
            .as_str()
            .ok_or("snapshot missing")?
            .into();
        let snapshot: Value = serde_json::from_str(&page.snapshot)?;
        assert_eq!(snapshot["data"]["saved"], false);
        assert_eq!(
            snapshot["memo"]["errors"],
            json!({
                "form.confirmation":["The email confirmation must match."],
                "form.email":["An independent error."],
            })
        );
        assert!(
            result["components"][0]["effects"]["html"]
                .as_str()
                .is_some_and(|html| html.contains("The email confirmation must match."))
        );

        let result = update(
            &router,
            &page,
            vec![component(
                &page,
                json!({"form.confirmation":"same"}),
                json!([{"method":"save","params":[],"metadata":{}}]),
            )],
        )
        .await?;
        let snapshot: Value = serde_json::from_str(
            result["components"][0]["snapshot"]
                .as_str()
                .ok_or("snapshot missing")?,
        )?;
        assert_eq!(snapshot["data"]["saved"], true);
        assert_eq!(
            snapshot["memo"]["errors"],
            json!({"form.email":["An independent error."]})
        );
        Ok(())
    })
}

#[test]
fn computed_keys_scope_by_instance_or_component_share_and_expire() -> TestResult {
    oxwire::test::run(async {
        let app = application(OxwireServiceProvider::default())
            .with_env("CACHE_STORE", "memory")
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get("/cached", || async { oxwire::view("oxwire-test::cached", ()) });
                });
            })
            .try_create()?;
        let router = OxwireServiceProvider::router(app.clone())
            .await
            .map_err(|error| error.to_string())?;
        let mut alice = page(&router, "/cached?units=2", None).await?;
        let bob = page(&router, "/cached?units=9", None).await?;
        assert_ne!(
            alice.token, bob.token,
            "test mounts need independent web sessions"
        );

        let response = update(
            &router,
            &alice,
            vec![component(&alice, json!({"units":3}), json!([]))],
        )
        .await?;
        assert!(
            response["components"][0]["effects"]["html"]
                .as_str()
                .is_some_and(|html| html.contains(">2|2</div>"))
        );
        alice.snapshot = response["components"][0]["snapshot"]
            .as_str()
            .ok_or("snapshot missing")?
            .into();

        let response = update(&router, &bob, vec![component(&bob, json!({}), json!([]))]).await?;
        assert!(
            response["components"][0]["effects"]["html"]
                .as_str()
                .is_some_and(|html| html.contains(">9|2</div>"))
        );

        let response = update(
            &router,
            &alice,
            vec![component(
                &alice,
                json!({}),
                json!([{
                    "method":"wipe", "params":[], "metadata":{}
                }]),
            )],
        )
        .await?;
        assert!(
            response["components"][0]["effects"]["html"]
                .as_str()
                .is_some_and(|html| html.contains(">3|3</div>"))
        );

        app.travel(std::time::Duration::from_secs(6));
        let response = update(
            &router,
            &bob,
            vec![component(&bob, json!({"units":8}), json!([]))],
        )
        .await?;
        assert!(
            response["components"][0]["effects"]["html"]
                .as_str()
                .is_some_and(|html| html.contains(">8|8</div>"))
        );
        Ok(())
    })
}

#[oxwire::component(
    release = "2",
    template = "<div>{{ value }}<x-oxwire-json-child wire:key=\"child\" /></div>"
)]
#[isolate]
#[derive(Serialize, Deserialize)]
struct JsonPanel {
    value: i32,
    protected_calls: i32,
    listener_suffix: Option<bool>,
    listener_entries: Vec<Option<bool>>,
}

impl Default for JsonPanel {
    fn default() -> Self {
        Self {
            value: 0,
            protected_calls: 0,
            listener_suffix: Some(false),
            listener_entries: vec![None],
        }
    }
}

#[oxwire::component(template = "<span>child</span>")]
#[derive(Serialize, Deserialize, Default)]
struct JsonChild {}

async fn deny_action(_: &mut Cx) -> Result<bool> {
    Ok(false)
}

#[oxwire::actions]
impl JsonPanel {
    #[json]
    #[authorize(deny_action)]
    pub fn forbidden(&mut self, #[cx] cx: &mut Cx) {
        self.protected_calls += 1;
        if let Some(session) = cx.session() {
            session.put("forbidden_action_ran", true);
        }
    }

    #[authorize(deny_action)]
    pub fn forbidden_normal(&mut self) {
        self.protected_calls += 1;
    }

    #[async_action]
    pub fn add(&mut self, count: i32) -> i32 {
        self.value += count;
        self.value
    }

    #[json]
    pub fn internal_error(&mut self) -> Result<()> {
        Err(laravel::Error::msg("never return this message"))
    }

    #[json]
    pub fn not_found(&mut self) -> Result<()> {
        Err(laravel::abort(404))
    }

    #[json]
    pub async fn invalid(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        let form = ConfirmForm {
            email: "one@example.test".into(),
            confirmation: "other@example.test".into(),
        };
        cx.validate_only("confirmation", &form)
            .prefix("form")
            .await
            .map(|_| ())
    }

    #[renderless]
    pub fn session_side_effect(&mut self, #[cx] cx: &mut Cx) -> bool {
        cx.session()
            .and_then(|session| session.get("forbidden_action_ran"))
            .unwrap_or_default()
    }

    #[on("update.{value}")]
    pub fn listen(&mut self, amount: i32) {
        self.value += amount;
    }

    #[on("bound.{value}.{value}")]
    fn listen_bound(&mut self, amount: i32) {
        self.value += amount;
    }

    #[on("optional.{listener_suffix}")]
    fn listen_optional(&mut self) {}

    #[on("entry.{listener_entries.0}")]
    fn listen_entry(&mut self, amount: i32) {
        self.value += amount;
    }

    #[js]
    pub fn client_only(&self) -> &'static str {
        "return 7"
    }

    pub fn download(&mut self) -> Result<oxwire::Download> {
        Ok(oxwire::Download::new("bytes.bin", vec![0, 0xff]))
    }

    pub fn large_download(&mut self) -> oxwire::Download {
        oxwire::Download::new("large.bin", vec![0; 17])
    }

    pub fn flash(&mut self, #[cx] cx: &mut Cx, redirect: bool) {
        if let Some(session) = cx.session() {
            session.flash("notice", "saved");
        }
        if redirect {
            cx.redirect("/flash-status").navigate();
        }
    }
}

#[oxwire::component(
    template = r#"<section>{{ greeting }}|{{ amount }}</section><x-oxwire-layout-slot name="heading"><b>{{ greeting }}</b></x-oxwire-layout-slot>"#
)]
#[layout("oxwire-test::full-layout")]
#[title("A full page")]
#[derive(Serialize, Deserialize, Default)]
struct FullPagePanel {
    greeting: String,
    amount: i32,
}

#[derive(Clone)]
struct PageRecord(String);

impl laravel::routing::RouteModel for PageRecord {
    const PARAMETER: &'static str = "entry";
    type Key = String;

    async fn find(key: String) -> Result<Option<Self>> {
        Ok((key == "entry").then(|| Self("Hello".into())))
    }
}

#[oxwire::actions]
impl FullPagePanel {
    pub async fn mount(
        &mut self,
        #[route_model] entry: PageRecord,
        amount: i32,
        #[cx] cx: &mut Cx,
    ) -> Result<()> {
        if amount == 0 {
            cx.redirect("/two");
        }
        self.greeting = entry.0;
        self.amount = amount;
        Ok(())
    }

    pub fn back_to_self(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.redirect_page::<Self>(("entry", 4))?.navigate();
        Ok(())
    }

    pub fn language(&mut self) -> Option<String> {
        laravel::context::get_hidden("oxblade.locale")
    }
}

async fn effects_router() -> TestResult<axum::Router> {
    effects_router_with_render_on_redirect(false).await
}

async fn effects_router_with_render_on_redirect(render_on_redirect: bool) -> TestResult<axum::Router> {
    let app = application(OxwireServiceProvider::default())
        .with_config(move |config, _| {
            let config = config.section_mut::<oxwire::OxwireConfig>();
            config.max_download_bytes = 16;
            config.render_on_redirect = render_on_redirect;
        })
        .with_routing(|routing, _| {
            routing.web(|routes| {
                routes.get("/nullable-containers/{kind}", |request: Request| async move {
                    let make_object = request.route("kind") == Some("object");
                    oxwire::view(
                        "oxwire-test::nullable-containers",
                        json!({"make_object": make_object}),
                    )
                });
                routes.get("/actions", || async {
                    oxwire::view("oxwire-test::json-panel", ())
                });
                routes.get("/effect-sites", || async {
                    oxwire::view("oxwire-test::effect-sites", ())
                });
                routes
                    .get(
                        "/page/{entry}/{amount}",
                        oxwire::page::<FullPagePanel>().handler(),
                    )
                    .middleware(SetLocale);
                routes.get("/flash-status", |session: laravel::session::Session| async move {
                    session
                        .get::<String>("notice")
                        .unwrap_or_else(|| "missing".into())
                });
            });
        })
        .try_create()?;
    Ok(OxwireServiceProvider::router(app)
        .await
        .map_err(|error| error.to_string())?)
}

#[derive(Clone, Copy)]
struct SetLocale;

impl Middleware for SetLocale {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        oxblade_laravel::translation::set_locale("nl")?;
        Ok(next.run(request).await)
    }
}

fn action(method: &str, params: Value) -> Value {
    json!({"method": method, "params": params, "metadata": {}})
}

#[test]
fn bundled_json_errors_preserve_status_and_action_index() -> TestResult {
    oxwire::test::run(async {
        let router = effects_router().await?;
        let page = page(&router, "/actions", None).await?;
        let initial: Value = serde_json::from_str(&page.snapshot)?;
        assert_eq!(initial["memo"]["release"], "o5-a-2-p1");
        assert_eq!(initial["memo"]["isolate"], true);
        assert_eq!(
            initial["memo"]["json"],
            json!(["forbidden", "internal_error", "not_found", "invalid"])
        );
        assert_eq!(
            initial["memo"]["async"],
            json!(["forbidden", "add", "internal_error", "not_found", "invalid"])
        );
        assert!(initial["memo"]["kids"].is_object());
        let result = update(
            &router,
            &page,
            vec![component(
                &page,
                json!({}),
                json!([
                    action("add", json!([3])),
                    action("forbidden", json!([])),
                    action("internal_error", json!([])),
                    action("not_found", json!([])),
                    action("not_found", json!([1])),
                    action("invalid", json!([])),
                    action("session_side_effect", json!([])),
                    action("add", json!({"count": 2})),
                ]),
            )],
        )
        .await?;
        let result = &result["components"][0];
        let snapshot: Value = serde_json::from_str(result["snapshot"].as_str().ok_or("snapshot missing")?)?;
        assert_eq!(
            snapshot["data"],
            json!({"value": 5, "protected_calls": 0, "listener_suffix": false, "listener_entries": [[null], {"s":"arr"}]})
        );
        assert_eq!(snapshot["memo"]["kids"], initial["memo"]["kids"]);
        assert_eq!(snapshot["memo"]["children"], initial["memo"]["children"]);
        assert_eq!(snapshot["memo"]["errors"], json!([]));
        let effects = &result["effects"];
        assert_eq!(
            effects["returns"],
            json!([3, null, null, null, null, null, false, 5])
        );
        assert_eq!(
            effects["returnsMeta"],
            json!({
                "1": {"status": 403}, "2": {"status": 500},
                "3": {"status": 404},
                "4": {"status": 500},
                "5": {"errors": {"form.confirmation": ["The email confirmation must match."]}},
            })
        );
        assert!(!effects.as_object().ok_or("effects missing")?.contains_key("html"));
        assert_eq!(effects["js"]["client_only"], "return 7");

        for (method, status) in [
            ("add", 419),
            ("listen", 419),
            ("listen_bound", 419),
            ("client_only", 419),
            ("forbidden_normal", 403),
            ("large_download", 413),
        ] {
            let input = component(&page, json!({}), json!([action(method, json!([]))]));
            assert_eq!(
                send(&router, &page, &page.token, vec![input]).await?.status(),
                status,
                "{method}"
            );
        }
        Ok(())
    })
}

#[test]
fn persistence_rejects_signed_snapshots_from_both_intermediate_formats() -> TestResult {
    oxwire::test::run(async {
        let router = effects_router().await?;
        let page = page(&router, "/actions", None).await?;
        let keys = oxwire::SnapshotKeys::new(b"0123456789abcdef0123456789abcdef", &[])?;
        let snapshot = keys.verify(&page.snapshot)?;
        assert_eq!(snapshot.memo().release, "o5-a-2-p1");
        for release in ["o4-a-2-p1", "o5-a-2"] {
            let mut memo = snapshot.memo().clone();
            memo.release = release.to_owned();
            let signed = keys.sign(&memo, snapshot.child_hints(), snapshot.encoded_data())?;
            assert!(keys.verify(&signed).is_ok());
            let response = send(
                &router,
                &page,
                &page.token,
                vec![json!({"snapshot": signed, "updates": {}, "calls": []})],
            )
            .await?;
            assert_eq!(response.status().as_u16(), 419, "{release}");
        }
        Ok(())
    })
}

#[test]
fn listener_binding_and_download_effects() -> TestResult {
    oxwire::test::run(async {
        let router = effects_router().await?;
        let page = page(&router, "/actions", None).await?;
        let result = update(
            &router,
            &page,
            vec![component(
                &page,
                json!({}),
                json!([
                    action("__dispatch", json!(["update.0", {"amount": 4}])),
                    action("__dispatch", json!(["bound.4.4", [3]])),
                    action("download", json!([])),
                ]),
            )],
        )
        .await?;
        let effects = &result["components"][0]["effects"];
        assert_eq!(
            effects["download"],
            json!({"name":"bytes.bin", "contentType":"application/octet-stream", "content":"AP8="})
        );
        assert!(effects["html"].as_str().ok_or("no HTML")?.contains(">7"));
        let direct = component(&page, json!({}), json!([action("listen_bound", json!([3]))]));
        assert!(
            !send(&router, &page, &page.token, vec![direct])
                .await?
                .status()
                .is_success()
        );
        for (params, status) in [
            (json!(["unknown", []]), 500),
            (json!(["bound.0.1", [3]]), 500),
            (json!(["update.0", 1]), 404),
        ] {
            let input = component(&page, json!({}), json!([action("__dispatch", params)]));
            assert_eq!(
                send(&router, &page, &page.token, vec![input]).await?.status(),
                status
            );
        }
        Ok(())
    })
}

#[oxwire::component(template = "<div>{{ value }}</div>")]
#[derive(Serialize, Deserialize)]
struct NullableContainers {
    value: i32,
    collection: oxwire::Collection<Option<bool>>,
    dynamic: oxwire::PhpValue,
    nested: oxwire::PhpValue,
}

impl Default for NullableContainers {
    fn default() -> Self {
        let null = oxwire::PhpArray::from([oxwire::PhpValue::Null]);
        let mut object = oxwire::StdObject::default();
        object
            .fields_mut()
            .insert("items", oxwire::PhpValue::Array(null.clone()));
        Self {
            value: 0,
            collection: oxwire::Collection::new(oxwire::PhpArray::from([None])),
            dynamic: oxwire::PhpValue::Array(null),
            nested: oxwire::PhpValue::Object(object),
        }
    }
}

#[oxwire::actions]
impl NullableContainers {
    pub fn mount(&mut self, make_object: bool) {
        if make_object {
            let mut object = oxwire::StdObject::default();
            object.fields_mut().insert(0, oxwire::PhpValue::Null);
            self.dynamic = oxwire::PhpValue::Object(object);
        }
    }

    pub fn make_object(&mut self) {
        self.mount(true);
    }

    #[on("collection.{collection.0}")]
    fn collection_entry(&mut self, amount: i32) {
        self.value += amount;
    }

    #[on("dynamic.{dynamic.0}")]
    fn dynamic_entry(&mut self, amount: i32) {
        self.value += amount;
    }

    #[on("nested.{nested.items.0}")]
    fn nested_entry(&mut self, amount: i32) {
        self.value += amount;
    }
}

#[test]
fn event_placeholder_distinguishes_missing_properties_and_null_array_entries() -> TestResult {
    oxwire::test::run(async {
        let oracle: Value = serde_json::from_str(include_str!(
            "../../../conformance/native/event-placeholders/nullable.json"
        ))?;
        let router = effects_router().await?;
        let page = page(&router, "/actions", None).await?;
        let response = router
            .clone()
            .oneshot(HttpRequest::get(format!("{ORIGIN}/actions")).body(Body::empty())?)
            .await?;
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        let listeners: Value = serde_json::from_str(&attribute(&html, "wire:effects")?)?;
        for key in ["false_property", "null_entry"] {
            assert!(
                listeners["listeners"]
                    .as_array()
                    .ok_or("missing listeners")?
                    .contains(&oracle[key])
            );
        }
        let call = json!([action("__dispatch", json!([oracle["null_entry"], [3]]))]);
        let valid = component(&page, json!({}), call.clone());
        let result = update(&router, &page, vec![valid]).await?;
        assert!(
            result["components"][0]["effects"]["html"]
                .as_str()
                .ok_or("missing HTML")?
                .contains(">3")
        );
        for (case, input) in [
            ("null_property", json!({"listener_suffix": null})),
            ("missing_entry", json!({"listener_entries": []})),
        ] {
            let invalid = component(&page, input, call.clone());
            assert_eq!(oracle[case], Value::Null);
            assert_eq!(
                send(&router, &page, &page.token, vec![invalid]).await?.status(),
                500
            );
        }
        let url = "/nullable-containers/array";
        let mounted = self::page(&router, url, None).await?;
        let response = router
            .clone()
            .oneshot(HttpRequest::get(format!("{ORIGIN}{url}")).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), 200);
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        let effects: Value = serde_json::from_str(&attribute(&html, "wire:effects")?)?;
        for key in [
            "null_collection_entry",
            "null_dynamic_array_entry",
            "null_nested_array_entry",
        ] {
            assert!(
                effects["listeners"]
                    .as_array()
                    .ok_or("missing listeners")?
                    .contains(&oracle[key])
            );
            let calls = json!([action("__dispatch", json!([oracle[key], [4]]))]);
            let result = update(&router, &mounted, vec![component(&mounted, json!({}), calls)]).await?;
            assert!(
                result["components"][0]["effects"]["html"]
                    .as_str()
                    .ok_or("missing HTML")?
                    .contains(">4")
            );
        }
        assert_eq!(oracle["null_dynamic_object_property"], Value::Null);
        let response = router
            .clone()
            .oneshot(HttpRequest::get(format!("{ORIGIN}/nullable-containers/object")).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), 500);
        let input = component(
            &mounted,
            json!({}),
            json!([
                action("make_object", json!([])),
                action("__dispatch", json!([oracle["null_dynamic_array_entry"], [4]]))
            ]),
        );
        assert_eq!(
            send(&router, &mounted, &mounted.token, vec![input])
                .await?
                .status(),
            500
        );
        Ok(())
    })
}

#[test]
fn full_page_model_locale_layout_and_mount_redirect() -> TestResult {
    oxwire::test::run(async {
        let router = effects_router().await?;
        let path = "/page/entry/4";
        let response = router
            .clone()
            .oneshot(HttpRequest::get(format!("{ORIGIN}{path}")).body(Body::empty())?)
            .await?;
        assert_eq!(response.headers()[header::PRAGMA], "no-cache");
        let cookies = response_cookies(&response);
        let status = response.status();
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        assert_eq!(status, 200, "{html}");
        assert!(html.contains("<title>A full page</title>"), "{html}");
        assert!(html.contains("<header><b>Hello</b></header>"), "{html}");
        assert!(html.contains(">Hello|4</section>"), "{html}");
        let mounted = Page {
            cookies,
            token: attribute(&html, "data-csrf")?,
            snapshot: attribute(&html, "wire:snapshot")?,
        };
        let snapshot: Value = serde_json::from_str(&mounted.snapshot)?;
        assert_eq!(snapshot["memo"]["locale"], "nl");
        let updated = update(
            &router,
            &mounted,
            vec![component(
                &mounted,
                json!({}),
                json!([action("language", json!([]))]),
            )],
        )
        .await?;
        assert_eq!(updated["components"][0]["effects"]["returns"], json!(["nl"]));
        let moved = update(
            &router,
            &mounted,
            vec![component(
                &mounted,
                json!({}),
                json!([action("back_to_self", json!([]))]),
            )],
        )
        .await?;
        assert_eq!(
            moved["components"][0]["effects"]["redirect"],
            format!("{ORIGIN}{path}")
        );
        for (path, status) in [("/page/entry/0", 302), ("/page/missing/4", 404)] {
            let response = router
                .clone()
                .oneshot(HttpRequest::get(format!("{ORIGIN}{path}")).body(Body::empty())?)
                .await?;
            assert_eq!(response.status(), status);
            if status == 302 {
                assert_eq!(response.headers()[header::LOCATION], "/two");
            }
        }
        Ok(())
    })
}

#[test]
fn flash_is_kept_only_for_an_update_redirect() -> TestResult {
    oxwire::test::run(async {
        let router = effects_router().await?;
        for (redirect, text) in [(false, "missing"), (true, "saved")] {
            let mounted = page(&router, "/actions", None).await?;
            let response = send(
                &router,
                &mounted,
                &mounted.token,
                vec![component(
                    &mounted,
                    json!({}),
                    json!([action("flash", json!([redirect])),]),
                )],
            )
            .await?;
            assert_eq!(response.status(), 200);
            let cookies = response_cookies(&response);
            let result: Value = serde_json::from_slice(&to_bytes(response.into_body(), 2_000_000).await?)?;
            let effects = &result["components"][0]["effects"];
            if redirect {
                assert_eq!(effects["redirect"], "/flash-status");
                assert_eq!(effects["redirectUsingNavigate"], true);
                assert!(effects.get("html").is_none());
            } else {
                assert!(effects["html"].is_string());
            }
            let response = router
                .clone()
                .oneshot(
                    HttpRequest::get(format!("{ORIGIN}/flash-status"))
                        .header(header::COOKIE, cookies)
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(to_bytes(response.into_body(), 1024).await?, text);
        }
        Ok(())
    })
}

#[test]
fn redirect_can_keep_rendering_enabled() -> TestResult {
    oxwire::test::run(async {
        let router = effects_router_with_render_on_redirect(true).await?;
        let mounted = page(&router, "/actions", None).await?;
        let response = update(
            &router,
            &mounted,
            vec![component(
                &mounted,
                json!({}),
                json!([action("flash", json!([true])),]),
            )],
        )
        .await?;
        let effects = &response["components"][0]["effects"];
        assert_eq!(effects["redirect"], "/flash-status");
        assert!(effects["html"].is_string());
        Ok(())
    })
}

#[oxwire::component(template = r#"<div><span>{{ count }}</span>
@script<script>first({{ count }})</script>@endscript
@script<script>same()</script>@endscript
@script<script>same()</script>@endscript
@script('first')<script>explicit({{ count }})</script>@endscript
@script('first')<script>duplicate()</script>@endscript
@assets<meta name="effect-site" content="{{ count }}">@endassets
</div>"#)]
#[derive(Serialize, Deserialize, Default)]
struct EffectSites {
    count: u32,
}

#[test]
fn blade_effect_keys_follow_template_sites_not_rendered_bodies() -> TestResult {
    oxwire::test::run(async {
        let router = effects_router().await?;
        let response = router
            .clone()
            .oneshot(HttpRequest::get(format!("{ORIGIN}/effect-sites")).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        let cookies = response_cookies(&response);
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        assert_eq!(html.matches(r#"name="effect-site""#).count(), 1);
        let token = attribute(&html, "data-csrf")?;
        let mut pages = Vec::new();
        let mut snapshots = Vec::new();
        for (count, root) in html.split("<div ").skip(1).enumerate() {
            let snapshot = attribute(root, "wire:snapshot")?;
            let effects: Value = serde_json::from_str(&attribute(root, "wire:effects")?)?;
            let scripts = effects["scripts"].as_object().ok_or("missing scripts")?;
            assert_eq!(
                scripts.values().filter_map(Value::as_str).collect::<Vec<_>>(),
                [
                    format!("<script>first({count})</script>    "),
                    "<script>same()</script>    ".into(),
                    "<script>same()</script>    ".into(),
                    "<script>duplicate()</script>    ".into(),
                ]
            );
            let explicit = "key-a7937b64b8caa58f03721bb6bacf5c78cb235febe0e70b1b84cd99541461a08e";
            assert!(scripts.contains_key(explicit));
            let state: Value = serde_json::from_str(&snapshot)?;
            assert_eq!(
                state["memo"]["scripts"],
                json!(scripts.keys().collect::<Vec<_>>())
            );
            snapshots.push(state);
            pages.push(Page {
                snapshot,
                token: token.clone(),
                cookies: cookies.clone(),
            });
        }
        assert_eq!(pages.len(), 2);
        assert_ne!(snapshots[0]["memo"]["id"], snapshots[1]["memo"]["id"]);
        assert_eq!(snapshots[0]["memo"]["scripts"], snapshots[1]["memo"]["scripts"]);

        let result = update(
            &router,
            &pages[0],
            pages
                .iter()
                .map(|page| component(page, json!({"count": 2}), json!([])))
                .collect(),
        )
        .await?;
        assert_eq!(result["assets"], json!([]));
        let components = result["components"].as_array().ok_or("missing components")?;
        assert_eq!(components.len(), snapshots.len());
        for (component, before) in components.iter().zip(snapshots) {
            let effects = &component["effects"];
            assert!(effects["scripts"].is_null());
            assert!(
                effects["html"]
                    .as_str()
                    .ok_or("missing HTML")?
                    .contains(">2</span>")
            );
            let after: Value =
                serde_json::from_str(component["snapshot"].as_str().ok_or("missing snapshot")?)?;
            assert_eq!(after["memo"]["scripts"], before["memo"]["scripts"]);
            assert_eq!(after["memo"]["assets"], before["memo"]["assets"]);
        }
        Ok(())
    })
}

#[oxwire::component(template = r#"<main>
@if(mode == 'directive')
@oxwire('attribute-child', options)
@elseif(mode == 'tag')
<oxwire:attribute-child :label="options.label" data-template="owned" />
@elseif(mode == 'directive-dynamic')
@oxwire('dynamic-component', options)
@elseif(mode != 'defaults' && mode != '')
@component('oxwire-test::attribute-forwarder', {attributes: options, mode: mode})
@endcomponent
@elseif(mode == 'defaults')
<span {{ oxwireAttributes(options) }}>defaults</span>
@endif
</main>"#)]
#[derive(Serialize, Deserialize, Default)]
struct AttributeParent {
    mode: String,
    #[wire(leaf)]
    options: serde_json::Value,
}

#[oxwire::component(
    template = r#"<section {{ attributes }}><i {{ oxwireAttributes({class: 'default'}) }}>{{ label }}</i><small>{{ slot_sample ?? '' }}</small></section>"#
)]
#[derive(Serialize, Deserialize, Default)]
struct AttributeChild {
    label: String,
}

#[oxwire::component(template = "<section>other {{ label }}</section>")]
#[derive(Serialize, Deserialize, Default)]
struct AttributeOther {
    label: String,
}

#[test]
fn mount_attribute_names_cannot_come_from_hydrated_props() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let initial = page(&router, "/attribute-parent", None).await?;
        for mode in ["directive", "spread", "dynamic-spread", "tag"] {
            let input = component(
                &initial,
                json!({"mode":mode,"options":{"label":"declared"}}),
                json!([]),
            );
            let result = update(&router, &initial, vec![input]).await?;
            let html = result["components"][0]["effects"]["html"]
                .as_str()
                .ok_or("missing HTML")?;
            assert!(html.contains(">declared</i>"), "{html}");
            assert_eq!(
                html.matches(r#"data-template="owned""#).count(),
                if mode == "tag" { 2 } else { 0 }
            );
            if mode.ends_with("spread") {
                assert_eq!(html.matches(r#"title="local""#).count(), 2, "{html}");
                let snap: Value = serde_json::from_str(
                    result["components"][0]["snapshot"]
                        .as_str()
                        .ok_or("missing snapshot")?,
                )?;
                assert!(
                    snap["memo"]["kids"]
                        .get(oxwire::encode_child_key("mixed"))
                        .is_some(),
                    "{snap}"
                );
            }
        }
        for key in ["is", "Is", "IS", "iS"] {
            for mode in [
                "directive",
                "directive-dynamic",
                "dynamic-spread",
                "dynamic-only-spread",
            ] {
                let input = component(
                    &initial,
                    json!({"mode":mode,"options":{(key):"attribute-other","label":"declared"}}),
                    json!([]),
                );
                let response = send(&router, &initial, &initial.token, vec![input]).await?;
                assert_eq!(
                    response.status(),
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "{mode}: {key}"
                );
            }
        }
        // Persist the map in a normal update, then mount using that signed
        // parent state on the next request. The marker value is inert.
        for (key, valid_blade_name) in [
            ("data-update-uri", true),
            ("DATA-MODULE-URL", true),
            (" data-csrf", false),
            ("data-csrf\t", false),
            ("OnClick", true),
            ("wire:click", true),
            ("x-data", true),
            ("@saved", true),
            ("ｏnclick", true),
            ("data‐csrf", true),
            ("class=extra", false),
            ("class\"extra", false),
            ("class'extra", false),
            ("class>extra", false),
            ("class/extra", false),
            ("data-arbitrary", true),
            ("oxwire-static-attributes", true),
            ("oxwire-forwarded-attributes-0", true),
            ("class", true),
        ] {
            let input = component(&initial, json!({"options":{(key):"marker"}}), json!([]));
            let result = update(&router, &initial, vec![input]).await?;
            let mut hydrated = initial.clone();
            hydrated.snapshot = result["components"][0]["snapshot"]
                .as_str()
                .ok_or("missing snapshot")?
                .into();
            for mode in ["directive", "spread", "defaults"] {
                if mode == "defaults" && key == "class" {
                    continue;
                }
                let input = component(&hydrated, json!({"mode":mode}), json!([]));
                let response = send(&router, &hydrated, &hydrated.token, vec![input]).await?;
                // Blade rejects malformed bag names before Oxwire sees the
                // spread. Valid Blade names still hit Oxwire's mount policy.
                let expected = if mode == "spread" && !valid_blade_name {
                    StatusCode::INTERNAL_SERVER_ERROR
                } else {
                    StatusCode::UNPROCESSABLE_ENTITY
                };
                assert_eq!(response.status(), expected, "{mode}: {key}");
            }
        }
        Ok(())
    })
}

#[test]
fn registered_tag_namespaces_validate_forwarded_mount_props() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let initial = page(&router, "/attribute-parent", None).await?;

        for mode in [
            "spread",
            "dynamic-spread",
            "custom-bound",
            "custom-echo",
            "blade-only-bound",
            "blade-only-echo",
            "legacy-x-echo",
        ] {
            let mount = |options| component(&initial, json!({"mode":mode,"options":options}), json!([]));
            let result = update(&router, &initial, vec![mount(json!({"label":"declared"}))]).await?;
            let html = result["components"][0]["effects"]["html"]
                .as_str()
                .ok_or("missing HTML")?;
            assert!(html.contains(">declared</i>"), "{mode}: {html}");
            assert!(html.contains(r#"title="local""#), "{mode}: {html}");
            if mode == "custom-bound" {
                assert!(
                    html.contains("name=sample|type=slot") && html.contains("-->caption<!--"),
                    "{html}"
                );
            }

            let response = send(
                &router,
                &initial,
                &initial.token,
                vec![mount(json!({"label":"declared","title":"forwarded"}))],
            )
            .await?;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{mode}");
        }

        Ok(())
    })
}

#[test]
fn invalid_ordinary_blade_bags_return_generic_server_errors() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let initial = page(&router, "/attribute-parent", None).await?;
        let mount = |mode: &str| component(&initial, json!({"mode":mode,"options":{}}), json!([]));
        let result = update(&router, &initial, vec![mount("ordinary")]).await?;
        assert!(
            result["components"][0]["effects"]["html"]
                .as_str()
                .is_some_and(|html| html.contains("ordinary Blade component"))
        );

        for mode in ["ordinary-invalid-bound", "ordinary-invalid-echo"] {
            let mut request = update_request(&initial, &initial.token, vec![mount(mode)])?;
            request
                .headers_mut()
                .insert(header::ACCEPT, "application/json".parse()?);
            let response = router.clone().oneshot(request).await?;
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR, "{mode}");
            let body = to_bytes(response.into_body(), 2_000_000).await?;
            assert_eq!(
                serde_json::from_slice::<Value>(&body)?,
                json!({"message":"Server Error"})
            );
        }
        Ok(())
    })
}

#[test]
fn directive_generated_mounts_validate_recorded_spread_keys() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let initial = page(&router, "/attribute-parent", None).await?;
        let mount =
            |mode: &str, options| component(&initial, json!({"mode":mode,"options":options}), json!([]));

        for (mode, options) in [
            ("generated", json!({"label":"declared"})),
            ("generated-no-spread", json!({})),
            ("authored-no-spread", json!({})),
            ("tag", json!({"label":"declared"})),
        ] {
            let result = update(&router, &initial, vec![mount(mode, options)]).await?;
            let html = result["components"][0]["effects"]["html"]
                .as_str()
                .ok_or("missing HTML")?;
            assert!(html.contains(">declared</i>"), "{mode}: {html}");
            if mode == "tag" {
                assert!(html.contains(r#"data-template="owned""#), "{html}");
            }
            assert!(!html.contains("oxwire-forwarded-attributes"), "{mode}: {html}");
        }

        for mode in ["spread", "generated", "forge-spread-count"] {
            let options = json!({"label":"declared","title":"forwarded"});
            let mut request = update_request(&initial, &initial.token, vec![mount(mode, options)])?;
            request
                .headers_mut()
                .insert(header::ACCEPT, "application/json".parse()?);
            let response = router.clone().oneshot(request).await?;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{mode}");
            let body = to_bytes(response.into_body(), 2_000_000).await?;
            let diagnostic: Value = serde_json::from_slice(&body)?;
            assert_eq!(
                diagnostic["message"], "invalid Oxwire mount or default attribute name",
                "{mode}"
            );
        }

        let response = send(
            &router,
            &initial,
            &initial.token,
            vec![mount("non-native-bag", json!({}))],
        )
        .await?;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        Ok(())
    })
}

#[test]
fn template_code_cannot_supply_its_own_mount_attribute_provenance() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let initial = page(&router, "/attribute-parent", None).await?;
        for (mode, expected) in [
            ("forge-old-proof", StatusCode::INTERNAL_SERVER_ERROR),
            ("forge-old-forwarder", StatusCode::INTERNAL_SERVER_ERROR),
            ("forge-spread-count-helper", StatusCode::INTERNAL_SERVER_ERROR),
            ("forge-spread-keys", StatusCode::UNPROCESSABLE_ENTITY),
        ] {
            let input = component(
                &initial,
                json!({"mode":mode,"options":{"label":"declared","title":"forwarded"}}),
                json!([]),
            );
            let response = send(&router, &initial, &initial.token, vec![input]).await?;
            assert_eq!(response.status(), expected, "{mode}");
        }
        Ok(())
    })
}

async fn hydrate_attribute_defaults(
    router: &axum::Router,
    initial: &Page,
    options: Value,
) -> TestResult<Page> {
    let input = component(initial, json!({"options":options}), json!([]));
    let result = update(router, initial, vec![input]).await?;
    let mut hydrated = initial.clone();
    hydrated.snapshot = result["components"][0]["snapshot"]
        .as_str()
        .ok_or("missing snapshot")?
        .into();
    Ok(hydrated)
}

#[test]
fn nested_directive_rejects_non_object_options_from_hydrated_state() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let initial = page(&router, "/attribute-parent", None).await?;
        for options in [Value::Null, json!(42), json!(true), json!("marker"), json!([1])] {
            let hydrated = hydrate_attribute_defaults(&router, &initial, options.clone()).await?;
            let input = component(&hydrated, json!({"mode": "directive"}), json!([]));
            let response = send(&router, &hydrated, &hydrated.token, vec![input]).await?;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{options}");
            assert!(!response.headers().contains_key("x-livewire-stream"));
        }
        let hydrated = hydrate_attribute_defaults(&router, &initial, json!({"label": "valid"})).await?;
        let input = component(&hydrated, json!({"mode": "directive"}), json!([]));
        let result = update(&router, &hydrated, vec![input]).await?;
        assert!(
            result["components"][0]["effects"]["html"]
                .as_str()
                .is_some_and(|html| html.contains(">valid</i>"))
        );
        Ok(())
    })
}

#[test]
fn attribute_defaults_reject_hydrated_scalars() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let initial = page(&router, "/attribute-parent", None).await?;
        for options in [Value::Null, json!(42), json!(true), json!("marker")] {
            let hydrated = hydrate_attribute_defaults(&router, &initial, options.clone()).await?;
            let input = component(&hydrated, json!({"mode":"defaults"}), json!([]));
            let response = send(&router, &hydrated, &hydrated.token, vec![input]).await?;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{options}");
        }
        Ok(())
    })
}

#[test]
fn attribute_defaults_reject_hydrated_indexed_names() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let initial = page(&router, "/attribute-parent", None).await?;
        let hydrated = hydrate_attribute_defaults(&router, &initial, json!(["marker"])).await?;
        let input = component(&hydrated, json!({"mode":"defaults"}), json!([]));
        let response = send(&router, &hydrated, &hydrated.token, vec![input]).await?;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        Ok(())
    })
}

#[test]
fn attribute_defaults_accept_empty_containers_and_passive_map_entries_after_hydration() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let initial = page(&router, "/attribute-parent", None).await?;
        for (options, expected) in [
            (json!({}), "<span >defaults</span>"),
            (json!([]), "<span >defaults</span>"),
            (
                json!({"class":{"onClick":"marker"},"title":"safe"}),
                r#"<span title="safe">defaults</span>"#,
            ),
        ] {
            let hydrated = hydrate_attribute_defaults(&router, &initial, options.clone()).await?;
            let input = component(&hydrated, json!({"mode":"defaults"}), json!([]));
            let result = update(&router, &hydrated, vec![input]).await?;
            let html = result["components"][0]["effects"]["html"]
                .as_str()
                .ok_or("missing HTML")?;
            assert!(html.contains(expected), "{options}: {html}");
        }
        Ok(())
    })
}

#[oxwire::component(template = r#"<main>
@assets('first')<meta name="asset-first">@endassets
@if(modern)<oxwire:namespace-child :amount="5" class="wide" wire:model="text" wire:key="child">
<oxwire:slot name="heading">Heading</oxwire:slot>Body</oxwire:namespace-child><oxwire:namespace-child :amount="8" key="second" />
@else<x-oxwire-namespace-child :amount="5" class="wide" wire:model="text" wire:key="child">
<x-oxwire-slot name="heading">Heading</x-oxwire-slot>Body</x-oxwire-namespace-child><x-oxwire-namespace-child :amount="8" key="second" />
@endif
@assets('last')<meta name="asset-last">@endassets
</main>"#)]
#[derive(Serialize, Deserialize, Default)]
struct NamespaceParent {
    modern: bool,
    text: String,
}

#[oxwire::actions]
impl NamespaceParent {
    pub fn mount(&mut self, modern: bool) {
        self.modern = modern;
        self.text = "from parent".into();
    }
}

#[oxwire::component(view = "oxwire-test::namespace-child")]
#[derive(Serialize, Deserialize, Default)]
struct NamespaceChild {
    amount: i32,
    #[modelable]
    value: String,
    note: String,
}

impl oxwire::Hooks for NamespaceChild {
    fn updated(&mut self, path: &oxwire::Path<'_>, _: &mut Cx) -> Result<()> {
        if path.segments() == ["value"] {
            // Both writes have landed, but the modelable value is already restored.
            assert_eq!(self.note, "edited");
            assert_eq!(self.value, "parent");
        }
        Ok(())
    }
}

#[oxwire::actions]
impl NamespaceChild {
    pub async fn mount(&mut self) {
        tokio::task::yield_now().await;
    }
}

#[test]
fn namespace_tags_share_props_slots_keys_and_model_binding_and_finalize_in_dehydrate_order() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let router = &router;
        let read = |path: &'static str| async move {
            let request = HttpRequest::get(format!("{ORIGIN}{path}")).body(Body::empty())?;
            let response = router.clone().oneshot(request).await?;
            assert_eq!(response.status(), 200);
            let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
            assert!(!html.contains("oxwire-effect:"));
            assert!(html.contains("5|from parent|"));
            assert!(html.contains("8||"));
            assert!(html.contains(r#"class="wide""#));
            assert!(html.contains("Heading"));
            assert!(html.contains("Body"));
            let asset_at = |part| {
                html.find(&format!(r#"name="asset-{part}""#))
                    .unwrap_or_else(|| panic!("missing asset-{part}"))
            };
            assert!(
                asset_at("child") < asset_at("first") && asset_at("first") < asset_at("last"),
                "{html}"
            );
            assert_eq!(html.matches(r#"name="asset-child""#).count(), 1);
            let mut children = Vec::new();
            for section in html.split("<section ").skip(1) {
                let (section, _) = section.split_once("</section>").ok_or("section end")?;
                let stable = ["wire:snapshot", "wire:id"].into_iter().try_fold(
                    section.to_owned(),
                    |mut text, field| {
                        let pattern = format!(r#"{field}=""#);
                        let start = text.find(&pattern).ok_or("missing generated attribute")? + pattern.len();
                        let end = start + text[start..].find('"').ok_or("attribute end")?;
                        text.replace_range(start..end, "<generated>");
                        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(text)
                    },
                )?;
                let stable = stable.split("<!--[if ").fold(String::new(), |mut markup, part| {
                    // Slot pairing tokens incorporate random parent and child IDs.
                    // Compare the authenticated slot records below, and retain every
                    // other byte of the rendered child.
                    if let Some((_, rest)) = part.split_once("]><![endif]-->") {
                        markup.push_str(rest);
                    } else {
                        markup.push_str(part);
                    }
                    markup
                });
                let snapshot: Value = serde_json::from_str(&attribute(section, "wire:snapshot")?)?;
                let memo = &snapshot["memo"];
                children.push(json!({
                    "html": stable,
                    "data": snapshot["data"],
                    "attributes": memo["attributes"],
                    "bindings": memo["bindings"],
                    "key": memo["parent"][1],
                    "slots": memo["slots"].as_array().into_iter().flatten().map(|slot| {
                        json!([slot["name"], slot["content"]])
                    }).collect::<Vec<_>>(),
                }));
            }
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(children)
        };
        let modern = read("/namespace-new").await?;
        let legacy = read("/namespace-old").await?;
        assert_eq!(modern, legacy);
        assert_eq!(modern.len(), 2);
        assert_eq!(modern[0]["bindings"], json!({ "text": "value" }));
        assert_eq!(
            modern[0]["data"],
            json!({ "amount": 5, "value": "from parent", "note": "" })
        );
        assert_eq!(modern[0]["key"], json!(oxwire::encode_child_key("child")));
        assert_eq!(modern[1]["key"], json!(oxwire::encode_child_key("second")));
        Ok(())
    })
}

#[test]
fn sibling_edit_keeps_the_parent_seeded_modelable_value_in_a_bundle() -> TestResult {
    oxwire::test::run(async {
        let router = router(None, false, false).await?;
        let request = HttpRequest::get(format!("{ORIGIN}/namespace-new")).body(Body::empty())?;
        let response = router.clone().oneshot(request).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let cookies = response_cookies(&response);
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        let parent = Page {
            token: attribute(&html, "data-csrf")?,
            snapshot: attribute(&html, "wire:snapshot")?,
            cookies,
        };
        let (_, first_child) = html.split_once("<section ").ok_or("missing child")?;
        let child = Page {
            snapshot: attribute(first_child, "wire:snapshot")?,
            ..parent.clone()
        };

        // SupportAttributes dispatches the modelable finisher only for the
        // bound property. The later sibling finisher must not restore "browser".
        let result = update(
            &router,
            &parent,
            vec![
                component(&parent, json!({"text": "parent"}), json!([])),
                component(&child, json!({"value": "browser", "note": "edited"}), json!([])),
            ],
        )
        .await?;
        let snapshot: Value = serde_json::from_str(
            result["components"][1]["snapshot"]
                .as_str()
                .ok_or("missing child snapshot")?,
        )?;
        assert_eq!(
            snapshot["data"],
            json!({"amount": 5, "value": "parent", "note": "edited"})
        );
        Ok(())
    })
}

#[oxwire::component(view = "oxwire-test::stack-parent")]
#[derive(Serialize, Deserialize, Default)]
struct StackParent {}

#[oxwire::component(view = "oxwire-test::stack-child")]
#[derive(Serialize, Deserialize, Default)]
struct StackChild {
    label: String,
    count: u32,
}

#[oxwire::actions]
impl StackChild {
    fn mount(&mut self, label: String) {
        self.label = label;
    }

    pub fn increment(&mut self) {
        self.count += 1;
    }
}

#[oxwire::component(view = "oxwire-test::stack-leaf")]
#[derive(Serialize, Deserialize, Default)]
struct StackLeaf {
    label: String,
}

#[oxwire::actions]
impl StackLeaf {
    fn mount(&mut self, label: String) {
        self.label = label;
    }
}

#[oxwire::component(view = "oxwire-test::stack-lazy")]
#[derive(Serialize, Deserialize, Default)]
struct StackLazy {}

#[oxwire::actions]
impl StackLazy {
    fn placeholder() -> &'static str {
        "<section>lazy placeholder</section>"
    }
}

#[oxwire::component(view = "oxwire-test::stack-budget-child")]
#[derive(Serialize, Deserialize, Default)]
struct StackBudgetChild {
    count: u8,
}

static BUDGET_HOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[oxwire::actions]
impl StackBudgetChild {
    fn mount(&mut self, count: u8) {
        self.count = count;
    }
}

impl oxwire::Hooks for StackBudgetChild {
    fn rendered(&mut self, _: &str, _: &mut Cx) {
        BUDGET_HOOKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

async fn stack_router(iterations: usize) -> TestResult<axum::Router> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", ORIGIN)
        .with_env("APP_ENV", "production")
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_providers(move |providers| {
            providers.add(BladeServiceProvider::new(move |_| {
                let flip = Arc::new(AtomicBool::new(false));
                BladeEngine::new()
                    .options(
                        oxblade::engine::Options::default()
                            .with_limits(oxblade::engine::Limits::default().with_iterations(iterations)),
                    )
                    .extend(move |builder| {
                        let flip = flip.clone();
                        builder.helper(
                            "flip",
                            Arc::new(move |_| {
                                Ok(oxblade::value::Value::Bool(
                                    flip.fetch_xor(true, Ordering::Relaxed),
                                ))
                            }),
                        )
                    })
            }));
            providers.add(OxwireServiceProvider::default());
        })
        .with_views(|views, _| {
            views.namespace("oxwire-test", laravel::embed!("tests/views"));
        })
        .with_routing(|routing, _| {
            routing.web(|routes| {
                routes.get("/stacks", || async {
                    oxwire::view("oxwire-test::stack-page", ())
                });
                routes.get(
                    "/stacks-full",
                    oxwire::page::<StackParent>()
                        .layout("oxwire-test::stack-layout")
                        .handler(),
                );
                routes.get("/stacks-bare", || async {
                    laravel::view::view("oxwire-test::stack-page", ())
                });
                routes.get("/stacks-mismatch", || async {
                    oxwire::view("oxwire-test::stack-mismatch", ())
                });
                routes.get("/stacks-budget", || async {
                    oxwire::view("oxwire-test::stack-budget", json!({"first":1,"second":1}))
                });
            });
        })
        .try_create()?;
    Ok(OxwireServiceProvider::router(app)
        .await
        .map_err(|error| error.to_string())?)
}

async fn stack_response(router: &axum::Router, path: &str) -> TestResult<axum::response::Response> {
    Ok(router
        .clone()
        .oneshot(HttpRequest::get(format!("{ORIGIN}{path}")).body(Body::empty())?)
        .await?)
}

#[test]
fn page_stacks_follow_template_order_and_share_once_across_nested_components() -> TestResult {
    oxwire::test::run(async {
        let router = stack_router(100).await?;
        let response = stack_response(&router, "/stacks").await?;
        let status = response.status();
        let cookies = response_cookies(&response);
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        assert_eq!(status, StatusCode::OK, "{html}");
        let expected =
            "[prepend-two][prepend-one][before][after][child-one][push-once][child-two][leaf-one][leaf-two]";
        assert!(
            html.contains(&format!(r#"<output id="stacks">{expected}</output>"#)),
            "{html}"
        );
        let (_, after) = html
            .split_once(r#"<output id="after">"#)
            .ok_or("missing later yield")?;
        assert!(after.contains("[leaf-late]"), "{html}");
        assert_eq!(html.matches("<b>once body</b>").count(), 1);
        assert!(!html.contains("[lazy-mounted]"));
        assert!(html.contains("lazy placeholder"));

        let (_, article) = html.split_once("<article ").ok_or("missing child")?;
        let page = Page {
            token: attribute(&html, "data-csrf")?,
            snapshot: attribute(article, "wire:snapshot")?,
            cookies,
        };
        let result = update(
            &router,
            &page,
            vec![component(
                &page,
                json!({}),
                json!([action("increment", json!([]))]),
            )],
        )
        .await?;
        let update = result["components"][0]["effects"]["html"]
            .as_str()
            .ok_or("missing HTML")?;
        assert!(update.contains(">1</button>"), "{update}");
        assert!(!update.contains("[child-one]"));
        assert_eq!(result["assets"], json!([]));
        Ok(())
    })
}

#[test]
fn full_page_component_mounts_its_tree_before_the_layout() -> TestResult {
    oxwire::test::run(async {
        let router = stack_router(100).await?;
        let response = stack_response(&router, "/stacks-full").await?;
        let status = response.status();
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        assert_eq!(status, StatusCode::OK, "{html}");
        assert!(
            html.contains(
                "<head>[prepend-two][prepend-one][child-one][push-once][child-two][leaf-one][leaf-two]"
            ),
            "{html}"
        );
        assert_eq!(html.matches("<b>once body</b>").count(), 1);
        Ok(())
    })
}

#[test]
fn a_view_expression_is_evaluated_once() -> TestResult {
    oxwire::test::run(async {
        let router = stack_router(100).await?;
        let first = stack_response(&router, "/stacks-mismatch").await?;
        let second = stack_response(&router, "/stacks-mismatch").await?;
        assert_eq!(first.status(), StatusCode::OK);
        assert_eq!(second.status(), StatusCode::OK);
        let first = to_bytes(first.into_body(), 2_000_000).await?;
        let second = to_bytes(second.into_body(), 2_000_000).await?;
        let first = std::str::from_utf8(&first)?;
        let second = std::str::from_utf8(&second)?;
        assert!(first.contains(">old</i>"), "{first}");
        assert!(second.contains(">new</i>"), "{second}");
        Ok(())
    })
}

#[test]
fn an_unadmitted_view_cannot_mount() -> TestResult {
    oxwire::test::run(async {
        let router = stack_router(100).await?;
        let response = stack_response(&router, "/stacks-bare").await?;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        Ok(())
    })
}

#[test]
fn parent_and_child_spend_the_same_iteration_allowance() -> TestResult {
    oxwire::test::run(async {
        use std::sync::atomic::Ordering;
        let router = stack_router(1).await?;
        assert_eq!(
            stack_response(&router, "/stacks-budget").await?.status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert_eq!(BUDGET_HOOKS.load(Ordering::Relaxed), 1);
        Ok(())
    })
}

#[oxwire::component(template = r#"<aside>{{ count }}</aside>
<script>console.log("finder");</script>
<style>aside { color: red; }</style>"#)]
#[derive(Serialize, Deserialize, Default)]
struct FinderTarget {
    count: i32,
}

#[oxwire::component(
    template = r#"<main><oxwire:dynamic-component :is="'pages::old/⚡inbox'" /><oxwire:dynamic-component :is="'finder-fallback'" /></main>"#
)]
#[derive(Serialize, Deserialize, Default)]
struct FinderHost {}

#[test]
fn finder_names_are_consistent_in_dynamic_tags_named_pages_and_updates() -> TestResult {
    oxwire::test::run(async {
        let provider = OxwireServiceProvider::default()
            .resolve_missing_component(|_| None)
            .resolve_missing_component(|name| (name == "finder-fallback").then_some("finder-target"));
        let app = application(provider)
            .with_config(|config, _| {
                config
                    .section_mut::<oxwire::OxwireConfig>()
                    .component_aliases
                    .insert("pages::old.inbox".into(), "finder-target".into());
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get(
                        "/finder-host",
                        oxwire::page::<FinderHost>()
                            .layout("oxwire-test::lazy-layout")
                            .handler(),
                    );
                    routes.get(
                        "/finder-alias",
                        oxwire::page_named("pages::old/⚡inbox")
                            .layout("oxwire-test::lazy-layout")
                            .handler(),
                    );
                    routes.get(
                        "/finder-fallback",
                        oxwire::page_named("finder-fallback")
                            .layout("oxwire-test::lazy-layout")
                            .handler(),
                    );
                });
            })
            .try_create()?;
        let router = OxwireServiceProvider::router(app)
            .await
            .map_err(|error| error.to_string())?;
        let stylesheet = router
            .clone()
            .oneshot(
                HttpRequest::get(format!("{ORIGIN}/oxwire/css/pages---old--inbox.css")).body(Body::empty())?,
            )
            .await?;
        assert_eq!(stylesheet.status(), StatusCode::OK);
        let css = String::from_utf8(to_bytes(stylesheet.into_body(), 2_000_000).await?.to_vec())?;
        assert!(css.contains(r#"[wire\:name="pages::old.inbox"]"#), "{css}");

        let response = router
            .clone()
            .oneshot(HttpRequest::get(format!("{ORIGIN}/finder-host")).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        for (path, name) in [
            ("/finder-alias", "pages::old.inbox"),
            ("/finder-fallback", "finder-fallback"),
        ] {
            assert!(html.contains(&format!(r#"wire:name="{name}""#)), "{html}");
            let page = page(&router, path, None).await?;
            let initial: Value = serde_json::from_str(&page.snapshot)?;
            assert_eq!(initial["memo"]["name"], name);
            let result = update(
                &router,
                &page,
                vec![component(&page, json!({"count": 4}), json!([]))],
            )
            .await?;
            let snapshot: Value = serde_json::from_str(
                result["components"][0]["snapshot"]
                    .as_str()
                    .ok_or("missing snapshot")?,
            )?;
            assert_eq!(snapshot["memo"]["name"], name);
            assert_eq!(snapshot["data"]["count"], 4);
        }
        let old_page = page(&router, "/finder-alias", None).await?;
        let retargeted = application(OxwireServiceProvider::default())
            .with_config(|config, _| {
                config
                    .section_mut::<oxwire::OxwireConfig>()
                    .component_aliases
                    .insert("pages::old.inbox".into(), "bundle-child".into());
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get(
                        "/finder-alias",
                        oxwire::page_named("pages::old.inbox")
                            .layout("oxwire-test::lazy-layout")
                            .handler(),
                    );
                });
            })
            .try_create()?;
        let retargeted = OxwireServiceProvider::router(retargeted)
            .await
            .map_err(|error| error.to_string())?;
        // Same component release and state shape, but a different registered component.
        let result = send(
            &retargeted,
            &old_page,
            &old_page.token,
            vec![component(&old_page, json!({"count": 7}), json!([]))],
        )
        .await?;
        assert_eq!(result.status(), 419);
        Ok(())
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EmbeddedActor(&'static str);

impl oxwire::ReplayExtension for EmbeddedActor {}

#[derive(Clone)]
struct UnlistedContext;

struct ReadEmbedMount;

impl Middleware for ReadEmbedMount {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        assert_eq!(
            request.extension::<EmbeddedActor>(),
            Some(&EmbeddedActor("mount"))
        );
        assert!(request.extension::<UnlistedContext>().is_some());
        Ok(next.run(request).await)
    }
}

struct ReadEmbedReplay(bool);

impl PersistentPolicy for ReadEmbedReplay {
    async fn check(&self, request: &Request) -> Result<Option<Response>> {
        assert_eq!(request.method(), "GET");
        assert_eq!(request.path(), "/embedded");
        assert!(request.extension::<UnlistedContext>().is_none());
        let expected = self.0.then_some(&EmbeddedActor("update"));
        assert_eq!(request.extension::<EmbeddedActor>(), expected);
        Ok(None)
    }
}

#[oxwire::component(template = "<article>embedded</article>")]
#[derive(Serialize, Deserialize, Default)]
struct EmbeddedProbe {}

#[oxwire::actions]
impl EmbeddedProbe {
    pub async fn read(&mut self, #[cx] cx: &mut Cx) -> Result<String> {
        let axum::Extension(actor) = cx.extract::<axum::Extension<EmbeddedActor>>().await?;
        let _ = cx.extract::<axum::Extension<UnlistedContext>>().await?;
        Ok(actor.0.to_owned())
    }
}

#[test]
fn replay_projects_only_opted_in_extensions_from_the_actual_update() -> TestResult {
    oxwire::test::run(async {
        for enabled in [false, true] {
            let provider =
                OxwireServiceProvider::default().persistent_middleware([PersistentMiddleware::new::<
                    ReadEmbedMount,
                >(ReadEmbedReplay(
                    enabled,
                ))]);
            let provider = if enabled {
                provider.replay_extension::<EmbeddedActor>()
            } else {
                provider
            };
            let app = application(provider)
                .with_routing(|routes, _| {
                    routes.web(|routes| {
                        routes
                            .get(
                                "/embedded",
                                oxwire::page::<EmbeddedProbe>()
                                    .layout("oxwire-test::lazy-layout")
                                    .handler(),
                            )
                            .middleware(ReadEmbedMount);
                    });
                })
                .try_create()?;
            let router = OxwireServiceProvider::router(app)
                .await?
                .layer(axum::middleware::from_fn(
                    |mut request: axum::extract::Request, next: axum::middleware::Next| async move {
                        let stage = if request.method() == "GET" {
                            "mount"
                        } else {
                            "update"
                        };
                        request.extensions_mut().insert(EmbeddedActor(stage));
                        request.extensions_mut().insert(UnlistedContext);
                        next.run(request).await
                    },
                ));
            let page = page(&router, "/embedded", None).await?;
            let snapshot: Value = serde_json::from_str(&page.snapshot)?;
            assert_eq!(snapshot["data"], json!({}));
            let response = update(
                &router,
                &page,
                vec![component(&page, json!({}), json!([action("read", json!([]))]))],
            )
            .await?;
            assert_eq!(response["components"][0]["effects"]["returns"], json!(["update"]));
        }
        Ok(())
    })
}
