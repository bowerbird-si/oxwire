use std::any::type_name;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::BuildHasher;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Number, Value};

use crate::{
    Limits, PathError,
    value::{OrderedKind, ScalarCodec},
};

/// A validated, borrowed dot-separated update path.
///
/// ```
/// use oxwire_core::{Path, Wire};
/// let path = Path::parse("0")?;
/// let mut values = vec![1_i32];
/// values.set(&path, serde_json::json!("2"))?;
/// assert_eq!(values, vec![2]);
/// # Ok::<(), oxwire_core::PathError>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Path<'a>(Vec<&'a str>);

const MAX_EDIT_DEPTH: usize = 48;

impl<'a> Path<'a> {
    /// Parse a path using the default maximum depth.
    ///
    /// ```
    /// assert_eq!(oxwire_core::Path::parse("form.title")?.segments(), &["form", "title"]);
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    pub fn parse(path: &'a str) -> Result<Self, PathError> {
        Self::parse_with_limit(path, Limits::default().max_path_depth.unwrap_or(usize::MAX))
    }

    /// Parse a path with a caller-provided maximum depth.
    ///
    /// ```
    /// assert!(oxwire_core::Path::parse_with_limit("form.title", 1).is_err());
    /// ```
    pub fn parse_with_limit(path: &'a str, max_depth: usize) -> Result<Self, PathError> {
        let mut segments = Vec::new();
        for segment in path.split('.') {
            if segment.is_empty() || segment.chars().any(char::is_control) {
                return Err(PathError::Syntax);
            }
            if segments.len() == max_depth.min(MAX_EDIT_DEPTH) {
                return Err(PathError::Depth);
            }
            segments.push(segment);
        }
        Ok(Self(segments))
    }

    /// The segments in the order they are traversed.
    ///
    /// ```
    /// let path = oxwire_core::Path::parse("items.0")?;
    /// assert_eq!(path.segments(), &["items", "0"]);
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    pub fn segments(&self) -> &[&'a str] {
        &self.0
    }
}

/// Typed state with a static write policy. Derive this on named structs using `oxwire::Wire`.
///
/// The generated policy resolves fields before decoding their values. State can also use built-in
/// primitives, `Option`, `Vec`, and maps with string keys.
///
/// ```
/// use oxwire_core::{Path, Wire};
/// let mut values = vec![3_u32, 4];
/// values.set(&Path::parse("0")?, serde_json::json!(8))?;
/// assert_eq!(values, [8, 4]);
/// # Ok::<(), oxwire_core::PathError>(())
/// ```
pub trait Wire: Serialize + DeserializeOwned + 'static {
    /// Static metadata for early integer checks. Handwritten implementations defer by default.
    #[doc(hidden)]
    const __STATIC_SHAPE: StaticShape = StaticShape::DEFERRED;

    /// Read a path as a plain browser value.
    ///
    /// ```
    /// use oxwire_core::{Path, Wire};
    /// assert_eq!(Wire::get(&vec![3_u32], &Path::parse("0")?)?, 3);
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    fn get(&self, path: &Path<'_>) -> Result<Value, PathError> {
        self.read(path.segments())
    }

    /// Write a typed path. For a nested entry, the exact string `"__rm__"` requests a removal.
    ///
    /// ```
    /// use oxwire_core::{Path, Wire};
    /// let mut counts = vec![3_u32];
    /// counts.set(&Path::parse("0")?, serde_json::json!(8))?;
    /// assert_eq!(counts, [8]);
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    fn set(&mut self, path: &Path<'_>, value: Value) -> Result<(), PathError> {
        if path.segments().len() > 1 && value.as_str() == Some("__rm__") {
            return self.unset(path);
        }
        self.assign(path, value)
    }

    /// Assign plain data without treating a string as a removal operation.
    ///
    /// ```
    /// use oxwire_core::{Path, Wire};
    /// let mut labels = vec![String::from("first")];
    /// labels.assign(&Path::parse("0")?, serde_json::json!("next"))?;
    /// assert_eq!(labels, ["next"]);
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    fn assign(&mut self, path: &Path<'_>, value: Value) -> Result<(), PathError> {
        Shape::invoke(Self::shape).check_path(path.segments())?;
        check_edit_depth(path.segments().len(), &value)?;
        let edit = self.edit(path.segments(), Some(value))?;
        if !shape_factory_allowed() {
            return Err(PathError::Protected);
        }
        edit(self);
        Ok(())
    }

    /// Remove an optional field, map entry, or list element if the policy allows it.
    ///
    /// ```
    /// use oxwire_core::{Path, Wire};
    /// let mut labels = vec![String::from("first")];
    /// labels.unset(&Path::parse("0")?)?;
    /// assert!(labels.is_empty());
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    fn unset(&mut self, path: &Path<'_>) -> Result<(), PathError> {
        Shape::invoke(Self::shape).check_path(path.segments())?;
        let edit = self.edit(path.segments(), None)?;
        if !shape_factory_allowed() {
            return Err(PathError::Protected);
        }
        edit(self);
        Ok(())
    }

    /// Whether a path (including an unknown path) is statically denied.
    ///
    /// Containers with protected descendants can still admit a policy-preserving merge.
    ///
    /// ```
    /// use oxwire_core::{Path, Wire};
    /// assert!(Vec::<String>::locked(&Path::parse("unknown")?));
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    fn locked(path: &Path<'_>) -> bool {
        Shape::invoke(Self::shape).check_path(path.segments()).is_err()
    }

    #[doc(hidden)]
    fn snapshot_value(&self) -> Result<Value, crate::Error> {
        snapshot_serde(self)
    }

    /// Decode the declared input type without consulting locks or live membership.
    #[doc(hidden)]
    fn validate_input(path: &[&str], value: Option<&Value>) -> Result<(), PathError> {
        let shape = Shape::invoke(Self::shape);
        if matches!(
            shape,
            Shape::Model
                | Shape::Models
                | Shape::LegacyModel
                | Shape::TypedModel(_)
                | Shape::Upload
                | Shape::Skip
        ) || (matches!(shape, Shape::Dynamic) && !path.is_empty())
        {
            // These declarations do not decode a browser-selected identity.
            return Ok(());
        }
        if !path.is_empty() {
            return Err(PathError::Unknown);
        }
        value.map_or(Ok(()), |value| decode_new::<Self>(shape, value.clone()).map(drop))
    }

    #[doc(hidden)]
    fn shape() -> Shape;
    #[doc(hidden)]
    fn read(&self, path: &[&str]) -> Result<Value, PathError>;
    /// Read one field per collection entry, indexed by its slot.
    #[doc(hidden)]
    fn read_column(&self, path: &[&str], field: &str) -> Result<serde_json::Map<String, Value>, PathError> {
        let mut column = serde_json::Map::new();
        let mut insert = |slot: String, mut row: Value| {
            if let Some(value) = row.as_object_mut().and_then(|row| row.shift_remove(field)) {
                column.insert(slot, value);
            }
        };
        match self.read(path)? {
            Value::Array(rows) => rows
                .into_iter()
                .enumerate()
                .for_each(|(i, row)| insert(i.to_string(), row)),
            Value::Object(rows) => rows.into_iter().for_each(|(slot, row)| insert(slot, row)),
            _ => return Err(PathError::Value),
        }
        Ok(column)
    }

    #[doc(hidden)]
    fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError>;

    // Only the endpoint may relax whole-collection membership after it has
    // approved the same update against the live state before its own hook.
    #[doc(hidden)]
    fn edit_after_hook(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        self.edit(path, value)
    }
}

/// Serialize an explicitly opaque snapshot field using its serde representation.
pub fn snapshot_serde<T: Serialize + ?Sized>(value: &T) -> Result<Value, crate::Error> {
    serde_json::to_value(value).map_err(|_| crate::Error::Dehydrate)
}

// Prepare all edits before committing any of them, so an invalid sibling cannot leave
// the component halfway through a merge. Protected Rust fields need not be Clone.
/// An already validated, infallible mutation of typed state.
pub type Edit<T> = Box<dyn FnOnce(&mut T)>;

#[derive(Clone, Copy)]
/// Leaf decoders available to the derive.
pub enum Leaf {
    /// Use the application type’s serde decoder without coercion.
    Opaque,
    /// An opaque serde type with a structural integer range check.
    Serde(fn(&Value) -> bool),
    /// An opaque serde type whose codec may only run after authorization.
    DeferredSerde(fn(&Value) -> bool),
    /// An ordinary String.
    String,
    /// Accept a boolean or supported boolean text.
    Bool,
    /// Accept a signed integer or integer text.
    Signed,
    /// Accept an unsigned integer or integer text.
    Unsigned,
    /// Accept a floating-point number or numeric text.
    Float,
    /// A finite single-precision float.
    Float32,
}

#[derive(Clone, Copy)]
/// Descriptor of one field in a generated policy.
pub struct Field {
    /// Wire and serde field name.
    pub name: &'static str,
    /// Lazily resolve the field’s shape.
    pub shape: fn() -> Shape,
    /// Whether direct browser writes are denied.
    pub locked: bool,
    /// Whether an integer is represented as snapshot text.
    pub as_string: bool,
}

