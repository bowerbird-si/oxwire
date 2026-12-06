use std::{
    collections::BTreeMap,
    future::{Future, IntoFuture},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use laravel::validation::{
    Field, InputObject, InputValue, Rule, RuleError, Rules as FrameworkRules, ValidationError, ValidationRule,
};
use serde::Serialize;
use serde_json::Value;

use crate::{__adapter::Props, Cx, Result};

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
        Self::definitions().compile(&Props::new(), None, false).0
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

#[derive(Default)]
struct FieldRules {
    rules: Vec<(String, Rule)>,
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
    messages: BTreeMap<String, String>,
    attributes: BTreeMap<String, String>,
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
        self.field_mut(path.into())
            .rules
            .extend(rules.into_iter().map(|(name, rule)| (name.into(), rule)));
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
        input: &Props,
        only: Option<&str>,
        tagged: bool,
    ) -> (FrameworkRules, ProjectedFields, LiteralFields) {
        let mut rules = FrameworkRules::new();
        let mut fields = ProjectedFields::new();
        let mut literals = LiteralFields::default();
        let mut original = None;
        let mut stopped = BTreeMap::<String, Arc<AtomicBool>>::new();
        for (pattern, field) in &self.fields {
            if field.rules.is_empty() || only.is_some_and(|path| !matches_path(pattern, path)) {
                continue;
            }
            for segments in concrete_fields(input, pattern) {
                if only.is_some_and(|only| !matches_segments(only, &segments)) {
                    continue;
                }
                let path = segments.join(".");
                let literal = segments.iter().any(|key| key.contains('.'));
                let target = if literal {
                    literals.alias(input, &self.fields, &segments)
                } else {
                    path.clone()
                };
                let validation = field.rules.iter().map(|(name, rule)| {
                    let message = if tagged {
                        Some(name.as_str())
                    } else {
                        let lookup = format!("{path}.{name}");
                        self.messages
                            .get(&lookup)
                            .map(String::as_str)
                            .or_else(|| {
                                let mut keys = segments.clone();
                                keys.push(name.clone());
                                lookup_pattern(&self.messages, &lookup, &keys)
                            })
                            .or_else(|| self.messages.get(name).map(String::as_str))
                    };
                    let rule = message.map_or_else(|| rule.clone(), |message| rule.clone().message(message));
                    if !literal {
                        return rule;
                    }
                    // Leave the framework's lookup path and confirmation key
                    // intact. Only the rule-facing name and input are adapted.
                    let original = original.get_or_insert_with(|| {
                        let InputValue::Object(input) = InputValue::from(Value::Object(input.clone())) else {
                            unreachable!("object input stays an object")
                        };
                        Arc::new(input)
                    });
                    Rule::custom(PublicField {
                        rule,
                        path: path.clone(),
                        original: original.clone(),
                        stopped: stopped.entry(target.clone()).or_default().clone(),
                        presence: matches!(
                            name.as_str(),
                            "required" | "present" | "accepted" | "declined" | "missing" | "prohibited"
                        ) || name.starts_with("required_")
                            || name.starts_with("present_")
                            || name.starts_with("missing_")
                            || name.starts_with("prohibited_")
                            || name.starts_with("accepted_")
                            || name.starts_with("declined_"),
                    })
                });
                if literal && field.rules.iter().any(|(name, _)| name == "bail") {
                    rules = rules.field(&target, [Rule::bail()]);
                }
                rules = rules.field(&target, validation);
                if let Some(label) = lookup_pattern(&self.attributes, &path, &segments) {
                    rules = rules.label(&target, label);
                } else if literal {
                    rules = rules.label(&target, &path);
                }
                if field.nullable {
                    rules = rules.nullable(&target);
                }
                let prune = field
                    .rules
                    .iter()
                    .any(|(name, _)| matches!(name.as_str(), "array" | "list"));
                *fields.entry(segments).or_default() |= prune;
            }
        }
        (rules, fields, literals)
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

fn lookup_pattern<'a>(map: &'a BTreeMap<String, String>, key: &str, segments: &[String]) -> Option<&'a str> {
    map.get(key)
        .or_else(|| {
            map.iter()
                .find(|(pattern, _)| matches_segments(pattern, segments))
                .map(|(_, value)| value)
        })
        .map(String::as_str)
}

fn matches_path(pattern: &str, path: &str) -> bool {
    matches_keys(pattern, path.split('.'))
}

fn matches_segments(pattern: &str, path: &[String]) -> bool {
    matches_keys(pattern, path.iter().map(String::as_str))
}

fn matches_keys<'a>(pattern: &str, mut keys: impl Iterator<Item = &'a str>) -> bool {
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

// Laravel for Rust only accepts dot-delimited field paths. Give each
// literal-dot path an unambiguous validator alias without renaming any
// input keys (parent rules must still see the original data). A rule
// adapter restores the public field identity without changing lookup semantics.
#[derive(Default)]
struct LiteralFields(indexmap::IndexMap<Vec<String>, String>);

impl LiteralFields {
    fn alias(&mut self, input: &Props, declarations: &[(String, FieldRules)], path: &[String]) -> String {
        if let Some(alias) = self.0.get(path) {
            return alias.clone();
        }
        let mut alias = format!("__oxwire_literal_{}", self.0.len());
        while [&alias, &format!("{alias}_confirmation")].iter().any(|name| {
            input.contains_key(name.as_str())
                || declarations
                    .iter()
                    .any(|(field, _)| field.split('.').next() == Some(name.as_str()))
        }) {
            alias.push('_');
        }
        self.0.insert(path.to_vec(), alias.clone());
        alias
    }

    fn input<'a>(&self, input: &'a Props) -> std::borrow::Cow<'a, Props> {
        if self.0.is_empty() {
            return std::borrow::Cow::Borrowed(input);
        }
        let mut mapped = input.clone();
        for (path, alias) in &self.0 {
            if let Some(value) = read_segments(input, path) {
                mapped.insert(alias.clone(), value.clone());
            }
            let mut confirmation = path.clone();
            if let Some(key) = confirmation.last_mut() {
                key.push_str("_confirmation");
            }
            if let Some(value) = read_segments(input, &confirmation) {
                mapped.insert(format!("{alias}_confirmation"), value.clone());
            }
        }
        std::borrow::Cow::Owned(mapped)
    }

    fn display_path(&self, field: &str) -> String {
        self.0
            .iter()
            .find(|(_, alias)| alias.as_str() == field)
            .map_or_else(|| field.to_owned(), |(path, _)| path.join("."))
    }
}

