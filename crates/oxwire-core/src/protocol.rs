use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Error, Path, VerifiedSnapshot, json};

/// Resource budgets to check before verification and typed hydration.
///
/// ```
/// let limits = oxwire_core::Limits::default().with(|limits| {
///     limits.max_body_bytes = Some(256 * 1024);
///     limits.max_components = Some(50);
///     limits.max_calls = Some(10);
///     limits.max_path_depth = Some(8);
///     limits.max_string_bytes = 16 * 1024;
///     limits.max_container_entries = 256;
/// });
/// assert_eq!(limits.max_components, Some(50));
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Limits {
    /// Maximum raw request size in bytes, or `None` to disable.
    pub max_body_bytes: Option<usize>,
    /// Maximum number of components in one request, or `None` to disable.
    pub max_components: Option<usize>,
    /// Maximum number of calls per component, or `None` to disable.
    pub max_calls: Option<usize>,
    /// Maximum number of dot-separated path segments, or `None` to disable.
    pub max_path_depth: Option<usize>,
    /// Maximum byte length of a decoded update string or object key.
    pub max_string_bytes: usize,
    /// Maximum entries in an update or call parameter container.
    pub max_container_entries: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_body_bytes: Some(1024 * 1024),
            max_components: Some(200),
            max_calls: Some(50),
            max_path_depth: Some(10),
            max_string_bytes: 1024 * 1024,
            max_container_entries: 16_384,
        }
    }
}

impl Limits {
    /// Apply field overrides to a set of protocol limits.
    ///
    /// ```
    /// let limits = oxwire_core::Limits::default().with(|limits| limits.max_calls = Some(10));
    /// assert_eq!(limits.max_calls, Some(10));
    /// ```
    #[must_use]
    pub fn with(mut self, customize: impl FnOnce(&mut Self)) -> Self {
        customize(&mut self);
        self
    }
}

/// Parse bounded input using the wire protocol's strict JSON grammar.
///
/// ```
/// let parsed = oxwire_core::parse_input_json(br#"{"quantity":2}"#, &Default::default())?;
/// assert_eq!(parsed["quantity"], 2);
/// # Ok::<(), oxwire_core::Error>(())
/// ```
pub fn parse_input_json(bytes: &[u8], limits: &Limits) -> Result<Value, Error> {
    if limits.max_body_bytes.is_some_and(|max| bytes.len() > max) {
        return Err(Error::Limit);
    }
    let value = json::parse_bounded(bytes, limits.max_container_entries).map_err(input_error)?;
    check_value(&value, limits)?;
    Ok(value)
}

fn input_error(error: json::Invalid) -> Error {
    match error {
        json::Invalid::Syntax => Error::Malformed,
        json::Invalid::Depth => Error::Limit,
        json::Invalid::Components => Error::ComponentLimit,
        json::Invalid::Calls => Error::CallLimit,
    }
}

/// Incoming update envelope. Use [`UpdateRequest::parse`] at the request boundary.
///
/// ```
/// let request = oxwire_core::UpdateRequest::parse(
///     br#"{"_token":"csrf","components":[{"snapshot":"opaque","updates":{},"calls":[]}]}"#,
///     &Default::default(),
/// )?;
/// assert_eq!(request.token, "csrf");
/// assert_eq!(request.components.len(), 1);
/// # Ok::<(), oxwire_core::Error>(())
/// ```
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UpdateRequest {
    /// CSRF token from the JSON body.
    #[serde(rename = "_token")]
    pub token: String,
    /// Components selected by the client for this request.
    pub components: Vec<ComponentUpdate>,
}

