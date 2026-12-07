//! Shared sample state, structured JSON input and assertions for the fuzz targets.
//!
//! The sample components cover every write policy the `Wire` derive generates: locked fields, model keys,
//! upload handles, skipped fields, keyed lists, protected map values and string-encoded integers.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::LazyLock;

use arbitrary::{Arbitrary, Unstructured};
use hmac::{Hmac, KeyInit as _, Mac as _};
use oxwire::{DerivedKeys, KeyPurpose, ModelKey, SnapshotKeys, UploadHandle, Wire};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use sha2::Sha256;

/// Test keys only. Nothing here is linked into the library.
pub static KEYS: LazyLock<SnapshotKeys> = LazyLock::new(|| SnapshotKeys::new(&[7; 32], &[]).unwrap());
static RAW_KEYS: LazyLock<DerivedKeys> = LazyLock::new(|| DerivedKeys::new(&[7; 32]).unwrap());

/// Strings that steer the fuzzer toward the protocol's special cases.
pub const WORDS: &[&str] = &[
    "",
    "0",
    "1",
    "2",
    "-1",
    "01",
    "1e3",
    "-0",
    "9007199254740993",
    "18446744073709551616",
    "1.5",
    " 7 ",
    "true",
    "on",
    "no",
    "null",
    "__rm__",
    "id",
    "secret",
    "text",
    "tags",
    "rows",
    "owner",
    "title",
    "count",
    "big",
    "flag",
    "ratio",
    "profile",
    "role",
    "bio",
    "avatar",
    "scores",
    "a",
    "b",
    "verified",
    "value",
    "plain",
    "list",
    "model",
    "maybe_model",
    "models",
    "upload",
    "uploads",
    "cache",
    "s",
    "arr",
    "mdl",
    "elcln",
    "ox-upload",
    "key",
    "keys",
    "handle",
    "class",
    "$serde_json::private::Number",
    "$serde_json::private::RawValue",
    "children",
    "memo",
    "data",
    "checksum",
    "kids",
    "parent",
    "<",
    "\"",
    "'",
    "&amp;",
    "-->",
    "</div>",
    "tier",
    "hidden",
    "label",
    "amount",
    "\u{2028}",
    "\u{feff}",
    "é",
    "😀",
    "{\"stream\":true",
    "\\",
    "\n",
];

/// A word from [`WORDS`] or arbitrary text.
#[derive(Arbitrary, Clone, Debug)]
pub enum Text {
    /// A dictionary entry.
    Word(u8),
    /// Arbitrary text.
    Raw(String),
}

impl Text {
    /// The string this text stands for.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Word(i) => WORDS[usize::from(*i) % WORDS.len()],
            Self::Raw(s) => s,
        }
    }
}

/// Structured JSON for `arbitrary`.
#[derive(Arbitrary, Clone, Debug)]
pub enum Json {
    /// `null`
    Null,
    /// A boolean.
    Bool(bool),
    /// A small integer.
    Small(i8),
    /// A wide integer.
    Int(i64),
    /// An unsigned integer.
    Unsigned(u64),
    /// A float.
    Float(f64),
    /// A string.
    Str(Text),
    /// A list.
    List(Vec<Json>),
    /// An object; duplicate keys collapse.
    Object(Vec<(Text, Json)>),
    /// A tuple shaped like Livewire's `[value, {"s": ..}]` metadata.
    Tuple(Box<Json>, Text, Vec<(Text, Json)>),
}

impl Json {
    /// Convert to a `serde_json::Value`, bounding depth.
    pub fn value(&self) -> Value {
        self.value_at(0)
    }

    fn value_at(&self, depth: usize) -> Value {
        if depth > 24 {
            return Value::Null;
        }
        let object = |entries: &[(Text, Json)]| {
            Value::Object(
                entries
                    .iter()
                    .map(|(k, v)| (k.as_str().to_owned(), v.value_at(depth + 1)))
                    .collect::<Map<_, _>>(),
            )
        };
        match self {
            Self::Null => Value::Null,
            Self::Bool(b) => Value::Bool(*b),
            Self::Small(n) => Value::from(*n),
            Self::Int(n) => Value::from(*n),
            Self::Unsigned(n) => Value::from(*n),
            Self::Float(f) => Number::from_f64(*f).map_or(Value::Null, Value::Number),
            Self::Str(s) => Value::String(s.as_str().to_owned()),
            Self::List(items) => Value::Array(items.iter().map(|v| v.value_at(depth + 1)).collect()),
            Self::Object(entries) => object(entries),
            Self::Tuple(payload, kind, meta) => {
                let mut meta = object(meta);
                if let Value::Object(meta) = &mut meta {
                    meta.insert("s".into(), Value::String(kind.as_str().to_owned()));
                }
                Value::Array(vec![payload.value_at(depth + 1), meta])
            }
        }
    }
}

