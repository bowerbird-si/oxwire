//! Runtime validation has one cumulative allocation budget per request.
//! Borrow or share existing data wherever possible. Charge owned copies,
//! escaped paths and substitutions before creating them, including when a
//! framework API allocates on our behalf. The allocation audit is a source
//! change detector, not a proof of coverage.

use std::{
    collections::BTreeMap,
    future::{Future, IntoFuture},
    pin::Pin,
    sync::{Arc, Mutex},
};

use laravel::validation::{Rule, RuleValue, Rules as FrameworkRules, ValidationError};
use serde::Serialize;
use serde_json::Value;

use crate::{__adapter::Props, Cx, Result};

use self::literal::ParsedData;

#[cfg(test)]
mod allocation_audit;
#[cfg(test)]
mod allocation_peak;
mod dependent;
#[cfg(test)]
mod issue_regressions;
mod ordered;
mod parameter;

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
    ///
    /// ```
    /// # fn example<T: oxwire::Rules>(form: &T) {
    /// let rules = <T as oxwire::Rules>::rules();
    /// # }
    /// ```
    fn rules() -> FrameworkRules {
        Self::definitions()
            .compile(
                &ParsedData::new(&Props::new()),
                None,
                false,
                &mut ValidationBudget::unlimited(),
            )
            .unwrap_or_else(|error| panic!("Invalid Oxwire static validation rules: {error}"))
            .0
            .framework()
    }

    /// Build rules for this instance, including any runtime declarations.
    ///
    /// ```
    /// # fn example<T: oxwire::Rules>(form: &T) {
    /// let rules = form.validation_rules();
    /// # }
    /// ```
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
    ///
    /// ```
    /// use oxwire::{Rule, ValidationHooks, ValidationRules};
    /// struct Cart { requires_shipping: bool }
    /// impl ValidationHooks for Cart {
    ///     fn rules(&self) -> ValidationRules {
    ///         if self.requires_shipping {
    ///             ValidationRules::new().field("address", [("required", Rule::required())])
    ///         } else {
    ///             ValidationRules::new()
    ///         }
    ///     }
    /// }
    /// ```
    fn rules(&self) -> ValidationRules {
        ValidationRules::new()
    }

    /// Supply rule messages keyed by `field.rule`, including wildcard paths.
    ///
    /// ```
    /// use std::collections::BTreeMap;
    /// struct Cart;
    /// impl oxwire::ValidationHooks for Cart {
    ///     fn messages(&self) -> BTreeMap<String, String> {
    ///         BTreeMap::from([("address.required".into(), "Enter a shipping address.".into())])
    ///     }
    /// }
    /// ```
    fn messages(&self) -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    /// Supply display names keyed by field path, including wildcard paths.
    ///
    /// ```
    /// use std::collections::BTreeMap;
    /// struct Cart;
    /// impl oxwire::ValidationHooks for Cart {
    ///     fn validation_attributes(&self) -> BTreeMap<String, String> {
    ///         BTreeMap::from([("address".into(), "shipping address".into())])
    ///     }
    /// }
    /// ```
    fn validation_attributes(&self) -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    /// Prepare a copy of the input without modifying the component.
    ///
    /// ```
    /// use serde_json::{Map, Value};
    /// struct Cart;
    /// impl oxwire::ValidationHooks for Cart {
    ///     fn prepare_for_validation(&self, input: &mut Map<String, Value>) {
    ///         if let Some(Value::String(address)) = input.get_mut("address") {
    ///             *address = address.trim().into();
    ///         }
    ///     }
    /// }
    /// ```
    fn prepare_for_validation(&self, _: &mut Props) {}
}

#[doc(hidden)]
pub struct ValidationTarget<'a, T>(pub &'a T);

