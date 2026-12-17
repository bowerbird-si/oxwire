//! Exercise the real session persistence, CSRF check, page rendering and replay router.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    body::{Body, to_bytes},
    http::{Request as HttpRequest, header},
};
use futures_util::StreamExt as _;
use laravel::{
    Application,
    auth::{Auth, Authenticatable, RememberToken, UserProvider},
    config::Env,
    hash::PasswordHash,
    http::{Middleware, Next, Request, Response},
    routing::CurrentRoute,
    session::Session,
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{
    BindMode, CaptureGuardContext, GuardCx, Hooks, Model, OxwireConfig, OxwireServiceProvider,
    PersistentMiddleware, WireModel, prelude::*,
};
use tower::ServiceExt as _;

const ORIGIN: &str = "http://app.test";
type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

static LOADS: AtomicUsize = AtomicUsize::new(0);
static BOOTS: AtomicUsize = AtomicUsize::new(0);

struct Project(u64);

impl WireModel for Project {
    type Key = u64;

    fn wire_key(&self) -> u64 {
        self.0
    }

    async fn load(key: u64) -> Result<Option<Self>> {
        LOADS.fetch_add(1, Ordering::SeqCst);
        Ok(Some(Self(key)))
    }
}

#[oxwire::component(guard = guards::project, template = "<div>Protected</div>")]
#[derive(Serialize, Deserialize, Default)]
struct Protected {
    project: Option<Model<Project>>,
}

impl Hooks for Protected {
    fn boot(&mut self, _: &mut Cx) -> Result<()> {
        BOOTS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Clone, Authenticatable)]
struct Member {
    id: u64,
    password: Option<PasswordHash>,
    remember_token: Option<RememberToken>,
}

fn member(id: u64) -> Member {
    Member {
        id,
        password: None,
        remember_token: None,
    }
}

struct Members;

impl UserProvider for Members {
    type User = Member;

    async fn find(&self, id: &u64) -> Result<Option<Member>> {
        Ok(Some(member(*id)))
    }
    async fn find_for_login(&self, _: &str) -> Result<Option<Member>> {
        Ok(Some(member(1)))
    }
    async fn update_password(&self, _: &Member, _: &PasswordHash) -> Result<()> {
        Ok(())
    }
    async fn update_remember_token(&self, _: &Member, _: &str) -> Result<()> {
        Ok(())
    }
}

struct ProjectPolicy;

#[laravel::auth::policy]
impl ProjectPolicy {
    fn view(user: &Member, key: Value) -> bool {
        user.id == 1 && key == json!(42)
    }
}

mod guards {
    use super::*;

    pub(super) async fn project(cx: &mut GuardCx) -> Result<()> {
        assert_eq!(cx.page_url(), format!("{ORIGIN}/protected"));
        // This is an extension installed by route middleware, including on the replay path.
        assert_eq!(
            cx.request().extension::<Tenant>().map(|t| t.0.as_str()),
            Some("one")
        );
        cx.require_auth::<Member>().await?;
        if cx.request().session()?.get::<bool>("revoked") == Some(true) {
            return Err(laravel::abort(403));
        }
        cx.authorize(ProjectPolicy::view, cx.key_of("project")?).await
    }
}

#[oxwire::component(template = "<div>Public</div>")]
#[derive(Serialize, Deserialize, Default)]
struct Public {}

// Do not mix startup shape discovery in parallel apps with a request's event trace.
static SHAPE_RECORDING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

static SHAPE_EVENTS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

fn shape_event(event: &'static str) {
    SHAPE_EVENTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(event);
}

fn take_shape_events() -> Vec<&'static str> {
    std::mem::take(
        &mut *SHAPE_EVENTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

#[derive(Deserialize, Serialize)]
#[serde(transparent)]
struct HandwrittenProject(oxwire::ModelKey<u64>);

impl Wire for HandwrittenProject {
    fn shape() -> oxwire::__private::Shape {
        shape_event("model_shape");
        oxwire::ModelKey::<u64>::shape()
    }

    fn read(&self, path: &[&str]) -> std::result::Result<Value, oxwire::PathError> {
        self.0.read(path)
    }

    fn edit(
        &self,
        _: &[&str],
        _: Option<Value>,
    ) -> std::result::Result<oxwire::__private::Edit<Self>, oxwire::PathError> {
        Err(oxwire::PathError::Protected)
    }
}

#[oxwire::component(guard = handwritten_project_guard, template = "<div>Handwritten project</div>")]
#[derive(Deserialize, Serialize, Default)]
struct ProjectProbe {
    project: Option<HandwrittenProject>,
}

async fn handwritten_project_guard(cx: &mut GuardCx) -> Result<()> {
    if cx.key_of("project")? != json!(42) || cx.request().session()?.get::<bool>("revoked") == Some(true) {
        return Err(laravel::abort(403));
    }
    Ok(())
}

#[derive(Deserialize, Serialize)]
struct Handwritten(u64);

impl Wire for Handwritten {
    fn shape() -> oxwire::__private::Shape {
        use oxwire::__private::{Leaf, Shape};

        shape_event("shape");
        Shape::Leaf(Leaf::Serde(|value| {
            shape_event("validator");
            value.as_str().is_some_and(|text| text.parse::<i64>().is_ok())
        }))
    }

    fn read(&self, path: &[&str]) -> std::result::Result<Value, oxwire::PathError> {
        oxwire::__private::leaf_get(self, path)
    }

    fn edit(
        &self,
        path: &[&str],
        value: Option<Value>,
    ) -> std::result::Result<oxwire::__private::Edit<Self>, oxwire::PathError> {
        oxwire::__private::leaf_edit(path, value, oxwire::__private::Leaf::Opaque)
    }
}

#[oxwire::component(guard = integer_guard, view = "security::guard-integer-island")]
#[derive(Deserialize, Serialize, Default)]
struct IntegerShapeProbe {
    value: Option<Handwritten>,
}

#[oxwire::component(template = r#"<main>
@if(mode == 'directive')
@oxwire('integer-shape-probe', {value: 7})
@elseif(mode == 'spread')
@component('security::guard-child-spread', {attributes: {value: 7}})
@endcomponent
@elseif(mode == 'resolver-directive')
@oxwire('resolved-shape-probe', {value: 7})
@elseif(mode == 'resolver-spread')
@component('security::guard-child-spread', {attributes: {value: 7}, resolved: true})
@endcomponent
@endif
</main>"#)]
#[derive(Deserialize, Serialize, Default)]
struct ChildShapeParent {
    mode: String,
}

impl Hooks for IntegerShapeProbe {
    fn boot(&mut self, _: &mut Cx) -> Result<()> {
        shape_event("boot");
        Ok(())
    }
}

async fn integer_guard(cx: &mut GuardCx) -> Result<()> {
    shape_event("guard");
    if cx.request().session()?.get::<bool>("revoked") == Some(true) {
        return Err(laravel::abort(403));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct IntegerRoute;

impl Middleware for IntegerRoute {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        shape_event("route");
        if request.session()?.get::<bool>("blocked") == Some(true) {
            return Err(laravel::abort(404));
        }
        Ok(next.run(request).await)
    }
}

#[derive(Clone)]
struct Tenant(String);

#[derive(Clone, Copy)]
struct ResolveTenant;

impl Middleware for ResolveTenant {
    async fn handle(&self, mut request: Request, next: Next) -> Result<Response> {
        let session = request.session()?;
        if session.get::<bool>("blocked") == Some(true) {
            return Err(laravel::abort(404));
        }
        let tenant = session.get("tenant").unwrap_or_else(|| "one".into());
        request.extensions_mut().insert(Tenant(tenant));
        Ok(next.run(request).await)
    }
}

#[laravel::auth::page(login)]
async fn login_form() -> &'static str {
    "Log in"
}

async fn protected() -> oxwire::PageView {
    oxwire::view("security::guard-context", ())
}

async fn plain() -> oxwire::PageView {
    oxwire::view("security::binding", ())
}

async fn login_one(auth: Auth<Member>, session: Session) -> Result<String> {
    auth.login(&member(1)).await?;
    Ok(session.token())
}

async fn login_two(auth: Auth<Member>, session: Session) -> Result<String> {
    auth.login(&member(2)).await?;
    Ok(session.token())
}

async fn logout(auth: Auth<Member>, session: Session) -> Result<String> {
    auth.logout().await?;
    Ok(session.token())
}

async fn boot_router(app: Application) -> Result<axum::Router> {
    let _recording = SHAPE_RECORDING.lock().await;
    OxwireServiceProvider::router(app).await
}

async fn router(
    mode: BindMode,
    driver: &str,
    barrier: Arc<tokio::sync::Barrier>,
) -> TestResult<axum::Router> {
    let provider = OxwireServiceProvider::default()
        .persistent_middleware([
            PersistentMiddleware::native(ResolveTenant),
            PersistentMiddleware::native(IntegerRoute),
        ])
        .resolve_missing_component(|name| {
            (name == "resolved-shape-probe").then(|| {
                shape_event("resolver");
                "integer-shape-probe"
            })
        })
        .binding_user::<Member>()
        .binding_tenant(|request| Ok(request.extension::<Tenant>().map(|t| t.0.clone())))
        .default_guard(|cx| {
            Box::pin(async move {
                if cx.request().session()?.get::<bool>("default_denied") == Some(true) {
                    return Err(laravel::abort(403));
                }
                Ok(())
            })
        });
    let provider = if mode == BindMode::Strict {
        provider.update_middleware(ResolveTenant)
    } else {
        provider
    };
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", ORIGIN)
        .with_env("APP_ENV", "production")
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_env("SESSION_DRIVER", driver)
        .with_env("SESSION_COOKIE", "oxwire_security")
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(provider);
        })
        .with_config(move |config, _| config.section_mut::<OxwireConfig>().bind = mode)
        .with_views(|views, _| {
            views.namespace("security", laravel::embed!("tests/views"));
        })
        .with_services(|services| {
            services.instance(Members);
        })
        .with_auth(|auth, _| {
            auth.discover(env!("CARGO_CRATE_NAME")).session::<Members>();
        })
        .with_routing(move |routing, _| {
            routing.web(move |routes| {
                routes
                    .get("/protected", protected)
                    .middleware(ResolveTenant)
                    .middleware(CaptureGuardContext);
                routes
                    .get("/handwritten-project", || async {
                        oxwire::view("security::guard-handwritten-model", ())
                    })
                    .middleware(CaptureGuardContext);
                routes
                    .get("/public", plain)
                    .middleware(ResolveTenant)
                    .middleware(CaptureGuardContext);
                routes
                    .get("/concurrent", move || {
                        let barrier = barrier.clone();
                        async move {
                            barrier.wait().await;
                            plain().await
                        }
                    })
                    .middleware(ResolveTenant)
                    .middleware(CaptureGuardContext);
                routes
                    .get(
                        "/full",
                        oxwire::page::<Public>()
                            .layout("security::guard-layout")
                            .handler(),
                    )
                    .middleware(ResolveTenant);
                routes
                    .get(
                        "/integer-shape",
                        oxwire::page::<IntegerShapeProbe>()
                            .layout("security::guard-layout")
                            .handler(),
                    )
                    .middleware(IntegerRoute);
                routes
                    .get(
                        "/child-shape",
                        oxwire::page::<ChildShapeParent>()
                            .layout("security::guard-layout")
                            .handler(),
                    )
                    .middleware(IntegerRoute);
                routes.get(
                    "/reactive-order",
                    oxwire::page::<OrderedReactiveParent>()
                        .layout("security::guard-layout")
                        .handler(),
                );
                routes.get("/login", login_form);
                routes.get("/as-one", login_one);
                routes.get("/as-two", login_two);
                routes.get("/logout", logout);
                routes.get("/seed", |session: Session| async move { session.token() });
                routes.get("/revoke", |session: Session| async move {
                    session.put("revoked", true);
                    session.token()
                });
                routes.get("/block", |session: Session| async move {
                    session.put("blocked", true);
                    session.token()
                });
                routes.get("/tenant", |session: Session| async move {
                    session.put("tenant", "two");
                    session.token()
                });
                routes.get("/default-deny", |session: Session| async move {
                    session.put("default_denied", true);
                    session.token()
                });
            });
        })
        .try_create()?;
    Ok(boot_router(app).await.map_err(|error| error.to_string())?)
}

