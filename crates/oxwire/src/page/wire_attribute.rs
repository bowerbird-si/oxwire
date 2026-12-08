use oxblade::{
    attributes::AttributeValue,
    check::Signature,
    extend::AttributeBagMethod,
    shape::{Html, TypeDesc},
    value::{Arg, Object, Value},
};

#[derive(Debug)]
struct WireDirective {
    name: String,
    directive: Option<String>,
    value: serde_json::Value,
    modifiers: Vec<String>,
    float: Option<f64>,
    html: Html,
}

// PHP 8 uses the default precision of 14 significant digits for a float cast.
// Use the rounded scientific exponent to choose the notation, then reuse the
// rounded digits so the fixed rendering does not round a second time.
fn php_float(value: f64) -> String {
    if !value.is_finite() {
        return if value.is_nan() {
            "NAN"
        } else if value.is_sign_negative() {
            "-INF"
        } else {
            "INF"
        }
        .into();
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let rounded = format!("{:.13e}", value.abs());
    let Some((mantissa, exponent)) = rounded.split_once('e') else {
        return rounded;
    };
    let exponent = exponent.parse::<i32>().unwrap_or_default();
    let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
    if !(-4..14).contains(&exponent) {
        let fraction = if mantissa.contains('.') { "" } else { ".0" };
        return format!("{sign}{mantissa}{fraction}E{exponent:+}");
    }
    let digits = mantissa.replace('.', "");
    let point = exponent + 1;
    if point <= 0 {
        return format!("{sign}0.{}{digits}", "0".repeat(point.unsigned_abs() as usize));
    }
    let point = point as usize;
    if point >= digits.len() {
        return format!("{sign}{digits}{}", "0".repeat(point - digits.len()));
    }
    format!("{sign}{}.{}", &digits[..point], &digits[point..])
}

// Livewire 4.4.11 delegates to Collection::contains(), which uses PHP's
// non-strict in_array. Modifier strings are all truthy after array_filter.
#[allow(clippy::cast_precision_loss)] // Zend promotes a long to double for mixed comparison.
fn has_modifier(modifier: &str, value: &Value<'_>) -> bool {
    use crate::php_scalar::{NumericString, compare_text, numeric};

    if let Some(text) = value.as_str() {
        return compare_text(modifier, text).is_eq();
    }
    let numeric_eq = |integer: Option<i64>, float: Option<f64>| match numeric(modifier) {
        Some(NumericString::Integer(number)) => {
            integer.map_or_else(|| float == Some(number as f64), |value| number == value)
        }
        Some(NumericString::Double { value, .. }) => {
            integer.map_or(float, |integer| Some(integer as f64)) == Some(value)
        }
        None => false,
    };
    match value {
        Value::Bool(value) => *value,
        Value::Int(value) => numeric_eq(Some(*value), None),
        Value::Float(value) => numeric_eq(None, Some(*value)),
        Value::Json(serde_json::Value::Bool(value)) => *value,
        Value::Json(serde_json::Value::Number(value)) => numeric_eq(value.as_i64(), value.as_f64()),
        _ => false,
    }
}

impl<'a> Object<'a> for WireDirective {
    fn type_name(&self) -> &'static str {
        "WireDirective"
    }

    fn display(&self) -> oxblade::error::Result<String> {
        Ok(self.html.as_str().to_owned())
    }

    fn display_text(&self) -> Option<&str> {
        Some(self.html.as_str())
    }

    fn is_trusted_html(&self) -> bool {
        true
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<oxblade::error::Result<Value<'a>>> {
        let value = match (name, args.as_slice()) {
            ("name", []) => Value::string(self.name.clone()),
            ("directive", []) => self.directive.clone().map_or(Value::Bool(false), Value::string),
            ("value", []) => self
                .float
                .map_or_else(|| super::owned_blade_value(self.value.clone()), Value::Float),
            ("modifiers", []) => Value::List(self.modifiers.iter().cloned().map(Value::string).collect()),
            ("hasModifier" | "has_modifier", [Arg::Value(value)]) => Value::Bool(
                self.modifiers
                    .iter()
                    .any(|modifier| has_modifier(modifier, value)),
            ),
            ("toHtml" | "to_html", []) => Value::html(self.html.as_str().to_owned()),
            ("toString" | "to_string", []) => Value::string(if let Some(value) = self.float {
                php_float(value)
            } else {
                match &self.value {
                    serde_json::Value::String(value) => value.clone(),
                    serde_json::Value::Bool(true) => "1".into(),
                    serde_json::Value::Number(value) => value.to_string(),
                    _ => String::new(),
                }
            }),
            _ => return None,
        };
        Some(Ok(value))
    }
}