impl UpdateRequest {
    /// Read a bounded update envelope, rejecting duplicate JSON keys at every depth.
    ///
    /// ```
    /// let request = oxwire_core::UpdateRequest::parse(
    ///     br#"{"_token":"csrf","components":[{"snapshot":"opaque","updates":{},"calls":[]}]}"#, &Default::default())?;
    /// assert_eq!(request.token, "csrf");
    /// # Ok::<(), oxwire_core::Error>(())
    /// ```
    pub fn parse(bytes: &[u8], limits: &Limits) -> Result<Self, Error> {
        if limits.max_body_bytes.is_some_and(|max| bytes.len() > max) {
            return Err(Error::Limit);
        }
        let mut envelope = object(json::parse_update(bytes, limits).map_err(input_error)?)?;
        let token = envelope
            .remove("_token")
            .map(string)
            .transpose()?
            .unwrap_or_default();
        let components = array(take(&mut envelope, "components")?)?;
        if components.is_empty() {
            return Err(Error::Malformed);
        }
        if limits.max_components.is_some_and(|max| components.len() > max) {
            return Err(Error::ComponentLimit);
        }
        let mut parsed = Vec::with_capacity(components.len());
        for component in components {
            let mut fields = object(component)?;
            let snapshot = string(take(&mut fields, "snapshot")?)?;
            let updates = object_or_empty_array(take(&mut fields, "updates")?)?;
            let calls = array(take(&mut fields, "calls")?)?;
            if limits.max_calls.is_some_and(|max| calls.len() > max) {
                return Err(Error::CallLimit);
            }
            if updates.len() > limits.max_container_entries {
                return Err(Error::Limit);
            }
            for (path, value) in &updates {
                if path.len() > limits.max_string_bytes {
                    return Err(Error::Limit);
                }
                Path::parse_with_limit(path, limits.max_path_depth.unwrap_or(usize::MAX))?;
                check_value(value, limits)?;
            }
            let calls = calls
                .into_iter()
                .map(|call| {
                    let mut fields = object(call).map_err(|_| Error::Call)?;
                    let method = fields
                        .remove("method")
                        .and_then(|value| string(value).ok())
                        .ok_or(Error::Call)?;
                    let params = fields.remove("params").ok_or(Error::Call)?;
                    check_value(&params, limits)?;
                    let params = call_params(params)?;
                    let metadata = match fields.remove("metadata") {
                        None | Some(Value::Null) => Map::new(),
                        Some(metadata) => object_or_empty_array(metadata).map_err(|_| Error::Call)?,
                    };
                    Ok(Call {
                        method,
                        params,
                        metadata,
                    })
                })
                .collect::<Result<_, Error>>()?;
            parsed.push(ComponentUpdate {
                snapshot,
                updates,
                calls,
            });
        }
        Ok(Self {
            token,
            components: parsed,
        })
    }
}

// Livewire v4.4.11, Utils::hasUnambiguousParameterKeys (MIT). PHP
// decodes canonical integer object keys into integer array keys.
fn call_params(params: Value) -> Result<CallParams, Error> {
    match params {
        Value::Array(values) => Ok(CallParams::Positional(values)),
        Value::Object(values) => {
            if values
                .keys()
                .enumerate()
                .all(|(index, key)| key == &index.to_string())
            {
                return Ok(CallParams::Positional(values.into_values().collect()));
            }
            if values.keys().any(|key| {
                key.parse::<i64>()
                    .is_ok_and(|integer| integer.to_string() == *key)
            }) {
                return Err(Error::Call);
            }
            Ok(CallParams::Named(values))
        }
        _ => Err(Error::Call),
    }
}

fn object_or_empty_array(value: Value) -> Result<Map<String, Value>, Error> {
    match value {
        Value::Array(values) if values.is_empty() => Ok(Map::new()),
        value => object(value),
    }
}
fn object(value: Value) -> Result<Map<String, Value>, Error> {
    if let Value::Object(value) = value {
        Ok(value)
    } else {
        Err(Error::Malformed)
    }
}
fn array(value: Value) -> Result<Vec<Value>, Error> {
    if let Value::Array(value) = value {
        Ok(value)
    } else {
        Err(Error::Malformed)
    }
}
fn string(value: Value) -> Result<String, Error> {
    if let Value::String(value) = value {
        Ok(value)
    } else {
        Err(Error::Malformed)
    }
}
fn take(map: &mut Map<String, Value>, key: &str) -> Result<Value, Error> {
    map.remove(key).ok_or(Error::Malformed)
}
fn check_value(value: &Value, limits: &Limits) -> Result<(), Error> {
    match value {
        Value::String(s) if s.len() > limits.max_string_bytes => Err(Error::Limit),
        Value::Array(a) if a.len() <= limits.max_container_entries => {
            a.iter().try_for_each(|v| check_value(v, limits))
        }
        Value::Object(o) if o.len() <= limits.max_container_entries => o.iter().try_for_each(|(k, v)| {
            if k.len() > limits.max_string_bytes {
                return Err(Error::Limit);
            }
            check_value(v, limits)
        }),
        Value::Array(_) | Value::Object(_) => Err(Error::Limit),
        _ => Ok(()),
    }
}

