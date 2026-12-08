//! PHP 4.4.11 state feature oracle and in-process Oxwire comparisons.
#![allow(clippy::unwrap_used)]

use oxwire::{PersistedKeys, PhpArray, Properties, SnapshotKeys, Wire};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../conformance/native/persisted-state.json")).unwrap()
}

fn keys() -> PersistedKeys {
    SnapshotKeys::new(b"application storage key", &[])
        .unwrap()
        .persisted()
}

#[test]
fn authenticated_storage_rejects_kind_key_domain_version_and_payload_changes() {
    let signer = keys();
    let value = json!({"status":"published", "nested":[1, null]});
    let sealed = signer.seal("session", "lw1", "ProbeStatus", &value).unwrap();
    assert_eq!(signer.open("session", "lw1", "ProbeStatus", &sealed), Some(value));
    assert!(signer.open("computed", "lw1", "ProbeStatus", &sealed).is_none());
    assert!(signer.open("session", "lw2", "ProbeStatus", &sealed).is_none());
    assert!(signer.open("session", "lw1", "AnotherType", &sealed).is_none());
    let mut stale = sealed.clone();
    stale["v"] = json!(0);
    assert!(signer.open("session", "lw1", "ProbeStatus", &stale).is_none());
    let mut tampered = sealed;
    tampered["payload"] = json!("{\"status\":\"draft\"}");
    assert!(signer.open("session", "lw1", "ProbeStatus", &tampered).is_none());
    assert!(
        signer
            .open("session", "lw1", "ProbeStatus", &json!("published"))
            .is_none()
    );
}

#[derive(Serialize, Deserialize, Wire)]
struct PropertiesProbe {
    keep: String,
    nested: PhpArray<String>,
    account: PhpArray<u64>,
}

impl Default for PropertiesProbe {
    fn default() -> Self {
        let mut nested = PhpArray::default();
        nested.insert("fixed", "original".to_owned());
        let mut account = PhpArray::default();
        account.insert("id", 12);
        Self {
            keep: "base".into(),
            nested,
            account,
        }
    }
}

#[test]
fn helpers_and_session_keys_match_the_php_fixture() {
    let oracle = fixture();
    let expected = &oracle["properties"];
    let mut state = PropertiesProbe::default();
    let key = oxwire::__adapter::session_key(&state, "persisted-probe", "keep", None).unwrap();
    assert_eq!(
        key,
        encoded_key(oracle["sessionKeys"]["default"].as_str().unwrap())
    );
    let key =
        oxwire::__adapter::session_key(&state, "persisted-probe", "keep", Some("sort.{account.id}")).unwrap();
    assert_eq!(
        key,
        encoded_key(oracle["sessionKeys"]["dynamic"].as_str().unwrap())
    );
    state
        .fill([
            ("nested.extra", json!("added")),
            ("keep", json!("new")),
            ("nonPublic", json!("ignore")),
        ])
        .unwrap();
    assert_eq!(Value::Object(state.all().unwrap()), expected["all"]);
    assert_eq!(
        Value::Object(state.only(&["nested.extra", "missing"]).unwrap()),
        expected["only"]
    );
    assert_eq!(
        Value::Object(state.except(&["nested"]).unwrap()),
        expected["except"]
    );
    assert_eq!(state.pull_one("nested.extra").unwrap(), expected["pullOne"]);
    assert_eq!(Value::Object(state.all().unwrap()), expected["afterPull"]);
    state.fill([("nested.fixed", json!("changed"))]).unwrap();
    assert_eq!(
        Value::Object(state.pull(&["nested.fixed"]).unwrap()),
        expected["pull"]
    );
    state.reset_except(&["keep"]).unwrap();
    assert_eq!(Value::Object(state.all().unwrap()), expected["afterResetExcept"]);
    state.reset(&[]).unwrap();
    assert_eq!(Value::Object(state.all().unwrap()), expected["afterReset"]);
}

fn encoded_key(key: &str) -> String {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    format!("_oxwire_session.k{}", URL_SAFE_NO_PAD.encode(key))
}

