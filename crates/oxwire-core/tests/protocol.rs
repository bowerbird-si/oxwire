#![allow(missing_docs)]

use std::collections::BTreeMap;

use oxwire_core::*;
use serde_json::{Value, json};

const LITERAL: &str = include_str!("golden/literal.json");
const ESCAPED: &str = include_str!("golden/escaped.json");
const NUMBERS: &str = include_str!("golden/numbers.json");
const NESTED: &str = include_str!("golden/nested.json");

fn keys() -> SnapshotKeys {
    let Ok(keys) = SnapshotKeys::new(&[7; 32], &[]) else {
        panic!("fixed fixture key must derive");
    };
    keys
}

#[test]
fn independent_hkdf_and_mac_golden_vectors() {
    // Fixtures were generated independently with Python's HMAC-SHA256 and RFC 5869 extract/expand,
    // from the exact text with an empty children object, never from parsed JSON.
    let derived = DerivedKeys::new(&[7; 32]).unwrap();
    for (purpose, expected) in [
        (
            KeyPurpose::Snapshot,
            "b77076f25b1419a39bcbf51dd438f736fdfc48520c4db5f6c8bcb5806f64a55b",
        ),
        (
            KeyPurpose::Bind,
            "f33a49289663fecbcde1d0d55326dff8b784efaecd21d15d82c06ad831ab0978",
        ),
        (
            KeyPurpose::Upload,
            "cead1a5560f7e6dc9845cf3fa497135e4edb1855853168db4987e30f03c450b0",
        ),
        (
            KeyPurpose::Lazy,
            "bd8cda49735446d1ea9a03b1154fc40b594c430684f445981520c97a66b9491d",
        ),
        (
            KeyPurpose::Child,
            "a41ad2c380315e58363a203d2fcf563b1c47e0d6a5af6244d923907d012b2cef",
        ),
        (
            KeyPurpose::BindSeed,
            "4889412dc93c300c4a362a25ebb33d770b52171afdc12cd15cc181563b4f5ed1",
        ),
    ] {
        let actual: String = derived.get(purpose).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(actual, expected);
    }
    let keys = keys();
    for fixture in [LITERAL, ESCAPED, NUMBERS, NESTED] {
        assert_eq!(keys.verify(fixture.trim_end()).unwrap().memo().id, "counter-1");
    }
    let decoded = |s: &str| keys.verify(s.trim_end()).unwrap().encoded_data()["text"].clone();
    assert_eq!(decoded(LITERAL), decoded(ESCAPED));
    assert_ne!(LITERAL.rsplit_once("checksum"), ESCAPED.rsplit_once("checksum"));
    let number_state = keys
        .verify(NUMBERS.trim_end())
        .unwrap()
        .hydrate::<BTreeMap<String, Value>>()
        .unwrap();
    assert_eq!(
        number_state["integers"],
        json!([9007199254740991u64, -9007199254740991i64])
    );
    assert_eq!(number_state["exp"].as_f64(), Some(1200.0));
    assert_eq!(number_state["minus"].as_f64(), Some(0.0));
    let nested = keys.verify(NESTED.trim_end()).unwrap();
    assert!(nested.child_hints().contains_key(&encode_child_key("row}$")));
    let data: BTreeMap<String, Value> = nested.hydrate().unwrap();
    assert_eq!(data["list"], json!([[1,null],{"children":{"kept":true}}]));
    assert!(matches!(
        keys.verify(include_str!("golden/unsafe_integer.json").trim_end())
            .unwrap()
            .hydrate::<BTreeMap<String, Value>>(),
        Err(Error::Snapshot)
    ));
}

#[test]
fn binding_secret_and_tag_match_reference_vectors_and_support_key_rotation() {
    let keys = keys();
    let secret = keys.binding_secret(b"fixture-session:fixture-token").unwrap();
    assert_eq!(
        secret,
        "fb0a715b2bafadcc2587c0f6055866ceea01285321c2eb98e2a8913d3f0fe579"
    );
    let tag = keys.sign_binding(secret.as_bytes()).unwrap();
    assert_eq!(
        tag,
        "8bc66b12528634500226b5a0cdfa044ec1fe1cde2571e87410c45dcea7654cc8"
    );

    let rotated = SnapshotKeys::new(&[8; 32], &[&[7; 32]]).unwrap();
    assert!(rotated.verify_binding(secret.as_bytes(), &tag));
    assert!(!rotated.verify_binding(b"a different session", &tag));
    assert!(!rotated.verify_upload(secret.as_bytes(), &tag));
}

