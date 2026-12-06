use super::*;
use laravel::validation::{Field, PasswordRule, RuleError, ValidationRule};
use serde_json::json;
use std::sync::{Arc, Mutex};

#[derive(Serialize, crate::Rules)]
struct State {
    #[rules(path("items.*.name"), required_if("items.*.flag", "go"))]
    #[rules(
        path(r"items.a\.b\.c.escaped"),
        message(required_with(r"items.a\.b\.c.flag"), "The escaped label is required.")
    )]
    #[rules(path("items.*.wild"), required_if("mode", String::from("*")))]
    items: Value,
    mode: &'static str,
}

fn context() -> Cx {
    let request = laravel::http::Request::from_http(axum::http::Request::new(axum::body::Body::empty()));
    Cx::new(request, String::new(), false)
}

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../conformance/native/literal-validation/wildcards.json"
    ))
    .unwrap_or_else(|error| panic!("{error}"))
}

fn observed(cx: &Cx, result: Result<Props>) -> Value {
    let errors: ValidationErrors = cx
        .get_error_bag()
        .iter()
        .map(|(field, messages)| (field.trim_start_matches("form.").to_owned(), messages.clone()))
        .collect();
    json!({"errors": errors, "validated": result.unwrap_or_default()})
}

#[tokio::test]
async fn literal_wildcard_validation_matches_laravel_for_attributes_and_escaped_selectors() {
    let fixture = fixture();
    let oracle = &fixture["round7"];
    let mut state = State {
        items: json!({"a.b.c":{"flag":"go"}, "a":{"b":{"c":{"flag":"stop"}}}, "blue":{}, "red":{}}),
        mode: "blue",
    };
    let mut cx = context();
    let result = cx.validate(&state).prefix("form").await;
    assert!(result.is_err());
    assert_eq!(observed(&cx, result), oracle["attributed"]);

    let only = r"items.a\.b\.c.needed";
    let rules = || ValidationRules::new().field(only, [("required", Rule::required())]);
    state.items = json!({"a.b.c":{"extra":true}, "a":{"b":{"c":{"needed":"decoy"}}}});
    let mut cx = context();
    let result = cx.validate_only_with(only, &state, rules()).prefix("form").await;
    assert!(result.is_err());
    assert_eq!(observed(&cx, result), oracle["only"]["invalid"]);
    state.items["a.b.c"]["needed"] = json!("ok");
    let mut cx = context();
    let result = cx.validate_only_with(only, &state, rules()).prefix("form").await;
    assert!(result.is_ok());
    assert_eq!(observed(&cx, result), oracle["only"]["valid"]);

    for (case, item) in [
        ("invalid", json!({"extra":true})),
        ("valid", json!({"needed":"ok","extra":true})),
    ] {
        state.items["a.b.c"] = item;
        let mut cx = context();
        let rules = ValidationRules::new().field("items.*.needed", [("required", Rule::required())]);
        let result = cx.validate_only_with(only, &state, rules).prefix("form").await;
        assert!(result.is_ok());
        assert_eq!(observed(&cx, result), fixture["round8"]["wildcard_only"][case]);
    }
}

#[derive(Serialize, crate::Rules)]
struct Input {
    items: Value,
    group: Value,
    empty: Value,
    #[serde(rename = "unrelated.key")]
    unrelated: &'static str,
}

#[tokio::test]
async fn literal_wildcard_validation_matches_laravel_for_rule_dispatch_and_presentation() {
    let fixture = fixture();
    let oracle = &fixture["round7"];
    let input = Input {
        items: json!({"a.b.c":{"flag":"go","pass":"abc"}, "a":{"b":{"c":{"flag":"stop"}}}}),
        group: json!({"camelCase.x":"x"}),
        empty: json!([]),
        unrelated: "x",
    };
    for (case, rules) in [
        (
            "implicit",
            ValidationRules::new().field(
                "empty",
                [("filled", Rule::filled()), ("min", Rule::min_length(2))],
            ),
        ),
        (
            "implicit_password",
            ValidationRules::new().field(
                "empty",
                [
                    ("required", Rule::required()),
                    ("password", PasswordRule::min(8).into()),
                ],
            ),
        ),
        (
            "password",
            ValidationRules::new().field(
                "items.*.pass",
                [("security_policy", PasswordRule::min(8).symbols().numbers().into())],
            ),
        ),
        (
            "default_label",
            ValidationRules::new().field("group.*", [("min", Rule::min_length(2))]),
        ),
        (
            "partial_wildcard",
            ValidationRules::new()
                .field("group.*", [("min", Rule::min_length(2))])
                .message("group.camel*.x.min", "Please lengthen :attribute.")
                .attribute("group.camel*.x", "Display name"),
        ),
        (
            "value",
            ValidationRules::new()
                .field_with_paths("items.*.name", "required_if", |p| {
                    Rule::required_if(p("items.*.flag"), "go")
                })
                .message("required_if", ":attribute depends on :other being :value."),
        ),
    ] {
        let mut cx = context();
        let result = cx.validate_with(&input, rules).prefix("form").await;
        assert!(result.is_err(), "{case}");
        assert_eq!(observed(&cx, result), oracle[case], "{case}");
    }
}

