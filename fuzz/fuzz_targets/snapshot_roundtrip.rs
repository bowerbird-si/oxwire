#![no_main]
//! Typed state through dehydrate, sign, the client's children splice, verify and hydrate.
//!
//! Checks:
//! - a valid snapshot round-trips to the same typed state;
//! - a client map of well-formed hints is accepted, and only selects signed kids with the same id;
//! - whatever the client splices in, or any single byte changed anywhere, a snapshot that still verifies
//!   carries exactly the signed memo and data.

use std::collections::BTreeMap;

use arbitrary::Arbitrary;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use libfuzzer_sys::fuzz_target;
use oxwire::{
    ChildDescriptor, ChildHint, Error, Memo, ParentLink, VerifiedSnapshot, dehydrate, encode_child_key,
};
use oxwire_fuzz::{KEYS, State, Text};
use serde_json::Value;

#[derive(Arbitrary, Debug)]
enum Splice {
    /// Hints built like the client builds them.
    Hints(Vec<(Text, Text, Text)>),
    /// Anything at all in place of the children object.
    Raw(String),
}

#[derive(Arbitrary, Debug)]
struct Input {
    state: State,
    id: Text,
    name: Text,
    kids: Vec<(Text, Text, Text, Text)>,
    parent: Option<(Text, Text)>,
    splice: Splice,
    mutation: Option<(u16, u8)>,
}

fn signed_parts(snapshot: &VerifiedSnapshot) -> (Value, Value) {
    (
        serde_json::to_value(snapshot.memo()).unwrap(),
        Value::Object(snapshot.encoded_data().clone()),
    )
}

fn holds_reserved_key(value: &Value) -> bool {
    match value {
        Value::Object(object) => object
            .iter()
            .any(|(key, value)| key.starts_with("$serde_json::private::") || holds_reserved_key(value)),
        Value::Array(values) => values.iter().any(holds_reserved_key),
        _ => false,
    }
}

fn assert_selects_signed_kids(snapshot: &VerifiedSnapshot) {
    for (key, kid) in snapshot.retained_children() {
        assert_eq!(&snapshot.memo().kids[key], kid);
        assert_eq!(snapshot.child_hints()[key].1, kid.id);
    }
}

fuzz_target!(|input: Input| {
    let data = match dehydrate(&input.state) {
        Ok(data) => data,
        Err(Error::UnsafeInteger(_)) => return,
        // A map key such as `$serde_json::private::RawValue` is refused at dehydrate: the strict reader never
        // accepts it in a snapshot.
        Err(Error::Dehydrate) if holds_reserved_key(&serde_json::to_value(&input.state).unwrap()) => return,
        Err(error) => panic!("dehydrate failed: {error:?}"),
    };
    let mut memo = Memo {
        id: input.id.as_str().to_owned(),
        name: input.name.as_str().to_owned(),
        kids: input
            .kids
            .iter()
            .map(|(key, id, name, tag)| {
                (
                    encode_child_key(key.as_str()),
                    ChildDescriptor {
                        id: id.as_str().into(),
                        name: name.as_str().into(),
                        tag: tag.as_str().into(),
                    },
                )
            })
            .collect(),
        parent: input
            .parent
            .as_ref()
            .map(|(id, key)| ParentLink(id.as_str().into(), key.as_str().into())),
        ..Memo::default()
    };
    // Exercise signed extension fields without changing the existing corpus input format.
    if !memo.kids.is_empty() {
        let registrations = memo
            .kids
            .iter()
            .map(|(key, kid)| (key.clone(), Value::String(format!("target:{}", kid.name))))
            .collect();
        memo.extra
            .insert("childRegistrations".into(), Value::Object(registrations));
    }
    // Exercise both arbitrary records and a valid carrier. Reuse the
    // existing mutation controls without changing the corpus input shape.
    static SLOT: std::sync::LazyLock<Vec<u8>> =
        std::sync::LazyLock::new(|| oxwire::fuzzing::marked_slot_record().unwrap());
    let mut slot = match &input.splice {
        Splice::Raw(raw) => raw.as_bytes().to_vec(),
        Splice::Hints(_) => SLOT.clone(),
    };
    if let Some((at, byte)) = input.mutation
        && !slot.is_empty()
    {
        let index = usize::from(at) % slot.len();
        slot[index] = byte;
    }
    memo.extra.insert(
        "slots".into(),
        serde_json::json!([{"name":"default", "marked": STANDARD.encode(slot)}]),
    );
    let signed = KEYS.sign(&memo, &BTreeMap::new(), &data).unwrap();
    let verified = KEYS.verify(&signed).unwrap();
    let slots = oxwire::fuzzing::restore_signed_slots(&verified);
    if input.mutation.is_none() && matches!(input.splice, Splice::Hints(_)) {
        slots.unwrap();
    }
    let mut restored: State = verified.hydrate().unwrap();
    restored.cache.clone_from(&input.state.cache);
    assert_eq!(restored, input.state, "a valid snapshot did not round-trip");
    let original = signed_parts(&verified);

    // The client replaces the first `{}` after `"children":` with its own map.
    let (head, rest) = signed.split_once(r#""children":{}"#).unwrap();
    let (hints, well_formed) = match &input.splice {
        Splice::Hints(hints) => {
            let map: BTreeMap<String, ChildHint> = hints
                .iter()
                .map(|(key, tag, id)| {
                    (
                        encode_child_key(key.as_str()),
                        ChildHint(encode_child_key(tag.as_str()), encode_child_key(id.as_str())),
                    )
                })
                .collect();
            (serde_json::to_string(&map).unwrap(), true)
        }
        Splice::Raw(raw) => (raw.clone(), false),
    };
    let spliced = format!(r#"{head}"children":{hints}{rest}"#);
    match KEYS.verify(&spliced) {
        Ok(snapshot) => {
            assert_eq!(
                signed_parts(&snapshot),
                original,
                "the splice changed signed state"
            );
            assert_selects_signed_kids(&snapshot);
        }
        Err(error) => assert!(!well_formed, "well-formed hints were refused: {error:?}"),
    }

    if let Some((at, byte)) = input.mutation {
        let mut bytes = signed.into_bytes();
        let at = usize::from(at) % bytes.len();
        bytes[at] = byte;
        if let Ok(mutated) = String::from_utf8(bytes)
            && let Ok(snapshot) = KEYS.verify(&mutated)
        {
            assert_eq!(
                signed_parts(&snapshot),
                original,
                "a changed byte changed signed state"
            );
            assert_selects_signed_kids(&snapshot);
        }
    }
});
