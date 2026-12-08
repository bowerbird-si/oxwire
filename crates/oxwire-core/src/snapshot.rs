use std::collections::BTreeMap;
use std::fmt::Write as _;

use hkdf::Hkdf;
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};

use crate::{ChildDescriptor, ChildHint, Error, Memo, Wire, json, transport};

const PREFIX: &str = r#"{"memo":{"children":{"#;
const SUFFIX: &str = r#","checksum":""#;
type Mac = Hmac<Sha256>;

#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
/// Independently derived keys available to Oxwire features.
///
/// ```
/// let purpose = oxwire_core::KeyPurpose::Snapshot;
/// ```
pub enum KeyPurpose {
    /// Signed component snapshots.
    Snapshot,
    /// Session bindings.
    Bind,
    /// Temporary upload handles.
    Upload,
    /// Lazy-mount containers.
    Lazy,
    /// Child attestations.
    Child,
    /// Per-session binding secret initialization.
    BindSeed,
    /// Type-scoped server persistence envelopes.
    Persisted,
}

/// Per-purpose keys derived from one application key. Not printable.
///
/// ```
/// let keys = oxwire_core::DerivedKeys::new(&[7; 32])?;
/// # Ok::<(), oxwire_core::Error>(())
/// ```
pub struct DerivedKeys([[u8; 32]; 7]);

impl DerivedKeys {
    /// Derive the Oxwire keys from the already-decoded application key bytes.
    ///
    /// ```
    /// let keys = oxwire_core::DerivedKeys::new(&[1; 32])?;
    /// assert_ne!(keys.get(oxwire_core::KeyPurpose::Snapshot), keys.get(oxwire_core::KeyPurpose::Lazy));
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn new(app_key: &[u8]) -> Result<Self, Error> {
        let hkdf = Hkdf::<Sha256>::new(Some(b"oxwire"), app_key);
        let mut keys = [[0; 32]; 7];
        for (key, label) in keys.iter_mut().zip([
            b"oxwire/snapshot/v1".as_slice(),
            b"oxwire/bind/v1",
            b"oxwire/upload/v1",
            b"oxwire/lazy/v1",
            b"oxwire/child/v1",
            b"oxwire/bind-seed/v1",
            b"oxwire/persisted/v1",
        ]) {
            hkdf.expand(label, key).map_err(|_| Error::Dehydrate)?;
        }
        Ok(Self(keys))
    }

    /// Borrow the key reserved for one protocol purpose.
    ///
    /// ```
    /// let keys = oxwire_core::DerivedKeys::new(&[7; 32])?;
    /// assert_eq!(keys.get(oxwire_core::KeyPurpose::Snapshot).len(), 32);
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn get(&self, purpose: KeyPurpose) -> &[u8; 32] {
        &self.0[match purpose {
            KeyPurpose::Snapshot => 0,
            KeyPurpose::Bind => 1,
            KeyPurpose::Upload => 2,
            KeyPurpose::Lazy => 3,
            KeyPurpose::Child => 4,
            KeyPurpose::BindSeed => 5,
            KeyPurpose::Persisted => 6,
        }]
    }
}

/// Snapshot signer and verifier. Signing always uses the current key.
///
/// ```
/// use oxwire_core::{Memo, SnapshotKeys};
/// let keys = SnapshotKeys::new(&[7; 32], &[])?;
/// let memo = Memo { name: "counter".into(), ..Memo::default() };
/// let data = [("count".into(), serde_json::json!(2))].into_iter().collect();
/// let signed = keys.sign(&memo, &Default::default(), &data)?;
/// assert!(keys.verify(&signed).is_ok());
/// # Ok::<(), oxwire_core::Error>(())
/// ```
pub struct SnapshotKeys {
    current: DerivedKeys,
    previous: Vec<DerivedKeys>,
}

