use serde_json::{Map, Number, Value, json};

use crate::{
    Error, Wire,
    wire::{Shape, field},
};

/// Largest integer that round-trips safely through a JavaScript number.
///
/// ```
/// assert_eq!(oxwire_core::MAX_SAFE_INTEGER, 9_007_199_254_740_991);
/// ```
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Serialize typed state to a snapshot data object, wrapping all nested containers.
///
/// The top-level state must serialize as a JSON object. The field path on an
/// [`Error::UnsafeInteger`] identifies where to opt in to a string representation. A map key that is one of
/// serde_json's reserved markers (`$serde_json::private::…`) fails with [`Error::Dehydrate`] here, because
/// the strict reader that verifies every snapshot never accepts such a key.
///
/// ```
/// use std::collections::BTreeMap;
/// let data = oxwire_core::dehydrate(&BTreeMap::from([("list".to_owned(), vec![Some(1), None])]))?;
/// assert_eq!(data["list"], serde_json::json!([[1, null], {"s":"arr"}]));
/// # Ok::<(), oxwire_core::Error>(())
/// ```
pub fn dehydrate<T: Wire>(state: &T) -> Result<Map<String, Value>, Error> {
    let value = state.snapshot_value()?;
    let Value::Object(object) = value else {
        return Err(Error::Dehydrate);
    };
    let data = transform_object(Shape::invoke(T::shape), object, "", Direction::Encode)?;
    if data
        .iter()
        .any(|(key, value)| crate::json::reserved_key(key) || holds_reserved_key(value))
    {
        return Err(Error::Dehydrate);
    }
    Ok(data)
}

fn holds_reserved_key(value: &Value) -> bool {
    match value {
        Value::Object(object) => object
            .iter()
            .any(|(key, value)| crate::json::reserved_key(key) || holds_reserved_key(value)),
        Value::Array(values) => values.iter().any(holds_reserved_key),
        _ => false,
    }
}

pub(crate) fn hydrate<T: Wire>(data: Map<String, Value>) -> Result<T, Error> {
    let decoded = transform_object(Shape::invoke(T::shape), data, "", Direction::Decode)?;
    serde_json::from_value(Value::Object(decoded)).map_err(|_| Error::Snapshot)
}

#[derive(Clone, Copy)]
enum Direction {
    Encode,
    Decode,
}

impl Direction {
    fn error(self) -> Error {
        match self {
            Self::Encode => Error::Dehydrate,
            Self::Decode => Error::Snapshot,
        }
    }
}

fn child_path(parent: &str, part: &str) -> String {
    if parent.is_empty() {
        part.to_owned()
    } else {
        format!("{parent}.{part}")
    }
}

fn transform_object(
    shape: Shape,
    object: Map<String, Value>,
    path: &str,
    direction: Direction,
) -> Result<Map<String, Value>, Error> {
    let mut result = Map::new();
    for (name, value) in object {
        let (inner, as_string) = match &shape {
            Shape::Struct { fields, .. } => {
                let f = field(fields, &name).map_err(|_| direction.error())?;
                let inner = Shape::invoke(f.shape);
                if matches!(inner, Shape::Skip) {
                    if matches!(direction, Direction::Decode) {
                        return Err(Error::Snapshot);
                    }
                    continue;
                }
                (inner, f.as_string)
            }
            Shape::Map(inner) | Shape::OrderedMap(inner) | Shape::Ordered(_, inner) => {
                (Shape::invoke(*inner), false)
            }
            Shape::Leaf(_) => (shape, false),
            _ => return Err(direction.error()),
        };
        let value = transform(inner, value, &child_path(path, &name), as_string, direction)?;
        result.insert(name, value);
    }
    Ok(result)
}