async fn get(router: &axum::Router, path: &str, cookie: &str) -> TestResult<(u16, String, String)> {
    let response = get_raw(router, path, cookie).await?;
    let status = response.status().as_u16();
    let cookie = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok()?.split(';').next())
        .find(|cookie| cookie.starts_with("oxwire_security="))
        .unwrap_or(cookie)
        .to_owned();
    let body = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
    Ok((status, cookie, body))
}

async fn get_raw(router: &axum::Router, path: &str, cookie: &str) -> TestResult<axum::response::Response> {
    Ok(router
        .clone()
        .oneshot(
            HttpRequest::get(format!("{ORIGIN}{path}"))
                .header(header::COOKIE, cookie)
                .body(Body::empty())?,
        )
        .await?)
}

fn attribute(html: &str, name: &str) -> TestResult<String> {
    let (_, tail) = html
        .split_once(&format!("{name}=\""))
        .ok_or_else(|| format!("{name} missing from {html}"))?;
    let (value, _) = tail.split_once('"').ok_or("end of attribute")?;
    Ok(value
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&amp;", "&"))
}

async fn commit(router: &axum::Router, cookie: &str, token: &str, snapshot: &str) -> TestResult<u16> {
    commit_updates(router, cookie, token, snapshot, json!({})).await
}

async fn commit_updates(
    router: &axum::Router,
    cookie: &str,
    token: &str,
    snapshot: &str,
    updates: Value,
) -> TestResult<u16> {
    Ok(send_updates(router, cookie, token, snapshot, updates)
        .await?
        .status()
        .as_u16())
}

async fn send_updates(
    router: &axum::Router,
    cookie: &str,
    token: &str,
    snapshot: &str,
    updates: Value,
) -> TestResult<axum::response::Response> {
    let request = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-livewire", "1")
        .body(Body::from(
            json!({
                "_token": token,
                "components": [{ "snapshot": snapshot, "updates": updates, "calls": [] }],
            })
            .to_string(),
        ))?;
    Ok(router.clone().oneshot(request).await?)
}

#[test]
fn handwritten_wire_shape_and_validator_wait_for_binding_route_and_guard() -> TestResult {
    oxwire::test::run(async {
        let router = router(
            BindMode::Session,
            "memory",
            Arc::new(tokio::sync::Barrier::new(2)),
        )
        .await?;
        let _recording = SHAPE_RECORDING.lock().await;
        let (status, owner, html) = get(&router, "/integer-shape", "").await?;
        assert_eq!(status, 200, "{html}");
        let snapshot = attribute(&html, "wire:snapshot")?;
        let signed: Value = serde_json::from_str(&snapshot)?;
        assert_eq!(signed["memo"]["islands"][0]["name"], "shape");
        let (_, owner, token) = get(&router, "/seed", &owner).await?;
        let (_, other, other_token) = get(&router, "/seed", "").await?;
        let updates = json!({"value": "9223372036854775808"});
        take_shape_events();

        assert_eq!(
            commit_updates(&router, &other, &other_token, &snapshot, updates.clone()).await?,
            419
        );
        assert!(take_shape_events().is_empty());

        assert_eq!(
            commit_updates(&router, &owner, &token, &snapshot, updates.clone()).await?,
            419
        );
        assert_eq!(take_shape_events(), ["route", "guard", "shape", "validator"]);

        let (_, owner, token) = get(&router, "/revoke", &owner).await?;
        assert_eq!(
            commit_updates(&router, &owner, &token, &snapshot, updates.clone()).await?,
            403
        );
        assert_eq!(take_shape_events(), ["route", "guard"]);

        let (_, owner, token) = get(&router, "/block", &owner).await?;
        assert_eq!(
            commit_updates(&router, &owner, &token, &snapshot, updates).await?,
            404
        );
        assert_eq!(take_shape_events(), ["route"]);
        Ok(())
    })
}

#[test]
fn child_prop_discovery_waits_for_the_child_guard_before_calling_wire() -> TestResult {
    oxwire::test::run(async {
        let router = router(
            BindMode::Session,
            "memory",
            Arc::new(tokio::sync::Barrier::new(2)),
        )
        .await?;
        let _recording = SHAPE_RECORDING.lock().await;

        for mode in ["directive", "spread", "resolver-directive", "resolver-spread"] {
            let resolver_backed = mode.starts_with("resolver-");
            let fresh_prefix: &[_] = if resolver_backed {
                &["route", "resolver", "guard"]
            } else {
                &["route", "guard"]
            };
            let (status, owner, html) = get(&router, "/child-shape", "").await?;
            assert_eq!(status, 200, "{html}");
            let initial = attribute(&html, "wire:snapshot")?;
            let (_, owner, token) = get(&router, "/seed", &owner).await?;
            let show_child = json!({"mode": mode});
            take_shape_events();

            let response = send_updates(&router, &owner, &token, &initial, show_child.clone()).await?;
            let status = response.status();
            let body = to_bytes(response.into_body(), 2_000_000).await?;
            assert_eq!(status, 200, "{mode}: {}", String::from_utf8_lossy(&body));
            let mounted: Value = serde_json::from_slice(&body)?;
            let retained = mounted["components"][0]["snapshot"]
                .as_str()
                .ok_or("parent snapshot")?;
            let events = take_shape_events();
            assert!(events.starts_with(fresh_prefix), "{mode}: {events:?}");
            assert_eq!(
                events.iter().filter(|event| **event == "resolver").count(),
                usize::from(resolver_backed),
                "{mode}: {events:?}"
            );
            assert!(events.contains(&"shape"), "{mode}: {events:?}");

            let signed: Value = serde_json::from_str(retained)?;
            let (key, child) = signed["memo"]["kids"]
                .as_object()
                .and_then(|kids| kids.iter().next())
                .ok_or("signed child descriptor")?;
            let id = child["id"].as_str().ok_or("child id")?;
            let name = child["name"].as_str().ok_or("child name")?;
            let tag = child["tag"].as_str().ok_or("child tag")?;
            assert!(child.get("registration").is_none());
            assert_eq!(
                signed["memo"]["childRegistrations"][key].as_str(),
                resolver_backed.then_some("integer-shape-probe"),
            );
            let stub = format!(r#"<{tag} wire:id="{id}" wire:name="{name}" wire:key="{key}"></{tag}>"#);

            let (_, owner, token) = get(&router, "/revoke", &owner).await?;
            let response = send_updates(&router, &owner, &token, retained, json!({})).await?;
            assert_eq!(response.status(), 200, "{mode}");
            let body = to_bytes(response.into_body(), 2_000_000).await?;
            let result: Value = serde_json::from_slice(&body)?;
            let html = result["components"][0]["effects"]["html"]
                .as_str()
                .ok_or("retained HTML")?;
            assert!(html.contains(&stub), "{mode}: {html}");
            assert_eq!(take_shape_events(), ["route"], "{mode}: retained");
            let next: Value = serde_json::from_str(
                result["components"][0]["snapshot"]
                    .as_str()
                    .ok_or("retained snapshot")?,
            )?;
            assert_eq!(
                next["memo"]["childRegistrations"],
                signed["memo"]["childRegistrations"]
            );

            assert_eq!(
                commit_updates(&router, &owner, &token, &initial, show_child).await?,
                403,
                "{mode}"
            );
            assert_eq!(take_shape_events(), fresh_prefix, "{mode}: fresh");
        }
        Ok(())
    })
}

#[test]
fn handwritten_model_key_is_available_to_mount_and_update_guards() -> TestResult {
    oxwire::test::run(async {
        let router = router(
            BindMode::Session,
            "memory",
            Arc::new(tokio::sync::Barrier::new(2)),
        )
        .await?;
        let _recording = SHAPE_RECORDING.lock().await;
        take_shape_events();
        let (status, owner, html) = get(&router, "/handwritten-project", "").await?;
        assert_eq!(status, 200, "{html}");
        let snapshot = attribute(&html, "wire:snapshot")?;
        let token = attribute(&html, "data-csrf")?;
        let signed: Value = serde_json::from_str(&snapshot)?;
        assert_eq!(signed["data"]["project"][1]["s"], "mdl");
        assert_eq!(signed["data"]["project"][1]["key"], 42);
        assert_eq!(commit(&router, &owner, &token, &snapshot).await?, 200);
        assert!(take_shape_events().contains(&"model_shape"));

        let (_, owner, token) = get(&router, "/revoke", &owner).await?;
        assert_eq!(get(&router, "/handwritten-project", &owner).await?.0, 403);
        assert_eq!(commit(&router, &owner, &token, &snapshot).await?, 403);
        assert!(take_shape_events().is_empty());
        Ok(())
    })
}

#[test]
fn guards_stop_mount_and_update_before_hooks_and_models() -> TestResult {
    oxwire::test::run(async {
        let router = router(BindMode::Off, "memory", Arc::new(tokio::sync::Barrier::new(2))).await?;
        let guest = get_raw(&router, "/protected", "").await?;
        assert_eq!(guest.status(), 302);
        assert_eq!(guest.headers()[header::LOCATION], format!("{ORIGIN}/login"));
        let (_, two, _) = get(&router, "/as-two", "").await?;
        assert_eq!(get(&router, "/protected", &two).await?.0, 403);
        assert_eq!(BOOTS.load(Ordering::SeqCst), 0);
        assert_eq!(LOADS.load(Ordering::SeqCst), 0);

        let (_, one, _) = get(&router, "/as-one", "").await?;
        let (status, one, html) = get(&router, "/protected", &one).await?;
        assert_eq!(status, 200, "{html}");
        let snapshot = attribute(&html, "wire:snapshot")?;
        let token = attribute(&html, "data-csrf")?;
        assert_eq!(commit(&router, &one, &token, &snapshot).await?, 200);
        assert_eq!(BOOTS.load(Ordering::SeqCst), 2);
        assert_eq!(LOADS.load(Ordering::SeqCst), 1);

        let (_, one, token) = get(&router, "/revoke", &one).await?;
        assert_eq!(commit(&router, &one, &token, &snapshot).await?, 403);
        assert_eq!(BOOTS.load(Ordering::SeqCst), 2);
        assert_eq!(LOADS.load(Ordering::SeqCst), 1);
        let (_, one, token) = get(&router, "/block", &one).await?;
        assert_eq!(commit(&router, &one, &token, &snapshot).await?, 404);
        assert_eq!(BOOTS.load(Ordering::SeqCst), 2);

        let (_, cookie, _) = get(&router, "/default-deny", "").await?;
        assert_eq!(get(&router, "/public", &cookie).await?.0, 403);
        Ok(())
    })
}

#[test]
fn binding_survives_login_only_in_session_mode_and_expires_on_logout() -> TestResult {
    oxwire::test::run(async {
        for mode in [BindMode::Off, BindMode::Session, BindMode::Strict] {
            let router = router(mode, "memory", Arc::new(tokio::sync::Barrier::new(2))).await?;
            let (status, guest, html) = get(&router, "/public", "").await?;
            assert_eq!(status, 200, "{html}");
            let snapshot = attribute(&html, "wire:snapshot")?;
            let memo: Value = serde_json::from_str(&snapshot)?;
            assert_eq!(memo["memo"].get("bind").is_some(), mode != BindMode::Off);
            let (_, other, other_token) = get(&router, "/seed", "").await?;
            assert_eq!(
                commit(&router, &other, &other_token, &snapshot).await?,
                if mode == BindMode::Off { 200 } else { 419 }
            );
            let (_, one, token) = get(&router, "/as-one", &guest).await?;
            assert_ne!(guest, one);
            assert_ne!(attribute(&html, "data-csrf")?, token);
            assert_eq!(
                commit(&router, &one, &token, &snapshot).await?,
                if mode == BindMode::Strict { 419 } else { 200 }
            );

            let (_, one, html) = get(&router, "/public", &one).await?;
            let snapshot = attribute(&html, "wire:snapshot")?;
            let (_, switched_tenant, token) = get(&router, "/tenant", &one).await?;
            assert_eq!(
                commit(&router, &switched_tenant, &token, &snapshot).await?,
                if mode == BindMode::Strict { 419 } else { 200 }
            );
            let (_, switched_tenant, html) = get(&router, "/public", &switched_tenant).await?;
            let snapshot = attribute(&html, "wire:snapshot")?;
            let (_, two, token) = get(&router, "/as-two", &switched_tenant).await?;
            assert_eq!(
                commit(&router, &two, &token, &snapshot).await?,
                if mode == BindMode::Strict { 419 } else { 200 }
            );

            let (_, two, html) = get(&router, "/public", &two).await?;
            let snapshot = attribute(&html, "wire:snapshot")?;
            let (_, logged_out, token) = get(&router, "/logout", &two).await?;
            assert_eq!(
                commit(&router, &logged_out, &token, &snapshot).await?,
                if mode == BindMode::Off { 200 } else { 419 }
            );

            // A server-side session dropped at logout cannot recover its old binding,
            // even if the old cookie is retained and remounts obtain valid CSRF tokens.
            let (_, old_cookie, html) = get(&router, "/public", &two).await?;
            assert_eq!(
                commit(&router, &old_cookie, &attribute(&html, "data-csrf")?, &snapshot).await?,
                if mode == BindMode::Off { 200 } else { 419 }
            );
        }
        Ok(())
    })
}

#[test]
fn strict_full_page_uses_route_tenancy_without_capture_middleware() -> TestResult {
    oxwire::test::run(async {
        let router = router(BindMode::Strict, "memory", Arc::new(tokio::sync::Barrier::new(2))).await?;
        let (status, cookie, html) = get(&router, "/full", "").await?;
        assert_eq!(status, 200, "{html}");
        let snapshot = attribute(&html, "wire:snapshot")?;
        let token = attribute(&html, "data-csrf")?;
        assert_eq!(commit(&router, &cookie, &token, &snapshot).await?, 200);
        let (_, cookie, token) = get(&router, "/tenant", &cookie).await?;
        assert_eq!(commit(&router, &cookie, &token, &snapshot).await?, 419);
        Ok(())
    })
}

#[test]
fn concurrent_first_mounts_share_a_binding_in_both_session_drivers() -> TestResult {
    oxwire::test::run(async {
        for driver in ["memory", "cookie"] {
            for mode in [BindMode::Session, BindMode::Strict] {
                let router = router(mode, driver, Arc::new(tokio::sync::Barrier::new(2))).await?;
                let (_, cookie, token) = get(&router, "/seed", "").await?;
                let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    tokio::join!(
                        get(&router, "/concurrent", &cookie),
                        get(&router, "/concurrent", &cookie)
                    )
                })
                .await?;
                let (200, first_cookie, first_html) = first? else {
                    return Err("first mount denied".into());
                };
                let (200, second_cookie, second_html) = second? else {
                    return Err("second mount denied".into());
                };
                for html in [first_html, second_html] {
                    let snapshot = attribute(&html, "wire:snapshot")?;
                    for cookie in [&first_cookie, &second_cookie] {
                        assert_eq!(
                            commit(&router, cookie, &token, &snapshot).await?,
                            200,
                            "{driver} {mode:?}"
                        );
                    }
                }
            }
        }
        Ok(())
    })
}

