//! Strict JSON value reader. Object keys are checked after JSON unescaping.
//! Building objects here also avoids interpreting serde_json's private
//! arbitrary-precision number marker as a real JSON object key.

use serde_json::{Map, Number, Value};

pub(crate) enum Invalid {
    Syntax,
    Depth,
    Components,
    Calls,
}

// serde_json uses this key to represent arbitrary-precision numbers to its own
// untyped visitor. Do not send a user-defined object with this key into serde.
pub(crate) const NUMBER_MARKER: &str = "$serde_json::private::Number";
// serde_json reads an object with this key as a raw JSON string when any crate in the build enables
// `raw_value`. Refuse it too, so client data never takes a reader-specific path.
pub(crate) const RAW_VALUE_MARKER: &str = "$serde_json::private::RawValue";

pub(crate) fn reserved_key(key: &str) -> bool {
    key == NUMBER_MARKER || key == RAW_VALUE_MARKER
}

#[derive(Clone, Copy)]
enum Scope<'a> {
    Payload(usize),
    Envelope(&'a crate::Limits),
    Components(&'a crate::Limits),
    Component(&'a crate::Limits),
    Calls(&'a crate::Limits),
    Call(&'a crate::Limits),
    Unbounded,
}

impl<'a> Scope<'a> {
    fn member(self, key: &str) -> Self {
        match (self, key) {
            (Self::Envelope(limits), "components") => Self::Components(limits),
            (Self::Component(limits), "calls") => Self::Calls(limits),
            (Self::Component(limits), "updates") | (Self::Call(limits), "params") => {
                Self::Payload(limits.max_container_entries)
            }
            (Self::Payload(_), _) => self,
            _ => Self::Unbounded,
        }
    }

    fn element(self) -> Self {
        match self {
            Self::Components(limits) => Self::Component(limits),
            Self::Calls(limits) => Self::Call(limits),
            Self::Payload(_) => self,
            _ => Self::Unbounded,
        }
    }

    fn check(self, len: usize, array: bool) -> Result<(), Invalid> {
        match self {
            Self::Payload(max) if len >= max => Err(Invalid::Depth),
            Self::Components(limits) if array && limits.max_components.is_some_and(|max| len >= max) => {
                Err(Invalid::Components)
            }
            Self::Calls(limits) if array && limits.max_calls.is_some_and(|max| len >= max) => {
                Err(Invalid::Calls)
            }
            _ => Ok(()),
        }
    }
}

pub(crate) fn parse(bytes: &[u8]) -> Result<Value, Invalid> {
    parse_scoped(bytes, Scope::Unbounded)
}

pub(crate) fn parse_bounded(bytes: &[u8], max_entries: usize) -> Result<Value, Invalid> {
    parse_scoped(bytes, Scope::Payload(max_entries))
}

pub(crate) fn parse_update(bytes: &[u8], limits: &crate::Limits) -> Result<Value, Invalid> {
    parse_scoped(bytes, Scope::Envelope(limits))
}

fn parse_scoped(bytes: &[u8], scope: Scope<'_>) -> Result<Value, Invalid> {
    let mut reader = Reader { remaining: bytes };
    let value = reader.value(0, scope)?;
    reader.ws();
    if reader.remaining.is_empty() {
        Ok(value)
    } else {
        Err(Invalid::Syntax)
    }
}

struct Reader<'a> {
    remaining: &'a [u8],
}

impl<'a> Reader<'a> {
    fn ws(&mut self) {
        while let [b' ' | b'\n' | b'\r' | b'\t', tail @ ..] = self.remaining {
            self.remaining = tail;
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        self.ws();
        if let Some(tail) = self.remaining.strip_prefix(&[byte]) {
            self.remaining = tail;
            true
        } else {
            false
        }
    }

    fn string(&mut self) -> Result<String, Invalid> {
        self.ws();
        let [b'"', tail @ ..] = self.remaining else {
            return Err(Invalid::Syntax);
        };
        let mut escaped = false;
        for (i, &byte) in tail.iter().enumerate() {
            if !escaped && byte == b'"' {
                let (token, rest) = self.remaining.split_at(i + 2);
                self.remaining = rest;
                return serde_json::from_slice(token).map_err(|_| Invalid::Syntax);
            }
            escaped = !escaped && byte == b'\\';
        }
        Err(Invalid::Syntax)
    }

    fn value(&mut self, depth: u8, scope: Scope<'_>) -> Result<Value, Invalid> {
        if depth >= 128 {
            return Err(Invalid::Depth);
        }
        self.ws();
        match self.remaining.first().copied() {
            Some(b'{') => {
                self.remaining = &self.remaining[1..];
                let mut object = Map::new();
                if !self.eat(b'}') {
                    loop {
                        scope.check(object.len(), false)?;
                        let key = self.string()?;
                        if reserved_key(&key) || object.contains_key(&key) || !self.eat(b':') {
                            return Err(Invalid::Syntax);
                        }
                        let child = self.value(depth + 1, scope.member(&key))?;
                        object.insert(key, child);
                        if self.eat(b'}') {
                            break;
                        }
                        if !self.eat(b',') {
                            return Err(Invalid::Syntax);
                        }
                    }
                }
                Ok(Value::Object(object))
            }
            Some(b'[') => {
                self.remaining = &self.remaining[1..];
                let mut list = Vec::new();
                if !self.eat(b']') {
                    loop {
                        scope.check(list.len(), true)?;
                        list.push(self.value(depth + 1, scope.element())?);
                        if self.eat(b']') {
                            break;
                        }
                        if !self.eat(b',') {
                            return Err(Invalid::Syntax);
                        }
                    }
                }
                Ok(Value::Array(list))
            }
            Some(b'"') => self.string().map(Value::String),
            Some(b't') => self.literal(b"true", Value::Bool(true)),
            Some(b'f') => self.literal(b"false", Value::Bool(false)),
            Some(b'n') => self.literal(b"null", Value::Null),
            Some(b'-' | b'0'..=b'9') => {
                let end = self
                    .remaining
                    .iter()
                    .take_while(|b| matches!(b, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E'))
                    .count();
                let (token, rest) = self.remaining.split_at(end);
                self.remaining = rest;
                serde_json::from_slice::<Number>(token)
                    .map(Value::Number)
                    .map_err(|_| Invalid::Syntax)
            }
            _ => Err(Invalid::Syntax),
        }
    }

    fn literal(&mut self, bytes: &[u8], value: Value) -> Result<Value, Invalid> {
        self.remaining = self.remaining.strip_prefix(bytes).ok_or(Invalid::Syntax)?;
        Ok(value)
    }
}