/// Updates and calls for one component.
///
/// ```
/// let update: oxwire_core::ComponentUpdate =
///     serde_json::from_str(r#"{"snapshot":"opaque","updates":{},"calls":[]}"#)?;
/// assert_eq!(update.snapshot, "opaque");
/// assert!(update.updates.is_empty());
/// assert!(update.calls.is_empty());
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ComponentUpdate {
    /// Original snapshot JSON string, with a client-replaced children map.
    pub snapshot: String,
    /// Plain JSON values keyed by dot path.
    pub updates: Map<String, Value>,
    /// Calls in execution order.
    pub calls: Vec<Call>,
}

/// An incoming component method invocation.
///
/// ```
/// let call = oxwire_core::Call {
///     method: "select".into(),
///     params: oxwire_core::CallParams::Positional(vec![serde_json::json!(42)]),
///     metadata: Default::default(),
/// };
/// assert_eq!(call.method, "select");
/// ```
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Call {
    /// Method name, resolved by the adapter's allowlist.
    pub method: String,
    /// Positional or named arguments.
    pub params: CallParams,
    /// Untrusted call hints, such as `type`, `renderless`, `island` and `async`.
    pub metadata: Map<String, Value>,
}

/// The two shapes accepted for call arguments.
///
/// ```
/// let args = oxwire_core::CallParams::Positional(vec![serde_json::json!(42)]);
/// assert_eq!(serde_json::to_value(args)?, serde_json::json!([42]));
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum CallParams {
    /// A JSON list.
    Positional(Vec<Value>),
    /// A JSON object.
    Named(Map<String, Value>),
}

/// A successful update, including any page-level assets.
///
/// ```
/// let mut response = oxwire_core::UpdateResponse::default();
/// response.components.push(oxwire_core::ComponentResponse::Skipped { id: "child-1".into() });
/// assert!(response.assets.0.is_empty());
/// assert_eq!(serde_json::to_value(response)?["assets"], serde_json::json!([]));
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, Default, Serialize)]
pub struct UpdateResponse {
    /// Updated or skipped components.
    pub components: Vec<ComponentResponse>,
    /// Asset HTML, or an empty list when there are no assets.
    pub assets: Assets,
}

/// A normal update or a skipped child.
///
/// ```
/// let updated = oxwire_core::ComponentResponse::Updated {
///     snapshot: "signed snapshot".into(), effects: Box::default(),
/// };
/// assert_eq!(serde_json::to_value(updated)?["snapshot"], "signed snapshot");
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug)]
pub enum ComponentResponse {
    /// A component processed successfully.
    Updated {
        /// The newly signed snapshot string.
        snapshot: String,
        /// Client effects for the component.
        effects: Box<Effects>,
    },
    /// A child whose render was skipped.
    Skipped {
        /// The child's component ID.
        id: String,
    },
}

impl Serialize for ComponentResponse {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;
        let mut entry = serializer.serialize_struct("ComponentResponse", 2)?;
        match self {
            Self::Updated { snapshot, effects } => {
                entry.serialize_field("snapshot", snapshot)?;
                entry.serialize_field("effects", effects)?;
            }
            Self::Skipped { id } => {
                entry.serialize_field("skip", &true)?;
                entry.serialize_field("id", id)?;
            }
        }
        entry.end()
    }
}

/// HTML assets keyed by their registered identifiers.
///
/// ```
/// let assets = oxwire_core::Assets::default();
/// assert!(assets.0.is_empty());
/// assert_eq!(serde_json::to_value(assets)?, serde_json::json!([]));
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct Assets(pub BTreeMap<String, String>);

impl Serialize for Assets {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.0.is_empty() {
            <[(); 0]>::serialize(&[], serializer)
        } else {
            self.0.serialize(serializer)
        }
    }
}

