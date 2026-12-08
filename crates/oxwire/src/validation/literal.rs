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
        Self::bounded(input, &mut super::PathBudget::unlimited())
            .unwrap_or_else(|_| unreachable!("unlimited validation input"))
    }

    pub(super) fn bounded(input: &'a Props, budget: &mut super::PathBudget) -> crate::Result<Self> {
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
            // Escaping requires an owned validator tree and an original
            // tree for custom callbacks. Reserve both before copying either.
            fn reserve(
                value: &Value,
                data: &ParsedData<'_>,
                budget: &mut super::PathBudget,
            ) -> crate::Result<()> {
                budget.charge_bytes(2)?;
                match value {
                    Value::Object(object) => reserve_keys(object, data, budget),
                    Value::Array(values) => values.iter().try_for_each(|value| reserve(value, data, budget)),
                    Value::String(value) => budget.charge_bytes(value.len().saturating_mul(2)),
                    _ => Ok(()),
                }
            }

            fn reserve_keys(
                object: &Props,
                data: &ParsedData<'_>,
                budget: &mut super::PathBudget,
            ) -> crate::Result<()> {
                for (key, value) in object {
                    let bytes = key
                        .len()
                        .saturating_mul(2)
                        .saturating_add(key.matches('.').count().saturating_mul(data.dot.len() - 1))
                        .saturating_add(key.matches('*').count().saturating_mul(data.star.len() - 1));
                    budget.charge_bytes(bytes)?;
                    reserve(value, data, budget)?;
                }
                Ok(())
            }

            reserve_keys(input, &data, budget)?;
            data.input = Cow::Owned(map_keys(input.clone(), &|key| {
                key.replace('.', &data.dot).replace('*', &data.star)
            }));
            if let InputValue::Object(original) = InputValue::from(Value::Object(input.clone())) {
                data.original = Some(Arc::new(original));
            }
        }
        Ok(data)
    }

    pub(super) fn snapshot(&self) -> ParsedData<'static> {
        ParsedData {
            input: Cow::Owned(self.input.as_ref().clone()),
            dot: self.dot.clone(),
            star: self.star.clone(),
            original: self.original.clone(),
        }
    }

    /// Illuminate Validator::setRules encodes escaped dots only. Unescaped dots
    /// retain their meaning as path separators.
    pub(super) fn rule_path<'p>(&self, path: &'p str) -> Cow<'p, str> {
        if path.contains("\\.") {
            Cow::Owned(path.replace("\\.", &self.dot))
        } else {
            Cow::Borrowed(path)
        }
    }

    pub(super) fn bounded_rule_path<'p>(
        &self,
        path: &'p str,
        budget: &mut super::PathBudget,
    ) -> crate::Result<Cow<'p, str>> {
        let escaped = path.matches("\\.").count();
        if escaped != 0 {
            budget.charge_bytes(
                path.len()
                    .saturating_add(escaped.saturating_mul(self.dot.len() - 2)),
            )?;
        }
        Ok(self.rule_path(path))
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
            if rule_kind(rule) != "Custom" {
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
                name: name.clone(),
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

// Like rule_kind, this reads the pinned Rule's derived Debug because the
// framework has no accessor. Parse the final quoted Rust string, not its
// escaped spelling (or a "message: Some" substring in user input).
pub(super) fn rule_message(rule: &Rule) -> Option<String> {
    let debug = format!("{rule:?}");
    let (prefix, _) = debug.rsplit_once(", message: Some(\"")?;
    let quoted = debug
        .get(prefix.len() + ", message: Some(".len()..)?
        .strip_suffix(") }")?;
    syn::parse_str::<syn::LitStr>(quoted)
        .ok()
        .map(|message| message.value())
}

// The list replacers titlecase each label before joining. Read the actual
// field arguments from the pinned framework, not the already joined message
// or the paths a deferred factory happened to resolve.
pub(super) fn attribute_list(rule: &Rule) -> Option<Vec<String>> {
    let debug = syn::parse_str::<syn::ExprStruct>(&format!("{rule:?}")).ok()?;
    let syn::Expr::Call(kind) = &debug.fields.first()?.expr else {
        return None;
    };
    let syn::Expr::Array(fields) = kind.args.first()? else {
        return None;
    };
    fields
        .elems
        .iter()
        .map(|field| match field {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(field),
                ..
            }) => Some(field.value()),
            _ => None,
        })
        .collect()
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
}

impl ValidationRule for PublicRule {
    fn implicit(&self) -> bool {
        self.rule.implicit()
    }

    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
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
        self.rule.validate(&public).await
    }
}