fn transform(
    shape: Shape,
    value: Value,
    path: &str,
    as_string: bool,
    direction: Direction,
) -> Result<Value, Error> {
    if let Shape::Option(inner) = shape {
        return if value.is_null() {
            Ok(value)
        } else {
            transform(Shape::invoke(inner), value, path, as_string, direction)
        };
    }
    if as_string {
        return match (direction, value) {
            (Direction::Encode, Value::Number(number)) if integer(&number) => {
                Ok(Value::String(number.to_string()))
            }
            (Direction::Decode, Value::String(number)) => {
                let value: Number = serde_json::from_str(&number).map_err(|_| Error::Snapshot)?;
                if !integer(&value) {
                    return Err(Error::Snapshot);
                }
                Ok(Value::Number(value))
            }
            _ => Err(direction.error()),
        };
    }
    if let Shape::Tagged {
        key,
        form,
        class,
        inner,
    } = shape
    {
        if !(if form {
            key == "form"
        } else {
            crate::synth::valid_tag(key)
        }) || class.is_empty()
        {
            return Err(direction.error());
        }
        let meta = Map::from_iter([("class".into(), class.into()), ("s".into(), key.into())]);
        let inner = Shape::invoke(inner);
        let inner_meta = match inner {
            Shape::Ordered(kind, _) => kind.meta(),
            Shape::Struct { .. } | Shape::Map(_) | Shape::List(_) => {
                Map::from_iter([("s".into(), "arr".into())])
            }
            _ => return Err(direction.error()),
        };
        return match direction {
            Direction::Encode => {
                let (payload, _) = unwrap(transform(inner, value, path, false, direction)?)
                    .map_err(|_| direction.error())?;
                Ok(json!([payload, meta]))
            }
            Direction::Decode => {
                let (payload, actual) = unwrap(value)?;
                if actual != meta {
                    return Err(Error::Snapshot);
                }
                transform(inner, json!([payload, inner_meta]), path, false, direction)
            }
        };
    }
    if matches!(shape, Shape::Dynamic) {
        return transform_dynamic(value, path, direction);
    }
    if let Shape::Scalar(codec) = shape {
        let Some(expected) = codec.meta() else {
            return if codec.snapshot(&value) {
                Ok(value)
            } else {
                Err(direction.error())
            };
        };
        let data = match direction {
            Direction::Encode => value,
            Direction::Decode => {
                let (data, meta) = unwrap(value)?;
                if meta != expected {
                    return Err(Error::Snapshot);
                }
                data
            }
        };
        if !codec.snapshot(&data) {
            return Err(direction.error());
        }
        if let Value::Number(number) = &data {
            check_number(number, path, direction)?;
        }
        return Ok(match direction {
            Direction::Encode => json!([data, expected]),
            Direction::Decode => data,
        });
    }
    if let Shape::Ordered(kind, inner) = shape {
        let expected = kind.meta();
        let payload = match direction {
            Direction::Encode => value,
            Direction::Decode => {
                let (data, meta) = unwrap(value)?;
                if meta != expected {
                    return Err(Error::Snapshot);
                }
                data
            }
        };
        let mut entries = crate::value::entries(payload).map_err(|_| direction.error())?;
        for (key, value) in &mut entries {
            *value = transform(
                Shape::invoke(inner),
                std::mem::take(value),
                &child_path(path, key),
                false,
                direction,
            )?;
        }
        let payload = crate::value::ordered_value(entries);
        return Ok(match direction {
            Direction::Encode => json!([payload, expected]),
            Direction::Decode => payload,
        });
    }
    if let Shape::TypedModel(codec) = shape {
        return typed_model(codec, value, path, direction);
    }
    if let Shape::Model = shape {
        return match direction {
            Direction::Encode => {
                if value.is_null() {
                    return Err(direction.error());
                }
                validate_key(&value, path, direction)?;
                Ok(json!([null, {"s": "mdl", "key": value}]))
            }
            Direction::Decode => {
                let (payload, mut meta) = unwrap(value)?;
                if !payload.is_null() || meta.remove("s").as_ref().and_then(Value::as_str) != Some("mdl") {
                    return Err(Error::Snapshot);
                }
                let key = meta.remove("key").ok_or(Error::Snapshot)?;
                if !meta.is_empty() {
                    return Err(Error::Snapshot);
                }
                if key.is_null() {
                    return Err(direction.error());
                }
                validate_key(&key, path, direction)?;
                Ok(key)
            }
        };
    }
    if let Shape::Models = shape {
        // Livewire v4.4.11, SupportModels/EloquentCollectionSynth.php (MIT).
        let keys = match direction {
            Direction::Encode => value,
            Direction::Decode => {
                let (payload, mut meta) = unwrap(value)?;
                if !payload.is_null() || meta.remove("s").as_ref().and_then(Value::as_str) != Some("elcln") {
                    return Err(Error::Snapshot);
                }
                let keys = meta.remove("keys").ok_or(Error::Snapshot)?;
                if !meta.is_empty() {
                    return Err(Error::Snapshot);
                }
                keys
            }
        };
        let Value::Array(values) = &keys else {
            return Err(direction.error());
        };
        for value in values {
            if value.is_null() {
                return Err(direction.error());
            }
            validate_key(value, path, direction)?;
        }
        return Ok(match direction {
            Direction::Encode => json!([null, {"s": "elcln", "keys": keys}]),
            Direction::Decode => keys,
        });
    }
    if let Shape::LegacyModel = shape {
        // Livewire v4.4.11, SupportLegacyModels/EloquentModelSynth.php (MIT).
        // The discriminator is known from the application state type.
        return match direction {
            Direction::Encode => {
                let Value::Object(mut data) = value else {
                    return Err(Error::Dehydrate);
                };
                let key = data.shift_remove("key").ok_or(Error::Dehydrate)?;
                if key.is_null() {
                    return Err(Error::Dehydrate);
                }
                validate_key(&key, path, direction)?;
                let attrs = data
                    .shift_remove("attributes")
                    .and_then(|v| v.as_object().cloned())
                    .ok_or(Error::Dehydrate)?;
                let attrs = transform_object(Shape::Leaf(crate::wire::Leaf::Opaque), attrs, path, direction)?;
                Ok(json!([attrs, {"s": "elmdl", "key": key}]))
            }
            Direction::Decode => {
                let (payload, mut meta) = unwrap(value)?;
                if meta.shift_remove("s").as_ref().and_then(Value::as_str) != Some("elmdl") {
                    return Err(Error::Snapshot);
                }
                let key = meta.shift_remove("key").ok_or(Error::Snapshot)?;
                validate_key(&key, path, direction)?;
                let Value::Object(attrs) = payload else {
                    return Err(Error::Snapshot);
                };
                if !meta.is_empty() || key.is_null() {
                    return Err(Error::Snapshot);
                }
                let attrs = transform_object(Shape::Leaf(crate::wire::Leaf::Opaque), attrs, path, direction)?;
                Ok(json!({"key": key, "attributes": attrs}))
            }
        };
    }
    if let Shape::Upload = shape {
        // Preserve the plain opaque-string transport for custom Wire upload
        // types. TemporaryUpload uses a tuple with authenticated metadata.
        if value.is_string() {
            return Ok(value);
        }
        return match direction {
            Direction::Encode => {
                let Value::Object(mut meta) = value else {
                    return Err(Error::Dehydrate);
                };
                let Some(Value::String(handle)) = meta.shift_remove("handle") else {
                    return Err(Error::Dehydrate);
                };
                if meta
                    .insert("s".into(), Value::String("ox-upload".into()))
                    .is_some()
                {
                    return Err(Error::Dehydrate);
                }
                Ok(json!([handle, meta]))
            }
            Direction::Decode => {
                let (handle, mut meta) = unwrap(value)?;
                if !handle.is_string()
                    || meta.shift_remove("s").as_ref().and_then(Value::as_str) != Some("ox-upload")
                {
                    return Err(Error::Snapshot);
                }
                if meta.insert("handle".into(), handle).is_some() {
                    return Err(Error::Snapshot);
                }
                Ok(Value::Object(meta))
            }
        };
    }
    let wrapped = matches!(direction, Direction::Decode) && value.is_array();
    let value = if wrapped {
        let (payload, meta) = unwrap(value)?;
        if meta.len() != 1
            || meta.get("s").and_then(Value::as_str) != Some("arr")
            || !(payload.is_array() || payload.is_object())
        {
            return Err(Error::Snapshot);
        }
        payload
    } else {
        value
    };
    if matches!(direction, Direction::Decode) && value.is_object() && !wrapped {
        return Err(Error::Snapshot);
    }

    let result = match (&shape, value) {
        (
            Shape::Struct { .. } | Shape::Map(_) | Shape::OrderedMap(_) | Shape::Leaf(_),
            Value::Object(object),
        ) => Value::Object(transform_object(shape, object, path, direction)?),
        (Shape::Map(_) | Shape::OrderedMap(_), Value::Array(values)) if values.is_empty() => {
            Value::Array(Vec::new())
        }
        (Shape::List(_) | Shape::Leaf(_), Value::Array(values)) => {
            let item = if let Shape::List(inner) = shape {
                Shape::invoke(inner)
            } else {
                shape
            };
            Value::Array(
                values
                    .into_iter()
                    .enumerate()
                    .map(|(i, value)| {
                        transform(item, value, &child_path(path, &i.to_string()), false, direction)
                    })
                    .collect::<Result<_, _>>()?,
            )
        }
        (Shape::Leaf(leaf), value) => {
            if let Value::Number(number) = &value {
                if matches!(leaf, crate::wire::Leaf::Float | crate::wire::Leaf::Float32) {
                    // An exponent past the range (`1E999`) reads as infinity, which no state can dehydrate.
                    let finite = number.as_f64().is_some_and(|n| {
                        n.is_finite()
                            && (!matches!(leaf, crate::wire::Leaf::Float32) || (n as f32).is_finite())
                    });
                    if matches!(direction, Direction::Decode) && !finite {
                        return Err(Error::Snapshot);
                    }
                } else {
                    check_number(number, path, direction)?;
                }
            }
            value
        }
        _ => return Err(direction.error()),
    };
    // Livewire v4.4.11, js/utils.js extractData/isSynthetic (MIT).
    // Recursing before wrapping keeps user arrays from being confused with metadata tuples.
    if matches!(direction, Direction::Encode) && (result.is_array() || result.is_object()) {
        Ok(json!([result, {"s":"arr"}]))
    } else {
        Ok(result)
    }
}

