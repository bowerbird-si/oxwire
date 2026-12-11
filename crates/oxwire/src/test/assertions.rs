use base64::{Engine as _, engine::general_purpose::STANDARD};
use laravel::{http::IntoStatusCode, routing::RouteHandler, url::RouteParams};
use serde::Serialize;
use serde_json::Value;

use super::{EFFECTS, SNAPSHOT, Testable, encode};
use crate::{Component, escape_attribute};

/// One expected validation failure, by field, exact message or derived rule name.
///
/// ```
/// use oxwire::test::ErrorExpectation;
/// let required = ErrorExpectation::Rule("form.title", "required");
/// assert_eq!(required, ErrorExpectation::Rule("form.title", "required"));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ErrorExpectation<'a> {
    /// Any failure for this field, e.g. `Field("title")`.
    Field(&'a str),
    /// An exact message, e.g. `Message("title", "A title is required.")`.
    Message(&'a str, &'a str),
    /// A rule from `#[derive(oxwire::Rules)]`, e.g. `Rule("title", "required")`.
    Rule(&'a str, &'a str),
}

impl<'a> From<&'a str> for ErrorExpectation<'a> {
    fn from(value: &'a str) -> Self {
        Self::Field(value)
    }
}

/// Assertions on the rendered HTML of an ordinary page.
///
/// ```no_run
/// # use oxwire::prelude::*;
/// # #[oxwire::component]
/// # #[derive(Default, Serialize, Deserialize)]
/// # struct Counter { count: u32 }
/// use oxwire::test::PageAssertions as _;
/// # fn example(dashboard: &str, login: &str) {
/// dashboard.assert_see_oxwire::<Counter>();
/// login.assert_dont_see_oxwire::<Counter>();
/// # }
/// ```
pub trait PageAssertions {
    /// Assert the page mounted `T`, e.g. `response.assert_see_oxwire::<Counter>()`.
    fn assert_see_oxwire<T: Component>(&self) -> &Self;
    /// Assert the page did not mount `T`, e.g. `response.assert_dont_see_oxwire::<Counter>()`.
    fn assert_dont_see_oxwire<T: Component>(&self) -> &Self;
}

impl PageAssertions for str {
    #[track_caller]
    fn assert_see_oxwire<T: Component>(&self) -> &Self {
        assert!(
            has_component(self, T::NAME),
            "expected Oxwire component {:?}",
            T::NAME
        );
        self
    }

    #[track_caller]
    fn assert_dont_see_oxwire<T: Component>(&self) -> &Self {
        assert!(
            !has_component(self, T::NAME),
            "unexpected Oxwire component {:?}",
            T::NAME
        );
        self
    }
}

impl PageAssertions for laravel::testing::TestResponse {
    #[track_caller]
    fn assert_see_oxwire<T: Component>(&self) -> &Self {
        self.text().assert_see_oxwire::<T>();
        self
    }

    #[track_caller]
    fn assert_dont_see_oxwire<T: Component>(&self) -> &Self {
        self.text().assert_dont_see_oxwire::<T>();
        self
    }
}

impl PageAssertions for super::Response {
    #[track_caller]
    fn assert_see_oxwire<T: Component>(&self) -> &Self {
        self.body().assert_see_oxwire::<T>();
        self
    }

    #[track_caller]
    fn assert_dont_see_oxwire<T: Component>(&self) -> &Self {
        self.body().assert_dont_see_oxwire::<T>();
        self
    }
}

fn has_component(html: &str, name: &str) -> bool {
    scraper::Html::parse_fragment(html)
        .tree
        .nodes()
        .filter_map(scraper::ElementRef::wrap)
        .any(|node| {
            node.attr("wire:name") == Some(name)
                && node.attr(SNAPSHOT).is_some_and(|snapshot| {
                    serde_json::from_str::<Value>(snapshot).is_ok_and(|value| {
                        value["memo"]["name"] == name
                            && value["memo"]["id"].as_str() == node.attr("wire:id")
                            && node.attr("wire:id").is_some()
                    })
                })
        })
}

fn at_path<'a>(mut value: &'a Value, path: &str) -> Option<&'a Value> {
    for segment in crate::Path::parse(path).ok()?.segments() {
        value = untuple(value);
        value = if value.is_array() {
            value.get(segment.parse::<usize>().ok()?)?
        } else {
            value.get(*segment)?
        };
    }
    Some(value)
}

