#![no_main]
//! Lazy-load container decoding (`__lazyLoad`).
//!
//! Checks:
//! - arbitrary arguments are refused;
//! - a container signed for one instance loads only into that instance and component, with exactly its
//!   parameters, and any changed byte either fails or decodes to exactly the signed parameters.

use arbitrary::Arbitrary;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use libfuzzer_sys::fuzz_target;
use oxwire::Memo;
use oxwire::fuzzing::lazy_container;
use oxwire_fuzz::{Json, KEYS, Text, has_reserved_key};
use serde_json::{Map, Value};

#[derive(Arbitrary, Debug)]
struct Input {
    raw: String,
    props: Vec<(Text, Json)>,
    page: bool,
    id: Text,
    name: Text,
    target_id: Option<Text>,
    target_name: Option<Text>,
    mutation: Option<(u16, u8)>,
}

fn memo(id: &str, name: &str) -> Memo {
    Memo {
        id: id.into(),
        name: name.into(),
        ..Memo::default()
    }
}

fuzz_target!(|input: Input| {
    let (id, name) = (input.id.as_str(), input.name.as_str());
    assert!(
        lazy_container(&KEYS, &input.raw, &memo(id, name)).is_err(),
        "an unsigned container loaded"
    );

    let props: Map<String, Value> = input
        .props
        .iter()
        .map(|(k, v)| (k.as_str().to_owned(), v.value()))
        .collect();
    let params = Map::from_iter([
        ("props".to_owned(), Value::Object(props.clone())),
        ("page".to_owned(), Value::Bool(input.page)),
    ]);
    let argument = STANDARD.encode(KEYS.sign_lazy(id, name, &params).unwrap());
    let target_id = input.target_id.as_ref().map_or(id, Text::as_str);
    let target_name = input.target_name.as_ref().map_or(name, Text::as_str);
    match lazy_container(&KEYS, &argument, &memo(target_id, target_name)) {
        Ok(loaded) => {
            assert!(
                target_id == id && target_name == name,
                "a container loaded into another instance"
            );
            assert_eq!(loaded, (props.clone(), input.page));
        }
        Err(_) => assert!(
            target_id != id || target_name != name || has_reserved_key(&Value::Object(props.clone())),
            "a valid container was refused"
        ),
    }

    if let Some((at, byte)) = input.mutation {
        let mut bytes = argument.into_bytes();
        let at = usize::from(at) % bytes.len();
        bytes[at] = byte;
        if let Ok(mutated) = String::from_utf8(bytes)
            && let Ok(loaded) = lazy_container(&KEYS, &mutated, &memo(id, name))
        {
            assert_eq!(
                loaded,
                (props, input.page),
                "a changed container decoded differently"
            );
        }
    }
});
