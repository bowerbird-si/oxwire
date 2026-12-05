#![allow(missing_docs)]

use std::collections::{BTreeMap, HashMap};

use oxwire::{Error, Memo, ModelKey, Path, PathError, SnapshotKeys, UploadHandle, Wire, dehydrate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Deserialize, PartialEq, Serialize, Wire)]
struct Form {
    #[locked]
    #[serde(default)]
    owner: u32,
    city: String,
}

#[derive(Debug, Deserialize, PartialEq, Serialize, Wire)]
#[wire(key = "id")]
struct Row {
    id: u32,
    #[serde(default)]
    #[locked]
    price: u32,
    name: String,
}

#[derive(Debug, Deserialize, PartialEq, Serialize, Wire)]
enum Status {
    Open,
    Closed(String),
}

#[derive(Debug, Default, Deserialize, PartialEq, Serialize, Wire)]
#[serde(rename_all = "camelCase")]
struct State {
    form: Option<Form>,
    rows: Vec<Row>,
    unkeyed: Vec<Form>,
    tags: BTreeMap<String, u32>,
    hash_tags: HashMap<String, u32>,
    forms: BTreeMap<String, Form>,
    numbers: Vec<Option<u32>>,
    optional_float: Option<f64>,
    enabled: bool,
    state_value: Value,
    status: Option<Status>,
    #[wire(as_string)]
    large_number: u128,
    #[wire(as_string)]
    optional_wide: Option<i128>,
    model: Option<ModelKey<u32>>,
    upload: Option<UploadHandle>,
    #[wire(leaf)]
    opaque: (String, Option<i32>),
    #[wire(skip)]
    #[serde(skip)]
    cache: String,
}

fn path(path: &str) -> Path<'_> {
    let Ok(parsed) = Path::parse(path) else {
        panic!("invalid fixture path: {path}");
    };
    parsed
}

#[test]
fn sibling_edit_succeeds_but_parent_cannot_overwrite_locked_state() {
    let mut state = State {
        form: Some(Form {
            owner: 42,
            city: "original".into(),
        }),
        ..State::default()
    };
    state.set(&path("form.city"), json!("new")).unwrap();
    assert!(State::locked(&path("form.owner.fake")));
    assert_eq!(
        state.set(&path("form.owner"), json!("unknown")),
        Err(PathError::Protected)
    );
    assert_eq!(
        state.set(&path("form"), json!({"city": "also-new", "owner": 1})),
        Err(PathError::Protected)
    );
    assert_eq!(state.get(&path("form.city")).unwrap(), "new");
    state
        .set(&path("form"), json!({"city": "merged", "owner": 42}))
        .unwrap();
    state.set(&path("form"), json!({"city": "partial"})).unwrap();
    assert_eq!(state.get(&path("form.owner")).unwrap(), 42);
    assert_eq!(state.get(&path("form.city")).unwrap(), "partial");
    assert_eq!(
        state.set(&path("form"), json!("__rm__")),
        Err(PathError::Protected)
    );
    assert_eq!(state.set(&path("form"), Value::Null), Err(PathError::Protected));
}

#[test]
fn protected_leaf_is_not_deserialized_and_failed_merge_is_atomic() {
    #[derive(Debug, Serialize)]
    struct Guard(u32);
    impl<'de> Deserialize<'de> for Guard {
        fn deserialize<D: serde::Deserializer<'de>>(_: D) -> Result<Self, D::Error> {
            panic!("protected field must not deserialize on an update")
        }
    }
    #[derive(Debug, Serialize, Deserialize, Wire)]
    struct Guarded {
        #[wire(leaf)]
        #[locked]
        guard: Guard,
        left: String,
        right: i32,
    }
    #[derive(Debug, Serialize, Deserialize, Wire)]
    struct Holder {
        guarded: Guarded,
    }
    let mut state = Holder {
        guarded: Guarded {
            guard: Guard(7),
            left: "old".into(),
            right: 3,
        },
    };
    assert_eq!(
        state.set(&path("guarded.guard"), json!(0)),
        Err(PathError::Protected)
    );
    assert_eq!(
        state.set(&path("guarded"), json!({"guard":0,"left":"next"})),
        Err(PathError::Protected)
    );
    assert_eq!(
        state.set(&path("guarded"), json!({"guard":7,"left":"next","right":"bad"})),
        Err(PathError::Value)
    );
    assert_eq!(state.guarded.left, "old");
    state
        .set(&path("guarded"), json!({"guard":7,"left":"next"}))
        .unwrap();
    assert_eq!(state.guarded.left, "next");
}