// A closed Rust enum selects only these in-crate codecs. In particular no
// class label is read as a type name or a registry key.
fn transform_dynamic(value: Value, path: &str, direction: Direction) -> Result<Value, Error> {
    use crate::value::{OrderedKind, ScalarCodec};
    use crate::{CollectionClass, IlluminateCollection, PhpValue};
    let codec = |kind: &str| match kind {
        "Array" => Ok(Shape::Ordered(OrderedKind::Array, PhpValue::shape)),
        "Collection" => Ok(Shape::Ordered(
            OrderedKind::Collection(IlluminateCollection::PHP_CLASS),
            PhpValue::shape,
        )),
        "Object" => Ok(Shape::Ordered(OrderedKind::Object, PhpValue::shape)),
        "Stringable" => Ok(Shape::Scalar(ScalarCodec::Stringable)),
        "Date" => Ok(Shape::Scalar(ScalarCodec::Date("illuminate"))),
        "Null" | "Bool" | "Number" | "String" => Ok(Shape::Leaf(crate::wire::Leaf::Opaque)),
        _ => Err(direction.error()),
    };
    match direction {
        Direction::Encode => {
            let Value::Object(mut object) = value else {
                return Err(direction.error());
            };
            let Some(Value::String(kind)) = object.shift_remove("kind") else {
                return Err(direction.error());
            };
            transform(
                codec(&kind)?,
                object.shift_remove("value").unwrap_or(Value::Null),
                path,
                false,
                direction,
            )
        }
        Direction::Decode => {
            let kind = match &value {
                Value::Null => return Ok(json!({"kind": "Null"})),
                Value::Bool(_) => "Bool",
                Value::Number(_) => "Number",
                Value::String(_) => "String",
                Value::Object(_) => return Err(direction.error()),
                Value::Array(_) => {
                    let meta = value
                        .get(1)
                        .and_then(Value::as_object)
                        .ok_or_else(|| direction.error())?;
                    match meta.get("s").and_then(Value::as_str) {
                        Some("arr") => "Array",
                        Some("clctn") => "Collection",
                        Some("std") => "Object",
                        Some("str") => "Stringable",
                        Some("cbn") => "Date",
                        _ => return Err(direction.error()),
                    }
                }
            };
            let inner = transform(codec(kind)?, value, path, false, direction)?;
            Ok(json!({"kind": kind, "value": inner}))
        }
    }
}

