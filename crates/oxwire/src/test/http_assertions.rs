use std::{
    borrow::Cow,
    collections::HashSet,
    error::Error,
    fmt::{self, Write as _},
};

use axum::http::header;
use cookie::Cookie;
use laravel::auth::Authenticatable;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use super::{Observed, Response, Testable, encode};
use crate::Component;

mod json_parity;

impl Response {
    pub(super) fn record_view(&mut self, observed: &Observed) {
        self.component_view = observed.view_name.clone().zip(observed.view_data.clone());
    }

    /// The HTTP response as JSON, e.g. `response.json()["components"].is_array()`.
    /// Panics if reading failed or Laravel would reject the JSON body.
    ///
    /// ```
    /// # fn example(response: &mut oxwire::test::Response) {
    /// assert_eq!(response.json()["status"], "ready");
    /// # }
    /// ```
    #[track_caller]
    pub fn json(&self) -> Value {
        match self.try_json() {
            Ok(json) => json,
            Err(error) => self.fail(format_args!(
                "expected valid response JSON, observed {error} (body {})",
                brief(self.body())
            )),
        }
    }

    fn try_json(&self) -> Result<Value, String> {
        if self.body_failed {
            return Err("a body read failure".into());
        }
        let decoded = serde_json::from_slice::<Value>(&self.body).map_err(|error| error.to_string())?;
        if matches!(decoded, Value::Null | Value::Bool(false)) {
            return Err(format!("invalid response root {decoded}"));
        }
        Ok(decoded)
    }

    #[track_caller]
    fn fail(&self, detail: fmt::Arguments<'_>) -> ! {
        panic!(
            "Oxwire HTTP assertion failed (status {}): {detail}",
            self.status()
        )
    }

    #[track_caller]
    fn expect_value(&self, subject: &str, path: &str, actual: Option<&Value>, expected: impl Serialize) {
        let expected = encode(expected);
        if actual != Some(&expected) {
            self.fail(format_args!(
                "{subject} {path:?}: expected {}, observed {}",
                brief(expected),
                brief(actual)
            ));
        }
    }

    #[track_caller]
    fn expect_json(
        &self,
        subject: &str,
        expected: impl Serialize,
        check: impl FnOnce(&Value, &Value) -> bool,
    ) {
        let actual = self.json();
        let expected = encode(expected);
        if !check(&actual, &expected) {
            self.fail(format_args!(
                "expected {subject} {}, observed {}",
                brief(expected),
                brief(actual)
            ));
        }
    }

    #[track_caller]
    fn expect_fragment(&self, expected: impl Serialize, present: bool) {
        let actual = self.json();
        if let Some(member) = json_parity::fragment_mismatch(&actual, encode(expected), present) {
            let (expect, observed) = if present {
                ("present", "missing")
            } else {
                ("absent", "present")
            };
            self.fail(format_args!(
                "JSON member {}: expected {expect}, observed {observed} (body {})",
                brief(member),
                brief(actual)
            ));
        }
    }

