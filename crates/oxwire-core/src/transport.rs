use serde_json::{Map, Number, Value, json};

use crate::{
    Error, Wire,
    wire::{Shape, field},
};

/// Largest integer that round-trips safely through a JavaScript number.
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Serialize typed state to a snapshot data object, wrapping all nested containers.
///
/// The top-level state must serialize as a JSON object. The field path on an
/// [`Error::UnsafeInteger`] identifies where to opt in to a string representation.
///
/// ```
/// use std::collections::BTreeMap;
/// let data = oxwire_core::dehydrate(&BTreeMap::from([("list".to_owned(), vec![Some(1), None])]))?;
/// assert_eq!(data["list"], serde_json::json!([[1, null], {"s":"arr"}]));
/// # Ok::<(), oxwire_core::Error>(())
/// ```
pub fn dehydrate<T: Wire>(state: &T) -> Result<Map<String, Value>, Error> {
    let value = serde_json::to_value(state).map_err(|_| Error::Dehydrate)?;
    let Value::Object(object) = value else {
        return Err(Error::Dehydrate);
    };
    transform_object(T::shape(), object, "", Direction::Encode)
}

pub(crate) fn hydrate<T: Wire>(data: Map<String, Value>) -> Result<T, Error> {
    let decoded = transform_object(T::shape(), data, "", Direction::Decode)?;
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
                let inner = (f.shape)();
                if matches!(inner, Shape::Skip) {
                    if matches!(direction, Direction::Decode) {
                        return Err(Error::Snapshot);
                    }
                    continue;
                }
                (inner, f.as_string)
            }
            Shape::Map(inner) => (inner(), false),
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
            transform(inner(), value, path, as_string, direction)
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
        (Shape::Struct { .. } | Shape::Map(_) | Shape::Leaf(_), Value::Object(object)) => {
            Value::Object(transform_object(shape, object, path, direction)?)
        }
        (Shape::Map(_), Value::Array(values)) if values.is_empty() => Value::Array(Vec::new()),
        (Shape::List(_) | Shape::Leaf(_), Value::Array(values)) => {
            let item = if let Shape::List(inner) = shape {
                inner()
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
        (Shape::Leaf(_), value) => {
            if let Value::Number(number) = &value {
                check_number(number, path, direction)?;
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
    if integer(number)
        && !number
            .as_str()
            .parse::<i128>()
            .is_ok_and(|n| n.unsigned_abs() <= u128::from(MAX_SAFE_INTEGER))
    {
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
