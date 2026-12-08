//! Native marker bytes through a real Oxwire mount, update and lazy resume.
#![cfg(feature = "testing")]
#![allow(clippy::unwrap_used)] // Malformed fixture output should fail the test immediately.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use laravel::{Application, config::Env, view::Html};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{ComponentViewData, Island, OxwireConfig, OxwireServiceProvider, prelude::*};
use regex::Regex;
use tower::ServiceExt as _;

const KEY: &str = "0123456789abcdef0123456789abcdef";

#[oxwire::component(view = "morph::parent")]
#[derive(Serialize, Deserialize, Default)]
struct MorphOracleParent {
    changed: bool,
    #[serde(default)]
    hook_saw_clean_structure: bool,
}

impl oxwire::Hooks for MorphOracleParent {
    fn rendered(&mut self, html: &str, _: &mut Cx) {
        self.hook_saw_clean_structure = content(html, "structure").starts_with("<b>")
            && !html.contains("<!--[if BLOCK]")
            && !html.contains("<!--[if ENDBLOCK]");
    }
}

#[oxwire::actions]
impl MorphOracleParent {
    fn with(&self) -> Result<ComponentViewData> {
        Ok(ComponentViewData::default()
            .with(
                "rows",
                serde_json::to_value(laravel::pagination::Paginator::new(vec![1], 2, 1, 1))?,
            )
            .with_html("trusted", Html::raw("<b>I</b>")))
    }

    pub fn advance(&mut self, #[cx] cx: &mut Cx) {
        self.changed = true;
        cx.render_island(Island::new("probe"));
    }

    pub fn stream_probe(&mut self, #[cx] cx: &mut Cx) {
        cx.stream_island(Island::new("probe"));
    }

    pub async fn stream_view(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        let markup = oxwire::render_hook_view_marked(&laravel::view::view("morph::links", ()))?;
        cx.stream("status").replace_marked(markup).await
    }
}

#[oxwire::component(view = "morph::child")]
#[derive(Serialize, Deserialize, Default)]
struct MorphOracleChild {}

async fn guard_lazy(cx: &mut oxwire::GuardCx) -> Result<()> {
    if cx.request().header("x-deny-lazy") == Some("1") {
        return Err(laravel::abort(403));
    }
    Ok(())
}

#[oxwire::component(view = "morph::lazy", guard = guard_lazy)]
#[derive(Serialize, Deserialize, Default)]
struct MorphOracleLazy {}

#[oxwire::actions]
impl MorphOracleLazy {
    fn placeholder() -> &'static str {
        r#"<article id="lazy"></article>"#
    }
}

#[oxwire::component(
    template = "<main>@if(true)<b>page</b>@endif</main><x-oxwire-layout-slot name=\"heading\">  @if(true)<b>heading</b>@endif  </x-oxwire-layout-slot>"
)]
#[derive(Serialize, Deserialize, Default)]
struct MorphOraclePage {}

#[oxwire::component(view = "morph::scope")]
#[derive(Serialize, Deserialize, Default)]
struct MorphOracleScope {}

#[oxwire::component(view = "morph::bundled-pagination")]
#[derive(Serialize, Deserialize)]
struct MorphOraclePagination {
    page: u64,
}

impl Default for MorphOraclePagination {
    fn default() -> Self {
        Self { page: 1 }
    }
}

#[oxwire::actions]
impl MorphOraclePagination {
    fn with(&self) -> Result<ComponentViewData> {
        Ok(ComponentViewData::default()
            .with(
                "numbered",
                serde_json::to_value(laravel::pagination::Paginator::new(
                    vec![self.page],
                    2,
                    1,
                    self.page,
                ))?,
            )
            .with(
                "simple",
                json!({
                    "current_page": self.page,
                    "data": [self.page],
                    "from": self.page,
                    "to": self.page,
                    "per_page": 1,
                    "path": "/",
                    "first_page_url": "/?page=1",
                    "prev_page_url": (self.page > 1).then_some("/?page=1"),
                    "next_page_url": (self.page < 2).then_some("/?page=2")
                }),
            ))
    }

    pub fn advance(&mut self) {
        self.page = 2;
    }
}

#[oxwire::component(view = "morph::includes")]
#[derive(Serialize, Deserialize, Default)]
struct MorphOracleIncludes {}

#[oxwire::actions]
impl MorphOracleIncludes {
    pub fn refresh_probe(&mut self, #[cx] cx: &mut Cx) {
        cx.render_island(Island::new("includes"));
    }
}

