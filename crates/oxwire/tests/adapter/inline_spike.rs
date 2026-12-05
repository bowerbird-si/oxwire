//! Reproducible tests and paired baseline/inline timings for the throwaway spike.
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    thread::ThreadId,
    time::{Duration, Instant},
};

use super::*;

#[cfg(feature = "spike-inline")]
static LATE_FAILURE_SIBLINGS: AtomicUsize = AtomicUsize::new(0);
static DEPTH_MOUNTS: AtomicUsize = AtomicUsize::new(0);

static MOUNT_THREADS: Mutex<Option<HashSet<ThreadId>>> = Mutex::new(None);

tokio::task_local! {
    static TX_OWNER: (ThreadId, Option<tokio::task::Id>);
}

fn record_mount_thread() {
    if let Ok(mut threads) = MOUNT_THREADS.lock()
        && let Some(threads) = threads.as_mut()
    {
        threads.insert(std::thread::current().id());
    }
}

#[oxwire::component(template = "<i>{{ index }}</i>")]
#[derive(Serialize, Deserialize, Default)]
struct InlineSpikeLight {
    index: u32,
}

#[oxwire::actions]
impl InlineSpikeLight {
    fn mount(&mut self, index: u32) {
        record_mount_thread();
        self.index = index + 1;
    }
}

#[oxwire::component(view = "oxwire-test::inline-spike-parent")]
#[derive(Serialize, Deserialize, Default)]
struct InlineSpikeParent {
    mode: String,
    swapped: bool,
}

#[oxwire::actions]
impl InlineSpikeParent {
    fn mount(&mut self, mode: String) {
        self.mode = mode;
    }

    pub fn swap(&mut self) {
        self.swapped = true;
    }
}

fn trace(cx: &mut Cx, event: String) {
    if let Some(session) = cx.session() {
        let mut events = session.get::<Vec<String>>("inline-trace").unwrap_or_default();
        events.push(event);
        session.put("inline-trace", events);
    }
}

impl oxwire::Hooks for InlineSpikeParent {
    fn rendered(&mut self, html: &str, cx: &mut Cx) {
        trace(
            cx,
            format!("parent:rendered:once={}", html.contains("<b>once</b>")),
        );
    }

    fn dehydrate(&mut self, cx: &mut Cx) {
        trace(cx, "parent:dehydrate".into());
    }
}

#[oxwire::component(view = "oxwire-test::inline-spike-child")]
#[derive(Serialize, Deserialize, Default)]
struct InlineSpikeChild {
    label: String,
    mode: String,
    proof: String,
}

#[oxwire::actions]
impl InlineSpikeChild {
    async fn mount(&mut self, #[cx] cx: &mut Cx, label: String, mode: String) -> Result<()> {
        self.label = label;
        self.mode = mode;
        #[cfg(feature = "spike-inline")]
        if self.label == "keep" && matches!(self.mode.as_str(), "error" | "panic") {
            LATE_FAILURE_SIBLINGS.fetch_add(1, Relaxed);
        }
        record_mount_thread();
        trace(cx, format!("{}:mount:start", self.label));
        let ms = if self.mode == "bench-slow" { 80 } else { 20 };
        tokio::time::sleep(Duration::from_millis(ms)).await;
        trace(cx, format!("{}:mount:end", self.label));
        match self.mode.as_str() {
            "error" if self.label == "discarded" => {
                return Err(laravel::abort_with(422, "spike mount error"));
            }
            "panic" if self.label == "discarded" => panic!("spike mount panic"),
            "skip" if self.label == "discarded" => cx.skip_render(),
            "pool" if self.label == "discarded" => {
                let worker = tokio::task::spawn_blocking(|| ());
                tokio::time::timeout(Duration::from_millis(100), worker)
                    .await
                    .map_err(|_| laravel::abort_with(503, "blocking pool dependency starved"))?
                    .map_err(|error| laravel::Error::new(500, error))?;
            }
            "worker" if self.label == "discarded" => {
                tokio::time::timeout(Duration::from_millis(100), tokio::spawn(async { 42 }))
                    .await
                    .map_err(|_| laravel::abort_with(503, "async worker dependency starved"))?
                    .map_err(|error| laravel::Error::new(500, error))?;
            }
            "transaction" => match db::query!("SELECT note FROM inline_tx_probe").select_one().await {
                Err(error) if error.to_string().contains("transaction open in another task") => {
                    eprintln!("Laravel transaction probe: {error}");
                    return Err(laravel::abort_with(
                        409,
                        "transaction cannot join from blocking render",
                    ));
                }
                result => {
                    let row = result?.ok_or_else(|| laravel::abort(500))?;
                    let note: String = row.try_get("note")?;
                    let actual = (std::thread::current().id(), tokio::task::try_id());
                    let same = TX_OWNER
                        .try_with(|expected| actual == *expected)
                        .unwrap_or_default();
                    self.proof = format!("{note}|same-poll={same}|spawned={}", actual.1.is_some());
                }
            },
            "context" => {
                let context = laravel::context::Context::current().ok_or_else(|| laravel::abort(500))?;
                let session = cx.extract::<laravel::session::Session>().await?;
                let auth = cx.extract::<Auth<Member>>().await?;
                let user = auth.user().await?.ok_or_else(|| laravel::abort(403))?;
                let mut hits = session.get::<u32>("inline-context-hits").unwrap_or_default();
                hits += 1;
                session.put("inline-context-hits", hits);
                let db = db::query!("SELECT 42").select_one().await?.is_some();
                let locale = laravel::context::get_hidden::<String>("oxblade.locale");
                self.proof = format!(
                    "{}:{}:{}:{db}:{}:{}",
                    context.is_request(),
                    user.id,
                    hits,
                    laravel::config().app.name,
                    locale.as_deref().unwrap_or("(none)")
                );
            }
            _ => {}
        }
        Ok(())
    }
}

