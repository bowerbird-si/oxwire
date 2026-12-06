use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use laravel::validation::{
    __private::{Decoded, Project, ProjectContext},
    Field, Rule, RuleError, Validate, ValidationError, ValidationRule,
};

use super::{ConcreteRules, FrameworkRules, Props, Value, at};

// The framework's untyped dotted lookup has no escape syntax. Its structural
// validator does support literal object keys through a field's serde aliases.
// Use that walker instead, binding aliases in the schema rather than adding
// keys to the input. The original Rule goes to the native evaluator unchanged.
tokio::task_local! {
    static SCOPES: Vec<ScopeRules>;
}

struct Scope<const N: usize>;

impl<const N: usize> Project for Scope<N> {
    fn project<'a>(
        &'a self,
        _: Option<&'a laravel::validation::InputValue>,
        _: &ProjectContext,
    ) -> Decoded<'a> {
        Decoded::Missing
    }
}

impl<const N: usize> Validate for Scope<N> {
    fn declared_rules() -> FrameworkRules {
        // The framework calls __schema once for each scope along the raw
        // validation route. Return the prebuilt schema for that level.
        SCOPES.with(|scopes| scopes[N].build())
    }
}

enum ScopeRules {
    Leaf {
        field: ConcreteRules,
        key: String,
        alias: Option<(String, String)>,
    },
    Parent {
        attach: Attach,
        key: String,
        lookup: String,
        actual: String,
    },
}

impl ScopeRules {
    fn build(&self) -> FrameworkRules {
        match self {
            Self::Leaf { field, key, alias } => {
                let mut rules = FrameworkRules::new();
                if let Some((lookup, actual)) = alias {
                    rules = rules.alias(lookup, actual);
                }
                field.clone().install(rules, key)
            }
            Self::Parent {
                attach,
                key,
                lookup,
                actual,
            } => attach(FrameworkRules::new().alias(lookup, actual), key),
        }
    }
}

type Attach = fn(FrameworkRules, &str) -> FrameworkRules;

fn attach<const N: usize>(rules: FrameworkRules, key: &str) -> FrameworkRules {
    rules.nested::<Scope<N>>(key)
}

macro_rules! scopes {
    ($($n:literal),*) => { [$(attach::<$n>),*] };
}

// Ordinary path segments (including array indices) are consumed in one step.
// This table is only indexed once per literal-dot segment.
const ATTACH: [Attach; 128] = scopes!(
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
    29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54,
    55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80,
    81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105,
    106, 107, 108, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 120, 121, 122, 123, 124, 125, 126,
    127
);