#[oxwire::component(template_file = "tests/effect-views/lf.blade.html")]
#[derive(Serialize, Deserialize, Default)]
struct MorphEffectsLf {}

#[oxwire::component(template_file = "tests/effect-views/crlf.blade.html")]
#[derive(Serialize, Deserialize, Default)]
struct MorphEffectsCrlf {}

#[oxwire::component(view = "morph::named-slots")]
#[derive(Serialize, Deserialize, Default)]
struct MorphOracleNamedSlots {}

#[oxwire::component(view = "morph::slot-receiver")]
#[derive(Serialize, Deserialize, Default)]
struct MorphOracleSlotReceiver {}

#[oxwire::actions]
impl MorphOracleSlotReceiver {
    fn placeholder() -> &'static str {
        "<article></article>"
    }
}

#[oxwire::component(lazy, view = "morph::slot-receiver")]
#[derive(Serialize, Deserialize, Default)]
struct MorphOracleLazySlotReceiver {}

#[oxwire::actions]
impl MorphOracleLazySlotReceiver {
    fn placeholder() -> &'static str {
        "<article></article>"
    }
}

#[oxwire::component(view = "morph::whitespace-slots")]
#[derive(Serialize, Deserialize, Default)]
struct MorphOracleWhitespaceSlots {}

async fn router(markers: bool) -> Result<Router> {
    router_with_iterations(markers, OxwireConfig::default().max_blade_iterations).await
}

async fn router_with_iterations(markers: bool, max_blade_iterations: usize) -> Result<Router> {
    configured_router(markers, max_blade_iterations, |_, _| {}).await
}

async fn configured_router(
    markers: bool,
    max_blade_iterations: usize,
    configure_errors: impl FnOnce(&mut laravel::errors::Errors, &laravel::config::Config) + 'static,
) -> Result<Router> {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", "http://app.test")
        .with_env("APP_KEY", KEY)
        .with_config(move |config, _| {
            config.set(OxwireConfig {
                inject_morph_markers: markers,
                max_blade_iterations,
                component_placeholder: Some("morph::placeholder".into()),
                component_aliases: [("slot-receiver-alias".into(), "morph-oracle-slot-receiver".into())]
                    .into(),
                ..OxwireConfig::default()
            });
        })
        .with_errors(configure_errors)
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new()
                    .tag_namespace("blade", "dynamic")
                    .unwrap()
                    .tag_namespace("Blade", "dynamic")
                    .unwrap()
                    // Let the exact legacy expression reach dispatch without
                    // restoring Oxwire's removed render-nonce helper.
                    .helper(
                        "oxwireTemplateAttributeProof",
                        std::sync::Arc::new(|_| Ok(oxblade::value::Value::string("old-nonce:0:true"))),
                    )
            }));
            providers.add(OxwireServiceProvider::default());
        })
        .with_views(|views, _| {
            views.namespace("morph", laravel::embed!("tests/morph-views"));
        })
        .with_routing(|routes, _| {
            routes.web(|routes| {
                routes.get("/", || async { oxwire::view("morph::page", ()) });
                routes.get(
                    "/full",
                    oxwire::page::<MorphOraclePage>()
                        .layout("morph::layout")
                        .handler(),
                );
                routes.get("/scope-placeholder", || async {
                    oxwire::view("morph::placeholder-page", ())
                });
                routes.get("/scope-host", || async {
                    oxwire::view("morph::host", json!({"mounted": false}))
                });
                routes.get("/scope-host-mounted", || async {
                    oxwire::view("morph::host", json!({"mounted": true}))
                });
                routes.get("/scope-layout", || async {
                    oxwire::view("morph::scope-layout", json!({"slot": ""}))
                });
                routes.get(
                    "/scope-layout-mounted",
                    oxwire::page::<MorphOracleScope>()
                        .layout("morph::scope-layout")
                        .handler(),
                );
                routes.get("/bundled-pagination", || async {
                    oxwire::view("morph::pagination-page", ())
                });
                routes.get("/effect-boundaries", || async {
                    oxwire::view("morph::effect-boundaries", ())
                });
                routes.get("/includes", || async { oxwire::view("morph::includes-page", ()) });
                routes.get("/named-slots", || async {
                    oxwire::view("morph::named-slots-page", ())
                });
                routes.get("/whitespace", || async {
                    oxwire::view("morph::whitespace-slots-page", ())
                });
                routes.get("/blade-dynamic-ordinary", || async {
                    oxwire::view("morph::blade-dynamic-ordinary", ())
                });
                for (path, shape, target) in [
                    ("/blade-dynamic-text", "text", "oxwire-morph-oracle-slot-receiver"),
                    (
                        "/blade-dynamic-empty",
                        "empty",
                        "oxwire-morph-oracle-slot-receiver",
                    ),
                    (
                        "/blade-dynamic-absent",
                        "absent",
                        "oxwire-morph-oracle-slot-receiver",
                    ),
                    (
                        "/blade-dynamic-forged",
                        "forged",
                        "oxwire-morph-oracle-slot-receiver",
                    ),
                    ("/blade-dynamic-alias", "absent", "oxwire-slot-receiver-alias"),
                    (
                        "/blade-dynamic-namespace",
                        "namespace",
                        "oxwire-slot-receiver-alias",
                    ),
                    ("/blade-dynamic-case", "case", "oxwire-slot-receiver-alias"),
                ] {
                    routes.get(path, move || async move {
                        oxwire::view(
                            "morph::blade-dynamic-oxwire",
                            json!({"target": target, "shape": shape}),
                        )
                    });
                }
                routes.get("/duplicate-budget", || async {
                    oxwire::view("morph::duplicate-budget", json!({"repeat": true}))
                });
                routes.get("/duplicate-budget-control", || async {
                    oxwire::view("morph::duplicate-budget", json!({"repeat": false}))
                });
                routes.get("/fragment", || async {
                    oxwire::view("morph::fragment", ()).fragment("panel")
                });
            });
        })
        .try_create()?;
    OxwireServiceProvider::router(app).await
}

