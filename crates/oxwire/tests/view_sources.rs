//! View-first rendering through the Laravel router and the stock wire protocol.

use std::{fs, path::PathBuf};

use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use laravel::{Application, config::Env};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireConfig, OxwireServiceProvider, prelude::*};
use tower::ServiceExt as _;

const ORIGIN: &str = "http://app.test";
type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[oxwire::component(name = "view-source-behavior", template = "<div>class template</div>")]
#[derive(Serialize, Deserialize, Default)]
struct Behavior {
    count: i32,
}

#[oxwire::actions]
impl Behavior {
    fn mount(&mut self) {
        self.count = 7;
    }
}

#[oxwire::component(name = "view-source-custom", template = "<div>class template</div>")]
#[derive(Serialize, Deserialize, Default)]
struct Custom {}

#[oxwire::actions]
impl Custom {
    fn placeholder() -> &'static str {
        "<div></div>"
    }
}

#[oxwire::component(name = "view-only", template = "<div>Class with a model</div>")]
#[derive(Serialize, Deserialize, Default)]
struct NamedViewOnly {
    project: Option<oxwire::ModelKey<u64>>,
}

struct Tree(PathBuf);

impl Tree {
    fn new() -> std::io::Result<Self> {
        let root = std::env::temp_dir().join(format!("oxwire-view-prep-{:016x}", rand::random::<u64>()));
        fs::create_dir(&root)?;
        Ok(Self(root))
    }

    fn put(&self, path: &str, text: &str) -> std::io::Result<()> {
        let path = self.0.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text)
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn router(tree: &Tree, global_placeholder: bool) -> TestResult<axum::Router> {
    let root = tree.0.clone();
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", ORIGIN)
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(OxwireServiceProvider::default());
        })
        .with_views(|views, _| {
            views.namespace("oxwire-test", laravel::embed!("tests/views"));
        })
        .with_config(move |config, _| {
            let config = config.section_mut::<OxwireConfig>();
            config.component_locations = vec![root];
            config
                .component_view_bindings
                .insert("bound".into(), "view-source-behavior".into());
            config
                .component_view_bindings
                .insert("explicit".into(), "view-source-custom".into());
            config.component_placeholder = global_placeholder.then(|| "oxwire-test::wp4-placeholder".into());
        })
        .with_routing(|routes, _| {
            routes.web(|routes| {
                for (path, name) in [("/panel", "panel"), ("/single", "single"), ("/bound", "bound")] {
                    routes.get(
                        path,
                        oxwire::page_named(name)
                            .layout("oxwire-test::wp4-view-layout")
                            .handler(),
                    );
                }
                routes.get(
                    "/omitted-html-end",
                    oxwire::page_named("single")
                        .layout("oxwire-test::page-omitted-html-end")
                        .handler(),
                );
                for (path, name) in [
                    ("/local", "single"),
                    ("/global", "bound"),
                    ("/explicit", "explicit"),
                ] {
                    routes.get(
                        path,
                        oxwire::page_named(name)
                            .layout("oxwire-test::wp4-view-layout")
                            .defer()
                            .handler(),
                    );
                }
            });
        })
        .try_create()?;
    OxwireServiceProvider::router(app)
        .await
        .map_err(|error| error.to_string().into())
}

async fn get(router: &axum::Router, uri: &str) -> TestResult<(u16, String)> {
    let response = router
        .clone()
        .oneshot(Request::get(format!("{ORIGIN}{uri}")).body(Body::empty())?)
        .await?;
    let status = response.status().as_u16();
    let body = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
    Ok((status, body))
}

