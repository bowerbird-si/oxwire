#![no_main]
//! Snapshot verification, the update envelope, and tuple decoding behind the MAC.
//!
//! The input is tried three ways: as an update request body, as a whole snapshot string, and as the `data`
//! object of a snapshot signed with the fuzz key (a blind mutation otherwise stops at the MAC).
//!
//! Checks:
//! - parsing and hydration never panic;
//! - a typed hydration re-encodes, and the re-encoded state hydrates to the same value;
//! - retained children are always signed kids with the same id.

use std::collections::BTreeMap;

use libfuzzer_sys::fuzz_target;
use oxwire::{Error, Limits, Memo, UpdateRequest, Wire, dehydrate};
use oxwire_fuzz::{KEYS, State, sign_raw};
use serde_json::Value;

fn roundtrip<T: Wire + PartialEq + std::fmt::Debug>(state: &T) {
    let signed = match dehydrate(state) {
        Ok(data) => KEYS.sign(&Memo::default(), &Default::default(), &data).unwrap(),
        Err(Error::UnsafeInteger(_)) => return,
        Err(error) => panic!("a hydrated state did not dehydrate: {error:?}"),
    };
    let first: T = KEYS.verify(&signed).unwrap().hydrate().unwrap();
    assert_eq!(&first, state, "a valid snapshot did not round-trip");
    let again = dehydrate(&first).unwrap();
    let second: T = KEYS
        .verify(&KEYS.sign(&Memo::default(), &Default::default(), &again).unwrap())
        .unwrap()
        .hydrate()
        .unwrap();
    assert_eq!(first, second);
}

fn exercise(signed: &str) {
    let Ok(snapshot) = KEYS.verify(signed) else {
        return;
    };
    let _ = snapshot.hydrate::<BTreeMap<String, Value>>();
    for (key, kid) in snapshot.retained_children() {
        let signed = &snapshot.memo().kids[key];
        assert_eq!(signed, kid);
        assert_eq!(snapshot.child_hints()[key].1, kid.id);
    }
    if let Ok(state) = snapshot.hydrate::<State>() {
        roundtrip(&state);
    }
}

fuzz_target!(|bytes: &[u8]| {
    let _ = UpdateRequest::parse(bytes, &Limits::default());
    if let Ok(input) = std::str::from_utf8(bytes) {
        exercise(input);
    }
    if let Some(signed) = sign_raw(r#""id":"fixture","name":"fixture""#, bytes) {
        exercise(&signed);
    }
});
