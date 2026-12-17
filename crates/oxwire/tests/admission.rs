//! Runtime saturation and deadline checks through the prepared HTTP router.
use std::{
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    time::{Duration, Instant},
};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use futures_util::{FutureExt as _, StreamExt as _};
use laravel::{Application, config::Env};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireConfig, OxwireServiceProvider, Result};
use serde::{Deserialize, Serialize};
use tower::ServiceExt as _;

// Keep these wall-clock scenarios separate. The saturation case creates
// concurrent requests itself and must not compete with other test runtimes.
static SCENARIOS: std::sync::Mutex<()> = std::sync::Mutex::new(());

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static CREATED: AtomicUsize = AtomicUsize::new(0);
static COMPOSED: AtomicUsize = AtomicUsize::new(0);
static MOUNTS: AtomicUsize = AtomicUsize::new(0);

#[oxwire::component(template = r#"<main><oxwire:admission-middle /></main>"#)]
#[derive(Default, Serialize, Deserialize)]
struct AdmissionPage {}

#[oxwire::component(template = r#"<section><oxwire:admission-leaf /></section>"#)]
#[derive(Default, Serialize, Deserialize)]
struct AdmissionMiddle {}

#[oxwire::component(template = "<i>done</i>")]
#[derive(Default, Serialize, Deserialize)]
struct AdmissionLeaf {}

#[oxwire::actions]
impl AdmissionPage {
    async fn mount(&mut self) {
        timer().await;
    }
}

#[oxwire::actions]
impl AdmissionMiddle {
    async fn mount(&mut self) {
        timer().await;
    }
}

#[oxwire::actions]
impl AdmissionLeaf {
    async fn mount(&mut self) {
        timer().await;
    }
}

async fn bounded<T>(scenario: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), scenario)
        .await
        .unwrap_or_else(|_| panic!("admission scenario exceeded its outer timeout"))
}

async fn timer() {
    // All three synchronous view frames share the one admission reservation.
    MOUNTS.fetch_add(1, SeqCst);
    let active = ACTIVE.fetch_add(1, SeqCst) + 1;
    PEAK.fetch_max(active, SeqCst);
    tokio::time::sleep(Duration::from_millis(80)).await;
    ACTIVE.fetch_sub(1, SeqCst);
}

fn app(config: OxwireConfig) -> Result<Application> {
    app_with_provider(config, OxwireServiceProvider::default())
}

fn app_with_provider(config: OxwireConfig, oxwire_provider: OxwireServiceProvider) -> Result<Application> {
    Ok(Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", "http://app.test")
        .with_env("APP_DEBUG", "true")
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_providers(move |providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder
                        .directive("repeatDirective", "@repeatDirective")
                        .unwrap_or_else(|error| panic!("{error}"))
                        .creator(["admission::fragment"], |_| {
                            CREATED.fetch_add(1, SeqCst);
                            serde_json::json!({})
                        })
                        .composer(["admission::fragment"], |_| {
                            COMPOSED.fetch_add(1, SeqCst);
                            serde_json::json!({})
                        })
                        .block_directive_fn_lazy("swallow", "endswallow", |_, body, _, _| {
                            let _ = body.render();
                            Ok(())
                        })
                        .unwrap_or_else(|error| panic!("{error}"))
                        .directive_fn("spendDefaultWork", |_, _, context| {
                            // Model expensive evaluation without doing a billion operations.
                            let Some(budget) = context.request().budget.as_ref() else {
                                panic!("admitted render must have a Blade budget");
                            };
                            let remaining = budget.remaining_work();
                            assert!((1..=oxblade::engine::DEFAULT_WORK_LIMIT).contains(&remaining));
                            budget.charge_work(remaining)?;
                            budget.charge_work(1)
                        })
                        .unwrap_or_else(|error| panic!("{error}"))
                        .directive_fn("spendWork", |args, _, context| {
                            let amount = usize::try_from(args.integer(0)?).unwrap_or(0);
                            let Some(budget) = context.request().budget.as_ref() else {
                                panic!("admitted render must have a Blade budget");
                            };
                            budget.charge_work(amount)
                        })
                        .unwrap_or_else(|error| panic!("{error}"))
                        .directive_fn("repeatText", |args, out, context| {
                            let text = args.string(0)?;
                            let count = usize::try_from(args.integer(1)?).unwrap_or(0);
                            let Some(budget) = context.request().budget.as_ref() else {
                                panic!("admitted render must have a Blade budget");
                            };
                            budget.charge_work(text.len().saturating_mul(count))?;
                            out.escaped(&text.repeat(count))
                        })
                        .unwrap_or_else(|error| panic!("{error}"))
                        .helper(
                            "slow",
                            std::sync::Arc::new(|_| {
                                std::thread::sleep(Duration::from_millis(650));
                                Ok(oxblade::value::Value::Bool(true))
                            }),
                        )
                })
            }));
            providers.add(oxwire_provider);
        })
        .with_config(move |settings, _| {
            settings.set(config.clone());
            let mut connection = laravel::config::database::ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            settings.database.default = "inline-test".into();
            settings.database.add_connection("inline-test", connection);
        })
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.prepend(Transaction).prepend(FinalBody);
            });
        })
        .with_views(|views, _| {
            views.namespace("admission", laravel::embed!("tests/admission-views"));
        })
        .with_routing(|routes, _| {
            routes.web(|routes| {
                routes.get("/", oxwire::page::<AdmissionPage>().handler());
                routes.get("/probe", oxwire::page::<DeadlineProbe>().handler());
                routes.get("/poison-probe/{mode}", oxwire::page::<PoisonProbe>().handler());
                routes.get(
                    "/response-hook-probe",
                    oxwire::page::<ResponseHookProbe>().handler(),
                );
                routes.get("/authoring-limit", || async {
                    oxwire::view("admission::authoring-limit", ())
                });
                routes.get("/fragment", || async {
                    oxwire::view(
                        "admission::fragment",
                        serde_json::json!({"headline": "From data"}),
                    )
                    .with_status(202)
                    .with_header("x-view-purpose", "fragment")
                    .fragment("panel")
                });
                routes.get("/db-holder", oxwire::page::<DeadlineProbe>().handler());
                routes.get("/probe/{mode}", oxwire::page::<DeadlineProbe>().handler());
                routes.get("/review-hook/{mode}", oxwire::page::<ReviewHookRoot>().handler());
                routes.get(
                    "/review-assets/{mode}",
                    |laravel::routing::Params(mode): laravel::routing::Params<String>| async move {
                        oxwire::view("admission::review-page-assets", serde_json::json!({"mode": mode}))
                    },
                );
                routes.get(
                    "/review-effect/{mode}",
                    oxwire::page::<ReviewEffectRoot>().handler(),
                );
                routes.get(
                    "/budget/{mode}",
                    |laravel::routing::Params(mode): laravel::routing::Params<String>| async move {
                        oxwire::view("admission::budget", serde_json::json!({"mode": mode}))
                    },
                );
                routes.get("/outside-admission", || async {
                    oxwire::render_hook_view(&laravel::view::view("admission::budget-hook", ()))
                });
                routes.get("/slow-sync", || async { oxwire::view("admission::slow", ()) });
            });
        })
        .try_create()?)
}

async fn request(router: Router, path: &str) -> (StatusCode, String) {
    let request = Request::get(format!("http://app.test{path}"))
        .body(Body::empty())
        .unwrap_or_else(|error| panic!("{error}"));
    let response = router
        .oneshot(request)
        .await
        .unwrap_or_else(|error| match error {});
    let status = response.status();
    let body = to_bytes(response.into_body(), 2_000_000)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    (status, String::from_utf8_lossy(&body).into_owned())
}