/// A row in a keyed list. Its `secret` is locked and `id` is its identity.
#[derive(Arbitrary, Clone, Debug, Default, Deserialize, PartialEq, Serialize, Wire)]
#[wire(key = "id")]
pub struct Row {
    /// Identity.
    pub id: u32,
    /// Locked.
    #[locked]
    #[serde(default)]
    pub secret: u32,
    /// Writable.
    #[serde(default)]
    pub text: String,
    /// Writable.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// A nested struct with a locked field and an upload.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, Wire)]
pub struct Profile {
    /// Locked.
    #[locked]
    #[serde(default)]
    pub role: String,
    /// Writable.
    #[serde(default)]
    pub bio: String,
    /// Always protected.
    #[serde(default)]
    pub avatar: Option<UploadHandle>,
}

impl<'a> Arbitrary<'a> for Profile {
    fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<Self> {
        Ok(Self {
            role: u.arbitrary()?,
            bio: u.arbitrary()?,
            avatar: u.arbitrary::<Option<String>>()?.map(UploadHandle),
        })
    }
}

/// A map value with a locked flag.
#[derive(Arbitrary, Clone, Debug, Default, Deserialize, PartialEq, Serialize, Wire)]
pub struct Score {
    /// Locked.
    #[locked]
    #[serde(default)]
    pub verified: bool,
    /// Writable.
    #[serde(default)]
    pub value: i32,
}

/// A struct without protected fields: whole-value replacement is allowed.
#[derive(Arbitrary, Clone, Debug, Default, Deserialize, PartialEq, Serialize, Wire)]
pub struct Plain {
    /// Writable.
    pub a: i32,
    /// Writable.
    pub b: Option<String>,
}

/// The sample component state.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, Wire)]
pub struct State {
    /// Locked.
    #[locked]
    pub owner: u64,
    /// Writable.
    pub title: String,
    /// Writable; an empty string becomes `null`.
    pub count: Option<i64>,
    /// Writable, sent as text.
    #[wire(as_string)]
    pub big: u64,
    /// Writable.
    pub flag: bool,
    /// Writable.
    pub ratio: f64,
    /// Keyed rows with locked fields.
    pub rows: Vec<Row>,
    /// A nested struct with protected fields.
    pub profile: Option<Profile>,
    /// Map values with protected fields.
    pub scores: BTreeMap<String, Score>,
    /// A struct without protected fields.
    pub plain: Plain,
    /// A plain list.
    pub list: Vec<Option<u8>>,
    /// A model key.
    pub model: ModelKey<u64>,
    /// An optional model key.
    pub maybe_model: Option<ModelKey<String>>,
    /// A list of model keys.
    pub models: Vec<ModelKey<u32>>,
    /// An upload.
    pub upload: Option<UploadHandle>,
    /// A list of uploads.
    pub uploads: Vec<UploadHandle>,
    /// Never on the wire.
    #[wire(skip)]
    #[serde(skip)]
    pub cache: String,
}

impl<'a> Arbitrary<'a> for State {
    fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<Self> {
        let safe = |u: &mut Unstructured<'a>| -> arbitrary::Result<u64> { Ok(u.arbitrary::<u64>()? >> 11) };
        Ok(Self {
            owner: safe(u)?,
            title: u.arbitrary()?,
            count: u.arbitrary::<Option<i32>>()?.map(i64::from),
            big: u.arbitrary()?,
            flag: u.arbitrary()?,
            ratio: f64::from(u.arbitrary::<i32>()?) / 64.0,
            rows: {
                let mut rows: Vec<Row> = u.arbitrary()?;
                let mut seen = std::collections::BTreeSet::new();
                rows.retain(|row| seen.insert(row.id));
                rows
            },
            profile: u.arbitrary()?,
            scores: u.arbitrary()?,
            plain: u.arbitrary()?,
            list: u.arbitrary()?,
            model: ModelKey(safe(u)?),
            maybe_model: u.arbitrary::<Option<String>>()?.map(ModelKey),
            models: u.arbitrary::<Vec<u32>>()?.into_iter().map(ModelKey).collect(),
            upload: u.arbitrary::<Option<String>>()?.map(UploadHandle),
            uploads: u
                .arbitrary::<Vec<String>>()?
                .into_iter()
                .map(UploadHandle)
                .collect(),
            cache: String::new(),
        })
    }
}

impl State {
    /// A populated starting state.
    pub fn sample() -> Self {
        Self {
            owner: 42,
            title: "draft".into(),
            count: Some(3),
            big: u64::MAX,
            flag: true,
            ratio: 0.5,
            rows: vec![
                Row {
                    id: 1,
                    secret: 11,
                    text: "one".into(),
                    tags: vec!["x".into()],
                },
                Row {
                    id: 2,
                    secret: 22,
                    text: "two".into(),
                    tags: Vec::new(),
                },
            ],
            profile: Some(Profile {
                role: "admin".into(),
                bio: "hi".into(),
                avatar: Some(UploadHandle("avatar-handle".into())),
            }),
            scores: BTreeMap::from([(
                "a".into(),
                Score {
                    verified: true,
                    value: 1,
                },
            )]),
            plain: Plain { a: 1, b: None },
            list: vec![Some(1), None],
            model: ModelKey(7),
            maybe_model: Some(ModelKey("post-9".into())),
            models: vec![ModelKey(1), ModelKey(2)],
            upload: Some(UploadHandle("upload-handle".into())),
            uploads: vec![UploadHandle("u1".into())],
            cache: "server only".into(),
        }
    }

