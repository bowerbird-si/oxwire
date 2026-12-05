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
    Updates(usize),
    Params(usize),
    Envelope(&'a crate::Limits),
    Components(&'a crate::Limits),
    Component(&'a crate::Limits),
    Calls(&'a crate::Limits),
    Call(&'a crate::Limits),
    Text,
    MetadataRoot,
    Metadata,
    Unbounded,
}

impl<'a> Scope<'a> {
    fn member(self, key: &str) -> Result<Self, Invalid> {
        Ok(match (self, key) {
            (Self::Envelope(limits), "components") => Self::Components(limits),
            (Self::Component(limits), "calls") => Self::Calls(limits),
            (Self::Component(limits), "updates") => Self::Updates(limits.max_container_entries),
            (Self::Call(limits), "params") => Self::Params(limits.max_container_entries),
            (Self::Envelope(_), "_token") | (Self::Component(_), "snapshot") | (Self::Call(_), "method") => {
                Self::Text
            }
            (Self::Call(_), "metadata") => Self::MetadataRoot,
            (Self::MetadataRoot | Self::Metadata, _) => Self::Metadata,
            (Self::Updates(max) | Self::Params(max), _) => Self::Payload(max),
            (Self::Payload(_), _) => self,
            (Self::Unbounded, _) => Self::Unbounded,
            _ => return Err(Invalid::Syntax),
        })
    }

    fn framing(self) -> bool {
        !matches!(
            self,
            Self::Payload(_) | Self::Updates(_) | Self::Params(_) | Self::Unbounded
        )
    }

    fn accepts(self, first: Option<u8>) -> bool {
        match self {
            Self::Envelope(_) | Self::Component(_) | Self::Call(_) => first == Some(b'{'),
            Self::Components(_) | Self::Calls(_) => first == Some(b'['),
            Self::Text => first == Some(b'"'),
            Self::Updates(_) | Self::Params(_) => matches!(first, Some(b'{' | b'[')),
            Self::MetadataRoot => matches!(first, Some(b'{' | b'[' | b'n')),
            _ => true,
        }
    }

    fn element(self) -> Self {
        match self {
            Self::Components(limits) => Self::Component(limits),
            Self::Calls(limits) => Self::Call(limits),
            Self::Params(max) => Self::Payload(max),
            Self::MetadataRoot => Self::Metadata,
            Self::Payload(_) | Self::Metadata => self,
            _ => Self::Unbounded,
        }
    }

    fn check(self, len: usize, array: bool) -> Result<(), Invalid> {
        match self {
            Self::Payload(max) | Self::Updates(max) | Self::Params(max) if len >= max => Err(Invalid::Depth),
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
    let mut reader = Reader {
        remaining: bytes,
        // A request can disable the configured byte and count budgets, not
        // the allocation ceiling for its envelope and metadata.
        framing_nodes: 65_536,
        framing_bytes: 16 * 1024 * 1024,
    };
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
    framing_nodes: usize,
    framing_bytes: usize,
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

    fn string(&mut self, framing: bool) -> Result<String, Invalid> {
        self.ws();
        let [b'"', tail @ ..] = self.remaining else {
            return Err(Invalid::Syntax);
        };
        let mut escaped = false;
        for (i, &byte) in tail.iter().enumerate() {
            if !escaped && byte == b'"' {
                let (token, rest) = self.remaining.split_at(i + 2);
                if framing {
                    self.charge_bytes(token.len())?;
                }
                self.remaining = rest;
                return serde_json::from_slice(token).map_err(|_| Invalid::Syntax);
            }
            escaped = !escaped && byte == b'\\';
        }
        Err(Invalid::Syntax)
    }

    fn charge_bytes(&mut self, bytes: usize) -> Result<(), Invalid> {
        self.framing_bytes = self.framing_bytes.checked_sub(bytes).ok_or(Invalid::Depth)?;
        Ok(())
    }

    fn value(&mut self, depth: u8, scope: Scope<'_>) -> Result<Value, Invalid> {
        if depth >= 128 {
            return Err(Invalid::Depth);
        }
        self.ws();
        let first = self.remaining.first().copied();
        if !scope.accepts(first) {
            return Err(Invalid::Syntax);
        }
        let framing = scope.framing();
        if framing {
            self.framing_nodes = self.framing_nodes.checked_sub(1).ok_or(Invalid::Depth)?;
        }
        match first {
            Some(b'{') => {
                self.remaining = &self.remaining[1..];
                let mut object = Map::new();
                if !self.eat(b'}') {
                    loop {
                        scope.check(object.len(), false)?;
                        let key = self.string(framing)?;
                        if reserved_key(&key) || object.contains_key(&key) || !self.eat(b':') {
                            return Err(Invalid::Syntax);
                        }
                        let child = self.value(depth + 1, scope.member(&key)?)?;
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
                    if matches!(scope, Scope::Updates(_) | Scope::MetadataRoot) {
                        return Err(Invalid::Syntax);
                    }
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
            Some(b'"') => self.string(framing).map(Value::String),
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
                if framing {
                    self.charge_bytes(token.len())?;
                }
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