fn typed_model(
    codec: crate::synth::ModelCodec,
    value: Value,
    path: &str,
    direction: Direction,
) -> Result<Value, Error> {
    let member = if codec.collection.is_some() { "keys" } else { "key" };
    let label = match (codec.legacy, codec.collection.is_some()) {
        (false, false) => "mdl",
        (false, true) => "elcln",
        (true, false) => "elmdl",
        (true, true) => "elcl",
    };

    let (keys, payload, received) = match direction {
        Direction::Encode if codec.legacy => {
            let Value::Object(mut inner) = value else {
                return Err(direction.error());
            };
            let keys = inner.shift_remove(member);
            let payload = inner
                .shift_remove("attributes")
                .ok_or_else(|| direction.error())?;
            if !inner.is_empty() {
                return Err(direction.error());
            }
            (keys.filter(|key| !key.is_null()), payload, None)
        }
        Direction::Encode => {
            let keys = if codec.keyless && value == json!({"unsaved": true}) {
                None
            } else {
                Some(value)
            };
            (keys, Value::Null, None)
        }
        Direction::Decode => {
            let (payload, received) = unwrap(value)?;
            (received.get(member).cloned(), payload, Some(received))
        }
    };
    let mut meta = Map::new();
    if let Some(class) = codec.collection {
        let keys = keys
            .as_ref()
            .and_then(Value::as_array)
            .ok_or_else(|| direction.error())?;
        for key in keys {
            if !(key.is_string() || key.is_number()) {
                return Err(direction.error());
            }
            validate_key(key, path, direction)?;
        }
        meta.insert("keys".into(), Value::Array(keys.clone()));
        meta.insert("class".into(), class.into());
        meta.insert(
            "modelClass".into(),
            if keys.is_empty() {
                Value::Null
            } else {
                codec.model.into()
            },
        );
    } else {
        if let Some(key) = &keys {
            if !(key.is_string() || key.is_number()) {
                return Err(direction.error());
            }
            validate_key(key, path, direction)?;
            if codec.legacy {
                meta.insert("key".into(), key.clone());
            }
        } else if !codec.keyless {
            return Err(direction.error());
        }
        meta.insert("class".into(), codec.model.into());
        if !codec.legacy
            && let Some(key) = &keys
        {
            meta.insert("key".into(), key.clone());
        }
    }
    if codec.legacy {
        if let Some(connection) = codec.connection {
            meta.insert("connection".into(), connection.into());
        }
        if !codec.relations.is_empty() {
            meta.insert("relations".into(), json!(codec.relations));
        }
    }
    meta.insert("s".into(), label.into());
    if let Some(received) = received
        && received != meta
    {
        return Err(direction.error());
    }
    if !codec.legacy {
        if !payload.is_null() {
            return Err(direction.error());
        }
        return Ok(match direction {
            Direction::Encode => json!([null, meta]),
            Direction::Decode => keys.unwrap_or_else(|| json!({"unsaved": true})),
        });
    }

    let payload = if codec.collection.is_none() {
        let entries = crate::value::entries(payload).map_err(|_| direction.error())?;
        let mut projected = Map::new();
        for (key, value) in entries {
            let at = child_path(path, &key);
            let value = match codec.relation_codecs.iter().find(|relation| relation.name == key) {
                Some(relation) if !value.is_null() => typed_model(relation.codec, value, &at, direction)?,
                _ => transform(
                    Shape::Leaf(crate::wire::Leaf::Opaque),
                    value,
                    &at,
                    false,
                    direction,
                )?,
            };
            projected.insert(key, value);
        }
        crate::value::ordered_value(projected)
    } else {
        // Legacy collections contain legacy-model tuples. Each row has the
        // statically declared model connection and relation policy.
        let mut entries = crate::value::entries(payload).map_err(|_| direction.error())?;
        let row = crate::synth::ModelCodec {
            model: codec.row_alias.unwrap_or(codec.model),
            collection: None,
            ..codec
        };
        for (index, item) in &mut entries {
            *item = typed_model(row, std::mem::take(item), &child_path(path, index), direction)?;
        }
        crate::value::ordered_value(entries)
    };
    Ok(match direction {
        Direction::Encode => json!([payload, meta]),
        Direction::Decode => {
            let mut repr = Map::new();
            repr.insert(member.into(), keys.unwrap_or(Value::Null));
            repr.insert("attributes".into(), payload);
            Value::Object(repr)
        }
    })
}

