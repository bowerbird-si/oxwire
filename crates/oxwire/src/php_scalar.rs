//! PHP numeric-string classification and comparison.

use std::cmp::Ordering;

pub(crate) enum NumericString {
    Integer(i64),
    Double { value: f64, overflow: Option<Ordering> },
}

fn php_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n' | '\x0b' | '\x0c')
}

pub(crate) fn numeric(text: &str) -> Option<NumericString> {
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

pub(crate) fn compare_text(left: &str, right: &str) -> Ordering {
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
