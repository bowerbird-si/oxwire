use std::{borrow::Cow, fmt, sync::Arc};

use laravel::validation::{Field, InputObject, InputValue, Message, Rule, RuleError, ValidationRule};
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
        Self::bounded(input, &mut super::ValidationBudget::unlimited())
            .unwrap_or_else(|_| unreachable!("unlimited validation input"))
    }

    pub(super) fn bounded(input: &'a Props, budget: &mut super::ValidationBudget) -> crate::Result<Self> {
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
                budget: &mut super::ValidationBudget,
            ) -> crate::Result<()> {
                budget.charge_bytes(2)?;
                match value {
                    Value::Object(object) => reserve_keys(object, data, budget),
                    Value::Array(values) => values.iter().try_for_each(|value| reserve(value, data, budget)),
                    Value::String(value) => budget.charge_bytes(value.len().saturating_mul(2)),
                    Value::Number(value) => budget.charge_bytes(value.as_str().len().saturating_mul(2)),
                    _ => Ok(()),
                }
            }

            fn reserve_keys(
                object: &Props,
                data: &ParsedData<'_>,
                budget: &mut super::ValidationBudget,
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
            // Build the encoded object directly from the borrowed input. Do
            // not clone its keys first only to discard them after escaping.
            fn encode(object: &Props, data: &ParsedData<'_>) -> Props {
                fn visit(value: &Value, data: &ParsedData<'_>) -> Value {
                    match value {
                        Value::Object(object) => Value::Object(encode(object, data)),
                        Value::Array(values) => {
                            Value::Array(values.iter().map(|value| visit(value, data)).collect())
                        }
                        value => value.clone(),
                    }
                }
                object
                    .iter()
                    .map(|(key, value)| {
                        let bytes = key
                            .len()
                            .saturating_add(key.matches('.').count().saturating_mul(data.dot.len() - 1))
                            .saturating_add(key.matches('*').count().saturating_mul(data.star.len() - 1));
                        let mut encoded = String::with_capacity(bytes);
                        for ch in key.chars() {
                            match ch {
                                '.' => encoded.push_str(&data.dot),
                                '*' => encoded.push_str(&data.star),
                                ch => encoded.push(ch),
                            }
                        }
                        (encoded, visit(value, data))
                    })
                    .collect()
            }
            data.input = Cow::Owned(encode(input, &data));
            let original: InputObject = input
                .iter()
                .map(|(key, value)| (key.clone(), InputValue::from(value.clone())))
                .collect();
            data.original = Some(Arc::new(original));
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
        budget: &mut super::ValidationBudget,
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
        let mut output = String::with_capacity(path.len());
        let mut consumed = 0;
        for (at, _) in path.match_indices('_') {
            if at < consumed {
                continue;
            }
            let tail = &path[at..];
            let (len, value) = if tail.starts_with(&self.dot) {
                (self.dot.len(), '.')
            } else if tail.starts_with(&self.star) {
                (self.star.len(), '*')
            } else {
                continue;
            };
            output.push_str(&path[consumed..at]);
            output.push(value);
            consumed = at + len;
        }
        output.push_str(&path[consumed..]);
        output
    }

    pub(super) fn has_placeholders(&self, path: &str) -> bool {
        path.contains(&self.dot) || path.contains(&self.star)
    }

    #[cfg(test)]
    pub(super) fn restore(&self, input: Props) -> Props {
        self.restore_bounded(input, None)
            .unwrap_or_else(|_| unreachable!("unlimited restore"))
    }

    pub(super) fn restore_bounded(
        &self,
        input: Props,
        budget: Option<&super::SharedValidationBudget>,
    ) -> crate::Result<Props> {
        if self.original.is_none() {
            Ok(input)
        } else {
            super::materialize(budget, super::input_bytes(&input).saturating_mul(2), || {
                map_keys(input, &|key| self.public(&key))
            })
        }
    }

    pub(super) fn public_rule(
        &self,
        path: &[String],
        rule: Rule,
        budget: Option<&super::SharedValidationBudget>,
        template: Option<Arc<str>>,
        label_bytes: Option<usize>,
    ) -> crate::Result<Rule> {
        if rule_kind(&rule) != "Custom" {
            return Ok(rule);
        }
        let identity = if let Some(input) = &self.original {
            let bytes = super::path_bytes(path);
            Some(PublicIdentity {
                input: Arc::clone(input),
                name: super::materialize(budget, bytes.saturating_mul(2), || {
                    Arc::<str>::from(self.public(&path.join(".")))
                })?,
                segments: super::materialize(budget, bytes, || {
                    path.iter()
                        .map(|segment| self.public(segment))
                        .collect::<Arc<[String]>>()
                })?,
            })
        } else {
            None
        };
        let rejection = budget.map(|budget| RejectionBudget {
            budget: Arc::clone(budget),
            template,
            label_bytes,
        });
        Ok(Rule::custom(PublicRule {
            rule,
            identity,
            rejection,
        }))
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

/// The pinned framework owns its rule arguments. Its derived representation
/// accounts for all inline strings and list entries, including escaped bytes.
/// The constant wrapper and discriminant are not heap storage in the clone.
pub(super) struct RuleDescription {
    pub(super) kind: String,
    pub(super) clone_bytes: usize,
    pub(super) argument_bytes: usize,
    pub(super) template: Option<Arc<str>>,
    pub(super) dependencies: Vec<String>,
}

pub(super) fn describe(
    rule: &Rule,
    budget: &mut super::ValidationBudget,
) -> crate::Result<Arc<RuleDescription>> {
    let kind = rule_kind(rule);
    let mut debug = super::BudgetedString::new(budget);
    debug.write(format_args!("{rule:?}"))?;
    let debug = debug.finish();
    let template: Option<Arc<str>> = if let Some(quoted) = quoted_message(&debug) {
        budget.materialize(quoted.len().saturating_mul(2), || {
            parse_message(quoted).map(Arc::from)
        })?
    } else {
        None
    };
    let argument_bytes = debug
        .strip_prefix("Rule { kind: ")
        .and_then(|body| body.rsplit_once(", message: "))
        .map_or(0, |(args, _)| args.len().saturating_sub(kind.len()));
    let mut clone_bytes = template.as_ref().map_or(0, |message| message.len());
    if !matches!(kind.as_str(), "Custom" | "Database" | "Regex" | "NotRegex") {
        // A quoted payload accounts for text, not the slots of owned vectors
        // or nested InputValue collections. Count separators outside strings,
        // conservatively allowing one owned value for each new list/map slot.
        let mut in_string = false;
        let mut escape = false;
        let slots = debug
            .bytes()
            .filter(|&byte| {
                if std::mem::take(&mut escape) {
                    return false;
                }
                if byte == b'"' {
                    in_string = !in_string;
                }
                if in_string {
                    escape = byte == b'\\';
                    false
                } else {
                    matches!(byte, b',' | b'[' | b'{')
                }
            })
            .count()
            .saturating_sub(2); // outer Rule struct and message delimiter
        clone_bytes = clone_bytes
            .saturating_add(argument_bytes)
            .saturating_add(slots.saturating_mul(size_of::<InputValue>()));
    }
    let dependencies = if super::message_case::takes_dependencies(&kind) {
        budget.materialize(debug.len(), || dependencies(&debug))?
    } else {
        Vec::new()
    };
    Ok(Arc::new(RuleDescription {
        kind,
        clone_bytes,
        argument_bytes,
        template,
        dependencies,
    }))
}

fn dependencies(debug: &str) -> Vec<String> {
    let Some(value) = debug
        .strip_prefix("Rule { kind: ")
        .and_then(|text| text.split_once('('))
        .map(|(_, rest)| rest)
    else {
        return Vec::new();
    };
    // Only the leading argument is a field or a list of fields. Later
    // arguments are comparison values, not paths. Use Rust's quoted-string
    // grammar without parsing the (possibly non-Rust) rest of the rule.
    let mut rest = value.strip_prefix('[').unwrap_or(value);
    let list = rest.len() != value.len();
    let mut paths = Vec::new();
    while let Some(text) = rest.strip_prefix('"') {
        let mut escape = false;
        let Some((end, _)) = text.char_indices().find(|&(_, c)| {
            if std::mem::take(&mut escape) {
                return false;
            }
            escape = c == '\\';
            c == '"'
        }) else {
            break;
        };
        if let Ok(path) = syn::parse_str::<syn::LitStr>(&rest[..end + 2]) {
            paths.push(path.value());
        }
        if !list {
            break;
        }
        let Some(next) = rest[end + 2..].strip_prefix(", ") else {
            break;
        };
        rest = next;
    }
    paths
}

// Like rule_kind, this reads the pinned Rule's derived Debug because the
// framework has no accessor. Parse the final quoted Rust string, not its
// escaped spelling (or a "message: Some" substring in user input).
pub(super) fn rule_message(rule: &Rule) -> Option<String> {
    quoted_message(&format!("{rule:?}")).and_then(parse_message)
}

fn quoted_message(debug: &str) -> Option<&str> {
    let (prefix, _) = debug.rsplit_once(", message: Some(\"")?;
    debug
        .get(prefix.len() + ", message: Some(".len()..)?
        .strip_suffix(") }")
}

fn parse_message(quoted: &str) -> Option<String> {
    syn::parse_str::<syn::LitStr>(quoted)
        .ok()
        .map(|message| message.value())
}

pub(super) fn root_property<'a>(
    path: &'a str,
    budget: Option<&super::SharedValidationBudget>,
) -> crate::Result<Cow<'a, str>> {
    let end = path
        .match_indices('.')
        .find(|(index, _)| !path[..*index].ends_with('\\'))
        .map_or(path.len(), |(index, _)| index);
    let root = &path[..end];
    if root.contains("\\.") {
        super::materialize(budget, root.len(), || Cow::Owned(root.replace("\\.", ".")))
    } else {
        Ok(Cow::Borrowed(root))
    }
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
    identity: Option<PublicIdentity>,
    rejection: Option<RejectionBudget>,
}