fn unwrap(value: Value) -> Result<(Value, Map<String, Value>), Error> {
    let Value::Array(mut pair) = value else {
        return Err(Error::Snapshot);
    };
    if pair.len() != 2 {
        return Err(Error::Snapshot);
    }
    let Some(Value::Object(meta)) = pair.pop() else {
        return Err(Error::Snapshot);
    };
    Ok((pair.pop().ok_or(Error::Snapshot)?, meta))
}

fn integer(number: &Number) -> bool {
    !number.as_str().contains(['.', 'e', 'E'])
}

fn check_number(number: &Number, path: &str, direction: Direction) -> Result<(), Error> {
    let unsafe_token = if integer(number) {
        !number
            .as_str()
            .parse::<i128>()
            .is_ok_and(|n| n.unsigned_abs() <= u128::from(MAX_SAFE_INTEGER))
    } else {
        number
            .as_f64()
            .is_some_and(|n| n.fract() == 0.0 && n.abs() > MAX_SAFE_INTEGER as f64 && n.abs() < 1e17)
    };
    if unsafe_token {
        return Err(match direction {
            Direction::Encode => Error::UnsafeInteger(path.to_owned()),
            Direction::Decode => Error::Snapshot,
        });
    }
    Ok(())
}

fn validate_key(value: &Value, path: &str, direction: Direction) -> Result<(), Error> {
    match value {
        Value::Number(number) => check_number(number, path, direction),
        Value::Array(values) => values.iter().try_for_each(|v| validate_key(v, path, direction)),
        Value::Object(values) => values.values().try_for_each(|v| validate_key(v, path, direction)),
        Value::Null | Value::Bool(_) | Value::String(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    // Found by the `snapshot` fuzz target: an exponent past the f64 range hydrated as infinity, a state that
    // `dehydrate` then refused.
    #[test]
    fn out_of_range_floats_do_not_hydrate() {
        let data = |text: &str| -> Map<String, Value> {
            serde_json::from_str(&format!(r#"{{"ratio":{text}}}"#)).unwrap()
        };
        let ok: BTreeMap<String, f64> = hydrate(data("2.5E3")).unwrap();
        assert_eq!(ok["ratio"], 2500.0);
        for text in ["1E999", "-1e999", "0.00000000000002E1534901638"] {
            assert!(
                matches!(hydrate::<BTreeMap<String, f64>>(data(text)), Err(Error::Snapshot)),
                "{text}"
            );
        }
        assert!(hydrate::<BTreeMap<String, f32>>(data("1e50")).is_err());
        assert!(hydrate::<BTreeMap<String, f32>>(data("1e30")).is_ok());
    }
}
