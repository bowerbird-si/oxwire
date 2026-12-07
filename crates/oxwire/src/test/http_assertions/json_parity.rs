//! JSON matching rules observed in Laravel 13.39.0 (MIT), AssertableJsonString.

use std::{cmp::Ordering, fmt::Write as _};

use serde_json::{Number, Value};

mod php_sort;

use php_sort::sort_regular;

/// Laravel checks literal top-level keys first without a wildcard. With a
/// wildcard it tests the flattened keys, including empty containers as
/// leaves. A wildcard covers one nonempty segment, not a dot.
pub(super) fn missing_path_match<'a>(value: &'a Value, path: &str) -> Option<(String, &'a Value)> {
    if !path.contains('*') {
        return index(value, path)
            .or_else(|| path.split('.').try_fold(value, index))
            .map(|value| (path.to_owned(), value));
    }

    let pattern = path
        .split('.')
        .map(|segment| {
            if segment == "*" {
                "[^.]+".to_owned()
            } else {
                regex::escape(segment)
            }
        })
        .collect::<Vec<_>>()
        .join(r"\.");
    let pattern = regex::Regex::new(&format!(r"\A{pattern}(?:\.|\n?\z)"))
        .unwrap_or_else(|error| panic!("invalid JSON path {path:?}: {error}"));
    match value {
        Value::Array(_) | Value::Object(_) => scan_leaves(value, &mut String::new(), &pattern, false),
        _ => pattern.is_match("0").then(|| ("0".to_owned(), value)),
    }
}

fn index<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Array(values) => values.get(usize::try_from(integer_key(key)?).ok()?),
        Value::Object(values) => values.get(key),
        _ => None,
    }
}

fn scan_leaves<'a>(
    value: &'a Value,
    path: &mut String,
    pattern: &regex::Regex,
    nested: bool,
) -> Option<(String, &'a Value)> {
    let len = path.len();
    let mut visit = |key: &str, value: &'a Value| {
        if nested {
            path.push('.');
        }
        path.push_str(key);
        let found = match value {
            Value::Object(values) if !values.is_empty() => scan_leaves(value, path, pattern, true),
            Value::Array(values) if !values.is_empty() => scan_leaves(value, path, pattern, true),
            _ => pattern.is_match(path).then(|| (path.clone(), value)),
        };
        path.truncate(len);
        found
    };
    match value {
        Value::Object(values) => values.iter().find_map(|(key, value)| visit(key, value)),
        Value::Array(values) => values
            .iter()
            .enumerate()
            .find_map(|(i, value)| visit(&i.to_string(), value)),
        _ => None,
    }
}

/// Return the first expected member whose presence differs from the requested
/// verdict. Laravel searches independently for each member in the recursively
/// sorted encoding. A nested value must match as a whole; members need not be
/// in the same object. The three terminators prevent a prefix match on a value.
pub(super) fn fragment_mismatch(actual: &Value, expected: Value, present: bool) -> Option<String> {
    let actual = match actual {
        Value::Array(_) | Value::Object(_) => actual.clone(),
        value => Value::Array(vec![value.clone()]),
    };
    let actual = encode(&normalize(actual));
    let pairs = match normalize(expected) {
        Value::Object(keys) => keys.into_iter().collect::<Vec<_>>(),
        Value::Array(items) => items
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        _ => panic!("a JSON fragment must be an object or array"),
    };

    for (key, value) in pairs {
        // A PHP one-element associative array with key 0 encodes as a list.
        let needle = if key == "0" {
            encode(&value)
        } else {
            format!("{}:{}", encode(&Value::String(key)), encode(&value))
        };
        let found = [']', '}', ',']
            .into_iter()
            .any(|end| actual.contains(&format!("{needle}{end}")));
        if found != present {
            return Some(needle);
        }
    }
    None
}

fn integer_key(key: &str) -> Option<i64> {
    key.parse::<i64>().ok().filter(|n| n.to_string() == key)
}

fn normalize(value: Value) -> Value {
    match value {
        Value::Array(list) => Value::Array(sort_regular(list.into_iter().map(normalize).collect(), compare)),
        Value::Object(map) => {
            let entries = map
                .into_iter()
                .map(|(key, value)| (key, normalize(value)))
                .collect::<Vec<_>>();
            let is_list = |entries: &[(String, Value)]| {
                entries
                    .iter()
                    .enumerate()
                    .all(|(i, (key, _))| key == &i.to_string())
            };
            if is_list(&entries) {
                return Value::Array(sort_regular(
                    entries.into_iter().map(|(_, v)| v).collect(),
                    compare,
                ));
            }
            let entries = sort_regular(entries, |(left, _), (right, _)| {
                match (integer_key(left), integer_key(right)) {
                    (Some(left), Some(right)) => left.cmp(&right),
                    _ => compare_text(left, right),
                }
            });
            if is_list(&entries) {
                Value::Array(entries.into_iter().map(|(_, v)| v).collect())
            } else {
                Value::Object(entries.into_iter().collect())
            }
        }
        _ => value,
    }
}

