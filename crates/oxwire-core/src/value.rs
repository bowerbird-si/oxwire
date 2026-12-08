use std::{
    collections::{HashMap, HashSet},
    fmt,
    marker::PhantomData,
};

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::{Map, Value};

use crate::{
    PathError, Wire,
    wire::{Edit, Leaf, Shape, decode_new, identity, leaf_get, read_row_field},
};

/// A fixed scalar codec selected by the declared field, not by wire metadata.
#[derive(Clone, Copy)]
pub enum ScalarCodec {
    /// PHP backed enum with string backing.
    EnumString(&'static str),
    /// PHP backed enum with signed integer backing.
    EnumInteger(&'static str),
    /// PHP date type with an ATOM projection.
    Date(&'static str),
    /// Civil time string with no date or offset, not a PHP object tuple.
    Time,
    /// Laravel's Stringable value.
    Stringable,
}

impl ScalarCodec {
    pub(crate) fn meta(self) -> Option<Map<String, Value>> {
        Some(match self {
            Self::Time => return None,
            Self::EnumString(class) | Self::EnumInteger(class) => {
                Map::from_iter([("class".into(), class.into()), ("s".into(), "enm".into())])
            }
            Self::Date(kind) => Map::from_iter([("type".into(), kind.into()), ("s".into(), "cbn".into())]),
            Self::Stringable => Map::from_iter([("s".into(), "str".into())]),
        })
    }

    pub(crate) fn clears(self, value: &Value) -> bool {
        !matches!(self, Self::Stringable) && (value.is_null() || value.as_str() == Some(""))
    }

    pub(crate) fn snapshot(self, value: &Value) -> bool {
        match self {
            Self::EnumString(_) => value.as_str().is_some_and(|s| !s.is_empty()),
            Self::EnumInteger(_) => value.as_i64().is_some(),
            Self::Date(kind) => {
                matches!(
                    kind,
                    "native" | "nativeImmutable" | "carbon" | "carbonImmutable" | "illuminate"
                ) && value.as_str().is_some_and(crate::date::is_atom)
            }
            Self::Time => value
                .as_str()
                .is_some_and(|s| s.len() == 8 && s.parse::<crate::WireTime>().is_ok()),
            Self::Stringable => value.is_string(),
        }
    }

    pub(crate) fn edit(self, value: Value) -> Result<Value, PathError> {
        if self.clears(&value) {
            return Err(PathError::RequiredScalar);
        }
        let value = match self {
            Self::EnumInteger(_) => crate::wire::coerce(Leaf::Signed, value),
            Self::EnumString(_) => Value::String(php_enum_string(value)?),
            Self::Stringable => Value::String(php_string(value)?),
            Self::Date(_) => {
                return crate::date::edit_date(value.as_str().ok_or(PathError::Date)?).map(Value::String);
            }
            Self::Time => {
                let time: crate::WireTime = value.as_str().ok_or(PathError::Date)?.parse()?;
                return serde_json::to_value(time).map_err(|_| PathError::Date);
            }
        };
        if !self.snapshot(&value) {
            return Err(PathError::Value);
        }
        Ok(value)
    }
}

// Livewire passes the input to BackedEnum::from(string|int) in weak mode.
// PHP tries the integer arm for bools and floats before the string arm.
fn php_enum_string(value: Value) -> Result<String, PathError> {
    Ok(match value {
        Value::String(value) => value,
        Value::Bool(value) => u8::from(value).to_string(),
        Value::Number(number) => match number.as_i64() {
            Some(value) => value.to_string(),
            None => {
                let value = number
                    .as_f64()
                    .filter(|n| n.is_finite())
                    .ok_or(PathError::Value)?;
                if let Some(integer) = crate::wire::weak_integer(value) {
                    integer.to_string()
                } else {
                    // A float outside PHP's int range falls back to the
                    // string arm. At this magnitude PHP uses scientific
                    // notation with its default precision of 14 digits.
                    let scientific = format!("{value:.13E}");
                    let (mantissa, exponent) = scientific.split_once('E').ok_or(PathError::Value)?;
                    let mantissa = mantissa.trim_end_matches('0');
                    let trailing_zero = if mantissa.ends_with('.') { "0" } else { "" };
                    let exponent: i32 = exponent.parse().map_err(|_| PathError::Value)?;
                    format!("{mantissa}{trailing_zero}E{exponent:+}")
                }
            }
        },
        _ => return Err(PathError::Value),
    })
}

fn php_string(value: Value) -> Result<String, PathError> {
    Ok(match value {
        Value::String(value) => value,
        Value::Null | Value::Bool(false) => String::new(),
        Value::Bool(true) => "1".into(),
        Value::Number(number) => match number.as_i64() {
            Some(value) => value.to_string(),
            None => number
                .as_f64()
                .filter(|n| n.is_finite())
                .ok_or(PathError::Value)?
                .to_string(),
        },
        _ => return Err(PathError::Value),
    })
}

/// Prepare a whole-value write using the field's codec.
pub fn scalar_edit<T: Wire>(path: &[&str], value: Option<Value>) -> Result<Edit<T>, PathError> {
    if !path.is_empty() {
        return Err(PathError::Unknown);
    }
    let next = decode_new(Shape::invoke(T::shape), value.ok_or(PathError::Value)?)?;
    Ok(Box::new(move |state| *state = next))
}

/// Laravel's Stringable wire value. Use a String for a plain untagged value.
///
/// ~~~
/// use oxwire_core::WireString;
/// assert_eq!(WireString::from("café").as_str(), "café");
/// ~~~
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WireString(String);

impl WireString {
    /// Borrow the underlying string.
    ///
    /// ```
    /// let name = oxwire_core::WireString::from("Orchard");
    /// assert_eq!(name.as_str(), "Orchard");
    /// ```
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Take ownership of the underlying string.
    ///
    /// ```
    /// let name = oxwire_core::WireString::from("Orchard");
    /// assert_eq!(name.into_string(), "Orchard");
    /// ```
    pub fn into_string(self) -> String {
        self.0
    }
}

impl<S: Into<String>> From<S> for WireString {
    fn from(value: S) -> Self {
        Self(value.into())
    }
}

impl fmt::Display for WireString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl Wire for WireString {
    fn shape() -> Shape {
        Shape::Scalar(ScalarCodec::Stringable)
    }

    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        leaf_get(self, path)
    }

    fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        scalar_edit(path, value)
    }
}

/// A PHP array key. Canonical decimal strings that fit in i64 are integer keys.
///
/// ```
/// use oxwire_core::ArrayKey;
/// assert_eq!(ArrayKey::from("1"), ArrayKey::Int(1));
/// assert_eq!(ArrayKey::from("01"), ArrayKey::String("01".into()));
/// ```
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum ArrayKey {
    /// A signed PHP integer key.
    Int(i64),
    /// A literal string key.
    String(String),
}

impl From<i64> for ArrayKey {
    fn from(key: i64) -> Self {
        Self::Int(key)
    }
}

impl From<&str> for ArrayKey {
    fn from(key: &str) -> Self {
        match key.parse::<i64>() {
            Ok(number) if number.to_string() == key => Self::Int(number),
            _ => Self::String(key.to_owned()),
        }
    }
}

impl fmt::Display for ArrayKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(key) => key.fmt(f),
            Self::String(key) => key.fmt(f),
        }
    }
}