#[derive(Clone, Copy)]
/// Static state structure used by traversal and snapshot transport.
pub enum Shape {
    /// An indivisible serde value.
    Leaf(Leaf),
    /// A named scalar tuple.
    Scalar(ScalarCodec),
    /// PHP's ordered keys and list-or-map JSON projection.
    Ordered(OrderedKind, fn() -> Shape),
    /// A closed set of PHP value variants.
    Dynamic,
    /// Array-shaped value with a static custom or form label.
    Tagged {
        /// Synthesizer key.
        key: &'static str,
        /// Marks an actual form for consolidated update expansion.
        form: bool,
        /// Class label.
        class: &'static str,
        /// Typed representation.
        inner: fn() -> Shape,
    },
    /// Model codec with static PHP metadata.
    TypedModel(crate::synth::ModelCodec),
    /// A protected model key.
    Model,
    /// A locked list of signed model keys.
    Models,
    /// Rule-filtered legacy model attributes with an authenticated key.
    LegacyModel,
    /// A protected upload handle.
    Upload,
    /// A field that never travels across the wire.
    Skip,
    /// A named-field struct.
    Struct {
        /// Rust type identity for detecting recursive definitions.
        name: &'static str,
        /// Declared field descriptors.
        fields: &'static [Field],
        /// Optional keyed list identity.
        key: Option<&'static str>,
    },
    /// A nullable field.
    Option(fn() -> Shape),
    /// An indexed list.
    List(fn() -> Shape),
    /// A string-keyed map.
    Map(fn() -> Shape),
    /// A string-keyed map whose iteration order is observable.
    OrderedMap(fn() -> Shape),
}

type ShapeFactoryGate = fn() -> bool;

thread_local! {
    static SHAPE_FACTORY_GATE: Cell<Option<ShapeFactoryGate>> = const { Cell::new(None) };
}

fn shape_factory_allowed() -> bool {
    SHAPE_FACTORY_GATE.get().is_none_or(|allowed| allowed())
}

impl Shape {
    /// Scope the runtime's request gate to a synchronous shape walk, including
    /// any nested walks inside Wire methods. The caller reports the request error.
    pub fn with_factory_gate<R>(allowed: fn() -> bool, walk: impl FnOnce() -> R) -> R {
        struct Restore(Option<ShapeFactoryGate>);
        impl Drop for Restore {
            fn drop(&mut self) {
                SHAPE_FACTORY_GATE.set(self.0);
            }
        }

        let _restore = Restore(SHAPE_FACTORY_GATE.replace(Some(allowed)));
        walk()
    }

    /// The invocation point for all framework-owned shape factories.
    /// A closed gate hides the shape even when the factory itself closed it.
    pub fn invoke(factory: fn() -> Self) -> Self {
        if !shape_factory_allowed() {
            return Self::Skip;
        }
        let shape = factory();
        if shape_factory_allowed() {
            shape
        } else {
            Self::Skip
        }
    }

    /// Build a named-field policy.
    pub fn named<T>(fields: &'static [Field], key: Option<&'static str>) -> Self {
        Self::Struct {
            name: type_name::<T>(),
            fields,
            key,
        }
    }

    /// Whether any field at or below this shape is protected.
    pub fn protected(&self) -> bool {
        self.has_protection(true)
    }

    /// Whether removing this entry would remove protected data other than its selector.
    pub(crate) fn protects_membership(self) -> bool {
        self.has_protection(false)
    }

    fn has_protection(self, include_key: bool) -> bool {
        fn walk(shape: Shape, include_key: bool, visited: &mut HashSet<&'static str>) -> bool {
            match shape {
                Shape::Skip
                | Shape::Model
                | Shape::Models
                | Shape::LegacyModel
                | Shape::Upload
                | Shape::TypedModel(_) => true,
                Shape::Struct { name, fields, key } => {
                    (include_key && key.is_some())
                        || (visited.insert(name)
                            && fields
                                .iter()
                                .any(|f| f.locked || walk(Shape::invoke(f.shape), true, visited)))
                }
                Shape::Option(inner) | Shape::Tagged { inner, .. } => {
                    walk(Shape::invoke(inner), include_key, visited)
                }
                Shape::List(inner)
                | Shape::Map(inner)
                | Shape::OrderedMap(inner)
                | Shape::Ordered(_, inner) => walk(Shape::invoke(inner), true, visited),
                Shape::Leaf(_) | Shape::Scalar(_) | Shape::Dynamic => false,
            }
        }
        walk(self, include_key, &mut HashSet::new())
    }

    /// Whether a declared field can carry a model identity at any depth.
    pub fn contains_model_identity(self) -> bool {
        fn walk(shape: Shape, visited: &mut HashSet<&'static str>) -> bool {
            match shape {
                Shape::Model | Shape::Models | Shape::LegacyModel | Shape::TypedModel(_) => true,
                Shape::Struct { name, fields, .. } => {
                    visited.insert(name) && fields.iter().any(|f| walk(Shape::invoke(f.shape), visited))
                }
                Shape::Option(inner)
                | Shape::List(inner)
                | Shape::Map(inner)
                | Shape::OrderedMap(inner)
                | Shape::Ordered(_, inner)
                | Shape::Tagged { inner, .. } => walk(Shape::invoke(inner), visited),
                Shape::Upload | Shape::Skip | Shape::Leaf(_) | Shape::Scalar(_) | Shape::Dynamic => false,
            }
        }
        walk(self, &mut HashSet::new())
    }

    /// Validate a path against this shape before any value is decoded.
    pub fn check_path(&self, path: &[&str]) -> Result<(), PathError> {
        let mut target = *self;
        let mut remaining = path;
        loop {
            let mut candidate = target;
            while let Self::Option(inner) = candidate {
                candidate = Self::invoke(inner);
            }
            if protected_echo(candidate)
                || matches!(target, Self::Skip)
                || (matches!(candidate, Self::Skip) && !shape_factory_allowed())
            {
                return Err(PathError::Protected);
            }
            let Some((head, tail)) = remaining.split_first() else {
                return Ok(());
            };
            let (factory, next) = match target {
                Self::Struct { fields, key, .. } => {
                    let f = field(fields, head)?;
                    if key == Some(*head) || f.locked {
                        return Err(PathError::Protected);
                    }
                    (f.shape, tail)
                }
                Self::Option(inner) | Self::Tagged { inner, .. } => (inner, remaining),
                Self::List(inner) => {
                    index(head)?;
                    (inner, tail)
                }
                Self::Map(inner) | Self::OrderedMap(inner) | Self::Ordered(_, inner) => (inner, tail),
                Self::LegacyModel | Self::Dynamic => return Ok(()),
                Self::TypedModel(codec) if codec.legacy => return Ok(()),
                _ => return Err(PathError::Unknown),
            };
            target = Self::invoke(factory);
            remaining = next;
        }
    }

    /// Find a declared shape at a path for hook projection.
    pub fn shape_at(self, path: &[&str]) -> Option<Self> {
        let Some((head, tail)) = path.split_first() else {
            return Some(self);
        };
        match self {
            Self::Option(inner) | Self::Tagged { inner, .. } => Shape::invoke(inner).shape_at(path),
            Self::Struct { fields, .. } => Shape::invoke(field(fields, head).ok()?.shape).shape_at(tail),
            Self::List(inner) | Self::Map(inner) | Self::OrderedMap(inner) | Self::Ordered(_, inner) => {
                Shape::invoke(inner).shape_at(tail)
            }
            _ => None,
        }
    }

    /// Check browser integer bounds using the full shape after authorization and guards.
    pub fn browser_integers_in_range(self, path: &[&str], value: &Value) -> bool {
        if let Some((head, tail)) = path.split_first() {
            return match self {
                Self::Option(inner) | Self::Tagged { inner, .. } => {
                    Shape::invoke(inner).browser_integers_in_range(path, value)
                }
                Self::Struct { fields, .. } => field(fields, head).map_or(true, |f| {
                    f.as_string || Shape::invoke(f.shape).browser_integers_in_range(tail, value)
                }),
                Self::List(inner) | Self::Map(inner) | Self::OrderedMap(inner) | Self::Ordered(_, inner) => {
                    Shape::invoke(inner).browser_integers_in_range(tail, value)
                }
                _ => self.browser_integers_in_range(&[], value),
            };
        }
        match (self, value) {
            (Self::Option(inner) | Self::Tagged { inner, .. }, _) => {
                Shape::invoke(inner).browser_integers_in_range(&[], value)
            }
            (Self::Struct { fields, .. }, Value::Object(values)) => values.iter().all(|(name, value)| {
                field(fields, name).map_or(true, |f| {
                    f.as_string || Shape::invoke(f.shape).browser_integers_in_range(&[], value)
                })
            }),
            (Self::List(inner) | Self::Ordered(_, inner), Value::Array(values)) => values
                .iter()
                .all(|value| Shape::invoke(inner).browser_integers_in_range(&[], value)),
            (Self::Map(inner) | Self::OrderedMap(inner) | Self::Ordered(_, inner), Value::Object(values)) => {
                values
                    .values()
                    .all(|value| Shape::invoke(inner).browser_integers_in_range(&[], value))
            }
            (Self::Leaf(Leaf::Signed | Leaf::Unsigned) | Self::Scalar(ScalarCodec::EnumInteger(_)), _) => {
                integer_input_in_range(value)
            }
            (Self::Leaf(Leaf::Serde(check) | Leaf::DeferredSerde(check)), _) => {
                integer_tokens_in_range(value) && check(value)
            }
            (Self::Leaf(Leaf::Opaque) | Self::Dynamic | Self::LegacyModel | Self::TypedModel(_), _) => {
                integer_tokens_in_range(value)
            }
            _ => true,
        }
    }