static SCOPED_GUARDS: AtomicUsize = AtomicUsize::new(0);
static SCOPED_BOOTS: AtomicUsize = AtomicUsize::new(0);
static SCOPED_ACTIONS: AtomicUsize = AtomicUsize::new(0);
static SCOPED_LOADS: AtomicUsize = AtomicUsize::new(0);

struct TenantRecord(u64);

impl WireModel for TenantRecord {
    type Key = u64;

    fn wire_key(&self) -> u64 {
        self.0
    }

    async fn load(key: u64) -> Result<Option<Self>> {
        SCOPED_LOADS.fetch_add(1, Ordering::SeqCst);
        Ok(Some(Self(key)))
    }
}

async fn scoped_guard(_: &mut GuardCx) -> Result<()> {
    SCOPED_GUARDS.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

#[oxwire::component(template = "<div>Tenant editor</div>", guard = scoped_guard)]
#[derive(Serialize, Deserialize, Default)]
struct TenantEditor {}

impl Hooks for TenantEditor {
    fn boot(&mut self, _: &mut Cx) -> Result<()> {
        SCOPED_BOOTS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[oxwire::actions]
impl TenantEditor {
    pub fn edit(&mut self, row: Model<TenantRecord>, #[cx] cx: &mut Cx) -> Result<String> {
        SCOPED_ACTIONS.fetch_add(1, Ordering::SeqCst);
        let tenant: String = cx.route_arg("tenant")?;
        Ok(format!("{tenant}:{}", row.get()?.0))
    }
}

struct TenantMember;

impl Middleware for TenantMember {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if request.user::<Member>().await?.is_none_or(|user| user.id != 1)
            || !matches!(request.route("tenant"), Some("orchard" | "grove"))
        {
            return Err(laravel::abort(403));
        }
        Ok(next.run(request).await)
    }
}

struct TenantCanEdit;

impl Middleware for TenantCanEdit {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        // This member may edit Orchard but can only view Grove.
        if request.route("tenant") != Some("orchard") {
            return Err(laravel::abort(403));
        }
        Ok(next.run(request).await)
    }
}

async fn strict_update_pages(resolutions: Arc<AtomicUsize>) -> TestResult<axum::Router> {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", ORIGIN)
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_env("SESSION_DRIVER", "memory")
        .with_providers(move |providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(
                OxwireServiceProvider::default()
                    .binding_user::<Member>()
                    .update_route_parameter(move |request, name| {
                        resolutions.fetch_add(1, Ordering::SeqCst);
                        request.route(name).map(str::to_owned)
                    }),
            );
        })
        .with_config(|config, _| {
            let wire = config.section_mut::<OxwireConfig>();
            wire.update_uri = Some("/{tenant}/actions".into());
            wire.bind = BindMode::Strict;
        })
        .with_views(|views, _| {
            views.namespace("security", laravel::embed!("tests/views"));
        })
        .with_services(|services| {
            services.instance(Members);
        })
        .with_auth(|auth, _| {
            auth.discover(env!("CARGO_CRATE_NAME")).session::<Members>();
        })
        .with_routing(|routing, _| {
            routing.web(|routes| {
                for (path, mode) in [
                    ("/help", "plain"),
                    ("/component", "component"),
                    ("/scripts", "scripts"),
                    ("/config", "config"),
                    ("/pages/{tenant}/help", "component"),
                ] {
                    routes.get(path, move || async move {
                        oxwire::view("security::strict-update", json!({ "mode": mode }))
                    });
                }
                routes.get("/full", oxwire::page::<Public>().handler());
            });
        })
        .try_create()?;
    Ok(boot_router(app).await?)
}

#[test]
fn strict_update_url_is_only_resolved_when_the_page_uses_it() -> TestResult {
    oxwire::test::run(async {
        let resolutions = Arc::new(AtomicUsize::new(0));
        let router = strict_update_pages(resolutions.clone()).await?;

        let (status, _, body) = get(&router, "/help", "").await?;
        assert_eq!(status, 200);
        assert_eq!(
            body.trim(),
            "<!doctype html><html><head></head><body><p>Help</p></body></html>"
        );
        assert_eq!(resolutions.load(Ordering::SeqCst), 0);

        let (status, _, body) = get(&router, "/pages/orchard/help", "").await?;
        assert_eq!(status, 200);
        let snapshot: Value = serde_json::from_str(&attribute(&body, "wire:snapshot")?)?;
        assert_eq!(snapshot["memo"]["oxwireUpdatePath"], "/orchard/actions");
        assert_eq!(
            snapshot["memo"]["oxwireUpdateParams"],
            json!([["tenant", "orchard"]])
        );
        assert_eq!(
            attribute(&body, "data-update-uri")?,
            format!("{ORIGIN}/orchard/actions")
        );
        assert_eq!(resolutions.load(Ordering::SeqCst), 1);
        Ok(())
    })
}

#[test]
fn strict_pages_with_components_or_scripts_fail_closed_without_an_update_url() -> TestResult {
    oxwire::test::run(async {
        let resolutions = Arc::new(AtomicUsize::new(0));
        let router = strict_update_pages(resolutions.clone()).await?;

        for path in ["/component", "/scripts", "/config", "/full"] {
            let response = router
                .clone()
                .oneshot(
                    HttpRequest::get(format!("{ORIGIN}{path}"))
                        .header(header::ACCEPT, "application/json")
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(response.status().as_u16(), 500, "{path}");
            let body = to_bytes(response.into_body(), 2_000_000).await?;
            assert_eq!(
                serde_json::from_slice::<Value>(&body)?,
                json!({ "message": "Missing, invalid or shadowed Oxwire update URL" }),
                "{path}",
            );
        }
        assert_eq!(resolutions.load(Ordering::SeqCst), 4);
        Ok(())
    })
}

#[test]
fn strict_dynamic_route_rejects_cross_tenant_posts_and_mixed_bundles_before_loading() -> TestResult {
    oxwire::test::run(async {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", ORIGIN)
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_env("SESSION_COOKIE", "oxwire_security")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(
                    OxwireServiceProvider::default()
                        .binding_user::<Member>()
                        .binding_tenant(|request| Ok(request.route("tenant").map(str::to_owned)))
                        .update_route_parameter(|request, name| request.route(name).map(str::to_owned))
                        .update_middleware(TenantMember)
                        .persistent_middleware([
                            PersistentMiddleware::native(TenantMember),
                            PersistentMiddleware::native(TenantCanEdit),
                        ]),
                );
            })
            .with_config(|config, _| {
                let wire = config.section_mut::<OxwireConfig>();
                wire.update_uri = Some("/{tenant}/actions".into());
                wire.bind = BindMode::Strict;
            })
            .with_views(|views, _| {
                views.namespace("security", laravel::embed!("tests/views"));
            })
            .with_services(|services| {
                services.instance(Members);
            })
            .with_auth(|auth, _| {
                auth.discover(env!("CARGO_CRATE_NAME")).session::<Members>();
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get("/as-one", login_one);
                    routes
                        .get(
                            "/pages/edit/{tenant}",
                            oxwire::page::<TenantEditor>()
                                .layout("security::guard-layout")
                                .handler(),
                        )
                        .middleware(TenantMember)
                        .middleware(TenantCanEdit);
                    routes
                        .get(
                            "/pages/read/{tenant}",
                            oxwire::page::<Public>()
                                .layout("security::guard-layout")
                                .handler(),
                        )
                        .middleware(TenantMember);
                });
            })
            .try_create()?;
        let router = boot_router(app).await?;
        let (200, cookie, csrf) = get(&router, "/as-one", "").await? else {
            return Err("login failed".into());
        };
        let (200, _, editor) = get(&router, "/pages/edit/orchard", &cookie).await? else {
            return Err("editor mount failed".into());
        };
        assert_eq!(get(&router, "/pages/edit/grove", &cookie).await?.0, 403);
        let (200, _, reader) = get(&router, "/pages/read/grove", &cookie).await? else {
            return Err("reader mount failed".into());
        };
        let mounted = SCOPED_BOOTS.load(Ordering::SeqCst);
        let guarded = SCOPED_GUARDS.load(Ordering::SeqCst);
        assert!(guarded > 0);
        assert!(mounted > 0);
        let editor = json!({
            "snapshot": attribute(&editor, "wire:snapshot")?, "updates": {},
            "calls": [{"method": "edit", "params": [42]}],
        });
        let reader = json!({
            "snapshot": attribute(&reader, "wire:snapshot")?, "updates": {}, "calls": [],
        });
        for (tenant, bundle, expected) in [
            ("grove", vec![editor.clone()], 419),
            ("orchard", vec![editor.clone(), reader.clone()], 419),
            ("grove", vec![reader.clone(), editor.clone()], 419),
            ("grove", vec![reader], 200),
            ("orchard", vec![editor], 200),
        ] {
            let response = router
                .clone()
                .oneshot(
                    HttpRequest::post(format!("{ORIGIN}/{tenant}/actions"))
                        .header(header::COOKIE, &cookie)
                        .header(header::CONTENT_TYPE, "application/json")
                        .header("x-livewire", "1")
                        .body(Body::from(
                            json!({"_token": csrf, "components": bundle}).to_string(),
                        ))?,
                )
                .await?;
            assert_eq!(response.status().as_u16(), expected);
            if tenant == "orchard" && expected == 200 {
                let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 2_000_000).await?)?;
                assert_eq!(body["components"][0]["effects"]["returns"], json!(["orchard:42"]));
            } else {
                assert_eq!(SCOPED_GUARDS.load(Ordering::SeqCst), guarded);
                assert_eq!(SCOPED_BOOTS.load(Ordering::SeqCst), mounted);
                assert_eq!(SCOPED_ACTIONS.load(Ordering::SeqCst), 0);
                assert_eq!(SCOPED_LOADS.load(Ordering::SeqCst), 0);
            }
        }
        assert_eq!(SCOPED_GUARDS.load(Ordering::SeqCst), guarded + 1);
        assert!(SCOPED_BOOTS.load(Ordering::SeqCst) > mounted);
        assert_eq!(SCOPED_ACTIONS.load(Ordering::SeqCst), 1);
        assert_eq!(SCOPED_LOADS.load(Ordering::SeqCst), 1);
        Ok(())
    })
}

