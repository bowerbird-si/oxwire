use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::session::Session;
use oxwire_core::__private::Shape;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{Path, Result, Wire};

// Livewire 4.4.11, SupportSession/BaseSession.php (MIT). Encode each logical
// key as one segment so dot notation can never traverse the Oxwire namespace.
/// Resolve a property key into a single namespaced session segment.
pub fn session_key<T: Wire>(
    state: &T,
    component: &str,
    property: &str,
    custom: Option<&str>,
) -> Result<String> {
    let custom = custom.filter(|key| !key.is_empty() && *key != "0");
    let key = if let Some(key) = custom {
        expand_key(state, key)?
    } else {
        default_key(component, property)
    };
    Ok(format!("_oxwire_session.k{}", URL_SAFE_NO_PAD.encode(key)))
}

pub(crate) fn default_key(component: &str, property: &str) -> String {
    format!("lw{}", crc32(component.bytes().chain(property.bytes())))
}

pub(crate) fn crc32(bytes: impl Iterator<Item = u8>) -> u32 {
    let mut crc = !0_u32;
    for byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let bit = crc & 1;
            crc = (crc >> 1) ^ (0xedb8_8320 & bit.wrapping_neg());
        }
    }
    !crc
}

fn expand_key(state: &impl Wire, mut template: &str) -> Result<String> {
    let mut output = String::new();
    let invalid = || laravel::abort_with(500, "Invalid Oxwire session key placeholder");
    while let Some((before, after)) = template.split_once('{') {
        let (path, rest) = after.split_once('}').ok_or_else(invalid)?;
        let path = Path::parse(path).map_err(|_| invalid())?;
        let value = state.get(&path).map_err(|_| invalid())?;
        output.push_str(before);
        match value {
            Value::Null | Value::Bool(false) => {}
            Value::Bool(true) => output.push('1'),
            Value::String(value) => output.push_str(&value),
            Value::Number(value) => output.push_str(&value.to_string()),
            _ => return Err(invalid()),
        }
        template = rest;
    }
    output.push_str(template);
    Ok(output)
}

fn claim(cx: &mut crate::Cx, key: &str, owner: &str) -> Result<()> {
    match cx.session_owners.entry(key.to_owned()) {
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert(owner.to_owned());
        }
        std::collections::btree_map::Entry::Occupied(slot) if slot.get() != owner => {
            return Err(laravel::abort_with(500, "Colliding Oxwire session property key"));
        }
        _ => {}
    }
    Ok(())
}

fn kind<T>(owner: &str) -> String {
    format!("{owner}:{}", std::any::type_name::<T>())
}

fn check_owner(keys: &crate::PersistedKeys, key: &str, owner: &str, raw: &Value) -> Result<()> {
    let foreign = raw
        .get("owner")
        .and_then(Value::as_str)
        .filter(|label| *label != owner);
    if let Some(foreign) = foreign
        && let Some(kind) = raw.get("kind").and_then(Value::as_str)
        && kind.starts_with(&format!("{foreign}:"))
        && let Some(sealed) = raw.get("value")
        && keys.open("session", key, kind, sealed).is_some()
    {
        return Err(laravel::abort_with(500, "Colliding Oxwire session property key"));
    }
    Ok(())
}

fn scope(session: &Session, key: &str, instance: &str) -> Result<String> {
    Ok(scope_for(&session.id(), key, instance)?)
}

fn scope_for(id: &str, key: &str, instance: &str) -> serde_json::Result<String> {
    serde_json::to_string(&(id, key, instance))
}

// Compare named fields and maps by key, not serialization order. Ordered
// containers preserve both their wire keys and their iteration order.
fn same_mount_value(shape: Shape, a: &Value, b: &Value) -> bool {
    match (shape, a, b) {
        (Shape::Option(inner) | Shape::Tagged { inner, .. }, a, b) => {
            same_mount_value(Shape::invoke(inner), a, b)
        }
        (Shape::Ordered(_, inner) | Shape::OrderedMap(inner), Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|((ka, a), (kb, b))| ka == kb && same_mount_value(Shape::invoke(inner), a, b))
        }
        (Shape::List(inner) | Shape::Ordered(_, inner), Value::Array(a), Value::Array(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| same_mount_value(Shape::invoke(inner), a, b))
        }
        (Shape::Map(inner), Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter().all(|(k, a)| {
                    b.get(k)
                        .is_some_and(|b| same_mount_value(Shape::invoke(inner), a, b))
                })
        }
        (Shape::Struct { fields, .. }, Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter().all(|(k, a)| {
                    b.get(k).is_some_and(|b| {
                        fields
                            .iter()
                            .find(|f| f.name == k)
                            .map_or_else(|| a == b, |f| same_mount_value(Shape::invoke(f.shape), a, b))
                    })
                })
        }
        (_, a, b) => a == b,
    }
}

