use hmac::{Hmac, KeyInit as _, Mac as _};
use serde_json::{Value, json};
use sha2::Sha256;

use crate::{Error, json as strict};

/// Persisted value format version, included in deployment snapshot tokens.
///
/// ```
/// assert_eq!(oxwire_core::PERSISTED_FORMAT, 1);
/// ```
pub const PERSISTED_FORMAT: u8 = 1;
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;

/// Purpose-specific signer for server-side computed and session values.
/// Holds no keys usable for signing snapshots or uploads.
///
/// ```
/// let keys = oxwire_core::SnapshotKeys::new(&[7; 32], &[])?.persisted();
/// let value = serde_json::json!({"count": 2});
/// let sealed = keys.seal("counter", "draft", "counter.v1", &value)?;
/// assert_eq!(keys.open("counter", "draft", "counter.v1", &sealed), Some(value));
/// # Ok::<(), oxwire_core::Error>(())
/// ```
#[derive(Clone)]
pub struct PersistedKeys {
    pub(crate) current: [u8; 32],
    pub(crate) previous: Vec<[u8; 32]>,
}

impl PersistedKeys {
    /// Seal data to its logical storage domain, key and declared type.
    ///
    /// ~~~
    /// let keys = oxwire_core::SnapshotKeys::new(b"application key", &[])?.persisted();
    /// let payload = serde_json::json!({"sort": 4});
    /// let sealed = keys.seal("session", "lw1", "Sort", &payload)?;
    /// assert_eq!(keys.open("session", "lw1", "Sort", &sealed), Some(payload));
    /// # Ok::<(), oxwire_core::Error>(())
    /// ~~~
    pub fn seal(&self, domain: &str, key: &str, kind: &str, value: &Value) -> Result<Value, Error> {
        let payload = serde_json::to_string(value).map_err(|_| Error::Dehydrate)?;
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(Error::Limit);
        }
        let mut signer = mac(&self.current, domain, key, kind)?;
        signer.update(payload.as_bytes());
        let tag = crate::snapshot::hex(&signer.finalize().into_bytes());
        Ok(json!({"v": PERSISTED_FORMAT, "payload": payload, "tag": tag}))
    }

    /// Check the version and MAC before parsing any stored value. None is a
    /// stale or invalid entry, not a decoded null.
    ///
    /// ```
    /// let keys = oxwire_core::SnapshotKeys::new(&[7; 32], &[])?.persisted();
    /// let value = serde_json::json!({"count": 2});
    /// let sealed = keys.seal("counter", "draft", "counter.v1", &value)?;
    /// assert_eq!(keys.open("counter", "draft", "counter.v1", &sealed), Some(value));
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn open(&self, domain: &str, key: &str, kind: &str, sealed: &Value) -> Option<Value> {
        let sealed = sealed.as_object()?;
        if sealed.len() != 3 || sealed.get("v")?.as_u64()? != u64::from(PERSISTED_FORMAT) {
            return None;
        }
        let payload = sealed.get("payload")?.as_str()?;
        if payload.len() > MAX_PAYLOAD_BYTES {
            return None;
        }
        let tag = crate::snapshot::decode_tag(sealed.get("tag")?.as_str()?)?;
        let valid = std::iter::once(&self.current)
            .chain(&self.previous)
            .any(|secret| {
                let Ok(mut verifier) = mac(secret, domain, key, kind) else {
                    return false;
                };
                verifier.update(payload.as_bytes());
                verifier.verify_slice(&tag).is_ok()
            });
        if !valid {
            return None;
        }
        strict::parse(payload.as_bytes()).ok()
    }
}

fn mac(key: &[u8; 32], domain: &str, storage_key: &str, kind: &str) -> Result<Hmac<Sha256>, Error> {
    let mut mac = Hmac::new_from_slice(key).map_err(|_| Error::Dehydrate)?;
    let prefix =
        serde_json::to_vec(&(PERSISTED_FORMAT, domain, storage_key, kind)).map_err(|_| Error::Dehydrate)?;
    mac.update(&prefix);
    mac.update(b"\n");
    Ok(mac)
}