    /// Strip protected echoes to determine whether there is a writable change.
    pub fn without_echoes(self, value: Value) -> Option<Value> {
        self.project_write(value, false, &Projection::Echo, &mut Vec::new())
    }

    /// Keep writable data and verified selectors for post-hook assignment.
    pub fn writable_value(self, value: Value, keep_id: bool) -> Option<Value> {
        self.project_write(value, keep_id, &Projection::Assignment, &mut Vec::new())
    }

    /// Deliver selectors for collection entries and newly created named rows.
    pub fn hook_value<T: Wire>(self, value: Value, state: &T, path: &[&str]) -> Option<Value> {
        let read = |path: &[&str]| state.read(path).is_ok();
        let column = |path: &[&str], key: &str| state.read_column(path, key);
        let mode = Projection::Hook {
            read: &read,
            column: &column,
        };
        let mut path = path.iter().map(|name| Some((*name).to_owned())).collect();
        self.project_write(value, false, &mode, &mut path)
    }

    fn project_write(
        self,
        value: Value,
        keep_id: bool,
        mode: &Projection<'_>,
        path: &mut Vec<Option<String>>,
    ) -> Option<Value> {
        match (self, value) {
            (Self::Option(inner) | Self::Tagged { inner, .. }, value) => {
                Shape::invoke(inner).project_write(value, keep_id, mode, path)
            }
            (Self::Struct { fields, key, .. }, Value::Object(mut object)) => {
                let was_empty = object.is_empty();
                object.retain(|name, value| {
                    let Ok(field) = field(fields, name) else {
                        return true;
                    };
                    let shape = Shape::invoke(field.shape);
                    if let Some(key) = key.filter(|key| *key == name.as_str()) {
                        return keep_id || mode.is_new(path, key);
                    }
                    if field.locked || protected_echo(shape) {
                        return false;
                    }
                    path.push(Some(name.clone()));
                    let child = shape.project_write(std::mem::take(value), false, mode, path);
                    path.pop();
                    if let Some(child) = child {
                        *value = child;
                        true
                    } else {
                        false
                    }
                });
                (was_empty || !object.is_empty()).then_some(Value::Object(object))
            }
            (Self::List(inner) | Self::Ordered(_, inner), Value::Array(values)) => {
                let mut visible = values.is_empty();
                let element = Shape::invoke(inner);
                let matched = mode.keyed_slots(path, element);
                let values = values
                    .into_iter()
                    .enumerate()
                    .map(|(index, value)| {
                        path.push(matched_slot(matched.as_ref(), &value, || index.to_string()));
                        let child = element.project_write(value, mode.collection_ids(), mode, path);
                        path.pop();
                        visible |= child.is_some();
                        child.unwrap_or_default()
                    })
                    .collect();
                visible.then_some(Value::Array(values))
            }
            (
                Self::Map(inner) | Self::OrderedMap(inner) | Self::Ordered(_, inner),
                Value::Object(mut values),
            ) => {
                let ordered = matches!(self, Self::Ordered(_, _) | Self::OrderedMap(_));
                let mut visible = values.is_empty();
                let element = Shape::invoke(inner);
                let matched = matches!(self, Self::Ordered(_, _))
                    .then(|| mode.keyed_slots(path, element))
                    .flatten();
                values.retain(|key, value| {
                    path.push(matched_slot(matched.as_ref(), value, || key.clone()));
                    let child =
                        element.project_write(std::mem::take(value), mode.collection_ids(), mode, path);
                    path.pop();
                    match child {
                        Some(child) => {
                            *value = child;
                            visible = true;
                            true
                        }
                        None => ordered,
                    }
                });
                visible.then_some(Value::Object(values))
            }
            (Self::TypedModel(codec), Value::Object(mut object))
                if codec.legacy && codec.collection.is_none() =>
            {
                let was_empty = object.is_empty();
                object.retain(|name, _| !codec.relation_codecs.iter().any(|relation| relation.name == name));
                (was_empty || !object.is_empty()).then_some(Value::Object(object))
            }
            (_, value) => Some(value),
        }
    }

    /// Compare a protected echo of the complete value, including observable order.
    pub fn same_protected_value(self, current: &Value, incoming: &Value) -> bool {
        self.echo_eq(current, incoming, false)
    }

    /// Identify an echo-only aggregate that leaves membership and key order untouched.
    pub fn same_echo_layout(self, current: &Value, incoming: &Value) -> bool {
        self.echo_eq(current, incoming, true)
    }

    fn echo_eq(self, current: &Value, incoming: &Value, partial: bool) -> bool {
        match (self, current, incoming) {
            (Self::Option(inner) | Self::Tagged { inner, .. }, a, b) => {
                Shape::invoke(inner).echo_eq(a, b, partial)
            }
            (Self::Struct { fields, key, .. }, Value::Object(a), Value::Object(b)) => {
                (partial || a.len() == b.len())
                    && b.iter().all(|(name, b)| {
                        a.get(name).is_some_and(|a| {
                            if key == Some(name.as_str()) {
                                return crate::php_json::wire_echo_eq(a, b);
                            }
                            field(fields, name).is_ok_and(|f| Shape::invoke(f.shape).echo_eq(a, b, partial))
                        })
                    })
            }
            (Self::List(inner) | Self::Ordered(_, inner), Value::Array(a), Value::Array(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b)
                        .all(|(a, b)| Shape::invoke(inner).echo_eq(a, b, partial))
            }
            (Self::Ordered(_, inner) | Self::OrderedMap(inner), Value::Object(a), Value::Object(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b)
                        .all(|((ka, a), (kb, b))| ka == kb && Shape::invoke(inner).echo_eq(a, b, partial))
            }
            (Self::Map(inner), Value::Object(a), Value::Object(b)) => {
                a.len() == b.len()
                    && b.iter().all(|(key, b)| {
                        a.get(key)
                            .is_some_and(|a| Shape::invoke(inner).echo_eq(a, b, partial))
                    })
            }
            (Self::TypedModel(codec), Value::Object(a), Value::Object(b)) if codec.legacy && partial => {
                b.iter().all(|(key, value)| a.get(key) == Some(value))
            }
            (_, a, b) => crate::php_json::wire_echo_eq(a, b),
        }
    }

    /// Ignore nullable and declared synthesizer wrappers when inspecting a path.
    pub fn unwrapped(mut self) -> Self {
        while let Self::Option(inner) | Self::Tagged { inner, .. } = self {
            self = Shape::invoke(inner);
        }
        self
    }

    /// Whether this whole-value edit could relax keyed collection membership.
    pub fn guards_collection_members(self) -> bool {
        match self.unwrapped() {
            Self::List(element) | Self::Ordered(_, element) => Shape::invoke(element).protects_membership(),
            _ => false,
        }
    }

    /// Hydrate a declared update-hook property before PHP's weak assignment.
    pub fn hook_argument(self, value: Value) -> Value {
        let shape = self.unwrapped();
        match shape {
            Self::Leaf(Leaf::Signed | Leaf::Unsigned | Leaf::Float | Leaf::Float32)
                if clears_scalar(shape, &value) =>
            {
                Value::Null
            }
            Self::Leaf(Leaf::Signed | Leaf::Unsigned) => php_hook_int(&value).map_or(value, Value::from),
            Self::Leaf(Leaf::Float | Leaf::Float32) => php_hook_float(&value)
                .and_then(Number::from_f64)
                .map_or(value, Value::Number),
            Self::Scalar(ScalarCodec::EnumInteger(_) | ScalarCodec::EnumString(_)) => {
                shape.enum_hook_argument(value)
            }
            _ => value,
        }
    }

    /// Apply authenticated enum metadata to a hook projection, including aggregate edits.
    pub fn snapshot_enum_hook_argument(self, mut value: Value, snapshot: &Value) -> Value {
        let Some((payload, meta)) = snapshot_tuple(snapshot) else {
            return value;
        };
        let shape = self.unwrapped();
        if let Shape::Scalar(codec @ (ScalarCodec::EnumInteger(_) | ScalarCodec::EnumString(_))) = shape
            && codec.meta().as_ref() == Some(meta)
        {
            return shape.enum_hook_argument(value);
        }

        // Snapshot metadata follows the wire slot, not the identity used to
        // approve protected Rust fields. The projection preserves wire slots.
        let visit = |key: &str, child: &mut Value| {
            if let Some(known) = snapshot_child(payload, key)
                && let Some(shape) = shape.shape_at(&[key])
            {
                *child = shape.snapshot_enum_hook_argument(std::mem::take(child), known);
            }
        };
        match &mut value {
            Value::Object(object) => object.iter_mut().for_each(|(key, child)| visit(key, child)),
            Value::Array(array) => array
                .iter_mut()
                .enumerate()
                .for_each(|(i, child)| visit(&i.to_string(), child)),
            _ => {}
        }
        value
    }