#[test]
fn declared_list_id_preserves_protected_state_across_reorder() {
    let mut state = State {
        rows: vec![
            Row {
                id: 1,
                price: 99,
                name: "one".into(),
            },
            Row {
                id: 2,
                price: 199,
                name: "two".into(),
            },
        ],
        ..State::default()
    };
    state
        .set(
            &path("rows"),
            json!([{"id":2,"name":"two again","price":199},{"id":1,"name":"first"},{"id":3,"name":"new"}]),
        )
        .unwrap();
    assert_eq!(
        state.rows.iter().map(|r| (r.id, r.price)).collect::<Vec<_>>(),
        vec![(2, 199), (1, 99), (3, 0)]
    );
    assert_eq!(state.set(&path("rows.0.id"), json!(3)), Err(PathError::Protected));
    assert_eq!(
        state.set(&path("rows.3"), json!({"id":3, "name":"duplicate"})),
        Err(PathError::Protected)
    );
    assert_eq!(
        state.set(&path("rows.0"), json!("__rm__")),
        Err(PathError::Protected)
    );
    assert_eq!(
        state.set(&path("rows"), json!([{"id":1}])),
        Err(PathError::Protected)
    );
    assert_eq!(
        state.set(&path("rows"), json!([{"id":1}, {"id":1}])),
        Err(PathError::Protected)
    );
    assert_eq!(
        state.set(
            &path("rows"),
            json!([{"id":2},{"id":1},{"id":3},{"id":4,"price":999,"name":"bad"}])
        ),
        Err(PathError::Protected)
    );
    assert_eq!(
        state.set(
            &path("rows"),
            json!([{"id":2},{"id":1},{"id":3},{"id":"3","name":"alias"}])
        ),
        Err(PathError::Protected)
    );
    state
        .set(&path("rows.3"), json!({"id":4,"name":"allowed"}))
        .unwrap();
    assert_eq!(state.rows[3].price, 0);
}

#[test]
fn unkeyed_protected_list_and_protected_map_deny_whole_replacements() {
    let mut state = State {
        unkeyed: vec![Form {
            owner: 42,
            city: "old".into(),
        }],
        forms: BTreeMap::from([(
            "a".into(),
            Form {
                owner: 7,
                city: "old".into(),
            },
        )]),
        ..State::default()
    };
    assert_eq!(
        state.set(&path("unkeyed"), json!([{"city":"changed"}])),
        Err(PathError::Protected)
    );
    assert_eq!(
        state.set(&path("unkeyed.1"), json!({"city":"changed"})),
        Err(PathError::Protected)
    );
    state.set(&path("unkeyed.0.city"), json!("new")).unwrap();
    assert_eq!(state.set(&path("forms"), json!({})), Err(PathError::Protected));
    assert_eq!(state.unset(&path("forms.a")), Err(PathError::Protected));
    state
        .set(&path("forms.a"), json!({"owner":7,"city":"new"}))
        .unwrap();
    assert_eq!(state.get(&path("forms.a.owner")).unwrap(), 7);
}

