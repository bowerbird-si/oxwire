use std::{
    borrow::Cow,
    collections::BTreeMap,
    future::{Future, IntoFuture},
    pin::Pin,
};

use laravel::validation::{InputValue, Rule, Rules as FrameworkRules, ValidationError};
use serde::Serialize;
use serde_json::Value;

use crate::{__adapter::Props, Cx, Result};

use self::literal::ParsedData;

/// Field errors in the component's default validation bag.
///
/// ```
/// use oxwire::ValidationErrors;
/// let errors = ValidationErrors::from([("title".into(), vec!["Required".into()])]);
/// assert!(errors.contains_key("title"));
/// ```
pub type ValidationErrors = indexmap::IndexMap<String, Vec<String>>;

/// Types that declare their runtime validation rules with `#[derive(oxwire::Rules)]`.
///
/// ```
/// #[derive(serde::Serialize, oxwire::Rules)]
/// struct Form {
///     #[rules(required, min_length(5))]
///     title: String,
/// }
/// ```
pub trait Rules: Serialize {
    /// Build framework rules for the type's static declarations.
    fn rules() -> FrameworkRules {
        Self::definitions()
            .compile(&ParsedData::new(&Props::new()), None, false)
            .0
            .framework()
    }

    /// Build rules for this instance, including any runtime declarations.
    fn validation_rules(&self) -> ValidationRules {
        Self::definitions()
    }

    #[doc(hidden)]
    fn __defaults(&self) -> ValidationRules {
        self.validation_rules()
    }

    #[doc(hidden)]
    fn __prepare(&self, _: &mut Props) {}

    /// Define the static rules for a manual implementation.
    ///
    /// ```
    /// # #[derive(serde::Serialize)] struct Profile { title: String }
    /// impl oxwire::Rules for Profile {
    ///     fn definitions() -> oxwire::ValidationRules {
    ///         oxwire::ValidationRules::new().field("title", [("required", oxwire::Rule::required())])
    ///     }
    /// }
    /// ```
    fn definitions() -> ValidationRules;
}

impl<T: Rules> Rules for Option<T> {
    fn definitions() -> ValidationRules {
        T::definitions()
    }
    fn validation_rules(&self) -> ValidationRules {
        self.as_ref()
            .map_or_else(ValidationRules::new, Rules::validation_rules)
    }
    fn __defaults(&self) -> ValidationRules {
        self.as_ref().map_or_else(ValidationRules::new, Rules::__defaults)
    }

    fn __prepare(&self, input: &mut Props) {
        if let Some(inner) = self {
            inner.__prepare(input);
        }
    }
}

/// Optional instance-specific validation for a component or form deriving `Rules`.
/// Field attributes replace a dynamic declaration at the same path.
///
/// ```
/// use oxwire::{Rule, ValidationHooks, ValidationRules};
/// #[derive(serde::Serialize, oxwire::Rules)]
/// struct Profile { city: String }
/// impl ValidationHooks for Profile {
///     fn rules(&self) -> ValidationRules {
///         ValidationRules::new().field("city", [("required", Rule::required())])
///     }
/// }
/// ```
pub trait ValidationHooks {
    /// Supply this instance's typed rule definitions.
    fn rules(&self) -> ValidationRules {
        ValidationRules::new()
    }

    /// Supply rule messages keyed by `field.rule`, including wildcard paths.
    fn messages(&self) -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    /// Supply display names keyed by field path, including wildcard paths.
    fn validation_attributes(&self) -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    /// Prepare a copy of the input without modifying the component.
    fn prepare_for_validation(&self, _: &mut Props) {}
}

#[doc(hidden)]
pub struct ValidationTarget<'a, T>(pub &'a T);

impl<T: ValidationHooks> ValidationTarget<'_, T> {
    pub fn rules(self) -> ValidationRules {
        self.0
            .rules()
            .messages(self.0.messages())
            .attributes(self.0.validation_attributes())
    }
    pub fn defaults(self) -> ValidationRules {
        ValidationRules::new()
            .messages(self.0.messages())
            .attributes(self.0.validation_attributes())
    }
    pub fn prepare(self, input: &mut Props) {
        self.0.prepare_for_validation(input);
    }
}

#[doc(hidden)]
pub trait NoValidationHooks {
    fn rules(self) -> ValidationRules;
    fn defaults(self) -> ValidationRules;
    fn prepare(self, input: &mut Props);
}

impl<T> NoValidationHooks for ValidationTarget<'_, T> {
    fn rules(self) -> ValidationRules {
        ValidationRules::new()
    }
    fn defaults(self) -> ValidationRules {
        ValidationRules::new()
    }
    fn prepare(self, _: &mut Props) {}
}

// Normalize the argument before resolving any dependent parameter text. In
// particular, Some, JSON and InputValue must not bypass string substitution.
// Keep non-text Rust values typed for the native validator.
#[doc(hidden)]
pub trait DependentParameter {
    fn into_input(self) -> InputValue;
}

#[doc(hidden)]
pub fn resolve_dependent_value(
    value: impl DependentParameter,
    resolve: &dyn Fn(&str) -> String,
) -> InputValue {
    let value = value.into_input();
    let parameter: &str = match &value {
        InputValue::String(text) => text,
        InputValue::Number(number) => number.as_str(),
        InputValue::Bool(true) => "true",
        InputValue::Bool(false) => "false",
        InputValue::Null => "null",
        // Compound Rust comparisons have no scalar rule parameter.
        _ => return value,
    };
    let resolved = resolve(parameter);
    if resolved == parameter {
        value
    } else {
        InputValue::String(resolved)
    }
}

impl DependentParameter for InputValue {
    fn into_input(self) -> InputValue {
        self
    }
}

impl<T: DependentParameter> DependentParameter for Option<T> {
    fn into_input(self) -> InputValue {
        self.map_or(InputValue::Null, DependentParameter::into_input)
    }
}

impl<T: Clone + DependentParameter> DependentParameter for &T {
    fn into_input(self) -> InputValue {
        self.clone().into_input()
    }
}

impl<T: DependentParameter> DependentParameter for Vec<T> {
    fn into_input(self) -> InputValue {
        InputValue::Array(self.into_iter().map(DependentParameter::into_input).collect())
    }
}

impl<T: DependentParameter, const N: usize> DependentParameter for [T; N] {
    fn into_input(self) -> InputValue {
        InputValue::Array(self.into_iter().map(DependentParameter::into_input).collect())
    }
}

impl<T: Clone + DependentParameter> DependentParameter for &[T] {
    fn into_input(self) -> InputValue {
        InputValue::Array(self.iter().map(DependentParameter::into_input).collect())
    }
}

impl DependentParameter for &str {
    fn into_input(self) -> InputValue {
        self.into()
    }
}

impl DependentParameter for Cow<'_, str> {
    fn into_input(self) -> InputValue {
        self.into_owned().into()
    }
}

macro_rules! json_parameters {
    ($($ty:ty),+ $(,)?) => {$(
        impl DependentParameter for $ty {
            fn into_input(self) -> InputValue {
                Value::from(self).into()
            }
        }
    )+};
}

json_parameters!(
    (), bool, i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32, f64,
    String, Value, serde_json::Number, serde_json::Map<String, Value>,
);

macro_rules! wide_integer_parameters {
    ($($ty:ty),+) => {$(
        impl DependentParameter for $ty {
            fn into_input(self) -> InputValue {
                InputValue::Number(self.into())
            }
        }
    )+};
}

wide_integer_parameters!(i128, u128);

type PathRule = Box<dyn Fn(&dyn Fn(&str) -> String) -> Rule + Send + Sync>;

enum DeclaredRule {
    Ready(Rule),
    Dependent(PathRule),
}

#[derive(Default)]
struct FieldRules {
    rules: Vec<(String, DeclaredRule)>,
    live: bool,
    nullable: bool,
}