    fn enum_hook_argument(self, value: Value) -> Value {
        let Self::Scalar(codec) = self.unwrapped() else {
            return value;
        };
        if codec.clears(&value) {
            Value::Null
        } else {
            codec.edit(value.clone()).unwrap_or(value)
        }
    }

    /// Whether this property uses a Livewire form wrapper.
    pub fn is_form(&self) -> bool {
        match self {
            Self::Option(inner) => Shape::invoke(*inner).is_form(),
            Self::Tagged { form, .. } => *form,
            _ => false,
        }
    }

    /// The fields of a named struct, or an empty slice.
    pub fn fields(&self) -> &'static [Field] {
        if let Self::Struct { fields, .. } = self {
            fields
        } else if let Self::Tagged { inner, .. } = self {
            Shape::invoke(*inner).fields()
        } else {
            &[]
        }
    }
}

pub fn field<'a>(fields: &'a [Field], name: &str) -> Result<&'a Field, PathError> {
    fields.iter().find(|f| f.name == name).ok_or(PathError::Unknown)
}

type ReadColumn<'a> = dyn Fn(&[&str], &str) -> Result<serde_json::Map<String, Value>, PathError> + 'a;

enum Projection<'a> {
    Echo,
    Assignment,
    Hook {
        read: &'a dyn Fn(&[&str]) -> bool,
        column: &'a ReadColumn<'a>,
    },
}

impl Projection<'_> {
    fn collection_ids(&self) -> bool {
        !matches!(self, Self::Echo)
    }

    fn is_new(&self, path: &[Option<String>], key: &str) -> bool {
        match self {
            Self::Echo => false,
            Self::Assignment => !path.is_empty(),
            Self::Hook { read, .. } => {
                let Some(mut path) = live_path(path) else {
                    return true;
                };
                path.push(key);
                !read(&path)
            }
        }
    }

    // Keyed collection setters merge by row identity, not submitted slot.
    fn keyed_slots(&self, path: &[Option<String>], element: Shape) -> Option<KeyedSlots> {
        let Self::Hook { column, .. } = self else {
            return None;
        };
        let Shape::Struct { key: Some(key), .. } = element else {
            return None;
        };
        let slots = live_path(path)
            .and_then(|path| column(&path, key).ok())
            .into_iter()
            .flatten()
            .filter_map(|(slot, value)| Some((identity(&value).ok()?, slot)))
            .collect();
        Some((key, slots))
    }
}

type KeyedSlots = (&'static str, HashMap<String, String>);

fn matched_slot(
    matched: Option<&KeyedSlots>,
    row: &Value,
    position: impl FnOnce() -> String,
) -> Option<String> {
    match matched {
        Some((key, slots)) => slots.get(&identity(row.get(*key)?).ok()?).cloned(),
        None => Some(position()),
    }
}

fn live_path(path: &[Option<String>]) -> Option<Vec<&str>> {
    path.iter().map(Option::as_deref).collect()
}

// Null optional rows have no field, and therefore no matching identity.
pub(crate) fn read_row_field(row: &impl Wire, field: &str) -> Result<Value, PathError> {
    row.read(&[field]).or_else(|error| {
        if error == PathError::Unknown {
            Ok(Value::Null)
        } else {
            Err(error)
        }
    })
}

fn index(part: &str) -> Result<usize, PathError> {
    if !part.bytes().all(|b| b.is_ascii_digit()) || (part.len() > 1 && part.starts_with('0')) {
        return Err(PathError::Index);
    }
    // A dotted list index must fit a signed PHP integer before any live edit.
    let index: i64 = part.parse().map_err(|_| PathError::Index)?;
    usize::try_from(index).map_err(|_| PathError::Index)
}

/// Read an opaque or primitive leaf.
pub fn leaf_get(value: &impl Serialize, path: &[&str]) -> Result<Value, PathError> {
    if !path.is_empty() {
        return Err(PathError::Unknown);
    }
    serde_json::to_value(value).map_err(|_| PathError::Value)
}

/// Prepare an opaque or primitive leaf assignment.
pub fn leaf_edit<T: DeserializeOwned + 'static>(
    path: &[&str],
    value: Option<Value>,
    leaf: Leaf,
) -> Result<Edit<T>, PathError> {
    if !path.is_empty() {
        return Err(PathError::Unknown);
    }
    let next = decode_new(Shape::Leaf(leaf), value.ok_or(PathError::Value)?)?;
    Ok(Box::new(move |state| *state = next))
}

// Livewire v4.4.11, IntSynth.php and FloatSynth.php (MIT): empty optional numerics
// become null and numeric text is interpreted according to the declared leaf type.
pub(crate) fn coerce(leaf: Leaf, value: Value) -> Value {
    // Livewire 4.4.11 IntSynth/FloatSynth hand non-integral numerics to
    // PHP's weak property assignment, which truncates for integer fields.
    match (leaf, &value) {
        (Leaf::Signed | Leaf::Unsigned, Value::Bool(v)) => return Value::from(u8::from(*v)),
        (Leaf::Float | Leaf::Float32, Value::Bool(v)) => return Value::from(f64::from(u8::from(*v))),
        (Leaf::Signed | Leaf::Unsigned, Value::Number(n)) if n.as_str().contains(['.', 'e', 'E']) => {
            return n.as_f64().and_then(weak_integer).map_or(value, Value::Number);
        }
        _ => {}
    }
    let Value::String(s) = &value else { return value };
    let number = match leaf {
        Leaf::Opaque | Leaf::Serde(_) | Leaf::DeferredSerde(_) | Leaf::String => return value,
        Leaf::Bool => {
            return match s.as_str() {
                "true" | "1" | "on" | "yes" => Value::Bool(true),
                "false" | "0" | "off" | "no" => Value::Bool(false),
                _ => value,
            };
        }
        Leaf::Signed => match integer_text(s) {
            Some(text) => text.parse::<i128>().ok().and_then(Number::from_i128),
            None => s
                .trim_matches(php_space)
                .parse::<f64>()
                .ok()
                .and_then(weak_integer),
        },
        Leaf::Unsigned => match integer_text(s) {
            Some(text) => text.parse::<u128>().ok().and_then(Number::from_u128),
            None => s
                .trim_matches(php_space)
                .parse::<f64>()
                .ok()
                .and_then(weak_integer),
        },
        Leaf::Float | Leaf::Float32 => s
            .trim_matches(php_space)
            .parse::<f64>()
            .ok()
            .and_then(Number::from_f64),
    };
    number.map_or(value, Value::Number)
}

// Livewire v4.4.11, IntSynth.php and FloatSynth.php (MIT) only replace
// the input when the cast compares equal. PHP first classifies full numeric
// strings as signed integers or doubles, then compares in that numeric domain.
fn php_hook_int(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(value) => Some(i64::from(*value)),
        Value::String(value) => {
            let text = value.trim_matches(php_space);
            if let Ok(int) = text.parse::<i64>() {
                return Some(int);
            }
            let float = numeric_float(text)?;
            // PHP's string-to-int cast clamps a finite double at the bounds.
            let int = float as i64;
            (int as f64 == float).then_some(int)
        }
        Value::Number(value) => value.as_i64().or_else(|| {
            let float = value.as_f64()?;
            // A PHP float-to-int cast does not use string-cast saturation.
            weak_integer(float).filter(|_| float.fract() == 0.0)?.as_i64()
        }),
        _ => None,
    }
}

fn php_hook_float(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(value) => Some(f64::from(u8::from(*value))),
        Value::Number(value) => value.as_f64(),
        Value::String(value) => numeric_float(value.trim_matches(php_space)),
        _ => None,
    }
}

fn numeric_float(text: &str) -> Option<f64> {
    // Rust accepts named non-finite floats too. Only PHP's decimal numeric
    // strings are eligible, and Oxwire's values must be representable in JSON.
    if !text
        .bytes()
        .all(|b| matches!(b, b'0'..=b'9' | b'.' | b'+' | b'-' | b'e' | b'E'))
    {
        return None;
    }
    text.parse::<f64>().ok().filter(|f| f.is_finite())
}

fn snapshot_tuple(value: &Value) -> Option<(&Value, &serde_json::Map<String, Value>)> {
    let [payload, meta] = value.as_array()?.as_slice() else {
        return None;
    };
    let meta = meta.as_object()?;
    meta.get("s")?.as_str()?;
    Some((payload, meta))
}

fn snapshot_child<'a>(payload: &'a Value, key: &str) -> Option<&'a Value> {
    match payload {
        Value::Array(children) => children.as_slice().get(index(key).ok()?),
        _ => payload.get(key),
    }
}

/// Find the authenticated synth tuple at a property path.
pub fn snapshot_synth_at<'a>(data: &'a serde_json::Map<String, Value>, path: &[&str]) -> Option<&'a Value> {
    let (root, path) = path.split_first()?;
    let value = path.iter().try_fold(data.get(*root)?, |value, key| {
        snapshot_child(snapshot_tuple(value)?.0, key)
    })?;
    snapshot_tuple(value)?;
    Some(value)
}

fn php_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

pub(crate) fn weak_integer(value: f64) -> Option<Number> {
    // Only permit finite values in PHP's cast range, without saturation.
    if value >= i64::MIN as f64 && value < -(i64::MIN as f64) {
        Some(Number::from(value.trunc() as i64))
    } else {
        None
    }
}