struct PublicIdentity {
    input: Arc<InputObject>,
    name: Arc<str>,
    segments: Arc<[String]>,
}

impl ValidationRule for PublicRule {
    fn implicit(&self) -> bool {
        crate::runtime::user_callback(|| self.rule.implicit()).unwrap_or_default()
    }

    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let mut public = *field;
        if let Some(PublicIdentity {
            input,
            name,
            segments,
        }) = &self.identity
        {
            public.name = name;
            public.input = input;
            if let Some((root, tail)) = segments.split_first() {
                public.value = input.get(root).and_then(|value| {
                    tail.iter().try_fold(value, |value, segment| {
                        if let Some(object) = value.as_object() {
                            object.get(segment)
                        } else if let Some(values) = value.as_array() {
                            super::array_index(segment).and_then(|index| values.get(index))
                        } else {
                            None
                        }
                    })
                });
            }
        }
        crate::runtime::user_callback_async(async {
            let result = async { self.rule.validate(&public).await };
            if let Some(rejection) = &self.rejection {
                CUSTOM_REJECTION.scope(rejection.clone(), result).await
            } else {
                result.await
            }
        })
        .await?
    }
}

// The pinned native rule has no way to extract its matcher or change its
// message without cloning the cache. Retain one native rule for the entire
// declaration, including caller-provided RegexBuilder options.
pub(super) struct SharedRegex {
    pub(super) rule: Arc<Rule>,
    pub(super) replace_message: bool,
}