/// Typed, named rules for a runtime or explicitly supplied validator.
///
/// ```
/// use oxwire::{Rule, ValidationRules};
/// let rules = ValidationRules::new()
///     .field("items.*.name", [("required", Rule::required())])
///     .message("items.*.name.required", "Name every item.");
/// ```
#[derive(Default)]
pub struct ValidationRules {
    fields: Vec<(String, FieldRules)>,
    messages: indexmap::IndexMap<String, String>,
    attributes: indexmap::IndexMap<String, String>,
}

impl ValidationRules {
    /// Start with no rules.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register named rules for a path. A `*` segment selects every existing array or map key.
    ///
    /// The Laravel rule names `array` and `list` select only validated descendants when
    /// descendant rules expand under that path. Use `allowed_keys` for a keyed array rule
    /// (`array:a,b` in PHP), which validates the key allowlist and keeps the whole value.
    #[must_use]
    pub fn field<N: Into<String>>(
        mut self,
        path: impl Into<String>,
        rules: impl IntoIterator<Item = (N, Rule)>,
    ) -> Self {
        self.field_mut(path.into()).rules.extend(
            rules
                .into_iter()
                .map(|(name, rule)| (name.into(), DeclaredRule::Ready(rule))),
        );
        self
    }

    /// Build a rule whose field arguments use Laravel's escaped dots or wildcard captures.
    ///
    /// The resolver expands wildcard captures and escaped dots in a dependent
    /// rule parameter. Pass the field parameter first and then any string
    /// comparison parameters that use Laravel's wildcard syntax. Plain root
    /// and nested paths can still be passed directly to [`Self::field`].
    /// ```
    /// use oxwire::{Rule, ValidationRules};
    /// let rules = ValidationRules::new().field_with_paths(
    ///     "items.*.name",
    ///     "required_with",
    ///     |path| Rule::required_with([path("items.*.flag")]),
    /// );
    /// ```
    #[must_use]
    pub fn field_with_paths(
        mut self,
        path: impl Into<String>,
        name: impl Into<String>,
        build: impl Fn(&dyn Fn(&str) -> String) -> Rule + Send + Sync + 'static,
    ) -> Self {
        self.field_mut(path.into())
            .rules
            .push((name.into(), DeclaredRule::Dependent(Box::new(build))));
        self
    }

    /// Revalidate updates to this path or any path beneath it.
    #[must_use]
    pub fn live(mut self, path: impl Into<String>) -> Self {
        self.field_mut(path.into()).live = true;
        self
    }

    /// Skip non-implicit rules on a null value.
    #[must_use]
    pub fn nullable(mut self, path: impl Into<String>) -> Self {
        self.field_mut(path.into()).nullable = true;
        self
    }

    /// Set a message for a named rule, using a `path.rule` key.
    #[must_use]
    pub fn message(mut self, key: impl Into<String>, message: impl Into<String>) -> Self {
        self.messages.insert(key.into(), message.into());
        self
    }

    /// Set the label used for `:attribute` in the field's messages.
    #[must_use]
    pub fn attribute(mut self, path: impl Into<String>, label: impl Into<String>) -> Self {
        self.attributes.insert(path.into(), label.into());
        self
    }

    /// Add a map of message overrides.
    #[must_use]
    pub fn messages(mut self, messages: BTreeMap<String, String>) -> Self {
        self.messages.extend(messages);
        self
    }

    /// Add a map of display name overrides.
    #[must_use]
    pub fn attributes(mut self, attributes: BTreeMap<String, String>) -> Self {
        self.attributes.extend(attributes);
        self
    }

    #[doc(hidden)]
    #[must_use]
    pub fn merge_attributes(mut self, declarations: Self) -> Self {
        for (path, mut field) in declarations.fields {
            let previous = self.field_mut(path);
            if field.rules.is_empty() {
                field.rules = std::mem::take(&mut previous.rules);
                field.nullable |= previous.nullable;
            }
            *previous = field;
        }
        self.messages.extend(declarations.messages);
        self.attributes.extend(declarations.attributes);
        self
    }

    fn field_mut(&mut self, path: String) -> &mut FieldRules {
        let index = self
            .fields
            .iter()
            .position(|(key, _)| *key == path)
            .unwrap_or_else(|| {
                self.fields.push((path, FieldRules::default()));
                self.fields.len() - 1
            });
        &mut self.fields[index].1
    }

    fn compile(
        &self,
        data: &ParsedData<'_>,
        only: Option<&str>,
        tagged: bool,
    ) -> (CompiledRules, ProjectedFields) {
        let mut rules = CompiledRules::default();
        let mut fields = ProjectedFields::new();
        let referenced_labels = std::cell::RefCell::new(BTreeMap::new());
        let expanded: Vec<_> = self
            .fields
            .iter()
            .filter(|(pattern, field)| {
                !field.rules.is_empty() && only.is_none_or(|path| matches_selector(pattern, path))
            })
            .map(|(pattern, field)| {
                let pattern = data.rule_path(pattern);
                let paths = concrete_fields(&data.input, &pattern);
                (pattern, field, paths)
            })
            .collect();
        // getPrimaryAttribute uses the first wildcard declaration that
        // generated the path, including for dependent rules on explicit fields.
        let mut implicit = std::collections::HashMap::new();
        let mut explicit = std::collections::HashMap::new();
        for (index, (pattern, _, paths)) in expanded.iter().enumerate() {
            if pattern.split('.').any(|part| part == "*") {
                for path in paths {
                    implicit.entry(path.as_slice()).or_insert(pattern.as_str());
                }
            } else {
                for path in paths {
                    explicit.insert(path.as_slice(), index);
                }
            }
        }
        // Explicit entries retain their original positions. Laravel's parser
        // replaces an expansion at the same encoded path when it later
        // reaches that explicit declaration in the original rule array.
        for wildcard in [false, true] {
            for (index, (pattern, field, paths)) in expanded.iter().enumerate() {
                if wildcard != pattern.split('.').any(|part| part == "*") {
                    continue;
                }
                for segments in paths {
                    if wildcard
                        && explicit
                            .get(segments.as_slice())
                            .is_some_and(|&other| other > index)
                    {
                        continue;
                    }
                    let encoded = segments.join(".");
                    let path = data.public(&encoded);
                    let primary = implicit.get(segments.as_slice());
                    let captures: Vec<_> = primary
                        .into_iter()
                        .flat_map(|primary| primary.split('.'))
                        .zip(segments)
                        .filter_map(|(part, key)| (part == "*").then_some(key))
                        .collect();
                    let entry = rules.fields.entry(segments.clone()).or_default();
                    for (name, declared) in &field.rules {
                        let dependency = std::cell::OnceCell::new();
                        let resolve = |parameter: &str| {
                            let concrete = expand_dependent_parameter(data.rule_path(parameter), &captures);
                            let public = data.public(&concrete);
                            if let Some(label) = lookup_pattern(&self.attributes, &public) {
                                referenced_labels
                                    .borrow_mut()
                                    .insert(concrete.clone(), label.to_owned());
                            } else if data.has_placeholders(&concrete) {
                                referenced_labels
                                    .borrow_mut()
                                    .insert(concrete.clone(), display_label(&public));
                            }
                            dependency.get_or_init(|| concrete.clone());
                            concrete
                        };
                        let mut rule = match declared {
                            DeclaredRule::Ready(rule) => rule.clone(),
                            DeclaredRule::Dependent(build) => build(&resolve),
                        };
                        let message = if tagged {
                            Some(name.as_str())
                        } else {
                            self.message_for(&path, name)
                        };
                        let display = dependency.get().and_then(|other| {
                            let restored = data.restore_dots(other);
                            (restored != *other).then_some(restored)
                        });
                        if let Some(display) = display
                            && let Some(default) = conditional_template(&rule)
                        {
                            let template = message
                                .map(Cow::Borrowed)
                                .or_else(|| literal::rule_message(&rule).map(Cow::Owned))
                                .unwrap_or(Cow::Borrowed(default));
                            if template.contains(":value") {
                                // Render all framework placeholders before inserting the
                                // submitted display value, which can itself contain a colon.
                                let marker = data.value_marker(entry.display_values.len());
                                rule = rule.message(template.replace(":value", &marker));
                                entry
                                    .display_values
                                    .push((marker, display_value(&data.input, &display)));
                            } else if let Some(message) = message {
                                rule = rule.message(message);
                            }
                        } else if let Some(message) = message {
                            rule = rule.message(message);
                        }
                        entry.rules.push(rule);
                    }
                    // addFailure formats messages under the restored path, not
                    // the encoded wildcard key. Only an ordinary wildcard path
                    // retains its implicit attribute's display spelling.
                    let label = lookup_pattern(&self.attributes, &path)
                        .map(str::to_owned)
                        .or_else(|| {
                            if data.has_placeholders(&encoded) {
                                Some(display_label(&path))
                            } else if primary.is_some() {
                                Some(path.clone())
                            } else {
                                None
                            }
                        });
                    entry.nullable |= field.nullable;
                    entry.label = label;
                    let prune = field
                        .rules
                        .iter()
                        .any(|(name, _)| matches!(name.as_str(), "array" | "list"));
                    *fields.entry(segments.clone()).or_default() |= prune;
                }
            }
        }
        rules.labels.extend(referenced_labels.into_inner());
        rules.labels.extend(
            self.attributes
                .iter()
                .filter(|(path, _)| !path.contains('*'))
                .map(|(path, label)| (data.rule_path(path), label.clone())),
        );
        (rules, fields)
    }

