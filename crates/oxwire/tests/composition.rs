//! Test reactive and modelable fields through the framework-backed test client.

#![cfg(feature = "testing")]

use laravel::{Application, config::Env};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireConfig, OxwireServiceProvider, prelude::*};

#[oxwire::component(template = "<div>{{ number }}</div>")]
#[derive(Serialize, Deserialize, Default)]
struct ReactiveValue {
    #[reactive]
    number: i32,
}

#[oxwire::actions]
impl ReactiveValue {
    pub fn mutate(&mut self) {
        self.number += 1;
    }
}

#[oxwire::component(template = "<div>{{ text }}</div>")]
#[derive(Serialize, Deserialize, Default)]
struct ModelableValue {
    #[modelable]
    text: String,
}

#[oxwire::component(
    template = r#"<div>@if(depth > 0)<x-oxwire-slot-shell><x-oxwire-recursive-slot :depth="depth - 1" /></x-oxwire-slot-shell>@endif</div>"#
)]
#[derive(Serialize, Deserialize, Default)]
struct RecursiveSlot {
    depth: u32,
}

#[oxwire::component(template = "<section>{{ slot }}</section>")]
#[derive(Serialize, Deserialize, Default)]
struct SlotShell {}

fn app() -> std::result::Result<Application, Box<dyn std::error::Error + Send + Sync>> {
    app_with_depth(16)
}

fn app_with_depth(
    depth: usize,
) -> std::result::Result<Application, Box<dyn std::error::Error + Send + Sync>> {
    Ok(Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", "http://app.test")
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(OxwireServiceProvider::default());
        })
        .with_config(move |config, _| {
            config.section_mut::<OxwireConfig>().max_mount_depth = depth;
        })
        .try_create()?)
}

#[test]
fn recursive_tags_in_parent_owned_slots_respect_the_request_depth()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    oxwire::test::run(async {
        let app = app()?;
        let mut component = oxwire::test::<RecursiveSlot>(&app)
            .mount(json!({"depth": 2}))
            .await;
        component.assert_status(200);
        assert_eq!(
            component.html().matches("wire:name=\"recursive-slot\"").count(),
            3
        );
        assert!(!component.html().contains("<!--oxwire:"));

        let shallow = app_with_depth(2)?;
        oxwire::test::<RecursiveSlot>(&shallow)
            .mount(json!({"depth": 2}))
            .await
            .assert_status(413);
        Ok(())
    })
}

#[test]
fn reactive_values_reject_local_action_and_browser_mutations()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    oxwire::test::run(async {
        let app = app()?;
        let mut component = oxwire::test::<ReactiveValue>(&app)
            .mount(json!({"number": 7}))
            .await;
        assert_eq!(component.get("number"), Some(json!(7)));
        component.call("mutate", ()).await.assert_status(500);

        let mut component = oxwire::test::<ReactiveValue>(&app)
            .mount(json!({"number": 7}))
            .await;
        component.set("number", 9).await.assert_status(500);
        Ok(())
    })
}

#[test]
fn standalone_modelable_field_accepts_its_own_update()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    oxwire::test::run(async {
        let app = app()?;
        let mut component = oxwire::test::<ModelableValue>(&app).mount(()).await;
        component.set("text", "editable").await.assert_status(200);
        assert_eq!(component.get("text"), Some(json!("editable")));
        Ok(())
    })
}
