#![no_main]
//! Root-element attribute insertion and attribute escaping.
//!
//! Input: `html`, then optionally NUL and an attribute value.
//!
//! Checks:
//! - escaped attribute output never contains a raw `"`, `'`, `<`, `>` or a bare `&`, and unescapes exactly;
//! - a splice inserts exactly the escaped attributes at one position and leaves the template's bytes alone;
//! - a spliced root can't be spliced again with the same names in another case;
//! - the root tag is the same before and after insertion.

use libfuzzer_sys::fuzz_target;
use oxwire::{Error, escape_attribute, mount_html, root_tag, splice_root, update_html};
use oxwire_fuzz::assert_escaped;

fuzz_target!(|input: &str| {
    let (html, value) = input.split_once('\0').unwrap_or((input, "id"));
    let escaped = escape_attribute(value);
    assert_escaped(&escaped, value);

    let inserted = format!(r#" wire:id="{escaped}""#);
    if let Ok(output) = splice_root(html, &[("wire:id", value)]) {
        assert_eq!(output.len(), html.len() + inserted.len());
        // The rest of the template is untouched: removing the insertion gives the input back.
        let at = output
            .match_indices(&inserted)
            .map(|(at, _)| at)
            .find(|&at| {
                html.get(..at) == Some(&output[..at])
                    && html.get(at..) == Some(&output[at + inserted.len()..])
            })
            .expect("the attribute is inserted once, without changing the template");
        let tag = root_tag(html).expect("a spliced fragment has a root");
        assert!(output[..at].ends_with(tag));
        assert_eq!(root_tag(&output).ok(), Some(tag));
        assert!(matches!(
            splice_root(&output, &[("WIRE:ID", value)]),
            Err(Error::Attribute)
        ));
    }

    // Snapshots and names are attribute values too.
    if let Ok(output) = mount_html(html, value, &Default::default(), value, value) {
        assert!(output.contains(&format!(r#" wire:snapshot="{escaped}""#)));
        assert!(output.contains("wire:effects=\"[]\""));
    }
    if let Ok(output) = update_html(html, value, value) {
        assert!(output.contains(&format!(r#" wire:id="{escaped}" wire:name="{escaped}""#)));
    }
});