    fn message_for(&self, path: &str, rule: &str) -> Option<&str> {
        let specific = format!("{path}.{rule}");
        // FormatsMessages::getFromLocalArray checks candidate keys in this
        // order. Within each candidate the first declared matching entry wins.
        [specific.as_str(), rule, path].into_iter().find_map(|candidate| {
            self.messages
                .iter()
                .find(|(pattern, _)| matches_presentation(pattern, candidate))
                .map(|(_, message)| message.as_str())
        })
    }

    fn with_defaults(mut self, defaults: impl FnOnce() -> Self) -> Self {
        if !self.messages.is_empty() && !self.attributes.is_empty() {
            return self;
        }
        let defaults = defaults();
        if self.messages.is_empty() {
            self.messages = defaults.messages;
        }
        if self.attributes.is_empty() {
            self.attributes = defaults.attributes;
        }
        self
    }

    fn live_for(&self, path: &str) -> bool {
        self.fields.iter().any(|(target, field)| {
            field.live
                && path
                    .split('.')
                    .zip(target.split('.'))
                    .all(|(key, part)| part == "*" || part == key)
                && path.split('.').count() >= target.split('.').count()
        })
    }

    fn has_rules(&self) -> bool {
        self.fields.iter().any(|(_, field)| !field.rules.is_empty())
    }
}

// Laravel applies vsprintf(str_replace('*', '%s', parameter), captures)
// after encoding escaped dots, and only when there are wildcard captures.
fn expand_dependent_parameter(parameter: String, captures: &[&String]) -> String {
    if captures.is_empty() || !parameter.contains(['*', '%']) {
        return parameter;
    }

    let format = parameter.replace('*', "%s");
    let mut remaining = format.as_str();
    let mut output = String::new();
    let mut sequential = 0;
    while let Some((text, specifier)) = remaining.split_once('%') {
        output.push_str(text);
        if let Some(tail) = specifier.strip_prefix('%') {
            output.push('%');
            remaining = tail;
        } else if let Some(tail) = specifier.strip_prefix('s') {
            output.push_str(captures.get(sequential).map_or("*", |key| key.as_str()));
            sequential += 1;
            remaining = tail;
        } else if let Some((position, tail)) = specifier.split_once("$s")
            && let Ok(position) = position.parse::<usize>()
            && let Some(key) = position.checked_sub(1).and_then(|index| captures.get(index))
        {
            output.push_str(key);
            remaining = tail;
        } else {
            output.push('%');
            remaining = specifier;
        }
    }
    output.push_str(remaining);
    output
}

fn lookup_pattern<'a>(map: &'a indexmap::IndexMap<String, String>, key: &str) -> Option<&'a str> {
    map.get(key)
        .or_else(|| {
            map.iter()
                .find(|(pattern, _)| matches_presentation(pattern, key))
                .map(|(_, value)| value)
        })
        .map(String::as_str)
}

// FormatsMessages gives each star zero or more characters within one segment.
fn matches_presentation(pattern: &str, path: &str) -> bool {
    let mut keys = path.split('.');
    pattern
        .split('.')
        .all(|part| keys.next().is_some_and(|key| matches_error(part, key)))
        && keys.next().is_none()
}

// A restored literal key is no longer an implicit attribute. Laravel formats
// it with Str::snake, which splits every ASCII capital (including acronyms).
fn display_label(path: &str) -> String {
    let mut label = String::new();
    let mut at_word_start = true;
    for c in path.chars() {
        if c.is_whitespace() {
            at_word_start = c.is_ascii_whitespace() || c == '\u{b}';
            continue;
        }
        let c = if at_word_start { c.to_ascii_uppercase() } else { c };
        if c.is_ascii_uppercase() && !label.is_empty() {
            label.push(' ');
        }
        if c == '_' {
            label.push(' ');
        } else {
            label.push(c);
        }
        at_word_start = false;
    }
    label.to_lowercase()
}

fn conditional_template(rule: &Rule) -> Option<&'static str> {
    // These are the Laravel replacers that read :value from parsed input at
    // the restored dependency path, rather than from the original parameter.
    match literal::rule_kind(rule).as_str() {
        "RequiredIf" => Some("The :attribute field is required when :other is :value."),
        "AcceptedIf" => Some("The :attribute field must be accepted when :other is :value."),
        "DeclinedIf" => Some("The :attribute field must be declined when :other is :value."),
        "PresentIf" => Some("The :attribute field must be present when :other is :value."),
        "MissingIf" => Some("The :attribute field must be missing when :other is :value."),
        "ProhibitedIf" => Some("The :attribute field is prohibited when :other is :value."),
        _ => None,
    }
}

fn display_value(input: &Props, path: &str) -> String {
    let mut keys = path.split('.');
    match keys
        .next()
        .and_then(|root| input.get(root))
        .and_then(|root| keys.try_fold(root, at))
    {
        None | Some(Value::Null) => "empty".to_owned(),
        Some(Value::Object(_) | Value::Array(_)) => "array".to_owned(),
        Some(Value::String(value)) => value.clone(),
        Some(Value::Number(value)) => php_number_text(value),
        Some(Value::Bool(value)) => value.to_string(),
    }
}