fn clears_scalar(shape: Shape, value: &Value) -> bool {
    match shape {
        Shape::Leaf(Leaf::Signed | Leaf::Unsigned | Leaf::Float | Leaf::Float32) => {
            value.is_null() || value.as_str() == Some("")
        }
        Shape::Scalar(codec) => codec.clears(value),
        _ => false,
    }
}

fn integer_input_in_range(value: &Value) -> bool {
    match value {
        Value::String(text) => integer_text_in_range(text),
        Value::Number(n) => number_in_integer_range(n),
        _ => true,
    }
}

fn integer_text_in_range(text: &str) -> bool {
    integer_text(text).map_or_else(|| integer_cast_in_range(text), |text| text.parse::<i64>().is_ok())
}

fn number_in_integer_range(n: &Number) -> bool {
    if n.as_str().contains(['.', 'e', 'E']) {
        integer_cast_in_range(n.as_str())
    } else {
        n.as_i64().is_some()
    }
}

/// Structural metadata without application callbacks for request admission.
#[derive(Clone, Copy)]
pub struct StaticShape(StaticKind);

#[derive(Clone, Copy)]
enum StaticKind {
    Deferred,
    Leaf(fn(&Value) -> bool),
    Fields(&'static [(&'static str, StaticShape)]),
    Entries {
        resolve: fn() -> StaticShape,
        list: bool,
        map: bool,
    },
    Forward(fn() -> StaticShape),
    Tagged(fn() -> StaticShape),
}
impl StaticShape {
    /// Leave this subtree to the authorized shape walk.
    pub const DEFERRED: Self = Self(StaticKind::Deferred);
    /// Check a PHP integer including input encoded as text.
    pub const INTEGER: Self = Self(StaticKind::Leaf(integer_input_in_range));
    /// Check raw JSON numbers, leaving strings uninterpreted.
    pub const TOKENS: Self = Self(StaticKind::Leaf(integer_tokens_in_range));

    /// Describe the generated fields that are not explicitly encoded as text.
    pub const fn fields(fields: &'static [(&'static str, Self)]) -> Self {
        Self(StaticKind::Fields(fields))
    }

    /// Follow another type's metadata without invoking any Wire method.
    pub const fn wire<T: Wire>() -> Self {
        // Use a framework-owned thunk so recursive types do not evaluate
        // their own associated constant while constructing it.
        Self(StaticKind::Forward(|| T::__STATIC_SHAPE))
    }

    pub(crate) const fn tagged<T: Wire>() -> Self {
        Self(StaticKind::Tagged(|| T::__STATIC_SHAPE))
    }

    /// Walk values within a built-in list, map, or PHP ordered array.
    pub(crate) const fn entries<T: Wire>(list: bool, map: bool) -> Self {
        Self(StaticKind::Entries {
            resolve: || T::__STATIC_SHAPE,
            list,
            map,
        })
    }

    /// Check only structural facts, without calling any application method.
    pub fn in_range(self, path: &[&str], value: &Value) -> bool {
        self.check(path, value, 0)
    }

    fn check(self, path: &[&str], value: &Value, forwards: usize) -> bool {
        // Bound transparent metadata chains, including cycles. Descending
        // through a path or JSON container makes progress and resets the count.
        match self.0 {
            StaticKind::Deferred => true,
            StaticKind::Leaf(check) => check(value),
            StaticKind::Forward(resolve) | StaticKind::Tagged(resolve) if forwards < MAX_EDIT_DEPTH => {
                resolve().check(path, value, forwards + 1)
            }
            StaticKind::Forward(_) | StaticKind::Tagged(_) => true,
            StaticKind::Fields(fields) => {
                let lookup = |name: &str| fields.iter().find(|(field, _)| *field == name);
                if let Some((head, tail)) = path.split_first() {
                    lookup(head).is_none_or(|(_, field)| field.in_range(tail, value))
                } else {
                    value.as_object().is_none_or(|values| {
                        values.iter().all(|(name, value)| {
                            lookup(name).is_none_or(|(_, field)| field.in_range(&[], value))
                        })
                    })
                }
            }
            StaticKind::Entries { resolve, list, map } => {
                let inner = resolve();
                if let Some((head, tail)) = path.split_first() {
                    // Only list-only metadata describes a Vec index. PHP
                    // arrays can accept the same segment as a string key.
                    return (!list || map || index(head).is_ok()) && inner.in_range(tail, value);
                }
                match value {
                    Value::Array(values) if list => values.iter().all(|value| inner.in_range(&[], value)),
                    Value::Object(values) if map => values.values().all(|value| inner.in_range(&[], value)),
                    _ => true,
                }
            }
        }
    }
}

/// Type marker used by the derive to select an opaque range check.
pub struct SerdeLeaf<T>(pub std::marker::PhantomData<T>);

/// Select the structural check where available, otherwise defer application serde.
pub trait SerdeLeafShape {
    /// Build an opaque leaf policy without invoking the serde codec.
    fn serde_leaf_shape(self) -> Shape;
}

// The derive calls the method on &SerdeLeaf<T>. Stable method resolution
// uses this impl when T has a built-in schema, otherwise borrowing once
// more selects the fallback. Aliases resolve the same way as the actual types.
impl<T: StructuralSerde> SerdeLeafShape for &SerdeLeaf<T> {
    fn serde_leaf_shape(self) -> Shape {
        Shape::Leaf(Leaf::Serde(T::integers_in_range))
    }
}

impl<T: Serialize + DeserializeOwned + 'static> SerdeLeafShape for &&SerdeLeaf<T> {
    fn serde_leaf_shape(self) -> Shape {
        // A generic leaf may resolve to an integer only at instantiation.
        if is_primitive_integer::<T>() {
            Shape::Leaf(Leaf::Serde(integer_input_in_range))
        } else {
            Shape::Leaf(Leaf::DeferredSerde(serde_integers_in_range::<T>))
        }
    }
}

/// Fallback metadata for opaque application types.
pub trait SerdeIntegerShape {
    /// Inspect raw integer tokens, without interpreting strings via application serde.
    const INTEGER_SHAPE: StaticShape;
}

impl<T: 'static> SerdeIntegerShape for SerdeLeaf<T> {
    const INTEGER_SHAPE: StaticShape = StaticShape(StaticKind::Leaf(|value| {
        integer_tokens_in_range(value) && (!is_primitive_integer::<T>() || integer_input_in_range(value))
    }));
}

// The inherent constant wins only for core's private structural serde types.
// All function pointers in early metadata are installed by core, never by a derive caller.
#[allow(private_bounds)]
impl<T: StructuralSerde> SerdeLeaf<T> {
    /// Use the built-in representation to distinguish integer text and keys.
    pub const INTEGER_SHAPE: StaticShape = StaticShape(StaticKind::Leaf(|value| {
        integer_tokens_in_range(value) && T::integers_in_range(value)
    }));
}

// This private trait describes only built-in serde representations. Its
// checks inspect the raw JSON and cannot invoke user-provided codecs.
trait StructuralSerde {
    const INTEGER: bool = false;

    fn integers_in_range(_: &Value) -> bool {
        true
    }
}

macro_rules! structural_integer {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl StructuralSerde for $ty {
                const INTEGER: bool = true;

                fn integers_in_range(value: &Value) -> bool {
                    integer_input_in_range(value)
                }
            }
        )+

        fn is_primitive_integer<T: 'static>() -> bool {
            use std::any::TypeId;
            [$(TypeId::of::<$ty>()),+].contains(&TypeId::of::<T>())
        }
    };
}

structural_integer!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);
impl StructuralSerde for String {}
impl StructuralSerde for bool {}
impl StructuralSerde for char {}
impl StructuralSerde for f32 {}
impl StructuralSerde for f64 {}
impl StructuralSerde for () {}
impl StructuralSerde for Value {}

impl<T: StructuralSerde> StructuralSerde for Option<T> {
    fn integers_in_range(value: &Value) -> bool {
        value.is_null() || T::integers_in_range(value)
    }
}

impl<T: StructuralSerde> StructuralSerde for Vec<T> {
    fn integers_in_range(value: &Value) -> bool {
        value
            .as_array()
            .is_none_or(|values| values.iter().all(T::integers_in_range))
    }
}

fn structural_map_integers<K: StructuralSerde, V: StructuralSerde>(value: &Value) -> bool {
    value.as_object().is_none_or(|entries| {
        entries
            .iter()
            .all(|(key, value)| (!K::INTEGER || integer_text_in_range(key)) && V::integers_in_range(value))
    })
}

impl<K: StructuralSerde, V: StructuralSerde> StructuralSerde for BTreeMap<K, V> {
    fn integers_in_range(value: &Value) -> bool {
        structural_map_integers::<K, V>(value)
    }
}

impl<K: StructuralSerde, V: StructuralSerde, S> StructuralSerde for HashMap<K, V, S> {
    fn integers_in_range(value: &Value) -> bool {
        structural_map_integers::<K, V>(value)
    }
}

impl<K: StructuralSerde, V: StructuralSerde, S> StructuralSerde for IndexMap<K, V, S> {
    fn integers_in_range(value: &Value) -> bool {
        structural_map_integers::<K, V>(value)
    }
}

