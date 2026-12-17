use std::{
    cell::{OnceCell, RefCell},
    fmt::Write,
    sync::{Arc, OnceLock},
};

use laravel::validation::{Field, Rule, RuleError, ValidationError, ValidationRule};
use serde_json::Value;

use super::{
    DeferredRuleKind, FrameworkRules, ParsedData, PathRule, Presentation, Props, SharedValidationBudget,
    display_label, display_value, literal, message_case, parameter, reserve_presentation,
};

pub(super) struct Context {
    data: ParsedData<'static>,
    attributes: indexmap::IndexMap<String, String>,
    wildcard_labels: Vec<usize>,
    binary_prefix: OnceLock<String>,
}

impl Context {
    pub(super) fn shared(
        data: &ParsedData<'_>,
        attributes: &indexmap::IndexMap<String, String>,
        budget: &mut super::ValidationBudget,
    ) -> crate::Result<Arc<Self>> {
        let bytes = attributes
            .iter()
            .fold(super::input_bytes(&data.input), |bytes, (path, label)| {
                bytes.saturating_add(path.len()).saturating_add(label.len())
            });
        budget.materialize(bytes, || {
            Arc::new(Self {
                data: data.snapshot(),
                attributes: attributes.clone(),
                wildcard_labels: Presentation::wildcard_indices(attributes),
                binary_prefix: OnceLock::new(),
            })
        })
    }

    fn binary_prefix(&self, budget: Option<&SharedValidationBudget>) -> crate::Result<&str> {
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

        if self.binary_prefix.get().is_none() {
            let mut prefix = format!("\0{}", self.data.value_marker(0));
            while contains(&self.data.input, &prefix) {
                reserve_presentation(budget, 1)?;
                prefix.push('_');
            }
            let _ = self.binary_prefix.set(prefix);
        }
        Ok(self.binary_prefix.get().map_or("", String::as_str))
    }
}

pub(super) struct Pending {
    pub(super) context: Arc<Context>,
    pub(super) path: Arc<[String]>,
    pub(super) captures: Arc<[String]>,
    pub(super) name: String,
    pub(super) message: Option<String>,
    pub(super) tagged: bool,
    pub(super) kind: DeferredRuleKind,
    pub(super) build: PathRule,
}

pub(super) struct Resolved {
    rule: Rule,
    invalid_format: Option<&'static str>,
    parameters: Vec<String>,
    binary: Vec<(String, String)>,
}

impl Pending {
    pub(super) fn static_rule(self) -> Rule {
        let rule = (self.build)(&|path| self.context.data.rule_path(path).into_owned());
        let rule = super::laravel_array_message(rule);
        if let Some(message) = self.message {
            rule.message(message)
        } else {
            rule
        }
    }

    pub(super) fn resolve(
        &self,
        budget: Option<&SharedValidationBudget>,
    ) -> Result<Resolved, laravel::Error> {
        let Self {
            context,
            captures,
            build,
            ..
        } = self;
        let data = &context.data;
        let invalid_format = OnceCell::new();
        let parameters = RefCell::new(Vec::new());
        let binary = RefCell::new(Vec::new());
        let limit = OnceCell::new();
        let build_rule = || {
            crate::runtime::user_callback(|| {
                build(&|parameter| {
                    if limit.get().is_some() {
                        return String::new();
                    }
                    let result = (|| {
                        reserve_presentation(budget, parameter.len().saturating_add(size_of::<String>()))?;
                        if let Some(budget) = budget {
                            data.bounded_rule_path(
                                parameter,
                                &mut *budget.lock().map_err(|_| laravel::abort(500))?,
                            )
                            .map(std::borrow::Cow::into_owned)
                        } else {
                            Ok(data.rule_path(parameter).into_owned())
                        }
                    })();
                    let parameter = match result {
                        Ok(parameter) => parameter,
                        Err(error) => {
                            let _ = limit.set(error);
                            return String::new();
                        }
                    };
                    let bytes = match parameter::expand(parameter, captures, |bytes| {
                        reserve_presentation(budget, bytes).map_err(|error| {
                            let _ = limit.set(error);
                            "parameter expansion budget exceeded"
                        })
                    }) {
                        Ok(bytes) => bytes,
                        Err(reason) => {
                            invalid_format.get_or_init(|| reason);
                            return String::new();
                        }
                    };
                    let concrete = match String::from_utf8(bytes) {
                        Ok(concrete) => concrete,
                        Err(error) => {
                            // A truncated PHP byte string cannot equal any submitted
                            // UTF-8 string or resolve to a submitted key. Bridge it to
                            // the framework using a collision-free, lossless encoding.
                            // Keep replacement characters out of the comparison.
                            let prefix = match context.binary_prefix(budget) {
                                Ok(prefix) => prefix,
                                Err(error) => {
                                    let _ = limit.set(error);
                                    return String::new();
                                }
                            };
                            if let Err(error_limit) = reserve_presentation(
                                budget,
                                error
                                    .as_bytes()
                                    .len()
                                    .saturating_mul(8)
                                    .saturating_add(prefix.len().saturating_mul(2))
                                    .saturating_add(2),
                            ) {
                                let _ = limit.set(error_limit);
                                return String::new();
                            }
                            let mut encoded = prefix.to_owned();
                            let mut display = String::new();
                            for byte in error.into_bytes() {
                                let _ = write!(encoded, "{byte:02x}");
                                let _ = write!(display, "\\x{byte:02x}");
                            }
                            encoded.push('\0');
                            binary.borrow_mut().push((encoded.clone(), display));
                            encoded
                        }
                    };
                    if let Err(error) = reserve_presentation(budget, concrete.len()) {
                        let _ = limit.set(error);
                        return String::new();
                    }
                    parameters.borrow_mut().push(concrete.clone());
                    concrete
                })
            })
        };
        let rule = if let Some(budget) = budget {
            let rule = super::ACTIVE_VALIDATION.sync_scope(Arc::clone(budget), build_rule);
            budget.lock().map_err(|_| laravel::abort(500))?.check()?;
            rule
        } else {
            build_rule()
        };
        if let Some(error) = limit.into_inner() {
            return Err(error);
        }
        Ok(Resolved {
            rule: rule?,
            invalid_format: invalid_format.into_inner(),
            parameters: parameters.into_inner(),
            binary: binary.into_inner(),
        })
    }

