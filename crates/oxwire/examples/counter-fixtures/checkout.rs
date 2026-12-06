use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

use oxwire::{FormHooks, Handled, Hooks, Rule, ValidationHooks, ValidationRules, prelude::*};

#[oxwire::form(php_class = "OxwireOracle\\CheckoutForm")]
#[derive(Serialize, Deserialize, oxwire::Rules)]
struct CheckoutForm {
    email: String,
    #[rules(
        live,
        message(required, "Confirm your email."),
        message(same("email"), "The emails must match.")
    )]
    repeat: String,
    #[validate]
    items: Vec<CheckoutItem>,
    boots: u32,
    changed: String,
}

#[derive(Serialize, Deserialize, Wire)]
struct CheckoutItem {
    name: String,
}

impl Default for CheckoutForm {
    fn default() -> Self {
        Self {
            email: "shop@example.test".into(),
            repeat: String::new(),
            boots: 0,
            changed: String::new(),
            items: vec![
                CheckoutItem { name: "Alpha".into() },
                CheckoutItem { name: "Beta".into() },
            ],
        }
    }
}

impl ValidationHooks for CheckoutForm {
    fn rules(&self) -> ValidationRules {
        item_rules()
    }

    fn messages(&self) -> BTreeMap<String, String> {
        [("items.*.name.required".into(), "Supply an :attribute.".into())].into()
    }

    fn validation_attributes(&self) -> BTreeMap<String, String> {
        [("items.*.name".into(), "item name".into())].into()
    }

    fn prepare_for_validation(&self, input: &mut serde_json::Map<String, serde_json::Value>) {
        if let Some(items) = input.get_mut("items").and_then(serde_json::Value::as_array_mut) {
            for item in items {
                if let Some(name) = item.get_mut("name")
                    && let Some(text) = name.as_str()
                {
                    *name = json!(text.trim());
                }
            }
        }
    }
}

impl FormHooks for CheckoutForm {
    fn boot(&mut self, _: &mut Cx) -> Result<()> {
        self.boots += 1;
        Ok(())
    }

    fn updated(&mut self, path: &str, _: &mut Cx) -> Result<()> {
        self.changed = path.into();
        Ok(())
    }
}

#[derive(Serialize, oxwire::Rules)]
struct ProjectionInput {
    items: serde_json::Value,
}

fn item_rules() -> ValidationRules {
    ValidationRules::new().field("items.*.name", [("required", Rule::required())])
}

#[oxwire::component(view = "counter-fixture::checkout")]
#[derive(Serialize, Deserialize, oxwire::Rules)]
struct Checkout {
    form: CheckoutForm,
    saved: u32,
    #[serde(rename = "validationTrace")]
    validation_trace: String,
    #[validate]
    title: String,
}

impl Default for Checkout {
    fn default() -> Self {
        Self {
            form: CheckoutForm::default(),
            saved: 0,
            validation_trace: String::new(),
            title: "Starter".into(),
        }
    }
}

impl ValidationHooks for Checkout {
    fn rules(&self) -> ValidationRules {
        let mut rules = ValidationRules::new().field("title", [("required", Rule::required())]);
        if self.title == "Invalid declaration" {
            return rules.field("undeclared", [("required", Rule::required())]);
        }
        if self.saved > 0 {
            rules = rules.field("title", [("min", Rule::min_length(5))]);
        }
        rules
    }

    fn messages(&self) -> BTreeMap<String, String> {
        [
            ("title.required".into(), "Enter the :attribute.".into()),
            ("title.min".into(), "Lengthen the :attribute.".into()),
        ]
        .into()
    }

    fn validation_attributes(&self) -> BTreeMap<String, String> {
        [("title".into(), "order title".into())].into()
    }
}

impl Hooks for Checkout {
    fn exception(&mut self, error: &laravel::Error, cx: &mut Cx) -> Handled {
        if error
            .to_string()
            .contains("No property found for validation: [undeclared]")
        {
            self.validation_trace.push_str("setup exception;");
            return Handled::Yes;
        }
        if cx.get_error_bag().contains_key("title") {
            self.validation_trace.push_str("exception;");
        }
        Handled::No
    }
}

#[oxwire::actions]
impl Checkout {
    #[updating(title)]
    fn clear_trace(&mut self) {
        self.validation_trace.clear();
    }

    #[updated(title)]
    fn record_updated(&mut self) {
        self.validation_trace.push_str("updated");
    }

    pub async fn project(&mut self, child_first: bool, #[cx] cx: &mut Cx) -> Result<serde_json::Value> {
        let input = ProjectionInput {
            items: json!([{"name": "Alpha", "extra": true}, {"name": "Beta", "extra": true}]),
        };
        let list = [("list", Rule::list())];
        let rules = if child_first {
            item_rules().field("items", list)
        } else {
            ValidationRules::new()
                .field("items", list)
                .field("items.*.name", [("required", Rule::required())])
        };
        Ok(json!(cx.validate_with(&input, rules).await?))
    }