fn config() -> OxwireConfig {
    OxwireConfig::default().with(|config| {
        config.component_layout = "admission::layout".into();
    })
}

#[test]
fn cap8_acceptance_fifty_three_level_timer_pages() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(2).enable_all();
    let runtime = oxwire::build_runtime(builder, 8).map_err(|error| laravel::Error::new(500, error))?;
    runtime.block_on(bounded(async {
        let router = OxwireServiceProvider::router(app(config())?).await?;
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(50));
        let start = Instant::now();
        let mut pages = tokio::task::JoinSet::new();
        for _ in 0..50 {
            let router = router.clone();
            let barrier = barrier.clone();
            pages.spawn(async move {
                barrier.wait().await;
                let (status, html) = request(router, "/").await;
                assert_eq!(status, 200, "{html}");
                assert!(html.contains(">done</i>"));
                start.elapsed()
            });
        }
        let mut times = Vec::new();
        while let Some(elapsed) = pages.join_next().await {
            times.push(elapsed.map_err(|error| laravel::Error::new(500, error))?);
        }
        times.sort();
        assert_eq!(times.len(), 50);
        assert_eq!(MOUNTS.load(SeqCst), 150);
        assert!(PEAK.load(SeqCst) <= 4);
        println!(
            "cap=8 workers=2 pages=50 mounts=150 peak={} wall_ms={:.2} p95_ms={:.2}",
            PEAK.load(SeqCst),
            start.elapsed().as_secs_f64() * 1000.0,
            times[47].as_secs_f64() * 1000.0
        );
        Ok(())
    }))
}

#[oxwire::component(template = "<i>{{ proof }}</i>")]
#[derive(Default, Serialize, Deserialize)]
struct DeadlineProbe {
    proof: String,
    next: bool,
}

static ACTIONS: AtomicUsize = AtomicUsize::new(0);
static AFTER_LIMIT: AtomicUsize = AtomicUsize::new(0);
static SWALLOWED_LIMIT: AtomicUsize = AtomicUsize::new(0);

#[derive(Default, Clone)]
struct Gates {
    entered: std::sync::Arc<tokio::sync::Notify>,
    release: std::sync::Arc<tokio::sync::Notify>,
}

#[oxwire::actions]
impl DeadlineProbe {
    async fn mount(&mut self, #[cx] cx: &mut oxwire::Cx, mode: Option<String>) -> Result<()> {
        let ext = cx.extract::<Option<axum::Extension<Gates>>>().await?;
        let gates = ext.map(|axum::Extension(gates)| gates).unwrap_or_default();
        match mode.as_deref() {
            Some("queued" | "disconnect") => {
                gates.entered.notify_one();
                gates.release.notified().await;
            }
            Some("block") => {
                let handle = tokio::runtime::Handle::current();
                oxwire::spawn_blocking(move || {
                    gates.entered.notify_one();
                    // This intentionally outlives the render that submitted it.
                    handle.block_on(async {
                        let _ = tokio::time::timeout(Duration::from_secs(8), gates.release.notified()).await;
                    });
                })
                .await?;
            }
            Some("pool") => {
                assert_eq!(oxwire::spawn_blocking(|| 17).await?, 17);
            }
            Some("panic") => panic!("test mount panics"),
            Some("transaction") => {
                let row = laravel::db::query!("SELECT note FROM inline_tx_probe")
                    .select_one()
                    .await?
                    .ok_or_else(|| laravel::abort(500))?;
                let note: String = row.try_get("note")?;
                let task_matches = TRANSACTION_OWNER
                    .try_with(|id| Some(*id) == tokio::task::try_id())
                    .unwrap_or_default();
                self.proof = format!("{note}|same-task={task_matches}");
            }
            Some("sql") => {
                gates.entered.notify_one();
                laravel::db::query!("SELECT 1").select_one().await?;
            }
            _ => {}
        }
        Ok(())
    }

    #[updated(proof)]
    async fn swallow_limit(&mut self, #[cx] cx: &mut oxwire::Cx) {
        let result = if self.proof == "render" {
            self.render_hook().await
        } else {
            self.validate_paths(cx).await
        };
        if let Err(error) = result {
            assert_eq!(error.status().as_u16(), 413);
            SWALLOWED_LIMIT.fetch_add(1, SeqCst);
        }
    }

    #[updated(next)]
    fn after_limit_hook(&mut self) {
        AFTER_LIMIT.fetch_add(1, SeqCst);
    }

    pub fn after_limit(&mut self) {
        AFTER_LIMIT.fetch_add(1, SeqCst);
    }

    #[json]
    pub async fn validate_paths(&mut self, #[cx] cx: &mut oxwire::Cx) -> Result<()> {
        #[derive(Serialize, oxwire::Rules)]
        struct Form {
            items: Vec<String>,
        }
        let form = Form {
            items: vec!["sku".into()],
        };
        for _ in 0..2 {
            let rule =
                oxwire::ValidationRules::new().field("items.*", [("required", oxwire::Rule::required())]);
            cx.validate_with(&form, rule).await?;
        }
        Ok(())
    }

    pub async fn record(&mut self) {
        ACTIONS.fetch_add(1, SeqCst);
    }

    pub async fn render_hook(&mut self) -> Result<()> {
        self.proof =
            oxwire::render_hook_view(&laravel::view::view("admission::budget-hook", ()))?.to_string();
        Ok(())
    }

    pub fn render_authoring_limit(&mut self) -> Result<()> {
        let _ = oxwire::render_hook_view(&laravel::view::view("admission::authoring-limit", ()))?;
        Ok(())
    }

    pub async fn stream_then_render_hook(&mut self, #[cx] cx: &mut oxwire::Cx) -> Result<()> {
        cx.stream("status").append("first").await?;
        self.render_hook().await
    }

    pub async fn before_commit(&mut self) {
        std::future::pending::<()>().await;
    }

    pub async fn finish_after_frame(&mut self, #[cx] cx: &mut oxwire::Cx) -> Result<()> {
        cx.stream("status").append("first").await
    }

    pub async fn after_commit(&mut self, #[cx] cx: &mut oxwire::Cx) -> Result<()> {
        let gates = cx.extract::<Option<axum::Extension<Gates>>>().await?;
        cx.stream("status").append("first").await?;
        if let Some(axum::Extension(gates)) = gates {
            gates.entered.notify_one();
        }
        std::future::pending::<()>().await;
        Ok(())
    }
}

fn payload_request(html: &str, headers: &axum::http::HeaderMap, action: &str) -> Request<Body> {
    bundle_request(html, headers, action, 1)
}

fn bundle_request(html: &str, headers: &axum::http::HeaderMap, action: &str, count: usize) -> Request<Body> {
    let extract = |attr: &str| {
        let needle = format!("{attr}=\"");
        let value = html
            .split_once(&needle)
            .and_then(|(_, tail)| tail.split_once('"'))
            .map(|(value, _)| value);
        value.unwrap_or_else(|| panic!("missing {attr} in {html}"))
    };
    let components: Vec<_> = html
        .split("wire:snapshot=\"")
        .skip(1)
        .take(count)
        .map(|tail| {
            let snapshot = tail
                .split('"')
                .next()
                .unwrap_or_default()
                .replace("&quot;", "\"")
                .replace("&#039;", "'")
                .replace("&amp;", "&");
            serde_json::json!({"snapshot":snapshot,"updates":{},"calls":[{"method":action,"params":[]}]})
        })
        .collect();
    assert_eq!(components.len(), count);
    let cookies = headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok()?.split(';').next())
        .collect::<Vec<_>>()
        .join("; ");
    Request::post("http://app.test/oxwire/update")
        .header("cookie", cookies)
        .header("content-type", "application/json")
        .header("x-csrf-token", extract("data-csrf"))
        .header("x-livewire", "")
        .body(Body::from(
            serde_json::json!({
                "components":components
            })
            .to_string(),
        ))
        .unwrap_or_else(|error| panic!("{error}"))
}