/// Ordered PHP keys, including sparse and mixed arrays.
///
/// ~~~
/// use oxwire_core::{Path, PhpArray, Wire};
/// let mut rows: PhpArray<String> = ["one".into(), "two".into()].into();
/// rows.unset(&Path::parse("0")?)?;
/// assert_eq!(rows.get(1).map(String::as_str), Some("two"));
/// # Ok::<(), oxwire_core::PathError>(())
/// ~~~
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpArray<T>(IndexMap<String, T>);

impl<T> Default for PhpArray<T> {
    fn default() -> Self {
        Self(IndexMap::new())
    }
}

impl<T> PhpArray<T> {
    /// Read an entry by its PHP key.
    ///
    /// ```
    /// let entries = oxwire_core::PhpArray::from(["first"]);
    /// assert_eq!(entries.get(0), Some(&"first"));
    /// ```
    pub fn get(&self, key: impl Into<ArrayKey>) -> Option<&T> {
        self.0.get(&key.into().to_string())
    }

    /// Insert or replace an entry without renumbering.
    ///
    /// ```
    /// let mut entries = oxwire_core::PhpArray::from(["first"]);
    /// entries.insert("label", "featured");
    /// assert_eq!(entries.get("label"), Some(&"featured"));
    /// ```
    pub fn insert(&mut self, key: impl Into<ArrayKey>, value: T) -> Option<T> {
        self.0.insert(key.into().to_string(), value)
    }

