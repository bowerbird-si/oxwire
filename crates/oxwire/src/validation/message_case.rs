use laravel::validation::Field;
use rand::distr::{Alphanumeric, SampleString};

use super::{SharedValidationBudget, dependent, literal, reserve_presentation};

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

pub(super) fn needs_bridge(rule: &super::ReadyRule) -> bool {
    let kind = &rule.description.kind;
    (!replacements(kind).is_empty() || lowercase_only(kind))
        && rule
            .template
            .as_ref()
            .is_some_and(|template| template.contains(':'))
}

fn lowercase_only(kind: &str) -> bool {
    matches!(kind, "PresentUnless" | "MissingUnless")
}

pub(super) fn takes_dependencies(kind: &str) -> bool {
    !replacements(kind).is_empty()
        || lowercase_only(kind)
        || matches!(
            kind,
            "Gt" | "Gte"
                | "Lt"
                | "Lte"
                | "DateEquals"
                | "After"
                | "AfterOrEqual"
                | "Before"
                | "BeforeOrEqual"
        )
}

/// Reserve before entering the pinned native renderer. It constructs the
/// default replacements even when the effective template omits them. Its
/// scanner substitutes once, without reinterpreting replacement contents.
pub(super) fn reserve_native(
    budget: Option<&SharedValidationBudget>,
    description: &literal::RuleDescription,
    template: Option<&str>,
    field: &Field<'_>,
    label_bytes: usize,
    labels: &std::collections::HashMap<String, usize>,
) -> crate::Result<()> {
    if budget.is_none() {
        return Ok(());
    }
    // The dependency lookup can try an unqualified and a qualified spelling.
    let dependency = description.dependencies.iter().fold(0_usize, |bytes, path| {
        let fallback = path.len().saturating_add(field.name.len()).saturating_mul(3);
        bytes
            .saturating_add(labels.get(path).copied().unwrap_or(fallback))
            .saturating_add(3)
    });
    let values = description.dependencies.iter().fold(0_usize, |bytes, path| {
        let value_bytes = field.get(path).map_or(32, |value| {
            if let Some(text) = value.as_str() {
                text.len()
            } else if let Some(file) = value.as_file() {
                file.client_name().len()
            } else {
                // Native scalar spelling for these variants is fixed-size. The
                // actual JSON numeric spelling is accounted for in input copies.
                32
            }
        });
        bytes.saturating_add(value_bytes)
    });
    let args = description.argument_bytes;
    // Native validators can also derive replacements or scratch data from
    // the submitted field (for example array key lists). Reserve its dynamic
    // data at the same boundary, rather than maintaining a per-kind list.
    fn payload(value: &laravel::validation::InputValue) -> usize {
        if let Some(text) = value.as_str() {
            text.len()
        } else if let Some(number) = value.as_number() {
            number.as_str().len()
        } else if let Some(file) = value.as_file() {
            file.client_name().len()
        } else if let Some(object) = value.as_object() {
            object.iter().fold(0_usize, |bytes, (key, value)| {
                bytes
                    .saturating_add(key.len())
                    .saturating_add(2)
                    .saturating_add(payload(value))
            })
        } else if let Some(values) = value.as_array() {
            values.iter().fold(
                values.len().saturating_mul(super::decimal_len(values.len()) + 2),
                |bytes, value| bytes.saturating_add(payload(value)),
            )
        } else {
            0
        }
    }
    let submitted = field.value.map_or(0, payload);
    if let Some(template) = template {
        reserve_presentation(budget, template.len())?;
        for token in super::message_placeholders(template) {
            let bytes = match token {
                "attribute" => label_bytes,
                "Attribute" | "ATTRIBUTE" => label_bytes.saturating_mul(3).saturating_add(8),
                "index" | "Index" | "INDEX" | "position" | "Position" | "POSITION" => 21,
                // Native optional replacements (including date/value/other
                // aliases) come from rule arguments, dependency labels or
                // dependency values. Reserve each occurrence in the effective
                // marked template, even if it is later removed by the bridge.
                _ => dependency
                    .saturating_add(values)
                    .saturating_add(args)
                    .saturating_add(submitted)
                    .saturating_mul(3),
            };
            reserve_presentation(budget, bytes)?;
        }
    }
    // Reserve owned label variants, synthesized argument strings and the
    // renderer's own replacement copies (including a default substitution).
    reserve_presentation(
        budget,
        label_bytes
            .saturating_mul(5)
            .saturating_add(dependency.saturating_mul(5))
            .saturating_add(values.saturating_mul(3))
            .saturating_add(args.saturating_mul(3))
            .saturating_add(submitted.saturating_mul(3)),
    )
}

