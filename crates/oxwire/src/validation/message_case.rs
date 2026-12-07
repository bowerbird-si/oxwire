use laravel::validation::{Field, Rule};
use rand::distr::{Alphanumeric, SampleString};

use super::{dependent, literal};

// Only the Laravel replacers that keep case. For example, present_unless
// and missing_unless intentionally only replace lowercase :other / :value.
fn replacements(kind: &str) -> &'static [&'static str] {
    match kind {
        "RequiredIf" | "AcceptedIf" | "DeclinedIf" | "PresentIf" | "MissingIf" | "ProhibitedIf" => {
            &["other", "value"]
        }
        "RequiredIfAccepted"
        | "RequiredIfDeclined"
        | "ProhibitedIfAccepted"
        | "ProhibitedIfDeclined"
        | "Same"
        | "Different"
        | "Prohibits" => &["other"],
        "RequiredUnless" | "ProhibitedUnless" => &["other", "values"],
        "RequiredWith" | "RequiredWithAll" | "RequiredWithout" | "RequiredWithoutAll" | "PresentWith"
        | "PresentWithAll" | "MissingWith" | "MissingWithAll" => &["values"],
        _ => &[],
    }
}

pub(super) fn conditional_template(kind: &str) -> Option<&'static str> {
    match kind {
        "RequiredIf" => Some("The :attribute field is required when :other is :value."),
        "AcceptedIf" => Some("The :attribute field must be accepted when :other is :value."),
        "DeclinedIf" => Some("The :attribute field must be declined when :other is :value."),
        "PresentIf" => Some("The :attribute field must be present when :other is :value."),
        "MissingIf" => Some("The :attribute field must be missing when :other is :value."),
        "ProhibitedIf" => Some("The :attribute field is prohibited when :other is :value."),
        _ => None,
    }
}

fn ucfirst(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        let mut upper = first.to_uppercase();
        let initial: String = upper
            .next()
            .into_iter()
            .chain(upper.flat_map(char::to_lowercase))
            .collect();
        initial + chars.as_str()
    })
}

pub(super) fn needs_bridge(rule: &Rule) -> bool {
    let kind = literal::rule_kind(rule);
    if replacements(&kind).is_empty() && !lowercase_only(&kind) {
        return false;
    }
    literal::rule_message(rule).is_some_and(|template| template.contains(':'))
}

fn lowercase_only(kind: &str) -> bool {
    matches!(kind, "PresentUnless" | "MissingUnless")
}

pub(super) async fn validate_ready(
    rule: &Rule,
    field: &Field<'_>,
    kind: &str,
) -> Result<Vec<String>, laravel::Error> {
    if (!replacements(kind).is_empty() || lowercase_only(kind))
        && let Some(template) = literal::rule_message(rule)
    {
        let bridge = Bridge::new(kind, &template, None);
        if !bridge.markers.is_empty() {
            let mut messages =
                dependent::single_message(&rule.clone().message(&bridge.template), field).await?;
            for message in &mut messages {
                bridge.restore(message);
            }
            return Ok(messages);
        }
    }
    dependent::single_message(rule, field).await
}

enum Case {
    Lower,
    Upper,
    Initial,
}

struct Marker<'a> {
    start: String,
    end: String,
    case: Case,
    list: bool,
    value: Option<&'a str>,
}

// Ask the native renderer for the lowercase substitution, and transform
// just that span. In particular, never reinterpret text from field data as
// a placeholder or apply case conversion to neighboring template text.
pub(super) struct Bridge<'a> {
    pub(super) template: String,
    markers: Vec<Marker<'a>>,
}

impl<'a> Bridge<'a> {
    pub(super) fn new(kind: &str, template: &str, value_override: Option<&'a str>) -> Self {
        let mut bridge = Self {
            template: template.to_owned(),
            markers: Vec::new(),
        };
        let names = if lowercase_only(kind) {
            &["other", "value"]
        } else {
            replacements(kind)
        };
        for name in names {
            let value = (*name == "value").then_some(value_override).flatten();
            for (case, token) in [
                (Case::Lower, (*name).to_owned()),
                (Case::Upper, name.to_uppercase()),
                (Case::Initial, ucfirst(name)),
            ] {
                if lowercase_only(kind) && !matches!(case, Case::Lower) {
                    continue;
                }
                let token = format!(":{token}");
                if !bridge.template.contains(&token) {
                    continue;
                }
                let nonce = Alphanumeric.sample_string(&mut rand::rng(), 16);
                let mut start = format!("\0{nonce}[");
                while template.contains(&start) {
                    start.push('[');
                }
                let end = format!("]{nonce}\0");
                let native = if value.is_some() {
                    String::new()
                } else {
                    format!(":{name}")
                };
                bridge.template = bridge.template.replace(&token, &format!("{start}{native}{end}"));
                bridge.markers.push(Marker {
                    start,
                    end,
                    case,
                    list: *name == "values" && !matches!(kind, "RequiredUnless" | "ProhibitedUnless")
                        || kind == "Prohibits",
                    value,
                });
            }
        }
        bridge
    }

    pub(super) fn restore(&self, message: &mut String) {
        for marker in &self.markers {
            let mut offset = 0;
            while let Some(index) = message[offset..].find(&marker.start) {
                let start = offset + index;
                let body = start + marker.start.len();
                let Some(end) = message[body..].find(&marker.end).map(|index| body + index) else {
                    break;
                };
                let value = marker.value.unwrap_or(&message[body..end]);
                let value = match marker.case {
                    Case::Lower => value.to_owned(),
                    Case::Upper => value.to_uppercase(),
                    Case::Initial if marker.list => {
                        value.split(" / ").map(ucfirst).collect::<Vec<_>>().join(" / ")
                    }
                    Case::Initial => ucfirst(value),
                };
                message.replace_range(start..end + marker.end.len(), &value);
                offset = start + value.len();
            }
        }
    }
}