// Laravel's displayable value casts numbers to strings. PHP keeps integer
// digits and prints doubles with its default precision of 14 significant
// digits (including at least one decimal digit in scientific notation).
fn php_number_text(number: &serde_json::Number) -> String {
    if let Some(value) = number.as_i64() {
        return value.to_string();
    }
    let Ok(value) = number.as_str().parse::<f64>() else {
        return number.to_string();
    };
    if !value.is_finite() {
        return if value.is_sign_negative() { "-INF" } else { "INF" }.to_owned();
    }
    let scientific = format!("{value:.13e}");
    let Some((mantissa, exponent)) = scientific.split_once('e') else {
        return scientific;
    };
    let Ok(exponent) = exponent.parse::<i32>() else {
        return scientific;
    };
    if (-4..14).contains(&exponent) {
        let places = (13 - exponent) as usize;
        if places == 0 {
            return format!("{value:.0}");
        }
        return format!("{value:.places$}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned();
    }
    let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
    let fraction = if mantissa.contains('.') { "" } else { ".0" };
    format!("{mantissa}{fraction}E{exponent:+}")
}

// Livewire selects rules on the unencoded strings, even splitting at dots
// preceded by a backslash. Laravel encodes the selected rule paths afterward.
fn matches_selector(pattern: &str, path: &str) -> bool {
    let mut keys = path.split('.');
    pattern
        .split('.')
        .all(|segment| keys.next().is_some_and(|key| segment == "*" || segment == key))
        && keys.next().is_none()
}

// Illuminate MessageBag matches a glob, not a dot-path subtree.
pub(crate) fn matches_error(mut pattern: &str, mut key: &str) -> bool {
    let Some((head, tail)) = pattern.split_once('*') else {
        return pattern == key;
    };
    let Some(rest) = key.strip_prefix(head) else {
        return false;
    };
    pattern = tail;
    key = rest;
    while let Some((fragment, tail)) = pattern.split_once('*') {
        let Some((_, rest)) = key.split_once(fragment) else {
            return false;
        };
        key = rest;
        pattern = tail;
    }
    key.ends_with(pattern)
}

fn concrete_fields(input: &Props, pattern: &str) -> Vec<Vec<String>> {
    fn expand(
        value: Option<&Value>,
        mut rest: std::str::Split<'_, char>,
        prefix: &mut Vec<String>,
        paths: &mut Vec<Vec<String>>,
    ) {
        let Some(key) = rest.next() else {
            paths.push(prefix.clone());
            return;
        };
        let mut next = |key: &str, value| {
            prefix.push(key.to_owned());
            expand(value, rest.clone(), prefix, paths);
            prefix.pop();
        };
        match (key, value) {
            ("*", Some(Value::Array(values))) => {
                for (i, value) in values.iter().enumerate() {
                    next(&i.to_string(), Some(value));
                }
            }
            ("*", Some(Value::Object(values))) => {
                for (key, value) in values {
                    next(key, Some(value));
                }
            }
            ("*", _) => {}
            (key, value) => next(key, value.and_then(|v| at(v, key))),
        }
    }

    let mut keys = pattern.split('.');
    let root = keys.next().unwrap_or_default();
    let mut paths = Vec::new();
    expand(input.get(root), keys, &mut vec![root.into()], &mut paths);
    paths
}

fn read_segments<'a>(input: &'a Props, path: &[String]) -> Option<&'a Value> {
    let (root, tail) = path.split_first()?;
    tail.iter()
        .try_fold(input.get(root)?, |value, key| at(value, key))
}

mod literal;

#[derive(Clone, Default)]
struct ConcreteRules {
    rules: Vec<Rule>,
    display_values: Vec<(String, String)>,
    nullable: bool,
    label: Option<String>,
}

impl ConcreteRules {
    fn install(self, mut rules: FrameworkRules, key: &str) -> FrameworkRules {
        rules = rules.field(key, self.rules);
        if self.nullable {
            rules = rules.nullable(key);
        }
        if let Some(label) = self.label {
            rules = rules.label(key, label);
        }
        rules
    }
}

#[derive(Default)]
struct CompiledRules {
    fields: indexmap::IndexMap<Vec<String>, ConcreteRules>,
    labels: Vec<(String, String)>,
}

impl CompiledRules {
    fn framework(self) -> FrameworkRules {
        let mut rules = FrameworkRules::new();
        // Native dotted lookup checks the head in its schema. Register
        // unruled roots once to avoid a full alias scan on each wildcard entry.
        let mut roots = std::collections::HashSet::new();
        for path in self.fields.keys() {
            if path.len() > 1 && !self.fields.contains_key(&path[..1]) && roots.insert(&path[0]) {
                rules = rules.field(&path[0], std::iter::empty::<Rule>());
            }
        }
        for (path, field) in self.fields {
            rules = field.install(rules, &path.join("."));
        }
        for (path, label) in self.labels {
            rules = rules.label(path, label);
        }
        rules
    }

    async fn validate(mut self, data: &ParsedData<'_>) -> Result<ValidationErrors> {
        let mut display_values = std::collections::HashMap::new();
        for (path, field) in &mut self.fields {
            data.public_rules(path, &mut field.rules);
            if !field.display_values.is_empty() {
                display_values.insert(path.join("."), std::mem::take(&mut field.display_values));
            }
        }
        // Every declaration runs in the same root context, on one encoded
        // input. Restore and coalesce public error paths in validator order.
        match self.framework().validate(&data.input).await {
            Ok(()) => Ok(ValidationErrors::new()),
            Err(ValidationError::Failed(error)) => Err(error),
            Err(ValidationError::Invalid(invalid)) => {
                let mut errors = ValidationErrors::new();
                for (field, messages) in invalid.errors() {
                    let errors = errors.entry(data.public(field)).or_default();
                    for message in messages {
                        let mut message = data.public(message);
                        if let Some(values) = display_values.get(field) {
                            for (marker, value) in values {
                                message = message.replace(marker, value);
                            }
                        }
                        if !errors.contains(&message) {
                            errors.push(message);
                        }
                    }
                }
                Ok(errors)
            }
        }
    }
}

fn at<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Array(values) => values.get(array_index(key)?),
        Value::Object(object) => object.get(key),
        _ => None,
    }
}

fn array_index(key: &str) -> Option<usize> {
    let index = key.parse::<usize>().ok()?;
    (key == index.to_string()).then_some(index)
}

// Livewire selects a rule before pruning the collections traversed by it.
// A concrete wildcard key is created even when it did not exist in the input.
fn scoped_input(input: Props, pattern: &str, only: &str) -> Props {
    fn scope(value: &mut Value, path: &[(&str, &str)]) {
        let Some((&(rule, key), tail)) = path.split_first() else {
            return;
        };
        if key == "*" {
            match value {
                Value::Array(values) => values.iter_mut().for_each(|v| scope(v, tail)),
                Value::Object(values) => values.values_mut().for_each(|v| scope(v, tail)),
                _ => {}
            }
            return;
        }
        if rule == "*" {
            let selected = match value {
                Value::Object(values) => values.shift_remove(key),
                Value::Array(values) => array_index(key).and_then(|i| values.get_mut(i).map(std::mem::take)),
                _ => None,
            };
            let mut selected = selected.unwrap_or(Value::Null);
            scope(&mut selected, tail);
            *value = if key == "0" {
                Value::Array(vec![selected])
            } else {
                Value::Object(Props::from_iter([(key.to_owned(), selected)]))
            };
        } else if let Value::Array(values) = value
            && let Some(i) = array_index(key)
            && let Some(selected) = values.get_mut(i)
        {
            scope(selected, tail);
        } else {
            if !value.is_object() {
                let previous = std::mem::take(value);
                *value = Value::Object(match previous {
                    Value::Array(values) => values
                        .into_iter()
                        .enumerate()
                        .map(|(i, v)| (i.to_string(), v))
                        .collect(),
                    _ => Props::new(),
                });
            }
            if let Value::Object(values) = value {
                scope(values.entry(key).or_insert(Value::Null), tail);
            }
        }
    }

    let path: Vec<_> = pattern.split('.').zip(only.split('.')).collect();
    let mut value = Value::Object(input);
    scope(&mut value, &path);
    match value {
        Value::Object(input) => input,
        _ => Props::new(),
    }
}

// Effective, concrete rules in validator order. The flag is true for plain
// Laravel `array` or `list` rules, not parameterized array rules.
type ProjectedFields = indexmap::IndexMap<Vec<String>, bool>;