impl ValidationRule for SharedRegex {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        match self.rule.validate(field).await {
            Err(RuleError::Invalid(_)) if self.replace_message => {
                // Both renders are reserved by validate_ready. The outer rule
                // already set the effective message override on this field.
                Err(field.reject(Message::new("The :attribute field format is invalid.")))
            }
            result => result,
        }
    }
}

tokio::task_local! {
    static CUSTOM_REJECTION: RejectionBudget;
}

#[derive(Clone)]
struct RejectionBudget {
    budget: super::SharedValidationBudget,
    template: Option<Arc<str>>,
    label_bytes: Option<usize>,
}

/// Reject a custom validation rule with a template and named replacements.
/// Use this in Oxwire when the template or a replacement comes from submitted
/// data. The shared validation budget is charged before the native renderer
/// copies or expands the text. An attached rule message still takes precedence.
///
/// ```
/// use laravel::validation::{Field, InputValue, RuleError, ValidationRule};
///
/// struct CheckName;
/// impl ValidationRule for CheckName {
///     async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
///         let Some(prefix) = field.get("prefix").and_then(InputValue::as_str) else { return Ok(()) };
///         Err(oxwire::reject_with(field, "The :attribute needs :prefix.", &[("prefix", prefix)]))
///     }
/// }
/// ```
pub fn reject_with(field: &Field<'_>, template: &str, replacements: &[(&'static str, &str)]) -> RuleError {
    if let Ok(Err(error)) = CUSTOM_REJECTION.try_with(|rejection| {
        let effective = rejection.template.as_deref().unwrap_or(template);
        let label = rejection
            .label_bytes
            .unwrap_or_else(|| field.name.len().saturating_mul(6));
        let parameter_bytes = replacements.iter().fold(0_usize, |bytes, (_, replacement)| {
            bytes
                .saturating_add(replacement.len().saturating_mul(2))
                .saturating_add(4 * std::mem::size_of::<(&str, String)>())
        });
        let output = super::message_placeholders(effective).fold(effective.len(), |bytes, name| {
            bytes.saturating_add(match name {
                "attribute" => label,
                "Attribute" | "ATTRIBUTE" => label.saturating_mul(3).saturating_add(8),
                "index" | "Index" | "INDEX" | "position" | "Position" | "POSITION" => 21,
                _ => {
                    if let Some((_, value)) = replacements.iter().find(|(key, _)| *key == name) {
                        value.len()
                    } else {
                        // Laravel for Rust 0.5's `lang::replace` also expands `:Key` and
                        // `:KEY` for every parameter, which can expand UTF-8 up to 3x.
                        replacements
                            .iter()
                            .filter(|(key, _)| !key.is_ascii() || key.eq_ignore_ascii_case(name))
                            .map(|(_, value)| value.len().saturating_mul(3).saturating_add(8))
                            .max()
                            .unwrap_or(0)
                    }
                }
            })
        });
        // The native renderer's growable output can reserve spare capacity.
        let bytes = template
            .len()
            .saturating_add(parameter_bytes)
            .saturating_add(output.saturating_mul(2))
            .saturating_add(label.saturating_mul(12));
        super::reserve_presentation(Some(&rejection.budget), bytes)
    }) {
        return RuleError::Failed(error);
    }
    let message = replacements
        .iter()
        .fold(Message::new(template), |message, (name, value)| {
            message.with(name, *value)
        });
    field.reject(message)
}