    #[track_caller]
    fn json_path<'a>(&self, json: &'a Value, path: &str) -> Cow<'a, Value> {
        match json_path(json, path) {
            Ok(value) => value,
            Err(selector) => self.fail(format_args!(
                "JSON path {path:?}: selector {selector} requires an array or object"
            )),
        }
    }

    /// Read a value saved in the web session, e.g. `response.session("cart.0.id")`.
    ///
    /// ```
    /// # fn example(response: &mut oxwire::test::Response) {
    /// assert_eq!(response.session("status"), Some(&serde_json::json!("ready")));
    /// # }
    /// ```
    pub fn session(&self, path: &str) -> Option<&Value> {
        at(self.session.as_ref()?, path)
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    fn cookie(&self, name: &str) -> Option<Cookie<'static>> {
        self.headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|header| Cookie::parse_encoded(header.to_str().ok()?.to_owned()).ok())
            .find(|cookie| cookie.name() == name)
    }

    fn expired(&self, cookie: &Cookie<'_>) -> bool {
        if let Some(age) = cookie.max_age() {
            return !age.is_positive();
        }
        cookie
            .expires_datetime()
            .is_some_and(|time| time <= self.received_at)
    }

    fn cookie_state(&self, name: &str) -> &'static str {
        match self.cookie(name) {
            None => "absent",
            Some(cookie) if self.expired(&cookie) => "expired",
            Some(_) => "live",
        }
    }

    fn view_name(&self) -> Option<&str> {
        self.component_view
            .as_ref()
            .map(|(name, _)| name.as_str())
            .or_else(|| self.view.as_ref().map(|view| view.name.as_str()))
    }

    fn view_value(&self, path: &str) -> Option<&Value> {
        if let Some((_, data)) = &self.component_view {
            return at(data, path);
        }
        let (key, rest) = path.split_once('.').unwrap_or((path, ""));
        at(self.view.as_ref()?.data.get(key)?, rest)
    }

    #[track_caller]
    fn require_session(&self) {
        if self.session.is_none() {
            self.fail(format_args!("expected a web session, observed none"));
        }
    }

    fn form_errors(&self, form: &str) -> Map<String, Value> {
        self.session("errors")
            .and_then(|value| value.get(form))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    fn validation_errors(&self) -> Map<String, Value> {
        let mut errors = self.form_errors("default");
        if let Ok(json) = self.try_json()
            && let Some(data) = json.get("errors").and_then(Value::as_object)
        {
            errors.extend(data.clone());
        }
        errors
    }

    fn logged_in(&self) -> Option<&Value> {
        self.require_session();
        self.session(laravel_http::auth::USER_ID_KEY)
            .filter(|id| !id.is_null())
    }

    fn reported<E: Error + Send + Sync + 'static>(&self) -> bool {
        self.reports
            .iter()
            .any(|error| error_of_type::<E>(error).is_some())
            || self
                .handled
                .as_ref()
                .is_some_and(|handled| handled.reported && error_of_type::<E>(&handled.error).is_some())
    }
}

fn error_of_type<E: Error + Send + Sync + 'static>(error: &laravel::Error) -> Option<&E> {
    error
        .downcast_ref::<E>()
        .or_else(|| error.chain().find_map(|cause| cause.downcast_ref::<E>()))
}

fn at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(value);
    }
    path.split('.').try_fold(value, |value, segment| match value {
        Value::Array(values) => values.get(segment.parse::<usize>().ok()?),
        Value::Object(values) => values.get(segment),
        _ => None,
    })
}

// PHP leaves non-canonical index strings (such as "00" and "+0") as string keys.
fn json_member<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Array(values) => {
            if key != "0" && !matches!(key.as_bytes().first(), Some(b'1'..=b'9')) {
                return None;
            }
            values.get(key.parse::<usize>().ok()?)
        }
        Value::Object(values) => values.get(key),
        _ => None,
    }
}

fn json_path<'a, 'p>(value: &'a Value, path: &'p str) -> Result<Cow<'a, Value>, &'p str> {
    fn lookup<'a, 'p>(mut value: &'a Value, mut path: &[&'p str]) -> Result<Cow<'a, Value>, &'p str> {
        while let Some((&segment, rest)) = path.split_first() {
            if segment == "*" {
                let children: Box<dyn Iterator<Item = &Value>> = match value {
                    Value::Array(values) => Box::new(values.iter()),
                    Value::Object(values) => Box::new(values.values()),
                    _ => return Ok(Cow::Borrowed(&Value::Null)),
                };
                // Laravel collapses projections if another wildcard follows.
                let collapse = rest.contains(&"*");
                let mut results = Vec::new();
                for child in children {
                    let projected = lookup(child, rest)?.into_owned();
                    if !collapse {
                        results.push(projected);
                    } else if let Value::Array(values) = projected {
                        results.extend(values);
                    }
                }
                return Ok(Cow::Owned(Value::Array(results)));
            }
            let member = match (segment, value) {
                ("{first}", Value::Array(values)) => values.first(),
                ("{last}", Value::Array(values)) => values.last(),
                ("{first}", Value::Object(values)) => values.values().next(),
                ("{last}", Value::Object(values)) => values.values().next_back(),
                ("{first}" | "{last}", _) => return Err(segment),
                (r"\*", _) => json_member(value, "*"),
                (r"\{first}", _) => json_member(value, "{first}"),
                (r"\{last}", _) => json_member(value, "{last}"),
                _ => json_member(value, segment),
            };
            let Some(member) = member else {
                return Ok(Cow::Borrowed(&Value::Null));
            };
            (value, path) = (member, rest);
        }
        Ok(Cow::Borrowed(value))
    }

    lookup(value, &path.split('.').collect::<Vec<_>>())
}