    /// Remove an entry without renumbering.
    ///
    /// ```
    /// let mut entries = oxwire_core::PhpArray::from(["first"]);
    /// assert_eq!(entries.remove(0), Some("first"));
    /// ```
    pub fn remove(&mut self, key: impl Into<ArrayKey>) -> Option<T> {
        self.0.shift_remove(&key.into().to_string())
    }

    /// Read entries in insertion order.
    ///
    /// ```
    /// let entries = oxwire_core::PhpArray::from(["first"]);
    /// assert_eq!(entries.iter().next(), Some((oxwire_core::ArrayKey::Int(0), &"first")));
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = (ArrayKey, &T)> {
        self.0.iter().map(|(key, value)| (key.as_str().into(), value))
    }
}

impl<T, const N: usize> From<[T; N]> for PhpArray<T> {
    fn from(items: [T; N]) -> Self {
        Self(
            items
                .into_iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v))
                .collect(),
        )
    }
}

impl<T: Serialize> Serialize for PhpArray<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if list_keys(self.0.keys()) {
            serializer.collect_seq(self.0.values())
        } else {
            self.0.serialize(serializer)
        }
    }
}

impl<'de, T: serde::de::DeserializeOwned> Deserialize<'de> for PhpArray<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        entries(Value::deserialize(deserializer)?)
            .map_err(D::Error::custom)?
            .into_iter()
            .map(|(key, value)| {
                serde_json::from_value(value)
                    .map(|child| (key, child))
                    .map_err(D::Error::custom)
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }
}

pub(crate) fn list_keys<'a>(keys: impl Iterator<Item = &'a String>) -> bool {
    keys.enumerate()
        .all(|(index, key)| key.parse::<usize>() == Ok(index) && key.len() == index.to_string().len())
}

pub(crate) fn entries(value: Value) -> Result<Map<String, Value>, PathError> {
    match value {
        Value::Object(entries) => Ok(entries),
        Value::Array(values) => Ok(values
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect()),
        _ => Err(PathError::Value),
    }
}

pub(crate) fn ordered_value(entries: Map<String, Value>) -> Value {
    if list_keys(entries.keys()) {
        Value::Array(entries.into_values().collect())
    } else {
        Value::Object(entries)
    }
}