async fn send(router: Router, request: Request<Body>) -> axum::response::Response {
    router
        .oneshot(request)
        .await
        .unwrap_or_else(|error| match error {})
}

async fn update_request(router: Router, action: &str) -> Request<Body> {
    let response = send(
        router,
        Request::get("http://app.test/probe")
            .body(Body::empty())
            .unwrap_or_else(|error| panic!("{error}")),
    )
    .await;
    assert_eq!(response.status(), 200);
    let (parts, body) = response.into_parts();
    let body = to_bytes(body, 2_000_000)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    payload_request(&String::from_utf8_lossy(&body), &parts.headers, action)
}

async fn get_with(router: Router, path: &str, gates: Gates) -> StatusCode {
    let mut request = Request::get(format!("http://app.test{path}"))
        .body(Body::empty())
        .unwrap_or_else(|error| panic!("{error}"));
    request.extensions_mut().insert(gates);
    send(router, request).await.status()
}

fn limited() -> OxwireConfig {
    config().with(|config| {
        config.render_concurrency = Some(1);
        config.admission_timeout = Duration::from_millis(80);
        config.render_timeout = Duration::from_millis(500);
    })
}

#[test]
fn update_refused_at_admission_runs_no_action() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(limited())?).await?;
        let update = update_request(router.clone(), "record").await;
        let gates = Gates::default();
        let held = tokio::spawn(get_with(router.clone(), "/probe/queued", gates.clone()));
        gates.entered.notified().await;
        let response = send(router.clone(), update).await;
        assert_eq!(response.status(), 503);
        assert_eq!(ACTIONS.load(SeqCst), 0);
        gates.release.notify_one();
        assert_eq!(held.await.map_err(|error| laravel::Error::new(500, error))?, 200);
        let update = update_request(router.clone(), "record").await;
        assert_eq!(send(router, update).await.status(), 200);
        assert_eq!(ACTIONS.load(SeqCst), 1);
        Ok(())
    }))
}

#[tokio::test]
async fn current_thread_returns_configuration_error_at_router_build() -> Result<()> {
    let Err(error) = OxwireServiceProvider::router(app(config())?).await else {
        panic!("current-thread router unexpectedly built");
    };
    assert_eq!(error.status(), 500);
    let body = error.to_string();
    assert!(body.contains("multi-thread Tokio runtime"), "{body}");
    assert!(body.contains("oxwire::build_runtime"), "{body}");
    Ok(())
}

#[test]
fn an_already_booted_app_cannot_build_a_router_on_another_runtime() -> Result<()> {
    let app = app(config())?;
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(2).enable_all();
    let runtime = oxwire::build_runtime(builder, 8).map_err(|error| laravel::Error::new(500, error))?;
    runtime.block_on(app.boot())?;
    oxwire::test::run(async {
        let Err(error) = OxwireServiceProvider::router(app).await else {
            panic!("router unexpectedly built on a different runtime");
        };
        assert_eq!(error.status(), 500);
        Ok(())
    })
}

#[test]
fn boot_rejects_zero_and_insufficient_headroom() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(2).enable_all();
    let runtime = oxwire::build_runtime(builder, 8).map_err(|error| laravel::Error::new(500, error))?;
    runtime.block_on(bounded(async {
        for cap in [0, 6, 9] {
            let config = config().with(|config| {
                config.render_concurrency = Some(cap);
            });
            let app = app(config)?;
            let Err(error) = app.boot().await else {
                panic!("boot accepted cap {cap}")
            };
            assert!(error.to_string().contains("render concurrency"), "{error}");
        }
        for cap in [1, 5] {
            app(config().with(|config| {
                config.render_concurrency = Some(cap);
            }))?
            .boot()
            .await?;
        }
        Ok(())
    }))
}

#[test]
fn tracked_blocking_jobs_hold_capacity_until_they_exit() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(2).enable_all();
    let runtime = oxwire::build_runtime(builder, 5).map_err(|error| laravel::Error::new(500, error))?;
    runtime.block_on(bounded(async {
        let config = limited().with(|config| {
            config.render_concurrency = Some(2);
        });
        let router = OxwireServiceProvider::router(app(config)?).await?;
        let request = |path| tokio::spawn(get_with(router.clone(), path, Gates::default()));
        let join = |error| laravel::Error::new(500, error);
        // Cap two leaves exactly worker_threads + 1 slots free.
        assert_eq!(request("/probe/pool").await.map_err(join)?, 200);
        let exits = [Gates::default(), Gates::default()];
        for gates in &exits {
            let job = tokio::spawn(get_with(router.clone(), "/probe/block", gates.clone()));
            gates.entered.notified().await;
            assert_eq!(job.await.map_err(join)?, 504);
        }
        for _ in 0..3 {
            assert_eq!(request("/probe").await.map_err(join)?, 503);
        }
        exits[0].release.notify_one();
        let held = Gates::default();
        let held_request = tokio::spawn(get_with(router.clone(), "/probe/queued", held.clone()));
        held.entered.notified().await;
        // The first job freed room for this page. The second job still
        // prevents admitting another page until its own token drops.
        assert_eq!(request("/probe").await.map_err(join)?, 503);
        exits[1].release.notify_one();
        assert_eq!(request("/probe").await.map_err(join)?, 200);
        held.release.notify_one();
        assert_eq!(held_request.await.map_err(join)?, 200);
        assert_eq!(request("/probe/pool").await.map_err(join)?, 200);
        Ok(())
    }))
}

#[test]
fn no_timeout_dependency_releases_permit_after_disconnect() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(limited())?).await?;
        let gates = Gates::default();
        let render = tokio::spawn(get_with(router.clone(), "/probe/disconnect", gates.clone()));
        gates.entered.notified().await;
        render.abort();
        assert_eq!(request(router.clone(), "/probe").await.0, 503);
        let _ = render.await;
        assert_eq!(request(router, "/probe").await.0, 200);
        Ok(())
    }))
}

#[test]
fn panicking_mount_releases_permit_and_sync_work_cannot_return_late_success() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(limited())?).await?;
        assert_eq!(request(router.clone(), "/probe/panic").await.0, 500);
        assert_eq!(request(router.clone(), "/slow-sync").await.0, 504);
        assert_eq!(request(router, "/probe").await.0, 200);
        Ok(())
    }))
}

#[test]
fn streaming_deadline_returns_504_before_commit_and_clean_eof_after_commit() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(limited())?).await?;
        let update = update_request(router.clone(), "before_commit").await;
        assert_eq!(send(router.clone(), update).await.status(), 504);
        let update = update_request(router.clone(), "after_commit").await;
        let response = send(router.clone(), update).await;
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["x-livewire-stream"], "1");
        let body = to_bytes(response.into_body(), 2_000_000).await?;
        let frame: serde_json::Value = serde_json::from_slice(&body)?;
        assert_eq!(frame["body"]["content"], "first");
        assert!(frame.get("components").is_none());
        assert_eq!(request(router, "/probe").await.0, 200);
        Ok(())
    }))
}

