//! Native PHP 8.4 / Livewire 4.4.11 form, Wireable and model tuple fixtures.
#![allow(clippy::unwrap_used)]

use oxwire::{
    Error, LegacyModel, LegacyModels, LegacyPolicy, LegacyRelation, LegacyRules, Memo, Model, ModelState,
    Models, Path, PathError, PhpArray, Result, SnapshotKeys, Synth, SynthValue, Wire, WireModel, dehydrate,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize, Wire)]
struct PersonData {
    name: String,
    flags: PhpArray<bool>,
}

struct Person(PersonData);

impl Synth for Person {
    type Repr = PersonData;
    const PHP_CLASS: Option<&'static str> = Some("ProbeWireable");

    fn to_wire(&self) -> std::result::Result<PersonData, PathError> {
        Ok(PersonData {
            name: self.0.name.clone(),
            flags: self.0.flags.clone(),
        })
    }

    fn from_wire(value: PersonData) -> std::result::Result<Self, PathError> {
        if value.name.is_empty() {
            return Err(PathError::Value);
        }
        Ok(Self(value))
    }
}

#[oxwire::form(php_class = "ProbeForm")]
#[derive(Serialize, Deserialize, Default)]
struct PageForm {
    title: String,
    tags: PhpArray<String>,
}

#[derive(Serialize)]
struct Post {
    id: u64,
    title: String,
    password: Option<String>,
    owner: Option<Box<Post>>,
}

impl Post {
    fn new(id: u64, title: &str) -> Self {
        Self {
            id,
            title: title.into(),
            password: Some("should not appear in the snapshot".into()),
            owner: None,
        }
    }
}

impl WireModel for Post {
    type Key = u64;
    const PHP_CLASS: Option<&'static str> = Some("ProbePost");
    const MORPH_ALIAS: Option<&'static str> = Some("probe-post");

    fn wire_key(&self) -> Self::Key {
        self.id
    }

    fn new_unsaved() -> Option<Self> {
        Some(Self {
            id: 0,
            title: String::new(),
            password: None,
            owner: None,
        })
    }

    async fn load(key: Self::Key) -> Result<Option<Self>> {
        Ok((key == 12 || key == 3).then(|| Self::new(key, "restored")))
    }
}

struct Public;

impl LegacyPolicy for Public {
    const CONNECTION: Option<Option<&'static str>> = Some(None);

    fn rules() -> LegacyRules {
        LegacyRules::default().field("title", [laravel::validation::Rule::required()])
    }

    fn cast(path: &str, value: Value) -> std::result::Result<Value, PathError> {
        if path == "title" {
            return value
                .as_str()
                .map(|text| Value::String(text.trim().to_owned()))
                .ok_or(PathError::Value);
        }
        Ok(value)
    }
}

struct Private;

impl LegacyPolicy for Private {
    const CONNECTION: Option<Option<&'static str>> = Some(None);

    fn rules() -> LegacyRules {
        LegacyRules::default()
    }
}

struct LoadedRelation;
impl LegacyPolicy for LoadedRelation {
    const CONNECTION: Option<Option<&'static str>> = Some(None);
    const RELATIONS: &'static [&'static str] = &["owner"];
    const RELATION_CODECS: &'static [LegacyRelation] =
        &[LegacyRelation::one("owner", "id", "probe-post").with_connection(None)];

    fn rules() -> LegacyRules {
        LegacyRules::default().field("owner.title", [laravel::validation::Rule::required()])
    }
}

#[derive(Serialize, Deserialize, Wire)]
#[serde(rename_all = "camelCase")]
struct Domain {
    wireable: SynthValue<Person>,
    form: PageForm,
    model: Model<Post>,
    unsaved: ModelState<Post>,
    models: Models<Post>,
    empty_models: Models<Post>,
    legacy: LegacyModel<Post, Public>,
    legacy_many: LegacyModels<Post, Public>,
    legacy_private: LegacyModel<Post, Private>,
    legacy_relation: LegacyModel<Post, LoadedRelation>,
}