/// Ordered array-shaped codec.
#[derive(Clone, Copy)]
pub enum OrderedKind {
    /// PHP array.
    Array,
    /// Laravel Collection with a fixed, application-declared label.
    Collection(&'static str),
    /// PHP stdClass, which projects through its cast-to-array shape.
    Object,
}

impl OrderedKind {
    pub(crate) fn meta(self) -> Map<String, Value> {
        match self {
            Self::Array => Map::from_iter([("s".into(), "arr".into())]),
            Self::Collection(class) => {
                Map::from_iter([("class".into(), class.into()), ("s".into(), "clctn".into())])
            }
            Self::Object => Map::from_iter([("s".into(), "std".into())]),
        }
    }
}

fn ordered_read<T: Wire>(map: &IndexMap<String, T>, path: &[&str]) -> Result<Value, PathError> {
    if let Some((head, tail)) = path.split_first() {
        return map.get(*head).ok_or(PathError::Unknown)?.read(tail);
    }
    map.iter()
        .map(|(key, value)| Ok((key.clone(), value.read(&[])?)))
        .collect::<Result<_, _>>()
        .map(ordered_value)
}

type EntriesEdit<T> = Edit<IndexMap<String, T>>;

fn ordered_edit<T: Wire>(
    map: &IndexMap<String, T>,
    kind: OrderedKind,
    path: &[&str],
    value: Option<Value>,
    after_hook: bool,
) -> Result<EntriesEdit<T>, PathError> {
    let shape = Shape::invoke(T::shape);
    let protected = shape.protected();
    let Some((head, tail)) = path.split_first() else {
        enum Entry<T> {
            New(T),
            Existing(String, Edit<T>),
        }
        let incoming = entries(value.ok_or(if protected {
            PathError::Protected
        } else {
            PathError::Value
        })?)?;
        let mut writes = Vec::with_capacity(incoming.len());
        let mut by_id = HashMap::new();
        let mut seen = HashSet::new();
        let id_field = if protected {
            let Shape::Struct { key: Some(field), .. } = shape else {
                return Err(PathError::Protected);
            };
            for (key, previous) in map {
                if by_id.insert(identity(&previous.read(&[field])?)?, key).is_some() {
                    return Err(PathError::Protected);
                }
            }
            Some(field)
        } else {
            None
        };
        for (key, value) in incoming {
            if crate::json::reserved_key(&key) {
                return Err(PathError::Value);
            }
            let entry = if let Some(field) = id_field {
                let id = identity(value.get(field).ok_or(PathError::Protected)?)?;
                if !seen.insert(id.clone()) {
                    return Err(PathError::Protected);
                }
                if let Some(old_key) = by_id.remove(&id) {
                    Entry::Existing(old_key.clone(), map[old_key].edit(&[], Some(value))?)
                } else {
                    let child: T = decode_new(shape, value)?;
                    if identity(&child.read(&[field])?)? != id {
                        return Err(PathError::Protected);
                    }
                    Entry::New(child)
                }
            } else if let Some(old) = map.get(&key) {
                Entry::Existing(key.clone(), old.edit(&[], Some(value))?)
            } else {
                Entry::New(decode_new(shape, value)?)
            };
            writes.push((key, entry));
        }
        if !after_hook && shape.protects_membership() && !by_id.is_empty() {
            return Err(PathError::Protected);
        }
        return Ok(Box::new(move |map| {
            let mut old = std::mem::take(map);
            for (key, value) in writes {
                match value {
                    Entry::New(next) => {
                        map.insert(key, next);
                    }
                    Entry::Existing(old_key, edit) => {
                        if let Some(mut item) = old.swap_remove(&old_key) {
                            edit(&mut item);
                            map.insert(key, item);
                        }
                    }
                }
            }
        }));
    };
    if crate::json::reserved_key(head) {
        return Err(PathError::Value);
    }
    let key = (*head).to_owned();
    if tail.is_empty() && value.is_none() {
        if shape.protects_membership() {
            return Err(PathError::Protected);
        }
        if matches!(kind, OrderedKind::Object) {
            return Err(PathError::UnsupportedUnset);
        }
        return Ok(Box::new(move |map| {
            map.shift_remove(&key);
        }));
    }
    if let Some(old) = map.get(*head) {
        let edit = if after_hook {
            old.edit_after_hook(tail, value)
        } else {
            old.edit(tail, value)
        }?;
        return Ok(Box::new(move |map| {
            if let Some(old) = map.get_mut(&key) {
                edit(old);
            }
        }));
    }
    let Some(mut value) = value else {
        return Ok(Box::new(|_| {}));
    };
    crate::wire::check_edit_depth(path.len(), &value)?;
    for part in tail.iter().rev() {
        value = Value::Object(Map::from_iter([((*part).to_owned(), value)]));
    }
    let child = if protected {
        let Shape::Struct { key: Some(field), .. } = shape else {
            return Err(PathError::Protected);
        };
        let id = identity(value.get(field).ok_or(PathError::Protected)?)?;
        let child: T = decode_new(shape, value)?;
        if identity(&child.read(&[field])?)? != id {
            return Err(PathError::Protected);
        }
        for previous in map.values() {
            if identity(&previous.read(&[field])?)? == id {
                return Err(PathError::Protected);
            }
        }
        child
    } else {
        decode_new(shape, value)?
    };
    Ok(Box::new(move |map| {
        map.insert(key, child);
    }))
}

impl<T: Wire> Wire for PhpArray<T> {
    const __STATIC_SHAPE: crate::wire::StaticShape = crate::wire::StaticShape::entries::<T>(true, true);

