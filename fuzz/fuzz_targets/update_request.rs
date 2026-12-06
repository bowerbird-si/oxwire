#![no_main]
//! The full update request, through an in-process application and the real web middleware (sessions, CSRF,
//! rate limits, persistent middleware replay).
//!
//! A page with a component, a parent with a nested child and a lazy component is mounted once. Each input then
//! sends one update built from those snapshots: chosen and reordered components, updates, calls, event
//! dispatches, lazy loads, and tampering with snapshots.
//!
//! The application runs on a multi-thread runtime built with `oxwire::build_runtime`, and each request runs on
//! its own task, as a server runs it: Oxwire renders inline with `block_in_place` under render admission.
//!
//! Checks:
//! - nothing panics, in Oxwire or the framework (any panic aborts the process);
//! - when any snapshot in a request fails signature verification, no application callback runs (actions,
//!   listeners, update hooks, lazy mounts) and the request fails;
//! - returned snapshots never change a locked field and never carry a skipped one;
//! - every render permit and blocking-capacity token is released when its request finishes.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use arbitrary::Arbitrary;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode, header};
use laravel::{Application, config::Env};
use libfuzzer_sys::fuzz_target;
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireServiceProvider, prelude::*};
use oxwire_fuzz::{Json, Row, Text};
use tower::ServiceExt as _;

const ORIGIN: &str = "http://app.test";

/// Application callbacks that ran. Read before and after each request.
static CALLBACKS: AtomicUsize = AtomicUsize::new(0);

fn ran() {
    CALLBACKS.fetch_add(1, Relaxed);
}

#[oxwire::component(
    name = "fuzz-panel",
    template = "<div>{{ title }}|{{ count }}|{{ owner }}</div>"
)]
#[derive(Serialize, Deserialize, Default)]
struct Panel {
    #[locked]
    owner: u64,
    title: String,
    count: i64,
    rows: Vec<Row>,
    tags: std::collections::BTreeMap<String, String>,
    #[wire(skip)]
    cache: String,
}

#[oxwire::actions]
impl Panel {
    fn mount(&mut self) {
        self.owner = 42;
        self.rows = vec![Row {
            id: 1,
            secret: 11,
            text: "one".into(),
            tags: Vec::new(),
        }];
        self.cache = "server only".into();
    }

    pub fn add(&mut self, amount: i64, note: Option<String>) {
        ran();
        self.count = self.count.wrapping_add(amount);
        if let Some(note) = note {
            self.title = note;
        }
    }

    pub async fn rename(&mut self, title: String) -> Result<()> {
        ran();
        self.title = title;
        Ok(())
    }

    #[on("ping")]
    pub fn ping(&mut self, value: Option<i64>) {
        ran();
        self.count = value.unwrap_or_default();
    }

    #[updated(title)]
    fn title_changed(&mut self) {
        ran();
    }
}

#[oxwire::component(
    name = "fuzz-parent",
    template = "<main>{{ label }}@unless(hidden)<x-oxwire-fuzz-child />@endunless</main>"
)]
#[derive(Serialize, Deserialize, Default)]
struct Parent {
    label: String,
    hidden: bool,
}

#[oxwire::actions]
impl Parent {
    pub fn hide(&mut self) {
        ran();
        self.hidden = true;
    }
}

#[oxwire::component(name = "fuzz-child", template = "<aside>{{ count }}</aside>")]
#[derive(Serialize, Deserialize, Default)]
struct Child {
    count: i32,
    #[locked]
    tier: u8,
}

#[oxwire::actions]
impl Child {
    fn mount(&mut self) {
        self.tier = 3;
    }

    pub fn increment(&mut self) {
        ran();
        self.count = self.count.wrapping_add(1);
    }
}

#[oxwire::component(name = "fuzz-lazy", lazy, template = "<section>{{ amount }}</section>")]
#[derive(Serialize, Deserialize, Default)]
struct Lazy {
    amount: i32,
}