static SHARED_CALLBACKS: AtomicUsize = AtomicUsize::new(0);

async fn shared_guard(_: &mut GuardCx) -> Result<()> {
    SHARED_CALLBACKS.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

#[oxwire::component(template = "<div><span wire:stream=\"status\"></span></div>", guard = shared_guard)]
#[derive(Serialize, Deserialize, Default)]
struct SharedEditor {}

impl Hooks for SharedEditor {
    fn boot(&mut self, _: &mut Cx) -> Result<()> {
        SHARED_CALLBACKS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[oxwire::actions]
impl SharedEditor {
    pub async fn streamed(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        SHARED_CALLBACKS.fetch_add(1, Ordering::SeqCst);
        cx.stream("status").append("edited").await
    }
}

#[oxwire::component(lazy, template = "<div>Resumed</div>", guard = shared_guard)]
#[derive(Serialize, Deserialize, Default)]
struct SharedLazy {}

#[oxwire::actions]
impl SharedLazy {
    pub fn mount(&mut self) {
        SHARED_CALLBACKS.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Clone)]
struct TestResolvedRoute(CurrentRoute);

struct TestRouteMetadata;

impl Middleware for TestRouteMetadata {
    async fn handle(&self, mut request: Request, next: Next) -> Result<Response> {
        let real = request
            .current_route()
            .cloned()
            .ok_or_else(|| laravel::abort(500))?;
        if let Some(resolved) = request.extension::<TestResolvedRoute>().cloned() {
            request.extensions_mut().insert(resolved.0);
        }
        let mut response = next.run(request).await.into_http();
        response.extensions_mut().insert(TestResolvedRoute(real));
        Ok(Response::from_http(response))
    }
}

struct RecheckSharedPage;

impl Middleware for RecheckSharedPage {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if request.session()?.get::<bool>("shared_revoked") == Some(true) {
            return Err(laravel::abort(403));
        }
        Ok(next.run(request).await)
    }
}

#[test]
fn strict_shared_endpoint_preflights_every_component_before_guards_or_stream_frames() -> TestResult {
    oxwire::test::run(async {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", ORIGIN)
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_env("SESSION_COOKIE", "oxwire_security")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(
                    OxwireServiceProvider::default()
                        .binding_user::<Member>()
                        // Page tenants come from the matched route. The shared
                        // POST has its own trusted active tenant instead.
                        .binding_tenant(|request| {
                            Ok(Some(request.route("tenant").unwrap_or("orchard").into()))
                        })
                        .update_route_parameter(|_, _| Some("shared".into()))
                        .update_middleware(TestRouteMetadata)
                        .persistent_middleware([PersistentMiddleware::native(RecheckSharedPage)]),
                );
            })
            .with_config(|config, _| {
                let wire = config.section_mut::<OxwireConfig>();
                wire.update_uri = Some("/actions/{slot}".into());
                wire.bind = BindMode::Strict;
            })
            .with_views(|views, _| {
                views.namespace("security", laravel::embed!("tests/views"));
            })
            .with_services(|services| {
                services.instance(Members);
            })
            .with_auth(|auth, _| {
                auth.discover(env!("CARGO_CRATE_NAME")).session::<Members>();
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get("/as-one", login_one);
                    routes.get("/revoke-shared", |session: Session| async move {
                        session.put("shared_revoked", true);
                        session.token()
                    });
                    routes.get(
                        "/pages/{tenant}",
                        oxwire::page::<SharedEditor>()
                            .layout("security::guard-layout")
                            .handler(),
                    );
                    routes.get(
                        "/pages/lazy/{tenant}",
                        oxwire::page::<SharedLazy>()
                            .defer()
                            .layout("security::guard-layout")
                            .handler(),
                    );
                    routes
                        .get(
                            "/pages/restricted/{tenant}",
                            oxwire::page::<SharedEditor>()
                                .layout("security::guard-layout")
                                .handler(),
                        )
                        .middleware(RecheckSharedPage);
                });
            })
            .try_create()?;
        let router = boot_router(app).await?;
        let (200, cookie, csrf) = get(&router, "/as-one", "").await? else {
            return Err("login failed".into());
        };
        let open = async |path: &str| -> TestResult<String> {
            let (status, _, html) = get(&router, path, &cookie).await?;
            assert_eq!(status, 200, "{html}");
            Ok(html)
        };
        let editor = async |path: &str| -> TestResult<Value> {
            Ok(json!({
                "snapshot": attribute(&open(path).await?, "wire:snapshot")?, "updates": {},
                "calls": [{"method": "streamed", "params": []}],
            }))
        };
        let lazy = async |path: &str| -> TestResult<Value> {
            let html = open(path).await?;
            let directive = attribute(&html, "x-init")?;
            let argument = directive
                .strip_prefix("$wire.__lazyLoad('")
                .and_then(|value| value.strip_suffix("')"))
                .ok_or("missing lazy argument")?;
            Ok(json!({
                "snapshot": attribute(&html, "wire:snapshot")?, "updates": {},
                "calls": [{"method": "__lazyLoad", "params": [argument]}],
            }))
        };
        let orchard = editor("/pages/orchard").await?;
        let grove = editor("/pages/grove").await?;
        let restricted = editor("/pages/restricted/orchard").await?;
        let lazy_orchard = lazy("/pages/lazy/orchard").await?;
        let lazy_grove = lazy("/pages/lazy/grove").await?;
        assert_eq!(get(&router, "/revoke-shared", &cookie).await?.0, 200);
        let callbacks = SHARED_CALLBACKS.load(Ordering::SeqCst);

        let post = async |path: &str,
                          components: Vec<Value>,
                          route: Option<TestResolvedRoute>|
               -> TestResult<axum::response::Response> {
            let mut request = HttpRequest::post(format!("{ORIGIN}{path}"))
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-livewire", "1")
                .body(Body::from(
                    json!({"_token": csrf, "components": components}).to_string(),
                ))?;
            if let Some(route) = route {
                request.extensions_mut().insert(route);
            }
            Ok(router.clone().oneshot(request).await?)
        };
        for (path, components, expected) in [
            ("/actions/shared", vec![orchard.clone(), grove], 419),
            ("/actions/shared", vec![orchard.clone(), lazy_grove], 419),
            ("/actions/shared", vec![orchard.clone(), restricted], 403),
            ("/actions/Shared", vec![orchard.clone()], 419),
            ("/actions/%73hared", vec![orchard.clone()], 419),
            ("/actions/probe", vec![orchard.clone()], 419),
        ] {
            let response = post(path, components, None).await?;
            assert_eq!(response.status().as_u16(), expected, "{path}");
            assert!(!response.headers().contains_key("x-livewire-stream"));
            assert_eq!(SHARED_CALLBACKS.load(Ordering::SeqCst), callbacks, "{path}");
        }

        // Keep the signed URI and endpoint handler unchanged, but give
        // middleware's request a different resolved route parameter.
        let probe = post("/actions/probe", vec![orchard.clone()], None).await?;
        let resolved = probe
            .extensions()
            .get::<TestResolvedRoute>()
            .cloned()
            .ok_or("route not captured")?;
        assert_eq!(resolved.0.param("slot"), Some("probe"));
        let response = post("/actions/shared", vec![orchard.clone()], Some(resolved)).await?;
        assert_eq!(response.status().as_u16(), 419);
        assert!(!response.headers().contains_key("x-livewire-stream"));
        assert_eq!(SHARED_CALLBACKS.load(Ordering::SeqCst), callbacks);

        let response = post("/actions/shared", vec![lazy_orchard], None).await?;
        assert_eq!(response.status().as_u16(), 200);
        let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 2_000_000).await?)?;
        let snapshot: Value = serde_json::from_str(
            body["components"][0]["snapshot"]
                .as_str()
                .ok_or("missing snapshot")?,
        )?;
        assert_eq!(snapshot["memo"]["lazyLoaded"], true);
        let response = post("/actions/shared", vec![orchard], None).await?;
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.headers()["x-livewire-stream"], "1");
        let body = to_bytes(response.into_body(), 2_000_000).await?;
        assert!(String::from_utf8_lossy(&body).contains("edited"));
        assert!(SHARED_CALLBACKS.load(Ordering::SeqCst) > callbacks);
        Ok(())
    })
}

#[oxwire::component(template = "<div>{{ count }}</div>")]
#[derive(Serialize, Deserialize, Default)]
struct RewrittenUpdate {
    count: u32,
}

#[derive(Clone)]
struct CountReplay(Arc<AtomicUsize>);

impl Middleware for CountReplay {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(next.run(request).await)
    }
}

#[test]
fn rewriting_update_data_does_not_repeat_route_middleware() -> TestResult {
    oxwire::test::run(async {
        let count = Arc::new(AtomicUsize::new(0));
        let middleware = CountReplay(count.clone());
        let provider = OxwireServiceProvider::default()
            .persistent_middleware([PersistentMiddleware::native(middleware.clone())])
            .on_request(|_, input| {
                input.components[0].updates.insert("count".into(), json!(42));
                Ok(())
            });
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", ORIGIN)
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_env("SESSION_COOKIE", "oxwire_security")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(provider);
            })
            .with_views(|views, _| {
                views.namespace("security", laravel::embed!("tests/views"));
            })
            .with_routing(move |routing, _| {
                routing.web(move |routes| {
                    routes
                        .get(
                            "/rewritten",
                            oxwire::page::<RewrittenUpdate>()
                                .layout("security::guard-layout")
                                .handler(),
                        )
                        .middleware(middleware);
                    routes.get("/seed", |session: Session| async move { session.token() });
                });
            })
            .try_create()?;
        let router = boot_router(app).await.map_err(|error| error.to_string())?;
        let (_, cookie, _) = get(&router, "/seed", "").await?;
        let (status, cookie, html) = get(&router, "/rewritten", &cookie).await?;
        assert_eq!(status, 200, "{html}");
        let (_, cookie, csrf) = get(&router, "/seed", &cookie).await?;
        let snapshot = attribute(&html, "wire:snapshot")?;
        let before = count.load(Ordering::SeqCst);
        let request = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
            .header(header::COOKIE, cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-livewire", "1")
            .body(Body::from(
                json!({
                    "_token": csrf,
                    "components": [{ "snapshot": snapshot, "updates": {"count": 1}, "calls": [] }]
                })
                .to_string(),
            ))?;
        let response = router.oneshot(request).await?;
        let status = response.status().as_u16();
        let body = to_bytes(response.into_body(), 2_000_000).await?;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let body: Value = serde_json::from_slice(&body)?;
        let snapshot: Value = serde_json::from_str(
            body["components"][0]["snapshot"]
                .as_str()
                .ok_or("missing snapshot")?,
        )?;
        assert_eq!(snapshot["data"]["count"], 42);
        assert_eq!(count.load(Ordering::SeqCst) - before, 1);
        Ok(())
    })
}