#[test]
fn dropping_non_island_stream_releases_admission_before_the_deadline() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(limited().with(|config| {
            config.render_timeout = Duration::from_secs(30);
            config.admission_timeout = Duration::from_secs(1);
        }))?)
        .await?;
        let gates = Gates::default();
        let mut update = update_request(router.clone(), "after_commit").await;
        update.extensions_mut().insert(gates.clone());
        let response = send(router.clone(), update).await;
        assert_eq!(response.headers()["x-livewire-stream"], "1");
        let mut body = response.into_body().into_data_stream();
        let first = body.next().await.expect("missing first frame")?;
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&first)?["body"]["content"],
            "first"
        );
        gates.entered.notified().await;

        drop(body);
        assert_eq!(request(router, "/probe").await.0, 200);
        Ok(())
    }))
}

#[derive(Clone, Default)]
struct PendingBody {
    polled: std::sync::Arc<tokio::sync::Notify>,
    dropped: std::sync::Arc<tokio::sync::Notify>,
}

struct FinalBody;

impl laravel::http::Middleware for FinalBody {
    async fn handle(
        &self,
        request: laravel::http::Request,
        next: laravel::http::Next,
    ) -> Result<laravel::http::Response> {
        let signal = request.extension::<PendingBody>().cloned();
        let response = next.run(request).await;
        let Some(signal) = signal else {
            return Ok(response);
        };
        struct NotifyOnDrop(std::sync::Arc<tokio::sync::Notify>);
        impl Drop for NotifyOnDrop {
            fn drop(&mut self) {
                self.0.notify_one();
            }
        }
        let guard = NotifyOnDrop(signal.dropped);
        let (parts, original) = response.into_http().into_parts();
        let stream = futures_util::stream::once(async move {
            let _retained = (guard, original);
            signal.polled.notify_one();
            std::future::pending::<std::result::Result<axum::body::Bytes, axum::Error>>().await
        });
        Ok(laravel::http::Response::from_http(
            axum::http::Response::from_parts(parts, Body::from_stream(stream)),
        ))
    }
}

#[test]
fn dropping_stream_cancels_pending_middleware_final_body() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(limited())?).await?;
        let signal = PendingBody::default();
        let mut update = update_request(router.clone(), "finish_after_frame").await;
        update.extensions_mut().insert(signal.clone());
        let response = send(router.clone(), update).await;
        assert_eq!(response.headers()["x-livewire-stream"], "1");
        let mut body = response.into_body().into_data_stream();
        let first = body.next().await.expect("missing first frame")?;
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&first)?["body"]["content"],
            "first"
        );
        signal.polled.notified().await;
        // The middleware's body is still open, but the render permit is free.
        assert_eq!(request(router, "/probe").await.0, 200);
        drop(body);
        signal.dropped.notified().await;
        Ok(())
    }))
}

tokio::task_local! { static TRANSACTION_OWNER: tokio::task::Id; }

struct Transaction;

impl laravel::http::Middleware for Transaction {
    async fn handle(
        &self,
        request: laravel::http::Request,
        next: laravel::http::Next,
    ) -> Result<laravel::http::Response> {
        match request.path() {
            "/db-holder" => {
                let gates = request
                    .extension::<Gates>()
                    .cloned()
                    .ok_or_else(|| laravel::abort(500))?;
                laravel::db::connection("inline-test")?
                    .transaction(async |_| {
                        laravel::db::query!("SELECT 1").select_one().await?;
                        gates.entered.notify_one();
                        gates.release.notified().await;
                        Ok(next.run(request).await)
                    })
                    .await
            }
            "/probe/transaction" => {
                laravel::db::connection("inline-test")?
                    .transaction(async |_| {
                        laravel::db::query!("CREATE TABLE inline_tx_probe (note TEXT NOT NULL)")
                            .statement()
                            .await?;
                        laravel::db::query!("INSERT INTO inline_tx_probe VALUES ('uncommitted-row')")
                            .statement()
                            .await?;
                        Ok(TRANSACTION_OWNER
                            .scope(tokio::task::id(), next.run(request))
                            .await)
                    })
                    .await
            }
            _ => Ok(next.run(request).await),
        }
    }
}

#[test]
fn queued_request_holding_connection_does_not_deadlock_admitted_mount() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let config = limited().with(|config| {
            config.admission_timeout = Duration::from_secs(5);
        });
        let router = OxwireServiceProvider::router(app(config)?).await?;
        let holder = Gates::default();
        let db_owner = tokio::spawn(get_with(router.clone(), "/db-holder", holder.clone()));
        holder.entered.notified().await;
        let mount = Gates::default();
        let start = Instant::now();
        let waiter = tokio::spawn(get_with(router, "/probe/sql", mount.clone()));
        mount.entered.notified().await;
        holder.release.notify_one();
        let join = |error| laravel::Error::new(500, error);
        assert_eq!(waiter.await.map_err(join)?, 504);
        assert!(start.elapsed() >= Duration::from_millis(500));
        assert!(start.elapsed() < Duration::from_secs(4));
        assert_eq!(db_owner.await.map_err(join)?, 200);
        Ok(())
    }))
}

#[test]
fn dropping_queued_request_consumes_no_permit() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let config = limited().with(|config| {
            config.admission_timeout = Duration::from_secs(5);
        });
        let router = OxwireServiceProvider::router(app(config)?).await?;
        let held = Gates::default();
        let active = tokio::spawn(get_with(router.clone(), "/probe/queued", held.clone()));
        held.entered.notified().await;
        let queued = Gates::default();
        let cancelled = tokio::spawn(get_with(router.clone(), "/probe/queued", queued.clone()));
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancelled.abort();
        assert!(cancelled.await.is_err_and(|error| error.is_cancelled()));
        held.release.notify_one();
        assert_eq!(
            active.await.map_err(|error| laravel::Error::new(500, error))?,
            200
        );
        assert_eq!(request(router, "/probe").await.0, 200);
        assert!(queued.entered.notified().now_or_never().is_none());
        Ok(())
    }))
}

#[test]
fn disconnect_during_timer_mount_finishes_before_next_request() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(limited())?).await?;
        let gates = Gates::default();
        let render = tokio::spawn(get_with(router.clone(), "/probe/queued", gates.clone()));
        gates.entered.notified().await;
        render.abort();
        gates.release.notify_one();
        let _ = render.await;
        assert_eq!(request(router, "/probe").await.0, 200);
        Ok(())
    }))
}

#[test]
fn real_server_mount_joins_middleware_transaction() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let router = OxwireServiceProvider::router(app(config())?).await?;
        let server = tokio::spawn(async move { axum::serve(listener, router).await });
        let response = tokio::time::timeout(Duration::from_secs(4), async {
            let mut client = loop {
                match tokio::net::TcpStream::connect(address).await {
                    Ok(client) => break client,
                    Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            };
            client
                .write_all(b"GET /probe/transaction HTTP/1.1\r\nHost: app.test\r\nConnection: close\r\n\r\n")
                .await?;
            let mut response = String::new();
            client.read_to_string(&mut response).await?;
            Ok::<_, std::io::Error>(response)
        })
        .await;
        server.abort();
        let _ = server.await;
        let response = response.map_err(|error| laravel::Error::new(500, error))??;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains("uncommitted-row|same-task=true"), "{response}");
        Ok(())
    }))
}