impl SnapshotKeys {
    /// Derive snapshot keys once from current and previous application key bytes.
    ///
    /// ```
    /// let keys = oxwire_core::SnapshotKeys::new(&[7; 32], &[&[6; 32]])?;
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn new(current: &[u8], previous: &[&[u8]]) -> Result<Self, Error> {
        Ok(Self {
            current: DerivedKeys::new(current)?,
            previous: previous
                .iter()
                .map(|key| DerivedKeys::new(key))
                .collect::<Result<_, _>>()?,
        })
    }

    /// Extract only the independent server-persistence key material.
    ///
    /// ```
    /// let keys = oxwire_core::SnapshotKeys::new(&[7; 32], &[])?;
    /// let session_keys = keys.persisted();
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn persisted(&self) -> crate::PersistedKeys {
        crate::PersistedKeys {
            current: *self.current.get(KeyPurpose::Persisted),
            previous: self
                .previous
                .iter()
                .map(|keys| *keys.get(KeyPurpose::Persisted))
                .collect(),
        }
    }

    /// Sign a memo and dehydrated state. The browser may replace only the first children object.
    ///
    /// ```
    /// use oxwire_core::{Memo, SnapshotKeys};
    /// let keys = SnapshotKeys::new(&[7; 32], &[])?;
    /// let signed = keys.sign(&Memo::default(), &Default::default(), &Default::default())?;
    /// assert!(keys.verify(&signed).is_ok());
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn sign(
        &self,
        memo: &Memo,
        children: &BTreeMap<String, ChildHint>,
        data: &Map<String, Value>,
    ) -> Result<String, Error> {
        if !valid_hints(children) || memo.extra.contains_key("children") {
            return Err(Error::Dehydrate);
        }
        let memo = write_json(memo)?;
        let data = crate::php_json::data(data)?;
        let children = write_json(children)?;
        let rest = memo.strip_prefix('{').ok_or(Error::Dehydrate)?;
        // Memo always has typed fields. Verify the serializer didn't emit duplicate extra keys.
        let tail = format!(",{rest},\"data\":{data}}}");
        let mut mac = mac(&self.current)?;
        mac.update(PREFIX.as_bytes());
        mac.update(b"}");
        mac.update(tail.as_bytes());
        let signed = format!("{PREFIX}}}{tail}");
        json::parse(signed.as_bytes()).map_err(|_| Error::Dehydrate)?;
        let tag = hex(&mac.finalize().into_bytes());
        let children = children.strip_prefix('{').ok_or(Error::Dehydrate)?;
        Ok(format!(
            "{PREFIX}{children}{tail_no_end}{SUFFIX}{tag}\"}}",
            tail_no_end = &tail[..tail.len() - 1]
        ))
    }