#[oxwire::component(guard = order_guard, view = "security::guard-integer-island")]
#[derive(Serialize, Deserialize, Default)]
struct OrderedBundle {
    first: u32,
    second: u32,
}

async fn order_guard(cx: &mut GuardCx) -> Result<()> {
    let second = cx.page_url().ends_with("/second");
    shape_event(if second { "guard second" } else { "guard first" });
    if second && cx.request().session()?.get::<bool>("deny_second") == Some(true) {
        return Err(laravel::abort(403));
    }
    Ok(())
}

impl Hooks for OrderedBundle {
    fn hydrate(&mut self, _: &mut Cx) -> Result<()> {
        shape_event("hydrate");
        Ok(())
    }

    fn updating(&mut self, path: &oxwire::Path<'_>, _: &Value, _: &mut Cx) -> Result<()> {
        if path.segments() == ["first"] {
            assert_eq!((self.first, self.second), (0, 0));
            shape_event("updating first");
        } else {
            assert_eq!((self.first, self.second), (1, 0));
            shape_event("updating second");
        }
        Ok(())
    }

    fn updated(&mut self, path: &oxwire::Path<'_>, _: &mut Cx) -> Result<()> {
        assert_eq!((self.first, self.second), (1, 2));
        shape_event(if path.segments() == ["first"] {
            "updated first"
        } else {
            "updated second"
        });
        Ok(())
    }

    fn rendering(&mut self, _: &mut Cx) {
        shape_event("rendering");
    }

    fn rendered(&mut self, _: &str, _: &mut Cx) {
        shape_event("rendered");
    }

    fn dehydrate(&mut self, _: &mut Cx) {
        shape_event("dehydrate");
    }
}

static STREAM_ACTION_CONTINUE: tokio::sync::Notify = tokio::sync::Notify::const_new();

#[oxwire::actions]
impl OrderedBundle {
    pub async fn stream_save(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.stream("status").append("first frame").await?;
        STREAM_ACTION_CONTINUE.notified().await;
        self.first = 7;
        shape_event("stream action complete");
        Ok(())
    }

    pub fn save(&mut self) {
        assert_eq!((self.first, self.second), (1, 2));
        shape_event("save");
    }
}

#[derive(Clone, Copy)]
struct OrderGlobalMiddleware;

impl Middleware for OrderGlobalMiddleware {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if request.method() == "POST" {
            shape_event("global middleware");
        }
        Ok(next.run(request).await)
    }
}

#[derive(Clone, Copy)]
struct OrderUpdateMiddleware;

impl Middleware for OrderUpdateMiddleware {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        shape_event("update middleware");
        let response = next.run(request).await;
        if response.status().is_success() {
            shape_event("update middleware unwind");
        }
        Ok(response)
    }
}

#[derive(Clone, Copy)]
struct OrderReplay;

impl Middleware for OrderReplay {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if request.path().ends_with("/second") {
            shape_event("replay second");
            if request.session()?.get::<bool>("deny_replay") == Some(true) {
                return Err(laravel::abort(404));
            }
        } else {
            shape_event("replay first");
        }
        Ok(next.run(request).await)
    }
}

#[test]
fn bundle_checks_finish_before_request_hooks_then_components_run_sequentially() -> TestResult {
    oxwire::test::run(async {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", ORIGIN)
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_env("SESSION_COOKIE", "oxwire_security")
            .with_middleware(|global, _| {
                global.prepend(OrderGlobalMiddleware);
            })
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(
                    OxwireServiceProvider::default()
                        .resolve_missing_component(|name| {
                            (name == "resolved-ordered-bundle").then(|| {
                                shape_event("component resolver");
                                "ordered-bundle"
                            })
                        })
                        .binding_user::<Member>()
                        .binding_tenant(|request| {
                            shape_event(if request.method() == "POST" {
                                "bind update"
                            } else {
                                "bind page"
                            });
                            Ok(None)
                        })
                        .update_middleware(OrderUpdateMiddleware)
                        .persistent_middleware([PersistentMiddleware::native(OrderReplay)])
                        .on_request(|_, _| {
                            shape_event("request");
                            Ok(())
                        })
                        .on_response(|payload| {
                            let signed = payload["components"][0]["snapshot"]
                                .as_str()
                                .expect("signed snapshot");
                            let snapshot: Value = serde_json::from_str(signed).expect("snapshot JSON");
                            assert!(snapshot["checksum"].is_string());
                            assert_eq!(snapshot["data"]["first"], 7);
                            shape_event("response hook");
                            payload["hook"] = json!("after signing");
                            Ok(())
                        }),
                );
            })
            .with_config(|config, _| config.section_mut::<OxwireConfig>().bind = BindMode::Strict)
            .with_auth(|auth, _| {
                auth.discover(env!("CARGO_CRATE_NAME")).session::<Members>();
            })
            .with_services(|services| {
                services.instance(Members);
            })
            .with_views(|views, _| {
                views.namespace("security", laravel::embed!("tests/views"));
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes
                        .get(
                            "/order/first",
                            oxwire::page::<OrderedBundle>()
                                .layout("security::guard-layout")
                                .handler(),
                        )
                        .middleware(OrderReplay);
                    routes
                        .get(
                            "/order/second",
                            oxwire::page_named("resolved-ordered-bundle")
                                .layout("security::guard-layout")
                                .handler(),
                        )
                        .middleware(OrderReplay);
                    routes.get("/deny-second", |session: Session| async move {
                        session.put("deny_second", true);
                        session.token()
                    });
                    routes.get("/deny-replay", |session: Session| async move {
                        session.put("deny_replay", true);
                        session.token()
                    });
                });
            })
            .try_create()?;
        let router = boot_router(app).await?;
        let _recording = SHAPE_RECORDING.lock().await;
        let mount = async |path, cookie| -> TestResult<_> {
            let (status, cookie, html) = get(&router, path, cookie).await?;
            assert_eq!(status, 200, "{html}");
            Ok((cookie, attribute(&html, "wire:snapshot")?))
        };
        let (cookie, first) = mount("/order/first", "").await?;
        let (cookie, second) = mount("/order/second", &cookie).await?;
        let (_, other) = mount("/order/second", "").await?;
        assert_eq!(
            serde_json::from_str::<Value>(&other)?["memo"]["name"],
            "resolved-ordered-bundle"
        );
        let (_, cookie, csrf) = get(&router, "/deny-second", &cookie).await?;
        take_shape_events();

        // A matched update rejected at ingress still enters prepended global middleware.
        let missing_header = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))?;
        assert_eq!(router.clone().oneshot(missing_header).await?.status(), 404);
        assert_eq!(take_shape_events(), ["global middleware"]);

        let post = async |second: &str, updates: Value, calls: Value| -> TestResult<u16> {
            let request = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-livewire", "1")
                .body(Body::from(json!({
                    "_token": csrf,
                    "components": [
                        {"snapshot": first, "updates": {"first": 1, "second": 2}, "calls": [{"method": "save", "params": []}]},
                        {"snapshot": second, "updates": updates, "calls": calls},
                    ]
                }).to_string()))?;
            Ok(router.clone().oneshot(request).await?.status().as_u16())
        };
        let preflight = [
            "global middleware",
            "update middleware",
            "component resolver",
            "bind update",
            "bind update",
            "global middleware",
            "replay first",
            "bind page",
            "global middleware",
            "replay second",
            "bind page",
        ];
        let missing_load = json!([{
            "method": "__lazyLoadIsland",
            "params": [],
            "metadata": {"island": {"name": "shape", "mode": "morph"}}
        }]);

        // Resolution of the authenticated name precedes POST binding. #50
        // still checks the entire bundle's binding before any page replay.
        assert_eq!(post(&other, json!({}), json!([])).await?, 419);
        assert_eq!(take_shape_events(), preflight[..5]);
        // The eager island has no lazy grant. Both routes were already replayed,
        // but the request hook and all component callbacks are still untouched.
        assert_eq!(post(&second, json!({}), missing_load.clone()).await?, 419);
        assert_eq!(take_shape_events(), preflight);
        // Built-in, callback-free integer checks follow the request hook.
        assert_eq!(
            post(&second, json!({"first": u64::MAX.to_string()}), json!([])).await?,
            419
        );
        assert_eq!(take_shape_events(), [preflight.as_slice(), &["request"]].concat());

        assert_eq!(post(&second, json!({}), json!([])).await?, 403);
        assert_eq!(
            take_shape_events(),
            [
                preflight.as_slice(),
                &[
                    "request",
                    "guard first",
                    "hydrate",
                    "updating first",
                    "updating second",
                    "updated first",
                    "updated second",
                    "save",
                    "rendering",
                    "rendered",
                    "dehydrate",
                    "guard second",
                ]
            ]
            .concat()
        );

        let request = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
            .header(header::COOKIE, &cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-livewire", "1")
            .body(Body::from(
                json!({
                    "_token": csrf,
                    "components": [{"snapshot": first, "updates": {},
                        "calls": [{"method": "stream_save", "params": []}]}]
                })
                .to_string(),
            ))?;
        let response =
            tokio::time::timeout(std::time::Duration::from_secs(5), router.clone().oneshot(request))
                .await??;
        assert_eq!(response.headers()["x-livewire-stream"], "1");
        let mut frames = response.into_body().into_data_stream();
        let first_frame = tokio::time::timeout(std::time::Duration::from_secs(5), frames.next())
            .await?
            .ok_or("missing stream frame")??;
        let frame: Value = serde_json::from_slice(&first_frame)?;
        assert_eq!(frame["stream"], true);
        assert!(String::from_utf8_lossy(&first_frame).contains("first frame"));
        let events = take_shape_events();
        assert_eq!(events.last(), Some(&"hydrate"));

        STREAM_ACTION_CONTINUE.notify_one();
        let tail = tokio::time::timeout(std::time::Duration::from_secs(5), frames.next())
            .await?
            .ok_or("missing stream tail")??;
        assert_eq!(serde_json::from_slice::<Value>(&tail)?["hook"], "after signing");
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(5), frames.next())
                .await?
                .is_none()
        );
        assert_eq!(
            take_shape_events(),
            [
                "stream action complete",
                "rendering",
                "rendered",
                "dehydrate",
                "response hook",
                "update middleware unwind"
            ]
        );

        // With both checks denying, the replay error wins over the island error.
        assert_eq!(get(&router, "/deny-replay", &cookie).await?.0, 200);
        assert_eq!(post(&second, json!({}), missing_load).await?, 404);
        assert_eq!(take_shape_events(), preflight[..10]);
        Ok(())
    })
}

#[oxwire::component(template = r#"<div>
    <oxwire:ordered-reactive-child :seed="seed" />
    <oxwire:ordered-collection-child :items="items" />
    <oxwire:ordered-lazy-child defer.bundle :seed="seed" />
</div>"#)]
#[derive(Serialize, Deserialize)]
struct OrderedReactiveParent {
    seed: u32,
    items: Vec<u32>,
}

impl Default for OrderedReactiveParent {
    fn default() -> Self {
        Self {
            seed: 0,
            items: vec![1, 2],
        }
    }
}

#[oxwire::component(guard = reactive_order_guard, template = "<span>{{ seed }}:{{ local }}</span>")]
#[derive(Serialize, Deserialize, Default)]
struct OrderedReactiveChild {
    #[reactive]
    seed: u32,
    local: u32,
}

#[oxwire::component(template = "<p>Collection child</p>")]
#[derive(Serialize, Deserialize, Default)]
struct OrderedCollectionChild {
    #[reactive]
    items: Value,
}

impl Hooks for OrderedCollectionChild {
    fn hydrate(&mut self, _: &mut Cx) -> Result<()> {
        assert!(self.items.is_array() || self.items.is_object(), "{}", self.items);
        shape_event("collection hydrate");
        Ok(())
    }

    fn updating(&mut self, _: &oxwire::Path<'_>, _: &Value, _: &mut Cx) -> Result<()> {
        panic!("an unchanged collection hydrates but does not fire update hooks");
    }
}