#[oxwire::actions]
impl Lazy {
    fn placeholder() -> &'static str {
        "<section>Loading</section>"
    }

    fn mount(&mut self, amount: i32) {
        ran();
        self.amount = amount;
    }
}

struct Fixture {
    runtime: oxwire::RenderRuntime,
    router: axum::Router,
    cookies: String,
    token: String,
    /// Panel, parent, child, lazy placeholder.
    snapshots: Vec<String>,
    lazy: String,
}

fn attributes<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    html.split(&format!("{name}=\""))
        .skip(1)
        .filter_map(|tail| tail.split_once('"').map(|(value, _)| value))
        .collect()
}

fn unescape(value: &str) -> String {
    oxwire_fuzz::unescape(value)
}

/// Send one request on its own task, as a server does, and read the whole response.
async fn send(router: &axum::Router, request: Request<Body>, limit: usize) -> (StatusCode, HeaderMap, Bytes) {
    let router = router.clone();
    tokio::spawn(async move {
        let response = router.oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        (parts.status, parts.headers, to_bytes(body, limit).await.unwrap())
    })
    .await
    .expect("the request task finished")
}

static FIXTURE: LazyLock<Fixture> = LazyLock::new(|| {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(2).enable_all();
    let runtime = oxwire::build_runtime(builder, 32).unwrap();
    let (router, cookies, html) = runtime.block_on(async {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", ORIGIN)
            .with_env("APP_ENV", "production")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_views(|views, _| {
                views.namespace("fuzz", laravel::embed!("views"));
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get("/page", || async { oxwire::view("fuzz::page", ()) });
                });
            })
            .try_create()
            .unwrap();
        let router = OxwireServiceProvider::router(app).await.unwrap();
        let page = Request::get(format!("{ORIGIN}/page"))
            .body(Body::empty())
            .unwrap();
        let (status, headers, body) = send(&router, page, 1 << 22).await;
        let cookies = headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok()?.split(';').next())
            .collect::<Vec<_>>()
            .join("; ");
        let html = String::from_utf8(body.to_vec()).unwrap();
        assert_eq!(status, 200, "{html}");
        (router, cookies, html)
    });
    let snapshots: Vec<String> = attributes(&html, "wire:snapshot")
        .into_iter()
        .map(unescape)
        .collect();
    assert_eq!(snapshots.len(), 4, "{html}");
    let lazy = attributes(&html, "x-intersect")
        .first()
        .and_then(|value| value.strip_prefix("$wire.__lazyLoad(&#039;"))
        .and_then(|value| value.strip_suffix("&#039;)"))
        .unwrap_or_else(|| panic!("no lazy container in {html}"))
        .to_owned();
    let token = unescape(attributes(&html, "data-csrf").first().expect("csrf token"));
    // The framework catches handler panics and answers 500. Any panic is a bug here: abort.
    std::panic::set_hook(Box::new(|info| {
        eprintln!("{info}");
        std::process::abort();
    }));
    Fixture {
        runtime,
        router,
        cookies,
        token,
        snapshots,
        lazy,
    }
});

const METHODS: &[&str] = &[
    "add",
    "rename",
    "hide",
    "increment",
    "__dispatch",
    "__lazyLoad",
    "$set",
    "$refresh",
    "$commit",
    "$sync",
    "mount",
    "render",
    "placeholder",
    "title_changed",
    "_startUpload",
    "_finishUpload",
    "_removeUpload",
    "_uploadErrored",
    "hydrate",
    "dehydrate",
    "ping",
    "nope",
];

#[derive(Arbitrary, Debug)]
enum Tamper {
    None,
    /// Change one byte.
    Byte(u16, u8),
    /// Replace the client's children map.
    Children(String),
    /// Send something else entirely.
    Snapshot(String),
}

