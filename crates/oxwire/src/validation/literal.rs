use std::{borrow::Cow, fmt, sync::Arc};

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

    pub(super) fn value_marker(&self, index: usize) -> String {
        format!("__value_{}_{index}__", &self.dot["__dot__".len()..])
    }

    pub(super) fn restore_dots(&self, path: &str) -> String {
        path.replace(&self.dot, ".")
    }

    pub(super) fn public(&self, path: &str) -> String {
        self.restore_dots(path).replace(&self.star, "*")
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

    pub(super) fn public_rules(&self, path: &[String], rules: &mut [Rule]) {
        let Some(input) = &self.original else { return };
        let mut identity = None;
        for rule in rules {
            let kind = rule_kind(rule);
            // The legacy allowlist behavior is tracked in #53. Leave it on
            // the submitted value, without giving it a custom rule's Field.
            if !matches!(kind.as_str(), "Custom" | "AllowedKeys") {
                continue;
            }
            let (name, segments) = identity.get_or_insert_with(|| {
                let name: Arc<str> = self.public(&path.join(".")).into();
                let segments: Arc<[String]> = path.iter().map(|segment| self.public(segment)).collect();
                (name, segments)
            });
            *rule = Rule::custom(PublicRule {
                rule: rule.clone(),
                input: input.clone(),
                name: (kind == "Custom").then(|| name.clone()),
                segments: segments.clone(),
            });
        }
    }
}

// Rule's Kind is private in laravel-rust-http 0.2. Read just the discriminant
// from that version's derived Debug until the framework exposes introspection.
// Stop formatting before arguments or caller-controlled message text.
pub(super) fn rule_kind(rule: &Rule) -> String {
    use fmt::Write as _;

    #[derive(Default)]
    struct KindPrefix(String);
    impl fmt::Write for KindPrefix {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            for c in text.chars() {
                if matches!(c, '(' | ',') || self.0.len() >= 64 {
                    return Err(fmt::Error);
                }
                self.0.push(c);
            }
            Ok(())
        }
    }

    let mut prefix = KindPrefix::default();
    let _ = write!(&mut prefix, "{rule:?}");
    const START: &str = "Rule { kind: ";
    if prefix.0.starts_with(START) {
        prefix.0.drain(..START.len());
    } else {
        prefix.0.clear();
    }
    prefix.0
}

// Only queried when a dependent rule needs a different default replacement.
pub(super) fn uses_default_message(rule: &Rule) -> bool {
    format!("{rule:?}").ends_with(", message: None }")
}

pub(super) fn root_property(path: &str) -> String {
    let end = path
        .match_indices('.')
        .find(|(index, _)| !path[..*index].ends_with('\\'))
        .map_or(path.len(), |(index, _)| index);
    path[..end].replace("\\.", ".")
}

pub(super) fn path_keys(path: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut key = String::new();
    let mut pieces = path.split('.').peekable();
    while let Some(piece) = pieces.next() {
        if pieces.peek().is_some()
            && let Some(prefix) = piece.strip_suffix('\\')
        {
            key.push_str(prefix);
            key.push('.');
        } else {
            key.push_str(piece);
            keys.push(std::mem::take(&mut key));
        }
    }
    keys
}

pub(super) fn matches_selector(pattern: &str, selector: &str) -> bool {
    let pattern = path_keys(pattern);
    let selector = path_keys(selector);
    pattern.len() == selector.len()
        && pattern
            .iter()
            .zip(selector)
            .all(|(rule, key)| rule == "*" || *rule == key)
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
    name: Option<Arc<str>>,
    segments: Arc<[String]>,
}

impl ValidationRule for PublicRule {
    fn implicit(&self) -> bool {
        self.rule.implicit()
    }

    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let mut public = *field;
        if let Some(name) = &self.name {
            public.name = name;
            public.input = &self.input;
        }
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
        self.rule.validate(&public).await
    }
}
