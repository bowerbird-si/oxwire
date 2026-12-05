#![no_main]

use libfuzzer_sys::fuzz_target;
use oxwire::{Error, splice_root};

fuzz_target!(|input: &str| {
    let (html, value) = input.split_once('\0').unwrap_or((input, "id"));
    if let Ok(output) = splice_root(html, &[("wire:id", value)]) {
        assert!(output.len() > html.len());
        assert!(matches!(
            splice_root(&output, &[("WIRE:ID", value)]),
            Err(Error::Attribute)
        ));
    }
});