fn attr(html: &str, name: &str) -> String {
    html.split_once(&format!(" {name}=\""))
        .and_then(|(_, tail)| tail.split_once('"'))
        .unwrap_or_else(|| panic!("missing {name} in {html}"))
        .0
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn content<'a>(html: &'a str, id: &str) -> &'a str {
    html.split_once(&format!(r#"<output id="{id}">"#))
        .and_then(|(_, tail)| tail.split_once("</output>"))
        .unwrap_or_else(|| panic!("missing {id} in {html}"))
        .0
}

fn slots(html: &str) -> Value {
    // Slot wrapper id and CRC are per-mount. Keep the name, order and all
    // body bytes, including structural comments and line endings.
    let pattern = Regex::new(r"(?s)<!--\[if FRAGMENT:name=([^|]+)\|type=slot[^\]]*\]><!\[endif\]-->(.*?)<!--\[if ENDFRAGMENT:[^\]]*\]><!\[endif\]-->").unwrap();
    Value::Array(
        pattern
            .captures_iter(html)
            .map(|cap| json!([&cap[1], &cap[2]]))
            .collect(),
    )
}

fn script_effects(html: &str) -> Vec<String> {
    let child = html.split_once("<section ").unwrap().1;
    let effects: Value = serde_json::from_str(&attr(child, "wire:effects")).unwrap();
    effects["scripts"]
        .as_object()
        .unwrap()
        .values()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect()
}

fn transport_independent(html: &str) -> String {
    let attributes = Regex::new(r#" (?:wire:(?:snapshot|effects|id|name)|x-init)="[^"]*""#).unwrap();
    let fragments = Regex::new(r"(\|(?:id|parent|token)=)[^|\]]+").unwrap();
    fragments
        .replace_all(&attributes.replace_all(html, ""), "${1}*")
        .into_owned()
}

fn root_html(html: &str) -> &str {
    let inner = html
        .split_once("<body>")
        .unwrap()
        .1
        .rsplit_once("</body>")
        .unwrap()
        .0;
    inner.split_once("<script").map_or(inner, |(markup, _)| markup)
}

fn hints(snapshot: &str) -> Value {
    let snapshot: Value = serde_json::from_str(snapshot).unwrap();
    let hints = snapshot["memo"]["children"].as_object().unwrap();
    json!(hints.keys().collect::<Vec<_>>())
}

struct Page {
    router: Router,
    cookies: String,
    token: String,
    html: String,
    parent: String,
    lazy: String,
    lazy_argument: String,
}

impl Page {
    async fn mount(markers: bool) -> Result<Self> {
        Self::at(markers, "/").await
    }

    async fn at(markers: bool, path: &str) -> Result<Self> {
        let router = router(markers).await?;
        let response = router
            .clone()
            .oneshot(Request::get(format!("http://app.test{path}")).body(Body::empty())?)
            .await?;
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
        let (lazy, lazy_argument) = if let Some((_, lazy)) =
            html.rsplit_once("<article ").filter(|(_, tail)| {
                tail.split_once('>')
                    .is_some_and(|(tag, _)| tag.contains(" x-init=\""))
            }) {
            let argument = attr(lazy, "x-init");
            let lazy_argument = argument
                .strip_prefix("$wire.__lazyLoad('")
                .unwrap()
                .strip_suffix("')")
                .unwrap()
                .into();
            (attr(lazy, "wire:snapshot"), lazy_argument)
        } else {
            (String::new(), String::new())
        };
        Ok(Self {
            router,
            cookies,
            token: attr(&html, "data-csrf"),
            parent: attr(&html, "wire:snapshot"),
            lazy,
            lazy_argument,
            html,
        })
    }

    async fn send(&self, snapshot: &str, calls: Value) -> Result<(StatusCode, String)> {
        self.send_with_guard(snapshot, calls, false).await
    }

    async fn send_with_guard(
        &self,
        snapshot: &str,
        calls: Value,
        deny: bool,
    ) -> Result<(StatusCode, String)> {
        let request = Request::post("http://app.test/oxwire/update")
            .header("x-deny-lazy", if deny { "1" } else { "0" })
            .header(header::COOKIE, &self.cookies)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-livewire", "1")
            .body(Body::from(
                json!({"_token": self.token, "components": [{
                    "snapshot": snapshot, "calls": calls, "updates": {}
                }]})
                .to_string(),
            ))?;
        let response = self.router.clone().oneshot(request).await?;
        let status = response.status();
        let body = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        Ok((status, body))
    }

    async fn update_response(&self, snapshot: &str, calls: Value) -> Result<Value> {
        let (status, body) = self.send(snapshot, calls).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        Ok(serde_json::from_str(&body)?)
    }

    async fn update(&self, snapshot: &str, calls: Value) -> Result<Value> {
        Ok(self.update_response(snapshot, calls).await?["components"][0].clone())
    }
}

async fn cases(markers: bool) -> Result<Value> {
    let page = Page::mount(markers).await?;
    let html = &page.html;
    let same = page.update(&page.parent, json!([])).await?;
    let changed = page
        .update(
            same["snapshot"].as_str().unwrap(),
            json!([{"method":"advance","params":[]}]),
        )
        .await?;
    let resume = page
        .update_response(
            &page.lazy,
            json!([{"method":"__lazyLoad","params":[page.lazy_argument]}]),
        )
        .await?;
    for snapshot in [
        &page.parent,
        same["snapshot"].as_str().unwrap(),
        changed["snapshot"].as_str().unwrap(),
    ] {
        let snapshot: Value = serde_json::from_str(snapshot)?;
        assert_eq!(snapshot["data"]["hook_saw_clean_structure"], true);
    }
    let same_html = same["effects"]["html"].as_str().unwrap();
    let changed_html = changed["effects"]["html"].as_str().unwrap();
    let fragments: String = changed["effects"]["slotFragments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    Ok(json!({
        "mount": {
            "html": transport_independent(root_html(html)),
            "structure": content(html, "structure"),
            "pagination": content(html, "pagination-probe"),
            "island": content(html, "island-probe"),
            "slots": slots(html),
            "wire": content(html, "wire-probe"),
            "scripts": script_effects(html),
            "children": hints(&page.parent),
        },
        "same": {
            "html": transport_independent(same_html),
            "structure": content(same_html, "structure"),
            "pagination": content(same_html, "pagination-probe"),
            "children": hints(same["snapshot"].as_str().unwrap()),
        },
        "update": {
            "html": transport_independent(changed_html),
            "structure": content(changed_html, "structure"),
            "slots": slots(&fragments),
            "slotFragments": changed["effects"]["slotFragments"].as_array().unwrap().iter()
                .map(|value| transport_independent(value.as_str().unwrap())).collect::<Vec<_>>(),
            "islandFragments": changed["effects"]["islandFragments"].as_array().unwrap().iter()
                .map(|value| transport_independent(value.as_str().unwrap())).collect::<Vec<_>>(),
            "island": content(changed["effects"]["islandFragments"][0].as_str().unwrap(), "island-probe"),
            "children": hints(changed["snapshot"].as_str().unwrap()),
        },
        "resume": {
            "html": transport_independent(resume["components"][0]["effects"]["html"].as_str().unwrap()),
            "slots": slots(resume["components"][0]["effects"]["html"].as_str().unwrap()),
            "assets": resume["assets"].as_object().unwrap().values().collect::<Vec<_>>(),
        },
    }))
}

