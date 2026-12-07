//! Page effect directives, restricted bindings, and automatic injection.

#![cfg(feature = "testing")]

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use laravel::{Application, config::Env};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireConfig, OxwireServiceProvider, RenderView, prelude::*};
use tower::ServiceExt as _;

const INJECTION: &str = "\"'><img src=x onerror=alert(1)>&";

#[oxwire::component(template = "<article></article>")]
#[derive(Serialize, Deserialize, Default)]
struct GuardedBinding {
    visible: String,
    profile: oxwire::PhpValue,
    #[locked]
    protected: String,
    #[wire(skip)]
    private: String,
    #[locked]
    locked_parent: std::collections::BTreeMap<String, String>,
}

#[oxwire::actions]
impl GuardedBinding {
    fn mount(&mut self) {
        let mut profile = oxwire::StdObject::default();
        profile
            .fields_mut()
            .insert("name", oxwire::PhpValue::String("Initial".into()));
        self.profile = oxwire::PhpValue::Object(profile);
    }

    fn with(&self, #[cx] cx: &mut Cx) -> Result<Value> {
        assert!(self.private.is_empty());
        let path = cx.page_url().rsplit('/').next().unwrap_or_default();
        let selection = match path {
            "named-layout" => RenderView::inline(
                "test/page-effects/named-layout",
                r#"<article>@section("page-heading")Section from the component@endsection Named slot component</article>"#,
            )
            .layout("page-tests::named-page-slot")
            .title("First title")
            .title("Ignored title"),
            "malformed-directive" => RenderView::inline(
                "test/page-effects/malformed-directive",
                "<article>@entangle()</article>",
            ),
            "non-text-path" => RenderView::inline(
                "test/page-effects/non-text-path",
                "<article>@entangle(42)</article>",
            ),
            "bag" => RenderView::inline(
                "test/page-effects/bag",
                r#"<x-page-tests::attribute-binding wire:model.live="visible" />"#,
            ),
            "wrapper" => RenderView::inline(
                "test/page-effects/wrappers",
                "<article>@teleport(probe)<span>{{ probe }}</span>@endteleport</article>",
            )
            .with("probe", INJECTION),
            "this" => RenderView::inline(
                "test/page-effects/this",
                r#"<article data-component="@this"><script type="application/json">@this</script></article>"#,
            ),
            "mutator" => RenderView::inline("test/page-effects/mutator", "<article>Component</article>")
                .layout("page-tests::wp4-view-layout")
                .response(|response| {
                    *response.status_mut() = StatusCode::CREATED;
                    *response.body_mut() = Body::from("<html><head></head><body>Replacement</body></html>");
                }),
            _ => RenderView::inline(
                "test/page-effects/path",
                r#"<article data-binding="@entangle(path)"></article>"#,
            )
            .with(
                "path",
                match path {
                    "injection" => INJECTION,
                    _ => path,
                },
            ),
        };
        cx.select_view(selection);
        Ok(Value::Null)
    }
}