fn serde_integers_in_range<T: Serialize + DeserializeOwned>(value: &Value) -> bool {
    // A wide key or string can be legitimate text. Only probe suspicious
    // input, and keep serde's typed integers distinct from text even in keys.
    fn needs_probe(value: &Value) -> bool {
        match value {
            Value::String(text) => !integer_text_in_range(text),
            Value::Array(values) => values.iter().any(needs_probe),
            Value::Object(values) => values
                .iter()
                .any(|(key, value)| !integer_text_in_range(key) || needs_probe(value)),
            Value::Number(n) => !number_in_integer_range(n),
            _ => false,
        }
    }

    !needs_probe(value)
        || serde_json::from_value::<T>(value.clone()).is_ok_and(|decoded| {
            decoded
                .serialize(&mut serde_json::Serializer::with_formatter(
                    std::io::sink(),
                    PhpIntegerFormatter,
                ))
                .is_ok()
        })
}

// serde_json calls the integer formatter methods for typed map keys before
// quoting them. Plain string keys use the string formatter instead.
struct PhpIntegerFormatter;

macro_rules! check_wide_integer {
    ($method:ident, $ty:ty) => {
        fn $method<W: ?Sized + std::io::Write>(&mut self, _: &mut W, value: $ty) -> std::io::Result<()> {
            i64::try_from(value)
                .map(drop)
                .map_err(|_| std::io::Error::other("opaque integer is outside the PHP range"))
        }
    };
}

impl serde_json::ser::Formatter for PhpIntegerFormatter {
    check_wide_integer!(write_i128, i128);
    check_wide_integer!(write_u64, u64);
    check_wide_integer!(write_u128, u128);
}

// An opaque value can hide typed integers anywhere in its serde representation.
fn integer_tokens_in_range(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.as_str().contains(['.', 'e', 'E']) || n.as_i64().is_some(),
        Value::Array(values) => values.iter().all(integer_tokens_in_range),
        Value::Object(values) => values.values().all(integer_tokens_in_range),
        _ => true,
    }
}

fn integer_cast_in_range(input: &str) -> bool {
    let Some((negative, whole, fractional, exponent)) = decimal_parts(input) else {
        // Leave nonnumeric input to the declared type's validator.
        return true;
    };
    let mut significant = whole.bytes().chain(fractional.bytes()).peekable();
    let mut integral_len = (whole.len() as i64).saturating_add(exponent);
    while significant.next_if_eq(&b'0').is_some() {
        integral_len = integral_len.saturating_sub(1);
    }
    let bound = if negative {
        "9223372036854775808"
    } else {
        "9223372036854775807"
    };
    // Compare the truncated decimal magnitude before any weak PHP float
    // conversion can round an out-of-range value back into range.
    if significant.peek().is_some()
        && (integral_len > 19
            || integral_len == 19
                && significant
                    .chain(std::iter::repeat(b'0'))
                    .take(19)
                    .cmp(bound.bytes())
                    .is_gt())
    {
        return false;
    }
    // A non-integral numeric string or a JSON float takes PHP's double
    // path. It must also survive the same weak cast used at assignment.
    input
        .trim_matches(php_space)
        .parse::<f64>()
        .ok()
        .and_then(weak_integer)
        .is_some()
}

fn decimal_parts(input: &str) -> Option<(bool, &str, &str, i64)> {
    let input = input.trim_matches(php_space);
    let (negative, input) = if let Some(rest) = input.strip_prefix('-') {
        (true, rest)
    } else {
        (false, input.strip_prefix('+').unwrap_or(input))
    };
    let (mantissa, exponent) = if let Some((mantissa, power)) = input.split_once(['e', 'E']) {
        // Overflowing exponents are still numeric. Clamp the exponent,
        // not the value, so the range check can classify huge and tiny inputs.
        let magnitude = power.strip_prefix(['+', '-']).unwrap_or(power);
        if magnitude.is_empty() || !magnitude.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let exponent = power.parse::<i64>().unwrap_or_else(|_| {
            if power.starts_with('-') {
                i64::MIN
            } else {
                i64::MAX
            }
        });
        (mantissa, exponent)
    } else {
        (input, 0)
    };
    let (whole, fractional) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if (whole.is_empty() && fractional.is_empty())
        || !whole
            .bytes()
            .chain(fractional.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }

    Some((negative, whole, fractional, exponent))
}

// Use decimal digits, not a floating-point cast, so text updates never round a wide integer.
fn integer_text(input: &str) -> Option<String> {
    let (negative, whole, fractional, exponent) = decimal_parts(input)?;
    let digits = format!("{whole}{fractional}");
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return Some("0".to_owned());
    }
    let shift = exponent.checked_sub(i64::try_from(fractional.len()).ok()?)?;
    let (digits, padding) = if shift < 0 {
        let cut = usize::try_from(shift.unsigned_abs()).ok()?;
        let (kept, dropped) = digits.split_at_checked(digits.len().checked_sub(cut)?)?;
        if !dropped.bytes().all(|b| b == b'0') {
            return None;
        }
        (kept, 0)
    } else {
        (digits, usize::try_from(shift).ok()?)
    };
    if digits.len().checked_add(padding)? > 39 {
        return None;
    }
    let mut output = String::new();
    if negative {
        output.push('-');
    }
    output.push_str(digits);
    output.extend(std::iter::repeat_n('0', padding));
    Some(output)
}

/// Check the combined path and value depth before staging an edit.
pub fn check_edit_depth(depth: usize, value: &Value) -> Result<(), PathError> {
    if depth > MAX_EDIT_DEPTH {
        return Err(PathError::Depth);
    }
    match value {
        Value::Array(children) => children.iter().try_for_each(|v| check_edit_depth(depth + 1, v)),
        Value::Object(children) => children.values().try_for_each(|v| check_edit_depth(depth + 1, v)),
        _ => Ok(()),
    }
}

/// Validate plain browser input then decode a new typed value.
pub fn decode_new<T: DeserializeOwned>(shape: Shape, value: Value) -> Result<T, PathError> {
    check_edit_depth(0, &value)?;
    let value = normalize_new(shape, value)?;
    fn validate(value: &Value) -> Result<(), PathError> {
        match value {
            Value::Object(object) if object.keys().any(|key| crate::json::reserved_key(key)) => {
                Err(PathError::Value)
            }
            Value::Object(object) => object.values().try_for_each(validate),
            Value::Array(values) => values.iter().try_for_each(validate),
            _ => Ok(()),
        }
    }
    validate(&value)?;
    serde_json::from_value(value).map_err(|_| PathError::Value)
}

fn normalize_new(shape: Shape, value: Value) -> Result<Value, PathError> {
    Ok(match shape {
        Shape::Leaf(leaf) => {
            if clears_scalar(shape, &value) {
                return Err(PathError::RequiredScalar);
            }
            let value = coerce(leaf, value);
            if matches!(leaf, Leaf::Float | Leaf::Float32)
                && !value.as_f64().is_some_and(|n| {
                    n.is_finite() && (!matches!(leaf, Leaf::Float32) || (n as f32).is_finite())
                })
            {
                return Err(PathError::Value);
            }
            value
        }
        Shape::Scalar(codec) => codec.edit(value)?,
        Shape::Tagged { inner, .. } => normalize_new(Shape::invoke(inner), value)?,
        Shape::Dynamic => {
            serde_json::to_value(crate::PhpValue::from_plain(value)?).map_err(|_| PathError::Value)?
        }
        Shape::Ordered(_, inner) => {
            let entries = crate::value::entries(value)?;
            crate::value::ordered_value(
                entries
                    .into_iter()
                    .map(|(key, value)| Ok((key, normalize_new(Shape::invoke(inner), value)?)))
                    .collect::<Result<_, PathError>>()?,
            )
        }
        Shape::Model
        | Shape::Models
        | Shape::LegacyModel
        | Shape::Upload
        | Shape::Skip
        | Shape::TypedModel(_) => {
            return Err(PathError::Protected);
        }
        Shape::Option(inner) => {
            if Shape::invoke(inner).protects_membership() && value.is_null() {
                return Err(PathError::Protected);
            }
            if value.is_null() || clears_scalar(Shape::invoke(inner), &value) {
                Value::Null
            } else {
                normalize_new(Shape::invoke(inner), value)?
            }
        }
        Shape::Struct { fields, key, .. } => {
            let Value::Object(mut object) = value else {
                return Err(PathError::Value);
            };
            if key.is_some_and(|key| !object.contains_key(key)) {
                return Err(PathError::Protected);
            }
            for (name, value) in &mut object {
                let f = field(fields, name)?;
                if f.locked {
                    return Err(PathError::Protected);
                }
                *value = normalize_new(Shape::invoke(f.shape), std::mem::take(value))?;
            }
            Value::Object(object)
        }
        Shape::List(inner) => {
            let Value::Array(values) = value else {
                return Err(PathError::Value);
            };
            Value::Array(
                values
                    .into_iter()
                    .map(|value| normalize_new(Shape::invoke(inner), value))
                    .collect::<Result<_, _>>()?,
            )
        }
        Shape::Map(inner) | Shape::OrderedMap(inner) => {
            let Value::Object(values) = value else {
                return Err(PathError::Value);
            };
            Value::Object(
                values
                    .into_iter()
                    .map(|(key, value)| Ok((key, normalize_new(Shape::invoke(inner), value)?)))
                    .collect::<Result<_, PathError>>()?,
            )
        }
    })
}

