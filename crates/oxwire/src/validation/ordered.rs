use std::sync::{Arc, Mutex};

use laravel::validation::{Field, RuleError, ValidationRule};

use super::{
    ConcreteRule, ValidationErrors,
    dependent::{self, Outcome, Stop},
    literal, message_case,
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
        let traits = std::sync::OnceLock::new();
        let traits = || {
            *traits.get_or_init(|| {
                self.rules.iter().map(ConcreteRule::traits).fold(
                    (false, false),
                    |(bail, implicit), (next_bail, next_implicit)| {
                        (bail || next_bail, implicit || next_implicit)
                    },
                )
            })
        };
        let mut errors = indexmap::IndexSet::new();
        let mut failed_implicit = false;
        for rule in &self.rules {
            let outcome = match rule {
                ConcreteRule::Ready(rule) => {
                    let kind = literal::rule_kind(rule);
                    if dependent::skips(rule, field, self.nullable)
                        || (kind == "Database" && (prior_error || !errors.is_empty()))
                    {
                        Outcome::default()
                    } else {
                        let messages =
                            if let Some(input) = self.input.as_ref().filter(|_| kind == "StrongPassword") {
                                dependent::native_messages(
                                    rule.clone(),
                                    field,
                                    input,
                                    &self.path,
                                    &[],
                                    Vec::new(),
                                )
                                .await?
                            } else {
                                message_case::validate_ready(rule, field, &kind).await?
                            };
                        Outcome {
                            messages,
                            stop: Stop::from_rule(rule, &kind),
                        }
                    }
                }
                ConcreteRule::Dependent(rule) => rule.validate(field, self.nullable).await?,
            };
            let failed = !outcome.messages.is_empty();
            errors.extend(outcome.messages);
            failed_implicit |= failed && outcome.stop == Stop::Implicit;

            // Laravel always runs the first rule of this encoded attribute.
            // Only afterwards can a failure on its restored path stop it.
            if (prior_error && traits().0)
                || (prior_implicit && traits().1)
                || (failed && (outcome.stop != Stop::No || traits().0))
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