fn attribute(html: &str, name: &str) -> TestResult<String> {
    let (_, value) = html
        .split_once(&format!(r#"{name}=""#))
        .ok_or_else(|| format!("missing {name}"))?;
    let (value, _) = value.split_once('"').ok_or("unterminated attribute")?;
    Ok(value
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&"))
}

fn effects(html: &str) -> TestResult<Value> {
    Ok(serde_json::from_str(&attribute(html, "wire:effects")?)?)
}

fn fixtures() -> std::io::Result<Tree> {
    let tree = Tree::new()?;
    tree.put("panel/panel.blade.html", "<main>Module panel</main>")?;
    tree.put("bound.blade.html", "<main>Bound count: {{ count }}</main>")?;
    tree.put(
        "explicit.blade.html",
        "<main>Explicit</main>\n@placeholder <span>Do not use extracted</span> @endplaceholder",
    )?;
    tree.put(
        "single.blade.html",
        r#"<main>Module panel</main>
<script>
import thing from './thing.js';
console.log(thing);
</script>
<style>
main { color: red; }
</style>
<style global>
body { color: black; }
</style>
@placeholder
<div>Loading from file</div>
@endplaceholder
"#,
    )?;
    Ok(tree)
}

#[test]
fn default_guard_distinguishes_the_view_only_registration_from_a_same_named_class() -> TestResult {
    oxwire::test::run(async {
        let tree = Tree::new()?;
        tree.put(
            "unbound-project.blade.html",
            "<div {{ attributes }}>Unbound view</div>",
        )?;
        let root = tree.0.clone();
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", ORIGIN)
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default().default_guard(|cx| {
                    Box::pin(async move {
                        let key = cx.key_of("project");
                        let allowed = if cx.page_url().ends_with("/unbound") {
                            key.is_err()
                        } else {
                            key? == json!(42)
                        };
                        if allowed { Ok(()) } else { Err(laravel::abort(403)) }
                    })
                }));
            })
            .with_views(|views, _| {
                views.namespace("oxwire-test", laravel::embed!("tests/views"));
            })
            .with_config(move |config, _| {
                config.section_mut::<OxwireConfig>().component_locations = vec![root];
            })
            .with_routing(|routes, _| {
                routes.web(|routes| {
                    routes.get("/class", || async {
                        oxwire::view("oxwire-test::guard-view-only-class", ())
                    });
                    routes.get("/unbound", || async {
                        oxwire::view("oxwire-test::guard-view-only-unbound", ())
                    });
                });
            })
            .try_create()?;
        let router = OxwireServiceProvider::router(app)
            .await
            .map_err(|error| error.to_string())?;
        let (status, html) = get(&router, "/class").await?;
        assert_eq!(status, 200, "{html}");
        assert!(html.contains("Class with a model"), "{html}");
        let (status, html) = get(&router, "/unbound").await?;
        assert_eq!(status, 200, "{html}");
        assert!(html.contains("Unbound view"), "{html}");
        assert_eq!(attribute(&html, "project")?, "42");
        Ok(())
    })
}

#[test]
fn view_first_binding_and_placeholder_fallbacks() -> TestResult {
    oxwire::test::run(async {
        let tree = fixtures()?;
        let with_global = router(&tree, true).await?;
        let (status, bound) = get(&with_global, "/bound").await?;
        assert_eq!(status, 200, "{bound}");
        assert!(bound.contains("Bound count: 7"), "{bound}");
        assert!(!bound.contains("class template"));
        let mounted = with_global
            .clone()
            .oneshot(Request::get(format!("{ORIGIN}/bound")).body(Body::empty())?)
            .await?;
        let cookies = mounted
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|header| header.to_str().ok()?.split(';').next())
            .collect::<Vec<_>>()
            .join("; ");
        let html = String::from_utf8(to_bytes(mounted.into_body(), 2_000_000).await?.to_vec())?;
        let request = Request::post(format!("{ORIGIN}/oxwire/update"))
        .header("Cookie", cookies)
        .header("Content-Type", "application/json")
        .header("X-Livewire", "1")
        .body(Body::from(json!({
            "_token": attribute(&html, "data-csrf")?,
            "components": [{ "snapshot": attribute(&html, "wire:snapshot")?, "updates": { "count": 12 }, "calls": [] }]
        }).to_string()))?;
        let updated = with_global.clone().oneshot(request).await?;
        let status = updated.status();
        let body = to_bytes(updated.into_body(), 2_000_000).await?;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let payload: Value = serde_json::from_slice(&body)?;
        let html = payload["components"][0]["effects"]["html"]
            .as_str()
            .ok_or("missing bound view update")?;
        assert!(html.contains("Bound count: 12"), "{html}");
        assert!(html.contains(r#"wire:name="bound""#));

        for (path, expected) in [
            ("/local", "Loading from file"),
            ("/global", "Global skeleton"),
            ("/explicit", "</div>"),
        ] {
            let (status, body) = get(&with_global, path).await?;
            assert_eq!(status, 200, "{body}");
            assert!(body.contains(expected), "{body}");
            assert!(body.contains("__lazyLoad"));
            assert!(!body.contains("Do not use extracted"));
            assert!(!body.contains("Bound count:"));
            if path == "/explicit" {
                assert!(!body.contains("Global skeleton"));
            }
        }
        let without_global = router(&tree, false).await?;
        let (status, body) = get(&without_global, "/global").await?;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("</div>"));
        assert!(!body.contains("Global skeleton"));
        Ok(())
    })
}