    /// Verify the original bytes before parsing the signed state or unsigned child hints.
    ///
    /// At the HTTP boundary first check the request size and failure quota.
    ///
    /// ```
    /// use oxwire_core::{Memo, SnapshotKeys};
    /// let keys = SnapshotKeys::new(&[7; 32], &[])?;
    /// let memo = Memo { name: "counter".into(), ..Memo::default() };
    /// let data = [("count".into(), serde_json::json!(2))].into_iter().collect();
    /// let signed = keys.sign(&memo, &Default::default(), &data)?;
    /// assert_eq!(keys.verify(&signed)?.memo().name, "counter");
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn verify(&self, snapshot: &str) -> Result<VerifiedSnapshot, Error> {
        let suffix_len = SUFFIX.len() + 64 + 2;
        let (body, suffix) = snapshot
            .split_at_checked(snapshot.len().saturating_sub(suffix_len))
            .ok_or(Error::Checksum)?;
        let tag = suffix
            .strip_prefix(SUFFIX)
            .and_then(|s| s.strip_suffix("\"}"))
            .and_then(decode_tag)
            .ok_or(Error::Checksum)?;
        let start = body.strip_prefix(PREFIX).ok_or(Error::Checksum)?;
        // Livewire v4.4.11, js/component.js, MIT: match the first } just like /"children":\{[^}]*\}/.
        let (hints, tail) = start.split_once('}').ok_or(Error::Checksum)?;
        let ok = std::iter::once(&self.current).chain(&self.previous).any(|key| {
            let Ok(mut mac) = mac(key) else {
                return false;
            };
            mac.update(PREFIX.as_bytes());
            mac.update(b"}");
            mac.update(tail.as_bytes());
            mac.update(b"}");
            mac.verify_slice(&tag).is_ok()
        });
        if !ok {
            return Err(Error::Checksum);
        }

        let trusted = format!("{PREFIX}}}{tail}}}");
        let Value::Object(mut snapshot) = json::parse(trusted.as_bytes()).map_err(|_| Error::Snapshot)?
        else {
            return Err(Error::Snapshot);
        };
        let Some(Value::Object(mut memo)) = snapshot.remove("memo") else {
            return Err(Error::Snapshot);
        };
        let Some(Value::Object(data)) = snapshot.remove("data") else {
            return Err(Error::Snapshot);
        };
        if !snapshot.is_empty() || memo.remove("children") != Some(Value::Object(Map::new())) {
            return Err(Error::Snapshot);
        }
        let hints = format!("{{{hints}}}");
        let children = serde_json::from_value(json::parse(hints.as_bytes()).map_err(|_| Error::Snapshot)?)
            .map_err(|_| Error::Snapshot)?;
        if !valid_hints(&children) {
            return Err(Error::Snapshot);
        }
        let memo = serde_json::from_value(Value::Object(memo)).map_err(|_| Error::Snapshot)?;
        Ok(VerifiedSnapshot { memo, children, data })
    }
    /// Derive the same binding secret for concurrent readers of one established session.
    ///
    /// The seed must include the session ID and its current CSRF token. Persist
    /// the secret in the session so ID and CSRF rotation do not change it.
    ///
    /// ```
    /// let keys = oxwire_core::SnapshotKeys::new(&[1; 32], &[])?;
    /// assert_eq!(keys.binding_secret(b"id:token")?, keys.binding_secret(b"id:token")?);
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn binding_secret(&self, seed: &[u8]) -> Result<String, Error> {
        sign_scope(&self.current, KeyPurpose::BindSeed, seed)
    }

    /// Sign a session binding scope with the dedicated binding key.
    ///
    /// ```
    /// let keys = oxwire_core::SnapshotKeys::new(&[1; 32], &[])?;
    /// let tag = keys.sign_binding(b"binding scope")?;
    /// assert!(keys.verify_binding(b"binding scope", &tag));
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn sign_binding(&self, scope: &[u8]) -> Result<String, Error> {
        sign_scope(&self.current, KeyPurpose::Bind, scope)
    }

    /// Compare a binding MAC in constant time against current and previous keys.
    ///
    /// ```
    /// let keys = oxwire_core::SnapshotKeys::new(&[1; 32], &[])?;
    /// let tag = keys.sign_binding(b"original")?;
    /// assert!(!keys.verify_binding(b"different", &tag));
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn verify_binding(&self, scope: &[u8], tag: &str) -> bool {
        self.verify_scope(KeyPurpose::Bind, scope, tag)
    }

    /// Sign a temporary upload reference with an application-supplied scope.
    ///
    /// The scope must cover the purpose, session, component instance, field and expiry.
    ///
    /// ```
    /// let keys = oxwire_core::SnapshotKeys::new(&[7; 32], &[])?;
    /// let tag = keys.sign_upload(b"server-encoded upload context")?;
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn sign_upload(&self, scope: &[u8]) -> Result<String, Error> {
        sign_scope(&self.current, KeyPurpose::Upload, scope)
    }

    /// Verify a full-length upload MAC against the current and previous keys.
    ///
    /// ```
    /// let keys = oxwire_core::SnapshotKeys::new(&[7; 32], &[])?;
    /// let scope = b"server-encoded upload context";
    /// let tag = keys.sign_upload(scope)?;
    /// assert!(keys.verify_upload(scope, &tag));
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn verify_upload(&self, scope: &[u8], tag: &str) -> bool {
        self.verify_scope(KeyPurpose::Upload, scope, tag)
    }