/// Values the client applies after a component update.
///
/// ```
/// use oxwire_core::Effects;
/// use serde_json::json;
///
/// let mut effects = Effects {
///     html: Some("<div>Saved</div>".into()),
///     returns: Some(vec![json!(42)]),
///     returns_meta: [(0, json!({"status": 200}))].into(),
///     dispatches: vec![json!({"name": "saved", "params": {"id": 42}})],
///     listeners: vec!["refresh".into()],
///     ..Default::default()
/// };
/// effects.extra.insert("scripts".into(), json!({"notice": "<script></script>"}));
/// assert_eq!(serde_json::to_value(&effects)?["returns"], json!([42]));
///
/// let redirect = Effects {
///     redirect: Some("/reports".into()),
///     redirect_using_navigate: true,
///     ..Default::default()
/// };
/// assert_eq!(serde_json::to_value(redirect)?["redirectUsingNavigate"], true);
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Effects {
    /// Rendered root HTML, absent when rendering was skipped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    /// One value per call, in call order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returns: Option<Vec<Value>>,
    /// JSON-call metadata keyed by the call's numeric position.
    #[serde(
        skip_serializing_if = "BTreeMap::is_empty",
        serialize_with = "serialize_returns_meta"
    )]
    pub returns_meta: BTreeMap<usize, Value>,
    /// Outgoing browser events.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dispatches: Vec<Value>,
    /// Event names to register on mount or lazy load.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub listeners: Vec<String>,
    /// Redirect destination.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect: Option<String>,
    /// Follow the redirect using Livewire navigation.
    #[serde(skip_serializing_if = "is_false")]
    pub redirect_using_navigate: bool,
    /// Feature effects such as `scripts`, `download`, `url`, or fragment/module effects.
    /// Use only keys not represented by the typed fields above.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

// Livewire v4.4.11, SupportJson (MIT): PHP serializes consecutive numeric
// keys starting at zero as a list, and sparse numeric keys as an object.
fn serialize_returns_meta<S: serde::Serializer>(
    value: &BTreeMap<usize, Value>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if value.keys().copied().eq(0..value.len()) {
        serializer.collect_seq(value.values())
    } else {
        value.serialize(serializer)
    }
}

impl Effects {
    pub(crate) fn is_empty(&self) -> bool {
        self.html.is_none()
            && self.returns.is_none()
            && self.returns_meta.is_empty()
            && self.dispatches.is_empty()
            && self.listeners.is_empty()
            && self.redirect.is_none()
            && !self.redirect_using_navigate
            && self.extra.is_empty()
    }
}

const fn is_false(value: &bool) -> bool {
    !*value
}

/// Client child map values, in the order `[tag, id]`. Never trust the supplied tag.
///
/// ```
/// let hint: oxwire_core::ChildHint = serde_json::from_str(r#"["div","child-1"]"#)?;
/// assert_eq!(hint.0, "div");
/// assert_eq!(hint.1, "child-1");
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChildHint(
    /// Client-provided tag.
    pub String,
    /// Client-reported child ID.
    pub String,
);

/// A server-signed child descriptor.
///
/// ```
/// let child = oxwire_core::ChildDescriptor {
///     id: "child-1".into(), name: "line-item".into(), tag: "li".into(),
/// };
/// assert_eq!(serde_json::to_value(child)?["tag"], "li");
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChildDescriptor {
    /// Child component ID.
    pub id: String,
    /// Child component name.
    pub name: String,
    /// Trusted root tag.
    pub tag: String,
}

/// A server-signed parent link, represented as `[parentId, key]`.
///
/// ```
/// let parent = oxwire_core::ParentLink("cart-1".into(), "item-42".into());
/// assert_eq!(serde_json::to_value(parent)?, serde_json::json!(["cart-1", "item-42"]));
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ParentLink(
    /// Parent component ID.
    pub String,
    /// Encoded key identifying the child in its parent.
    pub String,
);

