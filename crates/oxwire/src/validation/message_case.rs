use laravel::validation::{Field, Rule};
use rand::distr::{Alphanumeric, SampleString};

use super::{SharedPathBudget, dependent, literal, reserve_presentation};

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
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut initial = titlecase(first);
    initial.push_str(chars.as_str());
    initial
}

// Illuminate Str::ucfirst calls mb_ucfirst($string, 'UTF-8'). Only the first
// scalar changes. These are PHP 8.4's full titlecase exceptions to uppercase
// (including the newer Rust uppercase mappings that mbstring doesn't have).
fn titlecase(first: char) -> String {
    match first {
        'ß' => "Ss",
        'Ǆ'..='ǆ' => "ǅ",
        'Ǉ'..='ǉ' => "ǈ",
        'Ǌ'..='ǌ' => "ǋ",
        'Ǳ'..='ǳ' => "ǲ",
        'և' => "Եւ",
        '\u{1f80}'..='\u{1faf}' => {
            // The titlecase of each lower/upper pair is the precomposed form
            // with prosgegrammeni (rather than uppercase plus a separate iota).
            return char::from_u32(u32::from(first) | 8).unwrap_or(first).to_string();
        }
        '\u{1fb2}' => "Ὰͅ",
        '\u{1fb3}' | '\u{1fbc}' => "ᾼ",
        '\u{1fb4}' => "Άͅ",
        '\u{1fb7}' => "ᾼ͂",
        '\u{1fc2}' => "Ὴͅ",
        '\u{1fc3}' | '\u{1fcc}' => "ῌ",
        '\u{1fc4}' => "Ήͅ",
        '\u{1fc7}' => "ῌ͂",
        '\u{1ff2}' => "Ὼͅ",
        '\u{1ff3}' | '\u{1ffc}' => "ῼ",
        '\u{1ff4}' => "Ώͅ",
        '\u{1ff7}' => "ῼ͂",
        'ﬀ' => "Ff",
        'ﬁ' => "Fi",
        'ﬂ' => "Fl",
        'ﬃ' => "Ffi",
        'ﬄ' => "Ffl",
        'ﬅ' | 'ﬆ' => "St",
        'ﬓ' => "Մն",
        'ﬔ' => "Մե",
        'ﬕ' => "Մի",
        'ﬖ' => "Վն",
        'ﬗ' => "Մխ",
        // Georgian Mkhedruli has uppercase forms but no titlecase distinction.
        '\u{10d0}'..='\u{10ff}'
        | '\u{277}'
        | '\u{27c}'
        | '\u{a7cf}'
        | '\u{a7d3}'
        | '\u{a7d5}'
        | '\u{ab4b}'..='\u{ab4c}'
        | '\u{16ebb}'..='\u{16ed3}'
        | '\u{1df41}'
        | '\u{1df49}'
        | '\u{1df4b}'
        | '\u{1df4e}'
        | '\u{1df52}'
        | '\u{1df69}'
        | '\u{1df6b}'
        | '\u{1df6d}'
        | '\u{1df6f}'
        | '\u{1df73}'
        | '\u{1df75}'
        | '\u{1df77}'
        | '\u{1df79}'
        | '\u{1df7b}'
        | '\u{1df7d}'
        | '\u{1df7f}'
        | '\u{1df95}' => return first.to_string(),
        _ => return first.to_uppercase().collect(),
    }
    .to_owned()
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
    budget: Option<&SharedPathBudget>,
) -> Result<Vec<String>, laravel::Error> {
    if (!replacements(kind).is_empty() || lowercase_only(kind))
        && let Some(template) = literal::rule_message(rule)
    {
        let bridge = Bridge::new(kind, &template, None, budget)?;
        if !bridge.markers.is_empty() {
            let mut messages =
                dependent::single_message(&rule.clone().message(&bridge.template), field).await?;
            for message in &mut messages {
                bridge.restore(message, rule, |path| field.other_label(path), budget)?;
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
    pub(super) fn new(
        kind: &str,
        template: &str,
        value_override: Option<&'a str>,
        budget: Option<&SharedPathBudget>,
    ) -> Result<Self, laravel::Error> {
        reserve_presentation(budget, template.len())?;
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
                let count = bridge.template.matches(&token).count();
                reserve_presentation(
                    budget,
                    count.saturating_mul(start.len().saturating_add(native.len()).saturating_add(end.len())),
                )?;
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
        Ok(bridge)
    }

    pub(super) fn restore(
        &self,
        message: &mut String,
        rule: &Rule,
        label: impl Fn(&str) -> String,
        budget: Option<&SharedPathBudget>,
    ) -> Result<(), laravel::Error> {
        let initial_list = std::cell::OnceCell::new();
        for marker in &self.markers {
            let mut offset = 0;
            while let Some(index) = message[offset..].find(&marker.start) {
                let start = offset + index;
                let body = start + marker.start.len();
                let Some(end) = message[body..].find(&marker.end).map(|index| body + index) else {
                    break;
                };
                let value = marker.value.unwrap_or(&message[body..end]);
                let bytes = match marker.case {
                    Case::Lower => value.len(),
                    Case::Upper => value
                        .chars()
                        .flat_map(char::to_uppercase)
                        .map(char::len_utf8)
                        .sum(),
                    Case::Initial => value.len().saturating_mul(2),
                };
                reserve_presentation(budget, bytes)?;
                let value = match marker.case {
                    Case::Lower => value.to_owned(),
                    Case::Upper => value.to_uppercase(),
                    Case::Initial if marker.list => initial_list
                        .get_or_init(|| {
                            literal::attribute_list(rule).map(|paths| {
                                paths
                                    .iter()
                                    .map(|path| ucfirst(&label(path)))
                                    .collect::<Vec<_>>()
                                    .join(" / ")
                            })
                        })
                        .clone()
                        .unwrap_or_else(|| ucfirst(value)),
                    Case::Initial => ucfirst(value),
                };
                message.replace_range(start..end + marker.end.len(), &value);
                offset = start + value.len();
            }
        }
        Ok(())
    }
}