    fn snapshot_value(&self) -> Result<Value, crate::Error> {
        self.0
            .iter()
            .map(|(key, value)| Ok((key.clone(), value.snapshot_value()?)))
            .collect::<Result<_, _>>()
            .map(ordered_value)
    }
    fn shape() -> Shape {
        Shape::Ordered(OrderedKind::Array, T::shape)
    }

    fn validate_input(path: &[&str], value: Option<&Value>) -> Result<(), PathError> {
        if let Some((_, tail)) = path.split_first() {
            return T::validate_input(tail, value);
        }
        match value {
            Some(Value::Array(values)) => values
                .iter()
                .try_for_each(|value| T::validate_input(&[], Some(value))),
            Some(Value::Object(values)) => values
                .values()
                .try_for_each(|value| T::validate_input(&[], Some(value))),
            None => Ok(()),
            _ => Err(PathError::Value),
        }
    }

    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        ordered_read(&self.0, path)
    }

    fn read_column(&self, path: &[&str], field: &str) -> Result<Map<String, Value>, PathError> {
        if let Some((head, tail)) = path.split_first() {
            return self
                .0
                .get(*head)
                .ok_or(PathError::Unknown)?
                .read_column(tail, field);
        }
        self.0
            .iter()
            .map(|(slot, row)| Ok((slot.clone(), read_row_field(row, field)?)))
            .collect()
    }

    fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        let edit = ordered_edit(&self.0, OrderedKind::Array, path, value, false)?;
        Ok(Box::new(move |state| edit(&mut state.0)))
    }

    fn edit_after_hook(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        let edit = ordered_edit(&self.0, OrderedKind::Array, path, value, true)?;
        Ok(Box::new(move |state| edit(&mut state.0)))
    }
}

/// Static label for a Laravel Collection-compatible type.
///
/// ```
/// use oxwire_core::{Collection, CollectionClass};
/// struct TagsCollection;
/// impl CollectionClass for TagsCollection { const PHP_CLASS: &'static str = "App\\TagsCollection"; }
/// let tags = Collection::<_, TagsCollection>::with_class(["rust"].into());
/// assert_eq!(tags.items().get(0), Some(&"rust"));
/// ```
pub trait CollectionClass: 'static {
    /// PHP collection class name emitted as metadata.
    const PHP_CLASS: &'static str;
}

/// The base Illuminate collection class.
///
/// ```
/// use oxwire_core::{CollectionClass, IlluminateCollection};
/// assert_eq!(IlluminateCollection::PHP_CLASS, "Illuminate\\Support\\Collection");
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IlluminateCollection;

impl CollectionClass for IlluminateCollection {
    const PHP_CLASS: &'static str = "Illuminate\\Support\\Collection";
}