impl oxwire::Hooks for InlineSpikeChild {
    fn rendered(&mut self, html: &str, cx: &mut Cx) {
        trace(
            cx,
            format!("{}:rendered:once={}", self.label, html.contains("<b>once</b>")),
        );
    }

    fn dehydrate(&mut self, cx: &mut Cx) {
        trace(cx, format!("{}:dehydrate", self.label));
    }
}

#[oxwire::component(
    template = "<i>{{ remaining }}@if(remaining > 0)<oxwire:inline-spike-depth :remaining=\"remaining - 1\" />@endif</i>"
)]
#[derive(Serialize, Deserialize, Default)]
struct InlineSpikeDepth {
    remaining: u32,
}

#[oxwire::actions]
impl InlineSpikeDepth {
    async fn mount(&mut self, remaining: u32) {
        tokio::task::yield_now().await;
        self.remaining = remaining;
        DEPTH_MOUNTS.fetch_add(1, Relaxed);
    }
}

struct ContextSetup;

impl Middleware for ContextSetup {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        oxblade_laravel::translation::set_locale("fr")?;
        Ok(next.run(request).await)
    }
}

struct RequestTransaction;

impl Middleware for RequestTransaction {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if request.path().ends_with("/transaction") {
            db::connection("inline-spike")?
                .transaction(async |_| {
                    db::query!("CREATE TABLE inline_tx_probe (note TEXT NOT NULL)")
                        .statement()
                        .await?;
                    db::query!("INSERT INTO inline_tx_probe VALUES ('uncommitted-row')")
                        .statement()
                        .await?;
                    let owner = (std::thread::current().id(), tokio::task::try_id());
                    Ok(TX_OWNER.scope(owner, next.run(request)).await)
                })
                .await
                .map_err(Into::into)
        } else {
            Ok(next.run(request).await)
        }
    }
}

fn application_for_spike() -> TestResult<Application> {
    Ok(auth_app(OxwireServiceProvider::default())
        .with_env("APP_NAME", "Inline Spike")
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.prepend(RequestTransaction);
            });
        })
        .with_config(|config, _| {
            config.app.base_path =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/inline-spike-app");
            let mut connection = ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "inline-spike".into();
            config.database.add_connection("inline-spike", connection);
            // Recursing while holding an ancestor permit would deadlock at one.
            config.section_mut::<oxwire::OxwireConfig>().concurrent_mounts = 2;
        })
        .with_routing(|routing, _| {
            routing.web(|routes| {
                routes
                    .get(
                        "/inline-spike/{mode}",
                        oxwire::page::<InlineSpikeParent>()
                            .layout("oxwire-test::stack-layout")
                            .handler(),
                    )
                    .middleware(ContextSetup);
                routes.get("/inline-trace", |session: laravel::session::Session| async move {
                    let events = session.get::<Vec<String>>("inline-trace").unwrap_or_default();
                    axum::Json(events)
                });
            });
        })
        .try_create()?)
}

async fn router() -> TestResult<axum::Router> {
    Ok(OxwireServiceProvider::router(application_for_spike()?)
        .await
        .map_err(|e| e.to_string())?)
}