fn validated_input(input: &Props, fields: &ProjectedFields) -> Props {
    #[derive(Default)]
    struct Projection<'a> {
        selected: bool,
        children: indexmap::IndexMap<&'a str, Projection<'a>>,
    }

    impl Projection<'_> {
        fn read(&self, value: &Value) -> Option<Value> {
            if self.selected {
                return Some(value.clone());
            }
            let projected: Props = self
                .children
                .iter()
                .filter_map(|(&key, child)| child.read(at(value, key)?).map(|value| (key.to_owned(), value)))
                .collect();
            if projected.is_empty() {
                return None;
            }
            if value.is_array() && projected.keys().enumerate().all(|(i, key)| *key == i.to_string()) {
                Some(Value::Array(projected.into_values().collect()))
            } else {
                Some(Value::Object(projected))
            }
        }
    }

    // Illuminate Validator::validated skips a non-null plain array/list
    // parent only when the expanded rules contain at least one descendant.
    let parents: std::collections::HashSet<_> = fields
        .keys()
        .flat_map(|path| (1..path.len()).map(|length| &path[..length]))
        .collect();
    let mut root = Projection::default();
    for (field, prune) in fields {
        let Some(value) = read_segments(input, field) else {
            continue;
        };
        if *prune && !value.is_null() && parents.contains(field.as_slice()) {
            continue;
        }
        let mut node = &mut root;
        for key in field {
            node = node.children.entry(key).or_default();
        }
        node.selected = true;
    }
    root.children
        .into_iter()
        .filter_map(|(key, child)| child.read(input.get(key)?).map(|value| (key.to_owned(), value)))
        .collect()
}

type AfterValidation = Box<dyn FnOnce(&Props, &mut ValidationErrors) + Send>;
pub(crate) type ConfigureValidator = Box<dyn FnOnce(&mut Validator) + Send>;

/// A prepared Oxwire validator, passed to a one-shot `Cx::with_validator` callback.
///
/// ```
/// # fn custom(cx: &mut oxwire::Cx) {
/// cx.with_validator(|validator| validator.after(|input, errors| {
///     if input["title"] == "reserved" {
///         errors.entry("title".into()).or_default().push("Title is reserved.".into());
///     }
/// }));
/// # }
/// ```
#[derive(Default)]
pub struct Validator {
    after: Vec<AfterValidation>,
}

impl Validator {
    /// Run once after built-in rules and edit the resulting message bag.
    pub fn after(&mut self, callback: impl FnOnce(&Props, &mut ValidationErrors) + Send + 'static) {
        self.after.push(Box::new(callback));
    }
}

/// A component validation operation. Await it to obtain the validated values.
///
/// ```
/// # #[derive(serde::Serialize, oxwire::Rules)]
/// # struct Form { #[rules(required)] title: String }
/// async fn save(cx: &mut oxwire::Cx, form: &Form) -> oxwire::Result<()> {
///     let fields = cx.validate(form).prefix("form").await?;
///     assert!(fields.contains_key("title"));
///     Ok(())
/// }
/// ```
pub struct Validate<'a> {
    cx: &'a mut Cx,
    prefix: String,
    plans: BuildPlans<'a>,
    only: Option<String>,
    overrides: Props,
}

type Plans = Result<Vec<(String, ValidationPlan)>>;
type BuildPlans<'a> = Box<dyn FnOnce(Option<&str>, &Props) -> Plans + 'a>;

impl<'a> Validate<'a> {
    pub(crate) fn new<T: Rules>(cx: &'a mut Cx, state: &'a T, only: Option<&str>) -> Self {
        Self::builder(cx, only, move |only, overrides| {
            ValidationPlan::prepare(state, only, state.validation_rules(), overrides)
                .map(|p| vec![(String::new(), p)])
        })
    }

    pub(crate) fn component<T: crate::Component>(cx: &'a mut Cx, state: &'a T, only: Option<&str>) -> Self {
        Self::builder(cx, only, move |only, overrides| {
            state.__validation_plans(only, overrides)
        })
    }

    pub(crate) fn explicit<T: Rules>(
        cx: &'a mut Cx,
        state: &'a T,
        only: Option<&str>,
        rules: ValidationRules,
    ) -> Self {
        Self::builder(cx, only, move |only, overrides| {
            let rules = rules.with_defaults(|| state.__defaults());
            ValidationPlan::prepare(state, only, rules, overrides).map(|p| vec![(String::new(), p)])
        })
    }

    fn builder(
        cx: &'a mut Cx,
        only: Option<&str>,
        plans: impl FnOnce(Option<&str>, &Props) -> Plans + 'a,
    ) -> Self {
        Self {
            cx,
            prefix: String::new(),
            plans: Box::new(plans),
            only: only.map(str::to_owned),
            overrides: Props::new(),
        }
    }

    /// Prefix message keys with a form or property path, such as `form.title`.
    #[must_use]
    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    /// Overlay values on the validation input without changing component state.
    #[must_use]
    pub fn data_overrides(mut self, overrides: Props) -> Self {
        self.overrides = overrides;
        self
    }
}

impl<'a> IntoFuture for Validate<'a> {
    type Output = Result<Props>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send + 'a>>;

    fn into_future(self) -> Self::IntoFuture {
        let Self {
            cx,
            prefix: base_prefix,
            only,
            plans,
            overrides,
        } = self;
        let plans = plans(only.as_deref(), &overrides);
        Box::pin(async move {
            let plans = plans?;
            let has_upload_rules = cx.validation_uploads
                && base_prefix.is_empty()
                && plans.iter().any(|(scope, _)| scope.is_empty());
            if !has_upload_rules && !plans.iter().any(|(_, plan)| plan.rules.has_rules()) {
                return Err(laravel::abort_with(500, "No rules found for Oxwire validation"));
            }
            // The component configures its validator before running delegated forms.
            // A display prefix is unrelated to ownership of the root validator.
            let mut validator = Validator::default();
            if let Some((_, root)) = plans.iter().find(|(scope, _)| scope.is_empty()) {
                root.preflight()?;
                if let Some(configure) = cx.validator.take() {
                    configure(&mut validator);
                }
            }
            for (scope, plan) in &plans {
                if !scope.is_empty() {
                    plan.preflight()?;
                }
            }
            let previous = if only.is_none() && !base_prefix.is_empty() {
                #[cfg(feature = "testing")]
                let rules = std::mem::take(&mut cx.failed_rules);
                let errors = cx.take_errors();
                Some((
                    errors,
                    #[cfg(feature = "testing")]
                    rules,
                ))
            } else {
                None
            };
            if only.is_none() {
                cx.reset_validation();
            }
            let preserved = only
                .as_ref()
                .map(|field| preserve_only_errors(cx, &base_prefix, field));
            let mut validated = Props::new();
            let mut valid = true;
            for (i, (scope, plan)) in plans.into_iter().enumerate() {
                let prefix = qualified(&base_prefix, &scope);
                let is_root = scope.is_empty();
                let mut after = if is_root {
                    std::mem::take(&mut validator)
                } else {
                    Validator::default()
                };
                let form_errors = (is_root && i > 0).then(|| cx.take_errors());
                let (passed, data) = plan.run(cx, &prefix, &mut after).await?;
                if let Some(errors) = form_errors {
                    append_errors(cx, errors);
                }
                valid &= passed;
                validated.extend(data);
            }
            if let Some(errors) = preserved {
                append_errors(cx, errors);
            }
            if valid {
                if let Some(previous) = previous {
                    cx.put_errors(previous.0);
                    #[cfg(feature = "testing")]
                    {
                        cx.failed_rules = previous.1;
                    }
                    cx.reset_validation_scope(&base_prefix);
                }
                Ok(validated)
            } else {
                Err(laravel::Error::new(422, Rejected))
            }
        })
    }
}

/// A rule plan with an owned snapshot of the containing struct.
#[doc(hidden)]
pub struct ValidationPlan {
    rules: ValidationRules,
    only: Option<String>,
    input: Props,
}