macro_rules! integer_shape_for_leaf {
    (Signed) => {
        StaticShape::INTEGER
    };
    (Unsigned) => {
        StaticShape::INTEGER
    };
    (Opaque) => {
        StaticShape::TOKENS
    };
    ($other:ident) => {
        StaticShape::DEFERRED
    };
}

macro_rules! leaves {
    ($leaf:ident; $($ty:ty),+ $(,)?) => {$(
        impl Wire for $ty {
            const __STATIC_SHAPE: StaticShape = integer_shape_for_leaf!($leaf);
            fn shape() -> Shape { Shape::Leaf(Leaf::$leaf) }
            fn read(&self, path: &[&str]) -> Result<Value, PathError> { leaf_get(self, path) }
            fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
                leaf_edit(path, value, Leaf::$leaf)
            }
        }
    )+};
}

leaves!(Signed; i8, i16, i32, i64, i128, isize);
leaves!(Unsigned; u8, u16, u32, u64, u128, usize);
macro_rules! float {
    ($($ty:ty => $leaf:ident),*) => {$(
        impl Wire for $ty {
            fn shape() -> Shape { Shape::Leaf(Leaf::$leaf) }
            fn read(&self, path: &[&str]) -> Result<Value, PathError> { leaf_get(self, path) }
            fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
                let edit: Edit<Self> = leaf_edit(path, value, Leaf::$leaf)?;
                // serde will accept a finite f64 that overflows an f32.
                let mut next = Self::default();
                edit(&mut next);
                if !next.is_finite() {
                    return Err(PathError::Value);
                }
                Ok(Box::new(move |state| *state = next))
            }
            fn snapshot_value(&self) -> Result<Value, crate::Error> {
                if !self.is_finite() {
                    return Err(crate::Error::Dehydrate);
                }
                snapshot_serde(self)
            }
        }
    )*};
}
float!(f32 => Float32, f64 => Float);
leaves!(Opaque; char, (), Value);
leaves!(String; String);
leaves!(Bool; bool);

/// A model's key, not the model itself. Browser writes are always refused.
///
/// A later adapter can load the model after snapshot hydration.
///
/// ```
/// let post = oxwire_core::ModelKey(12_u64);
/// assert_eq!(post.0, 12);
/// ```
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ModelKey<K>(
    /// The application-selected key.
    pub K,
);

impl<K: Serialize + DeserializeOwned + 'static> Wire for ModelKey<K> {
    fn shape() -> Shape {
        Shape::Model
    }
    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        leaf_get(&(), path)
    }
    fn edit(&self, _: &[&str], _: Option<Value>) -> Result<Edit<Self>, PathError> {
        Err(PathError::Protected)
    }
}

/// An opaque upload handle. Creation and validation are the adapter's responsibility.
///
/// ```
/// let handle = oxwire_core::UploadHandle("server-issued-handle".into());
/// assert_eq!(serde_json::to_value(handle)?, "server-issued-handle");
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct UploadHandle(
    /// The server-issued handle.
    pub String,
);

impl Wire for UploadHandle {
    fn shape() -> Shape {
        Shape::Upload
    }
    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        leaf_get(self, path)
    }
    fn edit(&self, _: &[&str], _: Option<Value>) -> Result<Edit<Self>, PathError> {
        Err(PathError::Protected)
    }
}

impl<T: Wire> Wire for Option<T> {
    const __STATIC_SHAPE: StaticShape = StaticShape::wire::<T>();

    fn snapshot_value(&self) -> Result<Value, crate::Error> {
        self.as_ref().map_or(Ok(Value::Null), Wire::snapshot_value)
    }
    fn shape() -> Shape {
        Shape::Option(T::shape)
    }
    fn validate_input(path: &[&str], value: Option<&Value>) -> Result<(), PathError> {
        if path.is_empty()
            && value.is_none_or(|value| value.is_null() || clears_scalar(Shape::invoke(T::shape), value))
        {
            return Ok(());
        }
        T::validate_input(path, value)
    }
    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        match self {
            Some(value) => value.read(path),
            None => leaf_get(&(), path),
        }
    }
    fn read_column(&self, path: &[&str], field: &str) -> Result<serde_json::Map<String, Value>, PathError> {
        self.as_ref().ok_or(PathError::Unknown)?.read_column(path, field)
    }
    fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        edit_option(self, path, value, false)
    }

    fn edit_after_hook(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        edit_option(self, path, value, true)
    }
}

fn edit_option<T: Wire>(
    state: &Option<T>,
    path: &[&str],
    value: Option<Value>,
    after_hook: bool,
) -> Result<Edit<Option<T>>, PathError> {
    // Option<ModelKey<_>> and Option<UploadHandle> do not have a writable outer shell.
    let shape = Shape::invoke(T::shape);
    if matches!(shape, Shape::Model | Shape::Models | Shape::Upload | Shape::Skip) {
        return Err(PathError::Protected);
    }
    if path.is_empty() && value.as_ref().is_none_or(Value::is_null) {
        if shape.protects_membership() {
            return Err(PathError::Protected);
        }
        return Ok(Box::new(|state| *state = None));
    }
    if let Some(inner) = state {
        if !path.is_empty() || shape.protected() {
            let edit = if after_hook {
                inner.edit_after_hook(path, value)
            } else {
                inner.edit(path, value)
            }?;
            return Ok(Box::new(move |state| {
                if let Some(inner) = state {
                    edit(inner);
                }
            }));
        }
    } else if !path.is_empty() {
        return Err(PathError::Unknown);
    }
    let next = decode_new(Shape::invoke(Option::<T>::shape), value.ok_or(PathError::Value)?)?;
    Ok(Box::new(move |state| *state = next))
}

impl<T: Wire> Wire for Vec<T> {
    const __STATIC_SHAPE: StaticShape = StaticShape::entries::<T>(true, false);

    fn snapshot_value(&self) -> Result<Value, crate::Error> {
        self.iter()
            .map(Wire::snapshot_value)
            .collect::<Result<_, _>>()
            .map(Value::Array)
    }
    fn shape() -> Shape {
        Shape::List(T::shape)
    }
    fn validate_input(path: &[&str], value: Option<&Value>) -> Result<(), PathError> {
        if let Some((head, tail)) = path.split_first() {
            index(head)?;
            return T::validate_input(tail, value);
        }
        value.map_or(Ok(()), |value| {
            value
                .as_array()
                .ok_or(PathError::Value)?
                .iter()
                .try_for_each(|value| T::validate_input(&[], Some(value)))
        })
    }
    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        if let Some((head, tail)) = path.split_first() {
            self.as_slice()
                .get(index(head)?)
                .ok_or(PathError::Index)?
                .read(tail)
        } else {
            self.iter()
                .map(|v| v.read(&[]))
                .collect::<Result<_, _>>()
                .map(Value::Array)
        }
    }
    fn read_column(&self, path: &[&str], field: &str) -> Result<serde_json::Map<String, Value>, PathError> {
        if let Some((head, tail)) = path.split_first() {
            return self
                .as_slice()
                .get(index(head)?)
                .ok_or(PathError::Index)?
                .read_column(tail, field);
        }
        self.iter()
            .enumerate()
            .map(|(i, row)| Ok((i.to_string(), read_row_field(row, field)?)))
            .collect()
    }
    fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        edit_vec(self, path, value, false)
    }

    fn edit_after_hook(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        edit_vec(self, path, value, true)
    }
}

fn edit_vec<T: Wire>(
    items: &[T],
    path: &[&str],
    value: Option<Value>,
    after_hook: bool,
) -> Result<Edit<Vec<T>>, PathError> {
    let element = Shape::invoke(T::shape);
    let protected = element.protected();
    let Some((head, tail)) = path.split_first() else {
        let value = value.ok_or(if protected {
            PathError::Protected
        } else {
            PathError::Value
        })?;
        if !protected {
            let next = decode_new(Shape::invoke(Vec::<T>::shape), value)?;
            return Ok(Box::new(move |state| *state = next));
        }
        return keyed_edit(
            items,
            element,
            value,
            !after_hook && element.protects_membership(),
        );
    };
    let i = index(head)?;
    if i > items.len() {
        return Err(PathError::Index);
    }
    if i == items.len() {
        if !tail.is_empty() || value.is_none() {
            return Err(PathError::Index);
        }
        let value = value.ok_or(PathError::Index)?;
        if protected {
            let Shape::Struct { key: Some(key), .. } = &element else {
                return Err(PathError::Protected);
            };
            let id = identity(value.get(*key).ok_or(PathError::Protected)?)?;
            let next: T = decode_new(element, value)?;
            if identity(&next.read(&[key])?)? != id {
                return Err(PathError::Protected);
            }
            for old in items {
                if identity(&old.read(&[key])?)? == id {
                    return Err(PathError::Protected);
                }
            }
            return Ok(Box::new(move |state| state.push(next)));
        }
        let next = decode_new(element, value)?;
        return Ok(Box::new(move |state| state.push(next)));
    }
    if value.is_none() && tail.is_empty() {
        if element.protects_membership() {
            return Err(PathError::Protected);
        }
        return Ok(Box::new(move |state| {
            state.remove(i);
        }));
    }
    let edit = if after_hook {
        items[i].edit_after_hook(tail, value)
    } else {
        items[i].edit(tail, value)
    }?;
    Ok(Box::new(move |state| edit(&mut state[i])))
}

