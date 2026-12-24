use std::sync::atomic::{AtomicUsize, Ordering};

use laravel::validation::{Field, RuleError, ValidationRule};
use serde_json::json;

use super::*;

async fn check(input: Value, rules: ValidationRules, expected: &Value) -> Result<()> {
    let input = serde_json::from_value(input)?;
    let data = ParsedData::new(&input);
    let (compiled, _) = rules.compile(&data, None, false, &mut ValidationBudget::unlimited())?;
    let actual = compiled.validate(&data).await?;
    if actual.is_empty() {
        assert_eq!(*expected, json!([]));
    } else {
        assert_eq!(json!(actual), *expected);
    }
    Ok(())
}

#[tokio::test]
async fn validation_issue_regressions_match_laravel() -> Result<()> {
    let oracle: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/native/literal-validation/issue-regressions.json"
    ))?;
    for (id, value, keys) in [
        ("literal-dot", json!({"camelCase.x": "x"}), vec!["camelCase.x"]),
        ("escaped-dot", json!({"camelCase.x": "x"}), vec![r"camelCase\.x"]),
        ("literal-star", json!({"a*b": "x"}), vec!["a*b"]),
        ("nested-dot", json!({"camelCase": {"x": "x"}}), vec!["camelCase"]),
        ("list", json!(["first", "second"]), vec!["0", "1"]),
        ("extra-key", json!({"plain": "x", "extra": "y"}), vec!["plain"]),
    ] {
        check(
            json!({"group": value}),
            ValidationRules::new().field("group", [("allowed_keys", Rule::allowed_keys(keys))]),
            &oracle[id],
        )
        .await?;
    }

    let template = ":attribute / :Attribute / :ATTRIBUTE | :other / :Other / :OTHER | :value / :Value / :VALUE | :values / :Values / :VALUES";
    let rules = ValidationRules::new()
        .field("name", [("required_if", Rule::required_if("mode", "go"))])
        .field_with_paths(
            "accepted",
            "required_if_accepted",
            DeferredRuleKind::Implicit,
            |p| Rule::required_if_accepted(p("second")),
        )
        .field_with_paths("unless", "required_unless", DeferredRuleKind::Implicit, |p| {
            Rule::required_unless(p("mode"), "stop")
        })
        .field_with_paths("with", "required_with", DeferredRuleKind::Implicit, |p| {
            Rule::required_with([p("mode"), p("second")])
        })
        .field_with_paths("dotted", "required_if", DeferredRuleKind::Implicit, |p| {
            Rule::required_if(p(r"dotted\.mode"), "Go")
        })
        .field_with_paths("present", "present_unless", DeferredRuleKind::Implicit, |p| {
            Rule::present_unless(p("mode"), "stop")
        })
        .attribute("name", "écran name")
        .attribute("mode", "launch mode")
        .attribute("second", "second flag");
    let rules = [
        "required_if",
        "required_if_accepted",
        "required_unless",
        "required_with",
        "present_unless",
    ]
    .into_iter()
    .fold(rules, |rules, name| rules.message(name, template));
    check(
        json!({"mode":"go", "name":"", "accepted":"", "unless":"", "with":"", "second":true, "dotted.mode":"Go"}),
        rules,
        &oracle["conditional-cases"],
    )
    .await?;

    #[derive(Serialize, crate::Rules)]
    struct Collision {
        #[rules(path("a.b"), required_if("mode", "go"))]
        #[rules(path(r"a\.b"), string, min_length(6), required_if("mode", "go"))]
        a: Value,
    }

    for id in ["native-bail", "tag-bail", "native-implicit", "tag-implicit"] {
        let implicit = id.ends_with("implicit");
        let rules = if implicit {
            ValidationRules::new().field_with_paths("a.b", "first", DeferredRuleKind::Implicit, |p| {
                Rule::required_if(p("mode"), "go")
            })
        } else {
            ValidationRules::new().field("a.b", [("min", Rule::min_length(5))])
        }
        .field(r"a\.b", [("string", Rule::string())]);
        let rules = match id {
            "native-bail" => rules
                .field(r"a\.b", [("different", Rule::bail())])
                .field(r"a\.b", [("min", Rule::min_length(6))]),
            "tag-bail" => rules.field(r"a\.b", [("bail", Rule::min_length(6))]),
            "native-implicit" => Collision::definitions(),
            _ => rules.field(r"a\.b", [("required_if", Rule::min_length(6))]),
        };
        check(
            json!({"mode": "go", "a": {"b": if implicit { "" } else { "abc" }}, "a.b": "abc"}),
            rules,
            &oracle[id],
        )
        .await?;
    }
    for (id, tag, kind, build) in [
        (
            "deferred-native-bail",
            "different",
            DeferredRuleKind::Bail,
            Rule::bail as fn() -> Rule,
        ),
        ("deferred-tag-bail", "bail", DeferredRuleKind::Ordinary, || {
            Rule::max_length(2)
        }),
        (
            "deferred-native-implicit",
            "different",
            DeferredRuleKind::Implicit,
            || Rule::required_if("mode", "go"),
        ),
        (
            "deferred-tag-implicit",
            "required_if",
            DeferredRuleKind::Ordinary,
            || Rule::max_length(2),
        ),
    ] {
        let implicit = id.ends_with("implicit");
        let (nested, first) = if implicit {
            ("", Rule::required())
        } else {
            ("abc", Rule::min_length(5))
        };
        let expanded = Arc::new(AtomicUsize::new(0));
        let rules = ValidationRules::new()
            .field("a.b", [("first", first)])
            .field(r"a\.b", [("string", Rule::string())])
            .field_with_paths(r"a\.b", tag, kind, {
                let expanded = expanded.clone();
                move |_| {
                    expanded.fetch_add(1, Ordering::Relaxed);
                    build()
                }
            })
            .message(tag, "Deferred maximum failed.");
        check(
            json!({"mode": "go", "a": {"b": nested}, "a.b": "abc"}),
            rules,
            &oracle[id]["errors"],
        )
        .await?;
        assert_eq!(
            json!(expanded.load(Ordering::Relaxed)),
            oracle[id]["reached_last"],
            "{id}"
        );
    }

    check(
        json!({"mode": "go", "locale": "es", "greek": "el", "georgian": "ka", "ligature": "fr", "rows": [{"mode": "go"}]}),
        ValidationRules::new()
            .field("single", [("required_with", Rule::required_with(["mode"]))])
            .field_with_paths("multiple", "required_with", DeferredRuleKind::Implicit, |p| Rule::required_with([p("mode"), p("locale")]))
            .field_with_paths("rows.*.name", "required_with", DeferredRuleKind::Implicit, |p| {
                Rule::required_with([p("rows.*.mode"), p("locale")])
            })
            .field(
                "unicode",
                [("required_with", Rule::required_with(["locale", "greek", "georgian", "ligature"]))],
            )
            .field_with_paths("confirm", "required_if", DeferredRuleKind::Implicit, |p| Rule::required_if(p("locale"), "es"))
            .message("required_with", ":values | :Values | :VALUES")
            .message("required_if", ":other | :Other | :OTHER")
            .attribute("mode", "shipping / billing")
            .attribute("rows.*.mode", "pickup / dropoff")
            .attribute("locale", "ǆungla")
            .attribute("greek", "ᾀλφα")
            .attribute("georgian", "თბილისი")
            .attribute("ligature", "ﬃeld"),
        &oracle["label-case"],
    )
    .await?;

    let calls = Arc::new(AtomicUsize::new(0));
    check(
        json!({"name": "abc"}),
        ValidationRules::new()
            .field("name", [("min", Rule::min_length(5)), ("bail", Rule::bail())])
            .field_with_paths("name", "late", DeferredRuleKind::Ordinary, {
                let calls = calls.clone();
                move |p| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Rule::same(p("other"))
                }
            }),
        &oracle["explicit-bail"]["errors"],
    )
    .await?;
    assert_eq!(
        json!(calls.load(Ordering::Relaxed)),
        oracle["explicit-bail"]["late_calls"]
    );

    for id in [
        "before-accepted",
        "after-accepted",
        "before-accepted-with-prior-implicit",
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let probe = {
            let calls = calls.clone();
            move |p: &dyn Fn(&str) -> String| {
                calls.fetch_add(1, Ordering::Relaxed);
                Rule::same(p("other"))
            }
        };
        let (input, path, rules) = if id == "before-accepted-with-prior-implicit" {
            (
                json!({"name": {"value": ""}, "name.value": "abc", "other": "abc"}),
                r"name\.value",
                ValidationRules::new().field("name.value", [("required", Rule::required())]),
            )
        } else {
            (
                json!({"name": "abc", "other": "abc"}),
                "name",
                ValidationRules::new(),
            )
        };
        let rules = rules.field(path, [("min", Rule::min_length(5))]);
        let rules = if id == "after-accepted" {
            rules
                .field(path, [("accepted", Rule::accepted())])
                .field_with_paths(path, "same", DeferredRuleKind::Ordinary, probe)
        } else {
            rules
                .field_with_paths(path, "same", DeferredRuleKind::Ordinary, probe)
                .field(path, [("accepted", Rule::accepted())])
        };
        check(input, rules, &oracle[id]["errors"]).await?;
        assert_eq!(
            json!(calls.load(Ordering::Relaxed)),
            oracle[id]["factory_calls"],
            "{id}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn wildcard_expansions_keep_only_one_rows_parameters_alive() -> Result<()> {
    #[derive(Default)]
    struct Allocations {
        live: AtomicUsize,
        peak: AtomicUsize,
        total: AtomicUsize,
    }

    struct Expanded {
        bytes: String,
        allocations: Arc<Allocations>,
    }

    impl Drop for Expanded {
        fn drop(&mut self) {
            self.allocations
                .live
                .fetch_sub(self.bytes.len(), Ordering::Relaxed);
        }
    }

    impl ValidationRule for Expanded {
        async fn validate(&self, _: &Field<'_>) -> std::result::Result<(), RuleError> {
            Ok(())
        }
    }

    const ROWS: usize = 1024;
    const WIDTH: usize = 16_384;
    let input = Props::from_iter([("rows".into(), json!(vec!["valid"; ROWS]))]);
    let allocations = Arc::new(Allocations::default());
    let rules = ValidationRules::new().field_with_paths("rows.*", "expanded", DeferredRuleKind::Ordinary, {
        let allocations = allocations.clone();
        let parameter = format!("%{WIDTH}s");
        move |path| {
            let bytes = path(&parameter);
            assert_eq!(bytes.len(), WIDTH);
            let live = allocations.live.fetch_add(bytes.len(), Ordering::Relaxed) + bytes.len();
            allocations.peak.fetch_max(live, Ordering::Relaxed);
            allocations.total.fetch_add(1, Ordering::Relaxed);
            Rule::custom(Expanded {
                bytes,
                allocations: allocations.clone(),
            })
        }
    });
    let data = ParsedData::new(&input);
    let (compiled, _) = rules.compile(&data, None, false, &mut ValidationBudget::unlimited())?;
    assert!(compiled.validate(&data).await?.is_empty());
    assert_eq!(allocations.total.load(Ordering::Relaxed), ROWS);
    assert_eq!(allocations.peak.load(Ordering::Relaxed), WIDTH);
    assert_eq!(allocations.live.load(Ordering::Relaxed), 0);
    Ok(())
}

#[tokio::test]
async fn lowercase_only_rules_keep_uppercase_and_titlecase_placeholders_literal() -> Result<()> {
    let template = ":other / :Other / :OTHER | :value / :Value / :VALUE | :values / :Values / :VALUES";
    let rules = ValidationRules::new()
        .field(
            "present_ready",
            [("present_unless", Rule::present_unless("mode", "stop"))],
        )
        .field(
            "missing_ready",
            [("missing_unless", Rule::missing_unless("mode", "stop"))],
        )
        .field_with_paths(
            "missing_deferred",
            "missing_unless",
            DeferredRuleKind::Implicit,
            |p| Rule::missing_unless(p("mode"), "stop"),
        )
        .field(
            "present_upper_only",
            [("present_unless", Rule::present_unless("mode", "stop"))],
        )
        .attribute("mode", "launch mode")
        .message("present_unless", template)
        .message("missing_unless", template)
        .message(
            "present_upper_only.present_unless",
            ":Other / :OTHER | :Value / :VALUE",
        );
    check(
        json!({
            "mode": "go",
            "missing_ready": "here",
            "missing_deferred": "here",
        }),
        rules,
        &json!({
            "present_ready": ["launch mode / :Other / :OTHER | stop / :Value / :VALUE | stops / :Values / :VALUES"],
            "missing_ready": ["launch mode / :Other / :OTHER | stop / :Value / :VALUE | stops / :Values / :VALUES"],
            "missing_deferred": ["launch mode / :Other / :OTHER | stop / :Value / :VALUE | stops / :Values / :VALUES"],
            "present_upper_only": [":Other / :OTHER | :Value / :VALUE"],
        }),
    )
    .await?;
    Ok(())
}