#[test]
fn mount_update_and_lazy_resume_match_php_marker_bytes() -> Result<()> {
    oxwire::test::run(async {
        let actual = cases(true).await?;
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../conformance/native/morph-markers/wp66.json"
        ))?;
        let mut differences = Vec::new();
        for phase in ["mount", "same", "update", "resume"] {
            if actual[phase] != fixture[phase] {
                differences.push(format!(
                    "{phase}\n  Rust {}\n  PHP  {}",
                    actual[phase], fixture[phase]
                ));
            }
        }
        assert!(differences.is_empty(), "{}", differences.join("\n"));
        assert_eq!(actual["mount"]["children"], actual["same"]["children"]);
        Ok(())
    })
}

#[test]
fn markers_off_keeps_slot_protocol_and_clean_bodies() -> Result<()> {
    oxwire::test::run(async {
        let clean = cases(false).await?;
        assert_eq!(
            clean["mount"]["structure"],
            r#"<b>old</b> <i wire:key="row-1">1</i><i wire:key="row-2">2</i> <u>A</u>"#
        );
        assert_eq!(clean["resume"]["slots"], json!([["default", "<em>lazy</em>"]]));
        assert_eq!(clean["update"]["island"], "<b>I</b>");
        assert!(!clean.to_string().contains("[if BLOCK]"));
        Ok(())
    })
}