/// Read and discard incompatible persisted values without touching the field default.
pub async fn restore<T: Serialize + DeserializeOwned + Send>(
    cx: &mut crate::Cx,
    session: &Session,
    key: &str,
    owner: &str,
    shape: Shape,
    field: &mut T,
) -> Result<()> {
    claim(cx, key, owner)?;
    if let Some(raw) = session.get::<Value>(key) {
        let keys = cx.persisted.as_ref().ok_or_else(|| laravel::abort(500))?;
        let origin = raw.get("instance").and_then(Value::as_str).unwrap_or_default();
        let scoped = scope(session, key, origin)?;
        check_owner(keys, &scoped, owner, &raw)?;
        let value = raw
            .get("value")
            .and_then(|sealed| keys.open("session", &scoped, &kind::<T>(owner), sealed));
        let decoded = match value {
            Some(value) if shape.contains_model_identity() => {
                let (current, unresolved) = crate::model::mount_value(&*field)?;
                // Check the whole representation, including ordered collection membership.
                // This comparison decides authority, not whether ordinary values are restored.
                if !same_mount_value(shape, &current, &value) {
                    return Err(laravel::abort_with(
                        403,
                        "Session restore cannot substitute a mount model",
                    ));
                }
                if !unresolved {
                    return Ok(());
                }
                // Load the approved value from current state, not the session payload.
                crate::model::hydrate(|| Ok(serde_json::from_value(current).ok())).await?
            }
            Some(value) => serde_json::from_value(value).ok(),
            None => None,
        };
        if let Some(value) = decoded {
            *field = value;
        } else {
            session.forget(key);
        }
    }
    Ok(())
}

/// Serialize, authenticate and save a session property.
pub fn store<T: Serialize>(
    cx: &mut crate::Cx,
    session: &Session,
    key: &str,
    owner: &str,
    field: &T,
) -> Result<()> {
    claim(cx, key, owner)?;
    let value = crate::component::action_value(field)?;
    let keys = cx.persisted.as_ref().ok_or_else(|| laravel::abort(500))?;
    if let Some(raw) = session.get::<Value>(key) {
        let origin = raw.get("instance").and_then(Value::as_str).unwrap_or_default();
        check_owner(keys, &scope(session, key, origin)?, owner, &raw)?;
    }
    let kind = kind::<T>(owner);
    let sealed = keys
        .seal(
            "session",
            &scope(session, key, &cx.session_instance)?,
            &kind,
            &value,
        )
        .map_err(crate::component::protocol)?;
    session.put(
        key,
        serde_json::json!({"owner": owner, "kind": kind, "instance": cx.session_instance, "value": sealed}),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_identity_comparison_respects_declared_container_order() {
        type Key = crate::ModelKey<u32>;
        let first = serde_json::json!({"a": 1, "b": 2});
        let reordered = serde_json::json!({"b": 2, "a": 1});
        let different = serde_json::json!({"a": 1, "b": 3});
        let map = std::collections::HashMap::<String, Key>::shape();
        assert!(same_mount_value(map, &first, &reordered));
        assert!(!same_mount_value(map, &first, &different));
        let ordered = crate::PhpArray::<Key>::shape();
        assert!(!same_mount_value(ordered, &first, &reordered));
        let insertion_map = Shape::OrderedMap(Key::shape);
        assert!(same_mount_value(insertion_map, &first, &first));
        assert!(!same_mount_value(insertion_map, &first, &reordered));
    }

    #[test]
    fn copied_session_envelope_does_not_authenticate() -> Result<()> {
        let keys = crate::SnapshotKeys::new(b"fixture", &[])
            .map_err(crate::component::protocol)?
            .persisted();
        let scoped = scope_for("original-session", "lw1", "original-component")?;
        let copied = scope_for("other-session", "lw1", "original-component")?;
        let other_instance = scope_for("original-session", "lw1", "other-component")?;
        let kind = kind::<String>("profile.name");
        let value = Value::String("original".into());
        let sealed = keys
            .seal("session", &scoped, &kind, &value)
            .map_err(crate::component::protocol)?;
        assert_eq!(keys.open("session", &scoped, &kind, &sealed), Some(value));
        assert!(keys.open("session", &copied, &kind, &sealed).is_none());
        assert!(keys.open("session", &other_instance, &kind, &sealed).is_none());
        Ok(())
    }

    #[test]
    fn php_crc32_reference_vector() {
        assert_eq!(crc32("123456789".bytes()), 0xcbf4_3926);
    }
}
