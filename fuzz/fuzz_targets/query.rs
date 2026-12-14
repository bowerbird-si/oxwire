#![no_main]
//! HTTP query string parsing (`url::component_query`, `url::literal_query`, `url::decode`).
//!
//! Checks:
//! - nothing panics on arbitrary query strings, nested bracket paths, duplicate keys, or JSON payloads;
//! - `max_string_bytes` returns an empty result whenever the raw query exceeds the byte limit;
//! - pair count never exceeds 1,000, nesting depth never exceeds 10, and every nested container
//!   obeys `max_container_entries`;
//! - top-level component query keys are never empty and contain no leading space, space, or dot;
//! - in normal-request mode, leaf strings are trimmed and empty strings become `Null`.

use axum::http::Uri;
use libfuzzer_sys::fuzz_target;
use oxwire::Limits;
use oxwire::fuzzing::{component_query, decode_query_value, literal_query};
use serde_json::Value;

fn build_uri(data: &[u8]) -> Option<Uri> {
    if let Ok(text) = std::str::from_utf8(data)
        && !text.contains('#')
        && let Ok(uri) = format!("/page?{text}").parse::<Uri>()
    {
        return Some(uri);
    }
    let mut encoded = String::with_capacity(6 + data.len());
    encoded.push_str("/page?");
    for &b in data {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'&' | b'=' | b'+') {
            encoded.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{b:02X}");
        }
    }
    encoded.parse::<Uri>().ok()
}

fn check_value(value: &Value, depth: usize, max_entries: usize, normal_request: bool, limits: &Limits) {
    assert!(depth <= 11, "query nesting depth exceeded bound: {depth}");
    match value {
        Value::Object(map) => {
            assert!(
                map.len() <= max_entries,
                "object container exceeded max_container_entries ({} > {max_entries})",
                map.len()
            );
            for child in map.values() {
                check_value(child, depth + 1, max_entries, normal_request, limits);
            }
        }
        Value::Array(items) => {
            assert!(
                items.len() <= max_entries,
                "array container exceeded max_container_entries ({} > {max_entries})",
                items.len()
            );
            for child in items {
                check_value(child, depth + 1, max_entries, normal_request, limits);
            }
        }
        Value::String(text) => {
            if normal_request {
                assert!(!text.is_empty(), "normal_request produced empty string leaf");
                assert_eq!(text.trim(), text, "normal_request left untrimmed whitespace");
            }
            let _ = decode_query_value(Value::String(text.clone()), limits);
        }
        Value::Null => {}
        other => panic!("unexpected query leaf value: {other:?}"),
    }
}

fn exercise(uri: &Uri, limits: &Limits) {
    let raw_len = uri.query().map_or(0, str::len);
    let literal = literal_query(uri, limits);
    assert!(literal.len() <= 1_000);
    if raw_len > limits.max_string_bytes {
        assert!(literal.is_empty());
    }

    for normal_request in [false, true] {
        let parsed = component_query(uri, normal_request, limits);
        assert!(parsed.len() <= 1_000);
        if raw_len > limits.max_string_bytes {
            assert!(parsed.is_empty());
        }
        for (key, value) in &parsed {
            assert!(!key.is_empty(), "empty top-level query key");
            assert!(
                !key.contains([' ', '.']),
                "unnormalized top-level query key: {key:?}"
            );
            check_value(value, 1, limits.max_container_entries, normal_request, limits);
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Some(uri) = build_uri(data) else {
        return;
    };
    exercise(&uri, &Limits::default());

    let tight = Limits::default().with(|limits| {
        limits.max_string_bytes = 64;
        limits.max_container_entries = 4;
    });
    exercise(&uri, &tight);
});