pub(super) async fn validate_ready(
    ready: &super::ReadyRule,
    field: &Field<'_>,
    budget: Option<&SharedValidationBudget>,
    label_bytes: usize,
    labels: &std::collections::HashMap<String, usize>,
) -> Result<Vec<String>, laravel::Error> {
    let rule = &ready.native;
    let kind = &ready.description.kind;
    if needs_bridge(ready)
        && let Some(template) = &ready.template
    {
        let bridge = Bridge::new(kind, template, None, budget)?;
        if !bridge.markers.is_empty() {
            reserve_native(
                budget,
                &ready.description,
                Some(&bridge.template),
                field,
                label_bytes,
                labels,
            )?;
            let marked = super::materialize(
                budget,
                ready
                    .description
                    .clone_bytes
                    .saturating_add(bridge.template.len()),
                || rule.clone().message(&bridge.template),
            )?;
            let mut messages = dependent::single_message(&marked, field).await?;
            for message in &mut messages {
                bridge.restore(
                    message,
                    &ready.description.dependencies,
                    |path| {
                        let bytes = labels
                            .get(path)
                            .copied()
                            .unwrap_or_else(|| path.len().saturating_add(field.name.len()).saturating_mul(3));
                        super::materialize(budget, bytes, || field.other_label(path))
                    },
                    budget,
                )?;
            }
            return Ok(messages);
        }
    }
    if ready.replaces_regex_message
        && let Some(original) = ready.description.template.as_deref()
    {
        reserve_native(
            budget,
            &ready.description,
            Some(original),
            field,
            label_bytes,
            labels,
        )?;
    }
    reserve_native(
        budget,
        &ready.description,
        ready.template.as_deref(),
        field,
        label_bytes,
        labels,
    )?;
    dependent::single_message(rule, field).await
}

enum Case {
    Lower,
    Upper,
    Initial,
    Literal(String),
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
        budget: Option<&SharedValidationBudget>,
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
                // Laravel for Rust 0.5 renders validation messages through
                // `lang::replace`, which expands `:Key` and `:KEY` for every
                // parameter. Shield uppercase/titlecase tokens on rules whose
                // PHP replacers only substitute lowercase placeholders so the
                // native renderer leaves them literal.
                let preserve_literal = lowercase_only(kind) && !matches!(case, Case::Lower);
                let token = format!(":{token}");
                if !bridge.template.contains(&token) {
                    continue;
                }
                let nonce = Alphanumeric.sample_string(&mut rand::rng(), 16);
                let mut start = format!("\0{nonce}[");
                while template.contains(&start) {
                    reserve_presentation(budget, 1)?;
                    start.push('[');
                }
                let end = format!("]{nonce}\0");
                let native = if value.is_some() || preserve_literal {
                    String::new()
                } else {
                    format!(":{name}")
                };
                let count = bridge.template.matches(&token).count();
                reserve_presentation(
                    budget,
                    bridge.template.len().saturating_add(
                        count.saturating_add(1).saturating_mul(
                            start.len().saturating_add(native.len()).saturating_add(end.len()),
                        ),
                    ),
                )?;
                bridge.template = bridge.template.replace(&token, &format!("{start}{native}{end}"));
                bridge.markers.push(Marker {
                    start,
                    end,
                    case: if preserve_literal {
                        Case::Literal(token)
                    } else {
                        case
                    },
                    list: *name == "values" && !matches!(kind, "RequiredUnless" | "ProhibitedUnless")
                        || kind == "Prohibits",
                    value: if preserve_literal { None } else { value },
                });
            }
        }
        Ok(bridge)
    }

    pub(super) fn restore(
        &self,
        message: &mut String,
        paths: &[String],
        label: impl Fn(&str) -> crate::Result<String>,
        budget: Option<&SharedValidationBudget>,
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
                let value = match &marker.case {
                    Case::Literal(literal) => literal.as_str(),
                    _ => marker.value.unwrap_or(&message[body..end]),
                };
                let bytes = match &marker.case {
                    Case::Lower | Case::Literal(_) => value.len(),
                    Case::Upper => value
                        .chars()
                        .flat_map(char::to_uppercase)
                        .map(char::len_utf8)
                        .sum(),
                    Case::Initial => value.len().saturating_mul(2),
                };
                reserve_presentation(budget, bytes)?;
                let value = match &marker.case {
                    Case::Lower | Case::Literal(_) => std::borrow::Cow::Borrowed(value),
                    Case::Upper => std::borrow::Cow::Owned(value.to_uppercase()),
                    Case::Initial if marker.list && !paths.is_empty() => {
                        if initial_list.get().is_none() {
                            let mut list = String::new();
                            for path in paths {
                                let label = label(path)?;
                                reserve_presentation(
                                    budget,
                                    label.len().saturating_mul(2).saturating_add(3),
                                )?;
                                if !list.is_empty() {
                                    list.push_str(" / ");
                                }
                                list.push_str(&ucfirst(&label));
                            }
                            let _ = initial_list.set(list);
                        }
                        std::borrow::Cow::Borrowed(initial_list.get().map_or("", String::as_str))
                    }
                    Case::Initial => std::borrow::Cow::Owned(ucfirst(value)),
                };
                // The native message may need to grow again after case conversion.
                reserve_presentation(budget, value.len())?;
                // This copy detaches a lowercase replacement from the message
                // being edited. Its full size was reserved above.
                let value = value.into_owned();
                message.replace_range(start..end + marker.end.len(), &value);
                offset = start + value.len();
            }
        }
        Ok(())
    }
}