#[test]
fn deferred_view_keeps_response_status_headers_fragment_and_test_metadata() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(config())?).await?;
        let response = send(
            router,
            Request::get("http://app.test/fragment")
                .header("accept", "application/json")
                .body(Body::empty())?,
        )
        .await;
        if response.status() != 202 {
            let status = response.status();
            let body = to_bytes(response.into_body(), 2_000_000).await?;
            panic!("{status}: {}", String::from_utf8_lossy(&body));
        }
        assert_eq!(response.headers()["x-view-purpose"], "fragment");
        let view = response
            .extensions()
            .get::<laravel_http::view::RenderedView>()
            .ok_or_else(|| laravel::abort(500))?;
        assert_eq!(view.name, "admission::fragment");
        assert_eq!(view.fragment.as_deref(), Some("panel"));
        assert_eq!(
            view.data
                .iter()
                .find(|(name, _)| *name == "headline")
                .map(|(_, x)| x),
            Some(&serde_json::json!("From data"))
        );
        let body = to_bytes(response.into_body(), 2_000_000).await?;
        let body = std::str::from_utf8(&body)?;
        assert!(body.starts_with("<section>From data<i "), "{body}");
        assert!(!body.contains("ignored"), "{body}");
        assert_eq!(CREATED.load(SeqCst), 1);
        assert_eq!(COMPOSED.load(SeqCst), 1);
        Ok(())
    }))
}

#[test]
fn boot_rejects_zero_timeouts_and_blade_limits() -> Result<()> {
    oxwire::test::run(bounded(async {
        for (setting, config) in [
            (
                "admission_timeout",
                config().with(|config| {
                    config.admission_timeout = Duration::ZERO;
                }),
            ),
            (
                "render_timeout",
                config().with(|config| {
                    config.render_timeout = Duration::ZERO;
                }),
            ),
            (
                "work_limit",
                config().with(|config| {
                    config.work_limit = Some(0);
                }),
            ),
            (
                "max_output_bytes",
                config().with(|config| {
                    config.max_output_bytes = 0;
                }),
            ),
            (
                "max_blade_iterations",
                config().with(|config| {
                    config.max_blade_iterations = 0;
                }),
            ),
            (
                "max_blade_expansions",
                config().with(|config| {
                    config.max_blade_expansions = 0;
                }),
            ),
        ] {
            let app = app(config)?;
            let Err(error) = app.boot().await else {
                panic!("boot accepted zero {setting}")
            };
            assert!(
                error
                    .to_string()
                    .contains(&format!("{setting} must be greater than zero")),
                "{error}"
            );
        }
        Ok(())
    }))
}

#[test]
fn default_render_cap_respects_worker_headroom() -> Result<()> {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(2).enable_all();
    let runtime = oxwire::build_runtime(builder, 4).map_err(|error| laravel::Error::new(500, error))?;
    runtime.block_on(bounded(async {
        let router = OxwireServiceProvider::router(app(config())?).await?;
        let status = tokio::spawn(async move { request(router, "/probe/pool").await.0 })
            .await
            .map_err(|error| laravel::Error::new(500, error))?;
        assert_eq!(status, 200);
        Ok(())
    }))
}

#[oxwire::component(view = "admission::review-hook-root")]
#[derive(Default, Serialize, Deserialize)]
struct ReviewHookRoot {
    mode: String,
}

#[oxwire::actions]
impl ReviewHookRoot {
    fn mount(&mut self, mode: String) {
        self.mode = mode;
    }
}

#[oxwire::component(template = "<i>hook child</i>")]
#[derive(Default, Serialize, Deserialize)]
struct ReviewHookChild {}

#[oxwire::actions]
impl ReviewHookChild {
    fn mount(&mut self, mode: String) -> Result<()> {
        let view = match mode.as_str() {
            "tag" => "admission::review-hook-tag",
            "assets" => "admission::review-hook-assets",
            "script" => "admission::review-hook-script",
            "styles" | "scripts" | "config" => {
                let view =
                    laravel::view::view("admission::review-asset-hook", serde_json::json!({"mode": mode}));
                let html = oxwire::render_hook_view(&view)?.to_string();
                let marker = match mode.as_str() {
                    "styles" => "<style",
                    "scripts" => "data-update-uri=",
                    _ => "window.livewireScriptConfig =",
                };
                assert_eq!(html.matches(marker).count(), 1, "{html}");
                return Ok(());
            }
            "layout" => return Ok(()),
            _ => return Err(laravel::abort_with(422, "first child failed")),
        };
        let _ = laravel::view::view(view, ()).render()?;
        Ok(())
    }
}

#[oxwire::component(view = "admission::review-effect-root")]
#[derive(Default, Serialize, Deserialize)]
struct ReviewEffectRoot {
    bad: bool,
}

#[oxwire::actions]
impl ReviewEffectRoot {
    fn mount(&mut self, mode: String) {
        self.bad = mode == "bad";
    }
    pub fn poison(&mut self) {
        self.bad = true;
    }
}

static REVIEW_LEAVES: AtomicUsize = AtomicUsize::new(0);

#[oxwire::component(template = "<i>review leaf</i>")]
#[derive(Default, Serialize, Deserialize)]
struct ReviewLeaf {}

#[oxwire::actions]
impl ReviewLeaf {
    fn mount(&mut self) {
        REVIEW_LEAVES.fetch_add(1, SeqCst);
    }
}

#[test]
fn hook_views_reject_tags_and_effects_before_reentering_the_renderer() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(config())?).await?;
        let before = REVIEW_LEAVES.load(SeqCst);
        for (mode, diagnostic) in [
            (
                "tag",
                "Oxwire component tags cannot render inside a lifecycle hook",
            ),
            ("assets", "Oxwire effects cannot render inside a lifecycle hook"),
            ("script", "Oxwire effects cannot render inside a lifecycle hook"),
        ] {
            let (status, body) = request(router.clone(), &format!("/review-hook/{mode}")).await;
            assert_eq!(status, 500);
            assert!(body.contains(diagnostic), "missing {diagnostic}");
        }
        assert_eq!(REVIEW_LEAVES.load(SeqCst), before);
        Ok(())
    }))
}

#[test]
fn hook_views_claim_page_assets_even_when_discarded() -> Result<()> {
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(config())?).await?;
        for mode in ["layout", "styles", "scripts", "config"] {
            let (status, body) = request(router.clone(), &format!("/review-assets/{mode}")).await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(
                body.matches("<style").count(),
                usize::from(mode != "styles"),
                "{body}"
            );
            assert_eq!(
                body.matches("data-update-uri=").count(),
                usize::from(matches!(mode, "layout" | "styles")),
                "{body}"
            );
            assert!(!body.contains("window.livewireScriptConfig ="), "{body}");
            assert!(body.contains("<i wire:"), "{body}");
        }
        Ok(())
    }))
}

#[test]
fn swallowed_child_error_still_stops_the_next_mount() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(config())?).await?;
        let before = REVIEW_LEAVES.load(SeqCst);
        let (status, _) = request(router, "/review-hook/fail").await;
        // The original child's status survives the discarded Blade-body error.
        assert_eq!(status, 422);
        assert_eq!(REVIEW_LEAVES.load(SeqCst), before);
        Ok(())
    }))
}