struct Observe(Arc<Mutex<Vec<Value>>>);

impl ValidationRule for Observe {
    async fn validate(&self, field: &Field<'_>) -> std::result::Result<(), RuleError> {
        let Some(InputValue::Object(items)) = field.input.get("items") else {
            panic!("missing items");
        };
        let observed = json!([
            field.name,
            field.value.and_then(InputValue::as_str),
            items.keys().collect::<Vec<_>>(),
        ]);
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(observed);
        Ok(())
    }
}

#[tokio::test]
async fn literal_wildcard_validation_matches_laravel_when_custom_rule_uses_native_tag() {
    let fixture = fixture();
    let oracle = &fixture["round7"];
    let item = json!({"name":"valid","password":"Good123!","extra":true});
    let state = State {
        items: json!({"a.b":item, "plain":item}),
        mode: "blue",
    };
    let expected: Vec<_> = oracle["custom"]["trace"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|trace| {
            json!([
                trace[0],
                trace[1],
                trace[2]["items"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(key, _)| key)
                    .collect::<Vec<_>>(),
            ])
        })
        .collect();
    for tag in ["password", "observe", "bail", "unique", "exists"] {
        let trace = Arc::new(Mutex::new(Vec::new()));
        let mut cx = context();
        let rules =
            ValidationRules::new().field("items.*.name", [(tag, Rule::custom(Observe(trace.clone())))]);
        let result = cx.validate_with(&state, rules).prefix("form").await;
        assert!(result.is_ok(), "{tag}");
        assert_eq!(
            observed(&cx, result)["validated"],
            oracle["custom"]["validated"],
            "{tag}"
        );
        assert_eq!(
            *trace.lock().unwrap_or_else(|error| error.into_inner()),
            expected,
            "{tag}"
        );
    }
}

#[derive(Serialize, crate::Rules)]
struct WildcardDate {
    #[rules(path("items.*.a"), message(date_equals("items.*.b"), "Dates must match."))]
    items: Value,
}

#[derive(Serialize, crate::Rules)]
struct ConcreteDate {
    #[rules(path("items.*.a"), message(date_equals("items.blue.b"), "Dates must match."))]
    items: Value,
}

#[derive(Serialize, crate::Rules)]
struct JsonComparison {
    #[rules(path("items.*.name"), required_if("mode", serde_json::json!("*")))]
    items: Value,
    mode: &'static str,
}

#[tokio::test]
async fn literal_wildcard_validation_matches_laravel_for_date_and_json_parameters() {
    let fixture = fixture();
    let oracle = &fixture["round8"];
    let items = json!({"blue":{"a":"2025-01-02","b":"2025-01-02"}});
    let mut cx = context();
    let result = cx
        .validate(&WildcardDate { items: items.clone() })
        .prefix("form")
        .await;
    assert!(result.is_err());
    assert_eq!(observed(&cx, result), oracle["date_equals"]["wildcard"]);

    let mut cx = context();
    let result = cx.validate(&ConcreteDate { items }).prefix("form").await;
    assert!(result.is_ok());
    assert_eq!(observed(&cx, result), oracle["date_equals"]["concrete"]);

    let state = JsonComparison {
        items: json!({"blue":{},"red":{}}),
        mode: "blue",
    };
    let mut cx = context();
    let result = cx.validate(&state).prefix("form").await;
    assert!(result.is_err());
    assert_eq!(observed(&cx, result), oracle["json_comparison"]);
}

#[tokio::test]
async fn literal_wildcard_validation_matches_laravel_for_conditional_value_templates() {
    let fixture = fixture();
    let oracle = &fixture["round8"]["display"];
    let template = "Seen \":value\".\n";
    for (case, decoy) in [
        ("string", json!("stop")),
        ("integral_float", json!(1.0)),
        ("scientific", json!(1.0e-5)),
    ] {
        let state = State {
            items: json!({"a.b.c":{"flag":"go"}, "a":{"b":{"c":{"flag":decoy}}}}),
            mode: "blue",
        };
        for rule_template in [false, true] {
            let rules = ValidationRules::new().field_with_paths("items.*.name", "required_if", move |p| {
                let rule = Rule::required_if(p("items.*.flag"), "go");
                if rule_template {
                    rule.message(template)
                } else {
                    rule
                }
            });
            let rules = if rule_template {
                rules
            } else {
                rules.message("required_if", template)
            };
            let mut cx = context();
            let result = cx.validate_with(&state, rules).prefix("form").await;
            assert!(result.is_err());
            assert_eq!(
                observed(&cx, result),
                oracle[case],
                "{case}, rule template: {rule_template}"
            );
        }
    }
}

