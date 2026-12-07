use std::{
    cell::{OnceCell, RefCell},
    fmt::Write,
    sync::{Arc, OnceLock},
};

use laravel::validation::{Field, InputValue, Rule, RuleError, ValidationError, ValidationRule};
use serde_json::Value;

use super::{
    DeferredRuleKind, FrameworkRules, ParsedData, PathRule, Props, display_label, display_value, literal,
    lookup_pattern, message_case, parameter, validated_input,
};

pub(super) struct Context {
    data: ParsedData<'static>,
    attributes: indexmap::IndexMap<String, String>,
    binary_prefix: OnceLock<String>,
}

impl Context {
    pub(super) fn shared(
        data: &ParsedData<'_>,
        attributes: &indexmap::IndexMap<String, String>,
    ) -> Arc<Self> {
        Arc::new(Self {
            data: data.snapshot(),
            attributes: attributes.clone(),
            binary_prefix: OnceLock::new(),
        })
    }

    fn binary_prefix(&self) -> &str {
        fn contains(object: &Props, needle: &str) -> bool {
            object
                .iter()
                .any(|(key, value)| key.contains(needle) || value_contains(value, needle))
        }

        fn value_contains(value: &Value, needle: &str) -> bool {
            match value {
                Value::String(value) => value.contains(needle),
                Value::Object(object) => contains(object, needle),
                Value::Array(values) => values.iter().any(|value| value_contains(value, needle)),
                _ => false,
            }
        }

        self.binary_prefix.get_or_init(|| {
            let mut prefix = format!("\0{}", self.data.value_marker(0));
            while contains(&self.data.input, &prefix) {
                prefix.push('_');
            }
            prefix
        })
    }
}

pub(super) struct Pending {
    pub(super) context: Arc<Context>,
    pub(super) path: Vec<String>,
    pub(super) captures: Arc<[String]>,
    pub(super) name: String,
    pub(super) message: Option<String>,
    pub(super) tagged: bool,
    pub(super) kind: DeferredRuleKind,
    pub(super) build: PathRule,
}

struct Resolved {
    rule: Rule,
    invalid_format: Option<&'static str>,
    parameters: Vec<String>,
    binary: Vec<(String, String)>,
}

impl Pending {
    pub(super) fn static_rule(self) -> Rule {
        let rule = (self.build)(&|path| self.context.data.rule_path(path));
        let rule = super::laravel_array_message(rule);
        if let Some(message) = self.message {
            rule.message(message)
        } else {
            rule
        }
    }

    fn resolve(&self) -> Resolved {
        let Self {
            context,
            captures,
            build,
            ..
        } = self;
        let data = &context.data;
        let captures: Vec<_> = captures.iter().collect();
        let invalid_format = OnceCell::new();
        let parameters = RefCell::new(Vec::new());
        let binary = RefCell::new(Vec::new());
        let rule = build(&|parameter| {
            let bytes = match parameter::expand(data.rule_path(parameter), &captures) {
                Ok(bytes) => bytes,
                Err(reason) => {
                    invalid_format.get_or_init(|| reason);
                    return String::new();
                }
            };
            let concrete = String::from_utf8(bytes).unwrap_or_else(|error| {
                // A truncated PHP byte string cannot equal any submitted
                // UTF-8 string or resolve to a submitted key. Bridge it to
                // the framework using a collision-free, lossless encoding.
                // Keep replacement characters out of the comparison.
                let mut encoded = context.binary_prefix().to_owned();
                let mut display = String::new();
                for byte in error.into_bytes() {
                    let _ = write!(encoded, "{byte:02x}");
                    let _ = write!(display, "\\x{byte:02x}");
                }
                encoded.push('\0');
                binary.borrow_mut().push((encoded.clone(), display));
                encoded
            });
            parameters.borrow_mut().push(concrete.clone());
            concrete
        });
        Resolved {
            rule,
            invalid_format: invalid_format.into_inner(),
            parameters: parameters.into_inner(),
            binary: binary.into_inner(),
        }
    }