#[test]
fn page_injection_handles_inline_svg_and_an_omitted_html_end() -> TestResult {
    oxwire::test::run(async {
        let tree = fixtures()?;
        tree.put("panel/panel.blade.html", "<main><svg><title/></svg></main>")?;
        let router = router(&tree, false).await?;
        let (status, html) = get(&router, "/panel").await?;
        assert_eq!(status, 200);
        assert!(html.contains("<svg><title/></svg>"), "{html}");
        assert!(
            html.split_once("</body>")
                .is_some_and(|(body, _)| body.contains("data-update-uri")),
            "{html}"
        );

        let (status, html) = get(&router, "/omitted-html-end").await?;
        assert_eq!(status, 200);
        assert!(!html.contains("</html>"), "{html}");
        let (head, body) = html.split_once("</head>").ok_or("missing head end")?;
        assert!(head.contains(r#"id="omitted-html-asset""#), "{html}");
        assert!(head.contains(r#"rel="modulepreload""#), "{html}");
        assert!(body.contains("Module panel"), "{html}");
        // Like native, don't auto-inject the client when </html> is absent.
        assert!(!html.contains("data-update-uri"), "{html}");
        Ok(())
    })
}

#[test]
fn module_bodies_and_mount_delivery_match_php_and_generation_reloads_sidecars() -> TestResult {
    oxwire::test::run(async {
        let tree = fixtures()?;
        let before = router(&tree, false).await?;
        assert_eq!(get(&before, "/oxwire/js/panel.js").await?.0, 404);
        tree.put(
            "panel/panel.js",
            "import thing from './thing.js';\nconsole.log(thing);\n",
        )?;
        tree.put("panel/panel.css", "main { color: red; }\n")?;
        tree.put("panel/panel.global.css", "body { color: black; }\n")?;

        let loaded = router(&tree, false).await?;
        // Native Livewire v4.4.11, conformance/php/view-preparation-oracle.php.
        let oracle: Value = serde_json::from_str(include_str!(
            "../../../conformance/native/view-preparation/wp4-view-modules.json"
        ))?;
        for name in ["panel", "single"] {
            let (status, html) = get(&loaded, &format!("/{name}")).await?;
            assert_eq!(status, 200, "{html}");
            assert!(html.contains("Module panel"));
            assert!(!html.contains("<script>\nimport"));
            let effects = effects(&html)?;
            for key in oracle["effects"].as_array().ok_or("oracle effect list")? {
                assert!(
                    effects[key.as_str().ok_or("effect key")?].as_u64().is_some(),
                    "{effects}"
                );
            }
            let version = effects["scriptModule"].as_u64().ok_or("script version")?;
            assert!(
                html.contains(&format!(
                    r#"rel="modulepreload" href="{ORIGIN}/oxwire/js/{name}.js?v={version}""#
                )),
                "{html}"
            );
            let js = get(&loaded, &format!("/oxwire/js/{name}.js")).await?;
            let scoped = get(&loaded, &format!("/oxwire/css/{name}.css")).await?;
            let global = get(&loaded, &format!("/oxwire/css/{name}.global.css")).await?;
            assert_eq!(js, (200, oracle["js"].as_str().ok_or("oracle js")?.into()));
            assert_eq!(
                scoped,
                (
                    200,
                    oracle["scoped"]
                        .as_str()
                        .ok_or("oracle css")?
                        .replace("{name}", name)
                )
            );
            assert_eq!(
                global,
                (200, oracle["global"].as_str().ok_or("oracle global css")?.into())
            );
            assert_eq!(
                get(&loaded, &format!("/oxwire/js/{name}.js?v={version}")).await?,
                js
            );
        }
        let original = effects(&get(&loaded, "/panel").await?.1)?["scriptModule"].clone();
        let (status, lazy) = get(&loaded, "/local").await?;
        assert_eq!(status, 200, "{lazy}");
        assert!(lazy.contains("rel=\"modulepreload\""));
        assert!(effects(&lazy)?.get("scriptModule").is_none());

        tree.put("panel/panel.js", "console.log('changed');")?;
        fs::remove_file(tree.0.join("panel/panel.global.css"))?;
        let after = router(&tree, false).await?;
        assert!(
            get(&loaded, "/oxwire/js/panel.js")
                .await?
                .1
                .contains("console.log(thing)")
        );
        assert!(
            get(&after, "/oxwire/js/panel.js")
                .await?
                .1
                .contains("console.log('changed')")
        );
        assert_eq!(get(&after, "/oxwire/css/panel.global.css").await?.0, 404);
        let next = effects(&get(&after, "/panel").await?.1)?;
        assert_ne!(original, next["scriptModule"]);
        assert!(next.get("globalStyleModule").is_none());
        Ok(())
    })
}

#[oxwire::component(name = "embedding-behavior", template = "<div>class template</div>")]
#[derive(Serialize, Deserialize, Default)]
struct EmbeddingBehavior {
    status: String,
}

#[oxwire::actions]
impl EmbeddingBehavior {
    pub fn apply_filters(&mut self, status: String) {
        self.status = status;
    }
}

#[derive(Clone)]
struct HostNonce(&'static str);

struct ApplyHostNonce;

impl laravel::http::Middleware for ApplyHostNonce {
    async fn handle(
        &self,
        request: laravel::http::Request,
        next: laravel::http::Next,
    ) -> Result<laravel::http::Response> {
        if let Some(nonce) = request.extension::<HostNonce>() {
            laravel::view::use_csp_nonce(nonce.0);
        }
        Ok(next.run(request).await)
    }
}

#[test]
fn mounted_csp_routes_serve_a_raw_update_the_client_and_a_module() -> TestResult {
    oxwire::test::run(async {
        let tree = Tree::new()?;
        tree.put("filters/filters.blade.html", "<main>Filter: {{ status }}</main>")?;
        let module = "console.log('mounted module');\n";
        tree.put("filters/filters.js", module)?;
        let root = tree.0.clone();
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", ORIGIN)
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_middleware(|global, _| {
                global.prepend(ApplyHostNonce);
            })
            .with_views(|views, _| {
                views.namespace("oxwire-test", laravel::embed!("tests/views"));
            })
            .with_config(move |config, _| {
                let wire = config.section_mut::<OxwireConfig>();
                wire.path = "/settings/wire".into();
                wire.update_uri = Some("/settings/wire/actions".into());
                wire.script_uri = Some("/settings/wire/client.js".into());
                wire.csp = true;
                wire.bind = oxwire::BindMode::Session;
                wire.component_locations = vec![root];
                wire.component_view_bindings
                    .insert("filters".into(), "embedding-behavior".into());
            })
            .with_routing(|routes, _| {
                routes.web(|routes| {
                    routes.get(
                        "/settings/filters",
                        oxwire::page_named("filters")
                            .layout("oxwire-test::wp4-view-layout")
                            .handler(),
                    );
                });
            })
            .try_create()?;
        let router = OxwireServiceProvider::router(app).await?;
        let mut mount = Request::get(format!("{ORIGIN}/settings/filters")).body(Body::empty())?;
        mount.extensions_mut().insert(HostNonce("outer-response-nonce"));
        let response = router.clone().oneshot(mount).await?;
        assert_eq!(response.status(), 200);
        let cookies = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|header| header.to_str().ok()?.split(';').next())
            .collect::<Vec<_>>()
            .join("; ");
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        assert_eq!(
            attribute(&html, "data-update-uri")?,
            format!("{ORIGIN}/settings/wire/actions")
        );
        assert_eq!(
            attribute(&html, "data-module-url")?,
            format!("{ORIGIN}/settings/wire")
        );
        assert!(html.contains("nonce=\"outer-response-nonce\""), "{html}");
        let script = attribute(&html, "src")?;
        let script = script.strip_prefix(ORIGIN).ok_or("wrong client origin")?;
        assert!(script.starts_with("/settings/wire/client.js?id="), "{script}");
        let (status, body) = get(&router, script).await?;
        assert_eq!(status, 200);
        assert_eq!(body, include_str!("../assets/livewire/livewire.csp.min.js"));
        let (status, body) = get(&router, "/settings/wire/js/filters.js").await?;
        assert_eq!(status, 200);
        assert!(body.contains("export function run"), "{body}");
        assert!(body.contains(module.trim()), "{body}");

        let response = router
            .oneshot(
                Request::post(format!("{ORIGIN}/settings/wire/actions"))
                    .header("Cookie", cookies)
                    .header("Content-Type", "application/json")
                    .header("X-Livewire", "1")
                    .body(Body::from(
                        json!({
                            "_token": attribute(&html, "data-csrf")?,
                            "components": [{
                                "snapshot": attribute(&html, "wire:snapshot")?,
                                "updates": {},
                                "calls": [{"method": "apply_filters", "params": ["approved"], "metadata": {}}]
                            }]
                        })
                        .to_string(),
                    ))?,
            )
            .await?;
        let status = response.status();
        let body = to_bytes(response.into_body(), 2_000_000).await?;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let result: Value = serde_json::from_slice(&body)?;
        let rendered = result["components"][0]["effects"]["html"]
            .as_str()
            .ok_or("no update HTML")?;
        assert!(rendered.contains("Filter: approved"), "{rendered}");
        Ok(())
    })
}

#[oxwire::component(
    name = "script-edge-cases",
    template = "<div>edge</div><script>\r\n/* license */ import x from './x.js'; $wire.on('ready', x);\r\nimport\ty from './y.js';\r\nconst openingBrace = /\\{/;\r\nimport afterRegex from './after.js';\r\nconst nested = `a ${`b\r\nexport default fake;\r\n`} c`;\r\nconsole.log(y, afterRegex, openingBrace, nested);\r\n</script>"
)]
#[derive(Serialize, Deserialize, Default)]
struct ScriptEdgeCases {
    count: i32,
}

#[test]
fn macro_component_script_matches_file_backed_hoisting_and_scanner_rules() -> TestResult {
    oxwire::test::run(async {
        let tree = Tree::new()?;
        tree.put("bound.blade.html", "<div>bound</div>")?;
        tree.put("explicit.blade.html", "<div>explicit</div>")?;
        let router = router(&tree, false).await?;
        let (status, body) = get(&router, "/oxwire/js/script-edge-cases.js").await?;
        assert_eq!(status, 200);
        let (head, run_body) = body
            .split_once("\n\nexport function run($wire, $js) {")
            .ok_or("missing run wrapper")?;
        assert!(head.contains("import x from './x.js';"), "{head}");
        assert!(head.contains("import\ty from './y.js';"), "{head}");
        assert!(head.contains("import afterRegex from './after.js';"), "{head}");
        assert!(!head.contains("$wire.on"), "{head}");
        assert!(run_body.contains("$wire.on('ready', x);"), "{run_body}");
        assert!(run_body.contains("const openingBrace = /\\{/;"), "{run_body}");
        Ok(())
    })
}