    pub(super) async fn validate(
        &self,
        field: &Field<'_>,
        nullable: bool,
        budget: Option<&SharedValidationBudget>,
        label_bytes: usize,
        native_labels: &std::collections::HashMap<String, usize>,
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
        } = &self.resolve(budget)?;
        if let Some(reason) = invalid_format {
            // PHP throws here. Reject the field without exposing the format
            // string or turning a submitted update into a server error.
            tracing::debug!(rule = %name, reason, "invalid dependent validation parameter format");
            return Ok(Outcome {
                messages: vec![if *tagged {
                    super::materialize(budget, name.len(), || name.clone())?
                } else {
                    super::materialize(budget, label_bytes.saturating_mul(2), || {
                        format!("The {} field has an invalid validation parameter.", field.label())
                    })?
                }],
                stop: Stop::Malformed,
            });
        }

        if skips(rule, field, nullable)? {
            return Ok(Outcome::default());
        }

        let display = parameters
            .first()
            .map(|other| {
                super::materialize(budget, other.len(), || data.restore_dots(other))
                    .map(|restored| (restored != *other).then_some(restored))
            })
            .transpose()?
            .flatten();
        let description = if let Some(budget) = budget {
            literal::describe(rule, &mut *budget.lock().map_err(|_| laravel::abort(500))?)?
        } else {
            literal::describe(rule, &mut super::ValidationBudget::unlimited())?
        };
        let kind = description.kind.as_str();
        let mut template = message.as_deref().or(description.template.as_deref());
        let value_override = display.and_then(|display| {
            let default = message_case::conditional_template(kind)?;
            template.get_or_insert(default);
            Some(display_value(&data.input, &display))
        });
        let bridge = template
            .map(|template| message_case::Bridge::new(kind, template, value_override.as_deref(), budget))
            .transpose()?;
        let native_rule = super::materialize(
            budget,
            description
                .clone_bytes
                .saturating_add(bridge.as_ref().map_or(0, |bridge| bridge.template.len())),
            || {
                if let Some(bridge) = &bridge {
                    rule.clone().message(&bridge.template)
                } else if kind == "AllowedKeys" && template.is_none() {
                    rule.clone().message("The :attribute field must be an array.")
                } else {
                    rule.clone()
                }
            },
        )?;
        let rejection = if kind == "Custom" {
            bridge
                .as_ref()
                .map(|bridge| bridge.template.as_str())
                .map(|text| super::materialize(budget, text.len(), || Arc::<str>::from(text)))
                .transpose()?
        } else {
            None
        };
        let native_rule = data.public_rule(path, native_rule, budget, rejection, Some(label_bytes))?;