#[test]
fn capture_rejects_new_mounts_and_reused_stubs_but_allows_literal_snapshot_text() -> Result<()> {
    let _scenario = SCENARIOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(config())?).await?;
        let before = REVIEW_LEAVES.load(SeqCst);
        let (status, body) = request(router.clone(), "/review-effect/bad").await;
        assert_eq!(status, 500);
        assert!(body.contains("Oxwire effect bodies cannot contain component tags"));
        assert_eq!(REVIEW_LEAVES.load(SeqCst), before);
        let response = send(
            router.clone(),
            Request::get("http://app.test/review-effect/good").body(Body::empty())?,
        )
        .await;
        assert_eq!(response.status(), 200);
        let (parts, body) = response.into_parts();
        let body = to_bytes(body, 2_000_000).await?;
        // Effects retain the authored string, not an Oxwire snapshot attribute.
        assert!(String::from_utf8_lossy(&body).contains("const text ="));
        assert_eq!(REVIEW_LEAVES.load(SeqCst), before + 1);
        let update = payload_request(&String::from_utf8_lossy(&body), &parts.headers, "poison");
        let response = send(router, update).await;
        assert_eq!(response.status(), 500);
        let body = to_bytes(response.into_body(), 2_000_000).await?;
        assert!(
            String::from_utf8_lossy(&body).contains("Oxwire effect bodies cannot contain component tags")
        );
        assert_eq!(REVIEW_LEAVES.load(SeqCst), before + 1);
        Ok(())
    }))
}

#[oxwire::component(
    template = r#"<i>@if(heavy)@spendWork(18000)@repeatText('x', 2500)@endif @if(collection)@foreach(item in [1, 2, 3, 4]){{ item }}@endforeach @endif</i>"#
)]
#[derive(Default, Serialize, Deserialize)]
struct BudgetWorker {
    heavy: bool,
    collection: bool,
}

#[oxwire::actions]
impl BudgetWorker {
    fn mount(&mut self, heavy: Option<bool>) {
        self.heavy = heavy.unwrap_or_default();
    }

    pub fn render_collection(&mut self) {
        self.collection = true;
    }

    pub fn render_heavy(&mut self) {
        self.heavy = true;
    }
}

#[oxwire::component(
    template = r#"<section>@if(first)<oxwire:budget-worker key="first" :heavy="true" />@endif @if(second)<oxwire:budget-worker key="second" :heavy="true" />@endif</section>"#
)]
#[derive(Default, Serialize, Deserialize)]
struct BudgetBranch {
    first: bool,
    second: bool,
}

#[oxwire::actions]
impl BudgetBranch {
    fn mount(&mut self, first: bool, second: bool) {
        self.first = first;
        self.second = second;
    }
}

#[oxwire::component(template = "<i>@if(heavy)@repeatText('x', 1800)@endif</i>")]
#[derive(Default, Serialize, Deserialize)]
struct BudgetHook {
    heavy: bool,
}

#[oxwire::actions]
impl BudgetHook {
    async fn mount(&mut self, heavy: bool, hook: bool) -> Result<()> {
        self.heavy = heavy;
        if hook {
            tokio::task::yield_now().await;
            let _discarded = oxwire::render_hook_view(&laravel::view::view("admission::budget-hook", ()))?;
        }
        Ok(())
    }
}

#[test]
fn parent_and_nested_children_share_output_limit() -> Result<()> {
    oxwire::test::run(async {
        let router = OxwireServiceProvider::router(app(config().with(|config| {
            config.max_output_bytes = 18_000;
        }))?)
        .await?;
        for path in ["/budget/one", "/budget/other"] {
            let (status, html) = request(router.clone(), path).await;
            assert_eq!(status, 200, "{path} must fit on its own");
            assert!(html.contains(&"x".repeat(2500)));
        }
        assert_eq!(request(router, "/budget/two").await.0, 413);
        Ok(())
    })
}

#[test]
fn hook_rendered_view_spends_the_same_output_allowance() -> Result<()> {
    oxwire::test::run(async {
        let router = OxwireServiceProvider::router(app(config().with(|config| {
            // The marked path also charges wrapper and terminal copies.
            config.max_output_bytes = 10_000;
        }))?)
        .await?;
        assert_eq!(request(router.clone(), "/budget/hook").await.0, 200);
        assert_eq!(request(router.clone(), "/budget/hook-view-alone").await.0, 200);
        assert_eq!(request(router, "/budget/hook-and-view").await.0, 413);
        Ok(())
    })
}

#[test]
fn nested_children_share_the_configured_request_work_limit() -> Result<()> {
    oxwire::test::run(async {
        let capped = OxwireServiceProvider::router(app(config().with(|config| {
            config.work_limit = Some(34_000);
        }))?)
        .await?;
        let (status, html) = request(capped.clone(), "/budget/one").await;
        assert_eq!(status, 200, "{html}");
        assert_eq!(request(capped, "/budget/two").await.0, 413);

        let uncapped_request = OxwireServiceProvider::router(app(config())?).await?;
        let (status, html) = request(uncapped_request, "/budget/two").await;
        assert_eq!(status, 200, "{html}");
        Ok(())
    })
}

#[test]
fn validation_expansion_limit_is_request_wide_even_for_json_actions() -> Result<()> {
    oxwire::test::run(bounded(async {
        for (limit, expected) in [(1, 413), (2, 200)] {
            let router =
                OxwireServiceProvider::router(app(config().with(|cfg| cfg.max_validation_paths = limit))?)
                    .await?;
            let update = update_request(router.clone(), "validate_paths").await;
            assert_eq!(send(router, update).await.status(), expected);
        }
        Ok(())
    }))
}

#[test]
fn a_swallowed_updated_hook_limit_stops_later_hooks_and_actions() -> Result<()> {
    oxwire::test::run(bounded(async {
        for (trigger, expected) in [("validation", 413), ("render", 413), ("allowed", 200)] {
            let router = OxwireServiceProvider::router(app(config().with(|cfg| {
                cfg.max_validation_paths = if trigger == "validation" { 1 } else { 2 };
                if trigger == "render" {
                    cfg.max_output_bytes = 3000;
                }
            }))?)
            .await?;
            let update = update_request(router.clone(), "after_limit").await;
            let (parts, body) = update.into_parts();
            let mut payload: serde_json::Value = serde_json::from_slice(&to_bytes(body, 2_000_000).await?)?;
            payload["components"][0]["updates"] = serde_json::json!({"proof": trigger, "next": true});
            AFTER_LIMIT.store(0, SeqCst);
            SWALLOWED_LIMIT.store(0, SeqCst);
            let response = send(
                router,
                Request::from_parts(parts, Body::from(payload.to_string())),
            )
            .await;
            assert_eq!(response.status(), expected, "{trigger}");
            assert_eq!(SWALLOWED_LIMIT.load(SeqCst), usize::from(expected == 413));
            assert_eq!(AFTER_LIMIT.load(SeqCst), if expected == 200 { 2 } else { 0 });
        }
        Ok(())
    }))
}

#[test]
fn exceeding_default_blade_work_limit_returns_413() -> Result<()> {
    oxwire::test::run(async {
        // The default Oxwire configuration sets no additional request work cap.
        let router = OxwireServiceProvider::router(app(config())?).await?;
        let (status, body) = request(router, "/budget/engine-work-limit").await;
        assert_eq!(status, 413, "{body}");
        Ok(())
    })
}