fn domain() -> Domain {
    let mut with_owner = Post::new(12, "Hello");
    with_owner.owner = Some(Box::new(Post::new(3, "Bye")));
    Domain {
        wireable: SynthValue::new(Person(PersonData {
            name: "Jane".into(),
            flags: [true].into(),
        })),
        form: PageForm {
            title: "Hello".into(),
            tags: ["rust".into()].into(),
        },
        model: Model::new(Post::new(12, "Hello")),
        unsaved: ModelState::Unsaved(Post::new_unsaved().unwrap()),
        models: Models::from_rows([
            Post::new(12, "Hello"),
            Post::new(3, "Bye"),
            Post::new(12, "Hello"),
        ]),
        empty_models: Models::default(),
        legacy: LegacyModel::new(Post::new(12, "Hello")).unwrap(),
        legacy_many: LegacyModels::from_rows([
            Post::new(12, "Hello"),
            Post::new(3, "Bye"),
            Post::new(12, "Hello"),
        ])
        .unwrap(),
        legacy_private: LegacyModel::new(Post::new(12, "Hello")).unwrap(),
        legacy_relation: LegacyModel::new(with_owner).unwrap(),
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../conformance/native/domain-codecs.json")).unwrap()
}

fn keys() -> SnapshotKeys {
    SnapshotKeys::new(b"domain conformance key", &[]).unwrap()
}

#[test]
fn domain_tuple_bytes_match_php_and_model_fields_stay_locked() {
    let mut domain = domain();
    let data = dehydrate(&domain).unwrap();
    let signed = keys().sign(&Memo::default(), &Default::default(), &data).unwrap();
    let (_, payload) = signed.split_once(",\"data\":").unwrap();
    let (payload, _) = payload.rsplit_once(",\"checksum\":").unwrap();
    assert_eq!(payload, fixture()["mountJson"].as_str().unwrap());
    assert!(!payload.contains("password"));
    assert_eq!(domain.get(&Path::parse("model").unwrap()), Ok(Value::Null));
    assert_eq!(
        domain.set(&Path::parse("model").unwrap(), json!(3)),
        Err(PathError::Protected)
    );
    assert_eq!(
        domain.set(&Path::parse("models.0.title").unwrap(), json!("x")),
        Err(PathError::Protected)
    );

    let restored: Domain = keys().verify(&signed).unwrap().hydrate().unwrap();
    assert!(restored.unsaved.key().is_none());
    assert_eq!(restored.unsaved.get().unwrap().title, "");
    assert_eq!(
        restored
            .models
            .entries()
            .iter()
            .map(|item| *item.key())
            .collect::<Vec<_>>(),
        vec![12, 3, 12]
    );
    assert_eq!(restored.wireable.get().0.name, "Jane");
    assert_eq!(restored.form.title, "Hello");
    assert_eq!(
        restored.legacy_relation.attributes(),
        &json!({"owner": {"title": "Bye"}})
    );
    assert_eq!(
        dehydrate(&restored).unwrap()["legacyRelation"],
        data["legacyRelation"]
    );
}

#[test]
fn custom_domain_validation_is_atomic_and_legacy_rules_remain_in_force() {
    let mut state = domain();
    let path = Path::parse("wireable.name").unwrap();
    assert_eq!(state.set(&path, json!("")), Err(PathError::Value));
    assert_eq!(state.get(&path), Ok(json!("Jane")));
    assert_eq!(state.set(&path, json!("Janet")), Ok(()));
    assert_eq!(state.get(&path), Ok(json!("Janet")));
    assert_eq!(
        state.set(&path, json!("__rm__")),
        Err(PathError::UnsupportedUnset)
    );
    assert_eq!(
        state.set(&Path::parse("form.title").unwrap(), json!("__rm__")),
        Err(PathError::UnsupportedUnset)
    );
    assert_eq!(
        state.set(&Path::parse("legacyMany.1.id").unwrap(), json!(5)),
        Err(PathError::LegacyRule)
    );
    assert_eq!(
        state.set(&Path::parse("legacyMany.1.title").unwrap(), json!("  Edited  ")),
        Ok(())
    );
    assert_eq!(
        state.legacy_many.entries().get(1).unwrap().cast("title"),
        Ok(json!("Edited"))
    );
    assert_eq!(
        state.legacy_many.entries().get(1).unwrap().attributes()["title"],
        "  Edited  "
    );

    let mut forged = dehydrate(&state).unwrap();
    forged["wireable"][1]["class"] = json!("NotProbeWireable");
    let signed = keys()
        .sign(&Memo::default(), &Default::default(), &forged)
        .unwrap();
    assert!(matches!(
        keys().verify(&signed).unwrap().hydrate::<Domain>(),
        Err(Error::Snapshot)
    ));
}

#[test]
fn legacy_edits_keep_other_row_allocations_and_protect_declared_identity() {
    struct IdVisible;
    impl LegacyPolicy for IdVisible {
        const RELATION_CODECS: &'static [LegacyRelation] =
            &[LegacyRelation::one("owner", "id", "probe-post")];
        fn rules() -> LegacyRules {
            LegacyRules::default().field("owner.id", [laravel::validation::Rule::required()])
        }
    }
    let mut post = Post::new(12, "first");
    post.owner = Some(Box::new(Post::new(3, "other")));
    let mut view = LegacyModel::<Post, IdVisible>::new(post).unwrap();
    let path = Path::parse("owner.id").unwrap();
    assert_eq!(view.get(&path), Ok(json!(3)));
    assert_eq!(view.set(&path, json!(4)), Err(PathError::Protected));
    assert_eq!(
        view.set(&Path::parse("owner").unwrap(), json!({"id":4})),
        Err(PathError::Protected)
    );
    assert!(
        serde_json::from_value::<LegacyModel<Post, IdVisible>>(json!({
            "key": 12,
            "attributes": {"owner": {"key": 3, "attributes": {"id": 4}}}
        }))
        .is_err()
    );
    let mut state = domain();
    let other = || {
        state.legacy_many.entries().get(0).unwrap().attributes()["title"]
            .as_str()
            .unwrap()
            .as_ptr()
    };
    let before = other();
    state
        .set(&Path::parse("legacyMany.1.title").unwrap(), json!("updated"))
        .unwrap();
    assert_eq!(
        state.legacy_many.entries().get(0).unwrap().attributes()["title"]
            .as_str()
            .unwrap()
            .as_ptr(),
        before
    );
}

#[cfg(feature = "testing")]
mod adapter {
    use super::*;
    use laravel::{Application, config::Env};
    use oxblade_laravel::{BladeEngine, BladeServiceProvider};
    use oxwire::{Cx, OxwireServiceProvider};

    #[oxwire::component(template = "<div>{{ form.title }}</div>")]
    #[derive(Serialize, Deserialize, Default)]
    struct FormProbe {
        trace: Vec<String>,
        form: PageForm,
    }

    #[oxwire::actions]
    impl FormProbe {
        #[updating(form.title)]
        fn updating_title(&mut self) {
            self.trace.push("updating:form.title".into());
        }

        #[updating(form.tags)]
        fn updating_tags(&mut self) {
            self.trace.push("updating:form.tags".into());
        }

        #[updated(form.title)]
        fn updated_title(&mut self) {
            self.trace.push("updated:form.title".into());
        }

        #[updated(form.tags)]
        fn updated_tags(&mut self) {
            self.trace.push("updated:form.tags".into());
        }
    }

    #[derive(Serialize, Deserialize, Wire)]
    struct NestedLock {
        #[locked]
        weight: f64,
        title: String,
    }

    static TITLE_UPDATING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static NESTED_UPDATING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static FORM_HOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    #[oxwire::form]
    #[derive(Serialize, Deserialize)]
    struct OptionalForm {
        #[locked]
        owner: String,
        title: String,
        sibling: String,
        #[locked]
        factor: f64,
        nested: NestedLock,
        dynamic: Value,
    }

    #[oxwire::component(template = "<div>optional form</div>")]
    #[derive(Serialize, Deserialize)]
    struct OptionalFormProbe {
        finished: Vec<String>,
        hook_argument: Value,
        form: Option<OptionalForm>,
    }

    impl Default for OptionalFormProbe {
        fn default() -> Self {
            Self {
                finished: vec![],
                hook_argument: Value::Null,
                form: Some(OptionalForm {
                    owner: "owner".into(),
                    title: "title".into(),
                    sibling: "sibling".into(),
                    factor: 1.0,
                    dynamic: Value::Null,
                    nested: NestedLock {
                        weight: 1e18,
                        title: "nested".into(),
                    },
                }),
            }
        }
    }

    impl oxwire::Hooks for OptionalFormProbe {
        fn boot(&mut self, _: &mut Cx) -> oxwire::Result<()> {
            FORM_HOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn updating(&mut self, path: &Path<'_>, value: &Value, _: &mut Cx) -> oxwire::Result<()> {
            if path.segments() == ["form", "title"] {
                TITLE_UPDATING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            if path.segments() == ["form", "nested"] {
                NESTED_UPDATING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                self.hook_argument = value.clone();
            }
            Ok(())
        }
    }

    #[oxwire::actions]
    impl OptionalFormProbe {
        #[updated(form.title)]
        fn changed(&mut self) {
            self.finished.push("form.title".into());
        }
    }

    #[test]
    fn optional_form_preserves_siblings_literals_and_locked_echoes() {
        oxwire::test::run(async {
            let php = fixture();
            assert_eq!(
                php["protectedEdits"]["unchangedLockedEcho"],
                "Livewire\\Features\\SupportLockedProperties\\CannotUpdateLockedPropertyException"
            );
            assert_eq!(php["protectedEdits"]["literalRemovalMarker"], "Exception");
            let app = application();
            let mut mounted = oxwire::test::<OptionalFormProbe>(&app).mount(()).await;
            mounted
                .set(
                    "form",
                    json!({"title":"__rm__","owner":"owner","factor":1,
                                 "nested":{"weight":1000000000000000001_u64,"title":"new"}}),
                )
                .await
                .assert_status(200);
            assert_eq!(mounted.get("form.title"), Some(json!("__rm__")));
            assert_eq!(mounted.get("form.sibling"), Some(json!("sibling")));
            assert_eq!(mounted.get("finished"), Some(json!(["form.title"])));
            assert_eq!(mounted.get("form.nested.title"), Some(json!("new")));
            assert_eq!(mounted.get("hook_argument"), Some(json!({"title":"new"})));
            assert_eq!(mounted.instance().form.as_ref().unwrap().nested.weight, 1e18);

            mounted
                .set("form", json!({"nested":{"weight":1000000000000000001_u64}}))
                .await
                .assert_status(200);
            assert_eq!(mounted.get("hook_argument"), Some(json!({"title":"new"})));
            let title_hooks = TITLE_UPDATING.load(std::sync::atomic::Ordering::SeqCst);
            let nested_hooks = NESTED_UPDATING.load(std::sync::atomic::Ordering::SeqCst);
            mounted
                .set("form", json!({"title":"allowed","nested":{"weight":2}}))
                .await
                .assert_status(419);
            assert_eq!(
                TITLE_UPDATING.load(std::sync::atomic::Ordering::SeqCst),
                title_hooks + 1
            );
            assert_eq!(
                NESTED_UPDATING.load(std::sync::atomic::Ordering::SeqCst),
                nested_hooks
            );
            assert_eq!(mounted.instance().form.as_ref().unwrap().nested.weight, 1e18);
            let hooks = FORM_HOOKS.load(std::sync::atomic::Ordering::SeqCst);
            mounted
                .set_batch(json!({"form.title":"earlier write","form.nested.title":false}))
                .await
                .assert_status(419);
            assert_eq!(
                TITLE_UPDATING.load(std::sync::atomic::Ordering::SeqCst),
                title_hooks + 2
            );
            assert_eq!(mounted.get("form.title"), Some(json!("__rm__")));
            assert_eq!(FORM_HOOKS.load(std::sync::atomic::Ordering::SeqCst), hooks + 1);
            let mut deep = Value::Null;
            for _ in 0..47 {
                deep = json!({"child":deep});
            }
            mounted.set("form.factor", deep.clone()).await.assert_status(413);
            mounted
                .set("form", json!({"dynamic":deep}))
                .await
                .assert_status(413);
            assert_eq!(FORM_HOOKS.load(std::sync::atomic::Ordering::SeqCst), hooks + 1);
            mounted
                .set("form", json!({"factor":"1"}))
                .await
                .assert_status(419);
            mounted
                .set("form", json!({"owner":"other"}))
                .await
                .assert_status(419);
        })
    }

    #[derive(Serialize, Deserialize, Wire)]
    #[wire(key = "id")]
    struct KeyedRow {
        id: u32,
        #[locked]
        owner: String,
        title: String,
    }

    #[oxwire::component(template = "<div>batch</div>")]
    #[derive(Serialize, Deserialize)]
    struct KeyedBatch {
        rows: Vec<KeyedRow>,
        last_updating_id: Option<u32>,
    }

    impl Default for KeyedBatch {
        fn default() -> Self {
            Self {
                last_updating_id: None,
                rows: vec![
                    KeyedRow {
                        id: 1,
                        owner: "first".into(),
                        title: "one".into(),
                    },
                    KeyedRow {
                        id: 2,
                        owner: "second".into(),
                        title: "two".into(),
                    },
                ],
            }
        }
    }

    static BATCH_HOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    impl oxwire::Hooks for KeyedBatch {
        fn boot(&mut self, _: &mut Cx) -> oxwire::Result<()> {
            BATCH_HOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn updating(&mut self, path: &Path<'_>, _: &Value, _: &mut Cx) -> oxwire::Result<()> {
            BATCH_HOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if path.segments() == ["rows", "0"] {
                self.last_updating_id = Some(self.rows[0].id);
            }
            Ok(())
        }
    }

    #[test]
    fn positional_writes_follow_the_live_keyed_order() {
        oxwire::test::run(async {
            let app = application();
            let mut mounted = oxwire::test::<KeyedBatch>(&app).mount(()).await;
            let hooks = BATCH_HOOKS.load(std::sync::atomic::Ordering::SeqCst);
            mounted
                .set_batch(json!({
                    "rows":[{"id":2},{"id":1}],
                    "rows.0":{"owner":"first","title":"rejected"}
                }))
                .await
                .assert_status(419);
            assert_eq!(BATCH_HOOKS.load(std::sync::atomic::Ordering::SeqCst), hooks + 2);
            mounted
                .set_batch(json!({
                    "rows.0":{"owner":"first","title":"stays with first"},
                    "rows":[{"id":2},{"id":1}]
                }))
                .await
                .assert_status(200);
            assert_eq!(mounted.get("rows.1.title"), Some(json!("stays with first")));
            mounted
                .set_batch(json!({
                    "rows":[{"id":2},{"id":1}],
                    "rows.0":{"owner":"second","title":"accepted"}
                }))
                .await
                .assert_status(200);
            assert_eq!(mounted.get("rows.0.title"), Some(json!("accepted")));
            assert_eq!(mounted.get("rows.0.owner"), Some(json!("second")));
            assert_eq!(mounted.get("last_updating_id"), Some(json!(2)));
        })
    }

    #[derive(Serialize, Deserialize, Wire)]
    #[wire(key = "id")]
    struct PlainRow {
        id: u32,
        title: String,
    }

    #[derive(Serialize, Deserialize, Wire)]
    #[wire(key = "id")]
    struct ReplacementRow {
        id: u32,
        #[locked]
        #[serde(default)]
        owner: String,
        title: String,
    }

    #[oxwire::component(template = "<div>sequential</div>")]
    #[derive(Serialize, Deserialize)]
    struct SequentialDomain {
        rows: Vec<ReplacementRow>,
        row_map: std::collections::BTreeMap<String, PlainRow>,
        optional: Option<PlainRow>,
        plain: Vec<PlainRow>,
        mode: String,
        finished: Vec<String>,
    }

    impl Default for SequentialDomain {
        fn default() -> Self {
            serde_json::from_value(json!({
                "rows":[{"id":1,"title":"one","owner":"secret"},{"id":2,"title":"two"}],
                "plain":[{"id":1,"title":"one"},{"id":2,"title":"two"}],
                "row_map":{"slot":{"id":1,"title":"one"}},
                "mode":"",
                "finished":[]
            }))
            .unwrap()
        }
    }

    impl oxwire::Hooks for SequentialDomain {
        fn updating(&mut self, path: &Path<'_>, _: &Value, _: &mut Cx) -> oxwire::Result<()> {
            match path.segments() {
                ["rows"] => {
                    self.rows.remove(0);
                }
                ["row_map", "slot", "title"] => {
                    self.row_map.insert(
                        "slot".into(),
                        PlainRow {
                            id: 9,
                            title: "swapped".into(),
                        },
                    );
                }
                ["mode"] if self.mode == "duplicate" => self.rows[1].id = self.rows[0].id,
                ["mode"] if self.mode == "move" => self.rows.reverse(),
                _ => {}
            }
            Ok(())
        }

        fn updated(&mut self, path: &Path<'_>, _: &mut Cx) -> oxwire::Result<()> {
            self.finished.push(path.segments().join("."));
            Ok(())
        }
    }

    #[test]
    fn sequential_paths_match_livewire_when_hooks_change_rows() {
        oxwire::test::run(async {
            let app = application();
            let oracle = fixture();
            for (case, mode, updates, field) in [
                (
                    "recreate",
                    "",
                    json!({"rows":[{"id":1,"title":"recreated"},{"id":2,"title":"two"}]}),
                    "rows",
                ),
                ("map", "", json!({"row_map.slot.title":"written"}), "row_map"),
                (
                    "duplicate",
                    "duplicate",
                    json!({"mode":"","rows.1.title":"written"}),
                    "rows",
                ),
                (
                    "moved",
                    "move",
                    json!({"mode":"","rows.0.title":"zero","rows.1.title":"one"}),
                    "rows",
                ),
                (
                    "optional",
                    "",
                    json!({"optional":{"id":7,"title":"new"}}),
                    "optional",
                ),
                ("deletion", "", json!({"plain.0":"__rm__"}), "plain"),
            ] {
                let mut mounted = oxwire::test::<SequentialDomain>(&app)
                    .mount(json!({"mode":mode}))
                    .await;
                mounted.set_batch(updates).await.assert_status(200);
                let mut value = mounted.get(field).unwrap();
                if field == "rows" {
                    for row in value.as_array_mut().unwrap() {
                        row.as_object_mut().unwrap().shift_remove("owner");
                    }
                }
                if case == "recreate" {
                    assert!(mounted.instance().rows[0].owner.is_empty());
                }
                // Native PHP retains sparse indices after array unset. Vec is the
                // declared dense Rust counterpart; compare the surviving values.
                let expected = &oracle["sequential"][case];
                let native = if case == "deletion" {
                    Value::Array(expected[0].as_object().unwrap().values().cloned().collect())
                } else {
                    expected[0].clone()
                };
                assert_eq!(value, native, "{case}");
                assert_eq!(mounted.get("finished"), Some(expected[1].clone()), "{case}");
            }
        })
    }

    #[derive(Serialize, Deserialize, Wire, Default)]
    #[wire(key = "id")]
    struct DefaultedRow {
        #[serde(default)]
        id: u32,
        title: String,
    }

    #[derive(Serialize, Deserialize, Wire, Default)]
    struct RowWrapper {
        nested: DefaultedRow,
    }

    #[derive(Serialize, Deserialize, Wire, Default)]
    struct OptionalRowWrapper {
        nested: Option<DefaultedRow>,
    }

    #[oxwire::component(template = "<div>round six</div>")]
    #[derive(Serialize, Deserialize)]
    struct RoundSix {
        wrapper: RowWrapper,
        count: i32,
        weight: f64,
        optional_count: Option<i32>,
        optional_weight: Option<f64>,
        numbers: Vec<i32>,
        optional_wrapper: OptionalRowWrapper,
        rows: Vec<ReplacementRow>,
        entries: Option<RowWrapper>,
        #[locked]
        order: indexmap::IndexMap<String, u32>,
        argument: Value,
        finished: Vec<String>,
    }

    impl Default for RoundSix {
        fn default() -> Self {
            serde_json::from_value(json!({
                "wrapper":{"nested":{"id":12,"title":"before"}},
                "count":0,
                "weight":0.0,
                "optional_count":0,
                "optional_weight":0.0,
                "numbers":[0],
                "optional_wrapper":{"nested":null},
                "rows":[{"id":1,"title":"one","owner":"first"},{"id":2,"title":"two"}],
                "entries":{"nested":{"id":12,"title":"before"}},
                "order":{"first":1,"second":2},
                "argument":null,
                "finished":[]
            }))
            .unwrap()
        }
    }

    static CLOSED_TARGET_HOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    static REORDER_HOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    impl oxwire::Hooks for RoundSix {
        fn updating(&mut self, path: &Path<'_>, value: &Value, _: &mut Cx) -> oxwire::Result<()> {
            self.argument = value.clone();
            match path.segments() {
                ["rows"] => {
                    if value.as_array().is_some_and(|rows| {
                        rows.iter()
                            .all(|row| row.as_object().is_some_and(|fields| fields.len() == 1))
                    }) {
                        REORDER_HOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    self.rows.push(ReplacementRow {
                        id: 3,
                        owner: "owned by hook".into(),
                        title: "added by hook".into(),
                    });
                }
                ["entries", "nested", "title"] => {
                    CLOSED_TARGET_HOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    self.entries = None;
                }
                _ => {}
            }
            Ok(())
        }

        fn updated(&mut self, path: &Path<'_>, _: &mut Cx) -> oxwire::Result<()> {
            self.finished.push(path.segments().join("."));
            Ok(())
        }
    }

    #[test]
    fn whole_parent_preserves_defaulted_nested_identity() {
        oxwire::test::run(async {
            let app = application();
            let mut mounted = oxwire::test::<RoundSix>(&app).mount(()).await;
            mounted
                .set("wrapper", json!({"nested":{"id":12,"title":"after"}}))
                .await
                .assert_status(200);
            assert_eq!(mounted.instance().wrapper.nested.id, 12);
            assert_eq!(mounted.instance().wrapper.nested.title, "after");
            assert_eq!(mounted.get("argument"), Some(json!({"nested":{"title":"after"}})));
            mounted
                .set("wrapper", json!({"nested":{"id":9,"title":"different"}}))
                .await
                .assert_status(419);
        })
    }

    #[test]
    fn numeric_hook_argument_uses_native_hydration_not_weak_assignment() {
        oxwire::test::run(async {
            let app = application();
            let oracle = fixture();
            for (case, path, input, kind) in [
                ("integer", "count", "42", "int"),
                ("fraction", "count", "4.5", "string"),
                ("roundedInteger", "count", "1.00000000000000001", "int"),
                ("exponentInteger", "count", " \t+.5e1\r", "int"),
                ("underflowInteger", "count", "-1e-9999", "int"),
                ("clearInteger", "optional_count", "", "null"),
                ("floatText", "weight", " \t-1.25e1\r", "float"),
                ("negativeZeroFloat", "weight", "-0", "float"),
                ("underflowFloat", "weight", "-1e-9999", "float"),
                ("clearFloat", "optional_weight", "", "null"),
            ] {
                let native = &oracle["updateArguments"][case];
                assert_eq!(native["trace"][1][2], kind);
                let mut mounted = oxwire::test::<RoundSix>(&app).mount(()).await;
                mounted.set(path, input).await.assert_status(200);
                assert_eq!(
                    mounted.get("argument").as_ref(),
                    Some(&native["trace"][1][3]),
                    "{case}"
                );
                assert_eq!(mounted.get(path).as_ref(), Some(&native["value"]), "{case}");
            }
        })
    }

    #[test]
    fn native_numeric_cast_edges_outside_rust_admission() {
        use oxwire_core::__private::{Leaf, Shape};

        let native = fixture();
        for (case, leaf, input, kind) in [
            ("overflowIntegerText", Leaf::Signed, "9223372036854775808", "int"),
            ("numericPrefixInteger", Leaf::Signed, "42x", "string"),
            ("numericPrefixFloat", Leaf::Float, "42x", "string"),
            ("namedFloat", Leaf::Float, "INF", "string"),
        ] {
            let trace = &native["updateArguments"][case]["trace"][1];
            assert_eq!(trace[2], kind);
            assert_eq!(Shape::Leaf(leaf).hook_argument(json!(input)), trace[3], "{case}");
        }
    }

    #[test]
    fn approved_id_only_reorder_replaces_membership_after_its_own_hook() {
        oxwire::test::run(async {
            let app = application();
            let oracle = fixture();
            let native = &oracle["updateArguments"]["reorderWithHookAppend"];
            let hooks = REORDER_HOOKS.load(std::sync::atomic::Ordering::SeqCst);
            let mut mounted = oxwire::test::<RoundSix>(&app).mount(()).await;
            mounted
                .set("rows", json!([{"id":2},{"id":1}]))
                .await
                .assert_status(200);
            assert_eq!(mounted.get("argument").as_ref(), Some(&native["trace"][1][3]));
            assert_eq!(
                json!(
                    mounted
                        .instance()
                        .rows
                        .iter()
                        .map(|row| json!({"id":row.id}))
                        .collect::<Vec<_>>()
                ),
                native["value"]
            );
            assert_eq!(mounted.instance().rows[1].owner, "first");
            assert_eq!(mounted.get("finished"), Some(json!([native["trace"][2][1]])));

            // No post-hook exception can approve a missing pre-hook member.
            mounted.set("rows", json!([{"id":2}])).await.assert_status(419);
            assert_eq!(REORDER_HOOKS.load(std::sync::atomic::Ordering::SeqCst), hooks + 1);
        })
    }

    #[test]
    fn setter_can_fail_after_its_own_hook_makes_the_path_unwritable() {
        oxwire::test::run(async {
            let app = application();
            let oracle = fixture();
            let native = &oracle["updateArguments"]["unwritableAfterHook"];
            assert_eq!(native["error"], "Exception");
            assert_eq!(native["trace"].as_array().unwrap().len(), 2);
            let mut mounted = oxwire::test::<RoundSix>(&app).mount(()).await;
            let before = CLOSED_TARGET_HOOKS.load(std::sync::atomic::Ordering::SeqCst);
            mounted
                .set("entries.nested.title", "written")
                .await
                .assert_status(419);
            assert_eq!(
                CLOSED_TARGET_HOOKS.load(std::sync::atomic::Ordering::SeqCst),
                before + 1
            );
            assert_eq!(mounted.get("finished"), Some(json!([])));
        })
    }

    #[test]
    fn locked_index_map_requires_the_same_key_order() {
        oxwire::test::run(async {
            let app = application();
            let mut mounted = oxwire::test::<RoundSix>(&app).mount(()).await;
            mounted
                .set("order", json!({"first":1,"second":2}))
                .await
                .assert_status(200);
            assert_eq!(mounted.get("argument"), Some(Value::Null));
            mounted
                .set("order", json!({"second":2,"first":1}))
                .await
                .assert_status(419);
            assert_eq!(
                mounted
                    .instance()
                    .order
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                ["first", "second"]
            );
        })
    }

    #[test]
    fn whole_parent_creates_nested_optional_row_with_approved_selector() {
        oxwire::test::run(async {
            let app = application();
            let oracle = fixture();
            let native = &oracle["updateArguments"]["nestedOptionalCreation"];
            let mut mounted = oxwire::test::<RoundSix>(&app).mount(()).await;
            mounted
                .set("optional_wrapper", json!({"nested":{"id":7,"title":"new"}}))
                .await
                .assert_status(200);
            assert_eq!(mounted.get("optional_wrapper").as_ref(), Some(&native["value"]));
            assert_eq!(mounted.get("argument").as_ref(), Some(&native["trace"][1][3]));
            assert_eq!(mounted.get("finished"), Some(json!(["optional_wrapper"])));
        })
    }

    #[test]
    fn mixed_reorder_passes_selectors_and_writable_fields_to_hook() {
        oxwire::test::run(async {
            let app = application();
            let oracle = fixture();
            let native = &oracle["updateArguments"]["mixedReorder"];
            let mut mounted = oxwire::test::<RoundSix>(&app).mount(()).await;
            mounted
                .set(
                    "rows",
                    json!([{"id":2,"title":"written"},{"id":1,"owner":"first"}]),
                )
                .await
                .assert_status(200);
            assert_eq!(mounted.get("argument").as_ref(), Some(&native["trace"][1][3]));
            assert_eq!(mounted.instance().rows[0].title, "written");
            assert_eq!(mounted.instance().rows[1].owner, "first");
        })
    }

    #[test]
    fn float_property_and_array_slot_hooks_follow_native_value_types() {
        oxwire::test::run(async {
            let app = application();
            let oracle = fixture();
            let cases = &oracle["updateArguments"];
            let mut mounted = oxwire::test::<RoundSix>(&app).mount(()).await;
            mounted.set("weight", 42).await.assert_status(200);
            let argument = mounted.get("argument").unwrap();
            assert_eq!(cases["floatProperty"]["trace"][1][2], "float");
            assert!(argument.is_f64());
            assert_eq!(argument, cases["floatProperty"]["trace"][1][3]);
            assert_eq!(mounted.instance().weight, 42.0);

            mounted.set("numbers.0", "42").await.assert_status(200);
            assert_eq!(cases["arrayElement"]["trace"][1][2], "string");
            assert_eq!(
                mounted.get("argument").as_ref(),
                Some(&cases["arrayElement"]["trace"][1][3])
            );
            // Rust still applies its declared Vec element type at assignment.
            assert_eq!(mounted.instance().numbers, [42]);
            assert_eq!(cases["arrayElement"]["value"], json!(["42"]));
        })
    }

    #[derive(Serialize, Deserialize, Wire, Default)]
    struct NumericRow {
        count: i32,
    }

    #[oxwire::form]
    #[derive(Serialize, Deserialize, Default)]
    struct NumericForm {
        count: i32,
    }

    #[derive(Serialize, Deserialize, Wire, Clone)]
    struct NumericWireableData {
        count: i32,
        untyped: Value,
        numbers: Vec<i32>,
    }

    struct NumericWireable(NumericWireableData);

    impl Synth for NumericWireable {
        type Repr = NumericWireableData;
        const PHP_CLASS: Option<&'static str> = Some("ProbeNumericWireable");

        fn to_wire(&self) -> std::result::Result<Self::Repr, PathError> {
            Ok(self.0.clone())
        }

        fn from_wire(value: Self::Repr) -> std::result::Result<Self, PathError> {
            Ok(Self(value))
        }
    }

    #[derive(oxwire::BackedEnum)]
    enum ProbeHookPriority {
        #[wire(value = 1)]
        Low,
        #[wire(value = 2)]
        High,
    }

    #[derive(oxwire::BackedEnum)]
    enum ProbeHookLabel {
        #[wire(value = "0")]
        Zero,
        #[wire(value = "1")]
        One,
        #[wire(value = "1.5")]
        Fraction,
        #[wire(value = "1.2345678901235E+20")]
        Large,
    }

    #[oxwire::component(template = "<div>numeric parents</div>")]
    #[derive(Serialize, Deserialize)]
    struct NumericParents {
        wrapper: NumericRow,
        rows: Vec<NumericRow>,
        form: Option<NumericForm>,
        typed: SynthValue<NumericWireable>,
        priorities: Vec<Option<ProbeHookPriority>>,
        labels: Vec<ProbeHookLabel>,
        #[wire(as_string)]
        wide: u64,
        priority: Option<ProbeHookPriority>,
        clear_priority: bool,
        argument: Value,
        finished: Vec<Value>,
    }

    impl Default for NumericParents {
        fn default() -> Self {
            Self {
                wrapper: NumericRow::default(),
                rows: vec![NumericRow::default()],
                form: Some(NumericForm::default()),
                typed: SynthValue::new(NumericWireable(NumericWireableData {
                    count: 0,
                    untyped: json!(0),
                    numbers: vec![0],
                })),
                priorities: vec![Some(ProbeHookPriority::Low), None],
                labels: vec![ProbeHookLabel::Zero],
                wide: 0,
                priority: None,
                clear_priority: false,
                argument: Value::Null,
                finished: vec![],
            }
        }
    }

    impl oxwire::Hooks for NumericParents {
        fn updating(&mut self, path: &Path<'_>, value: &Value, cx: &mut Cx) -> oxwire::Result<()> {
            assert!(cx.updated_value().is_none());
            if path.segments() == ["clear_priority"] {
                self.priorities[0] = None;
            }
            self.argument = value.clone();
            Ok(())
        }

        fn updated(&mut self, path: &Path<'_>, cx: &mut Cx) -> oxwire::Result<()> {
            self.finished
                .push(json!([path.segments().join("."), cx.updated_value().unwrap()]));
            Ok(())
        }

        fn rendering(&mut self, cx: &mut Cx) {
            assert!(cx.updated_value().is_none());
        }
    }

    #[test]
    fn nested_fields_use_the_native_parent_type_and_keep_the_deferred_argument() {
        oxwire::test::run(async {
            let app = application();
            let oracle = fixture();
            for (case, path, kind, assigned) in [
                ("arrayField", "wrapper.count", "string", json!(42)),
                ("arrayRowField", "rows.0.count", "string", json!(42)),
                ("formField", "form.count", "int", json!(42)),
                ("wireableField", "typed.count", "int", json!(42)),
                ("wireableUntypedField", "typed.untyped", "string", json!("42")),
                ("wireableArraySlot", "typed.numbers.0", "string", json!(42)),
            ] {
                let native = &oracle["updateArguments"][case];
                assert_eq!(native["trace"][1][1], path);
                assert_eq!(native["trace"][1][2], kind);
                let mut mounted = oxwire::test::<NumericParents>(&app).mount(()).await;
                mounted.set(path, "42").await.assert_status(200);
                assert_eq!(mounted.get("argument").as_ref(), Some(&native["trace"][1][3]));
                assert_eq!(
                    mounted.get("finished"),
                    Some(json!([[path, native["trace"][2][3]]]))
                );
                assert_eq!(mounted.get(path), Some(assigned));
            }
        })
    }

    #[test]
    fn enum_hook_arguments_use_authenticated_metadata_before_the_live_parent() {
        oxwire::test::run(async {
            let app = application();
            let oracle = fixture();
            for (case, path, value, assigned) in [
                ("existingEnumSlot", "priorities.0", json!("2"), json!(2)),
                ("clearEnumSlot", "priorities.0", json!(""), Value::Null),
                ("nullEnumSlot", "priorities.1", json!("2"), json!(2)),
                ("enumArray", "priorities", json!(["2", "1"]), json!([2, 1])),
                ("declaredEnum", "priority", json!("2"), json!(2)),
                ("stringEnumFloat", "labels.0", json!(1.5), json!("1")),
                ("stringEnumFalse", "labels.0", json!(false), json!("0")),
                ("stringEnumText", "labels.0", json!("1.5"), json!("1.5")),
                (
                    "stringEnumLargeFloat",
                    "labels.0",
                    json!(1.234567890123456e20),
                    json!("1.2345678901235E+20"),
                ),
            ] {
                let native = &oracle["updateArguments"][case];
                let mut mounted = oxwire::test::<NumericParents>(&app).mount(()).await;
                mounted.set(path, value).await.assert_status(200);
                assert_eq!(
                    mounted.get("argument").as_ref(),
                    Some(&native["trace"][1][3]),
                    "{case}"
                );
                assert_eq!(
                    mounted.get("finished"),
                    Some(json!([[path, native["trace"][2][3]]])),
                    "{case}",
                );
                assert_eq!(mounted.get(path), Some(assigned), "{case}");
            }

            // The first hook removes the live enum, but not its signed metadata.
            let native = &oracle["updateArguments"]["enumFromSnapshot"]["trace"];
            let mut mounted = oxwire::test::<NumericParents>(&app).mount(()).await;
            mounted
                .set_batch(json!({"clear_priority": true, "priorities.0": "2"}))
                .await
                .assert_status(200);
            assert_eq!(mounted.get("argument").as_ref(), Some(&native[2][3]));
            assert_eq!(
                mounted.get("finished"),
                Some(json!([
                    ["clear_priority", native[3][3]],
                    ["priorities.0", native[4][3]]
                ]))
            );
        })
    }

    #[derive(Default, Serialize, Deserialize, Wire)]
    struct IntegerRow {
        plain: u64,
        #[wire(as_string)]
        text: u64,
    }

    #[oxwire::component(template = "<div>integer fields</div>")]
    #[derive(Default, Serialize, Deserialize)]
    struct IntegerFields {
        count: u64,
        signed: i64,
        row: IntegerRow,
        rows: Vec<IntegerRow>,
        optional: Option<IntegerRow>,
        mapped: std::collections::BTreeMap<String, u64>,
        ordered: PhpArray<u64>,
        priority: Option<ProbeHookPriority>,
        form: Option<NumericForm>,
        #[wire(leaf)]
        opaque: u64,
        #[wire(leaf)]
        opaque_rows: Vec<std::collections::BTreeMap<String, u64>>,
        #[wire(leaf)]
        opaque_keys: Vec<std::collections::BTreeMap<u64, bool>>,
        #[wire(leaf)]
        opaque_strings: std::collections::BTreeMap<String, String>,
    }

    static INTEGER_HOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    impl oxwire::Hooks for IntegerFields {
        fn boot(&mut self, _: &mut Cx) -> oxwire::Result<()> {
            INTEGER_HOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }

        fn updating(&mut self, _: &Path<'_>, _: &Value, _: &mut Cx) -> oxwire::Result<()> {
            INTEGER_HOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }

        fn updated(&mut self, _: &Path<'_>, _: &mut Cx) -> oxwire::Result<()> {
            INTEGER_HOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn plain_integer_range_is_checked_before_guards_and_component_hooks() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

        oxwire::test::run(async {
            let guards = std::sync::Arc::new(AtomicUsize::new(0));
            let requests = std::sync::Arc::new(AtomicUsize::new(0));
            let app = application_with(
                OxwireServiceProvider::default()
                    .default_guard({
                        let guards = guards.clone();
                        move |_| {
                            guards.fetch_add(1, SeqCst);
                            Box::pin(async { Ok(()) })
                        }
                    })
                    .on_request({
                        let requests = requests.clone();
                        move |_, input| {
                            requests.fetch_add(1, SeqCst);
                            for component in &mut input.components {
                                if let Some(value) = component.updates.get_mut("count")
                                    && value.as_str() == Some("rewrite")
                                {
                                    *value = json!("-9223372036854775809");
                                }
                            }
                            Ok(())
                        }
                    }),
                "true",
            );
            let oracle = fixture();
            let wide = u64::MAX.to_string();
            for (case, input) in [
                ("wideUnsignedIntegerText", json!(wide)),
                ("wideUnsignedIntegerExponent", json!("18446744073709551615e0")),
            ] {
                let native = &oracle["updateArguments"][case];
                assert_eq!(native["status"], 419);
                assert_eq!(native["trace"][1][3], input);
                assert_eq!(native["trace"].as_array().unwrap().len(), 2);

                let mut mounted = oxwire::test::<IntegerFields>(&app).mount(()).await;
                let hooks = INTEGER_HOOKS.load(SeqCst);
                mounted.set("count", input).await.assert_status(419);
                assert_eq!(INTEGER_HOOKS.load(SeqCst), hooks);
            }

            let mut mounted = oxwire::test::<IntegerFields>(&app).mount(()).await;
            let hooks = INTEGER_HOOKS.load(SeqCst);
            let guards_before = guards.load(SeqCst);
            let requests_before = requests.load(SeqCst);
            let mut attempts = 0;
            for out_of_range in [
                json!(wide),
                json!(u64::MAX),
                json!(" -9223372036854775809 "),
                json!(-9223372036854775809_i128),
                json!(9223372036854775808.0),
            ] {
                for (path, value) in [
                    ("count", out_of_range.clone()),
                    ("signed", out_of_range.clone()),
                    ("priority", out_of_range.clone()),
                    ("form", json!({"count": out_of_range})),
                    ("form.count", out_of_range.clone()),
                    ("opaque", out_of_range.clone()),
                    ("opaque_rows", json!([{"value": out_of_range}])),
                    ("row.plain", out_of_range.clone()),
                    ("row", json!({"plain": out_of_range, "text": "0"})),
                    ("rows.0.plain", out_of_range.clone()),
                    ("rows", json!([{"plain": out_of_range, "text": "0"}])),
                    ("optional", json!({"plain": out_of_range, "text": "0"})),
                    ("mapped.entry", out_of_range.clone()),
                    ("mapped", json!({"entry": out_of_range})),
                    ("ordered", json!([out_of_range])),
                    ("ordered.entry", out_of_range.clone()),
                ] {
                    mounted.set(path, value).await.assert_status(419);
                    attempts += 1;
                }
            }
            for key in ["9223372036854775808", &wide] {
                mounted
                    .set(&format!("rows.{key}.text"), "42")
                    .await
                    .assert_status(419);
                attempts += 1;
            }
            // JSON object keys are always strings on the wire, even when
            // serde decodes them as Rust integers.
            for key in ["9223372036854775808", &wide, "-9223372036854775809"] {
                mounted
                    .set("opaque_keys", json!([{(key): true}]))
                    .await
                    .assert_status(419);
                attempts += 1;
            }
            mounted.set("count", "rewrite").await.assert_status(419);
            assert_eq!(requests.load(SeqCst) - requests_before, attempts + 1);
            assert_eq!(guards.load(SeqCst), guards_before);
            assert_eq!(INTEGER_HOOKS.load(SeqCst), hooks);
            mounted
                .set(&format!("mapped.{wide}"), 42)
                .await
                .assert_status(200);
            assert_eq!(mounted.instance().mapped.get(&wide), Some(&42));
            mounted
                .set(&format!("ordered.{wide}"), 42)
                .await
                .assert_status(200);
            assert_eq!(mounted.instance().ordered.get(wide.as_str()), Some(&42));
            mounted
                .set("opaque_keys", json!([{"7": true}]))
                .await
                .assert_status(200);
            assert_eq!(mounted.instance().opaque_keys[0].get(&7), Some(&true));
            mounted
                .set("opaque_strings", json!({(&wide): &wide}))
                .await
                .assert_status(200);
            assert_eq!(mounted.instance().opaque_strings.get(&wide), Some(&wide));
            mounted.set("opaque", "not an integer").await.assert_status(419);
            mounted
                .set("row", json!({"plain": "42", "text": wide}))
                .await
                .assert_status(200);
            assert_eq!(mounted.instance().row.plain, 42);
            assert_eq!(mounted.instance().row.text, u64::MAX);
            mounted.assert_snapshot_set_strict("row.text", wide);
            assert!(guards.load(SeqCst) > guards_before);
            assert!(INTEGER_HOOKS.load(SeqCst) > hooks);
        })
    }

    static OPAQUE_EVENTS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

    mod counted_serde {
        use super::OPAQUE_EVENTS;
        use serde::{Deserialize, Deserializer, Serialize, Serializer};

        pub(super) fn serialize<S: Serializer>(value: &bool, serializer: S) -> Result<S::Ok, S::Error> {
            OPAQUE_EVENTS.lock().unwrap().push("serialize");
            value.serialize(serializer)
        }

        pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
            OPAQUE_EVENTS.lock().unwrap().push("deserialize");
            bool::deserialize(deserializer)
        }
    }

    #[derive(Default, Serialize, Deserialize)]
    struct AppOpaque {
        #[serde(with = "counted_serde")]
        flag: bool,
        keys: std::collections::BTreeMap<u64, bool>,
    }

    #[oxwire::component(template = "<div>opaque application codec</div>")]
    #[derive(Default, Serialize, Deserialize)]
    struct OpaqueCodecProbe {
        #[wire(leaf)]
        value: AppOpaque,
    }

    impl oxwire::Hooks for OpaqueCodecProbe {
        fn boot(&mut self, _: &mut Cx) -> oxwire::Result<()> {
            OPAQUE_EVENTS.lock().unwrap().push("boot");
            Ok(())
        }

        fn updating(&mut self, _: &Path<'_>, _: &Value, _: &mut Cx) -> oxwire::Result<()> {
            OPAQUE_EVENTS.lock().unwrap().push("updating");
            Ok(())
        }
    }

    #[test]
    fn opaque_integer_checks_do_not_run_application_serde_before_the_guard() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering::SeqCst},
        };

        oxwire::test::run(async {
            let denied = Arc::new(AtomicBool::new(false));
            let app = application_with(
                OxwireServiceProvider::default().default_guard({
                    let denied = denied.clone();
                    move |_| {
                        OPAQUE_EVENTS.lock().unwrap().push("guard");
                        let deny = denied.load(SeqCst);
                        Box::pin(async move { if deny { Err(laravel::abort(403)) } else { Ok(()) } })
                    }
                }),
                "true",
            );
            let mut mounted = oxwire::test::<OpaqueCodecProbe>(&app).mount(()).await;
            OPAQUE_EVENTS.lock().unwrap().clear();

            // The raw number is unambiguously out of range without decoding AppOpaque.
            mounted
                .set("value", json!({"flag": true, "keys": {}, "extra": u64::MAX}))
                .await
                .assert_status(419);
            assert!(OPAQUE_EVENTS.lock().unwrap().is_empty());

            // Object keys are JSON strings. Only the application's codec can
            // distinguish a custom type's numeric keys from ordinary text.
            let write = json!({"flag": true, "keys": {"9223372036854775808": true}});
            denied.store(true, SeqCst);
            mounted.set("value", write.clone()).await.assert_status(403);
            assert_eq!(std::mem::take(&mut *OPAQUE_EVENTS.lock().unwrap()), ["guard"]);

            denied.store(false, SeqCst);
            mounted.set("value", write).await.assert_status(419);
            assert_eq!(
                std::mem::take(&mut *OPAQUE_EVENTS.lock().unwrap()),
                ["guard", "deserialize", "serialize"]
            );
        })
    }

    #[test]
    fn string_encoded_wide_integers_keep_their_full_rust_range() {
        oxwire::test::run(async {
            let native = fixture();
            let native = &native["updateArguments"]["wideUnsignedIntegerText"];
            let wide = u64::MAX.to_string();
            assert_eq!(native["status"], 419);
            assert_eq!(
                native["trace"],
                json!([["boot"], ["updating", "count", "string", wide]])
            );

            let app = application();
            let mut mounted = oxwire::test::<NumericParents>(&app).mount(()).await;
            mounted.set("wide", &wide).await.assert_status(200);
            assert_eq!(mounted.instance().wide, u64::MAX);
            mounted.assert_snapshot_set_strict("wide", wide);
        })
    }

    #[derive(Serialize, Deserialize, Wire)]
    #[wire(key = "id")]
    struct OptionalChildRow {
        id: u32,
        nested: Option<DefaultedRow>,
    }

    #[oxwire::component(template = "<div>reordered rows</div>")]
    #[derive(Serialize, Deserialize)]
    struct OptionalChildReorder {
        rows: Vec<OptionalChildRow>,
        ordered: PhpArray<OptionalChildRow>,
        argument: Value,
    }

    impl Default for OptionalChildReorder {
        fn default() -> Self {
            let rows = json!([{"id":1,"nested":{"id":12,"title":"before"}},{"id":2,"nested":null}]);
            serde_json::from_value(json!({"rows":rows,"ordered":rows,"argument":null})).unwrap()
        }
    }

    impl oxwire::Hooks for OptionalChildReorder {
        fn updating(&mut self, _: &Path<'_>, value: &Value, _: &mut Cx) -> oxwire::Result<()> {
            self.argument = value.clone();
            Ok(())
        }
    }

    #[test]
    fn reordered_rows_project_nested_selectors_against_matched_rows() {
        oxwire::test::run(async {
            let app = application();
            let write = json!([
                {"id":2,"nested":{"id":7,"title":"new"}},
                {"id":1,"nested":{"id":12,"title":"changed"}}
            ]);
            for path in ["rows", "ordered"] {
                let mut mounted = oxwire::test::<OptionalChildReorder>(&app).mount(()).await;
                mounted.set(path, write.clone()).await.assert_status(200);
                assert_eq!(mounted.get(path), Some(write.clone()));
                assert_eq!(
                    mounted.get("argument"),
                    Some(json!([
                        {"id":2,"nested":{"id":7,"title":"new"}},
                        {"id":1,"nested":{"title":"changed"}}
                    ]))
                );
            }
        })
    }

    #[derive(Serialize, Deserialize, Wire)]
    #[wire(key = "id")]
    struct CollectionOwner {
        id: u32,
        children: Vec<ReplacementRow>,
    }

    #[oxwire::component(template = "<div>collection owners</div>")]
    #[derive(Serialize, Deserialize)]
    struct OwnerSwap {
        parents: Vec<CollectionOwner>,
        #[wire(skip)]
        swapped: bool,
    }

    impl Default for OwnerSwap {
        fn default() -> Self {
            serde_json::from_value(json!({"parents":[
                {"id":10,"children":[{"id":1,"owner":"first","title":"one"}]},
                {"id":20,"children":[{"id":2,"owner":"second","title":"two"}]}
            ]}))
            .unwrap()
        }
    }

    static REJECTED_PARENTS: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

    impl Drop for OwnerSwap {
        fn drop(&mut self) {
            if self.swapped {
                // Capture live state after rejection, not the last good
                // client snapshot retained by the test adapter.
                *REJECTED_PARENTS.lock().unwrap() = Some(json!(self.parents));
            }
        }
    }

    impl oxwire::Hooks for OwnerSwap {
        fn updating(&mut self, path: &Path<'_>, _: &Value, _: &mut Cx) -> oxwire::Result<()> {
            assert_eq!(path.segments(), ["parents", "0", "children"]);
            self.parents.swap(0, 1);
            self.swapped = true;
            Ok(())
        }

        fn updated(&mut self, _: &Path<'_>, _: &mut Cx) -> oxwire::Result<()> {
            panic!("a rejected replacement must not reach updated");
        }
    }

    #[test]
    fn collection_approval_cannot_move_to_a_different_keyed_owner() {
        oxwire::test::run(async {
            let app = application();
            let oracle = fixture();
            let native = &oracle["updateArguments"]["ownerSwap"];
            assert_eq!(native["value"][0]["id"], 20);
            assert_eq!(
                native["value"][0]["children"],
                json!([{"id":1,"title":"written"}])
            );
            assert_eq!(native["trace"][2][1], "parents.0.children");
            let mut mounted = oxwire::test::<OwnerSwap>(&app).mount(()).await;
            mounted
                .set("parents.0.children", json!([{"id":1,"title":"written"}]))
                .await
                .assert_status(419);
            assert_eq!(
                REJECTED_PARENTS.lock().unwrap().take(),
                Some(json!([
                    {"id":20,"children":[{"id":2,"owner":"second","title":"two"}]},
                    {"id":10,"children":[{"id":1,"owner":"first","title":"one"}]}
                ]))
            );
        })
    }

    #[derive(Serialize, Deserialize, Wire)]
    #[wire(key = "id")]
    struct Grandparent {
        id: u32,
        parents: Vec<CollectionOwner>,
    }

    #[derive(Serialize, Deserialize, Wire)]
    struct UnkeyedOwner {
        children: Vec<ReplacementRow>,
    }

    #[oxwire::component(template = "<div>owner changes</div>")]
    #[derive(Serialize, Deserialize)]
    struct OwnerChanges {
        parents: Vec<CollectionOwner>,
        grandparents: Vec<Grandparent>,
        unkeyed: Vec<UnkeyedOwner>,
        finished: Vec<String>,
    }

    impl Default for OwnerChanges {
        fn default() -> Self {
            let first = json!([{"id":1,"owner":"first","title":"one"}]);
            let second = json!([{"id":2,"owner":"second","title":"two"}]);
            serde_json::from_value(json!({
                "parents":[{"id":10,"children":first},{"id":20,"children":second}],
                "grandparents":[
                    {"id":100,"parents":[{"id":10,"children":first}]},
                    {"id":200,"parents":[{"id":10,"children":second}]}
                ],
                "unkeyed":[{"children":first}],
                "finished":[]
            }))
            .unwrap()
        }
    }

    static OWNER_CHANGE_HOOKS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    impl oxwire::Hooks for OwnerChanges {
        fn updating(&mut self, path: &Path<'_>, _: &Value, _: &mut Cx) -> oxwire::Result<()> {
            let appended = ReplacementRow {
                id: 3,
                owner: "hook".into(),
                title: "added".into(),
            };
            match path.segments() {
                ["parents", "0", "children"] => self.parents[0].children.push(appended),
                ["parents", "1", "children"] => self.parents.push(CollectionOwner {
                    id: self.parents[1].id,
                    children: vec![appended],
                }),
                ["grandparents", "0", "parents", "0", "children"] => self.grandparents.swap(0, 1),
                ["unkeyed", "0", "children"] => self.unkeyed[0].children.push(appended),
                _ => panic!("unexpected write"),
            }
            OWNER_CHANGE_HOOKS.lock().unwrap().push(path.segments().join("."));
            Ok(())
        }

        fn updated(&mut self, path: &Path<'_>, _: &mut Cx) -> oxwire::Result<()> {
            assert_eq!(path.segments(), ["parents", "0", "children"]);
            self.finished.push(path.segments().join("."));
            Ok(())
        }
    }

    #[test]
    fn guarded_collection_replay_requires_unchanged_unique_keyed_ancestors() {
        oxwire::test::run(async {
            let app = application();
            let stable = "parents.0.children";
            let mut mounted = oxwire::test::<OwnerChanges>(&app).mount(()).await;
            mounted
                .set(stable, json!([{"id":1,"title":"written"}]))
                .await
                .assert_status(200);
            assert_eq!(
                mounted.get(stable),
                Some(json!([{"id":1,"title":"written","owner":"first"}]))
            );
            assert_eq!(mounted.get("finished"), Some(json!([stable])));

            let denied = [
                ("grandparents.0.parents.0.children", 1),
                ("unkeyed.0.children", 1),
                ("parents.1.children", 2),
            ];
            for (path, id) in denied {
                let mut mounted = oxwire::test::<OwnerChanges>(&app).mount(()).await;
                mounted
                    .set(path, json!([{"id":id,"title":"written"}]))
                    .await
                    .assert_status(419);
            }
            assert_eq!(
                std::mem::take(&mut *OWNER_CHANGE_HOOKS.lock().unwrap()),
                [stable, denied[0].0, denied[1].0, denied[2].0],
            );
        })
    }

    #[derive(Serialize, Deserialize, Wire)]
    #[wire(key = "id")]
    struct LongRow {
        id: String,
        #[locked]
        weight: u32,
        fields: PhpArray<u32>,
    }

    #[oxwire::component(template = "<div>long row</div>")]
    #[derive(Serialize, Deserialize)]
    struct LongRowBatch {
        rows: Vec<LongRow>,
    }

    impl Default for LongRowBatch {
        fn default() -> Self {
            Self {
                rows: vec![LongRow {
                    id: "x".repeat(16_384),
                    weight: 1,
                    fields: PhpArray::default(),
                }],
            }
        }
    }

    #[test]
    fn repeated_descendants_resolve_the_same_long_key() {
        oxwire::test::run(async {
            let app = application();
            let mut mounted = oxwire::test::<LongRowBatch>(&app).mount(()).await;
            let batch = (0..64_u32)
                .map(|i| (format!("rows.0.fields.field{i}"), json!(i)))
                .collect::<serde_json::Map<_, _>>();
            mounted.set_batch(batch).await.assert_status(200);
            assert_eq!(mounted.get("rows.0.fields.field0"), Some(json!(0)));
            assert_eq!(mounted.get("rows.0.fields.field63"), Some(json!(63)));
            assert_eq!(mounted.instance().rows[0].id.len(), 16_384);
        })
    }

    #[oxwire::component(template = "<div>refreshed form</div>")]
    #[derive(Serialize, Deserialize)]
    struct RefreshedForm {
        form: NestedLock,
        observed: Value,
    }

    impl Default for RefreshedForm {
        fn default() -> Self {
            Self {
                form: NestedLock {
                    weight: 1.0,
                    title: "before".into(),
                },
                observed: Value::Null,
            }
        }
    }

    impl oxwire::Hooks for RefreshedForm {
        fn hydrate(&mut self, _: &mut Cx) -> oxwire::Result<()> {
            self.form.weight = 9.0;
            Ok(())
        }
    }

    #[oxwire::actions]
    impl RefreshedForm {
        pub fn observe(&mut self) {
            self.observed = json!([self.form.weight as u32, self.form.title]);
        }
    }

    #[test]
    fn live_form_edit_does_not_restore_locked_snapshot_state_over_hydrate() {
        oxwire::test::run(async {
            let app = application();
            let mut mounted = oxwire::test::<RefreshedForm>(&app).mount(()).await;
            mounted
                .commit_batch(
                    json!({"form":{"title":"after"}}),
                    json!([{"method":"observe","params":[]}]),
                )
                .await
                .assert_status(200);
            assert_eq!(mounted.get("observed"), Some(json!([9, "after"])));
            assert_eq!(mounted.instance().form.weight, 9.0);
        })
    }

    #[oxwire::component(template = "<div>{{ count }}</div>")]
    #[derive(Serialize, Deserialize, Default)]
    struct RowsProbe {
        single: Option<Model<Post>>,
        rows: Models<Post>,
    }

    #[oxwire::actions]
    impl RowsProbe {
        pub fn mount(&mut self, missing: Option<bool>) {
            if missing == Some(true) {
                self.single = Some(Model::new(Post::new(404, "missing")));
            }
            self.rows = Models::from_rows([
                Post::new(12, "found"),
                Post::new(404, "missing"),
                Post::new(12, "again"),
            ]);
        }

        fn with(&self) -> Result<Value> {
            Ok(json!({"count": self.rows.entries().len()}))
        }
    }

    fn application() -> Application {
        application_with(OxwireServiceProvider::default(), "false")
    }

    fn application_with(provider: OxwireServiceProvider, debug: &str) -> Application {
        Application::configure()
            .replace_env(Env::default())
            .with_env("APP_DEBUG", debug)
            .with_env("APP_URL", "http://app.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(provider);
            })
            .try_create()
            .unwrap()
    }

    #[test]
    fn consolidated_form_runs_hooks_in_livewire_order() {
        oxwire::test::run(async {
            let app = application();
            let mut mounted = oxwire::test::<FormProbe>(&app).mount(()).await;
            mounted
                .set("form", json!({"title": "Updated", "tags": ["go"]}))
                .await
                .assert_status(200);
            assert_eq!(mounted.get("trace"), Some(fixture()["trace"].clone()));
            mounted.assert_see("Updated");
        })
    }

    #[test]
    fn eager_missing_single_is_404_but_collections_drop_the_missing_row() {
        oxwire::test::run(async {
            let app = application();
            assert_eq!(fixture()["missing"]["deferred"], true);
            let mut collection = oxwire::test::<RowsProbe>(&app).mount(()).await;
            collection.refresh().await.assert_status(200).assert_see("2");
            assert_eq!(
                dehydrate(collection.instance()).unwrap()["rows"][1]["keys"],
                json!([12, 12])
            );
            let mut single = oxwire::test::<RowsProbe>(&app)
                .mount(json!({"missing": true}))
                .await;
            single.refresh().await.assert_status(404);
        })
    }
}