impl ValidationPlan {
    fn prepare<T: Rules>(
        state: &T,
        only: Option<&str>,
        rules: ValidationRules,
        overrides: &Props,
    ) -> Result<Self> {
        let mut plan = Self::from_rules(state, only, rules)?;
        plan.input.extend(overrides.clone());
        state.__prepare(&mut plan.input);
        Ok(plan)
    }

    pub fn without_rules<T: Serialize>(state: &T, only: Option<&str>, overrides: &Props) -> Result<Self> {
        let mut plan = Self::from_rules(state, only, ValidationRules::new())?;
        plan.input.extend(overrides.clone());
        Ok(plan)
    }

    fn from_rules<T: Serialize>(state: &T, only: Option<&str>, rules: ValidationRules) -> Result<Self> {
        let input = match crate::component::action_value(state)? {
            Value::Object(input) => input,
            Value::Null if !rules.has_rules() => Props::new(),
            _ => return Err(laravel::abort_with(500, "Oxwire validation requires an object")),
        };
        Ok(Self {
            rules,
            only: only.map(str::to_owned),
            input,
        })
    }

    pub async fn apply(self, cx: &mut Cx, form: Option<&str>) -> Result<()> {
        self.preflight()?;
        let prefix = form.unwrap_or_default();
        let preserved = self
            .only
            .as_ref()
            .map(|field| preserve_only_errors(cx, prefix, field));
        let mut validator = Validator::default();
        if form.is_none()
            && let Some(configure) = cx.validator.take()
        {
            configure(&mut validator);
        }
        let result = self.run(cx, prefix, &mut validator).await;
        if let Some(errors) = preserved {
            append_errors(cx, errors);
        }
        if result?.0 {
            Ok(())
        } else {
            Err(laravel::Error::new(422, Rejected))
        }
    }

    fn preflight(&self) -> Result<()> {
        if let Some(field) = self.rules.fields.iter().find(|(path, rules)| {
            !rules.rules.is_empty() && !self.input.contains_key(&literal::root_property(path))
        }) {
            return Err(laravel::abort_with(
                500,
                format!("No property found for validation: [{}]", field.0),
            ));
        }
        Ok(())
    }

    async fn run(mut self, cx: &mut Cx, prefix: &str, validator: &mut Validator) -> Result<(bool, Props)> {
        if let Some(only) = self.only.as_deref()
            && let Some((pattern, _)) = self
                .rules
                .fields
                .iter()
                .find(|(pattern, field)| !field.rules.is_empty() && matches_selector(pattern, only))
        {
            self.input = scoped_input(self.input, pattern, only);
        }
        let data = ParsedData::new(&self.input);
        let (rules, fields) = self.rules.compile(&data, self.only.as_deref(), false);
        let mut errors = rules.validate(&data).await?;
        #[cfg(feature = "testing")]
        if cx.testing && !errors.is_empty() {
            let (tagged, _) = self.rules.compile(&data, self.only.as_deref(), true);
            if let Ok(tags) = tagged.validate(&data).await {
                for (field, names) in tags {
                    cx.failed_rules
                        .entry(qualified(prefix, &field))
                        .or_default()
                        .extend(names);
                }
            }
        }
        for callback in std::mem::take(&mut validator.after) {
            callback(&self.input, &mut errors);
        }
        let valid = errors.is_empty();
        for (field, messages) in errors {
            for message in messages {
                cx.add_error(qualified(prefix, &field), message);
            }
        }
        let upload_valid =
            crate::upload::validate_metadata(cx, &self.input, self.only.as_deref(), prefix).await?;
        Ok((
            valid && upload_valid,
            data.restore(validated_input(&data.input, &fields)),
        ))
    }
}

fn preserve_only_errors(cx: &mut Cx, prefix: &str, selector: &str) -> ValidationErrors {
    // Livewire builds a new MessageBag from errorBagExcept using the raw
    // selector, even when it selected no rules. Its constructor deduplicates
    // messages before either resetting the bag or merging it into a failure.
    cx.reset_error_bag(&[&qualified(prefix, selector)]);
    let mut errors = cx.take_errors();
    for messages in errors.values_mut().filter(|messages| messages.len() > 1) {
        let unique: indexmap::IndexSet<_> = std::mem::take(messages).into_iter().collect();
        messages.extend(unique);
    }
    errors
}

fn append_errors(cx: &mut Cx, errors: ValidationErrors) {
    // MessageBag::merge appends old entries after new ones, including
    // repeated messages for the same key.
    let mut merged = cx.take_errors();
    for (field, messages) in errors {
        merged.entry(field).or_default().extend(messages);
    }
    cx.put_errors(merged);
}

fn qualified(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.into()
    } else if name.is_empty() {
        prefix.into()
    } else {
        format!("{prefix}.{name}")
    }
}

/// Optional rules dispatch from a generated component for a concrete field type.
#[doc(hidden)]
pub struct RulesTarget<'a, T>(pub &'a T);

impl<T: Rules> RulesTarget<'_, T> {
    pub fn triggers_live(self, field: &str) -> bool {
        self.0.validation_rules().live_for(field)
    }

    pub fn live(self, field: Option<&str>, all: bool) -> Result<Option<ValidationPlan>> {
        let rules = self.0.validation_rules();
        if !rules.has_rules() || (!all && !field.is_some_and(|path| rules.live_for(path))) {
            return Ok(None);
        }
        Ok(Some(ValidationPlan::prepare(
            self.0,
            field,
            rules,
            &Props::new(),
        )?))
    }
    pub fn manual(self, field: Option<&str>, overrides: &Props) -> Result<Option<ValidationPlan>> {
        Ok(Some(ValidationPlan::prepare(
            self.0,
            field,
            self.0.validation_rules(),
            overrides,
        )?))
    }
}

/// No rules by default, including on an ordinary Wire field.
#[doc(hidden)]
pub trait NoRules {
    fn triggers_live(self, field: &str) -> bool;
    fn live(self, field: Option<&str>, all: bool) -> Result<Option<ValidationPlan>>;
    fn manual(self, field: Option<&str>, overrides: &Props) -> Result<Option<ValidationPlan>>;
}

impl<T> NoRules for RulesTarget<'_, T> {
    fn triggers_live(self, _: &str) -> bool {
        false
    }

    fn live(self, _: Option<&str>, _: bool) -> Result<Option<ValidationPlan>> {
        Ok(None)
    }
    fn manual(self, _: Option<&str>, _: &Props) -> Result<Option<ValidationPlan>> {
        Ok(None)
    }
}

#[derive(Debug)]
pub(crate) struct Rejected;

impl std::fmt::Display for Rejected {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Oxwire component validation failed")
    }
}

impl std::error::Error for Rejected {}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn projections_never_copy_unvalidated_siblings_from_list_parents() {
        let input = Props::from_iter([(
            "items".into(),
            json!([
                {"name": "First", "extra": true},
                {"name": "Second", "extra": true},
            ]),
        )]);
        let child = [("required", Rule::required())];
        let parent = [("list", Rule::list())];
        for rules in [
            ValidationRules::new()
                .field("items.*.name", child.clone())
                .field("items", parent.clone()),
            ValidationRules::new()
                .field("items", parent)
                .field("items.*.name", child),
        ] {
            let data = ParsedData::new(&input);
            let (_, fields) = rules.compile(&data, None, false);
            assert_eq!(
                json!(data.restore(validated_input(&data.input, &fields))),
                json!({
                    "items": [{"name": "First"}, {"name": "Second"}],
                })
            );
        }
        // A parent-only check doesn't select the descendant rule.
        let rules = ValidationRules::new()
            .field("items", [("list", Rule::list())])
            .field("items.*.name", [("required", Rule::required())]);
        let data = ParsedData::new(&input);
        let (_, fields) = rules.compile(&data, Some("items"), false);
        assert_eq!(data.restore(validated_input(&data.input, &fields)), input);

