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

#[derive(Serialize, Deserialize, Default, Wire, oxwire::Rules)]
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

#[oxwire::component(template = "<div>{{ oxwire().personal() }}|{{ oxwire().shared() }}</div>")]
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

fn application(provider: OxwireServiceProvider) -> ApplicationBuilder {
    Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", ORIGIN)
        .with_env("APP_ENV", "production")
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(provider);
        })
        .with_views(|views, _| {
            views.namespace("oxwire-test", laravel::embed!("tests/views"));
        })
}

fn tag_page() -> laravel::view::View {
    laravel::view::view("oxwire-test::tag", ())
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
    let application = application(OxwireServiceProvider::default().persistent_middleware(configured))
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
                routes.get("/unlisted", page).middleware(Unlisted);
                if static_route {
                    routes.get("/one/9", page);
                }
                routes.get("/confirm", || async {
                    laravel::view::view("oxwire-test::confirm", ())
                });
                routes.get("/reveal", || async {
                    laravel::view::view("oxwire-test::reveal", ())
                });
                routes.get("/stored", || async {
                    laravel::view::view("oxwire-test::stored", ())
                });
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
                        Ok::<_, laravel::Error>(laravel::view::view("oxwire-test::stored", ()))
                    },
                );
                routes.get("/non-html", || async { Html::raw("<div>No component</div>") });
            });
        })
        .try_create()?;
    Ok(OxwireServiceProvider::router(application)
        .await
        .map_err(|error| error.to_string())?)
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
async fn an_unlisted_middleware_does_not_run_on_replay() -> TestResult {
    let router = router(None, false, false).await?;
    let page = page(&router, "/unlisted?page=yes", None).await?;
    update(&router, &page, vec![component(&page, json!({}), json!([]))]).await?;
    Ok(())
}

#[tokio::test]
async fn a_snapshot_from_a_different_origin_is_rejected() -> TestResult {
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

#[tokio::test]
async fn native_authentication_redirects_like_the_real_route() -> TestResult {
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

#[tokio::test]
async fn model_binding_and_ownership_are_checked_again_on_replay() -> TestResult {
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
}

struct HeaderGuard;

impl laravel::auth::RequestGuard for HeaderGuard {
    type User = Member;

    async fn user(&self, request: &Request) -> Result<Option<Member>> {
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

#[tokio::test]
async fn replayed_request_guard_supplies_the_principal_to_later_policies() -> TestResult {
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
}

#[tokio::test]
async fn lifecycle_callbacks_are_not_actions() -> TestResult {
    let router = router(None, false, false).await?;
    let page = page(&router, "/two", None).await?;
    for (method, status) in [("mount", 500), ("rendering", 419), ("note_changed", 419)] {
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
}

#[tokio::test]
async fn session_properties_are_typed_and_isolated_between_browser_sessions() -> TestResult {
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
}

#[tokio::test]
async fn child_mount_during_update_reads_referer_query() -> TestResult {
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
}

#[tokio::test]
async fn live_form_rules_see_siblings_and_keep_unrelated_errors() -> TestResult {
    let router = router(None, false, false).await?;
    let mut page = page(&router, "/confirm", None).await?;
    let result = update(
        &router,
        &page,
        vec![component(
            &page,
            json!({"form.email":"same"}),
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
}

#[tokio::test]
async fn computed_keys_scope_by_instance_or_component_share_and_expire() -> TestResult {
    let app = application(OxwireServiceProvider::default())
        .with_env("CACHE_STORE", "memory")
        .with_routing(|routing, _| {
            routing.web(|routes| {
                routes.get("/cached", || async {
                    laravel::view::view("oxwire-test::cached", ())
                });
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
}
