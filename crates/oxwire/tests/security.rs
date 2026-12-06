//! Exercise the real session persistence, CSRF check, page rendering and replay router.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    body::{Body, to_bytes},
    http::{Request as HttpRequest, header},
};
use laravel::{
    Application,
    auth::{Auth, Authenticatable, RememberToken, UserProvider},
    config::Env,
    hash::PasswordHash,
    http::{Middleware, Next, Request, Response},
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

async fn router(
    mode: BindMode,
    driver: &str,
    barrier: Arc<tokio::sync::Barrier>,
) -> TestResult<axum::Router> {
    let provider = OxwireServiceProvider::default()
        .persistent_middleware([PersistentMiddleware::native(ResolveTenant)])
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
    Ok(OxwireServiceProvider::router(app)
        .await
        .map_err(|error| error.to_string())?)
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
    Ok(value.replace("&quot;", "\"").replace("&amp;", "&"))
}

async fn commit(router: &axum::Router, cookie: &str, token: &str, snapshot: &str) -> TestResult<u16> {
    let request = HttpRequest::post(format!("{ORIGIN}/oxwire/update"))
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-livewire", "1")
        .body(Body::from(
            json!({
                "_token": token,
                "components": [{ "snapshot": snapshot, "updates": {}, "calls": [] }],
            })
            .to_string(),
        ))?;
    Ok(router.clone().oneshot(request).await?.status().as_u16())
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
