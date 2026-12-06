use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use laravel::validation::{Field, InputObject, InputValue, Rule, RuleError, ValidationRule};
use rand::distr::{Alphanumeric, SampleString};

use super::{Props, Value};

/// Illuminate Validator::parseData and replacePlaceholders. Encode actual keys
/// before expanding wildcards, so a literal key occupies exactly one segment.
pub(super) struct ParsedData<'a> {
    pub(super) input: Cow<'a, Props>,
    dot: String,
    star: String,
    original: Option<Arc<InputObject>>,
}

impl<'a> ParsedData<'a> {
    pub(super) fn new(input: &'a Props) -> Self {
        fn any_key(object: &Props, test: &impl Fn(&str) -> bool) -> bool {
            fn visit(value: &Value, test: &impl Fn(&str) -> bool) -> bool {
                match value {
                    Value::Object(object) => any_key(object, test),
                    Value::Array(values) => values.iter().any(|value| visit(value, test)),
                    _ => false,
                }
            }

            object.iter().any(|(key, value)| test(key) || visit(value, test))
        }

        let (dot, star) = loop {
            let hash = Alphanumeric.sample_string(&mut rand::rng(), 16);
            let dot = format!("__dot__{hash}");
            let star = format!("__asterisk__{hash}");
            if !any_key(input, &|key| key.contains(&dot) || key.contains(&star)) {
                break (dot, star);
            }
        };
        let mut data = Self {
            input: Cow::Borrowed(input),
            dot,
            star,
            original: None,
        };
        if any_key(input, &|key| key.contains(['.', '*'])) {
            data.input = Cow::Owned(map_keys(input.clone(), &|key| {
                key.replace('.', &data.dot).replace('*', &data.star)
            }));
            if let InputValue::Object(original) = InputValue::from(Value::Object(input.clone())) {
                data.original = Some(Arc::new(original));
            }
        }
        data
    }

    /// Illuminate Validator::setRules encodes escaped dots only. Unescaped dots
    /// retain their meaning as path separators.
    pub(super) fn rule_path(&self, path: &str) -> String {
        path.replace("\\.", &self.dot)
    }

    pub(super) fn public(&self, path: &str) -> String {
        path.replace(&self.dot, ".").replace(&self.star, "*")
    }

    pub(super) fn has_placeholders(&self, path: &str) -> bool {
        path.contains(&self.dot) || path.contains(&self.star)
    }

    pub(super) fn restore(&self, input: Props) -> Props {
        if self.original.is_none() {
            input
        } else {
            map_keys(input, &|key| self.public(&key))
        }
    }

    pub(super) fn public_rules(&self, path: &[String], rules: &mut [(String, Rule)]) {
        let Some(input) = &self.original else { return };
        let name: Arc<str> = self.public(&path.join(".")).into();
        let segments: Arc<[String]> = path.iter().map(|segment| self.public(segment)).collect();
        let stopped = Arc::new(AtomicBool::new(false));
        for (kind, rule) in rules {
            // Keep the native driver for bail, compound password failures and
            // database rules, whose evaluation is more than ValidationRule::validate.
            if matches!(kind.as_str(), "bail" | "password" | "exists" | "unique") {
                continue;
            }
            // Native implicit rules stop their field on failure. Custom rules
            // normally do not, so retain that stop when adapting presence rules.
            let presence = [
                "required",
                "present",
                "accepted",
                "declined",
                "missing",
                "prohibited",
                "prohibits",
            ]
            .into_iter()
            .any(|base| kind == base || kind.strip_prefix(base).is_some_and(|tail| tail.starts_with('_')));
            *rule = Rule::custom(PublicRule {
                rule: rule.clone(),
                input: input.clone(),
                name: name.clone(),
                segments: segments.clone(),
                presence,
                stopped: stopped.clone(),
            });
        }
    }
}

pub(super) fn root_property(path: &str) -> String {
    let end = path
        .match_indices('.')
        .find(|(index, _)| !path[..*index].ends_with('\\'))
        .map_or(path.len(), |(index, _)| index);
    path[..end].replace("\\.", ".")
}

fn map_keys(object: Props, key: &impl Fn(String) -> String) -> Props {
    fn visit(value: Value, key: &impl Fn(String) -> String) -> Value {
        match value {
            Value::Object(object) => Value::Object(map_keys(object, key)),
            Value::Array(values) => Value::Array(values.into_iter().map(|value| visit(value, key)).collect()),
            _ => value,
        }
    }

    object
        .into_iter()
        .map(|(name, value)| (key(name), visit(value, key)))
        .collect()
}

// The Rust framework constructs Field itself. Restore the public parts of
// the Field passed to user rules, as Laravel does for the custom attribute
// name and value. Keep the framework's root lookup context attached to it.
struct PublicRule {
    rule: Rule,
    input: Arc<InputObject>,
    name: Arc<str>,
    segments: Arc<[String]>,
    presence: bool,
    stopped: Arc<AtomicBool>,
}

impl ValidationRule for PublicRule {
    fn implicit(&self) -> bool {
        self.rule.implicit()
    }

    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        if self.stopped.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut public = *field;
        public.name = &self.name;
        public.input = &self.input;
        if let Some((root, tail)) = self.segments.split_first() {
            public.value = self.input.get(root).and_then(|value| {
                tail.iter().try_fold(value, |value, segment| match value {
                    InputValue::Object(object) => object.get(segment),
                    InputValue::Array(values) => {
                        super::array_index(segment).and_then(|index| values.get(index))
                    }
                    _ => None,
                })
            });
        }
        let result = self.rule.validate(&public).await;
        if self.presence && self.rule.implicit() && matches!(result, Err(RuleError::Invalid(_))) {
            self.stopped.store(true, Ordering::Relaxed);
        }
        result
    }
}