pub(super) fn registration() -> AttributeBagMethod {
    AttributeBagMethod::new(
        "wire",
        Signature::new(vec![TypeDesc::String], TypeDesc::Any),
        |bag, args, cx| {
            let name = args[0]
                .as_str()
                .ok_or_else(|| super::blade_error("wire() requires a directive name"))?;
            let prefix = format!("wire:{name}");
            let mut wire = WireDirective {
                name: name.into(),
                directive: None,
                value: serde_json::Value::Bool(false),
                modifiers: Vec::new(),
                float: None,
                html: Html::new(""),
            };
            // Livewire 4.4.11 uses whereStartsWith and takes the first match,
            // even when a longer directive name shares that prefix.
            if let Some((directive, value)) = bag.all().iter().find(|(key, _)| key.starts_with(&prefix)) {
                wire.directive = Some(directive.clone());
                wire.value = super::attribute(value);
                wire.float = wire
                    .value
                    .as_number()
                    .filter(|n| n.is_f64())
                    .and_then(|n| n.as_f64());
                if let AttributeValue::Float(value) = value {
                    wire.float = Some(*value);
                }
                wire.modifiers = directive
                    .replace(&prefix, "")
                    .split('.')
                    .filter(|m| !m.is_empty() && *m != "0")
                    .map(str::to_owned)
                    .collect();
                // The context's entry writer applies the same hardened escaping
                // and output bounds as the rest of the attribute bag.
                let escaped = match value {
                    AttributeValue::Html(text) => AttributeValue::Text(text.clone()),
                    _ => value.clone(),
                };
                wire.html = cx.render_entry(directive, &escaped)?;
            }
            Ok(Value::object(wire))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxblade::{
        attributes::{AttributeBag, Attributes},
        engine::{Environment, RequestContext},
        loader::MemoryLoader,
        value::ValueMap,
    };

    #[test]
    fn scalar_conversions_match_php() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../conformance/native/morph-markers/wp66.json"
        ))
        .unwrap();
        for case in fixture["wireFloats"].as_array().unwrap() {
            assert_eq!(
                php_float(case[0].as_f64().unwrap()),
                case[1].as_str().unwrap(),
                "{case}"
            );
        }
        for case in fixture["wireModifiers"].as_array().unwrap() {
            let modifiers = case[0]
                .as_str()
                .unwrap()
                .split('.')
                .filter(|m| !m.is_empty() && *m != "0");
            for (value, expected) in case[1]
                .as_array()
                .unwrap()
                .iter()
                .zip(case[2].as_array().unwrap())
            {
                let needle = super::super::owned_blade_value(value.clone());
                assert_eq!(
                    modifiers.clone().any(|m| has_modifier(m, &needle)),
                    expected.as_bool().unwrap(),
                    "{case}: {value}"
                );
            }
        }
    }

    #[test]
    fn echo_escapes_the_entry_and_string_cast_is_only_the_value() -> oxblade::error::Result<()> {
        let env = Environment::builder(MemoryLoader::new().view(
            "page",
            concat!(
                "{{ attributes.wire('model') }}|{{ attributes.wire('model').toString() }}|",
                "{{ attributes.wire('absent').modifiers().len() }}|",
                "{{ attributes.wire('absent').hasModifier('live') }}",
            ),
        ))
        .attribute_bag_method(registration())?
        .build();
        let attributes = AttributeBag::new(Attributes::from([
            ("wire:model.live".into(), AttributeValue::Text("x\"<&".into())),
            ("wire:model".into(), AttributeValue::Text("later".into())),
        ]));
        let values = ValueMap::from([("attributes".into(), Value::object(attributes))]);
        let rendered =
            env.__adapter_render_layers_with_top_level("page", [], values, &RequestContext::default(), None)?;
        assert_eq!(
            rendered,
            "wire:model.live=\"x&quot;&lt;&amp;\"|x&quot;&lt;&amp;|0|false"
        );
        Ok(())
    }
}