    pub(super) async fn validate(
        &self,
        field: &Field<'_>,
        nullable: bool,
    ) -> Result<Outcome, laravel::Error> {
        let Self {
            context,
            path,
            name,
            message,
            tagged,
            ..
        } = self;
        let data = &context.data;
        let Resolved {
            rule,
            invalid_format,
            parameters,
            binary,
        } = &self.resolve();
        if let Some(reason) = invalid_format {
            // PHP throws here. Reject the field without exposing the format
            // string or turning a submitted update into a server error.
            tracing::debug!(rule = %name, reason, "invalid dependent validation parameter format");
            return Ok(Outcome {
                messages: vec![if *tagged {
                    name.clone()
                } else {
                    format!("The {} field has an invalid validation parameter.", field.label())
                }],
                stop: Stop::Malformed,
            });
        }

        if skips(rule, field, nullable) {
            return Ok(Outcome::default());
        }

        let display = parameters.first().and_then(|other| {
            let restored = data.restore_dots(other);
            (restored != *other).then_some(restored)
        });
        let mut template = message.as_ref().cloned().or_else(|| literal::rule_message(rule));
        let kind = literal::rule_kind(rule);
        let value_override = display.and_then(|display| {
            let default = message_case::conditional_template(&kind)?;
            template.get_or_insert_with(|| default.to_owned());
            Some(display_value(&data.input, &display))
        });
        let bridge = template
            .as_deref()
            .map(|template| message_case::Bridge::new(&kind, template, value_override.as_deref()));
        let mut native_rule = if let Some(bridge) = &bridge {
            rule.clone().message(&bridge.template)
        } else {
            super::laravel_array_message(rule.clone())
        };
        data.public_rules(path, std::slice::from_mut(&mut native_rule));

        // Recreate the native schema only for compound messages or for
        // replacements that need a dependency label resolved at rule time.
        // Project just the field and references, never the whole form per row.
        let mut labels = Vec::new();
        if !matches!(kind.as_str(), "Custom" | "AllowedKeys" | "Database") {
            for parameter in parameters {
                let public = data.public(parameter);
                let label = binary
                    .iter()
                    .find(|(encoded, _)| encoded == parameter)
                    .map(|(_, label)| label.clone())
                    .or_else(|| lookup_pattern(&context.attributes, &public).map(str::to_owned))
                    .or_else(|| data.has_placeholders(parameter).then(|| display_label(&public)));
                if let Some(label) = label
                    && field.other_label(parameter) != label
                {
                    labels.push((parameter.as_str(), label));
                }
            }
        }
        let label_for = |path: &str| {
            labels
                .iter()
                .find(|(parameter, _)| *parameter == path)
                .map_or_else(|| field.other_label(path), |(_, label)| label.clone())
        };
        let stop = Stop::from_rule(&native_rule, &kind);
        let mut messages = if kind == "StrongPassword" {
            native_messages(native_rule, field, &data.input, path, parameters, &labels).await?
        } else {
            let messages = single_message(&native_rule, field).await?;
            if !messages.is_empty() && !labels.is_empty() {
                // The projected schema doesn't inherit the original labels.
                let projected_labels: Vec<_> = parameters
                    .iter()
                    .map(|path| (path.as_str(), label_for(path)))
                    .collect();
                let rendered = native_messages(
                    native_rule,
                    field,
                    &data.input,
                    path,
                    parameters,
                    &projected_labels,
                )
                .await?;
                if !rendered.is_empty() { rendered } else { messages }
            } else {
                messages
            }
        };
        for failure in &mut messages {
            if value_override.is_some() {
                *failure = data.public(failure);
            }
            for (encoded, display) in binary {
                *failure = failure.replace(encoded, display);
            }
            if let Some(bridge) = &bridge {
                bridge.restore(failure, rule, label_for);
            }
        }
        Ok(Outcome { messages, stop })
    }
}

#[derive(Default, PartialEq, Eq)]
pub(super) enum Stop {
    #[default]
    No,
    Implicit,
    Malformed,
}

impl Stop {
    pub(super) fn from_rule(rule: &Rule, kind: &str) -> Self {
        if rule.implicit() && kind != "Custom" {
            Self::Implicit
        } else {
            Self::No
        }
    }
}

#[derive(Default)]
pub(super) struct Outcome {
    pub(super) messages: Vec<String>,
    pub(super) stop: Stop,
}

pub(super) fn skips(rule: &Rule, field: &Field<'_>, nullable: bool) -> bool {
    !rule.implicit()
        && match field.value {
            None => true,
            Some(InputValue::Null) => nullable,
            Some(InputValue::String(value)) => value
                .trim_matches([' ', '\t', '\n', '\r', '\0', '\u{b}'])
                .is_empty(),
            _ => false,
        }
}

pub(super) async fn single_message(rule: &Rule, field: &Field<'_>) -> Result<Vec<String>, laravel::Error> {
    match rule.validate(field).await {
        Ok(()) => Ok(Vec::new()),
        Err(RuleError::Invalid(message)) => Ok(vec![message]),
        Err(RuleError::Failed(error)) => Err(error),
    }
}

pub(super) async fn native_messages(
    rule: Rule,
    field: &Field<'_>,
    input: &Props,
    path: &[String],
    parameters: &[String],
    labels: &[(&str, String)],
) -> Result<Vec<String>, laravel::Error> {
    let mut schema = FrameworkRules::new();
    if let Some(root) = path.first().filter(|_| path.len() > 1) {
        schema = schema.field(root, std::iter::empty::<Rule>());
    }
    schema = schema.field(field.name, [rule]).label(field.name, field.label());
    for (parameter, label) in labels {
        schema = schema.label(*parameter, label);
    }
    let fields = std::iter::once(path.to_vec())
        .chain(
            parameters
                .iter()
                .map(|parameter| parameter.split('.').map(str::to_owned).collect()),
        )
        .map(|path| (path, false))
        .collect();
    let input = validated_input(input, &fields);
    match schema.validate(&input).await {
        Err(ValidationError::Invalid(invalid)) => {
            Ok(invalid.errors().get(field.name).cloned().unwrap_or_default())
        }
        Err(ValidationError::Failed(error)) => Err(error),
        Ok(()) => Ok(Vec::new()),
    }
}