/// Laravel Collection semantics over ordered PHP keys.
///
/// ~~~
/// use oxwire_core::{Collection, PhpArray};
/// let collection = Collection::new(PhpArray::from(["rust"]));
/// assert_eq!(collection.items().get(0), Some(&"rust"));
/// ~~~
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    transparent,
    bound(serialize = "T: Serialize", deserialize = "T: serde::de::DeserializeOwned")
)]
pub struct Collection<T, C = IlluminateCollection>(PhpArray<T>, #[serde(skip)] PhantomData<C>);

impl<T> Collection<T> {
    /// Wrap entries with the standard collection label.
    ///
    /// ```
    /// let tags = oxwire_core::Collection::new(["rust"].into());
    /// assert_eq!(tags.items().get(0), Some(&"rust"));
    /// ```
    pub fn new(items: PhpArray<T>) -> Self {
        Self::with_class(items)
    }
}

impl<T, C: CollectionClass> Collection<T, C> {
    /// Wrap entries with the statically chosen collection label.
    ///
    /// ```
    /// use oxwire_core::{Collection, IlluminateCollection};
    /// let tags = Collection::<_, IlluminateCollection>::with_class(["rust"].into());
    /// ```
    pub fn with_class(items: PhpArray<T>) -> Self {
        Self(items, PhantomData)
    }

    /// Borrow the ordered entries.
    ///
    /// ```
    /// let tags = oxwire_core::Collection::new(["rust"].into());
    /// assert_eq!(tags.items().get(0), Some(&"rust"));
    /// ```
    pub fn items(&self) -> &PhpArray<T> {
        &self.0
    }

    /// Edit entries directly in server code.
    ///
    /// ```
    /// let mut tags = oxwire_core::Collection::new(["rust"].into());
    /// tags.items_mut().insert(1, "blade");
    /// assert_eq!(tags.items().get(1), Some(&"blade"));
    /// ```
    pub fn items_mut(&mut self) -> &mut PhpArray<T> {
        &mut self.0
    }
}

impl<T, C> Default for Collection<T, C> {
    fn default() -> Self {
        Self(PhpArray::default(), PhantomData)
    }
}

impl<T: Wire, C: CollectionClass> Wire for Collection<T, C> {
    const __STATIC_SHAPE: crate::wire::StaticShape = crate::wire::StaticShape::entries::<T>(true, true);

    fn snapshot_value(&self) -> Result<Value, crate::Error> {
        self.0.snapshot_value()
    }
    fn shape() -> Shape {
        Shape::Ordered(OrderedKind::Collection(C::PHP_CLASS), T::shape)
    }

    fn validate_input(path: &[&str], value: Option<&Value>) -> Result<(), PathError> {
        if let Some((_, tail)) = path.split_first() {
            return T::validate_input(tail, value);
        }
        match value {
            Some(Value::Array(values)) => values
                .iter()
                .try_for_each(|value| T::validate_input(&[], Some(value))),
            Some(Value::Object(values)) => values
                .values()
                .try_for_each(|value| T::validate_input(&[], Some(value))),
            None => Ok(()),
            _ => Err(PathError::Value),
        }
    }

    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        self.0.read(path)
    }

    fn read_column(&self, path: &[&str], field: &str) -> Result<Map<String, Value>, PathError> {
        self.0.read_column(path, field)
    }

    fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        let edit = ordered_edit(
            &self.0.0,
            OrderedKind::Collection(C::PHP_CLASS),
            path,
            value,
            false,
        )?;
        Ok(Box::new(move |state| edit(&mut state.0.0)))
    }

    fn edit_after_hook(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        let edit = ordered_edit(
            &self.0.0,
            OrderedKind::Collection(C::PHP_CLASS),
            path,
            value,
            true,
        )?;
        Ok(Box::new(move |state| edit(&mut state.0.0)))
    }
}

/// Ordered stdClass properties. Unlike an array, a direct browser unset is unsupported.
///
/// ~~~
/// use oxwire_core::StdObject;
/// let mut object = StdObject::default();
/// object.fields_mut().insert("name", "Jane");
/// assert_eq!(object.fields().get("name"), Some(&"Jane"));
/// ~~~
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    transparent,
    bound(serialize = "T: Serialize", deserialize = "T: serde::de::DeserializeOwned")
)]
pub struct StdObject<T>(PhpArray<T>);

impl<T> Default for StdObject<T> {
    fn default() -> Self {
        Self(PhpArray::default())
    }
}

impl<T> StdObject<T> {
    /// Borrow the object's fields.
    ///
    /// ```
    /// let object = oxwire_core::StdObject::<String>::default();
    /// assert_eq!(object.fields().get("title"), None);
    /// ```
    pub fn fields(&self) -> &PhpArray<T> {
        &self.0
    }