#[test]
fn tampered_and_unsupported_lazy_slot_records_are_419() -> Result<()> {
    oxwire::test::run(async {
        let page = Page::mount(true).await?;
        let keys = oxwire::SnapshotKeys::new(KEY.as_bytes(), &[])?;
        let verified = keys.verify(&page.lazy)?;
        let mut memo = verified.memo().clone();
        let entry = &mut memo.extra.get_mut("slots").unwrap()[0]["marked"];
        let original = entry.as_str().unwrap().to_owned();
        let mut bytes = STANDARD.decode(&original).unwrap();
        assert_eq!(&bytes[..5], b"OXMH\x01");
        // Alter the format version, leaving HMAC and oxblade validation as
        // separate boundaries. The same bytes must fail in both cases.
        bytes[4] = 2;
        let encoded = STANDARD.encode(bytes);
        let unsigned_change = page.lazy.replacen(&original, &encoded, 1);
        assert_ne!(unsigned_change, page.lazy);
        let calls = json!([{"method":"__lazyLoad","params":[page.lazy_argument]}]);
        assert_eq!(
            page.send_with_guard(&unsigned_change, calls.clone(), true)
                .await?
                .0
                .as_u16(),
            419
        );
        *entry = json!(encoded);
        let signed = keys.sign(&memo, verified.child_hints(), verified.encoded_data())?;
        assert_eq!(page.send(&signed, calls.clone()).await?.0.as_u16(), 419);
        assert_eq!(page.send_with_guard(&signed, calls, true).await?.0.as_u16(), 403);
        Ok(())
    })
}

