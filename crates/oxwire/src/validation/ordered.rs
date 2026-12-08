use std::sync::{Arc, Mutex};

use laravel::validation::{Field, RuleError, ValidationRule};

use super::{
    ConcreteRule, SharedPathBudget, ValidationErrors,
    dependent::{self, Outcome, Stop},
    literal, message_case, reserve_presentation,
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
    pub(super) path: Vec<String>,
    pub(super) input: Option<Arc<Props>>,
    pub(super) public: String,
    pub(super) rules: Vec<ConcreteRule>,
    pub(super) nullable: bool,
    pub(super) collides: bool,
    pub(super) ledger: Arc<Mutex<Ledger>>,
    pub(super) budget: Option<SharedPathBudget>,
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
        let mut failed_implicit = false;
        for rule in &self.rules {
            let has_error = prior_error || !errors.is_empty();
            let outcome = match rule {
                ConcreteRule::Ready(rule) => {
                    let kind = literal::rule_kind(rule);
                    if dependent::skips(rule, field, self.nullable) || (kind == "Database" && has_error) {
                        Outcome::default()
                    } else {
                        let messages =
                            if let Some(input) = self.input.as_ref().filter(|_| kind == "StrongPassword") {
                                dependent::native_messages(rule.clone(), field, input, &self.path, &[], &[])
                                    .await?
                            } else {
                                message_case::validate_ready(rule, field, &kind, self.budget.as_ref()).await?
                            };
                        Outcome {
                            messages,
                            stop: Stop::from_rule(rule, &kind),
                        }
                    }
                }
                ConcreteRule::Dependent(rule) => {
                    rule.validate(field, self.nullable, self.budget.as_ref()).await?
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
        let report = errors.iter().map(String::as_str).collect::<String>();
        let mut ledger = self.ledger.lock().unwrap_or_else(|error| error.into_inner());
        if self.collides {
            if failed_implicit {
                ledger.implicit.insert(self.public.clone());
            }
            ledger.failed.insert(self.public.clone());
        }
        if errors.len() > 1 {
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
