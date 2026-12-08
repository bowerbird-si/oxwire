use std::sync::{Arc, Mutex};

use laravel::validation::{Field, RuleError, ValidationRule};

use super::{
    ConcreteRule, SharedValidationBudget, ValidationErrors,
    dependent::{self, Outcome, Stop},
    message_case, reserve_presentation,
};
use crate::__adapter::Props;

/// One ledger per validation pass. Only fields needing deferred rules or
/// sharing a public error key use it. Native fields keep the native loop.
#[derive(Default)]
pub(super) struct Ledger {
    pub(super) compound: ValidationErrors,
    failed: std::collections::HashSet<String>,
    implicit: std::collections::HashSet<String>,
}

pub(super) struct Ordered {
    pub(super) path: Arc<[String]>,
    pub(super) input: Option<Arc<Props>>,
    pub(super) public: String,
    pub(super) label_bytes: Option<usize>,
    pub(super) native_labels: Arc<std::collections::HashMap<String, usize>>,
    pub(super) rules: Vec<ConcreteRule>,
    pub(super) nullable: bool,
    pub(super) collides: bool,
    pub(super) ledger: Arc<Mutex<Ledger>>,
    pub(super) budget: Option<SharedValidationBudget>,
}

impl ValidationRule for Ordered {
    fn implicit(&self) -> bool {
        // A reached dependent rule expands its parameters even if Laravel
        // then skips its check on missing, blank or nullable input.
        true
    }

    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let (prior_error, prior_implicit) = {
            let ledger = self.ledger.lock().unwrap_or_else(|error| error.into_inner());
            (
                ledger.failed.contains(&self.public),
                ledger.implicit.contains(&self.public),
            )
        };
        // Laravel inspects the rule list for Bail and implicit rule names, not
        // their parameters. An ordinary failure alone never stops this loop.
        let bail = self.rules.iter().any(ConcreteRule::is_bail);
        let inherited_implicit_stop =
            prior_implicit && self.rules.iter().any(ConcreteRule::declares_implicit);
        let mut errors = indexmap::IndexSet::new();
        let label_bytes = self
            .label_bytes
            .unwrap_or_else(|| field.name.len().saturating_mul(3));
        let mut failed_implicit = false;
        for rule in &self.rules {
            let has_error = prior_error || !errors.is_empty();
            let outcome = match rule {
                ConcreteRule::Ready(rule) => {
                    let kind = &rule.description.kind;
                    if dependent::skips(&rule.native, field, self.nullable)?
                        || (kind == "Database" && has_error)
                    {
                        Outcome::default()
                    } else {
                        let messages =
                            if let Some(input) = self.input.as_ref().filter(|_| kind == "StrongPassword") {
                                message_case::reserve_native(
                                    self.budget.as_ref(),
                                    &rule.description,
                                    rule.template.as_deref(),
                                    field,
                                    label_bytes,
                                    &self.native_labels,
                                )?;
                                let native = super::materialize(
                                    self.budget.as_ref(),
                                    rule.description.clone_bytes,
                                    || rule.native.clone(),
                                )?;
                                dependent::native_messages(
                                    native,
                                    field,
                                    input,
                                    &self.path,
                                    &[],
                                    &[],
                                    self.budget.as_ref(),
                                )
                                .await?
                            } else {
                                message_case::validate_ready(
                                    rule,
                                    field,
                                    self.budget.as_ref(),
                                    label_bytes,
                                    &self.native_labels,
                                )
                                .await?
                            };
                        Outcome {
                            messages,
                            stop: Stop::from_rule(&rule.native, kind),
                        }
                    }
                }
                ConcreteRule::Dependent(rule) => {
                    rule.validate(
                        field,
                        self.nullable,
                        self.budget.as_ref(),
                        label_bytes,
                        &self.native_labels,
                    )
                    .await?
                }
            };
            let failed = !outcome.messages.is_empty();
            for message in outcome.messages {
                reserve_presentation(self.budget.as_ref(), message.len())?;
                errors.insert(message);
            }
            failed_implicit |= failed && outcome.stop == Stop::Implicit;

            // Laravel checks the stop condition after visiting a rule, even
            // when the first rule shares a public path that already failed.
            if (failed && outcome.stop != Stop::No)
                || (bail && (has_error || failed))
                || inherited_implicit_stop
            {
                break;
            }
        }
        if errors.is_empty() {
            return Ok(());
        }
        let bytes = errors
            .iter()
            .fold(0_usize, |bytes, text| bytes.saturating_add(text.len()));
        let report = super::materialize(self.budget.as_ref(), bytes, || {
            errors.iter().map(String::as_str).collect::<String>()
        })?;
        let mut ledger = self.ledger.lock().unwrap_or_else(|error| error.into_inner());
        if self.collides {
            reserve_presentation(
                self.budget.as_ref(),
                self.public.len().saturating_mul(1 + usize::from(failed_implicit)),
            )?;
            if failed_implicit {
                ledger.implicit.insert(self.public.clone());
            }
            ledger.failed.insert(self.public.clone());
        }
        if errors.len() > 1 {
            reserve_presentation(self.budget.as_ref(), field.name.len())?;
            ledger
                .compound
                .insert(field.name.to_owned(), errors.into_iter().collect());
        }
        // Keep the native validator's field and message byte limits in effect.
        // The individual messages are restored from the ledger, not parsed
        // out of this report.
        Err(RuleError::invalid(report))
    }
}
