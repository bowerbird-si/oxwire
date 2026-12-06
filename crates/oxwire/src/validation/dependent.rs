use std::{
    borrow::Cow,
    cell::{OnceCell, RefCell},
    fmt::Write,
    sync::{Arc, Mutex, OnceLock},
};

use laravel::validation::{Field, InputValue, Rule, RuleError, ValidationError, ValidationRule};
use serde_json::Value;

use super::{
    FrameworkRules, ParsedData, PathRule, Props, conditional_template, display_label, display_value, literal,
    lookup_pattern, parameter, validated_input,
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
    pub(super) build: PathRule,
}

impl Pending {
    pub(super) fn static_rule(self) -> Rule {
        let rule = (self.build)(&|path| self.context.data.rule_path(path));
        if let Some(message) = self.message {
            rule.message(message)
        } else {
            rule
        }
    }

    pub(super) fn install(self, nullable: bool) -> [Rule; 2] {
        let failure = Arc::new(Mutex::new(None));
        [
            Rule::custom(Deferred {
                pending: self,
                nullable,
                failure: failure.clone(),
            }),
            // Framework custom rules can be implicit, but never stop the
            // field on failure. Its native type-rule shell does stop, so use
            // it to forward an already rendered built-in implicit failure.
            // Rendering stays outside the shell to retain rule overrides.
            Rule::custom(Stop(failure)).__implied_by_type(),
        ]
    }
}

struct Deferred {
    pending: Pending,
    nullable: bool,
    failure: Arc<Mutex<Option<RuleError>>>,
}

impl ValidationRule for Deferred {
    fn implicit(&self) -> bool {
        // Laravel expands parameters before checking whether a *reached*
        // rule applies to a missing, blank or nullable field.
        true
    }

    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let Pending {
            context,
            path,
            captures,
            name,
            message,
            build,
        } = &self.pending;
        let data = &context.data;
        let captures: Vec<_> = captures.iter().collect();
        let invalid_format = OnceCell::new();
        let parameters = RefCell::new(Vec::new());
        let binary = RefCell::new(Vec::new());
        let mut rule = build(&|parameter| {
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
        if let Some(reason) = invalid_format.into_inner() {
            let path = data.public(field.name);
            return Err(laravel::Error::msg(format!(
                "Invalid dependent parameter format for [{path}.{name}]: {reason}"
            ))
            .into());
        }

        let implicit = rule.implicit();
        if !implicit
            && match field.value {
                None => true,
                Some(InputValue::Null) => self.nullable,
                Some(InputValue::String(value)) => value
                    .trim_matches([' ', '\t', '\n', '\r', '\0', '\u{b}'])
                    .is_empty(),
                _ => false,
            }
        {
            return Ok(());
        }

        let parameters = parameters.into_inner();
        let binary = binary.into_inner();
        let display = parameters.first().and_then(|other| {
            let restored = data.restore_dots(other);
            (restored != *other).then_some(restored)
        });
        let mut value_override = None;
        if let Some(display) = display
            && let Some(default) = conditional_template(&rule)
        {
            let template = message
                .as_deref()
                .map(Cow::Borrowed)
                .or_else(|| literal::rule_message(&rule).map(Cow::Owned))
                .unwrap_or(Cow::Borrowed(default));
            if template.contains(":value") {
                let marker = data.value_marker(0);
                rule = rule.message(template.replace(":value", &marker));
                value_override = Some((marker, display_value(&data.input, &display)));
            } else if let Some(message) = message {
                rule = rule.message(message);
            }
        } else if let Some(message) = message {
            rule = rule.message(message);
        }

        let kind = literal::rule_kind(&rule);
        let native_implicit = implicit && kind != "Custom";
        data.public_rules(path, std::slice::from_mut(&mut rule));
        let mut failure = match rule.validate(field).await {
            Ok(()) => return Ok(()),
            Err(RuleError::Invalid(failure)) => failure,
            Err(error) => return Err(error),
        };

        // The shared framework schema can't install labels discovered during
        // validation. Re-render a failed native rule in a local schema only
        // when a late dependency label differs from the shared one.
        if !matches!(kind.as_str(), "Custom" | "AllowedKeys" | "Database") {
            let mut labels = Vec::new();
            for parameter in &parameters {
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
                    labels.push((parameter, label));
                }
            }
            if !labels.is_empty() {
                let mut schema = FrameworkRules::new();
                if let Some(root) = path.first().filter(|_| path.len() > 1) {
                    schema = schema.field(root, std::iter::empty::<Rule>());
                }
                schema = schema.field(field.name, [rule]).label(field.name, field.label());
                for (parameter, label) in labels {
                    schema = schema.label(parameter, label);
                }
                // Only this field and its references are needed to render
                // the failure. Don't clone the rest of the form per row.
                let fields = std::iter::once(path.clone())
                    .chain(
                        parameters
                            .iter()
                            .map(|parameter| parameter.split('.').map(str::to_owned).collect()),
                    )
                    .map(|path| (path, false))
                    .collect();
                let input = validated_input(&data.input, &fields);
                match schema.validate(&input).await {
                    Err(ValidationError::Invalid(invalid)) => {
                        if let Some(rendered) = invalid
                            .errors()
                            .get(field.name)
                            .and_then(|messages| messages.first())
                        {
                            failure = rendered.clone();
                        }
                    }
                    Err(ValidationError::Failed(error)) => return Err(error.into()),
                    Ok(()) => {}
                }
            }
        }
        if let Some((marker, value)) = value_override {
            failure = data.public(&failure).replace(&marker, &value);
        }
        for (encoded, display) in binary {
            failure = failure.replace(&encoded, &display);
        }

        let failure = RuleError::Invalid(failure);
        if native_implicit {
            *self.failure.lock().unwrap_or_else(|error| error.into_inner()) = Some(failure);
            Ok(())
        } else {
            Err(failure)
        }
    }
}

struct Stop(Arc<Mutex<Option<RuleError>>>);

impl ValidationRule for Stop {
    fn implicit(&self) -> bool {
        true
    }

    async fn validate(&self, _: &Field<'_>) -> Result<(), RuleError> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
            .map_or(Ok(()), Err)
    }
}
