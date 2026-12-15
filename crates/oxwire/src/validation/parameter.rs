use std::fmt::{self, Write as _};

use laravel::validation::RuleValue;

// The pinned framework keeps RuleValue's InputValue private. Read only the
// outer string variant from Debug, never reconstitute a typed comparison.
// Stop before any non-string payload (which can include an array or file).
pub(super) fn comparison_text(
    value: &RuleValue,
    budget: Option<&super::SharedValidationBudget>,
) -> Option<String> {
    const PREFIX: &str = "RuleValue(Value(String(";
    struct StringValue<'a>(String, Option<&'a super::SharedValidationBudget>);
    impl fmt::Write for StringValue<'_> {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            super::reserve_presentation(self.1, text.len()).map_err(|_| fmt::Error)?;
            self.0.push_str(text);
            if self.0.starts_with(PREFIX) || PREFIX.starts_with(&self.0) {
                Ok(())
            } else {
                Err(fmt::Error)
            }
        }
    }

    let mut debug = StringValue(String::new(), budget);
    write!(&mut debug, "{value:?}").ok()?;
    let quoted = debug.0.strip_prefix(PREFIX)?.strip_suffix(")))")?;
    super::materialize(budget, quoted.len(), || {
        syn::parse_str::<syn::LitStr>(quoted).ok().map(|lit| lit.value())
    })
    .ok()?
}

// Illuminate encodes escaped dots first, then applies
// vsprintf(str_replace('*', '%s', parameter), captures) to every parameter
// when there are explicit keys. Never interpret percent signs in a capture
// itself, or in a declaration that has no captures.
pub(super) fn expand(
    parameter: String,
    captures: &[String],
    mut reserve: impl FnMut(usize) -> Result<(), &'static str>,
) -> Result<Vec<u8>, &'static str> {
    if captures.is_empty() || !parameter.contains(['*', '%']) {
        reserve(parameter.len())?;
        return Ok(parameter.into_bytes());
    }

    reserve(parameter.len().saturating_add(parameter.matches('*').count()))?;
    let format = parameter.replace('*', "%s");
    let mut remaining = format.as_bytes();
    let mut output = Output {
        bytes: Vec::new(),
        reserve,
    };
    let mut sequential = 0;
    while let Some(index) = remaining.iter().position(|&byte| byte == b'%') {
        output.write(&remaining[..index])?;
        remaining = &remaining[index + 1..];
        if let Some(tail) = remaining.strip_prefix(b"%") {
            output.write(b"%")?;
            remaining = tail;
            continue;
        }

        let spec = Specifier::parse(&mut remaining)?;
        let index = spec.position.unwrap_or_else(|| {
            let index = sequential;
            sequential += 1;
            index
        });
        let capture = captures.get(index).ok_or("not enough wildcard captures")?;
        spec.write(capture, &mut output)?;
    }
    output.write(remaining)?;
    Ok(output.bytes)
}

/// Percent-formatting is byte-oriented in PHP, including %c and truncation
/// that can produce invalid UTF-8. Every write goes through the same gate.
struct Output<F> {
    bytes: Vec<u8>,
    reserve: F,
}

impl<F: FnMut(usize) -> Result<(), &'static str>> Output<F> {
    fn write(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        (self.reserve)(bytes.len())?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn padded(
        &mut self,
        sign: Option<u8>,
        bytes: &[u8],
        pad: u8,
        count: usize,
        left: bool,
    ) -> Result<(), &'static str> {
        (self.reserve)(
            bytes
                .len()
                .saturating_add(count)
                .saturating_add(usize::from(sign.is_some())),
        )?;
        self.bytes.extend(sign);
        if !left {
            self.bytes.extend(std::iter::repeat_n(pad, count));
        }
        self.bytes.extend_from_slice(bytes);
        if left {
            self.bytes.extend(std::iter::repeat_n(pad, count));
        }
        Ok(())
    }
}

struct Specifier {
    position: Option<usize>,
    left: bool,
    plus: bool,
    pad: u8,
    width: usize,
    precision: Option<usize>,
    kind: u8,
}