#[cfg(feature = "testing")]
mod adapter {
    use super::*;
    use std::{
        sync::atomic::{AtomicBool, AtomicU32, Ordering},
        time::Duration,
    };

    use laravel::{Application, config::Env};
    use oxblade_laravel::{BladeEngine, BladeServiceProvider};
    use oxwire::{BackedEnum, Cx, OxwireServiceProvider, QueryBinding, QueryString, Result, test::Testable};

    static COMPUTED: AtomicU32 = AtomicU32::new(0);
    static NULL: AtomicU32 = AtomicU32::new(0);
    static LEGACY: AtomicU32 = AtomicU32::new(0);

    #[oxwire::component(template = "<div>computed probe</div>")]
    #[derive(Serialize, Deserialize, Default)]
    struct Cached {}

    #[oxwire::actions]
    impl Cached {
        #[computed(persist, seconds = 2)]
        fn persisted(&self) -> u32 {
            COMPUTED.fetch_add(1, Ordering::SeqCst) + 1
        }

        #[computed(cache, key = "domain-total", seconds = 2)]
        fn shared(&self) -> u32 {
            COMPUTED.fetch_add(1, Ordering::SeqCst) + 1
        }

        #[computed]
        fn empty(&self) -> Option<u32> {
            NULL.fetch_add(1, Ordering::SeqCst);
            None
        }

        #[computed(legacy)]
        fn get_old_value_property(&self) -> u32 {
            LEGACY.fetch_add(1, Ordering::SeqCst) + 1
        }

        #[computed(cache, key = "domain-rich")]
        fn rich(&self) -> oxwire::Date {
            let when: jiff::ZonedDateTime = "2026-07-12T10:20:30.654321+02:00[Europe/Brussels]"
                .parse()
                .unwrap();
            oxwire::Date::new(when)
        }

        pub async fn read(&mut self, field: String, #[cx] cx: &mut Cx) -> Result<Value> {
            let first = cx.computed(self, &field).await?;
            let second = cx.computed(self, &field).await?;
            Ok(json!([first, second]))
        }

        pub async fn forget(&mut self, field: String, #[cx] cx: &mut Cx) -> Result<Value> {
            cx.forget_computed(&field).await?;
            cx.computed(self, &field).await
        }

        pub async fn legacy_values(&mut self, #[cx] cx: &mut Cx) -> Result<Value> {
            let first = cx.computed(self, "old_value").await?;
            let repeated = cx.computed(self, "oldValue").await?;
            cx.forget_computed("oldValue").await?;
            let forgotten = cx.computed(self, "oldValue").await?;
            Ok(json!([first, repeated, forgotten]))
        }
    }

    fn app() -> Application {
        Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "http://app.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("CACHE_STORE", "memory")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .try_create()
            .unwrap()
    }

    fn returned<T: oxwire::Component>(mounted: &Testable<T>) -> Value {
        let result: Value = serde_json::from_str(mounted.response().body()).unwrap();
        result["components"][0]["effects"]["returns"][0].clone()
    }