    /// Assert that nothing a browser may not write differs between `before` and `self`.
    ///
    /// Browsers may append keyed rows and add map entries; new protected fields must then hold their defaults.
    pub fn assert_protected_since(&self, before: &Self) {
        assert_eq!(self.owner, before.owner, "locked field changed");
        assert_eq!(self.model, before.model, "model key changed");
        assert_eq!(self.maybe_model, before.maybe_model, "model key changed");
        assert_eq!(self.models, before.models, "model keys changed");
        assert_eq!(self.upload, before.upload, "upload changed");
        assert_eq!(self.uploads, before.uploads, "uploads changed");
        assert_eq!(self.cache, before.cache, "skipped field changed");
        let mut ids = std::collections::BTreeSet::new();
        for row in &self.rows {
            assert!(ids.insert(row.id), "duplicate row identity {}", row.id);
            match before.rows.iter().find(|old| old.id == row.id) {
                Some(old) => assert_eq!(row.secret, old.secret, "locked row field changed"),
                None => assert_eq!(row.secret, 0, "new row chose a locked field"),
            }
        }
        for old in &before.rows {
            assert!(ids.contains(&old.id), "row with locked fields removed");
        }
        match (&before.profile, &self.profile) {
            (Some(old), Some(new)) => {
                assert_eq!(new.role, old.role, "locked nested field changed");
                assert_eq!(new.avatar, old.avatar, "nested upload changed");
            }
            (Some(_), None) => panic!("struct with locked fields removed"),
            (None, Some(new)) => {
                assert_eq!(new.role, "", "new struct chose a locked field");
                assert_eq!(new.avatar, None, "new struct chose an upload");
            }
            (None, None) => {}
        }
        for (key, old) in &before.scores {
            let new = self
                .scores
                .get(key)
                .expect("map entry with locked fields removed");
            assert_eq!(new.verified, old.verified, "locked map value changed");
        }
        for (key, new) in &self.scores {
            if !before.scores.contains_key(key) {
                assert!(!new.verified, "new map entry chose a locked field");
            }
        }
    }
}

/// Sign `data` (raw JSON bytes) under a fixed memo with the fuzz key, bypassing the encoder.
///
/// Lets the fuzzer reach the parser behind the MAC with arbitrary signed bytes.
pub fn sign_raw(memo: &str, data: &[u8]) -> Option<String> {
    let data = std::str::from_utf8(data).ok()?;
    let mut mac = Hmac::<Sha256>::new_from_slice(RAW_KEYS.get(KeyPurpose::Snapshot)).unwrap();
    let prefix = format!(r#"{{"memo":{{"children":{{}},{memo}}},"data":"#);
    mac.update(prefix.as_bytes());
    mac.update(data.as_bytes());
    mac.update(b"}");
    let mut signed = format!("{prefix}{data},\"checksum\":\"");
    for byte in mac.finalize().into_bytes() {
        write!(signed, "{byte:02x}").unwrap();
    }
    signed.push_str("\"}");
    Some(signed)
}

/// Whether one of serde_json's reserved keys appears anywhere. Oxwire's strict reader refuses them.
pub fn has_reserved_key(value: &Value) -> bool {
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| k.starts_with("$serde_json::private::") || has_reserved_key(v)),
        Value::Array(items) => items.iter().any(has_reserved_key),
        _ => false,
    }
}

/// Unescape the five entities [`oxwire::escape_attribute`] writes.
pub fn unescape(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Assert that escaped attribute text has no raw quote, angle bracket or ambiguous ampersand.
pub fn assert_escaped(escaped: &str, original: &str) {
    assert!(
        !escaped.contains(['"', '\'', '<', '>']),
        "unescaped character in {escaped:?}"
    );
    let mut rest = escaped;
    while let Some(at) = rest.find('&') {
        rest = &rest[at..];
        assert!(
            ["&amp;", "&lt;", "&gt;", "&quot;", "&#039;"]
                .iter()
                .any(|e| rest.starts_with(e)),
            "bare ampersand in {escaped:?}"
        );
        rest = &rest[1..];
    }
    // Unescaping &amp; last restores the original exactly.
    assert_eq!(unescape(escaped), original);
}