impl<T: ValidationHooks> ValidationTarget<'_, T> {
    pub fn rules(self) -> ValidationRules {
        let mut rules = crate::runtime::user_callback(|| self.0.rules()).unwrap_or_default();
        let defaults = self.defaults();
        rules.messages.extend(defaults.messages);
        rules.attributes.extend(defaults.attributes);
        rules
    }
    pub fn defaults(self) -> ValidationRules {
        let messages = crate::runtime::user_callback(|| self.0.messages()).unwrap_or_default();
        let attributes = crate::runtime::user_callback(|| self.0.validation_attributes()).unwrap_or_default();
        ValidationRules::new().messages(messages).attributes(attributes)
    }
    pub fn prepare(self, input: &mut Props) {
        let _ = crate::runtime::user_callback(|| self.0.prepare_for_validation(input));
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

// Use the framework's conversion before inspecting the effective scalar, so
// options, JSON, native values and application-defined conversions work alike.
#[doc(hidden)]
pub fn resolve_dependent_value(value: impl Into<RuleValue>, resolve: &dyn Fn(&str) -> String) -> RuleValue {
    let value = value.into();
    if let Some(text) = parameter::comparison_text(&value, active_budget().as_ref()) {
        let resolved = resolve(&text);
        if resolved != text {
            return resolved.into();
        }
    }
    value
}

/// The native rule's stopping behavior, declared before its parameters are expanded.
///
/// ```
/// use oxwire::{DeferredRuleKind, Rule, ValidationRules};
/// let rules = ValidationRules::new().field_with_paths(
///     "items.*.name",
///     "needs_name",
///     DeferredRuleKind::Implicit,
///     |path| Rule::required_with([path("items.*.flag")]),
/// );
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeferredRuleKind {
    /// Any rule other than native bail or a native implicit rule.
    Ordinary,
    /// The native `Rule::bail()`.
    Bail,
    /// A native implicit rule such as `Rule::required_if`.
    Implicit,
}

type PathRule = Arc<dyn Fn(&dyn Fn(&str) -> String) -> Rule + Send + Sync>;

enum DeclaredRule {
    Ready(Arc<Rule>),
    Dependent(DeferredRuleKind, PathRule),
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
    ///
    /// ```
    /// let rules = oxwire::ValidationRules::new();
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// Register named rules for a path. A `*` segment selects every existing array or map key.
    ///
    /// The Laravel rule names `array` and `list` select only validated descendants when
    /// descendant rules expand under that path. Use `allowed_keys` for a keyed array rule
    /// (`array:a,b` in PHP), which validates the key allowlist and keeps the whole value.
    ///
    /// ```
    /// let rules = oxwire::ValidationRules::new().field("title", [("required", oxwire::Rule::required())]);
    /// ```
    #[must_use]
    pub fn field<N: Into<String>>(
        mut self,
        path: impl Into<String>,
        rules: impl IntoIterator<Item = (N, Rule)>,
    ) -> Self {
        self.field_mut(path.into()).rules.extend(
            rules
                .into_iter()
                .map(|(name, rule)| (name.into(), DeclaredRule::Ready(Arc::new(rule)))),
        );
        self
    }

    /// Build a rule whose field arguments use Laravel's escaped dots or wildcard captures.
    ///
    /// The resolver expands wildcard captures and escaped dots in a dependent
    /// rule parameter. Pass the field parameter first and then any string
    /// comparison parameters that use Laravel's wildcard syntax. Plain root
    /// and nested paths can still be passed directly to [`Self::field`].
    /// `name` selects the message or error tag. Declare the returned rule's
    /// stopping behavior in `kind`, which must agree with the rule for every
    /// wildcard expansion. The validator can then inspect the declaration for
    /// bail or implicit rules without running the factory early.
    ///
    /// ```
    /// use oxwire::{DeferredRuleKind, Rule, ValidationRules};
    /// let rules = ValidationRules::new().field_with_paths(
    ///     "items.*.code",
    ///     "matching_code",
    ///     DeferredRuleKind::Ordinary,
    ///     |path| Rule::same(path("items.*.confirmation")),
    /// );
    /// ```
    #[must_use]
    pub fn field_with_paths(
        mut self,
        path: impl Into<String>,
        name: impl Into<String>,
        kind: DeferredRuleKind,
        build: impl Fn(&dyn Fn(&str) -> String) -> Rule + Send + Sync + 'static,
    ) -> Self {
        self.field_mut(path.into())
            .rules
            .push((name.into(), DeclaredRule::Dependent(kind, Arc::new(build))));
        self
    }

    /// Revalidate updates to this path or any path beneath it.
    ///
    /// ```
    /// let rules = oxwire::ValidationRules::new()
    ///     .field("title", [("required", oxwire::Rule::required())]).live("title");
    /// ```
    #[must_use]
    pub fn live(mut self, path: impl Into<String>) -> Self {
        self.field_mut(path.into()).live = true;
        self
    }

    /// Skip non-implicit rules on a null value.
    ///
    /// ```
    /// let rules = oxwire::ValidationRules::new()
    ///     .field("title", [("min", oxwire::Rule::min_length(5))]).nullable("title");
    /// ```
    #[must_use]
    pub fn nullable(mut self, path: impl Into<String>) -> Self {
        self.field_mut(path.into()).nullable = true;
        self
    }

    /// Set a message for a named rule, using a `path.rule` key.
    ///
    /// ```
    /// let rules = oxwire::ValidationRules::new().message("title.required", "Enter a title.");
    /// ```
    #[must_use]
    pub fn message(mut self, key: impl Into<String>, message: impl Into<String>) -> Self {
        self.messages.insert(key.into(), message.into());
        self
    }

    /// Set the label used for `:attribute` in the field's messages.
    ///
    /// ```
    /// let rules = oxwire::ValidationRules::new().attribute("title", "post title");
    /// ```
    #[must_use]
    pub fn attribute(mut self, path: impl Into<String>, label: impl Into<String>) -> Self {
        self.attributes.insert(path.into(), label.into());
        self
    }

    /// Add a map of message overrides.
    ///
    /// ```
    /// let rules = oxwire::ValidationRules::new().messages(
    ///     [("title.required".into(), "Enter a title.".into())].into(),
    /// );
    /// ```
    #[must_use]
    pub fn messages(mut self, messages: BTreeMap<String, String>) -> Self {
        self.messages.extend(messages);
        self
    }

    /// Add a map of display name overrides.
    ///
    /// ```
    /// let rules = oxwire::ValidationRules::new().attributes(
    ///     [("title".into(), "post title".into())].into(),
    /// );
    /// ```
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
        budget: &mut ValidationBudget,
    ) -> Result<(CompiledRules, ProjectedFields)> {
        check_selector_depth(only)?;
        let mut rules = CompiledRules::default();
        let mut fields = ProjectedFields::new();
        let context = std::cell::OnceCell::new();
        let messages = Presentation::new(&self.messages, budget)?;
        let attributes = Presentation::new(&self.attributes, budget)?;
        let expanded: Vec<_> = self
            .fields
            .iter()
            .filter(|(pattern, field)| {
                !field.rules.is_empty() && only.is_none_or(|path| matches_selector(pattern, path))
            })
            .map(|(pattern, field)| {
                check_declaration_depth(pattern)?;
                let pattern = data.bounded_rule_path(pattern, budget)?;
                let paths = concrete_fields(&data.input, &pattern, budget)?;
                Ok((pattern, field, paths))
            })
            .collect::<Result<_>>()?;
        // getPrimaryAttribute uses the first wildcard declaration that
        // generated the path, including for dependent rules on explicit fields.
        let mut implicit = std::collections::HashMap::new();
        let mut explicit = std::collections::HashMap::new();
        for (index, (pattern, _, paths)) in expanded.iter().enumerate() {
            if pattern.split('.').any(|part| part == "*") {
                for path in paths {
                    implicit.entry(path.as_ref()).or_insert(pattern.as_ref());
                }
            } else {
                for path in paths {
                    explicit.insert(path.as_ref(), index);
                }
            }
        }
        // Explicit entries retain their original positions. Laravel's parser
        // replaces an expansion at the same encoded path when it later
        // reaches that explicit declaration in the original rule array.
        for wildcard in [false, true] {
            for (index, (pattern, field, paths)) in expanded.iter().enumerate() {
                if paths.is_empty() || wildcard != pattern.split('.').any(|part| part == "*") {
                    continue;
                }
                let attached: Vec<_> = field
                    .rules
                    .iter()
                    .map(|(_, declared)| match declared {
                        DeclaredRule::Ready(rule) => {
                            let description = literal::describe(rule, budget)?;
                            let regex = matches!(description.kind.as_str(), "Regex" | "NotRegex")
                                .then(|| Arc::clone(rule));
                            Ok(Some((description, regex)))
                        }
                        DeclaredRule::Dependent(..) => Ok(None),
                    })
                    .collect::<Result<_>>()?;
                for segments in paths {
                    if wildcard
                        && explicit
                            .get(segments.as_ref())
                            .is_some_and(|&other| other > index)
                    {
                        continue;
                    }
                    let bytes = path_bytes(segments);
                    let encoded = budget.materialize(bytes, || segments.join("."))?;
                    let path = budget.materialize(bytes, || data.public(&encoded))?;
                    let primary = implicit.get(segments.as_ref());
                    // Reserve the display spelling and each message before
                    // passing owned copies to the framework's schema.
                    let declared_label = attributes.label(&path);
                    let label = if let Some(label) = declared_label {
                        Some(budget.copy(label)?)
                    } else if data.has_placeholders(&encoded) {
                        Some(budget.materialize(path.len().saturating_mul(6), || display_label(&path))?)
                    } else if primary.is_some() {
                        Some(budget.copy(&path)?)
                    } else {
                        None
                    };
                    let captures = std::cell::OnceCell::new();
                    let entry = rules.fields.entry(Arc::clone(segments)).or_default();
                    budget.charge_bytes(field.rules.len().saturating_mul(size_of::<ConcreteRule>()))?;
                    entry.rules.reserve_exact(field.rules.len());
                    for ((name, declared), attached) in field.rules.iter().zip(&attached) {
                        let message = if tagged {
                            Some(name.as_str())
                        } else {
                            messages.message(&path, name, budget)?
                        };
                        let attached_template =
                            attached.as_ref().and_then(|(rule, _)| rule.template.as_deref());
                        entry.rules.push(match declared {
                            DeclaredRule::Ready(rule) => {
                                let (description, regex) =
                                    attached.as_ref().ok_or_else(|| laravel::abort(500))?;
                                let native = if let Some(regex) = regex {
                                    let shared = literal::SharedRegex {
                                        rule: Arc::clone(regex),
                                        replace_message: attached_template.is_some() && message.is_some(),
                                    };
                                    budget.materialize(message.map_or(0, str::len), || {
                                        let rule = Rule::custom(shared);
                                        if let Some(text) = message {
                                            rule.message(text)
                                        } else {
                                            rule
                                        }
                                    })?
                                } else {
                                    budget.materialize(
                                        description
                                            .clone_bytes
                                            .saturating_add(message.map_or(0, str::len)),
                                        || {
                                            if let Some(message) = message {
                                                rule.as_ref().clone().message(message)
                                            } else if description.kind == "AllowedKeys"
                                                && attached_template.is_none()
                                            {
                                                rule.as_ref()
                                                    .clone()
                                                    .message("The :attribute field must be an array.")
                                            } else {
                                                rule.as_ref().clone()
                                            }
                                        },
                                    )?
                                };
                                let template = match message {
                                    Some(text) => {
                                        Some(budget.materialize(text.len(), || Arc::<str>::from(text))?)
                                    }
                                    None if description.kind == "AllowedKeys"
                                        && attached_template.is_none() =>
                                    {
                                        Some(Arc::from("The :attribute field must be an array."))
                                    }
                                    None => description.template.clone(),
                                };
                                ConcreteRule::Ready(ReadyRule {
                                    native,
                                    replaces_regex_message: regex.is_some()
                                        && attached_template.is_some()
                                        && message.is_some(),
                                    description: Arc::clone(description),
                                    template,
                                })
                            }
                            DeclaredRule::Dependent(kind, build) => {
                                if context.get().is_none() {
                                    let _ = context.set(dependent::Context::shared(
                                        data,
                                        &self.attributes,
                                        budget,
                                    )?);
                                }
                                let context = Arc::clone(context.get().ok_or_else(|| laravel::abort(500))?);
                                if captures.get().is_none() {
                                    let keys = || {
                                        primary
                                            .into_iter()
                                            .flat_map(|primary| primary.split('.'))
                                            .zip(segments.iter())
                                            .filter(|(part, _)| *part == "*")
                                            .map(|(_, key)| key)
                                    };
                                    let bytes =
                                        keys().fold(0_usize, |bytes, key| bytes.saturating_add(key.len()));
                                    let _ =
                                        captures.set(budget.materialize(bytes, || {
                                            keys().cloned().collect::<Arc<[String]>>()
                                        })?);
                                }
                                let captures = Arc::clone(captures.get().ok_or_else(|| laravel::abort(500))?);
                                ConcreteRule::Dependent(dependent::Pending {
                                    context,
                                    path: Arc::clone(segments),
                                    captures,
                                    name: budget.copy(name)?,
                                    message: message.map(|text| budget.copy(text)).transpose()?,
                                    tagged,
                                    kind: *kind,
                                    build: Arc::clone(build),
                                })
                            }
                        });
                    }
                    entry.nullable |= field.nullable;
                    entry.label = label;
                    let prune = field
                        .rules
                        .iter()
                        .any(|(name, _)| matches!(name.as_str(), "array" | "list"));
                    *fields.entry(Arc::clone(segments)).or_default() |= prune;
                }
            }
        }
        for (path, label) in self.attributes.iter().filter(|(path, _)| !path.contains('*')) {
            let key = match data.bounded_rule_path(path, budget)? {
                std::borrow::Cow::Owned(path) => path,
                std::borrow::Cow::Borrowed(path) => budget.copy(path)?,
            };
            rules.labels.push((key, budget.copy(label)?));
        }
        Ok((rules, fields))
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

// Keep declaration order for overlapping message patterns. Exact attributes
// take precedence; exact messages compete with earlier wildcard entries.
struct Presentation<'a> {
    entries: &'a indexmap::IndexMap<String, String>,
    wildcards: std::borrow::Cow<'a, [usize]>,
}

impl<'a> Presentation<'a> {
    fn new(entries: &'a indexmap::IndexMap<String, String>, budget: &mut ValidationBudget) -> Result<Self> {
        budget.materialize(
            entries
                .keys()
                .filter(|path| path.contains('*'))
                .count()
                .saturating_mul(size_of::<usize>()),
            || Self {
                entries,
                wildcards: Self::wildcard_indices(entries).into(),
            },
        )
    }

    fn wildcard_indices(entries: &indexmap::IndexMap<String, String>) -> Vec<usize> {
        entries
            .iter()
            .enumerate()
            .filter_map(|(i, (key, _))| key.contains('*').then_some(i))
            .collect()
    }

    fn lookup(&self, key: &str, exact_first: bool) -> Option<&'a str> {
        let exact = self.entries.get_full(key);
        if exact_first && let Some((_, _, value)) = exact {
            return Some(value);
        }
        self.wildcards
            .iter()
            .take_while(|&&i| exact.is_none_or(|(index, _, _)| i < index))
            .filter_map(|&i| self.entries.get_index(i))
            .find(|(pattern, _)| matches_presentation(pattern, key))
            .map(|(_, value)| value.as_str())
            .or_else(|| exact.map(|(_, _, value)| value.as_str()))
    }

    fn label(&self, path: &str) -> Option<&'a str> {
        self.lookup(path, true)
    }

    fn message(&self, path: &str, rule: &str, budget: &mut ValidationBudget) -> Result<Option<&'a str>> {
        if self.entries.is_empty() {
            return Ok(None);
        }
        let specific = budget.qualify(path, rule)?;
        Ok([specific.as_str(), rule, path]
            .into_iter()
            .find_map(|key| self.lookup(key, false)))
    }
}