// Livewire's test API compares client-visible snapshot data, not
// synthesizer metadata. In particular it does not hydrate typed Rust values.
fn untuple(value: &Value) -> &Value {
    if let Some(items) = value.as_array()
        && items.len() == 2
        && items[1].get("s").is_some()
    {
        &items[0]
    } else {
        value
    }
}

fn snapshot_data(value: &Value) -> Value {
    match untuple(value) {
        Value::Array(values) => Value::Array(values.iter().map(snapshot_data).collect()),
        Value::Object(values) => Value::Object(
            values
                .iter()
                .map(|(key, value)| (key.clone(), snapshot_data(value)))
                .collect(),
        ),
        value => value.clone(),
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty() && value != "0",
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

fn equal(a: &Value, b: &Value, strict: bool) -> bool {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && if strict {
                    a.iter()
                        .zip(b)
                        .all(|((key, value), (other, expected))| key == other && equal(value, expected, true))
                } else {
                    a.iter()
                        .all(|(key, value)| b.get(key).is_some_and(|expected| equal(value, expected, false)))
                }
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b, strict))
        }
        (Value::Bool(_), _) | (_, Value::Bool(_)) if !strict => truthy(a) == truthy(b),
        (Value::Null, Value::String(s)) | (Value::String(s), Value::Null) if !strict => s.is_empty(),
        (Value::Null, _) | (_, Value::Null) if !strict => !truthy(a) && !truthy(b),
        _ if a == b => true,
        _ if !strict => match (number(a), number(b)) {
            (Some(a), Some(b)) => match (a.parse::<i128>(), b.parse::<i128>()) {
                (Ok(a), Ok(b)) => a == b,
                _ => match (a.parse::<f64>(), b.parse::<f64>()) {
                    (Ok(a), Ok(b)) => a.is_finite() && b.is_finite() && a == b,
                    _ => false,
                },
            },
            _ => false,
        },
        _ => false,
    }
}

fn number(value: &Value) -> Option<&str> {
    match value {
        Value::Number(value) => Some(value.as_str()),
        Value::String(value) => Some(value.trim()),
        _ => None,
    }
}

fn contains_params(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Object(actual), Value::Object(expected)) => expected.iter().all(|(name, expected)| {
            actual
                .get(name)
                .is_some_and(|actual| equal(actual, expected, true))
        }),
        _ => equal(actual, expected, true),
    }
}

fn snapshot_free_html(html: &str) -> String {
    let parsed = scraper::Html::parse_fragment(html);
    let mut output = html.to_owned();
    for element in parsed.tree.nodes().filter_map(scraper::ElementRef::wrap) {
        for name in [SNAPSHOT, EFFECTS] {
            if let Some(value) = element.attr(name) {
                output = output.replacen(&format!(" {name}=\"{}\"", escape_attribute(value)), "", 1);
            }
        }
    }
    output
}

macro_rules! comparison {
    ($name:ident, $getter:ident, $strict:literal, $expected:literal, $doc:literal) => {
        #[doc = $doc]
        #[track_caller]
        pub fn $name(&mut self, path: &str, value: impl Serialize) -> &mut Self {
            let actual = self.$getter(path).unwrap_or(Value::Null);
            let value = encode(value);
            assert_eq!(
                equal(&actual, &value, $strict),
                $expected,
                "{} failed for {path:?} (actual {actual}, comparison {value})",
                stringify!($name)
            );
            self
        }
    };
}

macro_rules! status {
    ($name:ident, $code:literal, $doc:literal) => {
        #[doc = $doc]
        #[track_caller]
        pub fn $name(&mut self) -> &mut Self {
            self.assert_status($code)
        }
    };
}

