use serde_json::json;

use super::*;

async fn check(input: Value, rules: ValidationRules, expected: &Value) -> Result<()> {
    let input = serde_json::from_value(input)?;
    let data = ParsedData::new(&input);
    let (compiled, _) = rules.compile(&data, None, false);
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
        "../../../../conformance/native/literal-validation/issue-regressions.json"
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
        .field_with_paths("accepted", "required_if_accepted", |p| {
            Rule::required_if_accepted(p("second"))
        })
        .field_with_paths("unless", "required_unless", |p| {
            Rule::required_unless(p("mode"), "stop")
        })
        .field_with_paths("with", "required_with", |p| {
            Rule::required_with([p("mode"), p("second")])
        })
        .field_with_paths("dotted", "required_if", |p| {
            Rule::required_if(p(r"dotted\.mode"), "Go")
        })
        .field_with_paths("present", "present_unless", |p| {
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

    for id in ["native-bail", "tag-bail", "native-implicit", "tag-implicit"] {
        let implicit = id.ends_with("implicit");
        let rules = if implicit {
            ValidationRules::new().field_with_paths("a.b", "first", |p| Rule::required_if(p("mode"), "go"))
        } else {
            ValidationRules::new().field("a.b", [("min", Rule::min_length(5))])
        }
        .field(r"a\.b", [("string", Rule::string())]);
        let rules = match id {
            "native-bail" => rules
                .field_with_paths(r"a\.b", "different", |_| Rule::bail())
                .field(r"a\.b", [("min", Rule::min_length(6))]),
            "tag-bail" => rules.field_with_paths(r"a\.b", "bail", |_| Rule::min_length(6)),
            "native-implicit" => rules
                .field(r"a\.b", [("min", Rule::min_length(6))])
                .field_with_paths(r"a\.b", "conditional", |p| Rule::required_if(p("mode"), "go")),
            _ => rules.field_with_paths(r"a\.b", "required_if", |_| Rule::min_length(6)),
        };
        check(
            json!({"mode": "go", "a": {"b": if implicit { "" } else { "abc" }}, "a.b": "abc"}),
            rules,
            &oracle[id],
        )
        .await?;
    }
    Ok(())
}