    #[test]
    fn computed_scopes_expiration_null_legacy_and_cache_repair_match_native() {
        oxwire::test::run(async {
            let app = app();
            let oracle = fixture();
            let expected = &oracle["computed"];
            let mut first = oxwire::test::<Cached>(&app).mount(()).await;
            let mut second = oxwire::test::<Cached>(&app).mount(()).await;
            first.call("read", ["persisted"]).await.assert_status(200);
            assert_eq!(
                returned(&first),
                json!([expected["persist"], expected["persistRepeat"]])
            );
            first.call("read", ["persisted"]).await.assert_status(200);
            assert_eq!(returned(&first)[0], expected["persistSameId"]);
            second.call("read", ["persisted"]).await.assert_status(200);
            assert_eq!(returned(&second)[0], expected["persistOtherId"]);
            first.call("read", ["shared"]).await.assert_status(200);
            assert_eq!(returned(&first)[0], expected["cache"]);
            second.call("read", ["shared"]).await.assert_status(200);
            assert_eq!(returned(&second)[0], expected["cacheOtherId"]);
            first.call("forget", ["shared"]).await.assert_status(200);
            assert_eq!(returned(&first), expected["cacheForgotten"]);
            app.travel(Duration::from_secs(3));
            second.call("read", ["shared"]).await.assert_status(200);
            assert_eq!(returned(&second)[0], expected["cacheExpired"]);
            first.call("read", ["empty"]).await.assert_status(200);
            assert_eq!(
                NULL.load(Ordering::SeqCst),
                expected["nullCalls"].as_u64().unwrap() as u32
            );
            first.call("legacy_values", ()).await.assert_status(200);
            assert_eq!(
                returned(&first),
                json!([
                    expected["legacy"],
                    expected["legacyRepeat"],
                    expected["legacyForgotten"]
                ])
            );

            app.scope(async || {
                laravel::cache::put("domain-rich", json!("old untyped data"), Duration::from_secs(30)).await
            })
            .await
            .unwrap();
            first.call("read", ["rich"]).await.assert_status(200);
            let date = returned(&first)[0].clone();
            assert_eq!(date, "2026-07-12T10:20:30.654321+02:00[Europe/Brussels]");
            second.call("read", ["rich"]).await.assert_status(200);
            assert_eq!(returned(&second)[0], date);
        })
    }

    #[oxwire::component(template = "<div>{{ value }}</div>")]
    #[derive(Default, Serialize, Deserialize)]
    struct SessionFirst {
        #[session(key = "oracle-first")]
        #[url(as = "q")]
        value: String,
    }

    #[oxwire::actions]
    impl SessionFirst {}

    #[oxwire::component(template = "<div>{{ value }}</div>")]
    #[derive(Default, Serialize, Deserialize)]
    struct UrlFirst {
        #[url(as = "q")]
        #[session(key = "oracle-second")]
        value: String,
    }

    #[oxwire::actions]
    impl UrlFirst {}

    #[oxwire::component(template = "<div>{{ value }}</div>")]
    #[derive(Default, Serialize, Deserialize)]
    struct LegacyUrl {
        #[session(key = "oracle-third")]
        value: String,
    }

    #[oxwire::actions]
    impl LegacyUrl {}

    impl QueryString for LegacyUrl {
        fn query_features(&self) -> Vec<QueryBinding> {
            vec![QueryBinding::legacy("value")]
        }

        fn query_string(&self) -> Vec<QueryBinding> {
            let mut binding = QueryBinding::legacy("value");
            binding.options.alias = Some("q");
            binding.options.keep = true;
            binding.options.except = json!("all");
            vec![binding]
        }
    }

