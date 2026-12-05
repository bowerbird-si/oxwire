use std::{
    collections::BTreeMap,
    future::{Future, IntoFuture},
    pin::Pin,
};

use laravel::validation::{Rules as FrameworkRules, ValidationError};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::{Cx, Result};

/// Field errors in the component's default validation bag.
///
/// ```
/// use oxwire::ValidationErrors;
/// let errors = ValidationErrors::from([("title".into(), vec!["Required".into()])]);
/// assert!(errors.contains_key("title"));
/// ```
pub type ValidationErrors = BTreeMap<String, Vec<String>>;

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
    /// Build the framework rules for all declared fields.
    fn rules() -> FrameworkRules {
        Self::__rules(None, false).0
    }

    #[doc(hidden)]
    fn __rules(only: Option<&str>, live_only: bool) -> (FrameworkRules, Vec<&'static str>);

    #[doc(hidden)]
    fn __tagged_rules(_: Option<&str>, _: bool) -> Option<FrameworkRules> {
        None
    }
}

/// A component validation operation. Await it to run the rules.
///
/// ```
/// # #[derive(serde::Serialize, oxwire::Rules)]
/// # struct Form { #[rules(required)] title: String }
/// async fn save(cx: &mut oxwire::Cx, form: &Form) -> oxwire::Result<()> {
///     cx.validate(form).prefix("form").await?;
///     Ok(())
/// }
/// ```
pub struct Validate<'a> {
    cx: &'a mut Cx,
    prefix: String,
    plan: Result<ValidationPlan>,
    only: bool,
}

impl<'a> Validate<'a> {
    pub(crate) fn new<T: Rules>(cx: &'a mut Cx, state: &T, only: Option<&str>) -> Self {
        Self {
            cx,
            prefix: String::new(),
            plan: ValidationPlan::new(state, only, false),
            only: only.is_some(),
        }
    }

    /// Prefix message keys with a form or property path, such as `form.title`.
    #[must_use]
    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }
}

impl<'a> IntoFuture for Validate<'a> {
    type Output = Result<()>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send + 'a>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let plan = self.plan?;
            if !self.only {
                self.cx.clear_error_scope(&self.prefix);
            }
            let upload_input = plan.input.clone();
            let upload_only = plan.only.clone();
            let valid = plan.apply(self.cx, &self.prefix).await?;
            let upload_valid = crate::upload::validate_metadata(
                self.cx,
                &upload_input,
                upload_only.as_deref(),
                &self.prefix,
            )
            .await?;
            if valid && upload_valid {
                Ok(())
            } else {
                Err(laravel::Error::new(422, Rejected))
            }
        })
    }
}

/// A rule plan with an owned snapshot of the containing struct.
pub struct ValidationPlan {
    rules: FrameworkRules,
    fields: Vec<&'static str>,
    only: Option<String>,
    #[cfg(feature = "testing")]
    tagged: fn(Option<&str>, bool) -> Option<FrameworkRules>,
    #[cfg(feature = "testing")]
    selection: (Option<String>, bool),
    input: Map<String, Value>,
}

impl ValidationPlan {
    fn new<T: Rules>(state: &T, field: Option<&str>, live_only: bool) -> Result<Self> {
        let (rules, fields) = T::__rules(field, live_only);
        let Value::Object(input) = crate::component::action_value(state)? else {
            return Err(laravel::abort_with(500, "Oxwire validation requires an object"));
        };
        Ok(Self {
            rules,
            fields,
            only: field.map(str::to_owned),
            input,
            #[cfg(feature = "testing")]
            tagged: T::__tagged_rules,
            #[cfg(feature = "testing")]
            selection: (field.map(str::to_owned), live_only),
        })
    }

    /// Check only the selected rules, but resolve comparisons against the entire object.
    pub async fn apply(self, cx: &mut Cx, prefix: &str) -> Result<bool> {
        if self.fields.is_empty() {
            return Ok(true);
        }
        let result = self.rules.validate(&self.input).await;
        for field in self.fields {
            cx.clear_error_scope(&qualified(prefix, field));
        }
        match result {
            Ok(()) => Ok(true),
            Err(ValidationError::Failed(error)) => Err(error),
            Err(ValidationError::Invalid(errors)) => {
                // Laravel 0.2 exposes messages, not failed identifiers. For
                // derived built-in rules only, run the same rule plan with
                // rule names as its messages, and only on a test request.
                #[cfg(feature = "testing")]
                if cx.testing
                    && let Some(tagged) = (self.tagged)(self.selection.0.as_deref(), self.selection.1)
                    && let Err(ValidationError::Invalid(tags)) = tagged.validate(&self.input).await
                {
                    for (field, names) in tags.errors() {
                        cx.failed_rules.insert(qualified(prefix, field), names.clone());
                    }
                }
                for (field, messages) in errors.errors() {
                    let field = qualified(prefix, field);
                    for message in messages {
                        cx.add_error(field.clone(), message.clone());
                    }
                }
                Ok(false)
            }
        }
    }
}

fn qualified(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.into()
    } else {
        format!("{prefix}.{name}")
    }
}

/// Optional rules dispatch from a generated component for a concrete field type.
pub struct RulesTarget<'a, T>(pub &'a T);

impl<T: Rules> RulesTarget<'_, T> {
    /// Prepare a model with a rule derive, filtering the rules without filtering its input.
    pub fn live(self, field: Option<&str>, all: bool) -> Result<Option<ValidationPlan>> {
        Ok(Some(ValidationPlan::new(self.0, field, !all)?))
    }
}

/// No rules by default, including on an ordinary Wire field.
pub trait NoRules {
    /// A type without a rule derive needs no validation.
    fn live(self, field: Option<&str>, all: bool) -> Result<Option<ValidationPlan>>;
}

impl<T> NoRules for RulesTarget<'_, T> {
    fn live(self, _: Option<&str>, _: bool) -> Result<Option<ValidationPlan>> {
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