fn message_placeholders(template: &str) -> impl Iterator<Item = &str> {
    template.split(':').skip(1).map(|part| {
        part.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .next()
            .unwrap_or_default()
    })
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

fn laravel_array_message(rule: Rule) -> Rule {
    if literal::rule_kind(&rule) == "AllowedKeys" && literal::rule_message(&rule).is_none() {
        rule.message("The :attribute field must be an array.")
    } else {
        rule
    }
}

fn display_value<'a>(input: &'a Props, path: &str) -> std::borrow::Cow<'a, str> {
    let mut keys = path.split('.');
    match keys
        .next()
        .and_then(|root| input.get(root))
        .and_then(|root| keys.try_fold(root, at))
    {
        None | Some(Value::Null) => "empty".into(),
        Some(Value::Object(_) | Value::Array(_)) => "array".into(),
        Some(Value::String(value)) => value.as_str().into(),
        Some(Value::Number(value)) => php_number_text(value).into(),
        Some(Value::Bool(value)) => value.to_string().into(),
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
    php_float_text(value)
}

fn php_float_text(value: f64) -> String {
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

#[derive(Debug)]
pub(crate) struct ExpansionLimit;

impl std::fmt::Display for ExpansionLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Oxwire validation path expansion limit exceeded")
    }
}

impl std::error::Error for ExpansionLimit {}

pub(crate) struct ValidationBudget {
    paths: usize,
    bytes: usize,
    poison: crate::runtime::RequestPoison,
}

impl ValidationBudget {
    pub(crate) fn new(paths: usize, bytes: usize) -> Self {
        Self::for_request(paths, bytes, crate::runtime::RequestPoison::current())
    }

    pub(crate) fn for_request(paths: usize, bytes: usize, poison: crate::runtime::RequestPoison) -> Self {
        Self { paths, bytes, poison }
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.poison.is_tripped() {
            Err(laravel::Error::new(413, ExpansionLimit))
        } else {
            Ok(())
        }
    }

    fn unlimited() -> Self {
        Self::for_request(usize::MAX, usize::MAX, Default::default())
    }

    #[cfg(test)]
    fn peak(&self, allowance: usize) -> usize {
        // Reservations are cumulative, including temporary copies. This
        // high-water mark cannot decrease when an intermediate is dropped.
        allowance - self.bytes
    }

    fn charge(&mut self, bytes: usize) -> Result<()> {
        if self.paths == 0 {
            self.poison.trip();
        }
        self.charge_bytes(bytes)?;
        self.paths -= 1;
        Ok(())
    }

    fn charge_bytes(&mut self, bytes: usize) -> Result<()> {
        if bytes > self.bytes {
            self.poison.trip();
        }
        self.check()?;
        self.bytes -= bytes;
        Ok(())
    }

    fn materialize<T>(&mut self, bytes: usize, build: impl FnOnce() -> T) -> Result<T> {
        self.charge_bytes(bytes)?;
        Ok(build())
    }

    fn copy(&mut self, text: &str) -> Result<String> {
        self.materialize(text.len(), || text.to_owned())
    }

    fn qualify(&mut self, prefix: &str, name: &str) -> Result<String> {
        self.materialize(
            prefix
                .len()
                .saturating_add(name.len())
                .saturating_add(usize::from(!prefix.is_empty() && !name.is_empty())),
            || qualified(prefix, name),
        )
    }

    fn charge_presentation(&mut self, bytes: usize) -> Result<()> {
        self.charge_bytes(bytes)
    }
}

/// A fallible formatting sink. It bounds accepted output, not allocations
/// inside the formatter before it writes.
struct BudgetedString<'a> {
    budget: &'a mut ValidationBudget,
    text: String,
}

impl<'a> BudgetedString<'a> {
    fn new(budget: &'a mut ValidationBudget) -> Self {
        Self {
            budget,
            text: String::new(),
        }
    }

    fn write(&mut self, args: std::fmt::Arguments<'_>) -> Result<()> {
        std::fmt::Write::write_fmt(self, args)
            .map_err(|_| self.budget.check().err().unwrap_or_else(|| laravel::abort(500)))
    }

    fn finish(self) -> String {
        self.text
    }
}

impl std::fmt::Write for BudgetedString<'_> {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.budget
            .charge_bytes(text.len())
            .map_err(|_| std::fmt::Error)?;
        self.text.reserve_exact(text.len());
        self.text.push_str(text);
        Ok(())
    }
}

fn value_bytes(value: &Value) -> usize {
    1_usize.saturating_add(match value {
        Value::String(value) => value.len(),
        Value::Number(value) => value.as_str().len(),
        Value::Array(values) => values.iter().map(value_bytes).fold(0, usize::saturating_add),
        Value::Object(object) => input_bytes(object),
        _ => 0,
    })
}

fn input_bytes(input: &Props) -> usize {
    input
        .iter()
        .map(|(key, value)| key.len().saturating_add(value_bytes(value)))
        .fold(0, usize::saturating_add)
}

pub(crate) type SharedValidationBudget = Arc<Mutex<ValidationBudget>>;

tokio::task_local! {
    static ACTIVE_VALIDATION: SharedValidationBudget;
}

fn active_budget() -> Option<SharedValidationBudget> {
    ACTIVE_VALIDATION.try_with(Arc::clone).ok()
}

fn run_budget(cx: &Cx) -> SharedValidationBudget {
    cx.request_budget
        .as_ref()
        .map(|budget| Arc::clone(&budget.validation))
        .unwrap_or_else(|| {
            let config = crate::OxwireConfig::default();
            Arc::new(Mutex::new(ValidationBudget::new(
                config.max_validation_paths,
                config.max_validation_path_bytes,
            )))
        })
}

#[doc(hidden)]
pub fn validation_plan<T>(cx: &Cx, build: impl FnOnce() -> Result<T>) -> Result<T> {
    let budget = run_budget(cx);
    ACTIVE_VALIDATION.sync_scope(budget, || crate::runtime::user_callback(build)?)
}

fn snapshot_input(state: &impl Serialize) -> Result<Value> {
    let Some(budget) = active_budget() else {
        return crate::component::action_value(state);
    };
    struct Output<'a>(&'a SharedValidationBudget, Vec<u8>);
    impl std::io::Write for Output<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            // Reserve the entire new buffer before any geometric growth.
            let needed = self.1.len().saturating_add(bytes.len());
            if needed > self.1.capacity() {
                let capacity = needed.max(self.1.capacity().saturating_mul(2));
                reserve_presentation(Some(self.0), capacity).map_err(std::io::Error::other)?;
                self.1.reserve_exact(capacity - self.1.len());
            }
            self.1.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut output = Output(&budget, Vec::new());
    let serialized = serde_json::to_writer(&mut output, state);
    budget.lock().map_err(|_| laravel::abort(500))?.check()?;
    serialized.map_err(|_| crate::component::protocol(crate::Error::Dehydrate))?;
    materialize(Some(&budget), output.1.len(), || {
        serde_json::from_slice(&output.1)
    })?
    .map_err(|_| crate::component::protocol(crate::Error::Dehydrate))
}

fn materialize<T>(
    budget: Option<&SharedValidationBudget>,
    bytes: usize,
    build: impl FnOnce() -> T,
) -> Result<T> {
    reserve_presentation(budget, bytes)?;
    Ok(build())
}

fn reserve_presentation(budget: Option<&SharedValidationBudget>, bytes: usize) -> Result<()> {
    if let Some(budget) = budget {
        budget
            .lock()
            .map_err(|_| laravel::abort(500))?
            .charge_presentation(bytes)?;
    }
    Ok(())
}

// Bound traversal and projection stacks independently of configurable input limits.
const MAX_VALIDATION_DEPTH: usize = 64;

fn check_validation_depth(path: &str) -> Result<()> {
    check_separator_count(path.bytes().filter(|&byte| byte == b'.'))
}

