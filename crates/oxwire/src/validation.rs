use std::{
    collections::BTreeMap,
    future::{Future, IntoFuture},
    pin::Pin,
};

use laravel::validation::{Rule, Rules as FrameworkRules, ValidationError};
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
        Self::__definitions().compile(&Props::new(), None, false, false).0
    }

    /// Build rules for this instance, including any runtime declarations.
    fn validation_rules(&self) -> ValidationRules {
        Self::__definitions()
    }

    #[doc(hidden)]
    fn __prepare(&self, _: &mut Props) {}

    #[doc(hidden)]
    fn __definitions() -> ValidationRules;
}

impl<T: Rules> Rules for Option<T> {
    fn __definitions() -> ValidationRules {
        T::__definitions()
    }
    fn validation_rules(&self) -> ValidationRules {
        self.as_ref()
            .map_or_else(ValidationRules::new, Rules::validation_rules)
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
    pub fn prepare(self, input: &mut Props) {
        self.0.prepare_for_validation(input);
    }
}

#[doc(hidden)]
pub trait NoValidationHooks {
    fn rules(self) -> ValidationRules;
    fn prepare(self, input: &mut Props);
}

impl<T> NoValidationHooks for ValidationTarget<'_, T> {
    fn rules(self) -> ValidationRules {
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

    /// Revalidate this field when a matching browser path changes.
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
        live_only: bool,
        tagged: bool,
    ) -> (FrameworkRules, Vec<String>) {
        let mut rules = FrameworkRules::new();
        let mut fields = Vec::new();
        let live_targets: Vec<_> = self
            .fields
            .iter()
            .filter(|(_, field)| field.live)
            .map(|(pat, _)| pat.as_str())
            .collect();
        for (pattern, field) in &self.fields {
            if field.rules.is_empty() {
                continue;
            }
            let paths = concrete_fields(input, pattern);
            for path in paths {
                if only.is_some_and(|only| !matches_path(only, &path))
                    || (live_only && !live_targets.iter().any(|target| matches_path(target, &path)))
                {
                    continue;
                }
                rules = rules.field(
                    &path,
                    field.rules.iter().map(|(name, rule)| {
                        if tagged {
                            return rule.clone().message(name);
                        }
                        let lookup = format!("{path}.{name}");
                        match lookup_pattern(&self.messages, &lookup)
                            .or_else(|| self.messages.get(name).map(String::as_str))
                        {
                            Some(message) => rule.clone().message(message),
                            None => rule.clone(),
                        }
                    }),
                );
                if let Some(label) = lookup_pattern(&self.attributes, &path) {
                    rules = rules.label(&path, label);
                }
                if field.nullable {
                    rules = rules.nullable(&path);
                }
                fields.push(path);
            }
        }
        (rules, fields)
    }

    fn has_rules(&self) -> bool {
        self.fields.iter().any(|(_, field)| !field.rules.is_empty())
    }
}

fn lookup_pattern<'a>(map: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    map.get(key)
        .or_else(|| {
            map.iter()
                .find(|(pattern, _)| matches_path(pattern, key))
                .map(|(_, v)| v)
        })
        .map(String::as_str)
}

fn matches_path(pattern: &str, path: &str) -> bool {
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

fn concrete_fields(input: &Props, pattern: &str) -> Vec<String> {
    fn expand(
        value: Option<&Value>,
        mut rest: std::str::Split<'_, char>,
        prefix: String,
        paths: &mut Vec<String>,
    ) {
        let Some(key) = rest.next() else {
            paths.push(prefix);
            return;
        };
        let mut next = |key: &str, value| expand(value, rest.clone(), qualified(&prefix, key), paths);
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

    let (root, tail) = pattern.split_once('.').unwrap_or((pattern, ""));
    if tail.is_empty() {
        vec![root.into()]
    } else {
        let mut paths = Vec::new();
        expand(input.get(root), tail.split('.'), root.into(), &mut paths);
        paths
    }
}

fn at<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Array(values) => values.get(key.parse::<usize>().ok()?),
        Value::Object(object) => object.get(key),
        _ => None,
    }
}