#[tokio::test]
async fn dependent_parameter_representations_match_laravel() {
    let fixture = fixture();
    let oracle = &fixture["round9"]["parameters"];

    macro_rules! compare {
        ($case:literal, $parameter:expr, $mode:expr, $path:literal, $other:literal, $items:expr) => {{
            #[derive(Serialize, crate::Rules)]
            struct Comparison {
                #[rules(path($path), message(required_if($other, $parameter), "A name is required."))]
                items: Value,
                mode: Value,
            }

            let state = Comparison {
                items: $items,
                mode: json!($mode),
            };
            let mut cx = context();
            let result = cx.validate(&state).prefix("form").await;
            assert!(result.is_err(), "{}", stringify!($parameter));
            assert_eq!(observed(&cx, result), oracle[$case], "{}", stringify!($parameter));
        }};
        ($case:literal, $parameter:expr, $mode:expr) => {
            compare!($case, $parameter, $mode, "items.*.name", "mode", json!({"blue":{},"red":{}}))
        };
    }

    compare!("wildcard", "*", "blue");
    compare!("wildcard", String::from("*"), "blue");
    compare!("wildcard", &String::from("*"), "blue");
    compare!("wildcard", Cow::Borrowed("*"), "blue");
    compare!("wildcard", Some("*"), "blue");
    compare!("wildcard", Some(Some(String::from("*"))), "blue");
    compare!("wildcard", json!("*"), "blue");
    compare!("wildcard", &json!("*"), "blue");
    compare!("wildcard", InputValue::String("*".into()), "blue");
    compare!("wildcard", Some(InputValue::String("*".into())), "blue");
    compare!("number", 42, 42);
    compare!("number", 42_u128, 42);
    compare!("number", Some(json!(42)), 42);
    compare!("decimal", 1.5, 1.5);
    compare!("true", true, true);
    compare!("false", Some(json!(false)), false);
    compare!("null", None::<&str>, Value::Null);
    compare!("percent", Some("100%%"), "100%");
    compare!("numbered_capture", "sale-%1$s", "sale-blue");
    compare!("percent_before_capture", "%%-*", "%-blue");
    compare!(
        "without_capture",
        "100%%",
        "100%%",
        "items.blue.name",
        "mode",
        json!({"blue":{},"red":{}})
    );
    compare!(
        "percent_in_dependency_path",
        "go",
        Value::Null,
        "items.*.name",
        "items.*.100%%",
        json!({"blue":{"100%":"go"},"red":{"100%":"stop"}})
    );
}

#[tokio::test]
async fn escaped_selectors_keep_the_livewire_error_bag_on_manual_and_live_validation() -> Result<()> {
    let fixture = fixture();
    let oracle = &fixture["round9"]["only"];
    let selector = r"items.a\.b\.c.needed";
    for (kind, declaration) in [("wildcard", "items.*.needed"), ("escaped", selector)] {
        let rules = || ValidationRules::new().field(declaration, [("required", Rule::required())]);
        let mut state = State {
            items: json!({"a.b.c":{"extra":true}, "a":{"b":{"c":{"needed":"decoy"}}}}),
            mode: "blue",
        };
        let seeded_context = || {
            let mut cx = context();
            cx.add_error("form.items.a.b.c.needed", "From full validation");
            cx.add_error("form.items.other.needed", "Other error");
            cx
        };
        let (mut manual, mut live) = (seeded_context(), seeded_context());
        for case in ["missing", "still_missing", "present"] {
            if case == "present" {
                state.items["a.b.c"]["needed"] = json!("ok");
            }
            let expected = &oracle[kind][case];
            let failed = kind == "escaped" && case != "present";
            let result = manual
                .validate_only_with(selector, &state, rules())
                .prefix("form")
                .await;
            assert_eq!(result.is_err(), failed);
            assert_eq!(observed(&manual, result), *expected, "manual: {kind}, {case}");
            let result = ValidationPlan::prepare(&state, Some(selector), rules(), &Props::new())?
                .apply(&mut live, Some("form"))
                .await;
            assert_eq!(result.is_err(), failed);
            assert_eq!(
                observed(&live, Ok(Props::new()))["errors"],
                expected["errors"],
                "live: {kind}, {case}"
            );
        }
    }
    Ok(())
}