struct PublicField {
    rule: Rule,
    path: String,
    original: Arc<InputObject>,
    stopped: Arc<AtomicBool>,
    presence: bool,
}

impl ValidationRule for PublicField {
    fn implicit(&self) -> bool {
        self.rule.implicit()
    }

    async fn validate(&self, field: &Field<'_>) -> std::result::Result<(), RuleError> {
        if self.stopped.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut field = *field;
        field.name = &self.path;
        field.input = &self.original;
        let result = self.rule.validate(&field).await;
        if matches!(result, Err(RuleError::Invalid(_))) && self.presence && self.implicit() {
            self.stopped.store(true, Ordering::Relaxed);
        }
        result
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
            let preserved = only.as_ref().map(|field| {
                cx.reset_error_bag(&[&qualified(&base_prefix, field)]);
                cx.take_errors()
            });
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
        let preserved = self.only.as_ref().map(|field| {
            cx.reset_error_bag(&[&qualified(prefix, field)]);
            cx.take_errors()
        });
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
            !rules.rules.is_empty()
                && !self
                    .input
                    .contains_key(path.split('.').next().unwrap_or_default())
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
                .find(|(pattern, field)| !field.rules.is_empty() && matches_path(pattern, only))
        {
            self.input = scoped_input(self.input, pattern, only);
        }
        let (rules, fields, literals) = self.rules.compile(&self.input, self.only.as_deref(), false);
        let input = literals.input(&self.input);
        let mut errors = match rules.validate(&input).await {
            Ok(()) => ValidationErrors::new(),
            Err(ValidationError::Failed(error)) => return Err(error),
            Err(ValidationError::Invalid(errors)) => {
                let mut mapped = ValidationErrors::new();
                for (field, messages) in errors.errors() {
                    mapped
                        .entry(literals.display_path(field))
                        .or_default()
                        .extend(messages.iter().cloned());
                }
                mapped
            }
        };
        #[cfg(feature = "testing")]
        if cx.testing && !errors.is_empty() {
            let (tagged, _, _) = self.rules.compile(&self.input, self.only.as_deref(), true);
            if let Err(ValidationError::Invalid(tags)) = tagged.validate(&input).await {
                for (field, names) in tags.errors() {
                    cx.failed_rules
                        .entry(qualified(prefix, &literals.display_path(field)))
                        .or_default()
                        .extend(names.iter().cloned());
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
        Ok((valid && upload_valid, validated_input(&self.input, &fields)))
    }
}

fn append_errors(cx: &mut Cx, errors: ValidationErrors) {
    for (field, messages) in errors {
        for message in messages {
            cx.add_error(field.clone(), message);
        }
    }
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
            let (_, fields, _) = rules.compile(&input, None, false);
            assert_eq!(
                json!(validated_input(&input, &fields)),
                json!({
                    "items": [{"name": "First"}, {"name": "Second"}],
                })
            );
        }
        // A parent-only check doesn't select the descendant rule.
        let rules = ValidationRules::new()
            .field("items", [("list", Rule::list())])
            .field("items.*.name", [("required", Rule::required())]);
        let (_, fields, _) = rules.compile(&input, Some("items"), false);
        assert_eq!(validated_input(&input, &fields), input);

        let rules = ValidationRules::new()
            .field("items", [("list", Rule::list())])
            .field("items.*.details.*.name", [("required", Rule::required())]);
        let (_, fields, _) = rules.compile(&input, None, false);
        assert_eq!(validated_input(&input, &fields), input);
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
            .messages(BTreeMap::from([("items.*.name.max".into(), "Too long.".into())]));
        let (compiled, fields, literals) = rules.compile(&input, None, false);
        let Err(ValidationError::Invalid(errors)) = compiled.validate(&literals.input(&input)).await else {
            panic!("literal key skipped validation");
        };
        let (name, messages) = errors
            .errors()
            .iter()
            .next()
            .unwrap_or_else(|| panic!("missing error"));
        assert_eq!(literals.display_path(name), "items.a.b.name");
        assert_eq!(messages, &["Too long."]);
        assert_eq!(
            json!(validated_input(&input, &fields)),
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
            .message("items.*.name.observe", "Check :attribute.");
        let (compiled, _, literals) = rules.compile(&input, None, false);
        let Err(ValidationError::Invalid(errors)) = compiled.validate(&literals.input(&input)).await else {
            panic!("literal rule did not reject the field");
        };
        let errors: ValidationErrors = errors
            .errors()
            .iter()
            .map(|(field, messages)| (literals.display_path(field), messages.clone()))
            .collect();
        assert_eq!(
            *observed.lock().unwrap_or_else(|error| error.into_inner()),
            ["items.a.b.name"],
        );
        assert_eq!(errors["items.a.b.name"], ["Check items.a.b.name."]);
        assert!(errors.contains_key("items.a.b.missing"));
        assert!(errors.keys().all(|key| !key.contains("__oxwire")));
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