    fn cookies<T: oxwire::Component>(session: &Testable<T>) -> String {
        session
            .response()
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|header| header.to_str().ok()?.split(';').next())
            .collect::<Vec<_>>()
            .join("; ")
    }

    async fn bound<T: oxwire::Component>(app: &Application, key: &str, oracle: &Value) {
        let mut first = oxwire::test::<T>(app).mount(()).await;
        first.set("value", "session").await.assert_status(200);
        let cookies = cookies(&first);
        assert!(!cookies.is_empty());
        let mut result = oxwire::test::<T>(app)
            .with_headers([("cookie", cookies)])
            .with_query_params(json!({"q": "query"}))
            .mount(())
            .await;
        result.assert_status(200);
        assert_eq!(result.get("value"), Some(oracle["binding"][key]["value"].clone()));
        let html = scraper::Html::parse_fragment(result.response().body());
        let root = html
            .select(&scraper::Selector::parse("[wire\\:effects]").unwrap())
            .next()
            .unwrap();
        let effect: Value = serde_json::from_str(root.attr("wire:effects").unwrap()).unwrap();
        assert_eq!(effect["url"]["value"], oracle["binding"][key]["effect"]);
    }

    #[derive(BackedEnum, Default)]
    enum Sort {
        #[default]
        #[wire(value = "draft")]
        Draft,
        #[wire(value = "published")]
        Published,
    }

    #[oxwire::component(template = "<div>sort</div>")]
    #[derive(Serialize, Deserialize, Default)]
    struct RichSession {
        account: u32,
        #[session(key = "domain-sort.{account}")]
        sort: Sort,
    }

    #[oxwire::actions]
    impl RichSession {}

    #[test]
    fn declaration_order_and_dynamic_session_mounts_match_php() {
        oxwire::test::run(async {
            let app = app();
            let oracle = fixture();
            bound::<SessionFirst>(&app, "oracle-first", &oracle).await;
            bound::<UrlFirst>(&app, "oracle-second", &oracle).await;
            bound::<LegacyUrl>(&app, "oracle-third", &oracle).await;
            let mut one = oxwire::test::<RichSession>(&app)
                .mount(json!({"account":1}))
                .await;
            one.set("sort", "published").await.assert_status(200);
            let cookie = cookies(&one);
            let same = oxwire::test::<RichSession>(&app)
                .with_headers([("cookie", &cookie)])
                .mount(json!({"account":1}))
                .await;
            let other = oxwire::test::<RichSession>(&app)
                .with_headers([("cookie", &cookie)])
                .mount(json!({"account":2}))
                .await;
            assert_eq!(same.get("sort"), Some(json!("published")));
            assert_eq!(other.get("sort"), Some(json!("draft")));
        })
    }

    static OLD_ROW_ALLOWED: AtomicBool = AtomicBool::new(true);
    static MOUNT_APPROVALS: AtomicU32 = AtomicU32::new(0);
    static ROW_LOADS: AtomicU32 = AtomicU32::new(0);
    static MODEL_BOOTS: AtomicU32 = AtomicU32::new(0);

    struct SessionRow(u32);

    impl oxwire::WireModel for SessionRow {
        type Key = u32;

        fn wire_key(&self) -> u32 {
            self.0
        }

        async fn load(key: u32) -> Result<Option<Self>> {
            ROW_LOADS.fetch_add(1, Ordering::SeqCst);
            Ok(Some(Self(key)))
        }
    }

    async fn allow_session_row(cx: &mut oxwire::GuardCx) -> Result<()> {
        match cx.key_of("row")?.as_u64() {
            Some(1) if OLD_ROW_ALLOWED.load(Ordering::SeqCst) => {}
            Some(2) => {}
            _ => return Err(laravel::abort(403)),
        }
        MOUNT_APPROVALS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    #[oxwire::component(guard = allow_session_row, template = "<div>session model</div>")]
    #[derive(Serialize, Deserialize, Default)]
    struct GuardedSession {
        #[session]
        row: Option<oxwire::Model<SessionRow>>,
    }

    impl oxwire::Hooks for GuardedSession {
        fn boot(&mut self, _: &mut Cx) -> Result<()> {
            MODEL_BOOTS.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn session_cannot_restore_a_revoked_row_after_guard_approves_another() {
        oxwire::test::run(async {
            let app = app();
            let mut mounted = oxwire::test::<GuardedSession>(&app)
                .mount(json!({"row": 1}))
                .await;
            mounted.assert_status(200);
            let cookie = cookies(&mounted);
            assert!(!cookie.is_empty());
            OLD_ROW_ALLOWED.store(false, Ordering::SeqCst);
            oxwire::test::<GuardedSession>(&app)
                .with_headers([("cookie", &cookie)])
                .mount(json!({"row": 1}))
                .await
                .assert_status(403);
            oxwire::test::<GuardedSession>(&app)
                .with_headers([("cookie", &cookie)])
                .mount(json!({"row": 2}))
                .await
                .assert_status(403);
            assert_eq!(MOUNT_APPROVALS.load(Ordering::SeqCst), 2);
            assert_eq!(MODEL_BOOTS.load(Ordering::SeqCst), 1);
            assert_eq!(ROW_LOADS.load(Ordering::SeqCst), 0);
        })
    }

    #[oxwire::component(guard = allow_key, template = "<div>session key</div>")]
    #[derive(Serialize, Deserialize, Default)]
    struct GuardedKey {
        #[session]
        row: Option<oxwire::ModelKey<u32>>,
    }

    async fn allow_key(cx: &mut oxwire::GuardCx) -> Result<()> {
        cx.key_of("row").map(|_| ())
    }

    #[test]
    fn persisted_model_key_cannot_replace_the_guard_approved_key() {
        oxwire::test::run(async {
            let app = app();
            let mut first = oxwire::test::<GuardedKey>(&app).mount(json!({"row":1})).await;
            first.assert_status(200);
            let cookie = cookies(&first);
            oxwire::test::<GuardedKey>(&app)
                .with_headers([("cookie", &cookie)])
                .mount(json!({"row":2}))
                .await
                .assert_status(403);
        })
    }

    #[derive(Serialize, Deserialize, Default)]
    struct Opaque(String, u32);

    #[oxwire::component(template = "<div>opaque session</div>")]
    #[derive(Serialize, Deserialize, Default)]
    struct OpaqueSession {
        #[wire(leaf)]
        #[session]
        value: Opaque,
    }

    #[test]
    fn serde_only_opaque_field_can_persist_in_the_session() {
        oxwire::test::run(async {
            let app = app();
            let mut first = oxwire::test::<OpaqueSession>(&app).mount(()).await;
            first.set("value", json!(["saved", 4])).await.assert_status(200);
            let cookie = cookies(&first);
            let second = oxwire::test::<OpaqueSession>(&app)
                .with_headers([("cookie", &cookie)])
                .mount(())
                .await;
            assert_eq!(second.get("value"), Some(json!(["saved", 4])));
        })
    }

    struct ReadableRow(u32);

    impl oxwire::WireModel for ReadableRow {
        type Key = u32;
        fn wire_key(&self) -> u32 {
            self.0
        }
        async fn load(key: u32) -> Result<Option<Self>> {
            Ok(Some(Self(key)))
        }
    }

    #[oxwire::component(guard = allow_key, template = "<div>{{ loaded }}</div>")]
    #[derive(Serialize, Deserialize, Default)]
    struct ReadableSession {
        #[session]
        row: Option<oxwire::Model<ReadableRow>>,
        require_loaded: bool,
        loaded: u32,
    }

    impl oxwire::Hooks for ReadableSession {
        fn boot(&mut self, _: &mut Cx) -> Result<()> {
            if self.require_loaded
                && let Some(row) = &self.row
            {
                self.loaded = row.get()?.0;
            }
            Ok(())
        }
    }

    #[test]
    fn matching_session_model_is_loaded_before_remount_hooks() {
        oxwire::test::run(async {
            let app = app();
            let mut first = oxwire::test::<ReadableSession>(&app)
                .mount(json!({"row":7}))
                .await;
            first.assert_status(200);
            let cookie = cookies(&first);
            let mut second = oxwire::test::<ReadableSession>(&app)
                .with_headers([("cookie", &cookie)])
                .mount(json!({"row":7,"require_loaded":true}))
                .await;
            second.assert_status(200);
            assert_eq!(second.get("loaded"), Some(json!(7)));
        })
    }

    #[oxwire::component(template = "<div>ordered session</div>")]
    #[derive(Serialize, Deserialize)]
    struct OrderedSession {
        #[session]
        values: PhpArray<String>,
    }

    impl Default for OrderedSession {
        fn default() -> Self {
            Self {
                values: serde_json::from_value(json!({"left":"L","right":"R"})).unwrap(),
            }
        }
    }

    #[test]
    fn session_remount_restores_order_only_changes() {
        oxwire::test::run(async {
            let app = app();
            let mut first = oxwire::test::<OrderedSession>(&app).mount(()).await;
            first
                .set("values", json!({"right":"R","left":"L"}))
                .await
                .assert_status(200);
            let cookie = cookies(&first);
            let second = oxwire::test::<OrderedSession>(&app)
                .with_headers([("cookie", &cookie)])
                .mount(())
                .await;
            let ordered = second.get("values").unwrap();
            assert_eq!(
                ordered.as_object().unwrap().keys().collect::<Vec<_>>(),
                ["right", "left"]
            );
        })
    }

    #[oxwire::component(template = "<div>reactive query</div>")]
    #[derive(Serialize, Deserialize, Default)]
    struct OwnedQuery {
        #[reactive]
        value: String,
    }

    #[oxwire::actions]
    impl OwnedQuery {}

    impl QueryString for OwnedQuery {
        fn query_string(&self) -> Vec<QueryBinding> {
            vec![QueryBinding::legacy("value")]
        }
    }

    #[test]
    fn runtime_url_registration_cannot_override_reactive_props() {
        oxwire::test::run(async {
            let app = app();
            let mounted = oxwire::test::<OwnedQuery>(&app)
                .with_query_params(json!({"value":"query"}))
                .mount(json!({"value":"parent"}))
                .await;
            assert_eq!(mounted.get("value"), Some(json!("parent")));
        })
    }

    #[oxwire::component(template = "<div>query</div>")]
    #[derive(Serialize, Deserialize, Default)]
    struct MixedQuery {
        #[url(as = "q")]
        value: PhpArray<String>,
    }

    #[oxwire::actions]
    impl MixedQuery {}

    #[test]
    fn sparse_bracket_keys_merge_without_padding_nulls() {
        oxwire::test::run(async {
            let app = app();
            let mounted = oxwire::test::<MixedQuery>(&app)
                .with_query_params(json!({"q[2]":"rust","q[]":"go","q[tag]":"php"}))
                .mount(())
                .await;
            assert_eq!(
                mounted.get("value"),
                Some(fixture()["query"]["?q[2]=rust&q[]=go&q[tag]=php"].clone())
            );
        })
    }

    #[test]
    fn url_json_duplicate_keys_remain_literal_instead_of_overwriting_state() {
        oxwire::test::run(async {
            let app = app();
            let oracle = fixture();
            let expected = &oracle["query"]["duplicateJson"];
            assert_eq!(expected["value"], json!({"a":"last"}));
            let mut mounted = oxwire::test::<MixedQuery>(&app)
                .with_query_params(json!({"q":expected["input"]}))
                .mount(())
                .await;
            mounted.assert_status(200);
            assert_eq!(mounted.get("value"), Some(json!([])));
        })
    }
}

#[test]
fn reset_preserves_locked_state_and_resets_its_writable_sibling() {
    #[derive(Default, Deserialize, Serialize, Wire)]
    struct Form {
        #[locked]
        owner: String,
        title: String,
    }
    #[derive(Default, Deserialize, Serialize, Wire)]
    struct State {
        form: Form,
    }
    let mut state = State {
        form: Form {
            owner: "owner".into(),
            title: "title".into(),
        },
    };
    state.reset(&[]).unwrap();
    assert_eq!(state.form.owner, "owner");
    assert_eq!(state.form.title, "");
}

#[test]
fn reset_uses_the_keyed_policy_and_rejects_incompatible_membership() {
    #[derive(Deserialize, Serialize, Wire)]
    #[wire(key = "id")]
    struct Row {
        id: u32,
        #[locked]
        owner: String,
        title: String,
    }

    #[derive(Deserialize, Serialize, Wire)]
    struct State {
        rows: Vec<Row>,
    }

    impl Default for State {
        fn default() -> Self {
            Self {
                rows: vec![Row {
                    id: 1,
                    owner: "owner".into(),
                    title: "default".into(),
                }],
            }
        }
    }

    let mut state = State::default();
    state.rows[0].title = "edited".into();
    state.reset(&[]).unwrap();
    assert_eq!(state.rows[0].title, "default");
    assert_eq!(state.rows[0].owner, "owner");
    state.rows[0].id = 2;
    state.rows[0].title = "untouched".into();
    assert_eq!(state.reset(&[]), Err(oxwire::PathError::Protected));
    assert_eq!(state.rows[0].title, "untouched");
}

#[test]
fn reset_reuses_ordered_keyed_policy_for_php_arrays_and_collections() {
    #[derive(Deserialize, Serialize, Wire)]
    #[wire(key = "id")]
    struct Row {
        id: u32,
        #[locked]
        owner: String,
        title: String,
    }

    #[derive(Deserialize, Serialize, Wire)]
    struct State {
        sparse: PhpArray<Row>,
        mixed: oxwire::Collection<Row>,
    }

    impl Default for State {
        fn default() -> Self {
            serde_json::from_value(json!({
                "sparse":{"5":{"id":1,"owner":"owner","title":"default"}},
                "mixed":{"7":{"id":2,"owner":"owner","title":"default"},
                         "named":{"id":3,"owner":"owner","title":"default"}}
            }))
            .unwrap()
        }
    }

    let mut state = State::default();
    state
        .fill([
            ("sparse.5.title", json!("edited")),
            ("mixed.named.title", json!("edited")),
        ])
        .unwrap();
    state.reset(&[]).unwrap();
    let projection = serde_json::to_value(state).unwrap();
    assert_eq!(projection["sparse"]["5"]["title"], "default");
    assert_eq!(projection["mixed"]["named"]["title"], "default");
    assert_eq!(projection["mixed"]["named"]["owner"], "owner");
}

#[cfg(feature = "testing")]
mod raw_url {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use laravel::{Application, config::Env};
    use oxblade_laravel::{BladeEngine, BladeServiceProvider};
    use oxwire::{OxwireServiceProvider, prelude::*};
    use tower::ServiceExt as _;

    #[oxwire::component(template = "<article>query</article>")]
    #[derive(Serialize, Deserialize)]
    struct LiteralQuery {
        #[url(raw, as = "filter.value", history)]
        value: String,
        #[url(raw, as = "filter.value")]
        optional: Option<String>,
        #[url(as = "filter_value")]
        compatible: String,
    }

    impl Default for LiteralQuery {
        fn default() -> Self {
            Self {
                value: "default".into(),
                optional: None,
                compatible: "default".into(),
            }
        }
    }

    #[test]
    fn raw_url_preserves_decoded_text_and_keeps_history_effects() -> Result<()> {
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
                .with_routing(|routes, _| {
                    routes.web(|routes| {
                        routes.get(
                            "/",
                            oxwire::page::<LiteralQuery>()
                                .layout("oxwire-test::lazy-layout")
                                .handler(),
                        );
                    });
                })
                .try_create()
                .unwrap();
            let router = OxwireServiceProvider::router(app).await.unwrap();
            for (query, expected, compatible) in [
                ("", None, "default"),
                ("?filter.value=true", Some("true"), "1"),
                ("?filter.value=false", Some("false"), ""),
                ("?filter.value=null", Some("null"), "null"),
                ("?filter.value=%22approved%22", Some("\"approved\""), "approved"),
                (
                    "?filter.value=first&filter%2Evalue=+%09last%20",
                    Some(" \tlast "),
                    "last",
                ),
                ("?filter.value=", Some(""), ""),
                ("?filter.value", Some(""), ""),
            ] {
                let response = router
                    .clone()
                    .oneshot(
                        Request::get(format!("http://app.test/{query}"))
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), 200);
                let body = to_bytes(response.into_body(), 100_000).await.unwrap();
                let doc = scraper::Html::parse_document(std::str::from_utf8(&body).unwrap());
                let root = doc
                    .select(&scraper::Selector::parse("article").unwrap())
                    .next()
                    .unwrap();
                let data: Value = serde_json::from_str(root.attr("wire:snapshot").unwrap()).unwrap();
                let effects: Value = serde_json::from_str(root.attr("wire:effects").unwrap()).unwrap();
                assert_eq!(
                    data["data"]["value"],
                    json!(expected.unwrap_or("default")),
                    "{query}"
                );
                assert_eq!(data["data"]["optional"], json!(expected), "{query}");
                assert_eq!(data["data"]["compatible"], json!(compatible), "{query}");
                assert_eq!(
                    effects["url"]["value"],
                    json!({
                        "as": "filter.value", "use": "push", "alwaysShow": false, "except": null
                    })
                );
            }
            Ok(())
        })
    }
}
