//! Native PHP 8.4 / Livewire 4.4.11 value codec conformance.
#![allow(clippy::unwrap_used)]

use oxwire::{
    BackedEnum, CarbonDate, CarbonImmutableDate, Collection, Date, Error, IlluminateDate, Memo, NativeDate,
    NativeImmutableDate, Path, PathError, PhpArray, PhpValue, SnapshotKeys, StdObject, Wire, WireString,
    WireTime, dehydrate, with_date_timezone,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(BackedEnum, Debug, Eq, PartialEq)]
enum ProbeStatus {
    #[wire(value = "published")]
    Published,
}

#[derive(BackedEnum, Debug, Eq, PartialEq)]
#[wire(php_class = "ProbePriority")]
enum Priority {
    #[wire(value = -1)]
    Low,
    #[wire(value = 2)]
    High,
}

#[derive(Serialize, Deserialize, Wire)]
#[serde(rename_all = "camelCase")]
struct CodecState {
    status: ProbeStatus,
    priority: Priority,
    native: Date<NativeDate>,
    native_immutable: Date<NativeImmutableDate>,
    carbon: Date<CarbonDate>,
    carbon_immutable: Date<CarbonImmutableDate>,
    illuminate: Date<IlluminateDate>,
    rows: Collection<PhpArray<String>>,
    empty_collection: Collection<String>,
    text: WireString,
    object: StdObject<PhpValue>,
    empty_object: StdObject<PhpValue>,
    numeric_object: StdObject<String>,
    array: PhpArray<Option<u32>>,
    mixed: PhpArray<String>,
    empty_array: PhpArray<u32>,
    integer: i32,
    fraction: f64,
    integral_float: f64,
    exponent: f64,
    negative_zero: f64,
    nullable: Option<ProbeStatus>,
}

fn named_row(value: &str) -> PhpArray<String> {
    let mut row = PhpArray::default();
    row.insert("name", value.into());
    row
}

