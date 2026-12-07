use std::error::Error;

use axum::http::header;
use cookie::Cookie;
use laravel::auth::Authenticatable;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use super::{Observed, Response, Testable, decode, encode};
use crate::Component;

impl Response {
    pub(super) fn record_view(&mut self, observed: &Observed) {
        self.component_view = observed.view_name.clone().zip(observed.view_data.clone());
    }

    /// The HTTP response as JSON, e.g. `response.json()["components"].is_array()`.
    /// Panics if the body is not JSON.
    pub fn json(&self) -> Value {
        decode(self.body())
    }

    /// Read a value saved in the web session, e.g. `response.session("cart.0.id")`.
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

    fn require_session(&self) {
        assert!(self.session.is_some(), "the Oxwire response has no web session");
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
        if let Ok(json) = serde_json::from_str::<Value>(self.body())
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

fn fragment(actual: &Value, expected: &Value) -> bool {
    contains(actual, expected)
        || match actual {
            Value::Array(values) => values.iter().any(|value| fragment(value, expected)),
            Value::Object(values) => values.values().any(|value| fragment(value, expected)),
            _ => false,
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
                    Value::Object(entries) => keys.extend(entries.clone()),
                    _ => panic!("a JSON structure must list keys or objects of keys"),
                }
            }
        }
        _ => panic!("a JSON structure must be a list or object"),
    }
    let matches = keys.iter().all(|(key, nested)| {
        if key == "*" {
            match actual {
                Value::Array(values) => values.iter().all(|value| structure(value, nested, exact)),
                Value::Object(values) => values.values().all(|value| structure(value, nested, exact)),
                _ => false,
            }
        } else {
            actual
                .as_object()
                .and_then(|obj| obj.get(key))
                .is_some_and(|value| structure(value, nested, exact))
        }
    });
    matches
        && (!exact
            || keys.iter().any(|(key, _)| key == "*")
            || actual
                .as_object()
                .is_none_or(|obj| obj.keys().all(|key| keys.iter().any(|(named, _)| key == named))))
}

fn satisfies<T: DeserializeOwned>(value: Option<&Value>, check: impl FnOnce(T) -> bool) -> bool {
    value
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .is_some_and(check)
}

