#![no_main]
//! Module route name decoding (`/oxwire/js/{name}.js`, `/oxwire/css/{name}.css`).
//!
//! Checks:
//! - a decoded name is a valid component name, and encodes back to exactly the request's name;
//! - so nothing path-like (`/`, `\`, `..`, `%`) ever reaches the manifest lookup;
//! - every valid component name survives encoding and decoding.

use libfuzzer_sys::fuzz_target;
use oxwire::fuzzing::{decode_module_name, encode_module_name};

// The rule the component macro applies to names (kebab-case segments joined by `.`, `:` or `::`).
fn valid_name(input: &str) -> bool {
    encode_module_name(input).len() <= 250
        && input.replace("::", ":").split(['.', ':']).all(|word| {
            word.split('-').all(|segment| {
                !segment.is_empty()
                    && segment
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            })
        })
}

fuzz_target!(|input: &str| {
    if let Some(name) = decode_module_name(input) {
        assert!(valid_name(&name), "decoded an invalid component name {name:?}");
        assert_eq!(encode_module_name(&name), input);
        assert!(!name.contains(['/', '\\', '%']) && !name.contains(".."));
    }
    if valid_name(input) {
        assert_eq!(
            decode_module_name(&encode_module_name(input)).as_deref(),
            Some(input)
        );
    }
});
