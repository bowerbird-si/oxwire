//! Action model bindings, authorization ordering and request-local route parameters.

#![cfg(feature = "testing")]

use std::sync::atomic::{AtomicUsize, Ordering};

use laravel::{Application, config::Env};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{Model, OxwireConfig, OxwireServiceProvider, WireModel, prelude::*};

static LOADS: AtomicUsize = AtomicUsize::new(0);

struct Record(String);

impl WireModel for Record {
    type Key = String;

    fn wire_key(&self) -> String {
        self.0.clone()
    }

    async fn load(key: String) -> Result<Option<Self>> {
        LOADS.fetch_add(1, Ordering::Relaxed);
        Ok(matches!(key.as_str(), "visible" | "private").then_some(Self(key)))
    }
}

type BoundRecord = Model<Record>;

#[oxwire::component(template = "<div>{{ selected }}</div>")]
#[derive(Serialize, Deserialize, Default)]
struct Picker {
    selected: String,
}

async fn permitted(_: &mut Cx, row: &BoundRecord) -> bool {
    row.get().is_ok_and(|record| record.0 == "visible")
}

async fn denied(_: &mut Cx) -> bool {
    false
}

#[oxwire::actions]
impl Picker {
    #[authorize(permitted, row)]
    pub fn select(&mut self, row: BoundRecord, suffix: String) -> Result<()> {
        self.selected = format!("{}{}", row.get()?.0, suffix);
        Ok(())
    }

    #[authorize(denied)]
    pub fn forbidden(&mut self, row: Model<Record>) {
        self.selected.clone_from(row.key());
    }

    pub fn optional(&mut self, row: Option<BoundRecord>) -> Result<String> {
        Ok(row
            .map(|row| row.get().map(|record| record.0.clone()))
            .transpose()?
            .unwrap_or_default())
    }
}

#[test]
fn action_models_load_only_for_well_formed_calls_and_require_separate_authorization() {
    oxwire::test::run(async {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(
                    OxwireServiceProvider::default().update_route_parameter(|request, _| {
                        request.header("x-test-tenant").map(str::to_owned)
                    }),
                );
            })
            .with_config(|config, _| {
                config.section_mut::<OxwireConfig>().update_uri = Some("/{tenant}/actions".into());
            })
            .create();

        let mut picker = oxwire::test::<Picker>(&app)
            .with_headers([("x-test-tenant", "fruit & veg")])
            .mount(())
            .await;
        picker
            .call("forbidden", json!(["private"]))
            .await
            .assert_forbidden();
        assert_eq!(LOADS.load(Ordering::Relaxed), 0);
        picker
            .call("select", json!(["visible", 42]))
            .await
            .assert_status(419);
        picker
            .call("select", json!(["visible", "", "extra"]))
            .await
            .assert_status(419);
        picker
            .call("select", json!([{"key":"visible"}, ""]))
            .await
            .assert_status(419);
        assert_eq!(LOADS.load(Ordering::Relaxed), 0);

        picker
            .call("select", json!({"row": "visible", "suffix": "!"}))
            .await
            .assert_ok()
            .assert_see("visible!");
        picker
            .call("select", json!(["private", "!"]))
            .await
            .assert_forbidden();
        picker
            .call("select", json!(["missing", "!"]))
            .await
            .assert_not_found();
        assert_eq!(LOADS.load(Ordering::Relaxed), 3);

        picker
            .call("optional", json!([]))
            .await
            .assert_ok()
            .assert_returned("");
        picker
            .call("optional", json!([null]))
            .await
            .assert_ok()
            .assert_returned("");
        assert_eq!(LOADS.load(Ordering::Relaxed), 3);
        picker
            .call("optional", json!(["visible"]))
            .await
            .assert_ok()
            .assert_returned("visible");
        picker
            .call("optional", json!(["missing"]))
            .await
            .assert_not_found();
        assert_eq!(LOADS.load(Ordering::Relaxed), 5);
    });
}