// Each assertion inspects the last actual HTTP response and returns the
// testable component so updates and assertions can be chained.
macro_rules! checks {
    ($($(#[$doc:meta])* fn $name:ident($($arg:ident: $type:ty),*) |$response:ident| $condition:expr;)*) => {
        $(
            $(#[$doc])*
            #[track_caller]
            pub fn $name(&mut self, $($arg: $type),*) -> &mut Self {
                let $response = self.response();
                assert!($condition, "Oxwire HTTP assertion `{}` failed (status {})", stringify!($name), $response.status());
                self
            }
        )*
    };
}

impl<T: Component> Testable<T> {
    checks! {
        /// Assert an exact header value, e.g. `.assert_header("x-example", "sample")`.
        fn assert_header(name: &str, value: &str) |r| r.header(name) == Some(value);
        /// Assert that a header isn't set, e.g. `.assert_header_missing("location")`.
        fn assert_header_missing(name: &str) |r| !r.headers.contains_key(name);
        /// Assert that a header is set, e.g. `.assert_header_present("content-type")`.
        fn assert_header_present(name: &str) |r| r.headers.contains_key(name);
        /// Assert a substring of a header, e.g. `.assert_header_contains("content-type", "json")`.
        fn assert_header_contains(name: &str, text: &str) |r| r.header(name).is_some_and(|value| value.contains(text));

        /// Assert a response cookie's value, e.g. `.assert_cookie("theme", "dark")`.
        fn assert_cookie(name: &str, value: &str) |r| r.cookie(name).is_some_and(|cookie| {
            !r.expired(&cookie) && r.app.encrypter().ok()
                .and_then(|key| laravel_http::cookie::decrypt_value(name, cookie.value(), key))
                .as_deref().unwrap_or(cookie.value()) == value
        });
        /// Assert a response expires a cookie, e.g. `.assert_cookie_expired("theme")`.
        fn assert_cookie_expired(name: &str) |r| r.cookie(name).is_some_and(|cookie| r.expired(&cookie));
        /// Assert a response sets a live cookie, e.g. `.assert_cookie_present("theme")`.
        fn assert_cookie_present(name: &str) |r| r.cookie(name).is_some_and(|cookie| !r.expired(&cookie));
        /// Assert a response does not set a cookie, e.g. `.assert_cookie_missing("theme")`.
        fn assert_cookie_missing(name: &str) |r| r.cookie(name).is_none();

        /// Assert a JSON subset at the root, e.g. `.assert_json(serde_json::json!({"ok": true}))`.
        fn assert_json(expected: impl Serialize) |r| contains(&r.json(), &encode(expected));
        /// Assert exact JSON, e.g. `.assert_exact_json(serde_json::json!({"ok": true}))`.
        fn assert_exact_json(expected: impl Serialize) |r| r.json() == encode(expected);
        /// Assert exact JSON ignoring array order, e.g. `.assert_similar_json([2, 1])`.
        fn assert_similar_json(expected: impl Serialize) |r| sorted(r.json()) == sorted(encode(expected));
        /// Assert a JSON array or object's root size, e.g. `.assert_json_count(2)`.
        fn assert_json_count(count: usize) |r| json_count(&r.json()) == Some(count);
        /// Assert a JSON array or object's size at a path, e.g. `.assert_json_count_at("items", 2)`.
        fn assert_json_count_at(path: &str, count: usize) |r| at(&r.json(), path).and_then(json_count) == Some(count);
        /// Assert a value at a dot path, e.g. `.assert_json_path("items.0.id", 42)`.
        fn assert_json_path(path: &str, expected: impl Serialize) |r| at(&r.json(), path) == Some(&encode(expected));
        /// Assert a path is absent, e.g. `.assert_json_missing_path("secret")`.
        fn assert_json_missing_path(path: &str) |r| at(&r.json(), path).is_none();
        /// Assert a JSON subset somewhere in the body, e.g. `.assert_json_fragment(serde_json::json!({"id": 42}))`.
        fn assert_json_fragment(expected: impl Serialize) |r| fragment(&r.json(), &encode(expected));
        /// Assert a JSON subset appears nowhere in the body, e.g. `.assert_json_missing(serde_json::json!({"id": 99}))`.
        fn assert_json_missing(expected: impl Serialize) |r| !fragment(&r.json(), &encode(expected));
        /// Assert JSON keys, e.g. `.assert_json_structure(serde_json::json!({"items": {"*": ["id"]}}))`.
        fn assert_json_structure(expected: impl Serialize) |r| structure(&r.json(), &encode(expected), false);
        /// Assert exactly these JSON keys, e.g. `.assert_exact_json_structure(["items"])`.
        fn assert_exact_json_structure(expected: impl Serialize) |r| structure(&r.json(), &encode(expected), true);
        /// Assert a predicate against the decoded body, e.g. `.assert_json_matches(|body| body.is_object())`.
        fn assert_json_matches(check: impl FnOnce(&Value) -> bool) |r| check(&r.json());

        /// Assert a view name, e.g. `.assert_view_is("oxwire.counter")`.
        fn assert_view_is(name: &str) |r| r.view_name() == Some(name);
        /// Assert a value in the last rendered view, e.g. `.assert_view_has("count", 1)`.
        fn assert_view_has(path: &str, expected: impl Serialize) |r| r.view_value(path) == Some(&encode(expected));
        /// Assert a key exists in the last rendered view, e.g. `.assert_view_present("count")`.
        fn assert_view_present(path: &str) |r| r.view_value(path).is_some();
        /// Assert a key is absent from the last rendered view, e.g. `.assert_view_missing("secret")`.
        fn assert_view_missing(path: &str) |r| r.view_name().is_some() && r.view_value(path).is_none();
        /// Assert a rendered Laravel fragment, e.g. `.assert_fragment_is("summary")`.
        fn assert_fragment_is(fragment: &str) |r| r.view.as_ref().and_then(|view| view.fragment.as_deref()) == Some(fragment);
        /// Assert ordered escaped text in the HTTP body, e.g. `.assert_see_in_order(&["Cart", "Checkout"])`.
        fn assert_see_in_order(text: &[&str]) |r| text.iter().try_fold(r.body(), |rest, text| {
            rest.split_once(&laravel_http::html::escape(text)).map(|(_, rest)| rest)
        }).is_some();
        /// Assert that reading the HTTP body failed, e.g. `.assert_body_failed()`.
        fn assert_body_failed() |r| {
            r.asserted_body_failure.store(true, std::sync::atomic::Ordering::Relaxed);
            r.body_failed
        };

        /// Assert HTTP validation errors, e.g. `.assert_invalid(&["title"])`.
        fn assert_invalid(fields: &[&str]) |r| invalid(&r.validation_errors(), fields);
        /// Assert errors in a named Laravel session form, e.g. `.assert_invalid_in("checkout", &["title"])`.
        fn assert_invalid_in(form: &str, fields: &[&str]) |r| invalid(&r.form_errors(form), fields);
        /// Assert HTTP validation message substrings, e.g. `.assert_invalid_messages(&[("title", "required")])`.
        fn assert_invalid_messages(fields: &[(&str, &str)]) |r| {
            let errors = r.validation_errors();
            fields.iter().all(|(field, text)| errors.get(*field).and_then(Value::as_array).is_some_and(|messages| {
                messages.iter().filter_map(Value::as_str).any(|message| message.contains(text))
            }))
        };
        /// Assert no HTTP validation errors for these fields, or any field when empty, e.g. `.assert_valid(&[])`.
        fn assert_valid(fields: &[&str]) |r| {
            let errors = r.validation_errors();
            if fields.is_empty() { errors.is_empty() } else { fields.iter().all(|field| !errors.contains_key(*field)) }
        };
        /// Assert a web session value, e.g. `.assert_session_has("cart.0.id", 42)`.
        fn assert_session_has(path: &str, expected: impl Serialize) |r| r.session(path) == Some(&encode(expected));
        /// Assert a web session key is absent, e.g. `.assert_session_missing("cart")`.
        fn assert_session_missing(path: &str) |r| { r.require_session(); r.session(path).is_none_or(Value::is_null) };
        /// Assert a web session key is present, e.g. `.assert_session_present("cart")`.
        fn assert_session_present(path: &str) |r| r.session(path).is_some_and(|value| !value.is_null());
        /// Assert a flashed input value, e.g. `.assert_session_has_input("title", "Draft")`.
        fn assert_session_has_input(path: &str, expected: impl Serialize) |r| {
            r.session("_old_input").and_then(|data| at(data, path)) == Some(&encode(expected))
        };
        /// Assert a flashed input key is absent, e.g. `.assert_session_missing_input("password")`.
        fn assert_session_missing_input(path: &str) |r| {
            r.require_session();
            r.session("_old_input").and_then(|data| at(data, path)).is_none()
        };

        /// Assert the web session has an authenticated user, e.g. `.assert_authenticated()`.
        fn assert_authenticated() |r| r.logged_in().is_some();
        /// Assert the web session has no authenticated user, e.g. `.assert_guest()`.
        fn assert_guest() |r| r.logged_in().is_none();
        /// Assert the web session belongs to the given user, e.g. `.assert_authenticated_as(&user)`.
        fn assert_authenticated_as(user: &impl Authenticatable) |r| r.logged_in() == Some(&encode(user.auth_id()));
        /// Assert the application reported no errors, e.g. `.assert_nothing_reported()`.
        fn assert_nothing_reported() |r| r.reports.is_empty() && !r.handled.as_ref().is_some_and(|handled| handled.reported);
    }

    /// Assert and inspect the HTML head, e.g. `.assert_head().title("Products")`.
    #[track_caller]
    pub fn assert_head(&self) -> laravel::head::AssertableHead {
        use laravel_http::head::AssertableHeadInternals as _;
        let response = self.response();
        assert!(
            response
                .header("content-type")
                .is_some_and(|content| content.starts_with("text/html")),
            "expected an HTML response"
        );
        laravel::head::AssertableHead::from_markup(response.body())
    }

    /// Assert that JSON at a path passes a typed predicate, e.g. `.assert_json_path_where("count", |n: u32| n > 0)`.
    #[track_caller]
    pub fn assert_json_path_where<V: DeserializeOwned>(
        &mut self,
        path: &str,
        check: impl FnOnce(V) -> bool,
    ) -> &mut Self {
        assert!(
            satisfies(at(&self.response().json(), path), check),
            "JSON at {path:?} did not match"
        );
        self
    }

    /// Assert a view value passes a typed predicate, e.g. `.assert_view_where("count", |n: u32| n > 0)`.
    #[track_caller]
    pub fn assert_view_where<V: DeserializeOwned>(
        &mut self,
        path: &str,
        check: impl FnOnce(V) -> bool,
    ) -> &mut Self {
        assert!(
            satisfies(self.response().view_value(path), check),
            "view data at {path:?} did not match"
        );
        self
    }

    /// Assert a session value passes a typed predicate, e.g. `.assert_session_where("seen", |n: u32| n > 0)`.
    #[track_caller]
    pub fn assert_session_where<V: DeserializeOwned>(
        &mut self,
        path: &str,
        check: impl FnOnce(V) -> bool,
    ) -> &mut Self {
        assert!(
            satisfies(self.response().session(path), check),
            "session data at {path:?} did not match"
        );
        self
    }

    /// Assert the application handled this error type, e.g. `.assert_error::<MyError>()`.
    #[track_caller]
    pub fn assert_error<E: Error + Send + Sync + 'static>(&mut self) -> &mut Self {
        self.assert_error_where(|_: &E| true)
    }

    /// Assert a handled error passes a predicate, e.g. `.assert_error_where(|err: &MyError| err.retriable())`.
    #[track_caller]
    pub fn assert_error_where<E: Error + Send + Sync + 'static>(
        &mut self,
        check: impl FnOnce(&E) -> bool,
    ) -> &mut Self {
        assert!(
            self.response()
                .handled
                .as_ref()
                .and_then(|handled| error_of_type(&handled.error))
                .is_some_and(check),
            "handled error did not match {}",
            std::any::type_name::<E>()
        );
        self
    }

    /// Assert the application reported an error by type, e.g. `.assert_reported::<MyError>()`.
    #[track_caller]
    pub fn assert_reported<E: Error + Send + Sync + 'static>(&mut self) -> &mut Self {
        assert!(
            self.response().reported::<E>(),
            "no report for {}",
            std::any::type_name::<E>()
        );
        self
    }

    /// Assert the application did not report this error type, e.g. `.assert_not_reported::<MyError>()`.
    #[track_caller]
    pub fn assert_not_reported<E: Error + Send + Sync + 'static>(&mut self) -> &mut Self {
        assert!(
            !self.response().reported::<E>(),
            "unexpected report for {}",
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
