#![no_main]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::LazyLock;

use hmac::{Hmac, Mac as _};
use libfuzzer_sys::fuzz_target;
use oxwire::{DerivedKeys, KeyPurpose, Limits, SnapshotKeys, UpdateRequest};
use serde_json::Value;
use sha2::Sha256;

static KEYS: LazyLock<SnapshotKeys> = LazyLock::new(|| SnapshotKeys::new(&[7; 32], &[]).unwrap());
static TEST_KEY: LazyLock<DerivedKeys> = LazyLock::new(|| DerivedKeys::new(&[7; 32]).unwrap());

fn exercise(signed: &str) {
    if let Ok(snapshot) = KEYS.verify(signed) {
        let _ = snapshot.hydrate::<BTreeMap<String, Value>>();
        let _ = snapshot.retained_children().count();
    }
}

fuzz_target!(|bytes: &[u8]| {
    let _ = UpdateRequest::parse(bytes, &Limits::default());
    let Ok(input) = std::str::from_utf8(bytes) else {
        return;
    };
    exercise(input);
    // Fuzz authenticated parsing too: a blind byte mutation normally stops at the MAC.
    // These are test keys, and this helper is never linked into the library.
    let mut mac = Hmac::<Sha256>::new_from_slice(TEST_KEY.get(KeyPurpose::Snapshot)).unwrap();
    let prefix = r#"{"memo":{"children":{},"id":"fixture","name":"fixture"},"data":"#;
    mac.update(prefix.as_bytes());
    mac.update(bytes);
    mac.update(b"}");
    let mut signed = format!("{prefix}{input},\"checksum\":\"");
    for byte in mac.finalize().into_bytes() {
        write!(signed, "{byte:02x}").unwrap();
    }
    signed.push_str("\"}");
    exercise(&signed);
});
