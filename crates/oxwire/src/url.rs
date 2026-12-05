use oxwire_core::__private::Shape;
use serde_json::{Map, Value};

use crate::{Cx, Wire};

/// Options for one generated URL-bound property.
pub struct Url {
    /// Alternate query key.
    pub alias: Option<&'static str>,
    /// Push rather than replace history entries.
    pub history: bool,
    /// Keep a default value in the query.
    pub keep: bool,
    /// Omit this value from the query.
    pub except: Value,
    /// Override empty-value nullability.
    pub nullable: Option<bool>,
}

impl Url {
    // Livewire 4.4.11, SupportQueryString/BaseUrl.php (MIT).
    /// Read one URL-bound field at mount and register its browser effect.
    pub fn mount(self, cx: &mut Cx, name: &str, state: &mut impl Wire) {
        let key = self.alias.unwrap_or(name);
        cx.url(
            name,
            serde_json::json!({
                "as": self.alias,
                "use": if self.history { "push" } else { "replace" },
                "alwaysShow": self.keep,
                "except": self.except
            }),
        );
        Self::apply(cx.mount_query().get(key), name, state, self.nullable);
    }

    fn apply<T: Wire>(raw: Option<&Value>, name: &str, state: &mut T, nullable: Option<bool>) {
        let Some(raw) = raw else {
            return;
        };
        let shape = T::shape();
        let Some(field) = shape.fields().iter().find(|field| field.name == name) else {
            return;
        };
        let nullable = nullable.unwrap_or_else(|| matches!((field.shape)(), Shape::Option(_)));
        if raw.as_str() == Some("") && nullable {
            if let Ok(edit) = state.edit(&[name], Some(Value::Null)) {
                edit(state);
            }
            return;
        }

        let decoded = raw
            .as_str()
            .and_then(|value| serde_json::from_str::<Value>(value).ok())
            .filter(|value| !value.is_null())
            .unwrap_or_else(|| raw.clone());
        let next = if decoded.is_array() || decoded.is_object() {
            let mut original = state.read(&[name]).unwrap_or_default();
            merge(&mut original, decoded);
            original
        } else {
            decoded
        };

        // This is browser input, not a trusted mount prop. Use the same
        // typed policy as wire:model, including protected descendants.
        if let Ok(edit) = state
            .edit(&[name], Some(next))
            .or_else(|_| state.edit(&[name], Some(raw.clone())))
        {
            edit(state);
        }
    }
}

fn merge(target: &mut Value, value: Value) {
    match (target, value) {
        (Value::Object(target), Value::Object(value)) => {
            for (key, value) in value {
                merge(target.entry(key).or_insert(Value::Null), value);
            }
        }
        (Value::Array(target), Value::Array(value)) => {
            for (index, value) in value.into_iter().enumerate() {
                if let Some(target) = target.get_mut(index) {
                    merge(target, value);
                } else {
                    target.push(value);
                }
            }
        }
        (target, value) => *target = value,
    }
}

pub(crate) fn query(uri: &axum::http::Uri) -> Map<String, Value> {
    let Ok(axum::extract::Query(pairs)) = axum::extract::Query::<Vec<(String, String)>>::try_from_uri(uri)
    else {
        return Map::new();
    };
    let mut params = Map::new();
    for (name, value) in pairs.into_iter().take(1_000) {
        let mut segments = name.split('[');
        let first = segments.next().unwrap_or_default();
        if first.is_empty() {
            continue;
        }
        // PHP normalizes these characters in top-level parse_str keys.
        let first = first.replace([' ', '.'], "_");
        let nested = segments
            .map(|part| part.strip_suffix(']'))
            .collect::<Option<Vec<_>>>();
        let Some(nested) = nested.filter(|segments| segments.len() <= 10) else {
            continue;
        };
        insert(
            params.entry(first).or_insert(Value::Null),
            &nested,
            Value::String(value),
        );
    }
    params
}

fn insert(slot: &mut Value, remaining: &[&str], value: Value) {
    let Some((head, tail)) = remaining.split_first() else {
        *slot = value;
        return;
    };
    if head.is_empty()
        || head
            .parse::<usize>()
            .is_ok_and(|idx| idx < 1_000 && idx.to_string() == *head)
    {
        if let Value::Null = slot {
            *slot = Value::Array(Vec::new());
        }
        if let Value::Array(array) = slot {
            let index = head.parse::<usize>().unwrap_or(array.len());
            if index < 1_000 && index <= array.len() {
                if index == array.len() {
                    array.push(Value::Null);
                }
                insert(&mut array[index], tail, value);
                return;
            }
        }
    }
    if let Value::Array(array) = slot {
        *slot = Value::Object(
            std::mem::take(array)
                .into_iter()
                .enumerate()
                .map(|(index, item)| (index.to_string(), item))
                .collect(),
        );
    }
    if !slot.is_object() {
        *slot = Value::Object(Map::new());
    }
    if let Value::Object(fields) = slot {
        let key = if head.is_empty() {
            fields
                .keys()
                .filter_map(|key| key.parse::<usize>().ok())
                .max()
                .map_or_else(|| "0".into(), |index| index.saturating_add(1).to_string())
        } else {
            (*head).into()
        };
        insert(fields.entry(key).or_insert(Value::Null), tail, value);
    }
}