enum NumericString {
    Integer(i64),
    Double { value: f64, overflow: Option<Ordering> },
}

fn php_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n' | '\x0b' | '\x0c')
}

fn numeric(text: &str) -> Option<NumericString> {
    // Zend accepts these six ASCII whitespace bytes at either end. Leading
    // whitespace is skipped before classifying the number. For the 19-digit
    // signed minimum, Zend compares the original digit suffix (including any
    // trailing whitespace) with its limit string, marking it as negative overflow
    // if anything follows the digits.
    let leading_trimmed = text.trim_start_matches(php_space);
    let text = leading_trimmed.trim_end_matches(php_space);
    if let Ok(value) = text.parse::<i64>()
        && (value != i64::MIN || text.len() == leading_trimmed.len())
    {
        return Some(NumericString::Integer(value));
    }
    if !text
        .bytes()
        .all(|b| matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E'))
    {
        return None;
    }
    let value = text.parse::<f64>().ok()?;
    let unsigned = text.trim_start_matches(['+', '-']);
    let digits = unsigned.split(['.', 'e', 'E']).next().unwrap_or_default();
    // A validated integer token reaches this branch only on overflow (including
    // the minimum with trailing whitespace). Zend also marks overflow before
    // looking for a decimal point or exponent after 20 significant digits.
    let overflow = (digits == unsigned || digits.trim_start_matches('0').len() >= 20).then(|| {
        if text.starts_with('-') {
            Ordering::Less
        } else {
            Ordering::Greater
        }
    });
    Some(NumericString::Double { value, overflow })
}

fn compare_text(left: &str, right: &str) -> Ordering {
    use NumericString::{Double, Integer};

    // PHP 8.4 zendi_smart_strcmp: compare longs exactly, account for the
    // overflow side against a long, and use binary string ordering when
    // rounded doubles on the same overflow side (or equal infinities) tie.
    // The fallback compares the original bytes, including whitespace.
    match (numeric(left), numeric(right)) {
        (Some(Integer(a)), Some(Integer(b))) => a.cmp(&b),
        (Some(Integer(a)), Some(Double { value, overflow })) => overflow.map_or_else(
            || (a as f64).partial_cmp(&value).unwrap_or(Ordering::Equal),
            Ordering::reverse,
        ),
        (Some(Double { value, overflow }), Some(Integer(b))) => {
            overflow.unwrap_or_else(|| value.partial_cmp(&(b as f64)).unwrap_or(Ordering::Equal))
        }
        (
            Some(Double {
                value: a,
                overflow: oa,
            }),
            Some(Double {
                value: b,
                overflow: ob,
            }),
        ) => {
            if a == b && (!a.is_finite() || (oa.is_some() && oa == ob)) {
                left.cmp(right)
            } else {
                a.partial_cmp(&b).unwrap_or(Ordering::Equal)
            }
        }
        _ => left.cmp(right),
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(value) => !matches!(value.as_str(), "" | "0"),
        Value::Array(values) => !values.is_empty(),
        Value::Object(values) => !values.is_empty(),
    }
}

fn compare(left: &Value, right: &Value) -> Ordering {
    match (left, right) {
        (Value::Bool(_), _) | (_, Value::Bool(_)) => truthy(left).cmp(&truthy(right)),
        (Value::Null, Value::String(s)) => "".cmp(s),
        (Value::String(s), Value::Null) => s.as_str().cmp(""),
        (Value::Null, _) | (_, Value::Null) => truthy(left).cmp(&truthy(right)),
        (Value::String(left), Value::String(right)) => compare_text(left, right),
        (Value::Number(left), Value::Number(right)) => match (left.as_i64(), right.as_i64()) {
            (Some(left), Some(right)) => left.cmp(&right),
            _ => left
                .as_f64()
                .partial_cmp(&right.as_f64())
                .unwrap_or(Ordering::Equal),
        },
        (Value::Number(left), Value::String(right)) => compare_text(&left.to_string(), right),
        (Value::String(left), Value::Number(right)) => compare_text(left, &right.to_string()),
        (Value::Array(left), Value::Array(right)) => left.len().cmp(&right.len()).then_with(|| {
            left.iter()
                .zip(right)
                .map(|(left, right)| compare(left, right))
                .find(|&order| order != Ordering::Equal)
                .unwrap_or(Ordering::Equal)
        }),
        (Value::Object(left), Value::Object(right)) => left.len().cmp(&right.len()).then_with(|| {
            if left.keys().all(|key| right.contains_key(key)) {
                left.iter()
                    .map(|(key, value)| compare(value, &right[key]))
                    .find(|&order| order != Ordering::Equal)
                    .unwrap_or(Ordering::Equal)
            } else {
                // PHP's regular comparison of arrays with incomparable keys
                // has no total order. Keep input order for these ties.
                Ordering::Equal
            }
        }),
        (Value::Array(left), Value::Object(right)) => left.len().cmp(&right.len()),
        (Value::Object(left), Value::Array(right)) => left.len().cmp(&right.len()),
        (Value::Array(_) | Value::Object(_), _) => Ordering::Greater,
        (_, Value::Array(_) | Value::Object(_)) => Ordering::Less,
    }
}

fn encode(value: &Value) -> String {
    fn append(value: &Value, out: &mut String) {
        match value {
            Value::Number(number) => out.push_str(&number_string(number)),
            Value::String(value) => {
                let serialized = serde_json::to_string(value).unwrap_or_else(|error| panic!("{error}"));
                out.push_str(
                    &serialized
                        .replace('/', r"\/")
                        .replace('\u{2028}', r"\u2028")
                        .replace('\u{2029}', r"\u2029"),
                );
            }
            Value::Array(items) => {
                out.push('[');
                for (i, value) in items.iter().enumerate() {
                    if i != 0 {
                        out.push(',');
                    }
                    append(value, out);
                }
                out.push(']');
            }
            Value::Object(items) => {
                out.push('{');
                for (i, (key, value)) in items.iter().enumerate() {
                    if i != 0 {
                        out.push(',');
                    }
                    append(&Value::String(key.clone()), out);
                    out.push(':');
                    append(value, out);
                }
                out.push('}');
            }
            Value::Null => out.push_str("null"),
            Value::Bool(value) => {
                let _ = write!(out, "{value}");
            }
        }
    }

    let mut out = String::new();
    append(value, &mut out);
    out
}

fn number_string(number: &Number) -> String {
    if let Some(integer) = number.as_i64() {
        return integer.to_string();
    }
    let Some(float) = number.as_f64() else {
        return number.to_string();
    };
    if float.fract() == 0.0 && float.abs() < 1e17 {
        return format!("{float:.0}");
    }
    Number::from_f64(float).map_or_else(|| number.to_string(), |number| number.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_maximum_sort_matches_php_at_partition_cutoffs() {
        use sha2::{Digest as _, Sha256};

        const NUMBERS: [&str; 4] = [
            "9223372036854775807",
            "9223372036854775806",
            "9.223372036854775808e18",
            "9223372036854775808.0",
        ];
        // PHP 8.4.27 sort($values, SORT_REGULAR), followed by SHA-256 of
        // the sorted H/L/E/D labels. These straddle both Zend cutoffs.
        for (size, expected) in [
            (
                16,
                "1be38e5b5ee4bc3ebe1a22daae680f2c022cffd3802ff3b1bddd56c83e75a9a0",
            ),
            (
                17,
                "f645b32388fa168bfdb2d491de9cfa229c6f7eadbf98efe2da32ea29bda99b34",
            ),
            (
                1023,
                "e9d9148a15aa79cd8ee46e66dde5e8c87ff66574e1b778697e88b84704e53684",
            ),
            (
                1024,
                "1ed77d55ade0e5b1bc44d18859ca86e55a29512a6790e5ba3d296a037466d5b8",
            ),
        ] {
            let input = (0..size).map(|i| (i / 7 + (i % 5) * (i % 11)) % 4).collect();
            let sorted = sort_regular(input, |&a, &b| compare_text(NUMBERS[a], NUMBERS[b]));
            let labels: Vec<_> = sorted.into_iter().map(|i| b"HLED"[i]).collect();
            assert_eq!(format!("{:x}", Sha256::digest(labels)), expected, "size {size}");
        }
    }

    #[test]
    fn numeric_string_order_matches_php() {
        let cases: Value = serde_json::from_str(include_str!(
            "../../../../../conformance/native/devtools/http-assertions.json"
        ))
        .unwrap();
        for (name, case) in cases.as_object().unwrap() {
            let Some(order) = case["comparison"].as_i64() else {
                continue;
            };
            // The PHP fixture records the comparison in response order.
            // The assertion's expected list has the same pair reversed.
            let expected = case["expected"]["ids"].as_array().unwrap();
            let right = expected[0].as_str().unwrap();
            let left = expected[1].as_str().unwrap();
            assert_eq!(compare_text(left, right), order.cmp(&0), "{name}");
            assert_eq!(compare_text(right, left), 0.cmp(&order), "{name} reversed");
        }
    }
}