enum ItemEdit<T> {
    Existing(usize, Edit<T>),
    New(T),
}

fn keyed_edit<T: Wire>(
    items: &[T],
    element: Shape,
    value: Value,
    keep_membership: bool,
) -> Result<Edit<Vec<T>>, PathError> {
    let Shape::Struct { key: Some(key), .. } = &element else {
        return Err(PathError::Protected);
    };
    let Value::Array(values) = value else {
        return Err(PathError::Value);
    };
    let mut existing = HashMap::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let id = identity(&item.read(&[key])?)?;
        if existing.insert(id, i).is_some() {
            return Err(PathError::Protected);
        }
    }
    let mut seen = HashSet::with_capacity(values.len());
    let mut edits = Vec::with_capacity(values.len());
    for row in values {
        let id = identity(row.get(*key).ok_or(PathError::Protected)?)?;
        if !seen.insert(id.clone()) {
            return Err(PathError::Protected);
        }
        edits.push(match existing.remove(&id) {
            Some(i) => ItemEdit::Existing(i, items[i].edit(&[], Some(row))?),
            None => {
                let next: T = decode_new(element, row)?;
                if identity(&next.read(&[key])?)? != id {
                    return Err(PathError::Protected);
                }
                ItemEdit::New(next)
            }
        });
    }
    if keep_membership && !existing.is_empty() {
        return Err(PathError::Protected);
    }
    Ok(Box::new(move |state| {
        let mut previous: Vec<_> = std::mem::take(state).into_iter().map(Some).collect();
        state.reserve(edits.len());
        for edit in edits {
            match edit {
                ItemEdit::Existing(i, edit) => {
                    if let Some(mut item) = previous[i].take() {
                        edit(&mut item);
                        state.push(item);
                    }
                }
                ItemEdit::New(item) => state.push(item),
            }
        }
    }))
}

pub(crate) fn identity(value: &Value) -> Result<String, PathError> {
    if !matches!(value, Value::Number(_) | Value::String(_) | Value::Bool(_)) {
        return Err(PathError::Protected);
    }
    serde_json::to_string(value).map_err(|_| PathError::Value)
}

macro_rules! map {
    ($map:ident $(, $hasher:ident)?; $remove:ident, $shape:ident) => {
        impl<T: Wire $(, $hasher: BuildHasher + Default + 'static)?> Wire
            for $map<String, T $(, $hasher)?> {
            const __STATIC_SHAPE: StaticShape = StaticShape::entries::<T>(false, true);

            fn snapshot_value(&self) -> Result<Value, crate::Error> {
                self.iter()
                    .map(|(key, value)| Ok((key.clone(), value.snapshot_value()?)))
                    .collect::<Result<_, _>>()
                    .map(Value::Object)
            }
            fn shape() -> Shape { Shape::$shape(T::shape) }
            fn validate_input(path: &[&str], value: Option<&Value>) -> Result<(), PathError> {
                if let Some((_, tail)) = path.split_first() {
                    return T::validate_input(tail, value);
                }
                value.map_or(Ok(()), |value| {
                    value.as_object().ok_or(PathError::Value)?.values()
                        .try_for_each(|value| T::validate_input(&[], Some(value)))
                })
            }
            fn read(&self, path: &[&str]) -> Result<Value, PathError> {
                if let Some((head, tail)) = path.split_first() {
                    self.get(*head).ok_or(PathError::Unknown)?.read(tail)
                } else {
                    self.iter().map(|(k, v)| Ok((k.clone(), v.read(&[])?))).collect::<Result<_, _>>().map(Value::Object)
                }
            }
            fn read_column(&self, path: &[&str], field: &str) -> Result<serde_json::Map<String, Value>, PathError> {
                if let Some((head, tail)) = path.split_first() {
                    return self.get(*head).ok_or(PathError::Unknown)?.read_column(tail, field);
                }
                self.iter().map(|(slot, row)| Ok((slot.clone(), read_row_field(row, field)?))).collect()
            }
            fn edit_after_hook(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
                if let Some((head, tail)) = path.split_first()
                    && !(tail.is_empty() && value.is_none())
                    && let Some(old) = self.get(*head)
                {
                    let key = (*head).to_owned();
                    let edit = old.edit_after_hook(tail, value)?;
                    return Ok(Box::new(move |state| {
                        if let Some(old) = state.get_mut(&key) { edit(old); }
                    }));
                }
                self.edit(path, value)
            }
            fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
                let protected = Shape::invoke(T::shape).protected();
                let Some((head, tail)) = path.split_first() else {
                    if protected { return Err(PathError::Protected); }
                    let next = decode_new(Shape::invoke(Self::shape), value.ok_or(PathError::Value)?)?;
                    return Ok(Box::new(move |state| *state = next));
                };
                let key = (*head).to_owned();
                if tail.is_empty() && value.is_none() {
                    if Shape::invoke(T::shape).protects_membership() { return Err(PathError::Protected); }
                    return Ok(Box::new(move |state| { state.$remove(&key); }));
                }
                if let Some(old) = self.get(*head) {
                    let edit = old.edit(tail, value)?;
                    return Ok(Box::new(move |state| {
                        if let Some(old) = state.get_mut(&key) { edit(old); }
                    }));
                }
                if !tail.is_empty() { return Err(PathError::Unknown); }
                let next = decode_new(Shape::invoke(T::shape), value.ok_or(PathError::Value)?)?;
                Ok(Box::new(move |state| { state.insert(key, next); }))
            }
        }
    };
}

map!(BTreeMap; remove, Map);
map!(HashMap, H; remove, Map);
map!(IndexMap, H; shift_remove, OrderedMap);

/// Whether the shape is a protected model or upload, including optional forms.
pub fn protected_echo(shape: Shape) -> bool {
    match shape {
        Shape::Model | Shape::Models | Shape::Upload => true,
        Shape::TypedModel(codec) => !codec.legacy,
        Shape::Option(inner) => protected_echo(Shape::invoke(inner)),
        _ => false,
    }
}

/// Integer or optional integer allowed to travel as text.
pub trait StringInteger: Wire {}
macro_rules! string_integers {
    ($($ty:ty),*) => { $(impl StringInteger for $ty {})* };
}
string_integers!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);
impl<T: StringInteger> StringInteger for Option<T> {}

/// Obtain the schema of a supported string-encoded integer.
pub fn as_string_shape<T: StringInteger>() -> Shape {
    Shape::invoke(T::shape)
}
/// Read a string-encoded integer as the browser sees it.
pub fn read_as_string<T: StringInteger>(state: &T, path: &[&str]) -> Result<Value, PathError> {
    match state.read(path)? {
        Value::Number(n) => Ok(Value::String(n.to_string())),
        value => Ok(value),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{Memo, SnapshotKeys, dehydrate};

    #[test]
    fn index_map_keeps_its_order_across_hydration() {
        assert!(matches!(
            IndexMap::<String, ModelKey<u32>>::shape(),
            Shape::OrderedMap(_)
        ));

        let mut map = IndexMap::from([("last".to_owned(), 1), ("first".to_owned(), 2)]);
        map.set(&Path::parse("second").unwrap(), json!("3e0")).unwrap();
        map.unset(&Path::parse("first").unwrap()).unwrap();
        let data = dehydrate(&map).unwrap();
        let keys = SnapshotKeys::new(b"test key", &[]).unwrap();
        let signed = keys.sign(&Memo::default(), &Default::default(), &data).unwrap();
        let restored: IndexMap<String, u32> = keys.verify(&signed).unwrap().hydrate().unwrap();
        assert_eq!(
            restored.keys().map(String::as_str).collect::<Vec<_>>(),
            ["last", "second"]
        );
    }

    #[test]
    fn php_integer_bounds_are_checked_before_destination_coercion() {
        for leaf in [Leaf::Signed, Leaf::Unsigned] {
            for text in [
                " 9223372036854775807 ",
                "-9223372036854775808",
                "-1e-9999",
                "1.25",
            ] {
                assert!(
                    Shape::Leaf(leaf).browser_integers_in_range(&[], &json!(text)),
                    "{text}"
                );
            }
            for text in [
                " 9223372036854775808 ",
                "-9223372036854775809",
                "-92233720368547758090e-1",
                "-9223372036854775809.1",
                "9.22337203685477581e18",
                "1e999999999999999999999999999",
            ] {
                assert!(
                    !Shape::Leaf(leaf).browser_integers_in_range(&[], &json!(text)),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn decimal_integer_coercion_does_not_round_or_saturate() {
        assert_eq!(integer_text("+000.1200e+3").as_deref(), Some("120"));
        assert_eq!(integer_text("-1.00").as_deref(), Some("-1"));
        assert_eq!(integer_text(".5e1").as_deref(), Some("5"));
        assert_eq!(integer_text("1.2e0"), None);
        assert_eq!(integer_text("1e999999999"), None);
        assert_eq!(integer_text("000.00"), Some("0".to_owned()));
        assert_eq!(integer_text("."), None);
        assert_eq!(
            integer_text("900719925474099300e-2").as_deref(),
            Some("9007199254740993")
        );
    }
}