#[test]
fn list_map_option_and_leaf_coercions() {
    let mut state = State::default();
    state.set(&path("numbers"), json!(["5", "", null])).unwrap();
    state.set(&path("numbers.3"), json!("42")).unwrap();
    assert_eq!(state.numbers, [Some(5), None, None, Some(42)]);
    for invalid in [
        "numbers.5",
        "numbers.-1",
        "numbers.+0",
        "numbers.01",
        "numbers.999999999999999999999",
    ] {
        assert_eq!(state.set(&path(invalid), json!(1)), Err(PathError::Index));
    }
    state.set(&path("numbers.0"), json!("__rm__")).unwrap();
    state.set(&path("numbers.0"), json!("5")).unwrap();
    state.set(&path("numbers.0"), Value::Null).unwrap();
    assert_eq!(state.numbers, [None, None, Some(42)]);
    state.set(&path("tags.a"), json!("6")).unwrap();
    state.set(&path("hashTags.a"), json!("6")).unwrap();
    assert_eq!(state.tags["a"], 6);
    assert_eq!(state.hash_tags["a"], 6);
    state.unset(&path("tags.a")).unwrap();
    assert!(state.tags.is_empty());
    state.set(&path("optionalFloat"), json!("2e-2")).unwrap();
    assert_eq!(state.optional_float, Some(0.02));
    state.set(&path("optionalFloat"), json!("")).unwrap();
    assert_eq!(state.optional_float, None);
    for text in ["true", "1", "on", "yes"] {
        state.set(&path("enabled"), json!(text)).unwrap();
        assert!(state.enabled);
    }
    for text in ["false", "0", "off", "no"] {
        state.set(&path("enabled"), json!(text)).unwrap();
        assert!(!state.enabled);
    }
    assert_eq!(state.set(&path("enabled"), json!("maybe")), Err(PathError::Value));
    assert_eq!(
        state.set(&path("enabled.bad"), json!(true)),
        Err(PathError::Unknown)
    );
    assert_eq!(state.set(&path("missing"), json!(true)), Err(PathError::Unknown));
    assert_eq!(
        state.set(&path("opaque.0"), json!("bad")),
        Err(PathError::Unknown)
    );
    state.set(&path("opaque"), json!(["ok", null])).unwrap();
    state.set(&path("status"), json!({"Closed":"fixture"})).unwrap();
    assert_eq!(state.status, Some(Status::Closed("fixture".into())));
}

#[test]
fn transport_round_trip_keeps_tuple_collisions_and_model_keys() {
    let mut state = State {
        state_value: json!([["x", null], ["y", {"s":"mdl","key":52}], [[0, null], {"s":"arr","other":[1,null]}]]),
        large_number: u128::MAX,
        optional_wide: Some(i128::MIN),
        model: Some(ModelKey(12)),
        upload: Some(UploadHandle("server-issued".into())),
        cache: "only on server".into(),
        ..State::default()
    };
    let data = dehydrate(&state).unwrap();
    assert_eq!(data["largeNumber"], u128::MAX.to_string());
    assert_eq!(data["optionalWide"], i128::MIN.to_string());
    assert_eq!(data["model"], json!([null,{"s":"mdl","key":12}]));
    assert_eq!(data["upload"], "server-issued");
    assert!(!data.contains_key("cache"));
    assert_eq!(data["stateValue"][0][0], json!([["x",null],{"s":"arr"}]));
    assert_eq!(
        data["stateValue"][0][1],
        json!([["y",[{"s":"mdl","key":52},{"s":"arr"}]],{"s":"arr"}])
    );
    for p in [
        "model",
        "model.key",
        "upload",
        "upload.inner",
        "cache",
        "cache.first",
    ] {
        let p = path(p);
        assert!(State::locked(&p));
        assert_eq!(state.set(&p, json!("bad")), Err(PathError::Protected));
        assert_eq!(state.unset(&p), Err(PathError::Protected));
    }
    assert_eq!(state.get(&path("model")).unwrap(), Value::Null);
    let keys = SnapshotKeys::new(b"golden test", &[]).unwrap();
    let signed = keys.sign(&Memo::default(), &Default::default(), &data).unwrap();
    let got: State = keys.verify(&signed).unwrap().hydrate().unwrap();
    state.cache.clear();
    assert_eq!(got, state);
    state
        .set(&path("largeNumber"), json!(u128::MAX.to_string()))
        .unwrap();
    assert_eq!(state.large_number, u128::MAX);
}

#[test]
fn verified_hydration_rejects_missing_or_wrong_tuple_and_bad_model_keys() {
    let state = State {
        state_value: json!([1, [2, null]]),
        ..State::default()
    };
    let keys = SnapshotKeys::new(b"key", &[]).unwrap();
    for (field, invalid) in [
        ("stateValue", json!([1, [2, null]])),
        ("stateValue", json!([[1,[2,null]],{"s":"arr"}])),
        ("stateValue", json!([[1],{"s":"mdl","key":1}])),
        ("stateValue", json!([[1],{"s":"arr","class":"x"}])),
        ("stateValue", json!({"a":1})),
        ("model", json!([null,{"s":"mdl","key":"wrong type"}])),
        ("model", json!([null,{"s":"arr","key":1}])),
        ("model", json!(1)),
        ("largeNumber", json!(5)),
    ] {
        let mut data = dehydrate(&state).unwrap();
        data.insert(field.into(), invalid);
        let signed = keys.sign(&Memo::default(), &Default::default(), &data).unwrap();
        assert!(
            matches!(
                keys.verify(&signed).unwrap().hydrate::<State>(),
                Err(Error::Snapshot)
            ),
            "{field}"
        );
    }
}