    fn verify_scope(&self, purpose: KeyPurpose, scope: &[u8], tag: &str) -> bool {
        let Some(tag) = decode_tag(tag) else { return false };
        std::iter::once(&self.current).chain(&self.previous).any(|keys| {
            let Ok(mut mac) = Mac::new_from_slice(keys.get(purpose)) else {
                return false;
            };
            mac.update(scope);
            mac.verify_slice(&tag).is_ok()
        })
    }

    /// Sign a throwaway lazy-mount container for one target instance and type.
    ///
    /// ```
    /// let keys = oxwire_core::SnapshotKeys::new(&[1; 32], &[])?;
    /// let token = keys.sign_lazy("instance", "widget", &Default::default())?;
    /// assert!(keys.verify_lazy(&token, "instance", "widget").is_ok());
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn sign_lazy(&self, id: &str, name: &str, params: &Map<String, Value>) -> Result<String, Error> {
        // Livewire v4.4.11, SupportLazyLoading (MIT). Oxwire uses a
        // separate key and binds the container to the exact instance.
        let body = write_json(&serde_json::json!({"id": id, "name": name, "params": params}))?;
        let mut mac = lazy_mac(&self.current)?;
        mac.update(body.as_bytes());
        Ok(format!("{body}.{}", hex(&mac.finalize().into_bytes())))
    }

    /// Verify a lazy container against the target ID and registered type.
    ///
    /// Callers must also verify the component snapshot and check that its
    /// signed `lazyLoaded` field is still false.
    ///
    /// ```
    /// let keys = oxwire_core::SnapshotKeys::new(&[7; 32], &[])?;
    /// let token = keys.sign_lazy("counter-1", "counter", &Default::default())?;
    /// assert!(keys.verify_lazy(&token, "counter-1", "counter")?.is_empty());
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn verify_lazy(&self, container: &str, id: &str, name: &str) -> Result<Map<String, Value>, Error> {
        let (body, tag) = container.rsplit_once('.').ok_or(Error::Checksum)?;
        let tag = decode_tag(tag).ok_or(Error::Checksum)?;
        let valid = std::iter::once(&self.current).chain(&self.previous).any(|keys| {
            let Ok(mut mac) = lazy_mac(keys) else {
                return false;
            };
            mac.update(body.as_bytes());
            mac.verify_slice(&tag).is_ok()
        });
        if !valid {
            return Err(Error::Checksum);
        }
        let Value::Object(mut payload) = json::parse(body.as_bytes()).map_err(|_| Error::Snapshot)? else {
            return Err(Error::Snapshot);
        };
        if payload.shift_remove("id").as_ref().and_then(Value::as_str) != Some(id)
            || payload.shift_remove("name").as_ref().and_then(Value::as_str) != Some(name)
        {
            return Err(Error::Snapshot);
        }
        match payload.shift_remove("params") {
            Some(Value::Object(params)) if payload.is_empty() => Ok(params),
            _ => Err(Error::Snapshot),
        }
    }
}

fn sign_scope(keys: &DerivedKeys, purpose: KeyPurpose, scope: &[u8]) -> Result<String, Error> {
    let mut mac = Mac::new_from_slice(keys.get(purpose)).map_err(|_| Error::Dehydrate)?;
    mac.update(scope);
    Ok(hex(&mac.finalize().into_bytes()))
}

fn write_json(value: &impl serde::Serialize) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|_| Error::Dehydrate)
}

fn mac(key: &DerivedKeys) -> Result<Mac, Error> {
    Mac::new_from_slice(key.get(KeyPurpose::Snapshot)).map_err(|_| Error::Dehydrate)
}

fn lazy_mac(key: &DerivedKeys) -> Result<Mac, Error> {
    Mac::new_from_slice(key.get(KeyPurpose::Lazy)).map_err(|_| Error::Dehydrate)
}

