use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::session::Session;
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

/// Read and discard incompatible persisted values without touching the field default.
pub async fn restore<T: DeserializeOwned + Send>(
    cx: &mut crate::Cx,
    session: &Session,
    key: &str,
    owner: &str,
    field: &mut T,
) -> Result<()> {
    claim(cx, key, owner)?;
    if let Some(raw) = session.get::<Value>(key) {
        let keys = cx.persisted.as_ref().ok_or_else(|| laravel::abort(500))?;
        check_owner(keys, key, owner, &raw)?;
        let value = raw
            .get("value")
            .and_then(|sealed| keys.open("session", key, &kind::<T>(owner), sealed));
        let decoded = match value {
            Some(value) => match crate::model::hydrate(|| Ok(serde_json::from_value(value).ok())).await {
                Ok(value) => value,
                Err(error) if error.status().as_u16() == 404 => None,
                Err(error) => return Err(error),
            },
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
        check_owner(keys, key, owner, &raw)?;
    }
    let kind = kind::<T>(owner);
    let sealed = keys
        .seal("session", key, &kind, &value)
        .map_err(crate::component::protocol)?;
    session.put(
        key,
        serde_json::json!({"owner": owner, "kind": kind, "value": sealed}),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn php_crc32_reference_vector() {
        assert_eq!(crc32("123456789".bytes()), 0xcbf4_3926);
    }
}