#[test]
fn safe_integer_boundaries_include_the_field_path_on_failure() {
    let mut state = State {
        state_value: json!({"inner":[-9007199254740991i64,9007199254740991u64]}),
        ..State::default()
    };
    assert!(dehydrate(&state).is_ok());
    for number in [-9007199254740992i64, 9007199254740992i64] {
        state.state_value = json!({"inner":[number]});
        assert!(matches!(dehydrate(&state), Err(Error::UnsafeInteger(path)) if path == "stateValue.inner.0"));
    }
}

#[test]
fn paths_reject_invalid_grammar_and_honor_configured_limits() {
    for invalid in ["", "a..b", ".a", "a.", "a.\u{0000}b", "a.\nb"] {
        assert_eq!(Path::parse(invalid), Err(PathError::Syntax));
    }
    assert_eq!(Path::parse_with_limit("a.b", 1), Err(PathError::Depth));
    assert_eq!(path("things.0.été").segments(), &["things", "0", "été"]);
}

#[test]
fn recursive_state_has_a_finite_policy() {
    #[derive(Serialize, Deserialize, Wire)]
    struct Tree {
        value: i32,
        children: Vec<Tree>,
    }
    let mut tree = Tree {
        value: 0,
        children: Vec::new(),
    };
    tree.set(&path("children.0"), json!({"value": "3", "children":[]}))
        .unwrap();
    assert_eq!(tree.children[0].value, 3);
    tree.set(&path("children.0.value"), json!("4")).unwrap();
    assert_eq!(tree.children[0].value, 4);
}

#[test]
fn property_helpers_do_not_fill_non_wire_fields_or_replace_a_lock() -> Result<(), oxwire::PathError> {
    use oxwire::Properties as _;

    #[derive(serde::Serialize, serde::Deserialize, oxwire::Wire, Default)]
    struct State {
        title: String,
        count: u32,
        #[locked]
        owner: u64,
    }

    let mut state = State {
        owner: 42,
        ..State::default()
    };
    state.fill([
        ("title", serde_json::json!("Draft")),
        ("count", serde_json::json!("3")),
        ("missing", serde_json::Value::Null),
    ])?;
    assert_eq!(
        state.only(&["title", "missing"])?["missing"],
        serde_json::Value::Null
    );
    assert_eq!(state.except(&["owner"])?["count"], 3);
    assert_eq!(state.pull(&["count"])?["count"], 3);
    assert_eq!(state.count, 0);
    state.reset_except(&["title"])?;
    assert_eq!(state.owner, 42);
    assert_eq!(state.pull_one("title")?, "Draft");
    assert_eq!(state.all()?["title"], "");
    assert!(state.fill([("owner", serde_json::json!(43))]).is_err());
    Ok(())
}

#[test]
fn serde_json_reserved_keys_are_never_client_data() {
    // With serde_json's `raw_value` feature on anywhere in the build, an object holding only this key is
    // read as the JSON text inside its string, not as the object the browser sent.
    let marker = r#"{"$serde_json::private::RawValue":"[1,2]"}"#;
    let body = format!(
        r#"{{"_token":"t","components":[{{"snapshot":"s","updates":{{"v":{marker}}},"calls":[]}}]}}"#
    );
    assert!(matches!(
        oxwire::UpdateRequest::parse(body.as_bytes(), &Default::default()),
        Err(Error::Malformed)
    ));
    let mut state = State::default();
    let raw = json!({"$serde_json::private::RawValue": "[1,2]"});
    assert_eq!(state.set(&path("stateValue"), raw), Err(PathError::Value));
    assert_eq!(state.state_value, Value::Null);
}