#[oxwire::component(template = "<p>{{ seed }}:{{ mounted_with }}</p>")]
#[derive(Serialize, Deserialize, Default)]
struct OrderedLazyChild {
    #[reactive]
    seed: u32,
    mounted_with: u32,
}

impl Hooks for OrderedLazyChild {
    fn boot(&mut self, _: &mut Cx) -> Result<()> {
        assert_eq!(self.seed, 3);
        shape_event("lazy boot");
        Ok(())
    }

    fn hydrate(&mut self, _: &mut Cx) -> Result<()> {
        panic!("lazy resume must mount, not hydrate");
    }

    fn updating(&mut self, _: &oxwire::Path<'_>, _: &Value, _: &mut Cx) -> Result<()> {
        panic!("the lazy reactive seed is a mount argument, not an update");
    }

    fn updated(&mut self, _: &oxwire::Path<'_>, _: &mut Cx) -> Result<()> {
        panic!("the lazy reactive seed is a mount argument, not an update");
    }
}

#[oxwire::actions]
impl OrderedLazyChild {
    fn placeholder() -> &'static str {
        "<p>Loading</p>"
    }

    fn mount(&mut self, seed: u32) {
        assert_eq!(seed, 3);
        self.mounted_with = seed;
        shape_event("lazy mount");
    }
}

async fn reactive_order_guard(_: &mut GuardCx) -> Result<()> {
    shape_event("child guard");
    Ok(())
}

impl Hooks for OrderedReactiveChild {
    fn hydrate(&mut self, _: &mut Cx) -> Result<()> {
        assert_eq!((self.seed, self.local), (1, 0));
        shape_event("child hydrate");
        Ok(())
    }

    fn updating(&mut self, path: &oxwire::Path<'_>, _: &Value, _: &mut Cx) -> Result<()> {
        if path.segments() == ["seed"] {
            assert_eq!((self.seed, self.local), (0, 0));
            shape_event("reactive updating");
        } else {
            assert_eq!(path.segments(), ["local"]);
            assert_eq!((self.seed, self.local), (1, 0));
            shape_event("browser updating");
        }
        Ok(())
    }

    fn updated(&mut self, path: &oxwire::Path<'_>, _: &mut Cx) -> Result<()> {
        if path.segments() == ["seed"] {
            assert_eq!((self.seed, self.local), (1, 0));
            shape_event("reactive updated");
        } else {
            assert_eq!(path.segments(), ["local"]);
            assert_eq!((self.seed, self.local), (1, 2));
            shape_event("browser updated");
        }
        Ok(())
    }
}

#[oxwire::actions]
impl OrderedReactiveChild {
    pub fn save(&mut self) {
        assert_eq!((self.seed, self.local), (1, 2));
        shape_event("child action");
    }
}

#[test]
fn reactive_child_runs_parent_prop_hooks_before_browser_edits_or_skips_unchanged() -> TestResult {
    oxwire::test::run(async {
        let router = router(
            BindMode::Session,
            "memory",
            Arc::new(tokio::sync::Barrier::new(2)),
        )
        .await?;
        let _recording = SHAPE_RECORDING.lock().await;
        let (status, cookie, html) = get(&router, "/reactive-order", "").await?;
        assert_eq!(status, 200, "{html}");
        let parent = attribute(&html, "wire:snapshot")?;
        let (child, collection, lazy, lazy_arg) = {
            let page = scraper::Html::parse_document(&html);
            let child_attr = |name, attr| -> TestResult<&str> {
                page.tree
                    .nodes()
                    .filter_map(scraper::ElementRef::wrap)
                    .find(|el| el.attr("wire:name") == Some(name))
                    .and_then(|el| el.attr(attr))
                    .ok_or_else(|| format!("missing {attr} on {name}").into())
            };
            let lazy_arg = child_attr("ordered-lazy-child", "x-init")?
                .strip_prefix("$wire.__lazyLoad('")
                .and_then(|value| value.strip_suffix("')"))
                .ok_or("missing lazy load argument")?;
            (
                child_attr("ordered-reactive-child", "wire:snapshot")?.to_owned(),
                child_attr("ordered-collection-child", "wire:snapshot")?.to_owned(),
                child_attr("ordered-lazy-child", "wire:snapshot")?.to_owned(),
                lazy_arg.to_owned(),
            )
        };
        let (_, cookie, csrf) = get(&router, "/seed", &cookie).await?;
        take_shape_events();

        let commit =
            async |child: &str, parent_edits: Value, child_edits: Value, calls: Value| -> TestResult<Value> {
                let request = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-livewire", "1")
                    .body(Body::from(
                        json!({
                            "_token": csrf,
                            "components": [
                                {"snapshot": parent, "updates": parent_edits, "calls": []},
                                {"snapshot": child, "updates": child_edits, "calls": calls},
                            ]
                        })
                        .to_string(),
                    ))?;
                let response = router.clone().oneshot(request).await?;
                let status = response.status();
                let body = to_bytes(response.into_body(), 2_000_000).await?;
                assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
                Ok(serde_json::from_slice::<Value>(&body)?["components"][1].clone())
            };

        let unchanged = commit(
            &child,
            json!({}),
            json!({}),
            json!([{"method": "$commit", "params": []}]),
        )
        .await?;
        assert_eq!(unchanged["skip"], true);
        assert_eq!(take_shape_events(), ["child guard"]);

        let edited = commit(
            &child,
            json!({"seed": 1}),
            json!({"local": 2}),
            json!([{"method": "save", "params": []}]),
        )
        .await?;
        assert!(
            edited["effects"]["html"]
                .as_str()
                .is_some_and(|html| html.contains("1:2"))
        );
        assert_eq!(
            take_shape_events(),
            [
                "child guard",
                "child hydrate",
                "reactive updating",
                "reactive updated",
                "browser updating",
                "browser updated",
                "child action",
            ]
        );

        let collection_commit = commit(&collection, json!({}), json!({}), json!([])).await?;
        assert!(collection_commit["snapshot"].is_string(), "{collection_commit}");
        assert_eq!(take_shape_events(), ["collection hydrate"]);

        let resumed = commit(
            &lazy,
            json!({"seed": 3}),
            json!({}),
            json!([{"method": "__lazyLoad", "params": [lazy_arg]}]),
        )
        .await?;
        assert!(
            resumed["effects"]["html"]
                .as_str()
                .is_some_and(|html| html.contains("3:3"))
        );
        assert_eq!(take_shape_events(), ["lazy boot", "lazy mount"]);
        Ok(())
    })
}

#[oxwire::component(
    template = r#"<div>@if(!empty(photo))<a href="{{ oxwire::temporary_url(photo) }}">Preview</a>@endif</div>"#
)]
#[derive(Default, Serialize, Deserialize)]
struct StrictUploadProbe {
    #[upload(max_kilobytes(64))]
    photo: Option<oxwire::TemporaryUpload>,
}

#[oxwire::actions]
impl StrictUploadProbe {
    pub async fn read_bytes(&mut self, max_bytes: u64) -> Result<String> {
        let photo = self.photo.as_ref().ok_or_else(|| laravel::abort(404))?;
        let bytes = photo.bytes(max_bytes).await?;
        String::from_utf8(bytes).map_err(|_| laravel::abort(422))
    }

    pub async fn read_arg_bytes(&mut self, file: oxwire::TemporaryUpload, max_bytes: u64) -> Result<String> {
        let bytes = file.bytes(max_bytes).await?;
        String::from_utf8(bytes).map_err(|_| laravel::abort(422))
    }

    pub async fn switch_principal_and_access(&mut self, #[cx] cx: &mut Cx, op: String) -> Result<String> {
        let retained = self.photo.clone().ok_or_else(|| laravel::abort(404))?;
        let session = cx.session().ok_or_else(|| laravel::abort(500))?;
        let original_token = session.token();
        let original_bind = session
            .get::<String>("_oxwire_bind")
            .ok_or_else(|| laravel::abort(500))?;
        let auth = cx.extract::<Auth<Member>>().await?;
        auth.login(&member(2)).await?;
        // Restore `_token` so this test isolates the principal change from CSRF rotation.
        session.put("_token", &original_token);
        assert_eq!(auth.user().await?.map(|u| u.id), Some(2));
        assert_eq!(session.token(), original_token);
        assert_eq!(
            session.get::<String>("_oxwire_bind").as_deref(),
            Some(original_bind.as_str())
        );
        match op.as_str() {
            "bytes" => {
                let bytes = retained.bytes(1024).await?;
                String::from_utf8(bytes).map_err(|_| laravel::abort(422))
            }
            "store" => retained.store("avatars").await,
            "delete" => {
                retained.delete().await?;
                Ok("deleted".into())
            }
            _ => Err(laravel::abort(400)),
        }
    }

    pub async fn retain_into_slot(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        let photo = self.photo.clone().ok_or_else(|| laravel::abort(404))?;
        let axum::Extension(slot) = cx.extract::<axum::Extension<RetainedSlot>>().await?;
        *slot.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(photo);
        Ok(())
    }
}

#[derive(Clone, Default)]
struct RetainedSlot(Arc<std::sync::Mutex<Option<oxwire::TemporaryUpload>>>);

