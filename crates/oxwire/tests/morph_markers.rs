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

#[oxwire::component(view = "morph::lazy")]
#[derive(Serialize, Deserialize, Default)]
struct MorphOracleLazy {}

#[oxwire::actions]
impl MorphOracleLazy {
    fn placeholder() -> &'static str {
        r#"<article id="lazy"></article>"#
    }
}

#[oxwire::component(
    template = "<main>@if(true)<b>page</b>@endif</main><x-oxwire-layout-slot name=\"heading\">@if(true)<b>heading</b>@endif</x-oxwire-layout-slot>"
)]
#[derive(Serialize, Deserialize, Default)]
struct MorphOraclePage {}

async fn router(markers: bool) -> Result<Router> {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", "http://app.test")
        .with_env("APP_KEY", KEY)
        .with_config(move |config, _| {
            config.set(OxwireConfig {
                inject_morph_markers: markers,
                ..OxwireConfig::default()
            });
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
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
        let router = router(markers).await?;
        let response = router
            .clone()
            .oneshot(Request::get("http://app.test/").body(Body::empty())?)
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
        let lazy = html.split_once("<article ").unwrap().1;
        let argument = attr(lazy, "x-init");
        let lazy_argument = argument
            .strip_prefix("$wire.__lazyLoad('")
            .unwrap()
            .strip_suffix("')")
            .unwrap()
            .into();
        Ok(Self {
            router,
            cookies,
            token: attr(&html, "data-csrf"),
            parent: attr(&html, "wire:snapshot"),
            lazy: attr(lazy, "wire:snapshot"),
            lazy_argument,
            html,
        })
    }

    async fn send(&self, snapshot: &str, calls: Value) -> Result<(StatusCode, String)> {
        let request = Request::post("http://app.test/oxwire/update")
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
        assert_eq!(page.send(&unsigned_change, calls.clone()).await?.0.as_u16(), 419);
        *entry = json!(encoded);
        let signed = keys.sign(&memo, verified.child_hints(), verified.encoded_data())?;
        assert_eq!(page.send(&signed, calls).await?.0.as_u16(), 419);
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
        for label in ["heading", "page"] {
            assert!(
                body.contains(&format!(
                    "<!--[if BLOCK]><![endif]--><b>{label}</b><!--[if ENDBLOCK]><![endif]-->"
                )),
                "{body}"
            );
        }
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