#[derive(Arbitrary, Debug)]
enum Params {
    Positional(Vec<Json>),
    Named(Vec<(Text, Json)>),
    /// The page's real lazy container, maybe with one byte changed.
    Lazy(Option<(u16, u8)>),
    /// An event dispatch: `[name, params]`.
    Event(Text, Vec<Json>),
}

#[derive(Arbitrary, Debug)]
struct CallSpec {
    method: u8,
    /// Used instead of the method list when the selector is 224 or more.
    raw_method: (u8, Text),
    params: Params,
    metadata: Vec<(Text, Json)>,
}

#[derive(Arbitrary, Debug)]
struct Part {
    which: u8,
    /// Applied only when the selector is below 64, so most parts carry a valid snapshot.
    tamper: (u8, Tamper),
    /// Path segments, joined with dots.
    updates: Vec<(Vec<Text>, Json)>,
    calls: Vec<CallSpec>,
}

#[derive(Arbitrary, Debug)]
struct Input {
    parts: Vec<Part>,
    /// A wrong CSRF token when the selector is 255.
    token: (u8, Text),
    /// A raw body when the selector is 255.
    raw: (u8, Vec<u8>),
}

fn mutate(text: &str, at: u16, byte: u8) -> (String, bool) {
    let mut bytes = text.as_bytes().to_vec();
    if bytes.is_empty() {
        return (String::new(), false);
    }
    let at = usize::from(at) % bytes.len();
    let changed = bytes[at] != byte;
    bytes[at] = byte;
    (String::from_utf8_lossy(&bytes).into_owned(), changed)
}