async fn get(
    router: &axum::Router,
    path: &str,
    cookies: Option<&str>,
) -> TestResult<(StatusCode, String, String)> {
    let mut request = HttpRequest::get(format!("{ORIGIN}{path}"));
    if let Some(cookies) = cookies {
        request = request.header(header::COOKIE, cookies);
    }
    let response = router.clone().oneshot(request.body(Body::empty())?).await?;
    let status = response.status();
    let cookies = response_cookies(&response);
    let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
    Ok((status, cookies, html))
}

async fn events(router: &axum::Router, cookie: &str) -> TestResult<Vec<String>> {
    let (status, _, log) = get(router, "/inline-trace", Some(cookie)).await?;
    assert_eq!(status, 200);
    Ok(serde_json::from_str(&log)?)
}

fn scenario_runtime(max: usize, threads: Arc<AtomicUsize>) -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(max)
        .on_thread_start(move || {
            threads.fetch_add(1, Relaxed);
        })
        .enable_all()
        .build()
}

#[test]
#[cfg(feature = "spike-inline")]
fn inline_spike_semantics() -> TestResult {
    let runtime = scenario_runtime(1, Arc::default())?;
    runtime.block_on(async { tokio::time::timeout(Duration::from_secs(8), async {
        let router = router().await?;
        let (login_status, login_cookie, _) = get(&router, "/test-sign-in", None).await?;
        assert_eq!(login_status, 302);
        let (status, cookies, html) = get(&router, "/inline-spike/context", Some(&login_cookie)).await?;
        assert_eq!(status, 200, "{html}");
        assert!(html.contains(r#"<div id="capture">"#), "{html}");
        assert!(html.contains("<label>keep</label>"), "{html}");
        assert!(!html.contains("<b>once</b>"), "{html}");
        assert!(!html.contains("<label>discarded</label>"), "{html}");
        assert!(html.contains("true:1:2:true:Inline Spike:fr"), "{html}");
        assert!(html.contains("Suivant"), "{html}");
        let snapshot = attribute(&html, "wire:snapshot")?;
        let signed: Value = serde_json::from_str(&snapshot)?;
        let keep = oxwire::encode_child_key("keep");
        let discarded = oxwire::encode_child_key("discarded");
        let fresh = oxwire::encode_child_key("fresh");
        let logged = events(&router, &cookies).await?;
        println!("Rust page hooks={logged:?} signed keys={:?}", signed["memo"]["kids"]);
        assert_eq!(logged, [
            "discarded:mount:start", "discarded:mount:end", "discarded:rendered:once=true",
            "discarded:dehydrate", "keep:mount:start", "keep:mount:end",
            "keep:rendered:once=false", "keep:dehydrate", "parent:rendered:once=false", "parent:dehydrate",
        ]);
        assert_eq!(signed["memo"]["kids"][&discarded]["name"], "inline-spike-child", "{signed}");
        let keep_id = attribute(html.split_once("id=\"capture\">").ok_or("missing capture")?.1, "wire:id")?;
        let page = Page { token: attribute(&html, "data-csrf")?, snapshot, cookies };
        let response = send(&router, &page, &page.token, vec![component(&page, json!({}), json!([action("swap", json!([]))]))]).await?;
        let status = response.status();
        let cookies = response_cookies(&response);
        let body = to_bytes(response.into_body(), 2_000_000).await?;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let response: Value = serde_json::from_slice(&body)?;
        let after = response["components"][0]["effects"]["html"].as_str().ok_or("missing update HTML")?;
        assert!(after.contains(&format!("<article wire:id=\"{keep_id}\" wire:name=\"inline-spike-child\" wire:key=\"{keep}\"></article>")), "{after}");
        assert!(after.contains("<label>fresh</label><b>once</b>"), "{after}");
        assert!(after.contains("true:1:3:true:Inline Spike:fr"), "{after}");
        let signed: Value = serde_json::from_str(response["components"][0]["snapshot"].as_str().ok_or("missing signed snapshot")?)?;
        assert_eq!(signed["memo"]["kids"][&fresh]["name"], "inline-spike-child", "{signed}");
        assert!(signed["memo"]["kids"].get(&discarded).is_none());
        let all_events = events(&router, &cookies).await?;
        let new_events = all_events.strip_prefix(logged.as_slice()).ok_or("lost page session events")?;
        println!("Rust update hooks={new_events:?} signed keys={:?}", signed["memo"]["kids"]);
        assert_eq!(new_events, [
            "fresh:mount:start", "fresh:mount:end", "fresh:rendered:once=true", "fresh:dehydrate",
            "parent:rendered:once=true", "parent:dehydrate",
        ]);

        let (status, _, gated) = get(&router, "/inline-spike/gate", None).await?;
        assert_eq!(status, 200, "{gated}");
        assert_eq!(DEPTH_MOUNTS.load(Relaxed), 1, "the tag in the second @once must not mount");
        assert!(!gated.contains("wire:name=\"inline-spike-depth\""));
        let (status, _, captures) = get(&router, "/inline-spike/capture", None).await?;
        assert_eq!(status, 200, "{captures}");
        assert!(captures.contains("<aside>fallback</aside>"), "Oxblade sections are renderer-local: {captures}");

        let (status, _, deep) = get(&router, "/inline-spike/deep", None).await?;
        assert_eq!(status, 200, "{deep}");
        assert_eq!(deep.matches("wire:name=\"inline-spike-depth\"").count(), 5);
        let (status, _, skipped) = get(&router, "/inline-spike/skip", None).await?;
        assert_eq!(status, 200, "{skipped}");
        assert!(skipped.contains("<label>keep</label><b>once</b>"), "{skipped}");
        let (status, _, _) = get(&router, "/inline-spike/error", Some(&page.cookies)).await?;
        assert_eq!(status, 422);
        let (status, _, _) = get(&router, "/inline-spike/panic", None).await?;
        assert_eq!(status, 500);
        assert_eq!(LATE_FAILURE_SIBLINGS.load(Relaxed), 0);
        let (status, _, _) = get(&router, "/inline-spike/plain", None).await?;
        assert_eq!(status, 200, "a panic must not poison the next render");
        let wrong_thread = tokio::spawn(async {
            tokio::runtime::Handle::current().block_on(std::future::ready(()));
        }).await;
        assert!(wrong_thread.is_err_and(|e| e.is_panic()), "worker must reject block_on");
        let (status, _, body) = get(&router, "/inline-spike/transaction", None).await?;
        if cfg!(feature = "spike-in-place") {
            assert_eq!(status, 200, "{body}");
            assert!(body.contains("uncommitted-row|same-poll=true"), "{body}");
        } else {
            assert_eq!(status, 409, "{body}");
        }
        let (status, _, _) = get(&router, "/inline-spike/pool", None).await?;
        // This scenario runs on Runtime::block_on's entry thread, with no scheduler
        // core to hand off. The saturation probe below uses a real worker.
        assert_eq!(status.as_u16(), if cfg!(feature = "spike-in-place") { 200 } else { 503 });
        Ok(())
    }).await })?
}

#[cfg(feature = "spike-in-place")]
#[tokio::test]
async fn inline_spike_current_thread_falls_back() -> TestResult {
    assert_eq!(
        tokio::runtime::Handle::current().runtime_flavor(),
        tokio::runtime::RuntimeFlavor::CurrentThread
    );
    let router = router().await?;
    let (status, _, html) = get(&router, "/inline-spike/plain", None).await?;
    assert_eq!(status, 200, "{html}");
    let mounted: Value = serde_json::from_str(&attribute(&html, "wire:snapshot")?)?;
    assert!(mounted["memo"]["kids"].get("keep").is_some());
    // Discovery replay omits the discarded child's descriptor. The in-place path retains it.
    assert!(mounted["memo"]["kids"].get("discarded").is_none());
    let page = page(&router, "/inline-spike/plain", None).await?;
    let result = update(
        &router,
        &page,
        vec![component(&page, json!({}), json!([action("swap", json!([]))]))],
    )
    .await?;
    assert!(
        result["components"][0]["effects"]["html"]
            .as_str()
            .is_some_and(|html| html.contains("fresh"))
    );
    Ok(())
}

#[cfg(feature = "spike-in-place")]
#[test]
fn inline_spike_worker_saturation() -> TestResult {
    for cap in [1, 2] {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .max_blocking_threads(cap)
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let router = router().await?;
            // Spawn both requests on the scheduler worker, not the runtime's entry thread.
            let (worker, pool) = tokio::time::timeout(
                Duration::from_secs(3),
                tokio::spawn(async move {
                    let worker = get(&router, "/inline-spike/worker", None)
                        .await
                        .map_err(|e| e.to_string())?
                        .0;
                    let pool = get(&router, "/inline-spike/pool", None)
                        .await
                        .map_err(|e| e.to_string())?
                        .0;
                    Ok::<_, String>((worker, pool))
                }),
            )
            .await???;
            println!(
                "worker saturation: workers=1 cap={cap} inner_spawn={worker} inner_spawn_blocking={pool}"
            );
            assert_eq!(worker, 200);
            assert_eq!(pool.as_u16(), if cap == 1 { 503 } else { 200 });
            Ok::<_, Box<dyn std::error::Error>>(())
        })?;
    }
    Ok(())
}