    /// Edit fields directly in server code.
    ///
    /// ```
    /// let mut object = oxwire_core::StdObject::default();
    /// object.fields_mut().insert("title", "Draft");
    /// assert_eq!(object.fields().get("title"), Some(&"Draft"));
    /// ```
    pub fn fields_mut(&mut self) -> &mut PhpArray<T> {
        &mut self.0
    }
}

impl<T: Wire> Wire for StdObject<T> {
    const __STATIC_SHAPE: crate::wire::StaticShape = crate::wire::StaticShape::entries::<T>(true, true);

    fn snapshot_value(&self) -> Result<Value, crate::Error> {
        self.0.snapshot_value()
    }
    fn shape() -> Shape {
        Shape::Ordered(OrderedKind::Object, T::shape)
    }

    fn validate_input(path: &[&str], value: Option<&Value>) -> Result<(), PathError> {
        if let Some((_, tail)) = path.split_first() {
            return T::validate_input(tail, value);
        }
        match value {
            Some(Value::Array(values)) => values
                .iter()
                .try_for_each(|value| T::validate_input(&[], Some(value))),
            Some(Value::Object(values)) => values
                .values()
                .try_for_each(|value| T::validate_input(&[], Some(value))),
            None => Ok(()),
            _ => Err(PathError::Value),
        }
    }

    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        self.0.read(path)
    }

    fn read_column(&self, path: &[&str], field: &str) -> Result<Map<String, Value>, PathError> {
        self.0.read_column(path, field)
    }

    fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        let edit = ordered_edit(&self.0.0, OrderedKind::Object, path, value, false)?;
        Ok(Box::new(move |state| edit(&mut state.0.0)))
    }

    fn edit_after_hook(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        let edit = ordered_edit(&self.0.0, OrderedKind::Object, path, value, true)?;
        Ok(Box::new(move |state| edit(&mut state.0.0)))
    }
}

/// Heterogeneous PHP data with a closed set of codecs. A value submitted by
/// the browser cannot choose one of the object variants.
///
/// ~~~
/// use oxwire_core::{PhpArray, PhpValue, WireString};
/// let items = PhpArray::from([PhpValue::Stringable(WireString::from("rust")), PhpValue::Null]);
/// assert!(matches!(items.get(0), Some(PhpValue::Stringable(_))));
/// ~~~
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value")]
pub enum PhpValue {
    /// PHP null.
    #[default]
    Null,
    /// Ordinary boolean.
    Bool(bool),
    /// A JSON number, kept distinct from a string.
    Number(serde_json::Number),
    /// Ordinary string.
    String(String),
    /// PHP array.
    Array(PhpArray<PhpValue>),
    /// Laravel collection.
    Collection(Collection<PhpValue>),
    /// stdClass object.
    Object(StdObject<PhpValue>),
    /// Laravel Stringable.
    Stringable(WireString),
    /// An Illuminate date/time.
    Date(crate::Date),
}

#[derive(Deserialize)]
#[serde(remote = "PhpValue", tag = "kind", content = "value")]
enum StoredPhpValue {
    /// PHP null.
    Null,
    /// Ordinary boolean.
    Bool(bool),
    /// A JSON number, kept distinct from a string.
    Number(serde_json::Number),
    /// Ordinary string.
    String(String),
    /// PHP array.
    Array(PhpArray<PhpValue>),
    /// Laravel collection.
    Collection(Collection<PhpValue>),
    /// stdClass object.
    Object(StdObject<PhpValue>),
    /// Laravel Stringable.
    Stringable(WireString),
    /// An Illuminate date/time.
    Date(crate::Date),
}

thread_local! { static PLAIN_ARGUMENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

/// Deserialize an unsigned argument, treating dynamic values at every depth as plain JSON.
pub fn decode_argument<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, serde_json::Error> {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            PLAIN_ARGUMENT.set(self.0);
        }
    }
    let _restore = Restore(PLAIN_ARGUMENT.replace(true));
    serde_json::from_value(value)
}

impl<'de> Deserialize<'de> for PhpValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if PLAIN_ARGUMENT.get() {
            Self::from_plain(Value::deserialize(deserializer)?).map_err(D::Error::custom)
        } else {
            StoredPhpValue::deserialize(deserializer)
        }
    }
}