        let rules = ValidationRules::new()
            .field("items", [("list", Rule::list())])
            .field("items.*.details.*.name", [("required", Rule::required())]);
        let data = ParsedData::new(&input);
        let (_, fields) = rules.compile(&data, None, false);
        assert_eq!(data.restore(validated_input(&data.input, &fields)), input);
    }

    #[tokio::test]
    async fn dotted_wildcard_keys_are_projected_and_actually_validated() {
        let input = Props::from_iter([(
            "items".into(),
            json!({
                "a.b": {"name": "longer", "extra": true},
                "a": {"b": {"name": "ok"}},
            }),
        )]);
        let rules = ValidationRules::new()
            .field(
                "items",
                [("array", Rule::required_keys(std::iter::empty::<&str>()))],
            )
            .field("items.*.name", [("max", Rule::max_length(4))])
            .messages(BTreeMap::from([(
                "items.a.b.name.max".into(),
                "Too long.".into(),
            )]));
        let data = ParsedData::new(&input);
        let (compiled, fields) = rules.compile(&data, None, false);
        let errors = compiled
            .validate(&data)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        let messages = &errors["items.a.b.name"];
        assert_eq!(messages, &["Too long."]);
        assert_eq!(
            json!(data.restore(validated_input(&data.input, &fields))),
            json!({"items": {"a.b": {"name": "longer"}}})
        );
    }

    #[tokio::test]
    async fn literal_paths_reach_rules_with_original_input_and_public_names() {
        use laravel::validation::{Field, RuleError, ValidationRule};
        use std::sync::{Arc, Mutex};

        struct Observe(Arc<Mutex<Vec<String>>>);
        impl ValidationRule for Observe {
            async fn validate(&self, field: &Field<'_>) -> std::result::Result<(), RuleError> {
                self.0
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .push(field.name.to_owned());
                assert_eq!(
                    field.input.keys().map(String::as_str).collect::<Vec<_>>(),
                    ["items", "account"],
                );
                assert_eq!(field.input["account"].as_str(), Some("main"));
                assert_eq!(field.value.and_then(|value| value.as_str()), Some("actual"));
                Err(field.reject("Rejected :attribute."))
            }
        }

        let input = Props::from_iter([
            (
                "items".into(),
                json!({"a.b": {"name": "actual"}, "a": {"b": {"name": "decoy"}}}),
            ),
            ("account".into(), json!("main")),
        ]);
        let observed = Arc::new(Mutex::new(Vec::new()));
        let rules = ValidationRules::new()
            .field(
                "items.*.name",
                [("observe", Rule::custom(Observe(observed.clone())))],
            )
            .field("items.*.missing", [("required", Rule::required())])
            .message("items.a.b.name.observe", "Check :attribute.");
        let data = ParsedData::new(&input);
        let (compiled, _) = rules.compile(&data, None, false);
        let errors = compiled
            .validate(&data)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(
            *observed.lock().unwrap_or_else(|error| error.into_inner()),
            ["items.a.b.name"],
        );
        assert_eq!(errors["items.a.b.name"], ["Check items.a.b.name."]);
        assert!(errors.contains_key("items.a.b.missing"));
        assert!(errors.keys().all(|key| !key.contains("__oxwire")));
    }

    #[tokio::test]
    async fn literal_paths_select_nested_keys_without_reading_decoys() -> Result<()> {
        let input = Props::from_iter([(
            "groups".into(),
            json!([{
                "a.b": [{"items": {"c.d": "bad", "c": {"d": {"missing": "decoy"}}}}],
                "a": {"b": [{"items": {"c.d": "decoy"}}]},
            }]),
        )]);
        let rules = ValidationRules::new()
            .field("groups.*.*.*.items.*", [("min", Rule::min_length(4))])
            .field(
                "groups.*.*.*.items.*.missing",
                [("required", Rule::required()), ("present", Rule::present())],
            );
        let data = ParsedData::new(&input);
        let (compiled, _) = rules.compile(&data, None, false);
        let errors = compiled.validate(&data).await?;

        assert_eq!(
            errors["groups.0.a.b.0.items.c.d"],
            ["The groups.0.a.b.0.items.c.d field must be at least 4 characters."]
        );
        assert_eq!(
            errors["groups.0.a.b.0.items.c.d.missing"],
            ["The groups.0.a.b.0.items.c.d.missing field is required."]
        );
        assert_eq!(
            errors["groups.0.a.b.0.items.c.missing"],
            ["The groups.0.a.b.0.items.c.missing field is required."]
        );
        assert_eq!(errors.len(), 4);
        Ok(())
    }

    #[tokio::test]
    async fn literal_wildcard_validation_matches_laravel_and_livewire() -> Result<()> {
        use laravel::validation::{Field, InputObject, InputValue, PasswordRule, RuleError, ValidationRule};
        use std::sync::{Arc, Mutex};

        #[derive(Clone)]
        struct Observe {
            trace: Arc<Mutex<Vec<Value>>>,
            original: Arc<(Value, InputObject)>,
            reject: bool,
        }

        impl ValidationRule for Observe {
            async fn validate(&self, field: &Field<'_>) -> std::result::Result<(), RuleError> {
                assert_eq!(field.input, &self.original.1);
                self.trace
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .push(json!([
                        field.name,
                        field.value.and_then(InputValue::as_str),
                        self.original.0
                    ]));
                if self.reject {
                    Err(field.reject("Check :attribute."))
                } else {
                    Ok(())
                }
            }
        }

        #[derive(Serialize)]
        struct State {
            items: Value,
            account: &'static str,
        }

        impl Rules for State {
            fn definitions() -> ValidationRules {
                ValidationRules::new()
            }
        }

        let oracle: Value = serde_json::from_str(include_str!(
            "../../../conformance/native/literal-validation/wildcards.json"
        ))
        .unwrap_or_else(|error| panic!("{error}"));
        for (case, valid) in [("invalid", false), ("valid", true)] {
            let item = json!({
                "name": if valid { "valid" } else { "abc" },
                "password": if valid { "Good123!" } else { "abc" },
                "extra": true,
            });
            let state = State {
                items: json!({"a.b": item, "plain": item}),
                account: "main",
            };
            let data = json!(&state);
            let InputValue::Object(input) = InputValue::from(data.clone()) else {
                panic!("expected object");
            };
            let original = Arc::new((data, input));
            let trace = Arc::new(Mutex::new(Vec::new()));
            let after = Arc::new(Mutex::new(Value::Null));
            let rules = ValidationRules::new()
                .field(
                    "account",
                    [(
                        "observe",
                        Rule::custom(Observe {
                            trace: trace.clone(),
                            original: original.clone(),
                            reject: false,
                        }),
                    )],
                )
                .field(
                    "items",
                    [("array", Rule::required_keys(std::iter::empty::<&str>()))],
                )
                .field(
                    "items.*.name",
                    [
                        (
                            "observe",
                            Rule::custom(Observe {
                                trace: trace.clone(),
                                original: original.clone(),
                                reject: !valid,
                            }),
                        ),
                        ("min", Rule::min_length(if valid { 4 } else { 5 })),
                        ("max", Rule::max_length(if valid { 6 } else { 2 })),
                    ],
                )
                .field(
                    "items.*.password",
                    [("password", Rule::from(PasswordRule::min(8).symbols().numbers()))],
                )
                .message("items.a.b.name.max", "Shorten :attribute to :max characters.")
                .message("items.*.name.max", "Shorten :attribute to :max characters.")
                .attribute("items.*.name", "item name")
                .attribute("items.*.password", "item password");
            let request =
                laravel::http::Request::from_http(axum::http::Request::new(axum::body::Body::empty()));
            let mut cx = Cx::new(request, String::new(), false);
            let hook = after.clone();
            cx.with_validator(|validator| {
                validator.after(move |data, errors| {
                    *hook.lock().unwrap_or_else(|error| error.into_inner()) = json!([data, errors]);
                });
            });
            let result = cx.validate_with(&state, rules).prefix("form").await;
            let validated = if valid {
                result?
            } else {
                assert!(result.is_err());
                Props::new()
            };
            let errors: ValidationErrors = cx
                .get_error_bag()
                .iter()
                .map(|(key, messages)| {
                    let field = key
                        .strip_prefix("form.")
                        .unwrap_or_else(|| panic!("missing form prefix: {key}"));
                    (field.to_owned(), messages.clone())
                })
                .collect();
            assert_eq!(
                json!({
                    "validated": validated,
                    "rules": *trace.lock().unwrap_or_else(|error| error.into_inner()),
                    "hook": *after.lock().unwrap_or_else(|error| error.into_inner()),
                    "errors": errors,
                }),
                oracle[case],
                "{case} case"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn literal_wildcard_validation_matches_laravel_for_dependencies_and_scale() -> Result<()> {
        use laravel::validation::{Field, InputValue, RuleError, ValidationRule};
        use std::sync::{Arc, Mutex};

        struct Observe(Arc<Mutex<Vec<Value>>>);

        impl ValidationRule for Observe {
            async fn validate(&self, field: &Field<'_>) -> std::result::Result<(), RuleError> {
                self.0
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .push(json!([
                        field.name,
                        field.value.and_then(InputValue::as_str),
                        field.get("account").and_then(InputValue::as_str),
                        field.get("items.a.b.flag").and_then(InputValue::as_str),
                        field.get("\0").map(|_| true),
                    ]));
                Ok(())
            }
        }

        let oracle: Value = serde_json::from_str(include_str!(
            "../../../conformance/native/literal-validation/wildcards.json"
        ))
        .unwrap_or_else(|error| panic!("{error}"));
        let input = Props::from_iter([
            ("account".into(), json!("main")),
            ("confirm".into(), json!("wrong")),
            (
                "items".into(),
                json!({
                    "a.b": {"name": "abc", "flag": "go"},
                    "a": {"b": {"name": "z", "flag": "nested"}},
                }),
            ),
            (
                "groups".into(),
                json!({
                    "north.east.zone": {"items": {"a.b.c": {"flag": "go"}, "plain": {"flag": "go"}}},
                    "plain": {"items": {"x.y": {"flag": "go"}}},
                }),
            ),
        ]);
        let lookups = Arc::new(Mutex::new(Vec::new()));
        let rules = ValidationRules::new()
            .field("account", [("required", Rule::required())])
            .field(
                "items.*.name",
                [
                    ("min", Rule::min_length(4)),
                    ("observe", Rule::custom(Observe(lookups.clone()))),
                ],
            )
            .field("items.a.b.name", [("max", Rule::max_length(0))])
            .field_with_paths("items.a.b.name", "required_with", |path| {
                Rule::required_with([path(r"items.a\.b.flag")])
            })
            .field_with_paths("items.a.b.literal_required", "required_if", |path| {
                Rule::required_if(path(r"items.a\.b.flag"), "go")
            })
            .field(
                r"items.a\.b.nested_required",
                [("required_with", Rule::required_with(["items.a.b.flag"]))],
            )
            .field("confirm", [("same", Rule::same("account"))])
            .field(
                "groups.*.items.*.name",
                [("required_if", Rule::required_if("account", "main"))],
            )
            .field_with_paths("groups.*.items.*.details", "required_with", |path| {
                Rule::required_with([path("groups.*.items.*.flag")])
            })
            .field(
                "groups.*.items.*.flag",
                [("observe", Rule::custom(Observe(lookups.clone())))],
            )
            .message(
                "items.a.b.literal_required.required_if",
                ":attribute depends on :other.",
            )
            .message(
                "items.a.b.nested_required.required_with",
                ":attribute depends on :values.",
            )
            .message("confirm.same", ":attribute must match :other.")
            .message("required_if", ":attribute is required when :other is :value.")
            .message("required_with", ":attribute is required with :values.")
            .attribute("account", "Account code")
            .attribute("items.a.b.flag", "Item flag")
            .attribute("items.a.b.name", "Item name")
            .attribute("items.a.b.literal_required", "Nested name")
            .attribute("items.a.b.nested_required", "Literal name")
            .attribute("groups.north.east.zone.items.a.b.c.name", "Dotted name")
            .attribute("groups.*.items.*.name", "Group item name");
        let data = ParsedData::new(&input);
        let (compiled, _) = rules.compile(&data, None, false);
        let errors = compiled.validate(&data).await?;
        assert_eq!(
            json!({
                "lookups": *lookups.lock().unwrap_or_else(|error| error.into_inner()),
                "errors": errors.into_iter().collect::<Vec<_>>(),
            }),
            oracle["dependencies"],
        );

        for (case, wildcard_first) in [("wildcard_first", true), ("explicit_first", false)] {
            let input = Props::from_iter([("items".into(), json!({"plain": "abc", "a.b": "abc"}))]);
            let wildcard = |rules: ValidationRules| rules.field("items.*", [("min", Rule::min_length(4))]);
            let explicit =
                |rules: ValidationRules| rules.field("items.plain", [("max", Rule::max_length(2))]);
            let rules = if wildcard_first {
                explicit(wildcard(ValidationRules::new()))
            } else {
                wildcard(explicit(ValidationRules::new()))
            }
            .message("items.*.min", "First wildcard message for :attribute.")
            .message("items.plain.min", "Later message for :attribute.")
            .message("items.a.b.min", "Literal message for :attribute.")
            .attribute("items.*", "Wildcard label")
            .attribute("items.plain", "Exact label");
            let data = ParsedData::new(&input);
            let (compiled, _) = rules.compile(&data, None, false);
            let errors = compiled.validate(&data).await?;
            assert_eq!(json!(errors), oracle["same_encoded_path"][case]);
        }

        let groups = (0..512)
            .map(|i| {
                (
                    format!("group.{i}"),
                    json!({format!("item.{i}.leaf"): {"name": "valid", "extra": true}}),
                )
            })
            .collect();
        let input = Props::from_iter([("groups".into(), Value::Object(groups))]);
        let rules = ValidationRules::new()
            .field(
                "groups",
                [("array", Rule::required_keys(std::iter::empty::<&str>()))],
            )
            .field("groups.*.*.name", [("min", Rule::min_length(4))]);
        let data = ParsedData::new(&input);
        let (compiled, fields) = rules.compile(&data, None, false);
        assert!(compiled.validate(&data).await?.is_empty());
        let projected = data.restore(validated_input(&data.input, &fields));
        let groups = projected["groups"]
            .as_object()
            .unwrap_or_else(|| panic!("expected groups"));
        assert_eq!(
            json!([groups.len(), groups["group.0"], groups["group.511"]]),
            oracle["many"]
        );
        Ok(())
    }

    #[test]
    fn scoped_input_materializes_missing_keys_and_preserves_cross_field_data() {
        let input = Props::from_iter([
            (
                "items".into(),
                json!([{"name":"first"}, {"name":"second","email":"a@example.test"}]),
            ),
            ("account".into(), json!("main")),
        ]);
        let rule = "items.*.name";
        let scoped = scoped_input(input.clone(), rule, "items.1.name");
        assert_eq!(
            json!(scoped),
            json!({
                "items": {"1": {"name": "second", "email": "a@example.test"}},
                "account": "main",
            })
        );
        let missing = scoped_input(input.clone(), rule, "items.3.name");
        assert_eq!(
            json!(missing),
            json!({"items": {"3": {"name": null}}, "account": "main"})
        );
        let all = scoped_input(input.clone(), rule, rule);
        assert_eq!(all, input);
    }
}

#[cfg(test)]
mod round7;