        // Recreate the native schema only for compound messages or for
        // replacements that need a dependency label resolved at rule time.
        // Project just the field and references, never the whole form per row.
        let mut labels = Vec::new();
        let attributes = Presentation {
            entries: &context.attributes,
            wildcards: (&context.wildcard_labels[..]).into(),
        };
        let mut rendered_labels = super::materialize(budget, 0, std::collections::HashMap::new)?;
        for parameter in &description.dependencies {
            let parameter_bytes = parameter.len();
            let public = super::materialize(budget, parameter_bytes, || data.public(parameter))?;
            let label = if let Some(label) = binary
                .iter()
                .find(|(encoded, _)| encoded == parameter)
                .map(|(_, label)| label.as_str())
                .or_else(|| attributes.label(&public))
            {
                Some(super::materialize(budget, label.len(), || label.to_owned())?)
            } else if data.has_placeholders(parameter) {
                Some(super::materialize(
                    budget,
                    public.len().saturating_mul(6),
                    || display_label(&public),
                )?)
            } else {
                None
            };
            let native_bytes = native_labels
                .get(parameter)
                .copied()
                .unwrap_or_else(|| parameter_bytes.saturating_add(field.name.len()).saturating_mul(3));
            let size = label
                .as_ref()
                .map_or(native_bytes, |label| label.len().max(native_bytes));
            if let Some(label) = label {
                let native = super::materialize(budget, native_bytes, || field.other_label(parameter))?;
                if native != label {
                    labels.push((parameter.as_str(), label));
                }
            }
            rendered_labels.insert(
                super::materialize(budget, parameter_bytes, || parameter.to_owned())?,
                size,
            );
        }
        let effective = bridge
            .as_ref()
            .map(|bridge| bridge.template.as_str())
            .or(template);
        message_case::reserve_native(
            budget,
            &description,
            effective,
            field,
            label_bytes,
            &rendered_labels,
        )?;
        if let Some(template) = effective.filter(|_| !labels.is_empty()) {
            message_case::reserve_native(
                budget,
                &description,
                Some(template),
                field,
                label_bytes,
                &rendered_labels,
            )?;
        }
        let label_for = |path: &str| {
            let bytes = rendered_labels
                .get(path)
                .or_else(|| native_labels.get(path))
                .copied()
                .unwrap_or_else(|| path.len().saturating_add(field.name.len()).saturating_mul(3));
            super::materialize(budget, bytes, || {
                labels
                    .iter()
                    .find(|(parameter, _)| *parameter == path)
                    .map_or_else(|| field.other_label(path), |(_, label)| label.clone())
            })
        };
        let stop = Stop::from_rule(&native_rule, kind);
        let mut messages = if kind == "StrongPassword" {
            native_messages(native_rule, field, &data.input, path, parameters, &labels, budget).await?
        } else {
            let messages = single_message(&native_rule, field).await?;
            if !messages.is_empty() && !labels.is_empty() {
                // The projected schema doesn't inherit the original labels.
                let projected_labels: Vec<_> = parameters
                    .iter()
                    .map(|path| label_for(path).map(|label| (path.as_str(), label)))
                    .collect::<Result<_, _>>()?;
                let rendered = native_messages(
                    native_rule,
                    field,
                    &data.input,
                    path,
                    parameters,
                    &projected_labels,
                    budget,
                )
                .await?;
                if !rendered.is_empty() { rendered } else { messages }
            } else {
                messages
            }
        };
        for failure in &mut messages {
            if value_override.is_some() {
                *failure =
                    super::materialize(budget, failure.len().saturating_mul(2), || data.public(failure))?;
            }
            for (encoded, display) in binary {
                reserve_presentation(
                    budget,
                    failure
                        .len()
                        .saturating_add(failure.matches(encoded).count().saturating_mul(display.len())),
                )?;
                *failure = failure.replace(encoded, display);
            }
            if let Some(bridge) = &bridge {
                bridge.restore(failure, &description.dependencies, label_for, budget)?;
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
        if kind != "Custom" && rule.implicit() {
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

pub(super) fn skips(rule: &Rule, field: &Field<'_>, nullable: bool) -> crate::Result<bool> {
    Ok(!crate::runtime::user_callback(|| rule.implicit())?
        && match field.value {
            None => true,
            Some(value) if value.is_null() => nullable,
            Some(value) => value.as_str().is_some_and(|value| {
                value
                    .trim_matches([' ', '\t', '\n', '\r', '\0', '\u{b}'])
                    .is_empty()
            }),
        })
}

pub(super) async fn single_message(rule: &Rule, field: &Field<'_>) -> Result<Vec<String>, laravel::Error> {
    match crate::runtime::user_callback_async(async { rule.validate(field).await }).await? {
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
    budget: Option<&SharedValidationBudget>,
) -> Result<Vec<String>, laravel::Error> {
    let mut schema = FrameworkRules::new();
    if let Some(root) = path.first().filter(|_| path.len() > 1) {
        schema = schema.field(root, std::iter::empty::<Rule>());
    }
    schema = schema.field(field.name, [rule]).label(field.name, field.label());
    for (parameter, label) in labels {
        schema = schema.label(*parameter, label);
    }
    let fields = super::materialize(
        budget,
        parameters
            .iter()
            .fold(super::path_bytes(path), |bytes, parameter| {
                bytes.saturating_add(parameter.len())
            }),
        || {
            std::iter::once(Arc::from(path))
                .chain(
                    parameters
                        .iter()
                        .map(|parameter| parameter.split('.').map(str::to_owned).collect()),
                )
                .map(|path| (path, false))
                .collect()
        },
    )?;
    let input = super::validated_input_bounded(input, &fields, budget)?;
    reserve_presentation(budget, super::input_bytes(&input).saturating_mul(2))?;
    match crate::runtime::user_callback_async(async { schema.validate(&input).await }).await? {
        Err(ValidationError::Invalid(invalid)) => {
            Ok(invalid.errors().get(field.name).cloned().unwrap_or_default())
        }
        Err(ValidationError::Failed(error)) => Err(error),
        Ok(()) => Ok(Vec::new()),
    }
}