impl Specifier {
    fn parse(tail: &mut &[u8]) -> Result<Self, &'static str> {
        let digits = tail.iter().take_while(|byte| byte.is_ascii_digit()).count();
        let position = if tail.get(digits) == Some(&b'$') {
            let position = take_number(tail)?
                .and_then(|position| position.checked_sub(1))
                .ok_or("argument position must be positive")?;
            *tail = &tail[1..];
            Some(position)
        } else {
            None
        };
        let (mut pad, mut left, mut plus) = (b' ', false, false);
        while let Some((&flag, rest)) = tail.split_first() {
            match flag {
                b'-' => left = true,
                b'+' => plus = true,
                b' ' | b'0' => pad = flag,
                b'\'' => {
                    let (&byte, rest) = rest.split_first().ok_or("missing padding byte")?;
                    pad = byte;
                    *tail = rest;
                    continue;
                }
                _ => break,
            }
            *tail = rest;
        }
        let width = take_number(tail)?.unwrap_or(0);
        let precision = if let Some(rest) = tail.strip_prefix(b".") {
            *tail = rest;
            take_number(tail)?
        } else {
            None
        };
        if let Some(rest) = tail.strip_prefix(b"l") {
            *tail = rest;
        }
        let (&kind, rest) = tail.split_first().ok_or("missing format specifier")?;
        *tail = rest;
        Ok(Self {
            position,
            left,
            plus,
            pad,
            width,
            precision,
            kind,
        })
    }

    fn write(
        &self,
        capture: &str,
        output: &mut Output<impl FnMut(usize) -> Result<(), &'static str>>,
    ) -> Result<(), &'static str> {
        let owned;
        let bytes = match self.kind {
            b'%' => return output.write(b"%"),
            b's' => &capture.as_bytes()[..self.precision.unwrap_or(capture.len()).min(capture.len())],
            b'c' => return output.write(&[as_integer(capture) as u8]),
            b'b' | b'o' | b'x' | b'X' if self.precision.is_some() => &[][..],
            kind => {
                owned = match kind {
                    b'd' if self.plus => format!("{:+}", as_integer(capture)),
                    b'd' => as_integer(capture).to_string(),
                    b'u' => (as_integer(capture) as u64).to_string(),
                    b'b' => format!("{:b}", as_integer(capture) as u64),
                    b'o' => format!("{:o}", as_integer(capture) as u64),
                    b'x' => format!("{:x}", as_integer(capture) as u64),
                    b'X' => format!("{:X}", as_integer(capture) as u64),
                    b'e' | b'E' | b'f' | b'F' | b'g' | b'G' | b'h' | b'H' => {
                        format_float(kind, capture, self.precision, self.plus)?
                    }
                    _ => return Err("unknown format specifier"),
                };
                owned.as_bytes()
            }
        };

        // PHP formats infinities without the requested field width.
        if matches!(bytes, b"INF" | b"-INF") && !matches!(self.kind, b's' | b'X') {
            return output.write(
                if bytes == b"INF" && self.plus && !self.left && self.pad == b'0' {
                    b"+NF"
                } else {
                    bytes
                },
            );
        }

        // Avoid allocating an unbounded parameter for every expanded row.
        let padding = self.width.saturating_sub(bytes.len());
        if padding > 65_536 {
            return Err("format padding exceeds 65536 bytes");
        }
        let pad = if self.left && self.pad == b'0' && matches!(self.kind, b'd' | b'u') {
            b' '
        } else {
            self.pad
        };
        // A signed number's sign precedes zero padding.
        let (sign, bytes) = if !self.left
            && pad == b'0'
            && !matches!(self.kind, b's')
            && let Some((&sign @ (b'-' | b'+'), rest)) = bytes.split_first()
        {
            (Some(sign), rest)
        } else {
            (None, bytes)
        };
        output.padded(sign, bytes, pad, padding, self.left)
    }
}

fn take_number(tail: &mut &[u8]) -> Result<Option<usize>, &'static str> {
    let mut number = None;
    while let Some((&digit, rest)) = tail.split_first() {
        if !digit.is_ascii_digit() {
            break;
        }
        number = Some(
            number
                .unwrap_or(0_u32)
                .checked_mul(10)
                .and_then(|n| n.checked_add(u32::from(digit - b'0')))
                .filter(|&n| n < i32::MAX as u32)
                .ok_or("format number is out of range")?,
        );
        *tail = rest;
    }
    Ok(number.map(|n| n as usize))
}

// PHP casts the leading decimal portion of a string (not necessarily the
// whole string). Retain exact integers before falling back to a float cast.
fn numeric_prefix(input: &str) -> &str {
    let input = input.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\u{b}');
    let digits = |bytes: &[u8]| bytes.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let bytes = input.as_bytes();
    let sign = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let mut end = sign + digits(&bytes[sign..]);
    if bytes.get(end) == Some(&b'.') {
        end += 1 + digits(&bytes[end + 1..]);
    }
    if end == sign || (end == sign + 1 && bytes.get(sign) == Some(&b'.')) {
        return "";
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let exponent = end + 1 + usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let length = digits(&bytes[exponent..]);
        if length > 0 {
            end = exponent + length;
        }
    }
    // All consumed bytes are ASCII. Keep the UTF-8 conversion checked.
    input.get(..end).unwrap_or_default()
}

fn as_integer(input: &str) -> i64 {
    let prefix = numeric_prefix(input);
    prefix.parse().unwrap_or_else(|_| {
        let number = prefix.parse::<f64>().unwrap_or_default();
        if number.is_finite() { number as i64 } else { 0 }
    })
}

