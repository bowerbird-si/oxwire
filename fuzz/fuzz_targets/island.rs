#![no_main]
//! Lazy-island grant shape, authentication and instance binding.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use libfuzzer_sys::fuzz_target;
use oxwire::{
    Memo,
    fuzzing::{decode_island_load, sign_island_load},
};
use oxwire_fuzz::KEYS;

fuzz_target!(|input: &str| {
    let memo = Memo {
        id: "original".into(),
        name: "panel".into(),
        ..Memo::default()
    };
    assert!(decode_island_load(&KEYS, &memo, input).is_err());
    let mount = STANDARD.encode(KEYS.sign_lazy(&memo.id, &memo.name, &Default::default()).unwrap());
    assert!(decode_island_load(&KEYS, &memo, &mount).is_err());

    let token = format!("{}-1", "f".repeat(64));
    let (name, token) = input.split_once('\n').unwrap_or((input, &token));
    if let Ok(encoded) = sign_island_load(&KEYS, &memo, name, token) {
        assert_eq!(
            decode_island_load(&KEYS, &memo, &encoded).unwrap(),
            (name.into(), token.into())
        );
        let other = Memo {
            id: "different".into(),
            ..memo.clone()
        };
        assert!(decode_island_load(&KEYS, &other, &encoded).is_err());
        let signed = STANDARD.decode(encoded).unwrap();
        let mut tampered = signed;
        for byte in tampered.iter_mut().take(1) {
            *byte ^= 1;
        }
        assert!(decode_island_load(&KEYS, &memo, &STANDARD.encode(tampered)).is_err());
    }
});