    pub async fn projection_shapes(&mut self, #[cx] cx: &mut Cx) -> Result<serde_json::Value> {
        let cases = [
            (
                json!([]),
                ValidationRules::new()
                    .field("items", [("list", Rule::list())])
                    .field("items.*.name", [("required", Rule::required())]),
            ),
            (
                json!([{"details": []}]),
                ValidationRules::new()
                    .field("items", [("list", Rule::list())])
                    .field("items.*.details.*.name", [("required", Rule::required())]),
            ),
            (
                json!({"a": "Alpha", "b": "Beta"}),
                ValidationRules::new()
                    .field("items", [("allowed_keys", Rule::allowed_keys(["a", "b"]))])
                    .field("items.a", [("required", Rule::required())]),
            ),
            (
                json!({"a": "Alpha", "b": "Beta"}),
                ValidationRules::new()
                    .field("items", [("required", Rule::required())])
                    .field("items.a", [("required", Rule::required())]),
            ),
            (
                json!({"a": "Alpha", "b": "Beta"}),
                ValidationRules::new()
                    .field(
                        "items",
                        [("array", Rule::required_keys(std::iter::empty::<&str>()))],
                    )
                    .field("items.a", [("required", Rule::required())]),
            ),
            (
                json!({"a.b": {"name": "kept", "extra": true}}),
                ValidationRules::new()
                    .field(
                        "items",
                        [("array", Rule::required_keys(std::iter::empty::<&str>()))],
                    )
                    .field(
                        "items.*.name",
                        [("required", Rule::required()), ("max", Rule::max_length(4))],
                    ),
            ),
        ];
        let mut projections = Vec::new();
        for (items, rules) in cases {
            projections.push(cx.validate_with(&ProjectionInput { items }, rules).await?);
        }
        Ok(json!(projections))
    }

    pub async fn callback_timing(&mut self, #[cx] cx: &mut Cx) -> Result<serde_json::Value> {
        cx.add_error("title", "Keep this error on setup failure.");
        let calls = Arc::new(AtomicU8::new(0));
        let configure_calls = calls.clone();
        cx.with_validator(move |validator| {
            configure_calls.fetch_add(1, Ordering::Relaxed);
            validator.after(move |_, _| {
                configure_calls.fetch_add(10, Ordering::Relaxed);
            });
        });
        let bad = ValidationRules::new().field("undeclared", [("required", Rule::required())]);
        if let Err(error) = cx.validate_only_with("title", self, bad).await
            && !error
                .to_string()
                .contains("No property found for validation: [undeclared]")
        {
            return Err(error);
        }
        let after_setup = calls.load(Ordering::Relaxed);
        let preserved = cx.get_error_bag().contains_key("title");
        cx.validate_component(self).prefix("display").await?;
        let after_check = calls.load(Ordering::Relaxed);
        cx.validate_component(self).await?;
        Ok(json!([
            after_setup,
            preserved,
            after_check,
            calls.load(Ordering::Relaxed)
        ]))
    }

    pub async fn missing(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.validate_only_with("items.3.name", &self.form, item_rules())
            .prefix("form")
            .await
            .map(|_| ())
    }

    pub fn clear(&mut self, #[cx] cx: &mut Cx) {
        cx.reset_validation();
    }

    pub async fn save(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.validate_component(self).await?;
        self.saved += 1;
        Ok(())
    }

    pub async fn pick(&mut self, #[cx] cx: &mut Cx) -> Result<serde_json::Value> {
        let overrides = [("items".into(), json!([{"name": ""}, {"name": "  Override  "}]))]
            .into_iter()
            .collect();
        let data = cx
            .validate_only_with("items.1.name", &self.form, item_rules())
            .prefix("form")
            .data_overrides(overrides)
            .await?;
        Ok(json!(data))
    }

    pub async fn custom(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.with_validator(|validator| {
            validator.after(|_, errors| {
                errors
                    .entry("title".into())
                    .or_default()
                    .push("Order held for review.".into());
                errors
                    .entry("temporary".into())
                    .or_default()
                    .push("Not a public property.".into());
            })
        });
        cx.validate_component_only("form.items.1.name", self).await?;
        cx.validate_component(self).await.map(|_| ())
    }

    pub fn set_bag(&mut self, #[cx] cx: &mut Cx) -> String {
        cx.set_error_bag(
            [
                ("title".into(), vec!["Title kept.".into()]),
                ("form.items.0.name".into(), vec!["First.".into()]),
                ("form.items.1.name".into(), vec!["Second.".into()]),
            ]
            .into(),
        );
        cx.add_error("title", "Title kept.");
        cx.reset_error_bag(&["form.items.*.name"]);
        cx.get_error_bag()
            .values()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .join("|")
    }
}