#[test]
fn no_byte_normalization_or_parsing_before_mac() {
    let keys = keys();
    for (sample, original, changed) in [
        (LITERAL, "café", r"caf\u00e9"),
        (NUMBERS, "-0", "0"),
        (NUMBERS, "1.20e+03", "1200.0"),
        (NUMBERS, "\"minus\":", "\"minus\": "),
        (NUMBERS, "9007199254740991", "9007199254740992"),
        (NESTED, "\"kept\":true", "\"kept\":false"),
        (NESTED, "\"children\":[", "\"children\":X["),
    ] {
        let wire = sample.trim_end().replacen(original, changed, 1);
        assert!(matches!(keys.verify(&wire), Err(Error::Checksum)));
    }
    for wire in [
        LITERAL,
        "{}",
        "è",
        r#"{"memo":{"children":{},"id":"a"},"data":{}}"#,
    ] {
        assert!(matches!(keys.verify(wire), Err(Error::Checksum)));
    }
}

#[test]
fn duplicate_keys_rejected_after_successful_mac_including_unescaped_aliases() {
    let keys = keys();
    for signed in [
        include_str!("golden/dup.json"),
        include_str!("golden/dup_memo.json"),
        include_str!("golden/dup_top.json"),
    ] {
        assert!(matches!(keys.verify(signed.trim_end()), Err(Error::Snapshot)));
    }
    let bad_child = LITERAL.trim_end().replace(
        "\"children\":{}",
        r#""children":{"a":["li","x"],"\u0061":["li","y"]}"#,
    );
    assert!(matches!(keys.verify(&bad_child), Err(Error::Snapshot)));
    let unclosed = LITERAL
        .trim_end()
        .replace("\"children\":{}", r#""children":{"bad}key":["li","x"]}"#);
    assert!(matches!(keys.verify(&unclosed), Err(Error::Checksum)));
}

#[test]
fn signing_order_and_rotation_only_accept_retained_keys() {
    let memo = Memo {
        id: "c".into(),
        name: "test".into(),
        ..Memo::default()
    };
    let kids = BTreeMap::new();
    let data = dehydrate(&BTreeMap::from([("age".to_string(), 6_u8)])).unwrap();
    let old = keys().sign(&memo, &kids, &data).unwrap();
    assert!(old.starts_with(r#"{"memo":{"children":{},"id":"c","name":"test""#));
    assert!(old.contains(r#"},"data":{"age":6},"checksum":""#));
    assert!(old.contains(r#""errors":[]"#));
    assert!(old.contains(r#""assets":[]"#));
    assert!(!old.contains(r#""props":"#));
    assert!(!old.contains(r#""bindings":"#));
    let current_only = SnapshotKeys::new(&[8; 32], &[]).unwrap();
    let rotated = SnapshotKeys::new(&[8; 32], &[&[9; 32], &[7; 32]]).unwrap();
    assert!(rotated.verify(&old).is_ok());
    assert!(matches!(current_only.verify(&old), Err(Error::Checksum)));
    let new = rotated.sign(&memo, &kids, &data).unwrap();
    assert_eq!(new, current_only.sign(&memo, &kids, &data).unwrap());
    assert!(matches!(keys().verify(&new), Err(Error::Checksum)));
}

#[test]
fn child_hints_select_only_signed_descriptors_and_bundles_validate_before_use() {
    let keys = keys();
    let k = encode_child_key("abc}$");
    assert_eq!(encode_child_key("A:b_1.x-y"), "A:b_1.x-y");
    assert_eq!(k.len(), 66);
    assert!(k.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-' || b == b'k'));
    let parent = Memo {
        id: "p".into(),
        name: "parent".into(),
        kids: BTreeMap::from([(
            k.clone(),
            ChildDescriptor {
                id: "x".into(),
                name: "item".into(),
                tag: "li".into(),
            },
        )]),
        extra: serde_json::Map::from_iter([(
            "childRegistrations".into(),
            json!({ (k.clone()): "registered-item" }),
        )]),
        ..Memo::default()
    };
    let child = Memo {
        id: "x".into(),
        name: "item".into(),
        parent: Some(ParentLink("p".into(), k.clone())),
        ..Memo::default()
    };
    let snapshot = |memo: &Memo| keys.sign(memo, &BTreeMap::new(), &Default::default()).unwrap();
    let parent_wire = snapshot(&parent).replacen(
        r#""children":{}"#,
        &format!(r#""children":{{"{k}":["script","x"],"stray":["i","z"]}}"#),
        1,
    );
    let parent_ok = keys.verify(&parent_wire).unwrap();
    let retained = parent_ok.retained_children().collect::<Vec<_>>();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].1.tag, "li");
    assert_eq!(
        parent_ok.memo().extra["childRegistrations"][&k],
        "registered-item"
    );
    let tampered = parent_wire.replace("registered-item", "other-item");
    assert!(keys.verify(&tampered).is_err());
    let child_ok = keys.verify(&snapshot(&child)).unwrap();
    assert!(validate_bundle(&[child_ok, parent_ok]).is_ok());
    let mismatch = Memo {
        name: "other".into(),
        ..child.clone()
    };
    assert!(matches!(
        validate_bundle(&[
            keys.verify(&snapshot(&mismatch)).unwrap(),
            keys.verify(&parent_wire).unwrap()
        ]),
        Err(Error::Child)
    ));
    assert!(matches!(
        validate_bundle(&[
            keys.verify(&snapshot(&child)).unwrap(),
            keys.verify(&snapshot(&child)).unwrap()
        ]),
        Err(Error::Child)
    ));
    let wrong = parent_wire.replace(r#"["script","x"]"#, r#"["script","not-x"]"#);
    assert_eq!(keys.verify(&wrong).unwrap().retained_children().count(), 0);
    assert!(
        keys.sign(
            &parent,
            &BTreeMap::from([("bad}$".into(), ChildHint("li".into(), "x".into()))]),
            &Default::default()
        )
        .is_err()
    );
}

#[test]
fn request_shape_and_budgets_are_validated_across_the_whole_envelope() {
    let call = json!({"method":"submit","params":{"count":5},"metadata":{"type":"model.live"}});
    let component =
        json!({"snapshot":"unparsed by envelope","updates":{"x.y":"", "y":" keep "}, "calls":[call]});
    let make = |components| serde_json::to_vec(&json!({"_token":"csrf","components":components})).unwrap();
    let bytes = make(json!([component, component]));
    let request = UpdateRequest::parse(&bytes, &Limits::default()).unwrap();
    assert_eq!(request.components.len(), 2);
    assert_eq!(request.components[0].updates["x.y"], "");
    assert_eq!(request.components[0].updates["y"], " keep ");
    assert!(matches!(
        request.components[0].calls[0].params,
        CallParams::Named(_)
    ));
    for (limits, status) in [
        (
            Limits::default().with(|limits| {
                limits.max_body_bytes = Some(bytes.len() - 1);
            }),
            413,
        ),
        (
            Limits::default().with(|limits| {
                limits.max_calls = Some(0);
            }),
            500,
        ),
        (
            Limits::default().with(|limits| {
                limits.max_components = Some(1);
            }),
            500,
        ),
        (
            Limits::default().with(|limits| {
                limits.max_path_depth = Some(1);
            }),
            500,
        ),
        (
            Limits::default().with(|limits| {
                limits.max_string_bytes = 3;
            }),
            413,
        ),
        (
            Limits::default().with(|limits| {
                limits.max_container_entries = 0;
            }),
            413,
        ),
    ] {
        assert_eq!(
            UpdateRequest::parse(&bytes, &limits).unwrap_err().status(),
            status
        );
    }
    let too_deep = format!(
        r#"{{"components":[{{"snapshot":"s","updates":{{}},"calls":[{{"method":"x","params":[],"metadata":{{"deep":{0}null{1}}}}}]}}]}}"#,
        "[".repeat(130),
        "]".repeat(130)
    );
    assert_eq!(
        UpdateRequest::parse(too_deep.as_bytes(), &Limits::default())
            .unwrap_err()
            .status(),
        413
    );
    assert_eq!(Limits::default().max_body_bytes, Some(1_048_576));
    assert_eq!(Limits::default().max_components, Some(200));
    assert_eq!(Limits::default().max_calls, Some(50));
    assert_eq!(Limits::default().max_path_depth, Some(10));
}

#[test]
fn malformed_envelopes_return_404() {
    let examples = [
        r#"{"_token":"csrf","components":[{"snapshot":{},"updates":{},"calls":[]}]}"#,
        r#"{"_token":"csrf","components":[]}"#,
        r#"{"_token":"csrf","components":[{"snapshot":"","updates":{},"calls":[{"method":"save","params":0,"metadata":{}}]}]}"#,
        r#"{"_token":"csrf","components":[{"snapshot":"","updates":{"a..b":1},"calls":[]}]}"#,
        r#"{"_token":"csrf","components":[{"snapshot":"","updates":{"a":1,"\u0061":2},"calls":[]}]}"#,
        r#"{"_token":"csrf","components":[{"snapshot":"","updates":{"a":{"$serde_json::private::Number":"5"}},"calls":[]}]}"#,
        r#"{"_token":"csrf","components":[],}"#,
        r#"{"_token":"csrf","components":[]}{}"#,
    ];
    for case in examples {
        assert_eq!(
            UpdateRequest::parse(case.as_bytes(), &Limits::default())
                .unwrap_err()
                .status(),
            404,
            "{case}"
        );
    }
    assert_eq!(Error::Forbidden.status(), 403);
    assert_eq!(Error::Checksum.status(), 419);
    assert_eq!(Error::Path(PathError::Protected).status(), 419);
    assert_eq!(Error::RateLimited.status(), 429);
}

#[test]
fn response_shapes_match_the_client_protocol() {
    let mut response = UpdateResponse {
        components: vec![
            ComponentResponse::Updated {
                snapshot: "{}".into(),
                effects: Box::new(Effects {
                    returns: Some(vec![Value::Null]),
                    ..Effects::default()
                }),
            },
            ComponentResponse::Skipped { id: "a".into() },
        ],
        ..UpdateResponse::default()
    };
    assert_eq!(
        serde_json::to_value(&response).unwrap(),
        json!({
            "components":[{"snapshot":"{}","effects":{"returns":[null]}},{"skip":true,"id":"a"}],
            "assets":[]
        })
    );
    response.assets.0.insert("a".into(), "<script></script>".into());
    assert_eq!(
        serde_json::to_value(&response).unwrap()["assets"],
        json!({"a":"<script></script>"})
    );
}

#[test]
fn root_splicing_preserves_original_markup_and_php_escaping() {
    assert_eq!(escape_attribute("&amp;é<>\"'"), "&amp;amp;é&lt;&gt;&quot;&#039;");
    assert_eq!(
        mount_html(
            " <!--marker--><Div x='>'><br><span>2 < 3</span></Div>\n",
            r#"{"a":"<"}"#,
            &Effects::default(),
            "α",
            "it\'s"
        )
        .unwrap(),
        " <!--marker--><Div wire:snapshot=\"{&quot;a&quot;:&quot;&lt;&quot;}\" wire:effects=\"[]\" wire:id=\"α\" wire:name=\"it&#039;s\" x='>'><br><span>2 < 3</span></Div>\n"
    );
    assert_eq!(
        update_html(
            "<x:custom data-test='>'><script>let n = '</not>'</script><svg><path d=\"x\"/></svg></x:custom>",
            "1",
            "item"
        )
        .unwrap(),
        "<x:custom wire:id=\"1\" wire:name=\"item\" data-test='>'><script>let n = '</not>'</script><svg><path d=\"x\"/></svg></x:custom>"
    );
    for invalid in [
        "",
        "comment<!--text-->",
        "<div></div><b></b>",
        "<br>hello",
        "<div>",
        "<div attr='x>",
        "<div><b></div></b>",
        "<div></div>\u{00a0}",
    ] {
        assert!(
            matches!(
                splice_root(invalid, &[("wire:id", "x")]),
                Err(Error::RootElement | Error::RootMarkup { .. })
            ),
            "{invalid}"
        );
    }
    assert!(matches!(
        splice_root("<div WIRE:ID='a'></div>", &[("wire:id", "x")]),
        Err(Error::Attribute)
    ));
    assert!(matches!(
        splice_root("<div></div>", &[("onclick=abc", "x")]),
        Err(Error::Attribute)
    ));
}

#[test]
fn lazy_containers_bind_the_target_id_and_use_a_separate_key() {
    let signer = keys();
    let props = json!({"title":"authenticated"});
    let signed = signer
        .sign_lazy("first", "panel", props.as_object().unwrap())
        .unwrap();
    assert_eq!(
        json!(signer.verify_lazy(&signed, "first", "panel").unwrap()),
        props
    );
    assert!(matches!(
        signer.verify_lazy(&signed, "second", "panel"),
        Err(Error::Snapshot)
    ));
    assert!(matches!(
        signer.verify_lazy(&signed, "first", "other"),
        Err(Error::Snapshot)
    ));
    let changed = signed.replace("authenticated", "modified");
    assert!(matches!(
        signer.verify_lazy(&changed, "first", "panel"),
        Err(Error::Checksum)
    ));
    assert!(matches!(signer.verify(&signed), Err(Error::Checksum)));
}

#[test]
fn livewire_limits_can_be_disabled_independently() {
    let calls = vec![json!({"method":"submit","params":[]}); 51];
    let deep = ["field"; 11].join(".");
    let payload = json!({"snapshot":"unparsed", "updates": {deep: 1}, "calls": calls});
    let bytes = serde_json::to_vec(&json!({"components": [payload, payload]})).unwrap();
    let mut limits = Limits::default().with(|limits| {
        limits.max_body_bytes = None;
        limits.max_components = None;
        limits.max_calls = None;
        limits.max_path_depth = None;
    });
    assert_eq!(UpdateRequest::parse(&bytes, &limits).unwrap().components.len(), 2);
    limits.max_calls = Some(51);
    assert!(UpdateRequest::parse(&bytes, &limits).is_ok());
    limits.max_components = Some(1);
    assert!(matches!(
        UpdateRequest::parse(&bytes, &limits),
        Err(Error::ComponentLimit)
    ));
}

#[test]
fn action_argument_keys_must_be_named_or_a_contiguous_list() {
    let parse = |params| {
        let wire = json!({"components":[{
            "snapshot":"unparsed", "updates":[], "calls":[{"method":"do_it", "params":params}]
        }]});
        UpdateRequest::parse(wire.to_string().as_bytes(), &Limits::default())
    };
    let request = parse(json!({"0": "a", "1": "b"})).unwrap();
    assert!(matches!(&request.components[0].calls[0].params,
        CallParams::Positional(values) if values == &[json!("a"), json!("b")]));
    assert!(matches!(parse(json!({"0": "a", "name": "b"})), Err(Error::Call)));
    assert!(matches!(parse(json!({"1": "a"})), Err(Error::Call)));
}

#[test]
fn small_payload_budget_does_not_count_update_protocol_framing() {
    let limits = oxwire_core::Limits::default().with(|limits| {
        limits.max_body_bytes = None;
        limits.max_container_entries = 2;
    });
    let empty = br#"{"_token":"csrf","components":[{"snapshot":"opaque","updates":{},"calls":[]}]}"#;
    assert!(oxwire_core::UpdateRequest::parse(empty, &limits).is_ok());
    let payload = br#"{"components":[{"snapshot":"opaque","updates":{"x":[1,2,3]},"calls":[]}]}"#;
    assert!(matches!(
        oxwire_core::UpdateRequest::parse(payload, &limits),
        Err(oxwire_core::Error::Limit)
    ));
    let params = br#"{"components":[{"snapshot":"opaque","updates":{},"calls":[{"method":"x","params":[1,2,3],"metadata":{}}]}]}"#;
    assert!(matches!(
        oxwire_core::UpdateRequest::parse(params, &limits),
        Err(oxwire_core::Error::Limit)
    ));
}

#[test]
fn update_framing_has_a_hard_budget_without_the_raw_cap() {
    let limits = Limits::default().with(|limits| {
        limits.max_body_bytes = None;
        limits.max_components = None;
        limits.max_calls = None;
    });
    let wide = format!(
        r#"{{"components":[{{"snapshot":"s","updates":{{}},"calls":[{{"method":"x","params":[],"metadata":{{"wide":[{}null]}}}}]}}]}}"#,
        "null,".repeat(65_536)
    );
    assert!(matches!(
        UpdateRequest::parse(wide.as_bytes(), &limits),
        Err(Error::Limit)
    ));
    let wrong = br#"{"components":{"anything":[]}}"#;
    assert!(matches!(
        UpdateRequest::parse(wrong, &limits),
        Err(Error::Malformed)
    ));
    let unknown = br#"{"extra":{"anything":[]},"components":[]}"#;
    assert!(matches!(
        UpdateRequest::parse(unknown, &limits),
        Err(Error::Malformed)
    ));
}

#[test]
fn rejects_bad_payload_roots_before_reading_children() {
    let limits = Limits::default().with(|limits| {
        limits.max_body_bytes = None;
        limits.max_container_entries = 0;
    });
    let invalid = [
        br#"{"components":[{"snapshot":"s","updates":"ignored","calls":[]}]}"#.as_slice(),
        br#"{"components":[{"snapshot":"s","updates":[null],"calls":[]}]}"#,
        br#"{"components":[{"snapshot":"s","updates":{},"calls":[{"method":"x","params":false}]}]}"#,
        br#"{"components":[{"snapshot":"s","updates":{},"calls":[{"method":"x","params":[],"metadata":[null]}]}]}"#,
    ];
    for bytes in invalid {
        assert!(matches!(
            UpdateRequest::parse(bytes, &limits),
            Err(Error::Malformed)
        ));
    }
    let valid = br#"{"components":[{"snapshot":"s","updates":[],"calls":[{"method":"x","params":[],"metadata":[]}]}]}"#;
    assert!(UpdateRequest::parse(valid, &limits).is_ok());
}

#[test]
fn root_injection_matches_livewire_on_browser_tolerated_attributes() {
    let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../../../conformance/native/root-attributes/cases.json"
    ))
    .unwrap();
    for case in cases {
        let input = case["input"].as_str().unwrap();
        let actual = splice_root(input, &[("wire:id", "example")]).unwrap();
        assert_eq!(actual, case["output"].as_str().unwrap(), "{input}");
    }
    let error = splice_root(
        "<section><div class='></div></section>",
        &[("wire:id", "example")],
    )
    .unwrap_err();
    assert!(matches!(error, Error::RootMarkup { ref tag, offset: 9 } if tag == "div"));
    assert_eq!(error.status(), 500);
}

#[test]
fn dehydrate_rejects_serde_json_reserved_map_keys() {
    // The strict snapshot reader never accepts these keys, so state that holds one fails at dehydrate
    // instead of at signing.
    for key in ["$serde_json::private::RawValue", "$serde_json::private::Number"] {
        let nested = BTreeMap::from([("rows".to_string(), BTreeMap::from([(key.to_string(), 1_u8)]))]);
        assert!(matches!(dehydrate(&nested), Err(Error::Dehydrate)), "{key}");
        let top = BTreeMap::from([(key.to_string(), 1_u8)]);
        assert!(matches!(dehydrate(&top), Err(Error::Dehydrate)), "{key}");
    }
    assert!(dehydrate(&BTreeMap::from([("$serde_json".to_string(), 1_u8)])).is_ok());
}