fn contains(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Object(actual), Value::Object(expected)) => expected
            .iter()
            .all(|(key, value)| actual.get(key).is_some_and(|actual| contains(actual, value))),
        (Value::Array(actual), Value::Array(expected)) => {
            actual.len() >= expected.len()
                && actual
                    .iter()
                    .zip(expected)
                    .all(|(actual, expected)| contains(actual, expected))
        }
        _ => actual == expected,
    }
}

fn sorted(value: Value) -> Value {
    match value {
        Value::Array(values) => {
            let mut list = values.into_iter().map(sorted).collect::<Vec<_>>();
            list.sort_by_cached_key(Value::to_string);
            Value::Array(list)
        }
        Value::Object(values) => {
            let mut entries = values.into_iter().collect::<Vec<_>>();
            entries.sort_by(|(left, _), (right, _)| left.cmp(right));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, sorted(value)))
                    .collect(),
            )
        }
        value => value,
    }
}

fn structure(actual: &Value, expected: &Value, exact: bool) -> bool {
    let mut keys = Vec::new();
    let mut add = |entries: &Map<String, Value>| {
        keys.extend(entries.iter().map(|(key, value)| (key.clone(), value.clone())));
    };
    match expected {
        Value::Null => return true,
        Value::Object(entries) => add(entries),
        Value::Array(entries) => {
            for item in entries {
                match item {
                    Value::String(key) => keys.push((key.clone(), Value::Null)),
                    Value::Number(key) if key.is_i64() || key.is_u64() => {
                        keys.push((key.to_string(), Value::Null));
                    }
                    Value::Object(entries) => keys.extend(entries.clone()),
                    _ => panic!("a JSON structure must list keys or objects of keys"),
                }
            }
        }
        _ => panic!("a JSON structure must be a list or object"),
    }
    let wildcard = |key: &str, nested: &Value| key == "*" && !nested.is_null();
    if exact {
        let Some(count) = json_count(actual) else {
            return false;
        };
        // Laravel skips the exact key comparison for a sole star. Below, only
        // a star with a nested structure is a wildcard.
        if !matches!(keys.as_slice(), [(key, _)] if key == "*") {
            let names: HashSet<_> = keys.iter().map(|(key, _)| key.as_str()).collect();
            if count != keys.len()
                || count != names.len()
                || !names.iter().all(|key| json_member(actual, key).is_some())
            {
                return false;
            }
        }
    }

    keys.iter().all(|(key, nested)| {
        if wildcard(key, nested) {
            match actual {
                Value::Array(values) => values.iter().all(|value| structure(value, nested, exact)),
                Value::Object(values) => values.values().all(|value| structure(value, nested, exact)),
                _ => false,
            }
        } else {
            json_member(actual, key).is_some_and(|value| structure(value, nested, exact))
        }
    })
}

fn satisfies<T: DeserializeOwned>(value: Option<&Value>, check: impl FnOnce(T) -> bool) -> bool {
    value
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .is_some_and(check)
}

// Keep diagnostics useful even for a response near the testing body limit.
fn brief(value: impl fmt::Debug) -> String {
    struct Bounded(String);
    impl fmt::Write for Bounded {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            let budget = 512_usize.saturating_sub(self.0.len());
            if text.len() <= budget {
                self.0.push_str(text);
                return Ok(());
            }
            self.0.push_str(&text[..text.floor_char_boundary(budget)]);
            Err(fmt::Error)
        }
    }

    let mut buffer = Bounded(String::new());
    if write!(buffer, "{value:?}").is_err() {
        buffer.0.push('…');
    }
    buffer.0
}

macro_rules! verify {
    ($response:expr, $condition:expr, $($message:tt)*) => {
        if !$condition {
            $response.fail(format_args!($($message)*));
        }
    };
}