#[test]
fn strict_binding_scopes_uploads_to_the_user_and_handles_survive_key_rotation() -> TestResult {
    oxwire::test::run(async {
        use laravel_http::session::SessionSeed;

        let dir_path =
            std::env::temp_dir().join(format!("oxwire-strict-upload-{}", laravel::str::random(24)));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Cleanup(dir_path);
        std::fs::create_dir_all(&dir.0)?;

        let old_key = "0123456789abcdef0123456789abcdef";
        let new_key = "fedcba9876543210fedcba9876543210";

        let build_router = |key: &str, previous: Option<&str>| {
            let setting = dir.0.clone();
            let mut builder = Application::configure()
                .replace_env(Env::default())
                .with_env("APP_URL", ORIGIN)
                .with_env("APP_ENV", "production")
                .with_env("APP_KEY", key)
                .with_env("SESSION_DRIVER", "cookie")
                .with_env("SESSION_COOKIE", "oxwire_security");
            if let Some(prev) = previous {
                builder = builder.with_env("APP_PREVIOUS_KEYS", prev);
            }
            let app = builder
                .with_providers(|providers| {
                    providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                    providers.add(
                        OxwireServiceProvider::default()
                            .binding_user::<Member>()
                            .binding_tenant(|request| Ok(request.extension::<Tenant>().map(|t| t.0.clone())))
                            .update_middleware(ResolveTenant)
                            .persistent_middleware([PersistentMiddleware::native(ResolveTenant)]),
                    );
                })
                .with_config(move |config, _| {
                    config
                        .filesystems
                        .add_disk("local", laravel::config::filesystems::LocalDisk::new(&setting));
                    let wire = config.section_mut::<OxwireConfig>();
                    wire.bind = BindMode::Strict;
                    wire.temporary_file_upload.session_binding = oxwire::UploadSessionBinding::SessionBinding;
                })
                .with_views(|views, _| {
                    views.namespace("security", laravel::embed!("tests/views"));
                })
                .with_services(|services| {
                    services.instance(Members);
                })
                .with_auth(|auth, _| {
                    auth.discover(env!("CARGO_CRATE_NAME")).session::<Members>();
                })
                .with_routing(|routing, _| {
                    routing.web(|routes| {
                        routes.get("/as-one", login_one);
                        routes.get("/as-two", login_two);
                        routes
                            .get(
                                "/strict-upload",
                                oxwire::page::<StrictUploadProbe>()
                                    .layout("security::guard-layout")
                                    .handler(),
                            )
                            .middleware(ResolveTenant);
                    });
                })
                .try_create();
            async move { boot_router(app?).await }
        };

        let router_v1 = build_router(old_key, None).await?;
        let token = "strict-upload-csrf-1";
        let bind = "strict-upload-bind-1";

        let capture_auth = |path: &str| {
            let router = router_v1.clone();
            let path = path.to_owned();
            async move {
                let response = router
                    .oneshot(HttpRequest::get(format!("{ORIGIN}{path}")).body(Body::empty())?)
                    .await?;
                assert_eq!(response.status().as_u16(), 200);
                let session = response
                    .extensions()
                    .get::<Session>()
                    .cloned()
                    .ok_or("missing session extension")?;
                let mut entries = serde_json::Map::new();
                for (key, value) in session.all() {
                    if key != "_token" && key != "_oxwire_bind" {
                        entries.insert(key, value);
                    }
                }
                assert!(!entries.is_empty(), "expected auth entries in session");
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(entries)
            }
        };
        let auth_one = capture_auth("/as-one").await?;
        let auth_two = capture_auth("/as-two").await?;

        let seed_for = |auth_entries: Option<&serde_json::Map<String, Value>>, tenant: Option<&str>| {
            let mut map = serde_json::Map::new();
            if let Some(entries) = auth_entries {
                map.extend(entries.clone());
            }
            if let Some(tenant) = tenant {
                map.insert("tenant".into(), json!(tenant));
            }
            map.insert("_token".into(), json!(token));
            map.insert("_oxwire_bind".into(), json!(bind));
            SessionSeed(map)
        };

        let send_with_tenant = |router: &axum::Router,
                                mut req: HttpRequest<Body>,
                                auth_entries: Option<&serde_json::Map<String, Value>>,
                                tenant: Option<&str>| {
            let router = router.clone();
            let seed = seed_for(auth_entries, tenant);
            async move {
                req.extensions_mut().insert(seed);
                let response = router.oneshot(req).await?;
                let status = response.status().as_u16();
                let body = to_bytes(response.into_body(), 2_000_000).await?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>((status, String::from_utf8(body.to_vec())?))
            }
        };

        let send = |router: &axum::Router,
                    req: HttpRequest<Body>,
                    auth_entries: Option<&serde_json::Map<String, Value>>| {
            send_with_tenant(router, req, auth_entries, None)
        };

        let multipart = |url: &str, bytes: &[u8]| -> TestResult<HttpRequest<Body>> {
            let boundary = "oxwire-strict-boundary";
            let mut body = Vec::new();
            body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            body.extend_from_slice(
                b"Content-Disposition: form-data; name=\"files[]\"; filename=\"diagram.svg\"\r\n",
            );
            body.extend_from_slice(b"Content-Type: image/svg+xml\r\n\r\n");
            body.extend_from_slice(bytes);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            Ok(HttpRequest::post(url)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .header("x-csrf-token", token)
                .body(Body::from(body))?)
        };

        // User 1 mounts the upload component under BindMode::Strict (with ResolveTenant).
        let (status, html) = send(
            &router_v1,
            HttpRequest::get(format!("{ORIGIN}/strict-upload")).body(Body::empty())?,
            Some(&auth_one),
        )
        .await?;
        assert_eq!(status, 200, "{html}");
        let mut snapshot = attribute(&html, "wire:snapshot")?;

        let update_with_tenant = |router: &axum::Router,
                                  snapshot: &str,
                                  calls: Value,
                                  auth_entries: Option<&serde_json::Map<String, Value>>,
                                  tenant: Option<&str>| {
            let router = router.clone();
            let auth_entries = auth_entries.cloned();
            let tenant = tenant.map(str::to_owned);
            let payload = json!({
                "_token": token,
                "components": [{ "snapshot": snapshot, "updates": {}, "calls": calls }],
            });
            let req = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-csrf-token", token)
                .header("x-livewire", "1")
                .body(Body::from(payload.to_string()));
            async move {
                let (status, text) =
                    send_with_tenant(&router, req?, auth_entries.as_ref(), tenant.as_deref()).await?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>((
                    status,
                    serde_json::from_str::<Value>(&text).unwrap_or(Value::Null),
                ))
            }
        };

        let update = |router: &axum::Router,
                      snapshot: &str,
                      calls: Value,
                      auth_entries: Option<&serde_json::Map<String, Value>>| {
            update_with_tenant(router, snapshot, calls, auth_entries, None)
        };

        // File A: upload AND finish before key rotation so its seal, handle, and
        // preview URL are all minted under `old_key`.
        let svg_a = b"<svg xmlns='http://www.w3.org/2000/svg'><circle r='4'/></svg>";
        let info_a = json!([{"name": "diagram-a.svg", "type": "image/svg+xml", "size": svg_a.len()}]);
        let (status, started_a) = update(
            &router_v1,
            &snapshot,
            json!([{"method": "_startUpload", "params": ["photo", info_a, false]}]),
            Some(&auth_one),
        )
        .await?;
        assert_eq!(status, 200, "{started_a}");
        snapshot = started_a["components"][0]["snapshot"]
            .as_str()
            .ok_or("missing snapshot")?
            .to_owned();
        let upload_url_a = started_a["components"][0]["effects"]["dispatches"][0]["params"]["url"]
            .as_str()
            .ok_or("missing upload URL")?
            .to_owned();

        // Even with the exact same `_oxwire_bind` and `_token`, another user or a
        // guest cannot redeem User 1's upload ingress ticket.
        let (status, _) = send(&router_v1, multipart(&upload_url_a, svg_a)?, Some(&auth_two)).await?;
        assert_eq!(status, 403);
        let (status, _) = send(&router_v1, multipart(&upload_url_a, svg_a)?, None).await?;
        assert_eq!(status, 403);

        // User 1 uploads and finishes File A before key rotation.
        let (status, uploaded_a) =
            send(&router_v1, multipart(&upload_url_a, svg_a)?, Some(&auth_one)).await?;
        assert_eq!(status, 200, "{uploaded_a}");
        let paths_a = serde_json::from_str::<Value>(&uploaded_a)?["paths"].clone();
        let (status, finished_a) = update(
            &router_v1,
            &snapshot,
            json!([{"method": "_finishUpload", "params": ["photo", paths_a, false, false]}]),
            Some(&auth_one),
        )
        .await?;
        assert_eq!(status, 200, "{finished_a}");
        let snapshot_a = finished_a["components"][0]["snapshot"]
            .as_str()
            .ok_or("missing snapshot")?
            .to_owned();
        let upload_ref = |snapshot: &str| -> TestResult<Value> {
            let tuple = serde_json::from_str::<Value>(snapshot)?["data"]["photo"].clone();
            Ok(json!({
                "handle": tuple[0],
                "scope": tuple[1]["scope"],
                "seal": tuple[1]["seal"],
            }))
        };
        let ref_a = upload_ref(&snapshot_a)?;
        let preview_a = attribute(
            finished_a["components"][0]["effects"]["html"]
                .as_str()
                .ok_or("missing html")?,
            "href",
        )?;

        // File B: upload before key rotation, but finish only AFTER rotation.
        let svg_b = b"<svg xmlns='http://www.w3.org/2000/svg'><rect width='8' height='8'/></svg>";
        let info_b = json!([{"name": "diagram-b.svg", "type": "image/svg+xml", "size": svg_b.len()}]);
        let (status, started_b) = update(
            &router_v1,
            &snapshot_a,
            json!([{"method": "_startUpload", "params": ["photo", info_b, false]}]),
            Some(&auth_one),
        )
        .await?;
        assert_eq!(status, 200, "{started_b}");
        let snapshot_before_b = started_b["components"][0]["snapshot"]
            .as_str()
            .ok_or("missing snapshot")?
            .to_owned();
        let upload_url_b = started_b["components"][0]["effects"]["dispatches"][0]["params"]["url"]
            .as_str()
            .ok_or("missing upload URL")?
            .to_owned();
        let (status, uploaded_b) =
            send(&router_v1, multipart(&upload_url_b, svg_b)?, Some(&auth_one)).await?;
        assert_eq!(status, 200, "{uploaded_b}");
        let paths_b = serde_json::from_str::<Value>(&uploaded_b)?["paths"].clone();

        // Rotate APP_KEY while retaining old_key in APP_PREVIOUS_KEYS.
        let router_v2 = build_router(new_key, Some(old_key)).await?;

        // Existing File A's old-key storage seal, old-key file handle (via typed
        // TemporaryUpload action argument resolution), and component property read
        // all verify after rotation.
        let (status, read_a) = update(
            &router_v2,
            &snapshot_a,
            json!([
                {"method": "read_bytes", "params": [svg_a.len() as u64]},
                {"method": "read_arg_bytes", "params": [ref_a, svg_a.len() as u64]}
            ]),
            Some(&auth_one),
        )
        .await?;
        assert_eq!(status, 200, "{read_a}");
        assert_eq!(
            read_a["components"][0]["effects"]["returns"][0],
            std::str::from_utf8(svg_a)?
        );
        assert_eq!(
            read_a["components"][0]["effects"]["returns"][1],
            std::str::from_utf8(svg_a)?
        );

        // Old-key signed preview URL survives APP_PREVIOUS_KEYS for User 1
        // and still rejects User 2 and guests.
        let (status_a_u1, body_a_u1) = send(
            &router_v2,
            HttpRequest::get(&preview_a).body(Body::empty())?,
            Some(&auth_one),
        )
        .await?;
        assert_eq!(status_a_u1, 200, "{body_a_u1}");
        assert_eq!(body_a_u1.as_bytes(), svg_a);
        let (status, _) = send(
            &router_v2,
            HttpRequest::get(&preview_a).body(Body::empty())?,
            Some(&auth_two),
        )
        .await?;
        assert_eq!(status, 403);
        let (status, _) = send(
            &router_v2,
            HttpRequest::get(&preview_a).body(Body::empty())?,
            None,
        )
        .await?;
        assert_eq!(status, 403);

        // In-flight File B's old-key handle finishes cleanly after key rotation.
        let (status, finished_b) = update(
            &router_v2,
            &snapshot_before_b,
            json!([{"method": "_finishUpload", "params": ["photo", paths_b, false, false]}]),
            Some(&auth_one),
        )
        .await?;
        assert_eq!(status, 200, "{finished_b}");
        let snapshot_b = finished_b["components"][0]["snapshot"]
            .as_str()
            .ok_or("missing snapshot")?
            .to_owned();
        let preview_b = attribute(
            finished_b["components"][0]["effects"]["html"]
                .as_str()
                .ok_or("missing html")?,
            "href",
        )?;

        // User 1 previews File B; User 2 and guest are rejected with 403 despite
        // sharing the same `_oxwire_bind` and `_token`.
        let (status, body) = send(
            &router_v2,
            HttpRequest::get(&preview_b).body(Body::empty())?,
            Some(&auth_one),
        )
        .await?;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body.as_bytes(), svg_b);
        let (status, _) = send(
            &router_v2,
            HttpRequest::get(&preview_b).body(Body::empty())?,
            Some(&auth_two),
        )
        .await?;
        assert_eq!(status, 403);
        let (status, _) = send(
            &router_v2,
            HttpRequest::get(&preview_b).body(Body::empty())?,
            None,
        )
        .await?;
        assert_eq!(status, 403);

        // Switching tenants under the same user, `_oxwire_bind`, and `_token`
        // immediately rejects component upload actions with 419 via strict binding.
        let (status, _) = update_with_tenant(
            &router_v2,
            &snapshot_b,
            json!([{"method": "read_bytes", "params": [svg_b.len() as u64]}]),
            Some(&auth_one),
            Some("two"),
        )
        .await?;
        assert_eq!(status, 419);

        // Rotating CSRF token or `_oxwire_bind` immediately revokes standalone previews
        // for the same user under SessionBinding mode.
        for (mutated_token, mutated_bind) in [
            ("strict-upload-csrf-rotated", bind),
            (token, "strict-upload-bind-rotated"),
        ] {
            let mut map = auth_one.clone();
            map.insert("_token".into(), json!(mutated_token));
            map.insert("_oxwire_bind".into(), json!(mutated_bind));
            let mut req = HttpRequest::get(&preview_b).body(Body::empty())?;
            req.extensions_mut().insert(SessionSeed(map));
            let resp = router_v2.clone().oneshot(req).await?;
            assert_eq!(resp.status().as_u16(), 403);
        }

        // Under the original tenant, User 1 reads File B via both property and typed argument.
        let ref_b = upload_ref(&snapshot_b)?;
        let (status, read_b) = update(
            &router_v2,
            &snapshot_b,
            json!([
                {"method": "read_bytes", "params": [svg_b.len() as u64]},
                {"method": "read_arg_bytes", "params": [ref_b, svg_b.len() as u64]}
            ]),
            Some(&auth_one),
        )
        .await?;
        assert_eq!(status, 200, "{read_b}");
        assert_eq!(
            read_b["components"][0]["effects"]["returns"][0],
            std::str::from_utf8(svg_b)?
        );
        assert_eq!(
            read_b["components"][0]["effects"]["returns"][1],
            std::str::from_utf8(svg_b)?
        );

        // Switching the authenticated principal mid-request (while keeping `_token`
        // and `_oxwire_bind` unchanged) revokes storage access on a retained
        // `TemporaryUpload` clone across `bytes()`, `store()`, and `delete()`.
        for op in ["bytes", "store", "delete"] {
            let (status, _) = update(
                &router_v2,
                &snapshot_b,
                json!([{"method": "switch_principal_and_access", "params": [op]}]),
                Some(&auth_one),
            )
            .await?;
            assert_eq!(
                status, 403,
                "retained strict access after principal switch ({op})"
            );
        }
        Ok(())
    })
}