fn format_float(kind: u8, input: &str, precision: Option<usize>, plus: bool) -> Result<String, &'static str> {
    let number = numeric_prefix(input).parse::<f64>().unwrap_or_default();
    if number.is_infinite() {
        return Ok(if number.is_sign_negative() { "-INF" } else { "INF" }.into());
    }
    let general = matches!(kind, b'g' | b'G' | b'h' | b'H');
    let sign = if number.is_sign_negative() && (number != 0.0 || general) {
        "-"
    } else if plus {
        "+"
    } else {
        ""
    };
    let number = number.abs();
    let precision = precision.unwrap_or(6).min(53);
    if matches!(kind, b'f' | b'F') {
        return Ok(format!("{sign}{number:.precision$}"));
    }

    let digits = if general {
        precision.saturating_sub(1)
    } else {
        precision
    };
    let scientific = format!("{number:.digits$e}");
    let (mantissa, exponent) = scientific
        .split_once('e')
        .ok_or("invalid scientific conversion")?;
    let exponent: i32 = exponent.parse().map_err(|_| "invalid scientific exponent")?;
    let trim = |number: &str| {
        if number.contains('.') {
            number.trim_end_matches('0').trim_end_matches('.').len()
        } else {
            number.len()
        }
    };
    if general && (-4..precision.max(1) as i32).contains(&exponent) {
        let decimals = (digits as i32 - exponent).max(0) as usize;
        let fixed = format!("{number:.decimals$}");
        return Ok(format!("{sign}{}", &fixed[..trim(&fixed)]));
    }
    let exp = if kind.is_ascii_uppercase() { 'E' } else { 'e' };
    let mantissa = if general {
        &mantissa[..trim(mantissa)]
    } else {
        mantissa
    };
    let fraction = if general && !mantissa.contains('.') {
        ".0"
    } else {
        ""
    };
    Ok(format!("{sign}{mantissa}{fraction}{exp}{exponent:+}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(parameter: String, captures: &[String]) -> Result<Vec<u8>, &'static str> {
        super::expand(parameter, captures, |_| Ok(()))
    }

    #[test]
    fn formatting_reserves_padding_before_materializing_it() {
        let mut charges = Vec::new();
        let error = super::expand("%1$4096s".into(), &["a".into()], |bytes| {
            charges.push(bytes);
            if bytes > 32 { Err("budget") } else { Ok(()) }
        });
        assert_eq!(error, Err("budget"));
        assert_eq!(charges, [8, 0, 4096]);
    }

    #[test]
    fn character_conversion_reserves_its_byte_before_writing() {
        let mut remaining = 2_usize;
        let result = super::expand("%c".into(), &["65".into()], |bytes| {
            remaining = remaining.checked_sub(bytes).ok_or("budget")?;
            Ok(())
        });
        assert_eq!(result, Err("budget"));
        assert_eq!(remaining, 0);
    }

    #[test]
    fn formatting_uses_php_positions_bytes_and_numeric_casts() {
        let cases = [
            ("%2$s-%s", ["first", "second"], "second-first"),
            ("%s", ["50% *", ""], "50% *"),
            ("%1$'.5s", ["ab", ""], "...ab"),
            ("%1$.2s", ["éclair", ""], "é"),
            ("%05d", ["-7", ""], "-0007"),
            ("%d", ["12tail", ""], "12"),
            ("%d", ["+東京", ""], "0"),
            ("%d", ["12e-東京", ""], "12"),
            ("%d", ["12e+3東京", ""], "12000"),
            ("%c", ["65", ""], "A"),
            ("%2$b/%2$o/%2$X", ["", "15"], "1111/17/F"),
            ("%g", ["0.00001", ""], "1.0e-5"),
            ("%.0E", ["999999.9", ""], "1E+6"),
        ];
        for (format, [first, second], expected) in cases {
            assert_eq!(
                expand(format.into(), &[first.into(), second.into()]),
                Ok(expected.as_bytes().to_vec())
            );
        }
        let capture = "é".to_owned();
        assert_eq!(
            expand("%.1s".into(), std::slice::from_ref(&capture)),
            Ok(vec![0xc3])
        );
        for format in ["%", "%2$s", "%q"] {
            assert!(
                expand(format.into(), std::slice::from_ref(&capture)).is_err(),
                "{format}"
            );
        }
    }

    #[test]
    fn reads_only_the_effective_string_and_decodes_rust_debug_escapes() {
        let text = "é\\.\u{1b}\n\"*%s";
        assert_eq!(
            comparison_text(&RuleValue::from(Some(text)), None),
            Some(text.into())
        );
        assert_eq!(comparison_text(&RuleValue::from(vec![text]), None), None);
        assert_eq!(comparison_text(&RuleValue::from(1), None), None);
    }
}