fn state() -> CodecState {
    let zone = jiff::tz::TimeZone::get("Europe/Brussels").unwrap();
    let date = Date::parse("2026-07-12T10:20:30.654321", &zone);
    // Browser local inputs are second precision. The mounted server date can
    // retain microseconds and its named zone until it goes onto the wire.
    assert!(matches!(date, Err(PathError::Date)));
    let date: jiff::ZonedDateTime = "2026-07-12T10:20:30.654321+02:00[Europe/Brussels]"
        .parse()
        .unwrap();
    let mut object = StdObject::default();
    object.fields_mut().insert(
        "a",
        PhpValue::Array([PhpValue::Number(1.into()), PhpValue::Null].into()),
    );
    object
        .fields_mut()
        .insert("status", PhpValue::Stringable("published".into()));
    let mut numeric_object = StdObject::default();
    numeric_object.fields_mut().insert("0", "zero".into());
    let mut mixed = PhpArray::default();
    mixed.insert(1, "one".into());
    mixed.insert("01", "leading".into());
    mixed.insert(0, "zero".into());
    CodecState {
        status: ProbeStatus::Published,
        priority: Priority::High,
        native: Date::with_kind(date.clone()),
        native_immutable: Date::with_kind(date.clone()),
        carbon: Date::with_kind(date.clone()),
        carbon_immutable: Date::with_kind(date.clone()),
        illuminate: Date::new(date),
        rows: Collection::new([named_row("A"), named_row("B")].into()),
        empty_collection: Collection::default(),
        text: "café/path 🐦".into(),
        object,
        empty_object: StdObject::default(),
        numeric_object,
        array: [Some(1), None].into(),
        mixed,
        empty_array: PhpArray::default(),
        integer: 42,
        fraction: 3.25,
        integral_float: 2.0,
        exponent: 1e-7,
        negative_zero: -0.0,
        nullable: None,
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../conformance/native/value-codecs.json")).unwrap()
}

fn keys() -> SnapshotKeys {
    SnapshotKeys::new(b"codec conformance key", &[]).unwrap()
}

fn snapshot<T: Wire>(state: &T) -> String {
    keys()
        .sign(&Memo::default(), &Default::default(), &dehydrate(state).unwrap())
        .unwrap()
}

#[test]
fn mount_value_bytes_match_the_native_php_fixture() {
    let state = state();
    let signed = snapshot(&state);
    let (_, data) = signed.split_once(",\"data\":").unwrap();
    let (data, _) = data.rsplit_once(",\"checksum\":").unwrap();
    assert_eq!(data, fixture()["mountJson"].as_str().unwrap());
    let hydrated: CodecState = keys().verify(&signed).unwrap().hydrate().unwrap();
    assert_eq!(snapshot(&hydrated), signed);
    assert_eq!(
        state.illuminate.zoned().time_zone().iana_name(),
        Some("Europe/Brussels")
    );
    assert_eq!(hydrated.illuminate.zoned().time_zone().iana_name(), None);
}

#[derive(Serialize, Deserialize, Wire)]
struct EditState {
    rows: Collection<PhpArray<String>>,
    object: StdObject<PhpValue>,
    plain: String,
}

#[test]
fn deep_edits_preserve_php_keys_and_distinguish_root_strings() {
    let mut current = EditState {
        rows: state().rows,
        object: StdObject::default(),
        plain: "before".into(),
    };
    current
        .object
        .fields_mut()
        .insert("member", PhpValue::String("before".into()));
    for edit in fixture()["edits"].as_array().unwrap() {
        let path = Path::parse(edit["path"].as_str().unwrap()).unwrap();
        current.set(&path, edit["value"].clone()).unwrap();
        let data = dehydrate(&current).unwrap();
        assert_eq!(data[path.segments()[0]], edit["result"]);
    }
    assert_eq!(
        current.set(&Path::parse("object.member").unwrap(), json!("__rm__")),
        Err(PathError::UnsupportedUnset)
    );
    assert_ne!(
        current.set(&Path::parse("rows[1].name").unwrap(), json!("Q")),
        Ok(())
    );
}

#[test]
fn existing_dynamic_children_keep_only_their_own_codec() {
    let mut form = state();
    form.set(
        &Path::parse("object").unwrap(),
        json!({"status": false, "new": ["v", {"s": "str"}]}),
    )
    .unwrap();
    let data = dehydrate(&form).unwrap();
    assert_eq!(data["object"][0]["status"], json!(["", {"s": "str"}]));
    assert_eq!(
        data["object"][0]["new"],
        json!([["v", [{"s": "str"}, {"s": "arr"}]], {"s": "arr"}])
    );
    assert_eq!(
        form.set(
            &Path::parse("priority").unwrap(),
            json!([2, {"class": "Anything", "s": "enm"}])
        ),
        Err(PathError::Value)
    );
    form.set(&Path::parse("priority").unwrap(), json!("2e0")).unwrap();
    assert_eq!(form.priority, Priority::High);

    let mut malformed = data;
    malformed["priority"][1]["class"] = json!("NotTheDeclaredClass");
    let signed = keys()
        .sign(&Memo::default(), &Default::default(), &malformed)
        .unwrap();
    assert!(matches!(
        keys().verify(&signed).unwrap().hydrate::<CodecState>(),
        Err(Error::Snapshot)
    ));
}

#[derive(Serialize, Deserialize, Wire)]
#[serde(rename_all = "camelCase")]
struct ScalarState {
    optional_int: Option<i64>,
    required: i32,
    optional_float: Option<f64>,
    native: Option<Date<NativeDate>>,
}

#[test]
fn numeric_assignment_and_required_clear_results() {
    let mut current = ScalarState {
        optional_int: Some(7),
        required: 7,
        optional_float: Some(7.0),
        native: None,
    };
    let fixture = fixture();
    for row in fixture["numbers"].as_array().unwrap() {
        for field in ["optionalInt", "optionalFloat"] {
            let path = Path::parse(field).unwrap();
            let result = current.set(&path, row["value"].clone());
            if row["value"] == "9223372036854775808" && field == "optionalInt" {
                assert_eq!(row[field]["value"], i64::MAX);
                assert_eq!(result, Err(PathError::Value)); // No saturating PHP cast into a required Rust width.
            } else if let Some(expected) = row[field].get("status") {
                assert_eq!(
                    Error::from(result.unwrap_err()).status(),
                    expected.as_u64().unwrap() as u16
                );
            } else {
                result.unwrap();
                let actual = current.get(&path).unwrap();
                let expected = &row[field]["value"];
                if expected.is_number() && field == "optionalFloat" {
                    assert_eq!(actual.as_f64(), expected.as_f64());
                } else {
                    assert_eq!(&actual, expected);
                }
            }
        }
    }
    for clear in fixture["clears"].as_array().unwrap() {
        let error = current
            .set(&Path::parse("required").unwrap(), clear["value"].clone())
            .unwrap_err();
        assert_eq!(error, PathError::RequiredScalar);
        assert_eq!(Error::from(error).status(), 500);
        assert_eq!(clear["status"], if clear["reads"] == true { 500 } else { 200 });
        assert_eq!(current.required, 7);
    }

    current.optional_float = Some(f64::NAN);
    assert!(matches!(dehydrate(&current), Err(Error::Dehydrate)));
}

#[test]
fn local_date_edits_match_across_dst_and_reject_unaccepted_php_grammar() {
    let mut state = ScalarState {
        optional_int: None,
        required: 0,
        optional_float: None,
        native: None,
    };
    let fixture = fixture();
    let zone = jiff::tz::TimeZone::get(fixture["provenance"]["timezone"].as_str().unwrap()).unwrap();
    with_date_timezone(zone, || {
        let path = Path::parse("native").unwrap();
        for row in fixture["dates"].as_array().unwrap() {
            let input = row["value"].clone();
            let result = state.set(&path, input.clone());
            if input == "2026-02-31" || input == "not a date" {
                assert_eq!(Error::from(result.unwrap_err()).status(), 422);
            } else {
                result.unwrap();
                assert_eq!(dehydrate(&state).unwrap()["native"], row["result"]);
            }
        }
        assert_eq!(state.set(&path, json!("tomorrow")), Err(PathError::Date));
        assert_eq!(state.set(&path, json!("10:30")), Err(PathError::Date));
        assert_eq!(state.set(&path, json!("")), Ok(()));
        assert!(state.native.is_none());
        assert_eq!("10:30".parse::<WireTime>().unwrap().civil().minute(), 30);
    });
}

#[derive(Serialize, Deserialize, Wire)]
#[wire(key = "id")]
struct ProtectedRow {
    id: u32,
    #[locked]
    #[serde(default)]
    owner: u32,
    title: String,
}

#[derive(Serialize, Deserialize, Wire)]
struct ProtectedState {
    rows: Collection<ProtectedRow>,
}

#[test]
fn keyed_collection_replacements_keep_protected_state_with_the_identity() {
    let mut state = ProtectedState {
        rows: Collection::new(
            [ProtectedRow {
                id: 1,
                owner: 42,
                title: "before".into(),
            }]
            .into(),
        ),
    };
    state
        .set(
            &Path::parse("rows").unwrap(),
            json!({"9": {"id": 1, "title": "after"}}),
        )
        .unwrap();
    assert_eq!(state.rows.items().get(9).unwrap().owner, 42);
    assert_eq!(state.rows.items().get(9).unwrap().title, "after");
    assert_eq!(
        state.set(
            &Path::parse("rows").unwrap(),
            json!([{"id": 1, "owner": 41, "title": "bad"}])
        ),
        Err(PathError::Protected)
    );
    assert_eq!(
        state.set(&Path::parse("rows.9").unwrap(), json!("__rm__")),
        Err(PathError::Protected)
    );
    assert_eq!(state.rows.items().get(9).unwrap().owner, 42);
}

#[test]
fn action_args_treat_nested_dynamic_values_as_plain_data() {
    #[derive(Deserialize)]
    struct Input {
        value: Vec<PhpValue>,
    }
    let mut args = oxwire::__adapter::Arguments::new(oxwire::CallParams::Positional(vec![
        json!({"value": [{"kind": "Stringable", "value": "plain"}]}),
    ]));
    let input: Input = args.take("input", false).unwrap();
    assert!(matches!(&input.value[0], PhpValue::Array(items)
        if matches!(items.get("kind"), Some(PhpValue::String(label)) if label == "Stringable")));
}

#[test]
fn synthesized_ancestors_obey_hard_depth_even_without_a_configured_limit() {
    let path = vec!["x"; 49].join(".");
    assert!(matches!(
        Path::parse_with_limit(&path, usize::MAX),
        Err(PathError::Depth)
    ));
    let path = vec!["x"; 25].join(".");
    let path = Path::parse_with_limit(&path, usize::MAX).unwrap();
    let value = (0..25).fold(Value::Null, |v, _| Value::Array(vec![v]));
    let mut state = PhpValue::Null;
    assert_eq!(state.set(&path, value), Err(PathError::Depth));
    assert_eq!(state, PhpValue::Null);
}

#[derive(Default, Deserialize, Serialize, Wire)]
struct SmallFloats {
    direct: f32,
    optional: Option<f32>,
    rows: PhpArray<f32>,
}

#[test]
fn float_width_is_checked_before_direct_or_aggregate_assignment() {
    let mut state = SmallFloats::default();
    let magnitude = fixture()["numbers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["value"] == "1e100")
        .unwrap()["value"]
        .clone();
    assert_eq!(
        state.set(&Path::parse("direct").unwrap(), magnitude.clone()),
        Err(PathError::Value)
    );
    assert_eq!(
        state.set(&Path::parse("optional").unwrap(), magnitude.clone()),
        Err(PathError::Value)
    );
    assert_eq!(
        state.set(&Path::parse("rows.9").unwrap(), magnitude.clone()),
        Err(PathError::Value)
    );
    assert_eq!(
        state.set(&Path::parse("rows").unwrap(), json!([magnitude])),
        Err(PathError::Value)
    );
    assert_eq!(state.direct, 0.0);
    assert_eq!(state.optional, None);
    assert!(state.rows.get(9).is_none());
}

#[test]
fn opaque_integral_float_cannot_issue_an_unrestorable_snapshot() {
    let mut state = state();
    state
        .object
        .fields_mut()
        .insert("wide", PhpValue::Number(json!(1e16).as_number().unwrap().clone()));
    assert!(matches!(dehydrate(&state), Err(Error::UnsafeInteger(_))));
}

#[test]
fn ordered_rebuild_retains_the_incoming_order() {
    let mut state = state();
    state.mixed.insert("end", "old".into());
    state
        .set(
            &Path::parse("mixed").unwrap(),
            json!({"end":"new","0":"zero","01":"leading","1":"one"}),
        )
        .unwrap();
    let order: Vec<_> = state.mixed.iter().map(|(key, _)| key.to_string()).collect();
    assert_eq!(order, ["end", "0", "01", "1"]);
}