#[test]
fn directives_and_mutator_fail_closed() -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    oxwire::test::run(async {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "http://app.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_config(|config, _| {
                let oxwire = config.section_mut::<OxwireConfig>();
                oxwire.inject_assets = false;
                oxwire.max_blade_expansions = 4;
            })
            .with_views(|views, _| {
                views.namespace("page-tests", laravel::embed!("tests/views"));
            })
            .with_routing(|routes, _| {
                routes.web(|routes| {
                    routes.get(
                        "/binding/{variant}",
                        oxwire::page::<GuardedBinding>()
                            .layout("page-tests::wp4-view-layout")
                            .handler(),
                    );
                    routes.get(
                        "/named/{variant}",
                        oxwire::page::<GuardedBinding>()
                            .layout("page-tests::wp4-view-layout")
                            .slot("body")
                            .handler(),
                    );
                    routes.get("/vite/{variant}", |request: laravel::http::Request| async move {
                        let count = if request.uri().path().ends_with("/over") {
                            3
                        } else {
                            2
                        };
                        oxwire::view(
                            "page-tests::vite-budget",
                            json!({
                                "entries": ["missing-a", "missing-b"],
                                "more": vec!["missing"; count],
                            }),
                        )
                    });
                    routes.get("/persist", || async {
                        oxwire::view("page-tests::persist-page", json!({"probe": INJECTION}))
                    });
                    routes.get("/fragment", || async {
                        oxwire::view("page-tests::persist-page", json!({"probe": INJECTION}))
                            .fragment("summary")
                    });
                    routes.get("/not-ok", || async {
                        oxwire::view("page-tests::persist-page", json!({"probe": INJECTION})).with_status(202)
                    });
                    routes.get("/manual-config", || async {
                        oxwire::view("page-tests::manual-script-config", ())
                    });
                    routes.get("/force", || async {
                        oxwire::force_assets()?;
                        Ok::<_, laravel::Error>(laravel::view::Html::raw(
                            "<html><head></head><body>Forced</body></html>",
                        ))
                    });
                });
            })
            .try_create()?;
        let router = OxwireServiceProvider::router(app)
            .await
            .map_err(|error| error.to_string())?;
        let get = |path: &str| {
            let url = format!("http://app.test{path}");
            let router = router.clone();
            async move {
                let response = router.oneshot(Request::get(url).body(Body::empty())?).await?;
                let status = response.status();
                let body = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>((status, body))
            }
        };

        for rejected in [
            "protected",
            "private",
            "locked_parent.name",
            "visible.constructor",
            "missing",
            "injection",
            "profile.missing",
            "profile.name.child",
            "non-text-path",
        ] {
            let (status, html) = get(&format!("/binding/{rejected}")).await?;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{rejected}");
            assert!(!html.contains("<img src=x"));
        }
        assert_eq!(
            get("/binding/malformed-directive").await?.0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        let (status, html) = get("/binding/profile.name").await?;
        assert_eq!(status, StatusCode::OK, "{html}");
        assert!(html.contains(".entangle('profile.name')"), "{html}");
        let (status, html) = get("/named/named-layout").await?;
        assert_eq!(status, StatusCode::OK, "{html}");
        assert!(html.contains("Named slot component"), "{html}");
        assert!(html.contains("<h1>Section from the component</h1>"), "{html}");
        assert!(html.contains("<title>First title</title>"), "{html}");
        assert!(!html.contains("Ignored title"), "{html}");
        let (status, html) = get("/vite/limit").await?;
        assert_eq!(status, StatusCode::OK, "{html}");
        let (status, html) = get("/vite/over").await?;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{html}");
        let (status, html) = get("/binding/bag").await?;
        assert_eq!(status, 200, "{html}");
        assert!(html.contains(".entangle('visible').live"), "{html}");
        let (status, html) = get("/binding/this").await?;
        assert_eq!(status, 200);
        assert!(html.contains("data-component=\"window.Livewire.find('"));
        assert!(
            html.contains("<script type=\"application/json\">window.Livewire.find('"),
            "{html}"
        );

        let (status, html) = get("/binding/wrapper").await?;
        assert_eq!(status, 200, "{html}");
        assert!(
            html.contains(r#"x-teleport="&quot;&#039;&gt;&lt;img src=x onerror=alert(1)&gt;&amp;""#),
            "{html}"
        );
        assert!(!html.contains("<img src=x"));

        let (status, html) = get("/persist").await?;
        assert_eq!(status, 200);
        assert!(
            html.contains(r#"x-persist="&quot;&#039;&gt;&lt;img src=x onerror=alert(1)&gt;&amp;""#),
            "{html}"
        );
        assert!(html.contains("data-update-uri"));
        let (comment, rest) = html.split_once("-->").ok_or("missing fixture comment")?;
        assert!(comment.contains("<html-example>") && !comment.contains("headless"));
        let (open, rest) = rest.split_once("<html>").ok_or("missing html opening tag")?;
        assert!(!open.contains("headless"));
        assert!(rest.starts_with(r#"<style id="headless">"#), "{rest}");
        assert!(
            rest.find("data-update-uri").ok_or("missing client script")?
                < rest.find("</html>").ok_or("missing html closing tag")?
        );
        assert!(!html.contains("<img src=x"));
        let (status, html) = get("/force").await?;
        assert_eq!(status, 200);
        assert!(html.contains("data-update-uri"));
        for (path, expected) in [("/not-ok", StatusCode::ACCEPTED), ("/fragment", StatusCode::OK)] {
            let (status, html) = get(path).await?;
            assert_eq!(status, expected, "{html}");
            assert!(!html.contains("data-update-uri"));
            assert!(!html.contains("headless"));
        }
        let (status, html) = get("/manual-config").await?;
        assert_eq!(status, StatusCode::OK);
        assert!(html.contains(r#"<script nonce="fixture-manual" data-navigate-once="true">"#));
        assert!(html.contains("window.livewireScriptConfig"));
        assert!(!html.contains("<script src="));

        let (status, html) = get("/binding/mutator").await?;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(html, "<html><head></head><body>Replacement</body></html>");
        Ok(())
    })
}
