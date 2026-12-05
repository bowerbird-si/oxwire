#![no_main]
//! Property-path updates through the generated write policies.
//!
//! Input: lines in pairs, `path` then a JSON value (anything that isn't JSON is sent as a string).
//! Line 0 may be `fresh` to start without the optional profile and with empty rows.
//!
//! Checks after every write:
//! - a refused write leaves the whole state unchanged (no half-applied merge);
//! - a path the policy reports as locked is always refused;
//! - no locked, model, upload or skipped field changes; appended rows and map entries hold defaults;
//! - the resulting state still signs, verifies and hydrates back to itself.

use libfuzzer_sys::fuzz_target;
use oxwire::{Error, Memo, Path, Wire, dehydrate};
use oxwire_fuzz::{KEYS, State};
use serde_json::Value;

fuzz_target!(|input: &str| {
    let mut lines = input.split('\n').peekable();
    let mut state = State::sample();
    if lines.peek() == Some(&"fresh") {
        lines.next();
        state.profile = None;
        state.rows.clear();
    }
    let mut steps = 0;
    while let Some(path) = lines.next() {
        steps += 1;
        if steps > 16 {
            break;
        }
        let value = lines.next().unwrap_or("");
        let Ok(path) = Path::parse(path) else {
            continue;
        };
        let value = serde_json::from_str(value).unwrap_or_else(|_| Value::String(value.to_owned()));
        let before = state.clone();
        let locked = State::locked(&path);
        match state.set(&path, value) {
            Ok(()) => assert!(!locked, "a locked path was written"),
            Err(_) => assert_eq!(state, before, "a refused write changed the state"),
        }
        state.assert_protected_since(&before);
    }

    match dehydrate(&state) {
        Ok(data) => {
            let signed = KEYS.sign(&Memo::default(), &Default::default(), &data).unwrap();
            let mut restored: State = KEYS.verify(&signed).unwrap().hydrate().unwrap();
            restored.cache.clone_from(&state.cache);
            assert_eq!(restored, state, "a valid snapshot did not round-trip");
        }
        // Wide integers need #[wire(as_string)]; dehydration refuses them instead of rounding.
        Err(Error::UnsafeInteger(_)) => {}
        Err(error) => panic!("dehydrate failed: {error:?}"),
    }
});