#[test]
fn full_page_layout_and_stream_keep_structural_sites() -> Result<()> {
    oxwire::test::run(async {
        let page = Page::mount(true).await?;
        let response = page
            .router
            .clone()
            .oneshot(Request::get("http://app.test/full").body(Body::empty())?)
            .await?;
        let status = response.status();
        let body = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let layout = &body[body.find("<header>").unwrap()..body.find("</main>").unwrap() + 7];
        assert_bytes(
            &transport_independent(layout),
            oracle()["layoutSlots"].as_str().unwrap(),
            "component and named slots in the unmarked layout",
        );
        let (status, stream) = page
            .send(&page.parent, json!([{"method":"stream_probe","params":[]}]))
            .await?;
        assert_eq!(status, StatusCode::OK, "{stream}");
        let frame: Value = serde_json::from_str(stream.lines().next().unwrap())?;
        assert_eq!(frame["stream"], true);
        assert!(
            frame["body"]["islandFragment"]
                .as_str()
                .unwrap()
                .contains(r#"<!--[if BLOCK]><![endif]--><b>I</b><!--[if ENDBLOCK]><![endif]-->"#),
            "{frame}"
        );
        let (status, stream) = page
            .send(&page.parent, json!([{"method":"stream_view","params":[]}]))
            .await?;
        assert_eq!(status, StatusCode::OK, "{stream}");
        let frame: Value = serde_json::from_str(stream.lines().next().unwrap())?;
        assert_eq!(frame["body"]["mode"], "replace");
        assert!(
            frame["body"]["content"]
                .as_str()
                .unwrap()
                .contains(r#"<!--[if BLOCK]><![endif]--><a>links</a><!--[if ENDBLOCK]><![endif]-->"#),
            "{frame}"
        );
        Ok(())
    })
}

#[test]
fn laravel_fragment_operation_replays_component_markers() -> Result<()> {
    oxwire::test::run(async {
        let page = Page::mount(true).await?;
        let response = page
            .router
            .oneshot(Request::get("http://app.test/fragment").body(Body::empty())?)
            .await?;
        let status = response.status();
        let body = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(
            body.contains("<!--[if BLOCK]><![endif]--><b>page</b><!--[if ENDBLOCK]><![endif]-->"),
            "{body}"
        );
        Ok(())
    })
}

fn oracle() -> Value {
    serde_json::from_str(include_str!(
        "../../../conformance/native/morph-markers/wp66.json"
    ))
    .unwrap()
}

fn assert_bytes(actual: &str, expected: &str, label: &str) {
    if actual != expected {
        let first = actual
            .chars()
            .zip(expected.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let preview = |text: &str| {
            text.chars()
                .skip(first.saturating_sub(24))
                .take(130)
                .collect::<String>()
        };
        panic!(
            "{label}, first differing character {first} (Rust len {}, PHP len {}):\nRust {:?}\nPHP  {:?}",
            actual.len(),
            expected.len(),
            preview(actual),
            preview(expected)
        );
    }
}

#[test]
fn effect_capture_boundaries_match_php_with_and_without_markers() -> Result<()> {
    oxwire::test::run(async {
        let fixture = oracle();
        for (mode, markers) in [("marked", true), ("clean", false)] {
            let response = router(markers)
                .await?
                .oneshot(Request::get("http://app.test/effect-boundaries").body(Body::empty())?)
                .await?;
            let status = response.status();
            let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
            assert_eq!(status, StatusCode::OK, "{html}");
            let mut assets = String::new();
            for name in ["lf", "crlf"] {
                let fixture = &fixture["effectBoundaries"][mode][name];
                let component = content(&html, name);
                assert_bytes(
                    &transport_independent(component),
                    fixture["html"].as_str().unwrap(),
                    &format!("{mode}/{name} HTML"),
                );
                let effects: Value = serde_json::from_str(&attr(component, "wire:effects"))?;
                let scripts: Vec<_> = effects["scripts"].as_object().unwrap().values().collect();
                assert_eq!(json!(scripts), fixture["scripts"], "{mode}/{name} scripts");
                for asset in fixture["assets"].as_array().unwrap() {
                    assets.push_str(asset.as_str().unwrap());
                }
            }
            let head = html
                .split_once("<head>")
                .unwrap()
                .1
                .split_once("</head>")
                .unwrap()
                .0;
            assert_bytes(head, &assets, &format!("{mode} assets"));
        }
        Ok(())
    })
}

#[test]
fn scope_of_host_and_layout_markers_matches_php() -> Result<()> {
    oxwire::test::run(async {
        let fixture = oracle();
        let router = router(true).await?;
        for (phase, kind, path) in [
            ("plain", "host", "/scope-host"),
            ("wrapped", "host", "/scope-host-mounted"),
            ("plain", "layout", "/scope-layout"),
            ("wrapped", "layout", "/scope-layout-mounted"),
        ] {
            let response = router
                .clone()
                .oneshot(Request::get(format!("http://app.test{path}")).body(Body::empty())?)
                .await?;
            let status = response.status();
            let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
            assert_eq!(status, StatusCode::OK, "{html}");
            let actual = transport_independent(html.split_once("</main>").unwrap().0);
            let expected = fixture["scope"][phase][kind].as_str().unwrap();
            let expected = expected.split_once("</main>").unwrap().0;
            assert_bytes(&actual, expected, path);
        }
        let response = router
            .oneshot(Request::get("http://app.test/scope-placeholder").body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        assert!(html.contains("__lazyLoad"));
        assert_eq!(content(&html, "pending"), fixture["scope"]["placeholder"]);
        Ok(())
    })
}

#[test]
fn bundled_pagination_matches_php_on_mount_and_update() -> Result<()> {
    oxwire::test::run(async {
        let page = Page::at(true, "/bundled-pagination").await?;
        let updated = page
            .update(&page.parent, json!([{"method":"advance","params":[]}]))
            .await?;
        let fixture = oracle();
        for (phase, body) in [
            ("mount", page.html.as_str()),
            ("update", updated["effects"]["html"].as_str().unwrap()),
        ] {
            for (id, key) in [
                ("numbered-tailwind", "tailwind"),
                ("simple-bootstrap", "simpleBootstrap"),
            ] {
                assert_bytes(
                    content(body, id),
                    fixture["bundledPagination"][phase][key].as_str().unwrap(),
                    &format!("{phase} {id}"),
                );
            }
        }
        Ok(())
    })
}

#[test]
fn attributes_reach_ordinary_includes_in_component_and_island_views() -> Result<()> {
    oxwire::test::run(async {
        let page = Page::at(true, "/includes").await?;
        let updated = page
            .update(&page.parent, json!([{"method":"refresh_probe","params":[]}]))
            .await?;
        let fixture = oracle();
        let fragment = updated["effects"]["islandFragments"][0].as_str().unwrap();
        assert_eq!(
            json!({
                "component": content(&page.html, "root-include"),
                "inlineIsland": content(&page.html, "island-include"),
                "selectedIsland": content(fragment, "island-include"),
            }),
            fixture["includes"]
        );
        Ok(())
    })
}

#[test]
fn authored_slot_named_slot_does_not_replace_the_default_body() -> Result<()> {
    oxwire::test::run(async {
        for markers in [true, false] {
            let page = Page::at(markers, "/named-slots").await?;
            let updated = page.update(&page.parent, json!([])).await?;
            let fragments: String = updated["effects"]["slotFragments"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_str().unwrap())
                .collect();
            let resumed = page
                .update(
                    &page.lazy,
                    json!([{"method":"__lazyLoad","params":[page.lazy_argument]}]),
                )
                .await?;
            assert_eq!(
                json!({
                    "mount": slots(&page.html),
                    "retained": slots(&fragments),
                    "lazyResume": slots(resumed["effects"]["html"].as_str().unwrap()),
                }),
                oracle()["namedSlotCollision"],
                "morph markers enabled: {markers}"
            );
        }
        Ok(())
    })
}

fn slot_child<'a>(html: &'a str, key: &str) -> &'a str {
    let key_start = html.find(&format!(r#"wire:key="{key}""#)).unwrap();
    let start = html[..key_start].rfind("<article ").unwrap();
    let end = key_start + html[key_start..].find("</article>").unwrap();
    &html[start..end + "</article>".len()]
}

fn slot_state(html: &str, snapshot: &Value) -> Value {
    let memo = snapshot["memo"].get("slots").map(|entries| {
        entries
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| &entry["name"])
            .collect::<Vec<_>>()
    });
    json!({"fragments": slots(html), "memo": memo})
}

#[test]
fn default_slot_presence_and_bytes_match_php_through_the_lifecycle() -> Result<()> {
    oxwire::test::run(async {
        let fixture = oracle();
        for (mode, markers) in [("marked", true), ("clean", false)] {
            let page = Page::at(markers, "/whitespace").await?;
            let update = page.update(&page.parent, json!([])).await?;
            let effects = &update["effects"];
            let retained = |snapshot: &Value| {
                let id = snapshot["memo"]["id"].as_str().unwrap();
                assert!(
                    effects["html"]
                        .as_str()
                        .unwrap()
                        .contains(&format!(r#"wire:id="{id}""#)),
                    "missing retained child {id}"
                );
                let fragments: String = effects["slotFragments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|fragment| fragment.as_str().unwrap())
                    .filter(|html| html.contains(&format!("|id={id}|")))
                    .collect();
                slots(&fragments)
            };
            // A self-closing tag has no default entry. Every paired tag has one,
            // even when nothing was rendered or the body contains only whitespace.
            let direct = [
                "absent",
                "empty",
                "paired",
                "spaces",
                "newline",
                "nbsp",
                "padded",
                "mixed",
                "duplicate",
            ]
            .into_iter()
            .map(|case| (case.to_owned(), format!("{case}-lazy"), case.to_owned()));
            let dynamic = ["text", "empty", "absent"].into_iter().map(|case| {
                (
                    format!("prefix-{case}"),
                    format!("prefix-{case}-lazy"),
                    format!("dynamic-{case}"),
                )
            });
            for (key, lazy_key, case) in direct.chain(dynamic) {
                let child = slot_child(&page.html, &key);
                let pending = slot_child(&page.html, &lazy_key);
                let snapshot: Value = serde_json::from_str(&attr(child, "wire:snapshot"))?;
                let pending_signed = attr(pending, "wire:snapshot");
                let pending_snapshot: Value = serde_json::from_str(&pending_signed)?;
                let expression = attr(pending, "x-init");
                let argument = expression
                    .strip_prefix("$wire.__lazyLoad('")
                    .unwrap()
                    .strip_suffix("')")
                    .unwrap();
                let resumed = page
                    .update(
                        &pending_signed,
                        json!([{"method":"__lazyLoad","params":[argument]}]),
                    )
                    .await?;
                let resumed_snapshot = serde_json::from_str(resumed["snapshot"].as_str().unwrap())?;
                assert_eq!(
                    json!({
                        "mount": slot_state(child, &snapshot),
                        "retained": retained(&snapshot),
                        "pending": slot_state(pending, &pending_snapshot),
                        "retainedPending": retained(&pending_snapshot),
                        "lazyResume": slot_state(resumed["effects"]["html"].as_str().unwrap(), &resumed_snapshot),
                    }),
                    fixture["slotWhitespace"][mode][case],
                    "{mode}: {key}"
                );
            }
        }
        Ok(())
    })
}

#[test]
fn blade_dynamic_component_keeps_the_ordinary_attribute_bag() -> Result<()> {
    oxwire::test::run(async {
        for markers in [true, false] {
            let router = router(markers).await?;
            let response = router
                .oneshot(Request::get("http://app.test/blade-dynamic-ordinary").body(Body::empty())?)
                .await?;
            let status = response.status();
            let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
            assert_eq!(status, StatusCode::OK, "{html}");
            assert!(html.contains(r#"<aside title="ordinary">ordinary: Blade body</aside>"#));
            let bags = html
                .split(r#"<output id="bag">"#)
                .skip(1)
                .map(|tail| serde_json::from_str::<Value>(tail.split_once("</output>").unwrap().0))
                .collect::<serde_json::Result<Vec<_>>>()?;
            assert_eq!(
                bags,
                [
                    json!({"title": "ordinary"}),
                    json!({"title": "ordinary", "oxwire:paired_slot": "user"})
                ],
                "morph markers enabled: {markers}"
            );
        }
        Ok(())
    })
}

#[test]
fn blade_dynamic_component_rejects_an_oxwire_target_like_laravel() -> Result<()> {
    use oxblade::error::{Error as BladeError, ErrorKind};
    use std::sync::{Arc, Mutex};

    oxwire::test::run(async {
        let fixture = oracle();
        for (mode, markers) in [("marked", true), ("clean", false)] {
            let reports = Arc::new(Mutex::new(Vec::new()));
            let observed = reports.clone();
            let router = configured_router(
                markers,
                OxwireConfig::default().max_blade_iterations,
                move |errors, _| {
                    errors.report_all(move |error| {
                        if let Some(blade) =
                            error.chain().find_map(|cause| cause.downcast_ref::<BladeError>())
                        {
                            observed.lock().unwrap().push((blade.kind, blade.message.clone()));
                        }
                    });
                },
            )
            .await?;
            for shape in ["text", "empty", "absent"] {
                assert_eq!(fixture["bladeDynamicLivewireTarget"][mode][shape], "unresolved");
            }
            for shape in ["text", "empty", "absent", "forged", "alias", "namespace", "case"] {
                let response = router
                    .clone()
                    .oneshot(
                        Request::get(format!("http://app.test/blade-dynamic-{shape}")).body(Body::empty())?,
                    )
                    .await?;
                assert_eq!(
                    response.status(),
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "{mode}: {shape}"
                );
                let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
                assert!(!html.contains("oxwire:dynamic-component"), "{html}");
                assert!(!html.contains("morph-oracle-slot-receiver"), "{html}");
                let report = std::mem::take(&mut *reports.lock().unwrap());
                let [(kind, message)] = report.as_slice() else {
                    panic!("expected one reported Blade error for {mode}: {shape}, got {report:?}");
                };
                assert_eq!(*kind, ErrorKind::Render);
                assert!(message.contains("Blade <x-dynamic-component> cannot mount Oxwire components. Use <oxwire:dynamic-component> instead."), "{message}");
            }
        }
        Ok(())
    })
}

#[test]
fn duplicate_named_slots_charge_both_bodies() -> Result<()> {
    oxwire::test::run(async {
        for (mode, markers) in [("marked", true), ("clean", false)] {
            let router = router_with_iterations(markers, 6).await?;
            for (path, status) in [
                ("/duplicate-budget-control", StatusCode::OK),
                ("/duplicate-budget", StatusCode::PAYLOAD_TOO_LARGE),
            ] {
                let response = router
                    .clone()
                    .oneshot(Request::get(format!("http://app.test{path}")).body(Body::empty())?)
                    .await?;
                assert_eq!(response.status(), status, "{mode}: {path}");
            }
        }
        Ok(())
    })
}
