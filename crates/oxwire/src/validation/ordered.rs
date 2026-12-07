use std::sync::{Arc, Mutex, OnceLock};

use laravel::validation::{Field, Rule, RuleError, ValidationRule};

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
        // A lookahead and a reached rule share an expansion, but no
        // wildcard row keeps those strings alive while the next row runs.
        let resolved: Vec<OnceLock<Box<dependent::Resolved>>> =
            self.rules.iter().map(|_| OnceLock::new()).collect();
        let stops_on_error = OnceLock::new();
        let has_stopping_rule = || {
            let matches = |rule: &Rule| {
                let kind = literal::rule_kind(rule);
                kind == "Bail" || (prior_implicit && Stop::from_rule(rule, &kind) == Stop::Implicit)
            };
            // Inspect known traits first. In particular, an explicit bail
            // settles the decision without invoking any later factory.
            self.rules.iter().zip(&resolved).any(|(rule, slot)| match rule {
                ConcreteRule::Ready(rule) => matches(rule),
                ConcreteRule::Dependent(_) => slot.get().is_some_and(|resolved| matches(&resolved.rule)),
            }) || self.rules.iter().zip(&resolved).any(|(rule, slot)| {
                if let ConcreteRule::Dependent(rule) = rule {
                    slot.get().is_none() && matches(&slot.get_or_init(|| Box::new(rule.resolve())).rule)
                } else {
                    false
                }
            })
        };
        let mut errors = indexmap::IndexSet::new();
        let mut failed_implicit = false;
        for (rule, slot) in self.rules.iter().zip(&resolved) {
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
                                dependent::native_messages(rule.clone(), field, input, &self.path, &[], &[])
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
                ConcreteRule::Dependent(rule) => {
                    let resolved = slot.get_or_init(|| Box::new(rule.resolve()));
                    rule.validate(resolved, field, self.nullable).await?
                }
            };
            let failed = !outcome.messages.is_empty();
            errors.extend(outcome.messages);
            failed_implicit |= failed && outcome.stop == Stop::Implicit;

            // Laravel always runs the first rule of this encoded attribute.
            // Only afterwards can a failure on its restored path stop it.
            if (failed && outcome.stop != Stop::No)
                || ((prior_error || prior_implicit || failed)
                    && *stops_on_error.get_or_init(has_stopping_rule))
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