/// Signed snapshot memo. Unsigned `children` is carried separately.
///
/// ```
/// use oxwire_core::Memo;
/// use serde_json::json;
///
/// let mut memo = Memo {
///     id: "counter-1".into(),
///     name: "counter".into(),
///     path: "reports".into(),
///     method: "GET".into(),
///     origin: "https://example.test".into(),
///     release: "reports-v2".into(),
///     locale: "en".into(),
///     ..Default::default()
/// };
/// memo.extra.insert("lazyLoaded".into(), json!(true));
/// assert!(memo.route.is_none());
/// assert!(memo.scripts.is_empty() && memo.assets.is_empty());
/// assert_eq!(memo.errors, json!([]));
/// assert!(memo.islands.is_empty() && memo.kids.is_empty());
/// assert!(memo.parent.is_none() && memo.bind.is_none());
/// assert!(memo.props.is_empty() && memo.bindings.is_empty());
/// ```
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Memo {
    /// Instance ID.
    pub id: String,
    /// Registered component name.
    pub name: String,
    /// Mount path.
    #[serde(default)]
    pub path: String,
    /// Mount HTTP method.
    #[serde(default)]
    pub method: String,
    /// Mount origin.
    #[serde(default)]
    pub origin: String,
    /// Mount route descriptor.
    #[serde(default)]
    pub route: Option<Value>,
    /// Deployment and component release token.
    #[serde(default)]
    pub release: String,
    /// Mount locale.
    #[serde(default)]
    pub locale: String,
    /// Script identifiers already run by the browser.
    #[serde(default)]
    pub scripts: Vec<String>,
    /// Asset identifiers already applied by the browser.
    #[serde(default)]
    pub assets: Vec<String>,
    /// Validation errors represented as an object, or an empty list.
    #[serde(default = "empty_list")]
    pub errors: Value,
    /// Island metadata.
    #[serde(default)]
    pub islands: Vec<Value>,
    /// Signed children, keyed by their encoded child key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kids: BTreeMap<String, ChildDescriptor>,
    /// Signed parent, when this component is nested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<ParentLink>,
    /// Opt-in session binding tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind: Option<String>,
    /// Reactive prop names. An empty list is omitted to avoid extra request bundling.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub props: Vec<String>,
    /// Modelable bindings. Empty maps are omitted to avoid extra request bundling.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub bindings: Map<String, Value>,
    /// Feature memo such as `isolate`, `lazyLoaded`, `async`, or `slots`.
    /// Use only keys not represented by typed fields, or by `children`.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Memo {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            path: String::new(),
            method: String::new(),
            origin: String::new(),
            route: None,
            release: String::new(),
            locale: String::new(),
            scripts: Vec::new(),
            assets: Vec::new(),
            errors: empty_list(),
            islands: Vec::new(),
            kids: BTreeMap::new(),
            parent: None,
            bind: None,
            props: Vec::new(),
            bindings: Map::new(),
            extra: Map::new(),
        }
    }
}

fn empty_list() -> Value {
    Value::Array(Vec::new())
}

/// Validate identity and parent/child consistency before executing a bundle.
///
/// A missing parent or child is allowed (an isolated component can update alone).
/// When both are present the signed descriptor must match both the child's ID and name,
/// and both components must agree on the parent and key.
///
/// ```
/// assert!(oxwire_core::validate_bundle(&[]).is_ok());
/// ```
pub fn validate_bundle(snapshots: &[VerifiedSnapshot]) -> Result<(), Error> {
    let mut by_id = BTreeMap::new();
    let mut claimed = BTreeSet::new();
    for snapshot in snapshots {
        let memo = snapshot.memo();
        if by_id.insert(memo.id.as_str(), memo).is_some() {
            return Err(Error::Child);
        }
        if let Some(ParentLink(id, key)) = &memo.parent
            && (id == &memo.id || !claimed.insert((id, key)))
        {
            return Err(Error::Child);
        }
    }
    for memo in by_id.values() {
        if let Some(ParentLink(id, key)) = &memo.parent
            && let Some(parent) = by_id.get(id.as_str())
            && !parent
                .kids
                .get(key)
                .is_some_and(|kid| kid.id == memo.id && kid.name == memo.name)
        {
            return Err(Error::Child);
        }
        for (key, kid) in &memo.kids {
            if let Some(child) = by_id.get(kid.id.as_str())
                && (child.name != kid.name
                    || !child
                        .parent
                        .as_ref()
                        .is_some_and(|ParentLink(id, k)| id == &memo.id && k == key))
            {
                return Err(Error::Child);
            }
        }
    }
    Ok(())
}