fn validated_input(input: &Props, fields: &[String]) -> Props {
    fn insert(output: &mut Value, mut parts: std::str::Split<'_, char>, value: &Value) {
        let Some(part) = parts.next() else {
            *output = value.clone();
            return;
        };
        if !output.is_object() {
            *output = Value::Object(Props::new());
        }
        if let Value::Object(output) = output {
            insert(output.entry(part).or_insert(Value::Null), parts, value);
        }
    }
    fn lists(value: Value) -> Value {
        let Value::Object(map) = value else { return value };
        let numeric = !map.is_empty() && map.keys().enumerate().all(|(i, k)| *k == i.to_string());
        if numeric {
            Value::Array(map.into_values().map(lists).collect())
        } else {
            Value::Object(map.into_iter().map(|(key, value)| (key, lists(value))).collect())
        }
    }
    let mut output = Props::new();
    for field in fields {
        let mut parts = field.split('.');
        let root = parts.next().unwrap_or_default();
        let value = input
            .get(root)
            .and_then(|value| parts.clone().try_fold(value, at));
        if let Some(value) = value {
            insert(output.entry(root).or_insert(Value::Null), parts, value);
        }
    }
    output
        .into_iter()
        .map(|(key, value)| (key, lists(value)))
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
            ValidationPlan::new(state, only, false, overrides).map(|p| vec![(String::new(), p)])
        })
    }

    pub(crate) fn component<T: crate::Component>(cx: &'a mut Cx, state: &'a T, only: Option<&str>) -> Self {
        Self::builder(cx, only, move |only, overrides| {
            state.__validation_plans(only, overrides)
        })
    }

    pub(crate) fn explicit<T: Serialize>(
        cx: &'a mut Cx,
        state: &T,
        only: Option<&str>,
        rules: ValidationRules,
    ) -> Self {
        let plan = ValidationPlan::from_rules(state, only, false, rules);
        Self::builder(cx, only, move |_, overrides| {
            plan.map(|mut plan| {
                plan.input.extend(overrides.clone());
                vec![(String::new(), plan)]
            })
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
            let main = plans.len().saturating_sub(1);
            let customize = cx.validator.take();
            let mut validator = Validator::default();
            if let Some(customize) = customize {
                customize(&mut validator);
            }
            for (i, (scope, plan)) in plans.into_iter().enumerate() {
                let prefix = qualified(&base_prefix, &scope);
                let mut after = if i == main {
                    std::mem::take(&mut validator)
                } else {
                    Validator::default()
                };
                let form_errors = (i == main && i > 0).then(|| cx.take_errors());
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
    live_only: bool,
    input: Props,
}

impl ValidationPlan {
    fn new<T: Rules>(state: &T, only: Option<&str>, live_only: bool, overrides: &Props) -> Result<Self> {
        let mut plan = Self::from_rules(state, only, live_only, state.validation_rules())?;
        plan.input.extend(overrides.clone());
        state.__prepare(&mut plan.input);
        Ok(plan)
    }

    pub fn without_rules<T: Serialize>(state: &T, only: Option<&str>, overrides: &Props) -> Result<Self> {
        let mut plan = Self::from_rules(state, only, false, ValidationRules::new())?;
        plan.input.extend(overrides.clone());
        Ok(plan)
    }

    fn from_rules<T: Serialize>(
        state: &T,
        only: Option<&str>,
        live_only: bool,
        rules: ValidationRules,
    ) -> Result<Self> {
        let input = match crate::component::action_value(state)? {
            Value::Object(input) => input,
            Value::Null if !rules.has_rules() => Props::new(),
            _ => return Err(laravel::abort_with(500, "Oxwire validation requires an object")),
        };
        Ok(Self {
            rules,
            only: only.map(str::to_owned),
            live_only,
            input,
        })
    }

    // On-update validation uses the full containing object for cross-field rules.
    pub async fn apply(self, cx: &mut Cx, prefix: &str) -> Result<()> {
        let (_, fields) = self
            .rules
            .compile(&self.input, self.only.as_deref(), self.live_only, false);
        if fields.is_empty() {
            return Ok(());
        }
        let preserved = self.only.as_ref().map(|field| {
            cx.reset_error_bag(&[&qualified(prefix, field)]);
            cx.take_errors()
        });
        let mut validator = Validator::default();
        if let Some(configure) = cx.validator.take() {
            configure(&mut validator);
        }
        self.run(cx, prefix, &mut validator).await?;
        if let Some(errors) = preserved {
            append_errors(cx, errors);
        }
        Ok(())
    }

    async fn run(self, cx: &mut Cx, prefix: &str, validator: &mut Validator) -> Result<(bool, Props)> {
        let (rules, fields) = self
            .rules
            .compile(&self.input, self.only.as_deref(), self.live_only, false);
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
        let mut errors = match rules.validate(&self.input).await {
            Ok(()) => ValidationErrors::new(),
            Err(ValidationError::Failed(error)) => return Err(error),
            Err(ValidationError::Invalid(errors)) => errors
                .errors()
                .iter()
                .map(|(field, messages)| (field.clone(), messages.clone()))
                .collect(),
        };
        #[cfg(feature = "testing")]
        if cx.testing && !errors.is_empty() {
            let (tagged, _) = self
                .rules
                .compile(&self.input, self.only.as_deref(), self.live_only, true);
            if let Err(ValidationError::Invalid(tags)) = tagged.validate(&self.input).await {
                for (field, names) in tags.errors() {
                    cx.failed_rules.insert(qualified(prefix, field), names.clone());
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
    pub fn live(self, field: Option<&str>, all: bool) -> Result<Option<ValidationPlan>> {
        Ok(Some(ValidationPlan::new(self.0, field, !all, &Props::new())?))
    }
    pub fn manual(self, field: Option<&str>, overrides: &Props) -> Result<Option<ValidationPlan>> {
        Ok(Some(ValidationPlan::new(self.0, field, false, overrides)?))
    }
}

/// No rules by default, including on an ordinary Wire field.
#[doc(hidden)]
pub trait NoRules {
    fn live(self, field: Option<&str>, all: bool) -> Result<Option<ValidationPlan>>;
    fn manual(self, field: Option<&str>, overrides: &Props) -> Result<Option<ValidationPlan>>;
}

impl<T> NoRules for RulesTarget<'_, T> {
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
