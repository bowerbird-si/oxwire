#![no_main]
//! Upload handles, client file names, the SVG sniffer and preview types.
//!
//! Checks:
//! - a parsed handle is canonical: a 40-character id, a decimal expiry without padding, a 64-character tag;
//! - a handle verifies only exactly as issued, in its own scope (purpose, component, instance, field,
//!   session) and before it expires;
//! - an accepted client file name can't break out of its quoted multipart `filename` parameter;
//! - previews are allowed only for configured types.

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use oxwire::UploadConfig;
use oxwire::fuzzing::{
    UploadScope, looks_like_svg, multipart_head, parse_upload_handle, preview_allowed, upload_handle,
    valid_client_name, verify_upload_handle,
};
use oxwire_fuzz::{KEYS, Text};

#[derive(Arbitrary, Debug)]
struct Input {
    raw: String,
    scope: [Text; 5],
    other: Option<(u8, Text)>,
    id: [u8; 40],
    expires: u64,
    now: u64,
    edit: Option<(u16, u8)>,
    name: String,
    first: Vec<u8>,
    extension: Option<Text>,
}

fn scope(parts: &[String; 5]) -> UploadScope<'_> {
    UploadScope {
        purpose: &parts[0],
        component: &parts[1],
        instance: &parts[2],
        field: &parts[3],
        session: &parts[4],
    }
}

fuzz_target!(|input: Input| {
    if let Ok((id, expires, tag)) = parse_upload_handle(&input.raw) {
        assert_eq!(input.raw, format!("{id}.{expires}.{tag}"));
        assert!(id.len() == 40 && id.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_eq!(tag.len(), 64);
    }

    let issued_scope: [String; 5] = input.scope.clone().map(|t| t.as_str().to_owned());
    let mut checked_scope = issued_scope.clone();
    if let Some((which, value)) = &input.other {
        checked_scope[usize::from(*which) % 5] = value.as_str().to_owned();
    }
    let unforged = verify_upload_handle(&KEYS, &scope(&checked_scope), &input.raw, input.now);
    assert!(unforged.is_err(), "an unsigned handle verified");

    let id: String = input.id.iter().map(|b| char::from(b'a' + b % 26)).collect();
    let issued = upload_handle(&KEYS, &scope(&issued_scope), &id, input.expires).unwrap();
    let mut token = issued.clone().into_bytes();
    if let Some((at, byte)) = input.edit {
        let at = usize::from(at) % token.len();
        token[at] = byte;
    }
    if let Ok(token) = String::from_utf8(token)
        && let Ok(verified) = verify_upload_handle(&KEYS, &scope(&checked_scope), &token, input.now)
    {
        assert_eq!(token, issued, "a changed handle verified");
        assert_eq!(checked_scope, issued_scope, "a handle verified in another scope");
        assert!(input.now < input.expires, "an expired handle verified");
        assert_eq!(verified, id);
    }

    if valid_client_name(&input.name) {
        let head = multipart_head("boundary", &input.name);
        assert_eq!(head.matches("\r\n").count(), 3, "a name added a header line");
        let (_, quoted) = head.split_once("filename=\"").unwrap();
        assert_eq!(
            quoted.split_once('"').unwrap().0,
            input.name,
            "a name left its quotes"
        );
    }

    if looks_like_svg(&input.first) {
        let mut marked = "\u{feff}".as_bytes().to_vec();
        marked.extend_from_slice(&input.first);
        assert!(looks_like_svg(&marked));
    }
    let config = UploadConfig::default();
    let extension = input.extension.as_ref().map(Text::as_str);
    if preview_allowed(&config, extension) {
        let ext = extension.unwrap().to_ascii_lowercase();
        assert!(config.preview_mimes.contains(&ext) || ext == "jpg" || ext == "jpeg");
    }
});