/// Compile a native regex validation rule with explicit engine size and DFA
/// cache limits. The limits are in bytes and apply when building the matcher.
///
/// ```
/// # fn example() -> Result<(), regex::Error> {
/// let rule = oxwire::bounded_regex(r"\A[A-Z]+\z", 1 << 20, 1 << 16)?;
/// let rules = oxwire::ValidationRules::new().field("code", [("regex", rule)]);
/// # Ok(())
/// # }
/// ```
pub fn bounded_regex(pattern: &str, size_limit: usize, dfa_size_limit: usize) -> Result<Rule, regex::Error> {
    limited_matcher(pattern, size_limit, dfa_size_limit).map(Rule::from)
}

/// Compile a negative regex rule with the same byte limits as [`bounded_regex`].
///
/// ```
/// # fn example() -> Result<(), regex::Error> {
/// let rule = oxwire::bounded_not_regex(r"(?i)admin|root", 1 << 20, 1 << 16)?;
/// let rules = oxwire::ValidationRules::new().field("name", [("not_regex", rule)]);
/// # Ok(())
/// # }
/// ```
pub fn bounded_not_regex(
    pattern: &str,
    size_limit: usize,
    dfa_size_limit: usize,
) -> Result<Rule, regex::Error> {
    limited_matcher(pattern, size_limit, dfa_size_limit).map(not_regex_from)
}

/// Build a negative regex rule from a compiled matcher without changing its flags or limits.
///
/// ```
/// # fn example() -> Result<(), regex::Error> {
/// let matcher = regex::RegexBuilder::new("^admin$").case_insensitive(true).build()?;
/// let rule = oxwire::not_regex_from(matcher);
/// # Ok(())
/// # }
/// ```
pub fn not_regex_from(matcher: regex::Regex) -> Rule {
    // Rule::custom shares its implementation through an Arc. Do not retain
    // a separate regex cache per concrete field in a wildcard declaration.
    Rule::custom(NotRegex(matcher))
}

fn limited_matcher(
    pattern: &str,
    size_limit: usize,
    dfa_size_limit: usize,
) -> Result<regex::Regex, regex::Error> {
    regex::RegexBuilder::new(pattern)
        .size_limit(size_limit)
        .dfa_size_limit(dfa_size_limit)
        .build()
}

struct NotRegex(regex::Regex);

impl ValidationRule for NotRegex {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let valid = if let Some(text) = field.value.and_then(InputValue::as_str) {
            !self.0.is_match(text)
        } else if let Some(number) = field.value.and_then(InputValue::as_number) {
            let text = number.as_str();
            if let Some(float) = number.as_f64().filter(|_| text.contains(['.', 'e', 'E'])) {
                !self.0.is_match(&super::php_float_text(float))
            } else {
                !self.0.is_match(text)
            }
        } else {
            false
        };
        if valid {
            Ok(())
        } else {
            Err(field.reject(Message::new("The :attribute field format is invalid.")))
        }
    }
}
