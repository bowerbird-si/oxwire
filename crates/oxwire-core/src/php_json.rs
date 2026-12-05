//! PHP's compact JSON spelling for snapshot value bytes. The memo and MAC
//! are deliberately still Oxwire's own encoding.

use std::{fmt::Write as _, iter::Peekable};

use serde_json::{Map, Number, Value};

use crate::Error;

pub(crate) fn data(value: &Map<String, Value>) -> Result<String, Error> {
    let mut buffer = String::new();
    object(&mut buffer, value)?;
    Ok(buffer)
}

fn string(buffer: &mut String, text: &str) -> Result<(), Error> {
    let escaped = serde_json::to_string(text).map_err(|_| Error::Dehydrate)?;
    for ch in escaped.chars() {
        match ch {
            '/' => buffer.push_str("\\/"),
            ch if ch.is_ascii() => buffer.push(ch),
            ch => {
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    write!(buffer, "\\u{unit:04x}").map_err(|_| Error::Dehydrate)?;
                }
            }
        }
    }
    Ok(())
}

fn comma<T>(buffer: &mut String, rest: &mut Peekable<impl Iterator<Item = T>>) {
    if rest.peek().is_some() {
        buffer.push(',');
    }
}

fn object(buffer: &mut String, fields: &Map<String, Value>) -> Result<(), Error> {
    buffer.push('{');
    let mut fields = fields.iter().peekable();
    while let Some((key, child)) = fields.next() {
        string(buffer, key)?;
        buffer.push(':');
        value(buffer, child)?;
        comma(buffer, &mut fields);
    }
    buffer.push('}');
    Ok(())
}

fn number(buffer: &mut String, value: &Number) -> Result<(), Error> {
    let text = value.as_str();
    if !text.contains(['.', 'e', 'E']) {
        buffer.push_str(text);
        return Ok(());
    }
    let n = value.as_f64().filter(|n| n.is_finite()).ok_or(Error::Dehydrate)?;
    if n == 0.0 {
        buffer.push('0');
    } else if (1e-4..1e17).contains(&n.abs()) {
        write!(buffer, "{n}").map_err(|_| Error::Dehydrate)?;
    } else {
        let format = format!("{n:e}");
        let (mantissa, exponent) = format.split_once('e').ok_or(Error::Dehydrate)?;
        buffer.push_str(mantissa);
        if !mantissa.contains('.') {
            buffer.push_str(".0");
        }
        buffer.push('e');
        if !exponent.starts_with('-') {
            buffer.push('+');
        }
        buffer.push_str(exponent);
    }
    Ok(())
}

fn value(buffer: &mut String, node: &Value) -> Result<(), Error> {
    match node {
        Value::Null => buffer.push_str("null"),
        Value::Bool(true) => buffer.push_str("true"),
        Value::Bool(false) => buffer.push_str("false"),
        Value::Number(n) => number(buffer, n)?,
        Value::String(s) => string(buffer, s)?,
        Value::Object(o) => object(buffer, o)?,
        Value::Array(values) => {
            buffer.push('[');
            let mut values = values.iter().peekable();
            while let Some(child) = values.next() {
                value(buffer, child)?;
                comma(buffer, &mut values);
            }
            buffer.push(']');
        }
    }
    Ok(())
}

/// Compare protected echoes by JSON type and browser numeric equality.
pub fn wire_echo_eq(original: &Value, incoming: &Value) -> bool {
    match (original, incoming) {
        (Value::Number(a), Value::Number(b)) => {
            if a == b {
                return true;
            }
            // Keep integer-to-integer comparisons exact. If either operand is
            // floating-point, compare at browser precision. An equal echo is
            // discarded rather than installed into the protected field.
            (a.as_str().contains(['.', 'e', 'E']) || b.as_str().contains(['.', 'e', 'E']))
                && a.as_f64()
                    .zip(b.as_f64())
                    .is_some_and(|(a, b)| a.is_finite() && a == b)
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| wire_echo_eq(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|b| wire_echo_eq(value, b)))
        }
        _ => original == incoming,
    }
}