// Only the lowercase hex Oxwire writes, as Livewire's `hash_equals` on the hex string. Accepting
// uppercase too would give every signed value a second spelling.
pub(crate) fn decode_tag(input: &str) -> Option<[u8; 32]> {
    fn digit(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    }
    if input.len() != 64 {
        return None;
    }
    let mut tag = [0; 32];
    for (out, pair) in tag.iter_mut().zip(input.as_bytes().as_chunks::<2>().0) {
        *out = digit(pair[0])? * 16 + digit(pair[1])?;
    }
    Some(tag)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(result, "{b:02x}");
    }
    result
}

fn safe_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

fn valid_hints(hints: &BTreeMap<String, ChildHint>) -> bool {
    hints
        .iter()
        .all(|(key, ChildHint(tag, id))| safe_key(key) && safe_key(tag) && safe_key(id))
}

/// Make a child key safe for the client's regex and replacement-string syntax.
///
/// ```
/// assert_eq!(oxwire_core::encode_child_key("row:1"), "row:1");
/// assert!(oxwire_core::encode_child_key("}$").starts_with("k-"));
/// ```
pub fn encode_child_key(key: &str) -> String {
    if safe_key(key) {
        key.to_owned()
    } else {
        format!("k-{}", hex(&Sha256::digest(key)))
    }
}

/// A snapshot whose signed state has passed MAC and duplicate-key validation.
///
/// ```
/// use oxwire_core::{Memo, SnapshotKeys};
/// let keys = SnapshotKeys::new(&[7; 32], &[])?;
/// let memo = Memo { name: "counter".into(), ..Memo::default() };
/// let data = [("count".into(), serde_json::json!(2))].into_iter().collect();
/// let signed = keys.sign(&memo, &Default::default(), &data)?;
/// let verified = keys.verify(&signed)?;
/// assert_eq!(verified.memo().name, "counter");
/// # Ok::<(), oxwire_core::Error>(())
/// ```
#[derive(Debug)]
pub struct VerifiedSnapshot {
    memo: Memo,
    children: BTreeMap<String, ChildHint>,
    data: Map<String, Value>,
}

impl VerifiedSnapshot {
    /// Borrow the signed instance metadata.
    ///
    /// ```
    /// use oxwire_core::{Memo, SnapshotKeys};
    /// let keys = SnapshotKeys::new(&[7; 32], &[])?;
    /// let memo = Memo { name: "counter".into(), ..Memo::default() };
    /// let data = [("count".into(), serde_json::json!(2))].into_iter().collect();
    /// let signed = keys.sign(&memo, &Default::default(), &data)?;
    /// let verified = keys.verify(&signed)?;
    /// assert_eq!(verified.memo().name, "counter");
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn memo(&self) -> &Memo {
        &self.memo
    }

    /// Borrow the untrusted client map. Never use its tags for rendering.
    ///
    /// ```
    /// use oxwire_core::{Memo, SnapshotKeys};
    /// let keys = SnapshotKeys::new(&[7; 32], &[])?;
    /// let memo = Memo { name: "counter".into(), ..Memo::default() };
    /// let data = [("count".into(), serde_json::json!(2))].into_iter().collect();
    /// let signed = keys.sign(&memo, &Default::default(), &data)?;
    /// let verified = keys.verify(&signed)?;
    /// assert!(verified.child_hints().is_empty());
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn child_hints(&self) -> &BTreeMap<String, ChildHint> {
        &self.children
    }

    /// Select signed children that the client still has, ignoring all client tags.
    ///
    /// ```
    /// use oxwire_core::{Memo, SnapshotKeys};
    /// let keys = SnapshotKeys::new(&[7; 32], &[])?;
    /// let memo = Memo { name: "counter".into(), ..Memo::default() };
    /// let data = [("count".into(), serde_json::json!(2))].into_iter().collect();
    /// let signed = keys.sign(&memo, &Default::default(), &data)?;
    /// let verified = keys.verify(&signed)?;
    /// assert_eq!(verified.retained_children().count(), 0);
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn retained_children(&self) -> impl Iterator<Item = (&str, &ChildDescriptor)> {
        self.children.iter().filter_map(|(key, ChildHint(_, id))| {
            self.memo
                .kids
                .get(key)
                .filter(|kid| &kid.id == id)
                .map(|kid| (key.as_str(), kid))
        })
    }