// Each assertion inspects the last actual HTTP response and returns the
// testable component so updates and assertions can be chained.
macro_rules! checks {
    ($($(#[$doc:meta])* fn $name:ident($($arg:ident: $type:ty),*) |$response:ident| $check:block;)*) => {
        $(
            $(#[$doc])*
            #[track_caller]
            pub fn $name(&mut self, $($arg: $type),*) -> &mut Self {
                let $response = self.response();
                $check
                self
            }
        )*
    };
}

impl<T: Component> Testable<T> {
    checks! {
        /// Assert an exact header value, e.g. `.assert_header("x-example", "sample")`.
        fn assert_header(name: &str, value: &str) |r| {
            let actual = r.header(name);
            verify!(r, actual == Some(value), "header {name:?}: expected {value:?}, observed {}", brief(r.headers.get(name)));
        };
        /// Assert that a header isn't set, e.g. `.assert_header_missing("location")`.
        fn assert_header_missing(name: &str) |r| {
            let actual = r.headers.get(name);
            verify!(r, actual.is_none(), "header {name:?}: expected absent, observed {}", brief(actual));
        };
        /// Assert that a header is set, e.g. `.assert_header_present("content-type")`.
        fn assert_header_present(name: &str) |r| {
            verify!(r, r.headers.contains_key(name), "header {name:?}: expected present, observed absent");
        };
        /// Assert a substring of a header, e.g. `.assert_header_contains("content-type", "json")`.
        fn assert_header_contains(name: &str, text: &str) |r| {
            let actual = r.header(name);
            verify!(r, actual.is_some_and(|value| value.contains(text)), "header {name:?}: expected substring {text:?}, observed {}", brief(r.headers.get(name)));
        };

        /// Assert a response cookie's value, e.g. `.assert_cookie("theme", "dark")`.
        fn assert_cookie(name: &str, value: &str) |r| {
            let cookie = r.cookie(name);
            let actual = cookie.as_ref().filter(|cookie| !r.expired(cookie)).map(|cookie| {
                r.app.encrypter().ok()
                    .and_then(|key| laravel_http::cookie::decrypt_value(name, cookie.value(), key))
                    .unwrap_or_else(|| cookie.value().to_owned())
            });
            verify!(r, actual.as_deref() == Some(value), "cookie {name:?}: expected live value {}, observed {}", brief(value), brief(actual));
        };
        /// Assert a response expires a cookie, e.g. `.assert_cookie_expired("theme")`.
        fn assert_cookie_expired(name: &str) |r| {
            let actual = r.cookie_state(name);
            verify!(r, actual == "expired", "cookie {name:?}: expected expired, observed {actual}");
        };
        /// Assert a response sets a live cookie, e.g. `.assert_cookie_present("theme")`.
        fn assert_cookie_present(name: &str) |r| {
            let actual = r.cookie_state(name);
            verify!(r, actual == "live", "cookie {name:?}: expected a live cookie, observed {actual}");
        };
        /// Assert a response does not set a cookie, e.g. `.assert_cookie_missing("theme")`.
        fn assert_cookie_missing(name: &str) |r| {
            let actual = r.cookie_state(name);
            verify!(r, actual == "absent", "cookie {name:?}: expected absent, observed {actual}");
        };

        /// Assert a JSON subset at the root, e.g. `.assert_json(serde_json::json!({"ok": true}))`.
        fn assert_json(expected: impl Serialize) |r| {
            r.expect_json("a root subset", expected, contains);
        };
        /// Assert exact JSON, e.g. `.assert_exact_json(serde_json::json!({"ok": true}))`.
        fn assert_exact_json(expected: impl Serialize) |r| {
            r.expect_json("exact JSON", expected, PartialEq::eq);
        };
        /// Assert exact JSON ignoring array order, e.g. `.assert_similar_json([2, 1])`.
        fn assert_similar_json(expected: impl Serialize) |r| {
            r.expect_json("similar JSON", expected, |actual, expected| sorted(actual.clone()) == sorted(expected.clone()));
        };
        /// Assert a JSON array or object's root size, e.g. `.assert_json_count(2)`.
        fn assert_json_count(count: usize) |r| {
            let actual = r.json();
            verify!(r, json_count(&actual) == Some(count), "JSON root: expected {count} entries, observed {}", brief(&actual));
        };
        /// Assert a JSON array or object's size at a path, e.g. `.assert_json_count_at("items", 2)`.
        fn assert_json_count_at(path: &str, count: usize) |r| {
            let json = r.json();
            let actual = r.json_path(&json, path);
            verify!(r, json_count(&actual) == Some(count), "JSON path {path:?}: expected {count} entries, observed {}", brief(actual));
        };
        /// Assert a value at a dot path, e.g. `.assert_json_path("items.0.id", 42)`.
        fn assert_json_path(path: &str, expected: impl Serialize) |r| {
            let json = r.json();
            r.expect_value("JSON path", path, Some(&r.json_path(&json, path)), expected);
        };
        /// Assert a path is absent, e.g. `.assert_json_missing_path("items.*.secret")`.
        fn assert_json_missing_path(path: &str) |r| {
            let json = r.json();
            if let Some((matched, value)) = json_parity::missing_path_match(&json, path) {
                r.fail(format_args!("JSON path {path:?}: expected absent, observed {matched:?} = {}", brief(value)));
            }
        };
        /// Assert each JSON fragment member occurs somewhere, e.g. `.assert_json_fragment(serde_json::json!({"id": 42}))`.
        fn assert_json_fragment(expected: impl Serialize) |r| {
            r.expect_fragment(expected, true);
        };
        /// Assert no JSON fragment member occurs, e.g. `.assert_json_missing(serde_json::json!({"id": 99}))`.
        fn assert_json_missing(expected: impl Serialize) |r| {
            r.expect_fragment(expected, false);
        };
        /// Assert JSON keys, e.g. `.assert_json_structure(serde_json::json!({"items": {"*": ["id"]}}))`.
        fn assert_json_structure(expected: impl Serialize) |r| {
            r.expect_json("JSON structure", expected, |actual, expected| structure(actual, expected, false));
        };
        /// Assert exactly these JSON keys, e.g. `.assert_exact_json_structure(["items"])`.
        fn assert_exact_json_structure(expected: impl Serialize) |r| {
            r.expect_json("exact JSON structure", expected, |actual, expected| structure(actual, expected, true));
        };
        /// Assert a predicate against the decoded body, e.g. `.assert_json_matches(|body| body.is_object())`.
        fn assert_json_matches(check: impl FnOnce(&Value) -> bool) |r| {
            let actual = r.json();
            verify!(r, check(&actual), "expected JSON body to satisfy predicate, observed {}", brief(&actual));
        };

        /// Assert a view name, e.g. `.assert_view_is("oxwire.counter")`.
        fn assert_view_is(name: &str) |r| {
            let actual = r.view_name();
            verify!(r, actual == Some(name), "view: expected {name:?}, observed {}", brief(actual));
        };
        /// Assert a value in the last rendered view, e.g. `.assert_view_has("count", 1)`.
        fn assert_view_has(path: &str, expected: impl Serialize) |r| {
            r.expect_value("view data", path, r.view_value(path), expected);
        };
        /// Assert a key exists in the last rendered view, e.g. `.assert_view_present("count")`.
        fn assert_view_present(path: &str) |r| {
            verify!(r, r.view_value(path).is_some(), "view data {path:?}: expected present, observed absent (view {:?})", r.view_name());
        };
        /// Assert a key is absent from the last rendered view, e.g. `.assert_view_missing("secret")`.
        fn assert_view_missing(path: &str) |r| {
            let actual = r.view_value(path);
            verify!(r, r.view_name().is_some() && actual.is_none(), "view data {path:?}: expected absent in a rendered view, observed {} (view {:?})", brief(actual), r.view_name());
        };
        /// Assert a rendered Laravel fragment, e.g. `.assert_fragment_is("summary")`.
        fn assert_fragment_is(fragment: &str) |r| {
            let actual = r.view.as_ref().and_then(|view| view.fragment.as_deref());
            verify!(r, actual == Some(fragment), "view fragment: expected {fragment:?}, observed {}", brief(actual));
        };
        /// Assert ordered escaped text in the HTTP body, e.g. `.assert_see_in_order(&["Cart", "Checkout"])`.
        fn assert_see_in_order(text: &[&str]) |r| {
            let mut rest = r.body();
            for text in text {
                let Some((_, tail)) = rest.split_once(&laravel_http::html::escape(text)) else {
                    r.fail(format_args!("expected {text:?} next in the response text, observed {}", brief(rest)));
                };
                rest = tail;
            }
        };
        /// Assert that reading the HTTP body failed, e.g. `.assert_body_failed()`.
        fn assert_body_failed() |r| {
            r.asserted_body_failure.store(true, std::sync::atomic::Ordering::Relaxed);
            verify!(r, r.body_failed, "expected body read failure, observed {} bytes without a read error", r.body.len());
        };

        /// Assert HTTP validation errors, e.g. `.assert_invalid(&["title"])`.
        fn assert_invalid(fields: &[&str]) |r| {
            let errors = r.validation_errors();
            verify!(r, invalid(&errors, fields), "expected validation errors for {fields:?}, observed {}", brief(errors));
        };
        /// Assert errors in a named Laravel session form, e.g. `.assert_invalid_in("checkout", &["title"])`.
        fn assert_invalid_in(form: &str, fields: &[&str]) |r| {
            let errors = r.form_errors(form);
            verify!(r, invalid(&errors, fields), "expected validation errors for {fields:?} in form {form:?}, observed {}", brief(errors));
        };
        /// Assert HTTP validation message substrings, e.g. `.assert_invalid_messages(&[("title", "required")])`.
        fn assert_invalid_messages(fields: &[(&str, &str)]) |r| {
            let errors = r.validation_errors();
            for (field, text) in fields {
                let actual = errors.get(*field);
                verify!(r, actual.and_then(Value::as_array).is_some_and(|messages| {
                    messages.iter().filter_map(Value::as_str).any(|message| message.contains(text))
                }), "validation for {field:?}: expected a message containing {text:?}, observed {}", brief(actual));
            }
        };
        /// Assert no HTTP validation errors for these fields, or any field when empty, e.g. `.assert_valid(&[])`.
        fn assert_valid(fields: &[&str]) |r| {
            let errors = r.validation_errors();
            let clean = if fields.is_empty() { errors.is_empty() } else { fields.iter().all(|field| !errors.contains_key(*field)) };
            verify!(r, clean, "expected no validation errors for {fields:?}, observed {}", brief(errors));
        };
        /// Assert a web session value, e.g. `.assert_session_has("cart.0.id", 42)`.
        fn assert_session_has(path: &str, expected: impl Serialize) |r| {
            r.expect_value("session", path, r.session(path), expected);
        };
        /// Assert a web session key is absent, e.g. `.assert_session_missing("cart")`.
        fn assert_session_missing(path: &str) |r| {
            let actual = r.session(path);
            verify!(r, r.session.is_some() && actual.is_none_or(Value::is_null), "session key {path:?}: expected absent in an active session, observed {} (active session {})", brief(actual), r.session.is_some());
        };
        /// Assert a web session key is present, e.g. `.assert_session_present("cart")`.
        fn assert_session_present(path: &str) |r| {
            let actual = r.session(path);
            verify!(r, actual.is_some_and(|value| !value.is_null()), "session key {path:?}: expected present, observed {}", brief(actual));
        };
        /// Assert a flashed input value, e.g. `.assert_session_has_input("title", "Draft")`.
        fn assert_session_has_input(path: &str, expected: impl Serialize) |r| {
            r.expect_value("flashed input", path, r.session("_old_input").and_then(|data| at(data, path)), expected);
        };
        /// Assert a flashed input key is absent, e.g. `.assert_session_missing_input("password")`.
        fn assert_session_missing_input(path: &str) |r| {
            let actual = r.session("_old_input").and_then(|data| at(data, path));
            verify!(r, r.session.is_some() && actual.is_none(), "flashed input {path:?}: expected absent in an active session, observed {} (active session {})", brief(actual), r.session.is_some());
        };

        /// Assert the web session has an authenticated user, e.g. `.assert_authenticated()`.
        fn assert_authenticated() |r| {
            verify!(r, r.logged_in().is_some(), "expected an authenticated user, observed no user");
        };
        /// Assert the web session has no authenticated user, e.g. `.assert_guest()`.
        fn assert_guest() |r| {
            let actual = r.logged_in();
            verify!(r, actual.is_none(), "expected a guest, observed user {}", brief(actual));
        };
        /// Assert the web session belongs to the given user, e.g. `.assert_authenticated_as(&user)`.
        fn assert_authenticated_as(user: &impl Authenticatable) |r| {
            r.expect_value("session", "authenticated user ID", r.logged_in(), user.auth_id());
        };
        /// Assert the application reported no errors, e.g. `.assert_nothing_reported()`.
        fn assert_nothing_reported() |r| {
            let handled = r.handled.as_ref().filter(|handled| handled.reported).map(|handled| &handled.error);
            verify!(r, r.reports.is_empty() && handled.is_none(), "expected no reported errors, observed reports {} and handled error {}", brief(&r.reports), brief(handled));
        };
    }

    /// Assert and inspect the HTML head, e.g. `.assert_head().title("Products")`.
    ///
    /// ```
    /// # fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// let head = component.assert_head();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_head(&self) -> laravel::head::AssertableHead {
        use laravel_http::head::AssertableHeadInternals as _;
        let response = self.response();
        let content = response.header("content-type");
        verify!(
            response,
            content.is_some_and(|content| content.starts_with("text/html")),
            "header \"content-type\": expected HTML, observed {}",
            brief(content)
        );
        laravel::head::AssertableHead::from_markup(response.body())
    }

    /// Assert that JSON at a path passes a typed predicate, e.g. `.assert_json_path_where("count", |n: u32| n > 0)`.
    ///
    /// ```
    /// # fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_json_path_where("data.count", |count: u32| count >= 1);
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_json_path_where<V: DeserializeOwned>(
        &mut self,
        path: &str,
        check: impl FnOnce(V) -> bool,
    ) -> &mut Self {
        let response = self.response();
        let json = response.json();
        let value = response.json_path(&json, path);
        verify!(
            response,
            satisfies(Some(&value), check),
            "JSON path {path:?}: expected predicate to pass, observed {}",
            brief(value)
        );
        self
    }

    /// Assert a view value passes a typed predicate, e.g. `.assert_view_where("count", |n: u32| n > 0)`.
    ///
    /// ```
    /// # fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_view_where("heading", |heading: String| !heading.is_empty());
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_view_where<V: DeserializeOwned>(
        &mut self,
        path: &str,
        check: impl FnOnce(V) -> bool,
    ) -> &mut Self {
        let response = self.response();
        let value = response.view_value(path);
        verify!(
            response,
            satisfies(value, check),
            "view data {path:?}: expected predicate to pass, observed {}",
            brief(value)
        );
        self
    }

    /// Assert a session value passes a typed predicate, e.g. `.assert_session_where("seen", |n: u32| n > 0)`.
    ///
    /// ```
    /// # fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_session_where("attempts", |attempts: u32| attempts < 3);
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_session_where<V: DeserializeOwned>(
        &mut self,
        path: &str,
        check: impl FnOnce(V) -> bool,
    ) -> &mut Self {
        let response = self.response();
        let value = response.session(path);
        verify!(
            response,
            satisfies(value, check),
            "session key {path:?}: expected predicate to pass, observed {}",
            brief(value)
        );
        self
    }

    /// Assert the application handled this error type, e.g. `.assert_error::<MyError>()`.
    ///
    /// ```
    /// # fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_error::<std::io::Error>();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_error<E: Error + Send + Sync + 'static>(&mut self) -> &mut Self {
        self.assert_error_where(|_: &E| true)
    }

    /// Assert a handled error passes a predicate, e.g. `.assert_error_where(|err: &MyError| err.retriable())`.
    ///
    /// ```
    /// # fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_error_where(|error: &std::io::Error| error.kind() == std::io::ErrorKind::NotFound);
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_error_where<E: Error + Send + Sync + 'static>(
        &mut self,
        check: impl FnOnce(&E) -> bool,
    ) -> &mut Self {
        let response = self.response();
        let handled = response.handled.as_ref().map(|handled| &handled.error);
        verify!(
            response,
            handled.and_then(|error| error_of_type(error)).is_some_and(check),
            "expected a handled {} matching the predicate, observed {}",
            std::any::type_name::<E>(),
            brief(handled)
        );
        self
    }

    /// Assert the application reported an error by type, e.g. `.assert_reported::<MyError>()`.
    ///
    /// ```
    /// # fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_reported::<std::io::Error>();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_reported<E: Error + Send + Sync + 'static>(&mut self) -> &mut Self {
        let response = self.response();
        verify!(
            response,
            response.reported::<E>(),
            "expected reported {}, observed {}",
            std::any::type_name::<E>(),
            brief(&response.reports)
        );
        self
    }

    /// Assert the application did not report this error type, e.g. `.assert_not_reported::<MyError>()`.
    ///
    /// ```
    /// # fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.assert_not_reported::<std::io::Error>();
    /// # }
    /// ```
    #[track_caller]
    pub fn assert_not_reported<E: Error + Send + Sync + 'static>(&mut self) -> &mut Self {
        let response = self.response();
        verify!(
            response,
            !response.reported::<E>(),
            "expected no report of {}, but found one",
            std::any::type_name::<E>()
        );
        self
    }
}

fn invalid(errors: &Map<String, Value>, fields: &[&str]) -> bool {
    !errors.is_empty() && fields.iter().all(|field| errors.contains_key(*field))
}

fn json_count(value: &Value) -> Option<usize> {
    match value {
        Value::Object(items) => Some(items.len()),
        Value::Array(items) => Some(items.len()),
        _ => None,
    }
}