fn check_declaration_depth(path: &str) -> Result<()> {
    // Match rule_path's literal replacement of backslash-dot. Selectors and
    // already encoded paths have no declaration escapes.
    check_separator_count(
        path.bytes()
            .zip(std::iter::once(0).chain(path.bytes()))
            .filter_map(|(byte, previous)| (byte == b'.' && previous != b'\\').then_some(byte)),
    )
}

fn check_separator_count(separators: impl Iterator<Item = u8>) -> Result<()> {
    if separators.take(MAX_VALIDATION_DEPTH).count() == MAX_VALIDATION_DEPTH {
        crate::runtime::poison_request();
        return Err(laravel::abort_with(
            413,
            "Oxwire validation path exceeds 64 segments",
        ));
    }
    Ok(())
}

fn check_selector_depth(only: Option<&str>) -> Result<()> {
    only.map_or(Ok(()), check_validation_depth)
}

fn concrete_path_bytes(text: usize, segments: usize) -> usize {
    text.saturating_add(segments.saturating_mul(size_of::<String>()))
        .saturating_add(2 * size_of::<usize>()) // Arc reference counts
        .saturating_add(2 * size_of::<Arc<[String]>>()) // amortized output vector
}

fn concrete_fields(
    input: &Props,
    pattern: &str,
    budget: &mut ValidationBudget,
) -> Result<Vec<Arc<[String]>>> {
    check_validation_depth(pattern)?;
    #[derive(Clone, Copy)]
    enum Segment<'a> {
        Key(&'a str),
        Index(usize),
    }

    impl Segment<'_> {
        fn len(self) -> usize {
            match self {
                Self::Key(key) => key.len(),
                Self::Index(index) => decimal_len(index),
            }
        }

        fn owned(self) -> String {
            match self {
                Self::Key(key) => key.to_owned(),
                Self::Index(index) => index.to_string(),
            }
        }
    }

    fn expand<'a>(
        value: Option<&'a Value>,
        mut rest: std::str::Split<'a, char>,
        prefix: &mut Vec<Segment<'a>>,
        bytes: usize,
        paths: &mut Vec<Arc<[String]>>,
        budget: &mut ValidationBudget,
    ) -> Result<()> {
        let Some(key) = rest.next() else {
            // The traversal borrows keys and keeps array indices on the stack.
            // Charge both the spelling and storage for the owned segments
            // before materializing the path.
            budget.charge(concrete_path_bytes(bytes, prefix.len()))?;
            paths.push(prefix.iter().map(|segment| segment.owned()).collect());
            return Ok(());
        };
        let mut next = |segment: Segment<'a>, value| {
            prefix.push(segment);
            let result = expand(
                value,
                rest.clone(),
                prefix,
                bytes.saturating_add(1).saturating_add(segment.len()),
                paths,
                budget,
            );
            prefix.pop();
            result
        };
        match (key, value) {
            ("*", Some(Value::Array(values))) => {
                for (i, value) in values.iter().enumerate() {
                    next(Segment::Index(i), Some(value))?;
                }
            }
            ("*", Some(Value::Object(values))) => {
                for (key, value) in values {
                    next(Segment::Key(key), Some(value))?;
                }
            }
            ("*", _) => {}
            (key, value) => next(Segment::Key(key), value.and_then(|v| at(v, key)))?,
        }
        Ok(())
    }

    let mut keys = pattern.split('.');
    let root = keys.next().unwrap_or_default();
    let mut paths = Vec::new();
    expand(
        input.get(root),
        keys,
        &mut vec![Segment::Key(root)],
        root.len(),
        &mut paths,
        budget,
    )?;
    Ok(paths)
}

fn read_segments<'a>(input: &'a Props, path: &[String]) -> Option<&'a Value> {
    let (root, tail) = path.split_first()?;
    tail.iter()
        .try_fold(input.get(root)?, |value, key| at(value, key))
}

mod literal;
pub use literal::{bounded_not_regex, bounded_regex, not_regex_from, reject_with};
mod message_case;

enum ConcreteRule {
    Ready(ReadyRule),
    Dependent(dependent::Pending),
}

struct ReadyRule {
    native: Rule,
    replaces_regex_message: bool,
    description: Arc<literal::RuleDescription>,
    template: Option<Arc<str>>,
}

fn path_bytes(path: &[String]) -> usize {
    path.iter().fold(path.len().saturating_sub(1), |bytes, part| {
        bytes.saturating_add(part.len())
    })
}

impl ConcreteRule {
    fn native(self, data: Option<&ParsedData<'_>>, path: &[String]) -> Result<Rule> {
        match self {
            Self::Ready(rule) => {
                if let Some(data) = data {
                    data.public_rule(path, rule.native, None, rule.template, None)
                } else {
                    Ok(rule.native)
                }
            }
            Self::Dependent(rule) => Ok(rule.static_rule()),
        }
    }

    fn is_bail(&self) -> bool {
        match self {
            Self::Ready(rule) => rule.description.kind == "Bail",
            Self::Dependent(rule) => rule.kind == DeferredRuleKind::Bail,
        }
    }

    fn declares_implicit(&self) -> bool {
        match self {
            Self::Ready(rule) => {
                dependent::Stop::from_rule(&rule.native, &rule.description.kind) == dependent::Stop::Implicit
            }
            Self::Dependent(rule) => rule.kind == DeferredRuleKind::Implicit,
        }
    }
}

#[derive(Default)]
struct ConcreteRules {
    rules: Vec<ConcreteRule>,
    nullable: bool,
    label: Option<String>,
}

#[derive(Default)]
struct CompiledRules {
    fields: indexmap::IndexMap<Arc<[String]>, ConcreteRules>,
    labels: Vec<(String, String)>,
}

// Allow for the pinned native schema, its lookup tables, field walker
// and per-field rule adapter. String payloads are reserved separately.
const NATIVE_FIELD_STORAGE: usize = 1536;

impl CompiledRules {
    fn framework(self) -> FrameworkRules {
        self.install(None, None, None)
            .unwrap_or_else(|_| unreachable!("static rules have no expansion budget"))
    }

    fn install(
        self,
        data: Option<&ParsedData<'_>>,
        ledger: Option<&Arc<Mutex<ordered::Ledger>>>,
        budget: Option<&SharedValidationBudget>,
    ) -> Result<FrameworkRules> {
        let mut rules = FrameworkRules::new();
        // Reserve before allocating schema entries, even if an early rule
        // ends up skipping validation for the field.
        reserve_presentation(budget, self.fields.len().saturating_mul(NATIVE_FIELD_STORAGE))?;
        // Native dotted lookup checks the head in its schema. Register
        // unruled roots once to avoid a full alias scan on each wildcard entry.
        let mut roots = std::collections::HashSet::new();
        for path in self.fields.keys() {
            if path.len() > 1 && !self.fields.contains_key(&path[..1]) && roots.insert(&path[0]) {
                reserve_presentation(budget, path[0].len())?;
                rules = rules.field(&path[0], std::iter::empty::<Rule>());
            }
        }
        let mut public_counts = std::collections::HashMap::<_, usize>::new();
        if let Some(data) = data
            && self
                .fields
                .keys()
                .any(|path| path.iter().any(|segment| data.has_placeholders(segment)))
        {
            for path in self.fields.keys() {
                let key = materialize(budget, path_bytes(path).saturating_mul(2), || {
                    data.public(&path.join("."))
                })?;
                *public_counts.entry(key).or_default() += 1;
            }
        }
        let mut compound_input = None;
        let has_dependencies = self.fields.values().any(|field| {
            field.rules.iter().any(|rule| match rule {
                ConcreteRule::Ready(rule) => !rule.description.dependencies.is_empty(),
                ConcreteRule::Dependent(_) => true,
            })
        });
        let native_labels = if has_dependencies {
            Arc::new(
                self.fields
                    .iter()
                    .filter_map(|(path, field)| {
                        let label = field.label.as_ref()?;
                        Some(materialize(budget, path_bytes(path), || {
                            (path.join("."), label.len())
                        }))
                    })
                    .chain(self.labels.iter().map(|(path, label)| {
                        materialize(budget, path.len(), || (path.to_owned(), label.len()))
                    }))
                    .collect::<Result<std::collections::HashMap<_, _>>>()?,
            )
        } else {
            Arc::new(Default::default())
        };
        for (path, field) in self.fields {
            let key = materialize(budget, path_bytes(&path), || path.join("."))?;
            let nullable = field.nullable;
            let native = match (data, ledger) {
                (Some(data), Some(ledger)) => {
                    let public = materialize(budget, key.len(), || data.public(&key))?;
                    let collides = public_counts.get(&public).is_some_and(|&count| count > 1);
                    if budget.is_some()
                        || collides
                        || field.rules.iter().any(|rule| match rule {
                            ConcreteRule::Dependent(_) => true,
                            ConcreteRule::Ready(rule) => message_case::needs_bridge(rule),
                        })
                    {
                        let input = if field.rules.iter().any(|rule| {
                            matches!(rule, ConcreteRule::Ready(rule) if rule.description.kind == "StrongPassword")
                        }) {
                            if compound_input.is_none() {
                                compound_input = Some(materialize(budget, input_bytes(&data.input), || Arc::new(data.input.as_ref().clone()))?);
                            }
                            compound_input.clone()
                        } else {
                            None
                        };
                        let ordered = field
                            .rules
                            .into_iter()
                            .map(|rule| match rule {
                                ConcreteRule::Ready(mut rule) if rule.description.kind == "Custom" => {
                                    rule.native = data.public_rule(
                                        &path,
                                        rule.native,
                                        budget,
                                        rule.template.clone(),
                                        field.label.as_ref().map(String::len),
                                    )?;
                                    Ok(ConcreteRule::Ready(rule))
                                }
                                rule => Ok(rule),
                            })
                            .collect::<Result<_>>()?;
                        vec![Rule::custom(ordered::Ordered {
                            path,
                            input,
                            public,
                            label_bytes: field.label.as_ref().map(String::len),
                            native_labels: Arc::clone(&native_labels),
                            rules: ordered,
                            nullable,
                            collides,
                            ledger: Arc::clone(ledger),
                            budget: budget.cloned(),
                        })]
                    } else {
                        field
                            .rules
                            .into_iter()
                            .map(|rule| rule.native(Some(data), &path))
                            .collect::<Result<_>>()?
                    }
                }
                _ => field
                    .rules
                    .into_iter()
                    .map(|rule| rule.native(None, &path))
                    .collect::<Result<_>>()?,
            };
            // The schema retains the field key, and the native walker and
            // error collector each materialize a spelling of it.
            reserve_presentation(budget, key.len().saturating_mul(3 + usize::from(nullable)))?;
            rules = rules.field(&key, native);
            if nullable {
                rules = rules.nullable(&key);
            }
            if let Some(label) = field.label {
                rules = rules.label(key, label);
            }
        }
        for (path, label) in self.labels {
            rules = rules.label(path, label);
        }
        Ok(rules)
    }

