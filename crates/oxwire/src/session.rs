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
        let crc = crc32(component.bytes().chain(property.bytes()));
        format!("lw{crc}")
    };
    Ok(format!("_oxwire_session.k{}", URL_SAFE_NO_PAD.encode(key)))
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

/// Read and discard incompatible persisted values without touching the field default.
pub fn restore<T: DeserializeOwned>(session: &Session, key: &str, field: &mut T) {
    if let Some(raw) = session.get::<Value>(key) {
        match serde_json::from_value(raw) {
            Ok(value) => *field = value,
            Err(_) => session.forget(key),
        }
    }
}

/// Serialize and save a session property.
pub fn store<T: Serialize>(session: &Session, key: &str, field: &T) -> Result<()> {
    // Surface serialization failure instead of silently retaining stale data.
    session.put(key, crate::component::action_value(field)?);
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