#[derive(Clone, Copy)]
struct HeaderMemberGuard;

impl laravel::auth::RequestGuard for HeaderMemberGuard {
    type User = Member;

    async fn user(&self, request: &mut Request) -> Result<Option<Member>> {
        let Some(id) = request
            .header("x-guard-user")
            .and_then(|value| value.parse::<u64>().ok())
        else {
            return Ok(None);
        };
        Ok(Some(member(id)))
    }
}

#[derive(Clone)]
struct PageStorageProbe {
    upload: oxwire::TemporaryUpload,
    op: &'static str,
}

async fn run_page_storage_probe(req: Request) -> Result<String> {
    let probe = req
        .extension::<PageStorageProbe>()
        .cloned()
        .ok_or_else(|| laravel::abort(500))?;
    match probe.op {
        "bytes" => {
            let bytes = probe.upload.bytes(1024).await?;
            String::from_utf8(bytes).map_err(|_| laravel::abort(422))
        }
        "store" => probe.upload.store("avatars").await,
        "delete" => {
            probe.upload.delete().await?;
            Ok("deleted".into())
        }
        _ => Err(laravel::abort(400)),
    }
}

#[test]
fn strict_page_storage_uses_post_auth_request_guard_and_fails_closed_without_capture() -> TestResult {
    oxwire::test::run(async {
        use laravel::auth::Authenticate;
        use laravel_http::session::SessionSeed;

        let dir_path = std::env::temp_dir().join(format!("oxwire-strict-guard-{}", laravel::str::random(24)));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Cleanup(dir_path);
        std::fs::create_dir_all(&dir.0)?;
        let setting = dir.0.clone();

        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", ORIGIN)
            .with_env("APP_ENV", "production")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "cookie")
            .with_env("SESSION_COOKIE", "oxwire_security")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(
                    OxwireServiceProvider::default()
                        .binding_user::<Member>()
                        .persistent_middleware([PersistentMiddleware::guard::<HeaderMemberGuard>()]),
                );
            })
            .with_config(move |config, _| {
                config
                    .filesystems
                    .add_disk("local", laravel::config::filesystems::LocalDisk::new(&setting));
                let wire = config.section_mut::<OxwireConfig>();
                wire.bind = BindMode::Strict;
                wire.temporary_file_upload.session_binding = oxwire::UploadSessionBinding::SessionBinding;
            })
            .with_views(|views, _| {
                views.namespace("security", laravel::embed!("tests/views"));
            })
            .with_services(|services| {
                services.instance(Members);
                services.instance(HeaderMemberGuard);
            })
            .with_auth(|auth, _| {
                auth.discover(env!("CARGO_CRATE_NAME")).session::<Members>();
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get("/as-one", login_one);
                    routes.get("/as-two", login_two);
                    routes.get(
                        "/strict-upload",
                        oxwire::page::<StrictUploadProbe>()
                            .layout("security::guard-layout")
                            .handler(),
                    );
                    routes
                        .get("/guarded-page", run_page_storage_probe)
                        .middleware(Authenticate::via::<HeaderMemberGuard>())
                        .middleware(CaptureGuardContext);
                    routes
                        .get("/unguarded-page", run_page_storage_probe)
                        .middleware(Authenticate::via::<HeaderMemberGuard>());
                });
            })
            .try_create()?;
        let router = boot_router(app).await?;

        let token = "strict-guard-csrf-1";
        let bind = "strict-guard-bind-1";

        let capture_auth = |path: &str| {
            let router = router.clone();
            let path = path.to_owned();
            async move {
                let response = router
                    .oneshot(HttpRequest::get(format!("{ORIGIN}{path}")).body(Body::empty())?)
                    .await?;
                assert_eq!(response.status().as_u16(), 200);
                let session = response
                    .extensions()
                    .get::<Session>()
                    .cloned()
                    .ok_or("missing session extension")?;
                let mut entries = serde_json::Map::new();
                for (key, value) in session.all() {
                    if key != "_token" && key != "_oxwire_bind" {
                        entries.insert(key, value);
                    }
                }
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(entries)
            }
        };
        let auth_one = capture_auth("/as-one").await?;
        let auth_two = capture_auth("/as-two").await?;

        let make_seed = |auth_entries: &serde_json::Map<String, Value>| {
            let mut map = auth_entries.clone();
            map.insert("_token".into(), json!(token));
            map.insert("_oxwire_bind".into(), json!(bind));
            SessionSeed(map)
        };

        let multipart = |url: &str, bytes: &[u8]| -> TestResult<HttpRequest<Body>> {
            let boundary = "oxwire-guard-boundary";
            let mut body = Vec::new();
            body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            body.extend_from_slice(
                b"Content-Disposition: form-data; name=\"files[]\"; filename=\"guard.svg\"\r\n",
            );
            body.extend_from_slice(b"Content-Type: image/svg+xml\r\n\r\n");
            body.extend_from_slice(bytes);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            Ok(HttpRequest::post(url)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .header("x-csrf-token", token)
                .body(Body::from(body))?)
        };

        let mint_retained = |auth_entries: serde_json::Map<String, Value>, svg: &'static [u8]| {
            let router = router.clone();
            async move {
                let mut req = HttpRequest::get(format!("{ORIGIN}/strict-upload")).body(Body::empty())?;
                req.extensions_mut().insert(make_seed(&auth_entries));
                let resp = router.clone().oneshot(req).await?;
                assert_eq!(resp.status().as_u16(), 200);
                let html = String::from_utf8(to_bytes(resp.into_body(), 2_000_000).await?.to_vec())?;
                let mut snapshot = attribute(&html, "wire:snapshot")?;

                let call_update = |snapshot: &str, calls: Value, slot: Option<RetainedSlot>| {
                    let router = router.clone();
                    let seed = make_seed(&auth_entries);
                    let payload = json!({
                        "_token": token,
                        "components": [{ "snapshot": snapshot, "updates": {}, "calls": calls }],
                    });
                    async move {
                        let mut req = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
                            .header(header::CONTENT_TYPE, "application/json")
                            .header("x-csrf-token", token)
                            .header("x-livewire", "1")
                            .body(Body::from(payload.to_string()))?;
                        req.extensions_mut().insert(seed);
                        if let Some(slot) = slot {
                            req.extensions_mut().insert(slot);
                        }
                        let resp = router.oneshot(req).await?;
                        let status = resp.status().as_u16();
                        let bytes = to_bytes(resp.into_body(), 2_000_000).await?;
                        Ok::<_, Box<dyn std::error::Error + Send + Sync>>((
                            status,
                            serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null),
                        ))
                    }
                };

                let info = json!([{"name": "guard.svg", "type": "image/svg+xml", "size": svg.len()}]);
                let (status, started) = call_update(
                    &snapshot,
                    json!([{"method": "_startUpload", "params": ["photo", info, false]}]),
                    None,
                )
                .await?;
                assert_eq!(status, 200, "{started}");
                snapshot = started["components"][0]["snapshot"]
                    .as_str()
                    .ok_or("missing snapshot")?
                    .to_owned();
                let upload_url = started["components"][0]["effects"]["dispatches"][0]["params"]["url"]
                    .as_str()
                    .ok_or("missing upload url")?
                    .to_owned();

                let mut up_req = multipart(&upload_url, svg)?;
                up_req.extensions_mut().insert(make_seed(&auth_entries));
                let up_resp = router.clone().oneshot(up_req).await?;
                assert_eq!(up_resp.status().as_u16(), 200);
                let up_body = to_bytes(up_resp.into_body(), 2_000_000).await?;
                let paths = serde_json::from_slice::<Value>(&up_body)?["paths"].clone();

                let slot = RetainedSlot::default();
                let (status, finished) = call_update(
                    &snapshot,
                    json!([
                        {"method": "_finishUpload", "params": ["photo", paths, false, false]},
                        {"method": "retain_into_slot", "params": []}
                    ]),
                    Some(slot.clone()),
                )
                .await?;
                assert_eq!(status, 200, "{finished}");
                let retained = slot
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
                    .ok_or("missing retained upload")?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(retained)
            }
        };

        let svg_one = b"<svg xmlns='http://www.w3.org/2000/svg'><title>one</title></svg>";
        let svg_two = b"<svg xmlns='http://www.w3.org/2000/svg'><title>two</title></svg>";
        let upload_one = mint_retained(auth_one.clone(), svg_one).await?;
        let upload_two = mint_retained(auth_two.clone(), svg_two).await?;

        let probe_page = |path: &str, upload: &oxwire::TemporaryUpload, op: &'static str| {
            let router = router.clone();
            let seed = make_seed(&auth_one);
            let probe = PageStorageProbe {
                upload: upload.clone(),
                op,
            };
            let url = format!("{ORIGIN}{path}");
            async move {
                // Underlying session holds Member 1, while Authenticate::via::<HeaderMemberGuard>
                // authenticates Member 2 on the route.
                let mut req = HttpRequest::get(&url)
                    .header("x-guard-user", "2")
                    .body(Body::empty())?;
                req.extensions_mut().insert(seed);
                req.extensions_mut().insert(probe);
                let resp = router.oneshot(req).await?;
                let status = resp.status().as_u16();
                let body = to_bytes(resp.into_body(), 2_000_000).await?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>((status, String::from_utf8(body.to_vec())?))
            }
        };

        // On `/guarded-page` (with CaptureGuardContext after Authenticate::via),
        // the post-auth guard principal (Member 2) succeeds and the underlying
        // session principal (Member 1) is rejected across bytes/store/delete.
        let (status, body) = probe_page("/guarded-page", &upload_two, "bytes").await?;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body.as_bytes(), svg_two);
        for op in ["bytes", "store", "delete"] {
            let (status, _) = probe_page("/guarded-page", &upload_one, op).await?;
            assert_eq!(
                status, 403,
                "underlying session principal must be rejected on guarded page ({op})"
            );
        }

        // On `/unguarded-page` (missing CaptureGuardContext), Strict storage
        // operations fail closed for BOTH principals instead of falling back to
        // PageRender's pre-middleware request clone.
        for (label, upload) in [("guard-user", &upload_two), ("session-user", &upload_one)] {
            for op in ["bytes", "store", "delete"] {
                let (status, _) = probe_page("/unguarded-page", upload, op).await?;
                assert_eq!(
                    status, 403,
                    "unguarded page without CaptureGuardContext must fail closed ({label}/{op})"
                );
            }
        }

        // Positive controls for `store()` and `delete()` by the post-auth guard
        // principal (Member 2) on `/guarded-page`.
        let (status, stored_path) = probe_page("/guarded-page", &upload_two, "store").await?;
        assert_eq!(status, 200, "{stored_path}");
        assert!(stored_path.starts_with("avatars/"), "{stored_path}");
        assert_eq!(std::fs::read(dir.0.join(&stored_path))?, svg_two);
        let (status, deleted) = probe_page("/guarded-page", &upload_two, "delete").await?;
        assert_eq!(status, 200, "{deleted}");
        let (status, _) = probe_page("/guarded-page", &upload_two, "bytes").await?;
        assert_eq!(status, 404);
        Ok(())
    })
}