    #[cfg(test)]
    async fn validate(self, data: &ParsedData<'_>) -> Result<ValidationErrors> {
        let budget = Arc::new(Mutex::new(ValidationBudget::unlimited()));
        self.validate_bounded(data, Some(&budget)).await
    }

    async fn validate_bounded(
        self,
        data: &ParsedData<'_>,
        budget: Option<&SharedValidationBudget>,
    ) -> Result<ValidationErrors> {
        // Every declaration runs in the same root context, on one encoded
        // input. Restore and coalesce public error paths in validator order.
        let ledger = Arc::new(Mutex::new(ordered::Ledger::default()));
        // The native API clones the JSON and converts it into an owned input tree.
        reserve_presentation(budget, input_bytes(&data.input).saturating_mul(2))?;
        match self
            .install(Some(data), Some(&ledger), budget)?
            .validate(&data.input)
            .await
        {
            Ok(()) => Ok(ValidationErrors::new()),
            Err(ValidationError::Failed(error)) => Err(error),
            Err(ValidationError::Invalid(invalid)) => {
                let mut errors = ValidationErrors::new();
                let ledger = ledger.lock().unwrap_or_else(|error| error.into_inner());
                for (field, messages) in invalid.errors() {
                    let messages = ledger.compound.get(field).unwrap_or(messages);
                    let key = materialize(budget, field.len(), || data.public(field))?;
                    let errors = errors.entry(key).or_default();
                    for message in messages {
                        reserve_presentation(budget, message.len())?;
                        let message = data.public(message);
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
    if key.is_empty() || (key.len() > 1 && key.starts_with('0')) || !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    key.parse().ok()
}

// Livewire selects a rule before pruning the collections traversed by it.
// A concrete wildcard key is created even when it did not exist in the input.
fn scoped_input(input: &mut Props, pattern: &str, only: &str, budget: &mut ValidationBudget) -> Result<()> {
    check_declaration_depth(pattern)?;
    check_validation_depth(only)?;
    type Selector<'a> = std::iter::Zip<std::str::Split<'a, char>, std::str::Split<'a, char>>;
    fn scope(value: &mut Value, mut rest: Selector<'_>, budget: &mut ValidationBudget) -> Result<()> {
        let Some((rule, key)) = rest.next() else {
            return Ok(());
        };
        if key == "*" {
            match value {
                Value::Array(values) => {
                    for v in values {
                        scope(v, rest.clone(), budget)?;
                    }
                }
                Value::Object(values) => {
                    for v in values.values_mut() {
                        scope(v, rest.clone(), budget)?;
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        if rule == "*" {
            // Reserve the new entry even if the selected key is absent or
            // becomes index zero of a singleton list.
            budget.charge_bytes(key.len().max(1))?;
            let selected = match value {
                Value::Object(values) => values.shift_remove(key),
                Value::Array(values) => array_index(key).and_then(|i| values.get_mut(i).map(std::mem::take)),
                _ => None,
            };
            let mut selected = selected.unwrap_or(Value::Null);
            scope(&mut selected, rest, budget)?;
            *value = if key == "0" {
                Value::Array(vec![selected])
            } else {
                Value::Object(Props::from_iter([(key.to_owned(), selected)]))
            };
        } else if let Value::Array(values) = value
            && let Some(i) = array_index(key)
            && let Some(selected) = values.get_mut(i)
        {
            scope(selected, rest, budget)?;
        } else {
            if let Value::Array(values) = value {
                // Inserting a named key converts all existing list indices
                // to object keys. Reserve those keys before converting.
                for i in 0..values.len() {
                    budget.charge_bytes(decimal_len(i))?;
                }
            }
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
                if let Some(selected) = values.get_mut(key) {
                    scope(selected, rest, budget)?;
                } else {
                    budget.charge_bytes(key.len().max(1))?;
                    let mut selected = Value::Null;
                    scope(&mut selected, rest, budget)?;
                    values.insert(key.to_owned(), selected);
                }
            }
        }
        Ok(())
    }

    let path = pattern.split('.').zip(only.split('.'));
    let mut value = Value::Object(std::mem::take(input));
    let result = scope(&mut value, path, budget);
    if let Value::Object(value) = value {
        *input = value;
    }
    result
}

fn decimal_len(index: usize) -> usize {
    index.checked_ilog10().unwrap_or(0) as usize + 1
}

// Effective, concrete rules in validator order. The flag is true for plain
// Laravel `array` or `list` rules, not parameterized array rules.
type ProjectedFields = indexmap::IndexMap<Arc<[String]>, bool>;

#[cfg(test)]
fn validated_input(input: &Props, fields: &ProjectedFields) -> Props {
    validated_input_bounded(input, fields, None).unwrap_or_else(|_| unreachable!("unlimited projection"))
}

fn validated_input_bounded(
    input: &Props,
    fields: &ProjectedFields,
    budget: Option<&SharedValidationBudget>,
) -> Result<Props> {
    #[derive(Default)]
    struct Projection<'a> {
        selected: bool,
        children: indexmap::IndexMap<&'a str, Projection<'a>>,
    }

    impl Projection<'_> {
        fn read(&self, value: &Value, budget: Option<&SharedValidationBudget>) -> Result<Option<Value>> {
            if self.selected {
                return materialize(budget, value_bytes(value), || Some(value.clone()));
            }
            let mut projected = Props::new();
            for (&key, child) in &self.children {
                if let Some(value) = at(value, key)
                    && let Some(value) = child.read(value, budget)?
                {
                    projected.insert(materialize(budget, key.len(), || key.to_owned())?, value);
                }
            }
            if projected.is_empty() {
                return Ok(None);
            }
            if value.is_array()
                && projected
                    .keys()
                    .enumerate()
                    .all(|(i, key)| array_index(key) == Some(i))
            {
                Ok(Some(Value::Array(projected.into_values().collect())))
            } else {
                Ok(Some(Value::Object(projected)))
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
        if *prune && !value.is_null() && parents.contains(field.as_ref()) {
            continue;
        }
        let mut node = &mut root;
        for key in field.iter() {
            node = node.children.entry(key).or_default();
        }
        node.selected = true;
    }
    let mut output = Props::new();
    for (key, child) in root.children {
        if let Some(value) = input.get(key)
            && let Some(value) = child.read(value, budget)?
        {
            output.insert(materialize(budget, key.len(), || key.to_owned())?, value);
        }
    }
    Ok(output)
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
    ///
    /// ```
    /// # fn customize(validator: &mut oxwire::Validator) {
    /// validator.after(|data, errors| {
    ///     if data["title"] == "reserved" {
    ///         errors.entry("title".into()).or_default().push("Title is reserved.".into());
    ///     }
    /// });
    /// # }
    /// ```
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
    only: Result<Option<String>>,
    overrides: Props,
}

type Plans = Result<Vec<(String, ValidationPlan)>>;
type BuildPlans<'a> = Box<dyn FnOnce(Option<&str>, &Props) -> Plans + 'a>;

impl<'a> Validate<'a> {
    pub(crate) fn new<T: Rules>(cx: &'a mut Cx, state: &'a T, only: Option<&str>) -> Self {
        Self::builder(cx, only, move |only, overrides| {
            let rules = crate::runtime::user_callback(|| state.validation_rules())?;
            ValidationPlan::prepare(state, only, rules, overrides).map(|p| vec![(String::new(), p)])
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
            let rules = crate::runtime::user_callback(|| rules.with_defaults(|| state.__defaults()))?;
            ValidationPlan::prepare(state, only, rules, overrides).map(|p| vec![(String::new(), p)])
        })
    }

    fn builder(
        cx: &'a mut Cx,
        only: Option<&str>,
        plans: impl FnOnce(Option<&str>, &Props) -> Plans + 'a,
    ) -> Self {
        let budget = run_budget(cx);
        let only = only
            .map(|path| materialize(Some(&budget), path.len(), || path.to_owned()))
            .transpose();
        Self {
            cx,
            prefix: String::new(),
            plans: Box::new(plans),
            only,
            overrides: Props::new(),
        }
    }

    /// Prefix message keys with a form or property path, such as `form.title`.
    ///
    /// ```
    /// # async fn validate<T: oxwire::Rules>(cx: &mut oxwire::Cx, form: &T) -> oxwire::Result<()> {
    /// let fields = cx.validate(form).prefix("details").await?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    /// Overlay values on the validation input without changing component state.
    ///
    /// ```
    /// # async fn validate<T: oxwire::Rules>(cx: &mut oxwire::Cx, form: &T) -> oxwire::Result<()> {
    /// let values = [("title".into(), serde_json::json!("Draft"))].into_iter().collect();
    /// let fields = cx.validate(form).data_overrides(values).await?;
    /// # Ok(())
    /// # }
    /// ```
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
        let plans = only.and_then(|only| {
            cx.__check_request_limits()?;
            validation_plan(cx, || plans(only.as_deref(), &overrides)).map(|plans| (only, plans))
        });
        Box::pin(async move {
            let (only, plans) = plans?;
            let budget = run_budget(cx);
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
                root.preflight(&budget)?;
                if let Some(configure) = cx.take_validator() {
                    crate::runtime::user_callback(|| configure(&mut validator))?;
                }
            }
            for (scope, plan) in &plans {
                if !scope.is_empty() {
                    plan.preflight(&budget)?;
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
                .map(|field| preserve_only_errors(cx, &base_prefix, field, &budget))
                .transpose()?;
            let mut validated = Props::new();
            let mut valid = true;
            for (i, (scope, plan)) in plans.into_iter().enumerate() {
                let prefix = match (base_prefix.is_empty(), scope.is_empty()) {
                    (true, _) => std::borrow::Cow::Borrowed(scope.as_str()),
                    (_, true) => std::borrow::Cow::Borrowed(base_prefix.as_str()),
                    _ => std::borrow::Cow::Owned(
                        budget
                            .lock()
                            .map_err(|_| laravel::abort(500))?
                            .qualify(&base_prefix, &scope)?,
                    ),
                };
                let is_root = scope.is_empty();
                let mut after = if is_root {
                    std::mem::take(&mut validator)
                } else {
                    Validator::default()
                };
                let form_errors = (is_root && i > 0).then(|| cx.take_errors());
                let (passed, data) = plan.run(cx, &prefix, &mut after, &budget).await?;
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
                    let selector = budget
                        .lock()
                        .map_err(|_| laravel::abort(500))?
                        .qualify(&base_prefix, "*")?;
                    cx.reset_error_bag(&[&selector]);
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
        plan.input.extend(materialize(
            active_budget().as_ref(),
            input_bytes(overrides),
            || overrides.clone(),
        )?);
        crate::runtime::user_callback(|| state.__prepare(&mut plan.input))?;
        Ok(plan)
    }

    pub fn without_rules<T: Serialize>(state: &T, only: Option<&str>, overrides: &Props) -> Result<Self> {
        let mut plan = Self::from_rules(state, only, ValidationRules::new())?;
        plan.input.extend(materialize(
            active_budget().as_ref(),
            input_bytes(overrides),
            || overrides.clone(),
        )?);
        Ok(plan)
    }

    fn from_rules<T: Serialize>(state: &T, only: Option<&str>, rules: ValidationRules) -> Result<Self> {
        check_selector_depth(only)?;
        let input = match crate::runtime::user_callback(|| snapshot_input(state))?? {
            Value::Object(input) => input,
            Value::Null if !rules.has_rules() => Props::new(),
            _ => return Err(laravel::abort_with(500, "Oxwire validation requires an object")),
        };
        Ok(Self {
            rules,
            only: only
                .map(|path| materialize(active_budget().as_ref(), path.len(), || path.to_owned()))
                .transpose()?,
            input,
        })
    }

    pub async fn apply(self, cx: &mut Cx, form: Option<&str>) -> Result<()> {
        cx.__check_request_limits()?;
        let budget = run_budget(cx);
        self.preflight(&budget)?;
        let prefix = form.unwrap_or_default();
        let preserved = self
            .only
            .as_ref()
            .map(|field| preserve_only_errors(cx, prefix, field, &budget))
            .transpose()?;
        let mut validator = Validator::default();
        if form.is_none()
            && let Some(configure) = cx.take_validator()
        {
            crate::runtime::user_callback(|| configure(&mut validator))?;
        }
        let result = self.run(cx, prefix, &mut validator, &budget).await;
        if let Some(errors) = preserved {
            append_errors(cx, errors);
        }
        if result?.0 {
            Ok(())
        } else {
            Err(laravel::Error::new(422, Rejected))
        }
    }

    fn preflight(&self, budget: &SharedValidationBudget) -> Result<()> {
        for (path, rules) in &self.rules.fields {
            if rules.rules.is_empty() {
                continue;
            }
            check_declaration_depth(path)?;
            let root = literal::root_property(path, Some(budget))?;
            if !self.input.contains_key(root.as_ref()) {
                return Err(laravel::abort_with(
                    500,
                    materialize(Some(budget), path.len(), || {
                        format!("No property found for validation: [{path}]")
                    })?,
                ));
            }
        }
        Ok(())
    }

    async fn run(
        mut self,
        cx: &mut Cx,
        prefix: &str,
        validator: &mut Validator,
        budget: &SharedValidationBudget,
    ) -> Result<(bool, Props)> {
        cx.__check_request_limits()?;
        let (data, rules, fields) = {
            let mut limit = budget.lock().map_err(|_| laravel::abort(500))?;
            limit.check()?;
            if let Some(only) = self.only.as_deref()
                && let Some((pattern, _)) = self
                    .rules
                    .fields
                    .iter()
                    .find(|(pattern, field)| !field.rules.is_empty() && matches_selector(pattern, only))
            {
                scoped_input(&mut self.input, pattern, only, &mut limit)?;
            }
            let data = ParsedData::bounded(&self.input, &mut limit)?;
            let (rules, fields) = self
                .rules
                .compile(&data, self.only.as_deref(), false, &mut limit)?;
            (data, rules, fields)
        };
        let mut errors = rules.validate_bounded(&data, Some(budget)).await?;
        #[cfg(feature = "testing")]
        if cx.testing && !errors.is_empty() {
            let tagged = {
                let mut limit = budget.lock().map_err(|_| laravel::abort(500))?;
                self.rules
                    .compile(&data, self.only.as_deref(), true, &mut limit)?
                    .0
            };
            let tagged = tagged.validate_bounded(&data, Some(budget)).await;
            cx.__check_request_limits()?;
            if let Ok(tags) = tagged {
                for (key, names) in qualify_errors(budget, prefix, tags)? {
                    cx.failed_rules.entry(key).or_default().extend(names);
                }
            }
        }
        cx.__check_request_limits()?;
        for callback in std::mem::take(&mut validator.after) {
            crate::runtime::user_callback(|| callback(&self.input, &mut errors))?;
        }
        let valid = errors.is_empty();
        let qualified = qualify_errors(budget, prefix, errors)?;
        for (field, messages) in qualified {
            let mut messages = messages.into_iter();
            if let Some(message) = messages.next() {
                let bag = cx.validation_messages(field);
                if !bag.contains(&message) {
                    bag.push(message);
                }
                for message in messages {
                    if !bag.contains(&message) {
                        bag.push(message);
                    }
                }
            }
        }
        let upload_valid =
            crate::upload::validate_metadata(cx, &self.input, self.only.as_deref(), prefix).await?;
        Ok((
            valid && upload_valid,
            data.restore_bounded(
                validated_input_bounded(&data.input, &fields, Some(budget))?,
                Some(budget),
            )?,
        ))
    }
}

fn qualify_errors(
    budget: &SharedValidationBudget,
    prefix: &str,
    errors: ValidationErrors,
) -> Result<ValidationErrors> {
    let mut limit = budget.lock().map_err(|_| laravel::abort(500))?;
    errors
        .into_iter()
        .map(|(field, messages)| {
            let key = limit.qualify(prefix, &field)?;
            // After-callbacks may add their own messages. Account for retained output
            // without copying it again.
            for message in &messages {
                limit.charge_bytes(message.len())?;
            }
            Ok((key, messages))
        })
        .collect()
}

fn preserve_only_errors(
    cx: &mut Cx,
    prefix: &str,
    selector: &str,
    budget: &SharedValidationBudget,
) -> Result<ValidationErrors> {
    // Livewire builds a new MessageBag from errorBagExcept using the raw
    // selector, even when it selected no rules. Its constructor deduplicates
    // messages before either resetting the bag or merging it into a failure.
    let selector = budget
        .lock()
        .map_err(|_| laravel::abort(500))?
        .qualify(prefix, selector)?;
    cx.reset_error_bag(&[&selector]);
    let mut errors = cx.take_errors();
    for messages in errors.values_mut().filter(|messages| messages.len() > 1) {
        let unique: indexmap::IndexSet<_> = std::mem::take(messages).into_iter().collect();
        messages.extend(unique);
    }
    Ok(errors)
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
    fn rejects_dotted_declarations_and_selectors_before_recursing() {
        let declaration = "root.".repeat(20_000);
        let mut budget = ValidationBudget::unlimited();
        let input = Props::new();
        let data = ParsedData::new(&input);
        let rules = ValidationRules::new().field(&declaration, [("required", Rule::required())]);
        let error = rules.compile(&data, None, false, &mut budget).err().unwrap();
        assert_eq!(error.status(), 413);
        assert!(error.to_string().contains("exceeds 64 segments"));

        let rules = ValidationRules::new().field("root.*", [("required", Rule::required())]);
        assert_eq!(
            rules
                .compile(&data, Some(&declaration), false, &mut budget)
                .err()
                .unwrap()
                .status(),
            413
        );
        assert_eq!(
            scoped_input(&mut Props::new(), "root.*", &declaration, &mut budget)
                .unwrap_err()
                .status(),
            413
        );
    }

    #[tokio::test]
    async fn literal_dots_do_not_count_toward_declaration_depth() -> Result<()> {
        let key = "segment.".repeat(80) + "leaf";
        let declaration = format!("root.{}", key.replace('.', r"\."));
        let input = Props::from_iter([("root".into(), json!({ (key.as_str()): "" }))]);
        let mut budget = ValidationBudget::unlimited();
        let data = ParsedData::bounded(&input, &mut budget)?;
        let rules = ValidationRules::new().field(&declaration, [("required", Rule::required())]);
        let (compiled, _) = rules.compile(&data, None, false, &mut budget)?;
        let errors = compiled.validate(&data).await?;
        assert!(errors.contains_key(&format!("root.{key}")));
        Ok(())
    }

    #[tokio::test]
    async fn shared_regex_keeps_builder_flags_and_honors_field_message_overrides() -> Result<()> {
        let pattern = regex::RegexBuilder::new("^a$")
            .case_insensitive(true)
            .build()
            .unwrap();
        let rules = ValidationRules::new()
            .field(
                "items.*",
                [("regex", Rule::from(pattern).message("original :attribute"))],
            )
            .field("other.*", [("not_regex", Rule::not_regex("^a$").unwrap())])
            .message("items.1.regex", "override :attribute")
            .message("other.0.not_regex", "negative :attribute");
        let input =
            serde_json::from_value(serde_json::json!({"items": ["A", "B", "C"], "other": ["a", "b"]}))?;
        let data = ParsedData::new(&input);
        let (compiled, _) = rules.compile(&data, None, false, &mut ValidationBudget::unlimited())?;
        let errors = compiled.validate(&data).await?;
        assert_eq!(
            errors,
            ValidationErrors::from([
                ("items.1".into(), vec!["override items.1".into()]),
                ("items.2".into(), vec!["original items.2".into()]),
                ("other.0".into(), vec!["negative other.0".into()]),
            ])
        );
        Ok(())
    }

    #[tokio::test]
    async fn bounded_regex_rules_share_limits_and_keep_builder_flags() -> Result<()> {
        let pattern = r"\w+";
        assert!(bounded_regex(pattern, 1, 64 * 1024).is_err());
        assert!(bounded_not_regex(pattern, 1, 64 * 1024).is_err());

        let matcher = regex::RegexBuilder::new("^a$")
            .case_insensitive(true)
            .build()
            .unwrap();
        let rules = ValidationRules::new()
            .field("items.*", [("not_regex", not_regex_from(matcher))])
            .message("items.0.not_regex", "negative :attribute");
        let input = Props::from_iter([("items".into(), json!(["A", "B", 12.0, false]))]);
        let data = ParsedData::new(&input);
        let (compiled, _) = rules.compile(&data, None, false, &mut ValidationBudget::unlimited())?;
        let errors = compiled.validate(&data).await?;
        assert_eq!(errors.get("items.0").unwrap(), &["negative items.0"]);
        assert!(errors.contains_key("items.3"));
        assert_eq!(errors.len(), 2);
        Ok(())
    }

    #[test]
    fn expansion_charges_bytes_and_paths_across_declarations() -> Result<()> {
        let input = serde_json::from_value(json!({"rows": {"café": [{"a": 1, "b": 2}, {"a": 3, "b": 4}]}}))?;
        let data = ParsedData::new(&input);
        let rules = ValidationRules::new()
            .field("rows.*.*.a", [("required", Rule::required())])
            .field("rows.*.*.b", [("required", Rule::required())]);
        let bytes = 4 * concrete_path_bytes("rows.café.0.a".len(), 4);
        let expand = |budget: &mut ValidationBudget| {
            let first = concrete_fields(&data.input, "rows.*.*.a", budget)?;
            let second = concrete_fields(&data.input, "rows.*.*.b", budget)?;
            Ok::<_, laravel::Error>(first.len() + second.len())
        };
        assert_eq!(expand(&mut ValidationBudget::new(4, bytes))?, 4);
        for mut budget in [
            ValidationBudget::new(3, bytes),
            ValidationBudget::new(4, bytes - 1),
        ] {
            let error = expand(&mut budget).unwrap_err();
            assert!(error.is::<ExpansionLimit>());
            assert_eq!(error.status().as_u16(), 413);
        }
        let (_, paths) = rules.compile(&data, None, false, &mut ValidationBudget::unlimited())?;
        assert_eq!(paths.len(), 4);
        Ok(())
    }

    #[test]
    fn partial_scope_reserves_each_insert_and_array_conversion_before_allocating() {
        // A selector may keep a branch wildcard but fill a concrete index
        // inside every branch, including missing keys.
        let mut input = Props::from_iter([("rows".into(), json!([[], [], []]))]);
        let pattern = "rows.*.*.name";
        let selector = "rows.*.abcdefgh.name";
        let mut budget = ValidationBudget::new(10, "abcdefgh".len() + "name".len());
        assert!(scoped_input(&mut input, pattern, selector, &mut budget).is_err());
        assert_eq!(input["rows"], json!([{"abcdefgh":{"name":null}}, [], []]));
        assert!(budget.check().is_err());

        let mut input = Props::from_iter([("rows".into(), json!([[1, 2, 3]]))]);
        let mut budget = ValidationBudget::new(10, 2);
        assert!(scoped_input(&mut input, "rows.*.name", "rows.*.name", &mut budget).is_err());
        assert_eq!(input["rows"], json!([[1, 2, 3]]));
    }

    #[test]
    fn literal_keys_reserve_the_encoded_copy_before_allocating() -> Result<()> {
        let input = Props::from_iter([("rows".into(), json!({"a.*": "item"}))]);
        let mut budget = ValidationBudget::new(10, 32);
        assert!(ParsedData::bounded(&input, &mut budget).is_err());
        assert!(budget.check().is_err());
        assert_eq!(input["rows"], json!({"a.*": "item"}));

        let mut budget = ValidationBudget::new(10, 128);
        let data = ParsedData::bounded(&input, &mut budget)?;
        assert_eq!(data.restore(data.input.clone().into_owned()), input);
        Ok(())
    }

    #[test]
    fn wildcard_presentation_and_label_substitutions_share_an_allowance() {
        let input = Props::from_iter([("rows".into(), json!(["a", "b", "c"]))]);
        let data = ParsedData::new(&input);
        let rules = || ValidationRules::new().field("rows.*", [("required", Rule::required())]);
        let mut baseline = ValidationBudget::unlimited();
        assert!(rules().compile(&data, None, false, &mut baseline).is_ok());
        let bytes = usize::MAX - baseline.bytes + 46;
        let template = "A".repeat(25);
        let label = "B".repeat(25);
        for rules in [
            rules().message("rows.*.required", template),
            rules().attribute("rows.*", label.clone()),
            rules()
                .attribute("rows.*", label)
                .message("rows.*.required", ":attribute :Attribute :ATTRIBUTE"),
        ] {
            let mut budget = ValidationBudget::new(3, bytes);
            let Err(error) = rules.compile(&data, None, false, &mut budget) else {
                panic!("expanded presentation exceeded its allowance");
            };
            assert!(error.is::<ExpansionLimit>());
            assert_eq!(budget.paths, 0, "all concrete paths fit");
        }
    }

    #[test]
    fn dependent_padding_spends_one_allowance_across_rows() -> Result<()> {
        let rules = ValidationRules::new().field_with_paths(
            "rows.*",
            "required",
            DeferredRuleKind::Implicit,
            |path| {
                // Isolate formatting cost from message rendering.
                let _ = path("rows.%1$64s");
                Rule::required()
            },
        );
        let input = Props::from_iter([("rows".into(), json!(["a", "b"]))]);
        let data = ParsedData::new(&input);
        let (compiled, _) = rules.compile(&data, None, false, &mut ValidationBudget::unlimited())?;
        let limit = 240;
        let budget = Arc::new(Mutex::new(ValidationBudget::new(2, limit)));
        let mut rows = compiled.fields.values().flat_map(|field| field.rules.iter());
        for expected in [200, 413] {
            let Some(ConcreteRule::Dependent(rule)) = rows.next() else {
                panic!("expected a deferred wildcard match");
            };
            let result = rule.resolve(Some(&budget));
            assert_eq!(
                result.err().map_or(200, |error| error.status().as_u16()),
                expected
            );
        }
        assert!(budget.lock().unwrap().peak(limit) <= limit);
        Ok(())
    }

    #[test]
    fn deferred_rules_share_the_concrete_path_instead_of_copying_segments() -> Result<()> {
        let rules = ValidationRules::new()
            .field_with_paths("rows.*", "first", DeferredRuleKind::Ordinary, |_| Rule::string())
            .field_with_paths("rows.*", "second", DeferredRuleKind::Implicit, |_| {
                Rule::required()
            });
        let input = Props::from_iter([("rows".into(), json!({("a".repeat(4096)): "value"}))]);
        let data = ParsedData::new(&input);
        let (rules, fields) = rules.compile(&data, None, false, &mut ValidationBudget::new(1, 30_000))?;
        let (path, field) = rules.fields.first().unwrap();
        assert_eq!(field.rules.len(), 2);
        for rule in &field.rules {
            let ConcreteRule::Dependent(rule) = rule else {
                panic!("expected a deferred rule")
            };
            assert!(Arc::ptr_eq(path, &rule.path));
            assert!(Arc::ptr_eq(path, fields.first().unwrap().0));
        }
        Ok(())
    }

    #[test]
    fn wildcard_ready_rule_charges_retained_arguments_before_each_clone() {
        let input = Props::from_iter([("rows".into(), json!([{}, {}, {}, {}, {}, {}, {}, {}]))]);
        let data = ParsedData::new(&input);
        let key = "a".repeat(4096);
        let rules = ValidationRules::new().field("rows.*", [("allowed_keys", Rule::allowed_keys([key]))]);
        let limit = 12_500;
        let mut budget = ValidationBudget::new(10, limit);
        let error = rules.compile(&data, None, false, &mut budget).err().unwrap();
        assert_eq!(error.status(), 413);
        assert!(
            budget.peak(limit) < 3 * 4200,
            "paid for the description and fewer than three copies"
        );
    }

    #[tokio::test]
    async fn effective_ready_template_reserves_dependency_expansion_before_native_render() -> Result<()> {
        let label = "label ".repeat(512);
        for template in [
            ":other ".repeat(128),
            ":Other ".repeat(128),
            ":value ".repeat(128),
        ] {
            let label = label.clone();
            let comparison = if template.contains(":value") {
                "enable ".repeat(512)
            } else {
                "enable".into()
            };
            let input = Props::from_iter([("flag".into(), json!(&comparison)), ("name".into(), json!(""))]);
            let data = ParsedData::new(&input);
            let rules = ValidationRules::new()
                .field("name", [("required_if", Rule::required_if("flag", comparison))])
                .attribute("flag", label)
                .message("name.required_if", template);
            let limit = 48_000;
            let mut budget = ValidationBudget::new(10, limit);
            let (compiled, _) = rules.compile(&data, None, false, &mut budget)?;
            let budget = Arc::new(Mutex::new(budget));
            let error = compiled.validate_bounded(&data, Some(&budget)).await.unwrap_err();
            assert_eq!(error.status(), 413);
            let budget = budget.lock().unwrap();
            assert!(budget.peak(limit) < 48_000);
        }
        Ok(())
    }

    #[test]
    fn qualified_error_keys_pay_for_each_prefix_before_allocating() {
        let errors =
            ValidationErrors::from([("one".into(), vec!["x".into()]), ("two".into(), vec!["x".into()])]);
        let prefix = "p".repeat(2048);
        let limit = 3000;
        let budget = Arc::new(Mutex::new(ValidationBudget::new(10, limit)));
        let error = qualify_errors(&budget, &prefix, errors).unwrap_err();
        assert_eq!(error.status(), 413);
        assert_eq!(
            budget.lock().unwrap().peak(limit),
            prefix.len() + ".one".len() + 1
        );
    }

    #[test]
    fn literal_input_rejects_large_arbitrary_precision_numbers_before_copying() -> Result<()> {
        let number = "9".repeat(4096).parse::<serde_json::Number>()?;
        let input = Props::from_iter([("literal.key".into(), Value::Number(number))]);
        let limit = 100;
        let mut budget = ValidationBudget::new(10, limit);
        let error = ParsedData::bounded(&input, &mut budget).err().unwrap();
        assert_eq!(error.status(), 413);
        assert!(budget.peak(limit) < 100);
        Ok(())
    }

    #[tokio::test]
    async fn default_expansion_budget_accepts_a_nested_order_form() -> Result<()> {
        let input = serde_json::from_value(json!({
            "order": {"items": vec![json!({"sku": "A-001", "quantity": 3}); 200]},
        }))?;
        let data = ParsedData::new(&input);
        let rules = ValidationRules::new()
            .field("order.items.*.sku", [("required", Rule::required())])
            .field("order.items.*.quantity", [("required", Rule::required())]);
        let config = crate::OxwireConfig::default();
        let mut budget = ValidationBudget::new(config.max_validation_paths, config.max_validation_path_bytes);
        let (compiled, paths) = rules.compile(&data, None, false, &mut budget)?;
        assert_eq!(paths.len(), 400);
        let budget = Arc::new(Mutex::new(budget));
        assert!(compiled.validate_bounded(&data, Some(&budget)).await?.is_empty());
        Ok(())
    }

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
            let (_, fields) = rules
                .compile(&data, None, false, &mut ValidationBudget::unlimited())
                .unwrap_or_else(|error| panic!("{error}"));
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
        let (_, fields) = rules
            .compile(&data, Some("items"), false, &mut ValidationBudget::unlimited())
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(data.restore(validated_input(&data.input, &fields)), input);

        let rules = ValidationRules::new()
            .field("items", [("list", Rule::list())])
            .field("items.*.details.*.name", [("required", Rule::required())]);
        let data = ParsedData::new(&input);
        let (_, fields) = rules
            .compile(&data, None, false, &mut ValidationBudget::unlimited())
            .unwrap_or_else(|error| panic!("{error}"));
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
        let (compiled, fields) = rules
            .compile(&data, None, false, &mut ValidationBudget::unlimited())
            .unwrap_or_else(|error| panic!("{error}"));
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
        let (compiled, _) = rules
            .compile(&data, None, false, &mut ValidationBudget::unlimited())
            .unwrap_or_else(|error| panic!("{error}"));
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
        let (compiled, _) = rules
            .compile(&data, None, false, &mut ValidationBudget::unlimited())
            .unwrap_or_else(|error| panic!("{error}"));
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
            "../tests/fixtures/native/literal-validation/wildcards.json"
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
            let Some(input) = InputValue::from(data.clone()).as_object().cloned() else {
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
            let hook = std::cell::Cell::new(after.clone());
            cx.with_validator(move |validator| {
                let hook = hook.into_inner();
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
            "../tests/fixtures/native/literal-validation/wildcards.json"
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
            .field_with_paths(
                "items.a.b.name",
                "required_with",
                DeferredRuleKind::Implicit,
                |path| Rule::required_with([path(r"items.a\.b.flag")]),
            )
            .field_with_paths(
                "items.a.b.literal_required",
                "required_if",
                DeferredRuleKind::Implicit,
                |path| Rule::required_if(path(r"items.a\.b.flag"), "go"),
            )
            .field(
                r"items.a\.b.nested_required",
                [("required_with", Rule::required_with(["items.a.b.flag"]))],
            )
            .field("confirm", [("same", Rule::same("account"))])
            .field(
                "groups.*.items.*.name",
                [("required_if", Rule::required_if("account", "main"))],
            )
            .field_with_paths(
                "groups.*.items.*.details",
                "required_with",
                DeferredRuleKind::Implicit,
                |path| Rule::required_with([path("groups.*.items.*.flag")]),
            )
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
        let (compiled, _) = rules
            .compile(&data, None, false, &mut ValidationBudget::unlimited())
            .unwrap_or_else(|error| panic!("{error}"));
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
            let (compiled, _) = rules
                .compile(&data, None, false, &mut ValidationBudget::unlimited())
                .unwrap_or_else(|error| panic!("{error}"));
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
        let (compiled, fields) = rules
            .compile(&data, None, false, &mut ValidationBudget::unlimited())
            .unwrap_or_else(|error| panic!("{error}"));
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
        let mut scoped = input.clone();
        scoped_input(
            &mut scoped,
            rule,
            "items.1.name",
            &mut ValidationBudget::unlimited(),
        )
        .unwrap();
        assert_eq!(
            json!(scoped),
            json!({
                "items": {"1": {"name": "second", "email": "a@example.test"}},
                "account": "main",
            })
        );
        let mut missing = input.clone();
        scoped_input(
            &mut missing,
            rule,
            "items.3.name",
            &mut ValidationBudget::unlimited(),
        )
        .unwrap();
        assert_eq!(
            json!(missing),
            json!({"items": {"3": {"name": null}}, "account": "main"})
        );
        let mut all = input.clone();
        scoped_input(&mut all, rule, rule, &mut ValidationBudget::unlimited()).unwrap();
        assert_eq!(all, input);
    }
}

#[cfg(test)]
mod round7;
