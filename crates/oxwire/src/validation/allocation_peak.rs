use std::{
    alloc::System,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

use laravel::validation::{Field, InputValue, RuleError, ValidationRule};
use tracking_allocator::{
    AllocationGroupId, AllocationGroupToken, AllocationRegistry, AllocationTracker, Allocator,
};

use super::*;

#[global_allocator]
static ALLOCATOR: Allocator<System> = Allocator::system();

static GROUP: Mutex<Option<AllocationGroupId>> = Mutex::new(None);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counter;

impl AllocationTracker for Counter {
    fn allocated(&self, _: usize, bytes: usize, _: usize, group: AllocationGroupId) {
        if *GROUP.lock().unwrap() == Some(group) {
            let live = LIVE.fetch_add(bytes, Relaxed) + bytes;
            PEAK.fetch_max(live, Relaxed);
        }
    }

    fn deallocated(&self, _: usize, bytes: usize, _: usize, origin: AllocationGroupId, _: AllocationGroupId) {
        if *GROUP.lock().unwrap() == Some(origin) {
            LIVE.fetch_sub(bytes, Relaxed);
        }
    }
}

struct Rejection(&'static str);
impl ValidationRule for Rejection {
    async fn validate(&self, field: &Field<'_>) -> std::result::Result<(), RuleError> {
        let Some(value) = field.get("replacement").and_then(InputValue::as_str) else {
            panic!("test input is missing a replacement");
        };
        Err(reject_with(field, &self.0.repeat(512), &[("text", value)]))
    }
}

// Measure validation's Rust heap, excluding the existing request input and
// developer declarations. A fresh group excludes unrelated unit test threads.
async fn measure(input: &Props, rules: &ValidationRules, bytes: usize) -> (Result<ValidationErrors>, usize) {
    let mut group = AllocationGroupToken::register().unwrap();
    *GROUP.lock().unwrap() = Some(group.id());
    LIVE.store(0, Relaxed);
    PEAK.store(0, Relaxed);
    let guard = group.enter();
    let result = async {
        let budget = Arc::new(Mutex::new(ValidationBudget::new(5000, bytes)));
        let (data, compiled) = {
            let mut limit = budget.lock().unwrap();
            let data = ParsedData::bounded(input, &mut limit)?;
            let (compiled, _) = rules.compile(&data, None, false, &mut limit)?;
            (data, compiled)
        };
        compiled.validate_bounded(&data, Some(&budget)).await
    }
    .await;
    drop(guard);
    *GROUP.lock().unwrap() = None;
    (result, PEAK.load(Relaxed))
}

#[tokio::test]
async fn validation_peak_stays_under_budget_plus_fixed_overhead() -> Result<()> {
    AllocationRegistry::set_global_tracker(Counter).unwrap();
    AllocationRegistry::enable_tracking();

    const EXTRA: usize = 512 * 1024;
    const SMALL: usize = 128 * 1024;
    let input = |value| Props::from_iter([("items".into(), value)]);

    let required = ValidationRules::new().field("items.*.name", [("required", Rule::required())]);
    let wildcard = input(serde_json::json!(vec![serde_json::json!({}); 4096]));
    let (result, peak) = measure(&wildcard, &required, SMALL).await;
    assert_eq!(result.unwrap_err().status(), 413);
    assert!((1..=SMALL + EXTRA).contains(&peak), "wildcard peak {peak}");

    let keys: Props = (0..256)
        .map(|i| (format!("{i}.{}", "x".repeat(1024)), serde_json::json!({})))
        .collect();
    let (result, peak) = measure(&input(Value::Object(keys)), &required, SMALL).await;
    assert_eq!(result.unwrap_err().status(), 413);
    assert!((1..=SMALL + EXTRA).contains(&peak), "long key peak {peak}");

    let errors = input(serde_json::json!(vec![serde_json::json!({}); 768]));
    const MANY_ERRORS: usize = 3 * 1024 * 1024;
    let (result, peak) = measure(&errors, &required, MANY_ERRORS).await;
    assert_eq!(result?.len(), 768);
    assert!((1..=MANY_ERRORS + EXTRA).contains(&peak), "error bag peak {peak}");

    let pattern = r"\b\w{16}\b";
    let regex = bounded_regex(pattern, 2 * 1024 * 1024, 64 * 1024)
        .map_err(|error| laravel::Error::new(500, error))?;
    let rules = ValidationRules::new().field("items.*", [("regex", regex)]);
    const REGEX: usize = 12 * 1024 * 1024;
    let candidate = "é".repeat(16);
    let matches = input(serde_json::json!(vec![candidate; 4096]));
    let (result, peak) = measure(&matches, &rules, REGEX).await;
    assert!(result?.is_empty());
    assert!(
        (1..=REGEX + EXTRA).contains(&peak),
        "4096 regex matches peak {peak}"
    );

    for (label, placeholder, fill) in [
        ("custom rejection", ":text ", "a"),
        ("custom uppercase rejection", ":TEXT ", "\u{0390}"),
        ("custom titlecase rejection", ":Text ", "a"),
    ] {
        let dynamic = serde_json::json!({"field": "x", "replacement": fill.repeat(8 * 1024)});
        let Value::Object(dynamic) = dynamic else {
            unreachable!()
        };
        let custom =
            ValidationRules::new().field("field", [("custom", Rule::custom(Rejection(placeholder)))]);
        let (result, peak) = measure(&dynamic, &custom, SMALL).await;
        assert_eq!(result.unwrap_err().status(), 413, "{label}");
        assert!((1..=SMALL + EXTRA).contains(&peak), "{label} peak {peak}");
    }

    let dynamic = serde_json::json!({"field": "x", "replacement": "\u{0390}".repeat(8 * 1024)});
    let Value::Object(dynamic) = dynamic else {
        unreachable!()
    };
    let custom_override = ValidationRules::new()
        .field("field", [("custom", Rule::custom(Rejection(":text ")))])
        .message("custom", ":TEXT ".repeat(512));
    let (result, peak) = measure(&dynamic, &custom_override, SMALL).await;
    assert_eq!(
        result.unwrap_err().status(),
        413,
        "custom override uppercase rejection"
    );
    assert!(
        (1..=SMALL + EXTRA).contains(&peak),
        "custom override uppercase rejection peak {peak}"
    );

    AllocationRegistry::disable_tracking();
    Ok(())
}