impl<T: Component> Testable<T> {
    comparison!(
        assert_set,
        get,
        false,
        true,
        "Compare a property loosely, e.g. `.assert_set(\"count\", 5)`."
    );
    comparison!(
        assert_not_set,
        get,
        false,
        false,
        "Assert a property differs loosely, e.g. `.assert_not_set(\"count\", 0)`."
    );
    comparison!(
        assert_set_strict,
        get,
        true,
        true,
        "Compare a property strictly, e.g. `.assert_set_strict(\"count\", 5)`."
    );
    comparison!(
        assert_not_set_strict,
        get,
        true,
        false,
        "Assert a strict difference, e.g. `.assert_not_set_strict(\"count\", \"5\")`."
    );
    comparison!(
        assert_snapshot_set,
        snapshot_value,
        false,
        true,
        "Compare client-visible snapshot data loosely, e.g. `.assert_snapshot_set(\"count\", \"5\")`."
    );
    comparison!(
        assert_snapshot_not_set,
        snapshot_value,
        false,
        false,
        "Assert client-visible snapshot data differs, e.g. `.assert_snapshot_not_set(\"count\", 0)`."
    );
    comparison!(
        assert_snapshot_set_strict,
        snapshot_value,
        true,
        true,
        "Compare client-visible snapshot data strictly, e.g. `.assert_snapshot_set_strict(\"count\", 5)`."
    );
    comparison!(
        assert_snapshot_not_set_strict,
        snapshot_value,
        true,
        false,
        "Assert client-visible snapshot data differs strictly, e.g. `.assert_snapshot_not_set_strict(\"count\", \"5\")`."
    );

    fn snapshot_value(&self, path: &str) -> Option<Value> {
        at_path(&self.state["data"], path).map(snapshot_data)
    }

    /// Check a property with a predicate, e.g. `.assert_set_where("count", |x| x.is_number())`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_set_where("count", |value| value.as_u64().is_some_and(|count| count > 0));
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_set_where(&mut self, path: &str, check: impl FnOnce(&Value) -> bool) -> &mut Self {
        assert!(
            check(&self.get(path).unwrap_or_default()),
            "predicate failed for property {path:?}"
        );
        self
    }

    /// Check snapshot data with a predicate, e.g. `.assert_snapshot_set_where("count", |x| x.is_number())`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_snapshot_set_where("count", |value| value.is_number());
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_snapshot_set_where(&mut self, path: &str, check: impl FnOnce(&Value) -> bool) -> &mut Self {
        assert!(
            check(&self.snapshot_value(path).unwrap_or_default()),
            "predicate failed for snapshot property {path:?}"
        );
        self
    }

    /// Negate a snapshot predicate, e.g. `.assert_snapshot_not_set_where("count", |x| x.is_null())`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_snapshot_not_set_where("count", |value| value.is_null());
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_snapshot_not_set_where(
        &mut self,
        path: &str,
        check: impl FnOnce(&Value) -> bool,
    ) -> &mut Self {
        self.assert_snapshot_set_where(path, |value| !check(value))
    }

    /// Check a collection's size, e.g. `.assert_count("items", 2)`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_count("items", 2);
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_count(&mut self, path: &str, expected: usize) -> &mut Self {
        let count = match self.get(path) {
            Some(Value::Array(items)) => items.len(),
            Some(Value::Object(items)) => items.len(),
            _ => panic!("Oxwire property {path:?} is not a collection"),
        };
        assert_eq!(count, expected, "size of Oxwire property {path:?}");
        self
    }