#[test]
fn update_roots_share_work_and_each_update_gets_a_fresh_budget() -> Result<()> {
    oxwire::test::run(async {
        let router = OxwireServiceProvider::router(app(config().with(|config| {
            config.work_limit = Some(34_000);
        }))?)
        .await?;
        let initial = send(
            router.clone(),
            Request::get("http://app.test/budget/bundle")
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("{error}")),
        )
        .await;
        assert_eq!(initial.status(), 200);
        let (parts, body) = initial.into_parts();
        let body = to_bytes(body, 2_000_000).await?;
        let html = std::str::from_utf8(&body)?;

        let response = send(
            router.clone(),
            bundle_request(html, &parts.headers, "render_heavy", 2),
        )
        .await;
        assert_eq!(response.status(), 413);
        for _ in 0..2 {
            let response = send(
                router.clone(),
                payload_request(html, &parts.headers, "render_heavy"),
            )
            .await;
            assert_eq!(response.status(), 200);
        }
        Ok(())
    })
}

#[test]
fn hook_views_require_admission_and_render_from_update_actions() -> Result<()> {
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(config())?).await?;
        let (status, body) = request(router.clone(), "/outside-admission").await;
        assert_eq!(status, 500);
        assert!(body.contains("without admission"));
        let update = update_request(router.clone(), "render_hook").await;
        let response = send(router, update).await;
        assert_eq!(response.status(), 200);
        let body = to_bytes(response.into_body(), 2_000_000).await?;
        assert!(String::from_utf8_lossy(&body).contains(&"h".repeat(3500)));
        Ok(())
    }))
}

#[test]
fn streaming_blade_limit_returns_413_before_commit_and_clean_eof_after_commit() -> Result<()> {
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(config().with(|config| {
            config.max_output_bytes = 3000;
        }))?)
        .await?;
        let update = update_request(router.clone(), "render_hook").await;
        let response = send(router.clone(), update).await;
        assert_eq!(response.status(), 413);
        assert!(!response.headers().contains_key("x-livewire-stream"));
        let update = update_request(router.clone(), "stream_then_render_hook").await;
        let response = send(router, update).await;
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["x-livewire-stream"], "1");
        let body = to_bytes(response.into_body(), 2_000_000).await?;
        let frame: serde_json::Value = serde_json::from_slice(&body)?;
        assert_eq!(frame["body"]["content"], "first");
        assert!(frame.get("components").is_none());
        Ok(())
    }))
}

#[test]
fn update_roots_share_blade_iterations_and_expansions() -> Result<()> {
    oxwire::test::run(bounded(async {
        for (config, limit) in [
            (
                config().with(|config| {
                    config.max_blade_iterations = 6;
                }),
                "loop iteration",
            ),
            (
                config().with(|config| {
                    config.max_blade_expansions = 12;
                }),
                "collection expansion",
            ),
        ] {
            let router = OxwireServiceProvider::router(app(config)?).await?;
            let initial = send(
                router.clone(),
                Request::get("http://app.test/budget/bundle").body(Body::empty())?,
            )
            .await;
            assert_eq!(initial.status(), 200);
            let (parts, body) = initial.into_parts();
            let body = to_bytes(body, 2_000_000).await?;
            let html = std::str::from_utf8(&body)?;
            let single = payload_request(html, &parts.headers, "render_collection");
            let response = send(router.clone(), single).await;
            assert_eq!(response.status(), 200, "one root must fit the {limit} cap");

            let bundle = bundle_request(html, &parts.headers, "render_collection", 2);
            let response = send(router, bundle).await;
            assert_eq!(response.status(), 413, "expected the {limit} cap to be shared");
        }
        Ok(())
    }))
}

#[test]
fn lazy_placeholders_share_the_page_blade_allowance() -> Result<()> {
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(config().with(|config| {
            config.max_blade_iterations = 6;
            config.component_placeholder = Some("admission::budget-placeholder".into());
        }))?)
        .await?;
        let (status, html) = request(router.clone(), "/budget/lazy-one").await;
        assert_eq!(status, 200, "{html}");
        assert!(html.contains("__lazyLoad"));
        assert!(html.contains("pending 1234"));
        assert!(!html.contains("<!--[if BLOCK]"));
        let (status, body) = request(router, "/budget/lazy-two").await;
        assert_eq!(
            status,
            413,
            "{}",
            body.split("<title>")
                .nth(1)
                .and_then(|title| title.split("</title>").next())
                .unwrap_or("")
        );
        Ok(())
    }))
}

#[test]
fn blade_authoring_and_output_limits_have_distinct_statuses_on_pages_and_updates() -> Result<()> {
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(config().with(|config| {
            config.max_output_bytes = 3000;
        }))?)
        .await?;
        assert_eq!(request(router.clone(), "/budget/hook").await.0, 413);
        let update = update_request(router.clone(), "render_hook").await;
        assert_eq!(send(router.clone(), update).await.status(), 413);
        let (status, body) = request(router.clone(), "/authoring-limit").await;
        assert_eq!(status, 500);
        assert!(body.contains("template directive expansion depth exceeded"));
        let update = update_request(router.clone(), "render_authoring_limit").await;
        let response = send(router, update).await;
        assert_eq!(response.status(), 500);
        let body = to_bytes(response.into_body(), 2_000_000).await?;
        assert!(String::from_utf8_lossy(&body).contains("template directive expansion depth exceeded"));
        Ok(())
    }))
}

static POISON_TRIGGERED: AtomicUsize = AtomicUsize::new(0);
static POISON_LATER: AtomicUsize = AtomicUsize::new(0);

fn catch_hook_view_limit() {
    let Err(err) = oxwire::render_hook_view(&laravel::view::view("admission::engine-work-limit", ())) else {
        panic!("hook view must exhaust request work");
    };
    assert_eq!(err.status(), 413);
    POISON_TRIGGERED.fetch_add(1, SeqCst);
}

#[oxwire::form]
#[derive(Default, Serialize, Deserialize)]
struct PoisonFirstForm {}

impl oxwire::FormHooks for PoisonFirstForm {
    fn boot(&mut self, cx: &mut oxwire::Cx) -> Result<()> {
        if cx.page_url().ends_with("/form") {
            catch_hook_view_limit();
        }
        Ok(())
    }
}

#[oxwire::form]
#[derive(Default, Serialize, Deserialize)]
struct PoisonSecondForm {}

impl oxwire::FormHooks for PoisonSecondForm {
    fn boot(&mut self, cx: &mut oxwire::Cx) -> Result<()> {
        if cx.page_url().ends_with("/form") {
            POISON_LATER.fetch_add(1, SeqCst);
        }
        Ok(())
    }
}

#[derive(Default)]
struct PoisonFeature;

impl oxwire::Feature<PoisonProbe> for PoisonFeature {
    fn hook(&self, _: &mut PoisonProbe, phase: oxwire::Lifecycle<'_>, _: &mut oxwire::Cx) -> Result<()> {
        if matches!(
            phase,
            oxwire::Lifecycle::Mount | oxwire::Lifecycle::Rendered(_) | oxwire::Lifecycle::Dehydrate
        ) && POISON_TRIGGERED.load(SeqCst) != 0
        {
            POISON_LATER.fetch_add(1, SeqCst);
        }
        Ok(())
    }
}

#[oxwire::component(template = "<i>poison probe</i>", features(PoisonFeature))]
#[derive(Default, Serialize, Deserialize)]
struct PoisonProbe {
    mode: String,
    first: PoisonFirstForm,
    second: PoisonSecondForm,
}

impl oxwire::Hooks for PoisonProbe {
    fn boot(&mut self, _: &mut oxwire::Cx) -> Result<()> {
        if self.mode == "form" {
            POISON_LATER.fetch_add(1, SeqCst);
        }
        Ok(())
    }