/// Build a snapshot field and whether it can't pass verification (a change outside the children map).
fn snapshot(original: &str, tamper: &Tamper) -> (String, bool) {
    match tamper {
        Tamper::None => (original.to_owned(), false),
        Tamper::Byte(at, byte) => {
            let children = original.find(r#""children":"#).unwrap() + r#""children":"#.len();
            let end = children + original[children..].find('}').unwrap();
            let len = original.len();
            let index = usize::from(*at) % len;
            let (mutated, changed) = mutate(original, *at, *byte);
            // Inside the children object the client may write anything; elsewhere the MAC covers every byte.
            let forged = changed && !(children..=end).contains(&index);
            (mutated, forged)
        }
        Tamper::Children(map) => {
            let (head, rest) = original.split_once(r#""children":"#).unwrap();
            let (_, rest) = rest.split_once('}').unwrap();
            (format!(r#"{head}"children":{map}{rest}"#), false)
        }
        Tamper::Snapshot(raw) => (raw.clone(), raw != original),
    }
}

fn call(spec: &CallSpec, fixture: &Fixture) -> Value {
    let method = if spec.raw_method.0 >= 224 {
        spec.raw_method.1.as_str()
    } else {
        METHODS[usize::from(spec.method) % METHODS.len()]
    };
    let params = match &spec.params {
        Params::Positional(values) => Value::Array(values.iter().map(Json::value).collect()),
        Params::Named(values) => Value::Object(
            values
                .iter()
                .map(|(k, v)| (k.as_str().to_owned(), v.value()))
                .collect(),
        ),
        Params::Lazy(edit) => {
            let argument = match edit {
                Some((at, byte)) => mutate(&fixture.lazy, *at, *byte).0,
                None => fixture.lazy.clone(),
            };
            json!([argument])
        }
        Params::Event(name, values) => {
            json!([name.as_str(), values.iter().map(Json::value).collect::<Vec<_>>()])
        }
    };
    let metadata: serde_json::Map<String, Value> = spec
        .metadata
        .iter()
        .map(|(k, v)| (k.as_str().to_owned(), v.value()))
        .collect();
    json!({"method": method, "params": params, "metadata": metadata})
}

/// Remove Livewire's `[value, {"s": "arr"}]` wrappers.
fn plain(value: &Value) -> Value {
    match value {
        Value::Array(pair) if pair.len() == 2 && pair[1].get("s").and_then(Value::as_str) == Some("arr") => {
            plain(&pair[0])
        }
        Value::Array(items) => Value::Array(items.iter().map(plain).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), plain(v))).collect()),
        other => other.clone(),
    }
}

fn check_locked(snapshot: &str) {
    let snapshot: Value = serde_json::from_str(snapshot).expect("a returned snapshot is JSON");
    let data = plain(&snapshot["data"]);
    assert!(data.get("cache").is_none(), "a skipped field was sent");
    match snapshot["memo"]["name"].as_str() {
        Some("fuzz-panel") => {
            assert_eq!(data["owner"], json!(42), "a locked field changed");
            for row in data["rows"].as_array().expect("rows") {
                let expected = if row["id"] == json!(1) { 11 } else { 0 };
                assert_eq!(row["secret"], json!(expected), "a locked row field changed");
            }
        }
        Some("fuzz-child") => assert_eq!(data["tier"], json!(3), "a locked child field changed"),
        _ => {}
    }
}

static IP: AtomicU32 = AtomicU32::new(0);

fuzz_target!(|input: Input| {
    let fixture = &*FIXTURE;
    let mut forged = false;
    let raw = (input.raw.0 == u8::MAX).then_some(&input.raw.1);
    let body = match raw {
        // Raw bodies may carry anything; only the panic and locked-field checks apply.
        Some(raw) => raw.clone(),
        None => {
            let components: Vec<Value> = input
                .parts
                .iter()
                .take(6)
                .map(|part| {
                    let original = &fixture.snapshots[usize::from(part.which) % fixture.snapshots.len()];
                    let tamper = if part.tamper.0 < 64 {
                        &part.tamper.1
                    } else {
                        &Tamper::None
                    };
                    let (snapshot, bad) = snapshot(original, tamper);
                    forged |= bad;
                    let updates: serde_json::Map<String, Value> = part
                        .updates
                        .iter()
                        .map(|(path, v)| {
                            (
                                path.iter().map(Text::as_str).collect::<Vec<_>>().join("."),
                                v.value(),
                            )
                        })
                        .collect();
                    let calls: Vec<Value> = part
                        .calls
                        .iter()
                        .take(8)
                        .map(|spec| call(spec, fixture))
                        .collect();
                    json!({"snapshot": snapshot, "updates": updates, "calls": calls})
                })
                .collect();
            let token = if input.token.0 == u8::MAX {
                input.token.1.as_str()
            } else {
                fixture.token.as_str()
            };
            serde_json::to_vec(&json!({"_token": token, "components": components})).unwrap()
        }
    };

    // Spread requests over many client addresses so the MAC-failure quota rarely trips.
    let ip = 0x0a00_0000 | (IP.fetch_add(1, Relaxed) & 0xffff);
    let mut request = Request::post(format!("{ORIGIN}/oxwire/update"))
        .header(header::COOKIE, &fixture.cookies)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-livewire", "1")
        .body(Body::from(body))
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((Ipv4Addr::from(ip), 50_000))));

    let before = CALLBACKS.load(Relaxed);
    let (status, bytes) = fixture.runtime.block_on(async {
        let (status, _, bytes) = send(&fixture.router, request, 1 << 24).await;
        assert_eq!(
            oxwire::fuzzing::admission_in_use(),
            Some((0, 0)),
            "a render permit or blocking token outlived its request (status {status})"
        );
        (status, bytes)
    });
    let callbacks = CALLBACKS.load(Relaxed) - before;

    if forged && raw.is_none() {
        assert_eq!(
            callbacks, 0,
            "a callback ran for a request with a forged snapshot (status {status})"
        );
        assert!(!status.is_success(), "a request with a forged snapshot succeeded");
    }
    if status.is_success()
        && let Ok(response) = serde_json::from_slice::<Value>(&bytes)
    {
        for component in response["components"].as_array().into_iter().flatten() {
            if let Some(snapshot) = component["snapshot"].as_str() {
                check_locked(snapshot);
            }
        }
    }
});
