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
    #[locked]
    protected: String,
    #[wire(skip)]
    private: String,
    #[locked]
    locked_parent: std::collections::BTreeMap<String, String>,
}

#[oxwire::actions]
impl GuardedBinding {
    fn with(&self, #[cx] cx: &mut Cx) -> Result<Value> {
        assert!(self.private.is_empty());
        let path = cx.page_url().rsplit('/').next().unwrap_or_default();
        let selection = match path {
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
                config.section_mut::<OxwireConfig>().inject_assets = false;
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
        ] {
            let (status, html) = get(&format!("/binding/{rejected}")).await?;
            assert_eq!(status, 500, "{rejected}");
            assert!(!html.contains("<img src=x"));
        }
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
        assert!(html.contains("headless"));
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
