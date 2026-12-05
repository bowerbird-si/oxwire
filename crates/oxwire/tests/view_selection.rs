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

#[tokio::test]
async fn selected_view_is_render_local_and_with_data_has_precedence()
-> std::result::Result<(), Box<dyn std::error::Error>> {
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
}
