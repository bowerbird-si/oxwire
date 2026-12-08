//! View selection is recomputed per component render, including after hydration.

#![cfg(feature = "testing")]

use laravel::{Application, config::Env};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireServiceProvider, RenderView, prelude::*};

#[oxwire::component(template = "<article>default: {{ amount }}</article>")]
#[derive(Serialize, Deserialize, Default)]
struct SelectableView {
    compact: bool,
    amount: i32,
}

#[oxwire::actions]
impl SelectableView {
    fn with(&self, #[cx] cx: &mut Cx) -> Result<Value> {
        if self.compact {
            cx.select_view(
                RenderView::named("oxwire-test::selected-view")
                    .with("caption", "chosen")
                    .with("amount", -1)
                    .with("status", "selected"),
            );
        }
        Ok(json!({"status": "with"}))
    }
}

#[test]
fn selected_view_is_render_local_and_with_data_has_precedence()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    oxwire::test::run(async {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "http://app.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_views(|views, _| {
                views.namespace("oxwire-test", laravel::embed!("tests/views"));
            })
            .try_create()?;
        let mut component = oxwire::test::<SelectableView>(&app)
            .mount(json!({"amount": 7}))
            .await;
        component.assert_status(200);
        assert!(component.html().contains("default: 7"));

        component.set("compact", true).await.assert_status(200);
        assert!(
            component.html().contains("chosen: 7 (with)"),
            "{}",
            component.html()
        );
        assert!(component.html().contains(r#"wire:name="selectable-view""#));
        assert_eq!(component.get("amount"), Some(json!(7)));

        component.set("compact", false).await.assert_status(200);
        assert!(component.html().contains("default: 7"));
        Ok(())
    })
}

#[oxwire::component(template = "<article>static view</article>")]
#[derive(Serialize, Deserialize, Default)]
struct ReplayPicker {}

#[oxwire::actions]
impl ReplayPicker {
    fn with(&self, #[cx] cx: &mut Cx) -> Result<Value> {
        cx.select_view(
            RenderView::inline("fixtures/replay-picker", "<article>{{ caption }}</article>")
                .with("caption", "inline replay")
                .layout("oxwire-test::wp4-view-layout")
                .title("Selected title"),
        );
        Ok(Value::Null)
    }
}

#[test]
fn full_page_replay_uses_prepared_inline_view_and_layout()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    oxwire::test::run(async {
        use axum::{
            body::{Body, to_bytes},
            http::Request,
        };
        use tower::ServiceExt as _;

        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "http://app.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_views(|views, _| {
                views.namespace("oxwire-test", laravel::embed!("tests/views"));
            })
            .with_routing(|routes, _| {
                routes.web(|routes| {
                    routes.get("/replay", oxwire::page::<ReplayPicker>().handler());
                });
            })
            .try_create()?;
        let router = OxwireServiceProvider::router(app)
            .await
            .map_err(|error| error.to_string())?;
        let response = router
            .oneshot(Request::get("http://app.test/replay").body(Body::empty())?)
            .await?;
        let status = response.status();
        let html = String::from_utf8(to_bytes(response.into_body(), 2_000_000).await?.to_vec())?;
        assert_eq!(status, 200, "{html}");
        assert!(html.contains("<title>Selected title</title>"));
        assert_eq!(html.matches("inline replay").count(), 1);
        assert!(!html.contains("static view"));
        Ok(())
    })
}

#[oxwire::component(template = "<article>default</article>")]
#[derive(Serialize, Deserialize, Default)]
struct TrustedPresentation {
    plain: bool,
}

#[oxwire::actions]
impl TrustedPresentation {
    async fn with(&self, #[cx] cx: &mut Cx) -> Result<oxwire::ComponentViewData> {
        use laravel::view::Html;
        let view = RenderView::inline(
            "fixtures/trusted-presentation",
            "<article>{!! selected !!} {!! hook !!}</article>",
        )
        .with_html("selected", Html::raw("<b>{{ not_a_template }}</b>"));
        cx.select_view(if self.plain {
            view.with("selected", "<b>untrusted</b>")
        } else {
            view
        });
        Ok(oxwire::ComponentViewData::default().with_html("hook", Html::raw("<i>hook markup</i>")))
    }
}

#[test]
fn trusted_html_is_rendered_as_data_only() -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>
{
    oxwire::test::run(async {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "http://app.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .try_create()?;
        let mut component = oxwire::test::<TrustedPresentation>(&app).mount(()).await;
        component.assert_status(200);
        assert!(
            component
                .html()
                .contains("<b>{{ not_a_template }}</b> <i>hook markup</i>")
        );

        let snapshot: Value = {
            let html = scraper::Html::parse_fragment(component.html());
            let selector = scraper::Selector::parse("article").map_err(|error| error.to_string())?;
            let root = html.select(&selector).next().ok_or("missing component root")?;
            serde_json::from_str(root.attr("wire:snapshot").ok_or("missing snapshot")?)?
        };
        assert_eq!(snapshot["data"], json!({"plain": false}));
        assert!(!snapshot.to_string().contains("hook markup"));
        assert!(!snapshot.to_string().contains("not_a_template"));
        assert_eq!(component.get("hook"), None);

        component.set("hook", "not writable").await.assert_status(500);
        component.commit().await.assert_status(200);
        assert!(component.html().contains("<i>hook markup</i>"));
        component.set("plain", true).await.assert_status(500);
        Ok(())
    })
}