    fn rendered(&mut self, _: &str, _: &mut oxwire::Cx) {
        if self.mode == "rendered" {
            catch_hook_view_limit();
        } else if POISON_TRIGGERED.load(SeqCst) != 0 {
            POISON_LATER.fetch_add(1, SeqCst);
        }
    }

    fn dehydrate(&mut self, _: &mut oxwire::Cx) {
        if self.mode == "dehydrate" {
            catch_hook_view_limit();
        } else if POISON_TRIGGERED.load(SeqCst) != 0 {
            POISON_LATER.fetch_add(1, SeqCst);
        }
    }

    fn dehydrate_property(&mut self, _: &str, _: &mut oxwire::Cx) -> Result<()> {
        if POISON_TRIGGERED.load(SeqCst) != 0 {
            POISON_LATER.fetch_add(1, SeqCst);
        }
        Ok(())
    }
}

struct PoisonRule(bool);

impl laravel::validation::ValidationRule for PoisonRule {
    async fn validate(
        &self,
        _: &laravel::validation::Field<'_>,
    ) -> std::result::Result<(), laravel::validation::RuleError> {
        if self.0 {
            catch_hook_view_limit();
        } else {
            POISON_LATER.fetch_add(1, SeqCst);
        }
        Ok(())
    }
}

#[oxwire::actions]
impl PoisonProbe {
    fn mount(&mut self, mode: String) {
        self.mode = mode;
        if self.mode == "mount" {
            catch_hook_view_limit();
        }
    }

    pub fn poison_action(&mut self) {
        catch_hook_view_limit();
    }

    #[on("trigger-poison")]
    pub fn poison_listener(&mut self) {
        catch_hook_view_limit();
    }

    #[on("poison-listener")]
    pub fn later_listener(&mut self) {
        POISON_LATER.fetch_add(1, SeqCst);
    }

    pub fn later_action(&mut self) {
        POISON_LATER.fetch_add(1, SeqCst);
    }

    pub async fn poison_validation(&mut self, #[cx] cx: &mut oxwire::Cx) -> Result<()> {
        #[derive(Serialize, oxwire::Rules)]
        struct Input {
            name: &'static str,
            other: &'static str,
        }

        cx.with_validator(|validator| {
            validator.after(|_, _| {
                POISON_LATER.fetch_add(1, SeqCst);
            });
        });
        let rules = oxwire::ValidationRules::new()
            .field("name", [("poison", oxwire::Rule::custom(PoisonRule(true)))])
            .field("other", [("later", oxwire::Rule::custom(PoisonRule(false)))]);
        let Err(error) = cx
            .validate_with(
                &Input {
                    name: "name",
                    other: "other",
                },
                rules,
            )
            .await
        else {
            panic!("poisoned rule must abort validation")
        };
        assert_eq!(error.status(), 413);
        Ok(())
    }

    pub async fn poison_after(&mut self, #[cx] cx: &mut oxwire::Cx) -> Result<()> {
        #[derive(Serialize, oxwire::Rules)]
        struct Input {
            name: &'static str,
        }

        cx.with_validator(|validator| {
            validator.after(|_, _| catch_hook_view_limit());
            validator.after(|_, _| {
                POISON_LATER.fetch_add(1, SeqCst);
            });
        });
        let rules = oxwire::ValidationRules::new().field("name", [("required", oxwire::Rule::required())]);
        let Err(error) = cx.validate_with(&Input { name: "name" }, rules).await else {
            panic!("poisoned after-callback must abort validation")
        };
        assert_eq!(error.status(), 413);
        Ok(())
    }
}

#[test]
fn caught_request_poison_stops_each_following_callback() -> Result<()> {
    oxwire::test::run(bounded(async {
        let router = OxwireServiceProvider::router(app(config())?).await?;
        for stage in ["form", "mount", "rendered", "dehydrate"] {
            POISON_TRIGGERED.store(0, SeqCst);
            POISON_LATER.store(0, SeqCst);
            let (status, body) = request(router.clone(), &format!("/poison-probe/{stage}")).await;
            assert_eq!(status, 413, "{stage}: {body}");
            assert_eq!(POISON_TRIGGERED.load(SeqCst), 1, "{stage}");
            assert_eq!(POISON_LATER.load(SeqCst), 0, "{stage}");
        }

        for stage in ["poison_action", "poison_validation", "poison_after", "__dispatch"] {
            POISON_TRIGGERED.store(0, SeqCst);
            POISON_LATER.store(0, SeqCst);
            let response = send(
                router.clone(),
                Request::get("http://app.test/poison-probe/normal").body(Body::empty())?,
            )
            .await;
            assert_eq!(response.status(), 200);
            let (head, body) = response.into_parts();
            let html = to_bytes(body, 2_000_000).await?;
            let payload = payload_request(&String::from_utf8_lossy(&html), &head.headers, stage);
            let (head, body) = payload.into_parts();
            let mut payload: serde_json::Value = serde_json::from_slice(&to_bytes(body, 2_000_000).await?)?;
            let calls = payload["components"][0]["calls"].as_array_mut().expect("calls");
            if stage == "__dispatch" {
                calls[0]["params"] = serde_json::json!(["trigger-poison", []]);
            }
            calls.push(serde_json::json!({"method":"__dispatch","params":["poison-listener",[]]}));
            calls.push(serde_json::json!({"method":"later_action","params":[]}));
            let response = send(
                router.clone(),
                Request::from_parts(head, Body::from(payload.to_string())),
            )
            .await;
            assert_eq!(response.status(), 413, "{stage}");
            assert_eq!(POISON_TRIGGERED.load(SeqCst), 1, "{stage}");
            assert_eq!(POISON_LATER.load(SeqCst), 0, "{stage}");
        }
        Ok(())
    }))
}

#[oxwire::component(template = "<i>response hook probe</i>")]
#[derive(Default, Serialize, Deserialize)]
struct ResponseHookProbe {}

#[oxwire::actions]
impl ResponseHookProbe {
    pub fn update(&mut self) {}
}

#[test]
fn a_later_response_hook_cannot_make_a_durable_write_after_exhaustion() -> Result<()> {
    oxwire::test::run(bounded(async {
        let path = std::env::temp_dir().join(format!("oxwire-late-response-write-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let write_path = path.clone();
        let provider = OxwireServiceProvider::default()
            .on_response(|_| {
                let error =
                    oxwire::render_hook_view(&laravel::view::view("admission::engine-work-limit", ()))
                        .err()
                        .unwrap_or_else(|| panic!("response hook did not exhaust the Blade budget"));
                assert_eq!(error.status(), 413);
                Ok(())
            })
            .on_response(move |_| {
                std::fs::write(&write_path, "late callback wrote to disk")?;
                Ok(())
            });
        let router = OxwireServiceProvider::router(app_with_provider(config(), provider)?).await?;
        let response = send(
            router.clone(),
            Request::get("http://app.test/response-hook-probe").body(Body::empty())?,
        )
        .await;
        assert_eq!(response.status(), 200);
        let (head, body) = response.into_parts();
        let html = to_bytes(body, 2_000_000).await?;
        let payload = payload_request(&String::from_utf8_lossy(&html), &head.headers, "update");
        let response = send(router, payload).await;
        let wrote = path.exists();
        if wrote {
            std::fs::remove_file(&path)?;
        }
        assert_eq!(response.status(), 413);
        assert!(!wrote);
        Ok(())
    }))
}