    /// Borrow the authenticated, tuple-encoded data object.
    ///
    /// ```
    /// use oxwire_core::{Memo, SnapshotKeys};
    /// let keys = SnapshotKeys::new(&[7; 32], &[])?;
    /// let memo = Memo { name: "counter".into(), ..Memo::default() };
    /// let data = [("count".into(), serde_json::json!(2))].into_iter().collect();
    /// let signed = keys.sign(&memo, &Default::default(), &data)?;
    /// let verified = keys.verify(&signed)?;
    /// assert_eq!(verified.encoded_data()["count"], 2);
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn encoded_data(&self) -> &Map<String, Value> {
        &self.data
    }

    /// Hydrate only into the state type selected by the application.
    ///
    /// ```
    /// use oxwire_core::{Memo, SnapshotKeys};
    /// let keys = SnapshotKeys::new(&[7; 32], &[])?;
    /// let memo = Memo { name: "counter".into(), ..Memo::default() };
    /// let data = [("count".into(), serde_json::json!(2))].into_iter().collect();
    /// let signed = keys.sign(&memo, &Default::default(), &data)?;
    /// let verified = keys.verify(&signed)?;
    /// let state: std::collections::BTreeMap<String, u32> = verified.hydrate()?;
    /// assert_eq!(state["count"], 2);
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn hydrate<T: Wire>(&self) -> Result<T, Error> {
        transport::hydrate(self.data.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_and_child_key_keep_their_signatures() -> Result<(), Error> {
        // The pre-upgrade wire bytes, including the HKDF-SHA-256 derived HMAC.
        let expected = concat!(
            r#"{"memo":{"children":{},"id":"","name":"","path":"","method":"","origin":"","route":null,"#,
            r#""release":"","locale":"","scripts":[],"assets":[],"errors":[],"islands":[]},"data":{},"#,
            r#""checksum":"24460c9022aed724bbcca641438de65b28f7c751435ae7112a39854f9aa59590"}"#,
        );
        let keys = SnapshotKeys::new(&[7; 32], &[])?;
        assert_eq!(
            keys.sign(&Memo::default(), &BTreeMap::new(), &Map::new())?,
            expected
        );
        assert!(keys.verify(expected).is_ok());
        assert_eq!(
            encode_child_key("}$"),
            "k-fb14183a8f74406751a627125cb78b085db2b3c54d613366207ac812119499d8",
        );
        Ok(())
    }

    fn uppercase_tag(signed: &str, tag: std::ops::Range<usize>) -> String {
        let mut changed = signed.to_owned();
        changed.replace_range(tag.clone(), &signed[tag].to_ascii_uppercase());
        changed
    }

    #[test]
    fn signed_values_have_one_spelling() {
        let keys = SnapshotKeys::new(&[3; 32], &[]).unwrap();
        // Make sure the tag has a letter to change.
        let signed = (0..)
            .map(|n| {
                keys.sign(
                    &Memo {
                        id: format!("a{n}"),
                        ..Memo::default()
                    },
                    &BTreeMap::new(),
                    &Map::new(),
                )
            })
            .map(Result::unwrap)
            .find(|signed| {
                signed[signed.len() - 66..]
                    .bytes()
                    .any(|b| b.is_ascii_lowercase())
            })
            .unwrap();
        assert!(keys.verify(&signed).is_ok());
        let end = signed.len() - 2;
        assert!(keys.verify(&uppercase_tag(&signed, end - 64..end)).is_err());

        let tag = keys.sign_upload(b"scope").unwrap();
        assert!(keys.verify_upload(b"scope", &tag));
        assert!(!keys.verify_upload(b"scope", &tag.to_ascii_uppercase()));

        let lazy = keys.sign_lazy("id", "name", &Map::new()).unwrap();
        assert!(keys.verify_lazy(&lazy, "id", "name").is_ok());
        let end = lazy.len();
        assert!(
            keys.verify_lazy(&uppercase_tag(&lazy, end - 64..end), "id", "name")
                .is_err()
        );
    }
}