pub(super) async fn validate(
    input: &Props,
    path: &[String],
    field: ConcreteRules,
) -> std::result::Result<(), ValidationError> {
    let (root, rest) = path
        .split_first()
        .ok_or_else(|| ValidationError::Failed(laravel::abort_with(500, "validation path has no root")))?;
    let Some(first) = rest.iter().position(|key| key.contains('.')) else {
        unreachable!("literal route has a literal segment");
    };
    let split = first + 1;
    let prefix = path[..split].join(".");
    let mut ancestors = Vec::new();
    let mut remaining = &path[split..];
    let mut value = input.get(root).and_then(|value| descend(value, &rest[..first]));
    let mut missing = false;
    while let Some(next) = remaining[1..].iter().position(|key| key.contains('.')) {
        let end = next + 1;
        let object = value.and_then(Value::as_object);
        let lookup = private_key(object);
        let declaration = remaining[1..end].iter().fold(lookup.clone(), |mut name, key| {
            name.push('.');
            name.push_str(key);
            name
        });
        ancestors.push((declaration, lookup, remaining[0].as_str()));
        value = value.and_then(|value| descend(value, &remaining[..end]));
        remaining = &remaining[end..];
    }
    let object = value.and_then(Value::as_object);
    let lookup = private_key(object);
    let tail = &remaining[1..];
    let native = if tail.is_empty() {
        ScopeRules::Leaf {
            field,
            key: lookup.clone(),
            alias: Some((lookup, remaining[0].clone())),
        }
    } else {
        let entry = value.and_then(|value| at(value, &remaining[0]));
        if entry.is_some_and(Value::is_object) {
            let key = tail.join(".");
            ancestors.push((lookup.clone(), lookup, remaining[0].as_str()));
            ScopeRules::Leaf {
                field,
                key,
                alias: None,
            }
        } else if entry.and_then(|value| descend(value, tail)).is_some() {
            ScopeRules::Leaf {
                field,
                key: format!("{lookup}.{}", tail.join(".")),
                alias: Some((lookup, remaining[0].clone())),
            }
        } else if value
            .and_then(|value| {
                remaining
                    .join(".")
                    .split('.')
                    .try_fold(value, |value, key| at(value, key))
            })
            .is_none()
        {
            // The public spelling is absent too, so no adapter is necessary.
            ScopeRules::Leaf {
                field,
                key: remaining.join("."),
                alias: None,
            }
        } else {
            // A dotted runtime rule under an existing literal key still runs
            // implicit checks if the rest of the path is missing. Bind an
            // absent name in this scope and present the real path to the rule.
            // Non-implicit (including compound) rules are skipped by the
            // native validator before this adapter is invoked.
            missing = true;
            let name = path.join(".");
            let stopped = Arc::new(AtomicBool::new(false));
            let field = ConcreteRules {
                rules: field
                    .rules
                    .into_iter()
                    .map(|(kind, rule)| {
                        if kind == "bail" {
                            return (kind, rule);
                        }
                        let presence = [
                            "required",
                            "present",
                            "accepted",
                            "declined",
                            "missing",
                            "prohibited",
                        ]
                        .into_iter()
                        .any(|base| {
                            kind == base || kind.strip_prefix(base).is_some_and(|tail| tail.starts_with('_'))
                        });
                        let rule = Rule::custom(MissingField {
                            name: name.clone(),
                            rule,
                            presence,
                            stopped: stopped.clone(),
                        });
                        (kind, rule)
                    })
                    .collect(),
                ..field
            };
            ScopeRules::Leaf {
                field,
                key: lookup,
                alias: None,
            }
        }
    };
    if ancestors.len() >= ATTACH.len() {
        return Err(ValidationError::Failed(laravel::abort_with(
            500,
            "too many nested literal keys in validation path",
        )));
    }
    let mut schemas = vec![native];
    for (depth, (key, lookup, actual)) in ancestors.into_iter().rev().enumerate() {
        schemas.push(ScopeRules::Parent {
            attach: ATTACH[depth],
            key,
            lookup,
            actual: actual.to_owned(),
        });
    }
    let root = ATTACH[schemas.len() - 1](FrameworkRules::new(), &prefix);
    let result = SCOPES.scope(schemas, root.validate(input)).await;
    if missing && let Err(ValidationError::Invalid(errors)) = result {
        let mut mapped = laravel::validation::InvalidInput::new();
        let name = path.join(".");
        for message in errors.errors().values().flatten() {
            mapped.add(&name, message);
        }
        return Err(ValidationError::Invalid(mapped));
    }
    result
}

fn descend<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(value, |value, key| at(value, key))
}

fn private_key(object: Option<&Props>) -> String {
    let mut key = String::from("\0");
    while object.is_some_and(|object| object.contains_key(&key)) {
        key.push('_');
    }
    key
}

struct MissingField {
    name: String,
    rule: Rule,
    presence: bool,
    stopped: Arc<AtomicBool>,
}

impl ValidationRule for MissingField {
    fn implicit(&self) -> bool {
        self.rule.implicit()
    }

    async fn validate(&self, field: &Field<'_>) -> std::result::Result<(), RuleError> {
        if self.stopped.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut field = *field;
        field.name = &self.name;
        let result = self.rule.validate(&field).await;
        if self.presence && matches!(result, Err(RuleError::Invalid(_))) {
            self.stopped.store(true, Ordering::Relaxed);
        }
        result
    }
}