    /// Assert a successful update emitted no HTML, e.g. `.assert_render_skipped()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_render_skipped();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_render_skipped(&mut self) -> &mut Self {
        self.assert_ok();
        assert_eq!(
            self.rendered,
            Some(false),
            "expected an update that skipped rendering"
        );
        self
    }

    /// Assert a successful mount or update rendered HTML, e.g. `.assert_render_not_skipped()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_render_not_skipped();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_render_not_skipped(&mut self) -> &mut Self {
        self.assert_ok();
        assert_eq!(self.rendered, Some(true), "expected Oxwire to render");
        self
    }

    /// Look for escaped content, excluding the initial snapshot and effects, e.g. `.assert_see("<draft>")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_see("Saved & ready");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_see(&mut self, text: &str) -> &mut Self {
        assert!(
            snapshot_free_html(self.html()).contains(&escape_attribute(text)),
            "did not see {text:?}"
        );
        self
    }

    /// Assert escaped content is absent, e.g. `.assert_dont_see("deleted")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_dont_see("Out of stock");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_dont_see(&mut self, text: &str) -> &mut Self {
        assert!(
            !snapshot_free_html(self.html()).contains(&escape_attribute(text)),
            "unexpectedly saw {text:?}"
        );
        self
    }

    /// Look for exact markup, e.g. `.assert_see_html("<p>Draft</p>")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_see_html("<strong>Paid</strong>");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_see_html(&mut self, html: &str) -> &mut Self {
        assert!(self.html().contains(html), "did not see HTML {html:?}");
        self
    }

    /// Assert markup is absent, e.g. `.assert_dont_see_html("<p>Deleted</p>")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_dont_see_html("<div class=\"error\">");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_dont_see_html(&mut self, html: &str) -> &mut Self {
        assert!(!self.html().contains(html), "unexpectedly saw HTML {html:?}");
        self
    }

    /// Look for markup in sequence, e.g. `.assert_see_html_in_order(["<b>First</b>", "<i>Second</i>"])`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_see_html_in_order(["<h1>Orders</h1>", "<footer>Summary</footer>"]);
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_see_html_in_order(
        &mut self,
        values: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> &mut Self {
        let mut tail = self.html();
        for value in values {
            let value = value.as_ref();
            tail = tail
                .split_once(value)
                .unwrap_or_else(|| panic!("did not see HTML {value:?} in order"))
                .1;
        }
        self
    }

    /// Look for text without matching tags or attributes, e.g. `.assert_see_text("<draft>")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_see_text("Paid");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_see_text(&mut self, text: &str) -> &mut Self {
        assert!(
            text_content(self.html()).contains(text),
            "did not see text {text:?}"
        );
        self
    }

    /// Assert text is absent, e.g. `.assert_dont_see_text("deleted")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_dont_see_text("Payment failed");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_dont_see_text(&mut self, text: &str) -> &mut Self {
        assert!(
            !text_content(self.html()).contains(text),
            "unexpectedly saw text {text:?}"
        );
        self
    }

    /// Check the first action return value, e.g. `.assert_returned(5)`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_returned(serde_json::json!({"id": 42}));
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_returned(&mut self, value: impl Serialize) -> &mut Self {
        let value = encode(value);
        self.assert_returned_where(|actual| equal(actual, &value, false))
    }

    /// Check an action return with a predicate, e.g. `.assert_returned_where(|x| x.is_object())`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_returned_where(|value| value["id"].is_number());
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_returned_where(&mut self, check: impl FnOnce(&Value) -> bool) -> &mut Self {
        assert!(
            self.effects["returns"].get(0).is_some_and(check),
            "Oxwire action return did not match"
        );
        self
    }

    fn dispatched(&self, name: &str) -> impl Iterator<Item = &Value> {
        self.effects["dispatches"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(move |item| item["name"] == name)
    }

    /// Check the event name, e.g. `.assert_dispatched("saved")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_dispatched("saved");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_dispatched(&mut self, name: &str) -> &mut Self {
        self.assert_dispatched_where(name, |_| true)
    }

    /// Check event parameters, e.g. `.assert_dispatched_with("saved", json!({"id": 5}))`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_dispatched_with("saved", serde_json::json!({"id": 42}));
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_dispatched_with(&mut self, name: &str, params: impl Serialize) -> &mut Self {
        let params = encode(params);
        self.assert_dispatched_where(name, |actual| contains_params(actual, &params))
    }

    /// Check an event with a predicate, e.g. `.assert_dispatched_where("saved", |p| p["id"] == 5)`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_dispatched_where("saved", |params| params["id"] == 42);
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_dispatched_where(
        &mut self,
        name: &str,
        mut check: impl FnMut(&Value) -> bool,
    ) -> &mut Self {
        assert!(
            self.dispatched(name).any(|item| check(&item["params"])),
            "did not dispatch event {name:?} with matching parameters"
        );
        self
    }

    /// Assert no event of this name was sent, e.g. `.assert_not_dispatched("saved")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_not_dispatched("save-failed");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_not_dispatched(&mut self, name: &str) -> &mut Self {
        assert!(
            self.dispatched(name).next().is_none(),
            "unexpectedly dispatched {name:?}"
        );
        self
    }

    /// Check an event specifically targeted a registered component name, e.g. `.assert_dispatched_to("summary", "saved")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_dispatched_to("post-list", "saved");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_dispatched_to(&mut self, target: &str, event: &str) -> &mut Self {
        assert!(
            self.dispatched(event).any(|item| item["component"] == target),
            "did not dispatch {event:?} to {target:?}"
        );
        self
    }

    /// Assert errors by field, message or rule, e.g. `.assert_has_errors(["form.title"])`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_has_errors(["title"]);
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_has_errors<'a>(
        &mut self,
        expected: impl IntoIterator<Item = impl Into<ErrorExpectation<'a>>>,
    ) -> &mut Self {
        self.check_errors(expected, false)
    }

    /// Check the specified errors and reject additional error fields,
    /// e.g. `.assert_only_has_errors([ErrorExpectation::Rule("form.title", "required")])`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_only_has_errors(["title"]);
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_only_has_errors<'a>(
        &mut self,
        expected: impl IntoIterator<Item = impl Into<ErrorExpectation<'a>>>,
    ) -> &mut Self {
        self.check_errors(expected, true)
    }

    #[track_caller]
    fn check_errors<'a>(
        &mut self,
        expected: impl IntoIterator<Item = impl Into<ErrorExpectation<'a>>>,
        only: bool,
    ) -> &mut Self {
        let errors = &self.state["memo"]["errors"];
        assert!(
            errors.as_object().is_some_and(|errors| !errors.is_empty()),
            "component has no validation errors"
        );
        let mut fields = std::collections::BTreeSet::new();
        for expectation in expected {
            let expectation = expectation.into();
            let field = match expectation {
                ErrorExpectation::Field(field)
                | ErrorExpectation::Message(field, _)
                | ErrorExpectation::Rule(field, _) => field,
            };
            let matched = match expectation {
                ErrorExpectation::Field(_) => errors[field]
                    .as_array()
                    .is_some_and(|messages| !messages.is_empty()),
                ErrorExpectation::Message(_, message) => errors[field]
                    .as_array()
                    .is_some_and(|messages| messages.iter().any(|m| m == message)),
                ErrorExpectation::Rule(_, rule) => self
                    .rules
                    .get(field)
                    .is_some_and(|names| names.iter().any(|name| name == rule)),
            };
            assert!(
                matched,
                "expected validation failure {expectation:?}, got {errors}"
            );
            fields.insert(field);
        }
        if only {
            assert_eq!(
                fields.len(),
                errors.as_object().map_or(0, |errors| errors.len()),
                "unexpected validation fields: {errors}"
            );
        }
        self
    }

    /// Check the error bag is empty, e.g. `.assert_has_no_errors()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_has_no_errors();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_has_no_errors(&mut self) -> &mut Self {
        let errors = &self.state["memo"]["errors"];
        assert!(
            errors.as_object().is_none_or(|errors| errors.is_empty()),
            "unexpected validation errors: {errors}"
        );
        self
    }

    fn redirect(&self) -> Option<&str> {
        self.effects["redirect"].as_str().or_else(|| {
            self.response()
                .status
                .is_redirection()
                .then(|| self.response().headers.get("location")?.to_str().ok())
                .flatten()
        })
    }

    /// Assert a Livewire or HTTP redirect. Pass a path or URL, e.g. `.assert_redirect("/posts")`,
    /// or use `.assert_redirect(None)` to accept any destination.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_redirect("/posts");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_redirect<'a>(&mut self, destination: impl Into<Option<&'a str>>) -> &mut Self {
        let actual = self
            .redirect()
            .unwrap_or_else(|| panic!("Oxwire did not redirect"));
        if let Some(expected) = destination.into() {
            assert!(
                same_url(&self.origin, actual, expected),
                "redirected to {actual:?}, expected {expected:?}"
            );
        }
        self
    }

    /// Check part of the destination, e.g. `.assert_redirect_contains("page=2")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_redirect_contains("/posts/");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_redirect_contains(&mut self, text: &str) -> &mut Self {
        assert!(
            self.redirect().is_some_and(|url| url.contains(text)),
            "no redirect containing {text:?}"
        );
        self
    }

    /// Resolve a Laravel route and compare its destination, e.g.
    /// `.assert_redirect_to_route(index, ()).await`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// async fn posts() {}
    /// component.assert_redirect_to_route(posts, ()).await;
    /// # }
    /// ```
    pub async fn assert_redirect_to_route<H, P>(&mut self, handler: H, params: impl RouteParams) -> &mut Self
    where
        H: RouteHandler<P>,
    {
        let destination = self
            .app
            .scope(async move || laravel::url::route(handler, params))
            .await
            .unwrap_or_else(|error| panic!("cannot resolve redirect route: {error}"));
        self.assert_redirect(destination.as_str())
    }

    /// Assert there is no redirect, e.g. `.assert_no_redirect()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_no_redirect();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_no_redirect(&mut self) -> &mut Self {
        assert!(
            self.redirect().is_none(),
            "unexpected redirect to {:?}",
            self.redirect()
        );
        self
    }

    /// Check a JavaScript effect, e.g. `.assert_js("console.log(message)", ["saved"])`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_js("notify", ["Saved"]);
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_js(&mut self, expression: &str, params: impl Serialize) -> &mut Self {
        let params = encode(params);
        let empty = Value::Array(Vec::new());
        assert!(
            self.effects["xjs"].as_array().into_iter().flatten().any(|item| {
                item["expression"] == expression
                    && equal(item.get("params").unwrap_or(&empty), &params, false)
            }),
            "no matching JavaScript effect {expression:?}"
        );
        self
    }

    /// Assert no JavaScript effects, e.g. `.assert_no_js()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_no_js();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_no_js(&mut self) -> &mut Self {
        assert!(
            self.effects["xjs"].as_array().is_none_or(Vec::is_empty),
            "unexpected JavaScript effects"
        );
        self
    }

    /// Check the filename, e.g. `.assert_file_downloaded("report.csv")`.
    /// Pass `None` to accept any download.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_file_downloaded("report.csv");
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_file_downloaded<'a>(&mut self, filename: impl Into<Option<&'a str>>) -> &mut Self {
        self.assert_file_downloaded_with(filename.into(), None, None)
    }

    /// Check a download's name, bytes and/or media type,
    /// e.g. `.assert_file_downloaded_with(Some("note.txt"), Some(b"hi"), Some("text/plain"))`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_file_downloaded_with(Some("report.csv"), Some(b"id,name\n"), Some("text/csv"));
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_file_downloaded_with(
        &mut self,
        filename: Option<&str>,
        content: Option<&[u8]>,
        content_type: Option<&str>,
    ) -> &mut Self {
        let download = &self.effects["download"];
        assert!(download.is_object(), "no download effect");
        if let Some(filename) = filename {
            assert_eq!(download["name"], filename, "download filename");
        }
        if let Some(content) = content {
            assert!(
                download["content"]
                    .as_str()
                    .and_then(|encoded| STANDARD.decode(encoded).ok())
                    .as_deref()
                    == Some(content),
                "download content did not match"
            );
        }
        if let Some(content_type) = content_type {
            assert_eq!(download["contentType"], content_type, "download content type");
        }
        self
    }

    /// Assert no download effect, e.g. `.assert_no_file_downloaded()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_no_file_downloaded();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_no_file_downloaded(&mut self) -> &mut Self {
        assert!(self.effects["download"].is_null(), "unexpected file download");
        self
    }

    /// Check the latest HTTP status, e.g. `.assert_status(419)`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_status(422);
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_status(&mut self, expected: impl IntoStatusCode) -> &mut Self {
        assert_eq!(
            self.response().status,
            expected.into_status_code(),
            "unexpected Oxwire response status"
        );
        self
    }

    /// Check for a 2xx response, e.g. `.assert_successful()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_successful();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_successful(&mut self) -> &mut Self {
        assert!(
            self.response().status.is_success(),
            "expected HTTP success, got {}",
            self.response().status
        );
        self
    }

    /// Check the stock CSRF rejection from `.cross_site_commit().await` (HTTP 419 with
    /// `X-CSRF-Error: token-mismatch`).
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_csrf_rejected();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_csrf_rejected(&mut self) -> &mut Self {
        self.assert_status(419);
        assert_eq!(
            self.response()
                .headers()
                .get("x-csrf-error")
                .and_then(|value| value.to_str().ok()),
            Some("token-mismatch"),
            "expected X-CSRF-Error: token-mismatch header on CSRF rejection"
        );
        self
    }

    status!(assert_ok, 200, "Assert HTTP 200, e.g. `.assert_ok()`.");
    status!(assert_created, 201, "Assert HTTP 201, e.g. `.assert_created()`.");
    status!(
        assert_accepted,
        202,
        "Assert HTTP 202, e.g. `.assert_accepted()`."
    );
    status!(
        assert_moved_permanently,
        301,
        "Assert HTTP 301, e.g. `.assert_moved_permanently()`."
    );
    status!(assert_found, 302, "Assert HTTP 302, e.g. `.assert_found()`.");
    status!(
        assert_not_modified,
        304,
        "Assert HTTP 304, e.g. `.assert_not_modified()`."
    );
    status!(
        assert_temporary_redirect,
        307,
        "Assert HTTP 307, e.g. `.assert_temporary_redirect()`."
    );
    status!(
        assert_permanent_redirect,
        308,
        "Assert HTTP 308, e.g. `.assert_permanent_redirect()`."
    );
    status!(
        assert_bad_request,
        400,
        "Assert HTTP 400, e.g. `.assert_bad_request()`."
    );
    status!(
        assert_unauthorized,
        401,
        "Assert HTTP 401, e.g. `.assert_unauthorized()`."
    );
    status!(
        assert_payment_required,
        402,
        "Assert HTTP 402, e.g. `.assert_payment_required()`."
    );
    status!(
        assert_forbidden,
        403,
        "Assert HTTP 403, e.g. `.assert_forbidden()`."
    );
    status!(
        assert_not_found,
        404,
        "Assert HTTP 404, e.g. `.assert_not_found()`."
    );
    status!(
        assert_method_not_allowed,
        405,
        "Assert HTTP 405, e.g. `.assert_method_not_allowed()`."
    );
    status!(
        assert_not_acceptable,
        406,
        "Assert HTTP 406, e.g. `.assert_not_acceptable()`."
    );
    status!(
        assert_request_timeout,
        408,
        "Assert HTTP 408, e.g. `.assert_request_timeout()`."
    );
    status!(
        assert_conflict,
        409,
        "Assert HTTP 409, e.g. `.assert_conflict()`."
    );
    status!(assert_gone, 410, "Assert HTTP 410, e.g. `.assert_gone()`.");
    status!(
        assert_unsupported_media_type,
        415,
        "Assert HTTP 415, e.g. `.assert_unsupported_media_type()`."
    );
    status!(
        assert_unprocessable,
        422,
        "Assert HTTP 422, e.g. `.assert_unprocessable()`."
    );
    status!(
        assert_failed_dependency,
        424,
        "Assert HTTP 424, e.g. `.assert_failed_dependency()`."
    );
    status!(
        assert_too_many_requests,
        429,
        "Assert HTTP 429, e.g. `.assert_too_many_requests()`."
    );
    status!(
        assert_internal_server_error,
        500,
        "Assert HTTP 500, e.g. `.assert_internal_server_error()`."
    );
    status!(
        assert_service_unavailable,
        503,
        "Assert HTTP 503, e.g. `.assert_service_unavailable()`."
    );

    /// Assert an empty HTTP 204 response, e.g. `.assert_no_content()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_no_content();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_no_content(&mut self) -> &mut Self {
        self.assert_status(204);
        assert!(
            self.response().body().is_empty(),
            "expected an empty response body"
        );
        self
    }

    /// Check for a 4xx response, e.g. `.assert_client_error()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_client_error();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_client_error(&mut self) -> &mut Self {
        assert!(
            self.response().status.is_client_error(),
            "expected a client error (4xx)"
        );
        self
    }

    /// Check for a 5xx response, e.g. `.assert_server_error()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_server_error();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_server_error(&mut self) -> &mut Self {
        assert!(
            self.response().status.is_server_error(),
            "expected a server error (5xx)"
        );
        self
    }
}

fn text_content(html: &str) -> String {
    scraper::Html::parse_fragment(html)
        .root_element()
        .text()
        .collect()
}

fn same_url(origin: &str, actual: &str, expected: &str) -> bool {
    actual == expected
        || actual.starts_with('/') && expected.strip_prefix(origin) == Some(actual)
        || expected.starts_with('/') && actual.strip_prefix(origin) == Some(expected)
}