impl PhpValue {
    /// Construct a plain PHP value from JS data. An object or array here
    /// is an array, even if it happens to contain tuple-like fields.
    ///
    /// ```
    /// let state = oxwire_core::PhpValue::from_plain(serde_json::json!(true))?;
    /// assert_eq!(state, oxwire_core::PhpValue::Bool(true));
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    pub fn from_plain(value: Value) -> Result<Self, PathError> {
        crate::wire::check_edit_depth(0, &value)?;
        Self::from_plain_inner(value)
    }

    fn from_plain_inner(value: Value) -> Result<Self, PathError> {
        Ok(match value {
            Value::Null => Self::Null,
            Value::Bool(v) => Self::Bool(v),
            Value::Number(v) => Self::Number(v),
            Value::String(v) => Self::String(v),
            v => Self::Array(PhpArray(
                entries(v)?
                    .into_iter()
                    .map(|(key, value)| {
                        if crate::json::reserved_key(&key) {
                            return Err(PathError::Value);
                        }
                        Ok((key, Self::from_plain_inner(value)?))
                    })
                    .collect::<Result<_, PathError>>()?,
            )),
        })
    }
}

impl Wire for PhpValue {
    const __STATIC_SHAPE: crate::wire::StaticShape = crate::wire::StaticShape::TOKENS;

    fn snapshot_value(&self) -> Result<Value, crate::Error> {
        use serde_json::json;
        let (kind, inner) = match self {
            Self::Array(v) => ("Array", v.snapshot_value()?),
            Self::Collection(v) => ("Collection", v.snapshot_value()?),
            Self::Object(v) => ("Object", v.snapshot_value()?),
            Self::Date(v) => ("Date", v.snapshot_value()?),
            _ => return crate::wire::snapshot_serde(self),
        };
        Ok(json!({"kind": kind, "value": inner}))
    }

    fn shape() -> Shape {
        Shape::Dynamic
    }

    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        match self {
            Self::Null => leaf_get(&(), path),
            Self::Bool(value) => leaf_get(value, path),
            Self::Number(value) => leaf_get(value, path),
            Self::String(value) => leaf_get(value, path),
            Self::Array(value) => value.read(path),
            Self::Collection(value) => value.read(path),
            Self::Object(value) => value.read(path),
            Self::Stringable(value) => value.read(path),
            Self::Date(value) => value.read(path),
        }
    }

    fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        macro_rules! edit_same {
            ($inner:ident, $variant:ident) => {{
                let edit = $inner.edit(path, value)?;
                return Ok(Box::new(move |state| {
                    if let Self::$variant(inner) = state {
                        edit(inner);
                    }
                }));
            }};
        }
        let container_update = !path.is_empty() || matches!(value, Some(Value::Array(_) | Value::Object(_)));
        match self {
            Self::Array(inner) if container_update => edit_same!(inner, Array),
            Self::Collection(inner) if container_update => edit_same!(inner, Collection),
            Self::Object(inner) if container_update => edit_same!(inner, Object),
            Self::Stringable(inner) => edit_same!(inner, Stringable),
            Self::Date(inner) => {
                if path.is_empty()
                    && value
                        .as_ref()
                        .is_some_and(|v| v.is_null() || v.as_str() == Some(""))
                {
                    return Ok(Box::new(|state| *state = Self::Null));
                }
                edit_same!(inner, Date);
            }
            _ => {}
        }
        let Some(mut value) = value else {
            return Err(PathError::Unknown);
        };
        if !path.is_empty() && !matches!(self, Self::Null) {
            return Err(PathError::Unknown);
        }
        crate::wire::check_edit_depth(path.len(), &value)?;
        for part in path.iter().rev() {
            if crate::json::reserved_key(part) {
                return Err(PathError::Value);
            }
            value = Value::Object(Map::from_iter([((*part).to_owned(), value)]));
        }
        let next = Self::from_plain(value)?;
        Ok(Box::new(move |state| *state = next))
    }
}