#[cfg(feature = "spike-in-place")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inline_spike_laravel_server() -> TestResult {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let address = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let server = tokio::spawn(application_for_spike()?.serve(address));
    let response = tokio::time::timeout(Duration::from_secs(4), async {
        let mut client = loop {
            match tokio::net::TcpStream::connect(address).await {
                Ok(client) => break client,
                Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        };
        client
            .write_all(
                b"GET /inline-spike/transaction HTTP/1.1\r\nHost: app.test\r\nConnection: close\r\n\r\n",
            )
            .await?;
        let mut response = String::new();
        client.read_to_string(&mut response).await?;
        Ok::<_, std::io::Error>(response)
    })
    .await;
    server.abort();
    let _ = server.await;
    let response = response??;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        response.contains("uncommitted-row|same-poll=true|spawned=true"),
        "{response}"
    );
    println!("Laravel Application::serve HTTP loopback: 200, uncommitted-row, same-poll=true");
    Ok(())
}

#[test]
#[ignore = "timing experiment; run one test process at a time"]
fn inline_spike_bench() -> TestResult {
    let cap = std::env::var("OXWIRE_SPIKE_BLOCKING_CAP").map_or(512, |s| s.parse().unwrap_or(512));
    let path = if std::env::var_os("OXWIRE_SPIKE_LIGHT_MOUNTS").is_some() {
        "/inline-spike/bench-light"
    } else if std::env::var_os("OXWIRE_SPIKE_SLOW_MOUNTS").is_some() {
        "/inline-spike/bench-slow"
    } else {
        "/inline-spike/bench"
    };
    for n in [1, 50] {
        let threads = Arc::new(AtomicUsize::new(0));
        let runtime = scenario_runtime(cap, threads.clone())?;
        runtime.block_on(async {
            let router = router().await?;
            let (status, _, html) = get(&router, path, None).await?;
            assert_eq!(status, 200, "{html}");
            if path.ends_with("bench-light") {
                assert_eq!(html.matches("wire:name=\"inline-spike-light\"").count(), 20);
            }
            for round in 1..=5 {
                if let Ok(mut slot) = MOUNT_THREADS.lock() { *slot = Some(HashSet::new()); }
                let barrier = Arc::new(tokio::sync::Barrier::new(n + 1));
                let mut set = tokio::task::JoinSet::new();
                let submitted = Instant::now();
                for _ in 0..n {
                    let (router, barrier) = (router.clone(), barrier.clone());
                    set.spawn(async move {
                        barrier.wait().await;
                        let start = Instant::now();
                        let result = get(&router, path, None).await.map_err(|err| err.to_string());
                        let finished = Instant::now();
                        ((finished - start).as_secs_f64() * 1000.0,
                            (finished - submitted).as_secs_f64() * 1000.0, result)
                    });
                }
                let start = Instant::now();
                barrier.wait().await;
                let mut latencies = Vec::new();
                let mut queued = Vec::new();
                while let Some(item) = set.join_next().await {
                    let (ms, submitted_ms, response) = item?;
                    assert_eq!(response?.0, 200);
                    latencies.push(ms);
                    queued.push(submitted_ms);
                }
                latencies.sort_by(f64::total_cmp);
                queued.sort_by(f64::total_cmp);
                let mount_threads = MOUNT_THREADS.lock().ok().and_then(|mut slot| slot.take()).map_or(0, |ids| ids.len());
                println!(
                    "inline={} in_place={} path={path} n={n} cap={cap} round={round} wall_ms={:.2} p50_ms={:.2} p95_ms={:.2} max_ms={:.2} submitted_p95_ms={:.2} extra_tokio_threads={} mount_threads={mount_threads}",
                    cfg!(feature = "spike-inline"), cfg!(feature = "spike-in-place"), start.elapsed().as_secs_f64() * 1000.0,
                    latencies[n.div_ceil(2) - 1], latencies[(95*n).div_ceil(100) - 1], latencies[n - 1], queued[(95*n).div_ceil(100) - 1],
                    threads.load(Relaxed).saturating_sub(2),
                );
            }
            Ok::<_, Box<dyn std::error::Error>>(())
        })?;
    }
    Ok(())
}
