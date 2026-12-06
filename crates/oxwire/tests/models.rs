//! Model keys are authenticated, locked, and resolved as one identity map.

#![cfg(feature = "testing")]

use std::sync::atomic::{AtomicUsize, Ordering};

use laravel::{
    Application,
    config::{Env, database::ConnectionConfig},
    db,
    model::model,
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{Model, Models, OxwireServiceProvider, WireModel, prelude::*};

#[model(route_key = "slug")]
#[derive(WireModel)]
struct FrameworkNote {
    id: i64,
    slug: String,
}

struct Row {
    key: u64,
    caption: &'static str,
}

static BATCHES: AtomicUsize = AtomicUsize::new(0);

impl WireModel for Row {
    type Key = u64;

    fn wire_key(&self) -> u64 {
        self.key
    }

    async fn load(key: u64) -> Result<Option<Self>> {
        Ok((key == 1).then_some(Self {
            key,
            caption: "from database",
        }))
    }

    async fn load_many(keys: Vec<u64>) -> Result<Vec<Self>> {
        BATCHES.fetch_add(1, Ordering::Relaxed);
        assert!(keys.len() <= 2);
        let mut rows = Vec::new();
        for key in keys {
            if let Some(row) = Self::load(key).await? {
                rows.push(row);
            }
        }
        Ok(rows)
    }
}

#[derive(Serialize, Deserialize, Wire, Default)]
struct RequiredPair {
    first: String,
    second: String,
}

#[oxwire::form]
#[derive(Serialize, Deserialize, Default)]
struct SplitForm {
    first: String,
    second: String,
}

#[oxwire::component(template = "<section>{{ caption }}</section>")]
#[derive(Serialize, Deserialize, Default)]
struct ModelPanel {
    row: Option<Model<Row>>,
    rows: Models<Row>,
    count: u32,
    pair: RequiredPair,
    present_form: SplitForm,
    other_present_form: SplitForm,
    absent_form: Option<SplitForm>,
}

static PANEL_BOOTS: AtomicUsize = AtomicUsize::new(0);
static PANEL_UPDATES: AtomicUsize = AtomicUsize::new(0);

impl oxwire::Hooks for ModelPanel {
    fn boot(&mut self, _: &mut Cx) -> Result<()> {
        PANEL_BOOTS.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn updating(&mut self, _: &oxwire::Path<'_>, _: &Value, _: &mut Cx) -> Result<()> {
        PANEL_UPDATES.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

#[oxwire::actions]
impl ModelPanel {
    pub fn mount(&mut self, missing: Option<bool>) {
        let key = if missing.unwrap_or(false) { 2 } else { 1 };
        self.row = Some(Model::new(Row {
            key,
            caption: "from mount",
        }));
        self.rows = Models::from_rows([Row {
            key,
            caption: "from mount",
        }]);
    }

    fn with(&self) -> Result<Value> {
        let row = self.row.as_ref().ok_or_else(|| laravel::abort(500))?.get()?;
        let first = self
            .rows
            .entries()
            .first()
            .ok_or_else(|| laravel::abort(500))?
            .get()?;
        if row.caption == "from database" {
            assert!(std::ptr::eq(row, first));
        }
        Ok(json!({"caption": row.caption}))
    }
}

#[test]
fn model_fields_share_one_batch_and_missing_rows_are_404()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    oxwire::test::run(async {
        let application = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "http://app.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_config(|config, _| {
                let mut connection = ConnectionConfig::new("sqlite::memory:");
                connection.max_connections = 1;
                config
                    .section_mut::<oxwire::OxwireConfig>()
                    .payload
                    .max_container_entries = 2;
                config.database.default = "test".into();
                config.database.add_connection("test", connection);
            })
            .try_create()?;
        application
            .scope(async || -> Result<()> {
                db::query!("CREATE TABLE framework_notes (id INTEGER PRIMARY KEY, slug TEXT NOT NULL)")
                    .statement()
                    .await?;
                db::query!("INSERT INTO framework_notes VALUES (8, 'note')")
                    .statement()
                    .await?;
                let notes = FrameworkNote::load_many(vec![8]).await?;
                assert_eq!(notes.first().map(WireModel::wire_key), Some(8));
                Ok(())
            })
            .await
            .map_err(|error| error.to_string())?;
        let mut component = oxwire::test::<ModelPanel>(&application).mount(()).await;
        component.assert_see("from mount");
        let data = oxwire::dehydrate(component.instance())?;
        assert_eq!(data["row"], json!([null, {"class": "Row", "key": 1, "s": "mdl"}]));
        assert_eq!(
            data["rows"],
            json!([null, {"keys": [1], "class": "Illuminate\\Database\\Eloquent\\Collection", "modelClass": "Row", "s": "elcln"}])
        );
        assert_eq!(component.get("row"), Some(Value::Null));
        component
            .refresh()
            .await
            .assert_status(200)
            .assert_see("from database");
        assert_eq!(BATCHES.load(Ordering::Relaxed), 1);
        component.set("row", 2).await.assert_status(419);
        component.set("rows.0", 2).await.assert_status(419);
        // Hydration precedes live lock checks in the sequential update lifecycle.
        // Each denied request still loads one declared batch, never an edited key.
        assert_eq!(BATCHES.load(Ordering::Relaxed), 3);

        component.set("count", "not a number").await.assert_status(419);
        assert_eq!(BATCHES.load(Ordering::Relaxed), 4);

        let native: Value =
            serde_json::from_str(include_str!("../../../conformance/native/domain-codecs.json"))?;
        let incomplete = &native["updateArguments"]["incompletePair"];
        assert_eq!(incomplete["error"], "InvalidArgumentException");
        assert_eq!(
            incomplete["trace"],
            json!([["boot"], ["updating", "count", "int", 5]])
        );
        // Like the native trace, the earlier update reaches updating before
        // the failing replacement is decoded. Nothing is snapshotted.
        let boots = PANEL_BOOTS.load(Ordering::Relaxed);
        let hooks = PANEL_UPDATES.load(Ordering::Relaxed);
        component
            .set_batch(json!({"count":"5","pair":{"first":"written"}}))
            .await
            .assert_status(419);
        assert_eq!(BATCHES.load(Ordering::Relaxed), 5);
        assert_eq!(PANEL_BOOTS.load(Ordering::Relaxed), boots + 1);
        assert_eq!(PANEL_UPDATES.load(Ordering::Relaxed), hooks + 1);
        assert_eq!(component.get("count"), Some(json!(0)));

        let mut missing = oxwire::test::<ModelPanel>(&application)
            .mount(json!({"missing":true}))
            .await;
        missing.refresh().await.assert_status(404);
        assert_eq!(BATCHES.load(Ordering::Relaxed), 6);
        let hooks = PANEL_UPDATES.load(Ordering::Relaxed);
        // Two raw updates and two raw children fit the per-container limit,
        // but expansion of the present form plus the absent root yields three.
        let boots = PANEL_BOOTS.load(Ordering::Relaxed);
        component
            .set_batch(json!({"present_form":{"first":"new","second":"new"},"absent_form":{}}))
            .await
            .assert_status(413);
        assert_eq!(BATCHES.load(Ordering::Relaxed), 6);
        assert_eq!(PANEL_BOOTS.load(Ordering::Relaxed), boots);
        assert_eq!(PANEL_UPDATES.load(Ordering::Relaxed), hooks);
        // A required empty form always disappears from the expanded list.
        component
            .set_batch(json!({"present_form":{"first":"new","second":"new"},"other_present_form":{}}))
            .await
            .assert_status(200);
        assert_eq!(BATCHES.load(Ordering::Relaxed), 7);
        assert_eq!(PANEL_UPDATES.load(Ordering::Relaxed), hooks + 2);
        Ok(())
    })
}

#[derive(Serialize)]
struct Draft {
    id: u64,
    title: &'static str,
    secret: &'static str,
    comments: Vec<Comment>,
}

#[derive(Serialize)]
struct Comment {
    body: &'static str,
    private_note: &'static str,
}

impl WireModel for Draft {
    type Key = u64;

    fn wire_key(&self) -> u64 {
        self.id
    }

    async fn load(key: u64) -> Result<Option<Self>> {
        Ok(Some(Self {
            id: key,
            title: "title",
            secret: "hidden attribute",
            comments: vec![Comment {
                body: "comment",
                private_note: "hidden relation field",
            }],
        }))
    }
}

struct Editable;

impl oxwire::LegacyPolicy for Editable {
    fn rules() -> oxwire::LegacyRules {
        use laravel::validation::Rule;
        oxwire::LegacyRules::default()
            .field("title", [Rule::required()])
            .field("comments.*.body", [Rule::required()])
    }
}

#[oxwire::component(template = "<div>{{ title }}</div>")]
#[derive(Serialize, Deserialize, Default)]
struct LegacyPanel {
    draft: Option<oxwire::LegacyModel<Draft, Editable>>,
}

#[oxwire::actions]
impl LegacyPanel {
    async fn mount(&mut self) -> Result<()> {
        let draft = Draft::load(4).await?.ok_or_else(|| laravel::abort(404))?;
        self.draft = Some(oxwire::LegacyModel::new(draft)?);
        Ok(())
    }

    fn with(&self) -> Result<Value> {
        let draft = self.draft.as_ref().ok_or_else(|| laravel::abort(404))?;
        Ok(json!({"title":draft.attributes()["title"]}))
    }
}

#[test]
fn legacy_rules_filter_and_protect_adjacent_fields_in_whole_writes_and_relations()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    oxwire::test::run(async {
        let application = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "http://app.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .try_create()?;
        let mut component = oxwire::test::<LegacyPanel>(&application).mount(()).await;
        assert!(!component.html().contains("hidden attribute"));
        assert!(!component.html().contains("hidden relation field"));
        component
            .set("draft.title", "changed")
            .await
            .assert_status(200)
            .assert_see("changed");
        component
            .set("draft.comments.0.body", "changed")
            .await
            .assert_status(200);
        component
            .set("draft.secret", "not writable")
            .await
            .assert_status(500);
        component
            .set("draft", json!({"title": "next", "secret": "not writable"}))
            .await
            .assert_status(500);
        component
            .set(
                "draft.comments",
                json!([{"body": "next", "private_note": "not writable"}]),
            )
            .await
            .assert_status(500);
        component
            .set("draft.comments.0.private_note", "__rm__")
            .await
            .assert_status(500);
        Ok(())
    })
}
