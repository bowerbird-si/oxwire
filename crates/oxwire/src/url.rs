use std::collections::BTreeMap;

use oxwire_core::__private::{Leaf, ScalarCodec, Shape};
use serde_json::{Map, Value};

use crate::{Cx, Path, Result, Wire};

/// Options for one generated or runtime URL-bound property.
///
/// ```
/// let mut search = oxwire::QueryBinding::form("filters.query");
/// search.options.alias = Some("q");
/// search.options.history = true;
/// search.options.keep = false;
/// search.options.except = serde_json::json!("");
/// search.options.nullable = Some(false);
/// assert_eq!(search.path, "filters.query");
/// ```
pub struct Url {
    /// Alternate query key.
    pub alias: Option<&'static str>,
    /// Push rather than replace history entries.
    pub history: bool,
    /// Keep a default value in the query.
    pub keep: bool,
    /// Omit this value from the query.
    pub except: Value,
    /// Override empty-value nullability.
    pub nullable: Option<bool>,
}

impl Url {
    /// Read one URL-bound path at mount and register its browser effect.
    ///
    /// ```
    /// # fn mount(cx: &mut oxwire::Cx, state: &mut impl oxwire::Wire) -> oxwire::Result<()> {
    /// oxwire::QueryBinding::legacy("page").options.mount(cx, "page", state)
    /// # }
    /// ```
    pub fn mount(self, cx: &mut Cx, name: &str, state: &mut impl Wire) -> Result<()> {
        self.mount_with_mode(cx, name, state, false)
    }

    ///
    /// ```
    /// # fn mount(cx: &mut oxwire::Cx, state: &mut impl oxwire::Wire) -> oxwire::Result<()> {
    /// oxwire::QueryBinding::legacy("query").options.mount_raw(cx, "query", state)
    /// # }
    /// ```
    #[doc(hidden)]
    pub fn mount_raw(self, cx: &mut Cx, name: &str, state: &mut impl Wire) -> Result<()> {
        self.mount_with_mode(cx, name, state, true)
    }

    fn mount_with_mode(self, cx: &mut Cx, name: &str, state: &mut impl Wire, literal: bool) -> Result<()> {
        Shape::with_factory_gate(
            || crate::runtime::check_request_poison().is_ok(),
            || crate::runtime::user_callback(|| self.mount_gated(cx, name, state, literal))?,
        )
    }

    fn mount_gated(self, cx: &mut Cx, name: &str, state: &mut impl Wire, literal: bool) -> Result<()> {
        let path = Path::parse_with_limit(name, cx.input_limits.max_path_depth.unwrap_or(usize::MAX))
            .map_err(|error| crate::component::protocol(error.into()))?;
        if path
            .segments()
            .first()
            .is_some_and(|root| cx.reactive_roots.contains(root))
            || state_shape(state).check_path(path.segments()).is_err()
        {
            return Ok(());
        }
        crate::runtime::check_request_poison()?;
        let alias = self.alias.or_else(|| name.rsplit_once('.').map(|(_, leaf)| leaf));
        let key = alias.unwrap_or(name);
        cx.url(
            name,
            serde_json::json!({
                "as": alias,
                "use": if self.history { "push" } else { "replace" },
                "alwaysShow": self.keep,
                "except": self.except
            }),
        );

        if literal {
            if let Some(text) = cx.raw_mount_query(key) {
                let _ =
                    crate::runtime::user_callback(|| state.assign(&path, Value::String(text.to_owned())))?;
            }
            return Ok(());
        }

        let raw = get_query(cx.mount_query(), key);
        let Some(raw) = raw else {
            return Ok(());
        };
        let mut next = decode(raw.clone(), &cx.input_limits)?;
        let Some(shape) = path_shape(state_shape(state), path.segments()) else {
            return Ok(());
        };
        let nullable = self.nullable.unwrap_or(matches!(shape, Shape::Option(_)));
        let inner = match shape {
            Shape::Option(inner) => Shape::invoke(inner),
            _ => shape,
        };
        let enum_shape = matches!(
            inner,
            Shape::Scalar(ScalarCodec::EnumString(_) | ScalarCodec::EnumInteger(_))
        );
        let original = crate::runtime::user_callback(|| state.get(&path))?.unwrap_or_default();
        if raw.is_null() {
            next = if nullable {
                Value::Null
            } else {
                Value::String(String::new())
            };
        } else if let Value::String(raw) = raw
            && matches!(next, Value::Array(_) | Value::Object(_))
            && original.is_string()
        {
            next = Value::String(raw.clone());
        }
        if matches!(inner, Shape::Leaf(Leaf::String)) && !next.is_null() {
            next = match next {
                Value::Bool(false) => Value::String(String::new()),
                Value::Bool(true) => Value::String("1".into()),
                Value::Number(number) => Value::String(number.to_string()),
                next => next,
            };
        }
        if (next.is_array() || next.is_object()) && (original.is_array() || original.is_object()) {
            next = merge(original, next);
        }
        // This is an attribute assignment, not hydrateFromType. In the
        // Referer case PHP sees an empty string, not a null numeric.
        if next.as_str() == Some("")
            && matches!(
                inner,
                Shape::Leaf(Leaf::Signed | Leaf::Unsigned | Leaf::Float | Leaf::Float32)
            )
        {
            return Ok(());
        }

        if enum_shape && (next.is_string() || next.as_i64().is_some()) {
            if next.as_str() == Some("") && !nullable {
                return Err(laravel::abort_with(500, "Invalid backing for URL-bound enum"));
            }
            match crate::runtime::user_callback(|| {
                oxwire_core::with_date_timezone(cx.date_timezone.clone(), || state.assign(&path, next))
            })? {
                Ok(()) => {}
                Err(crate::PathError::Value) if nullable => {
                    let _ = crate::runtime::user_callback(|| state.assign(&path, Value::Null))?;
                }
                Err(crate::PathError::Value) => {
                    return Err(laravel::abort_with(500, "Invalid backing for URL-bound enum"));
                }
                Err(_) => {}
            }
            return Ok(());
        }

        let _ = crate::runtime::user_callback(|| {
            oxwire_core::with_date_timezone(cx.date_timezone.clone(), || state.assign(&path, next))
        })?;
        Ok(())
    }
}

#[doc(hidden)]
pub trait RawUrlString {}
impl RawUrlString for String {}
impl RawUrlString for Option<String> {}

#[doc(hidden)]
pub fn require_raw_url_string(_: &impl RawUrlString) {}

fn state_shape<T: Wire>(_: &T) -> Shape {
    Shape::invoke(T::shape)
}

fn path_shape(mut shape: Shape, path: &[&str]) -> Option<Shape> {
    for segment in path {
        while let Shape::Option(inner) = shape {
            shape = Shape::invoke(inner);
        }
        let factory = match shape {
            Shape::Map(inner) | Shape::OrderedMap(inner) | Shape::List(inner) | Shape::Ordered(_, inner) => {
                inner
            }
            _ => {
                let field = shape.fields().iter().find(|field| field.name == *segment)?;
                field.shape
            }
        };
        shape = Shape::invoke(factory);
    }
    Some(shape)
}

fn get_query<'a>(query: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    let mut path = key.split('.');
    let mut current = query.get(path.next()?)?;
    for part in path {
        current = match current {
            Value::Array(values) => values.as_slice().get(part.parse::<usize>().ok()?)?,
            Value::Object(fields) => fields.get(part)?,
            _ => return None,
        };
    }
    Some(current)
}

#[cfg(fuzzing)]
pub(crate) fn decode_value(raw: Value, limits: &crate::Limits) -> Result<Value> {
    decode(raw, limits)
}

fn decode(raw: Value, limits: &crate::Limits) -> Result<Value> {
    // Match JSON_BIGINT_AS_STRING and preserve a literal when PHP JSON
    // returns null or a nonfinite float.
    fn normalize(value: Value) -> Value {
        match value {
            Value::Number(n) if !n.as_str().contains(['e', 'E', '.']) && n.as_i64().is_none() => {
                Value::String(n.to_string())
            }
            Value::Array(values) => Value::Array(values.into_iter().map(normalize).collect()),
            Value::Object(values) => shape(
                values
                    .into_iter()
                    .map(|(key, value)| (key, normalize(value)))
                    .collect(),
            ),
            value => value,
        }
    }
    if let Some(raw) = raw.as_str() {
        match oxwire_core::parse_input_json(raw.as_bytes(), limits) {
            Ok(value)
                if !value.is_null()
                    && !matches!(&value, Value::Number(n) if n.as_str().contains(['.', 'e', 'E']) && n.as_f64().is_none_or(|f| !f.is_finite())) =>
            {
                return Ok(normalize(value));
            }
            Err(crate::Error::Limit) => return Err(crate::component::protocol(crate::Error::Limit)),
            _ => {}
        }
    }
    Ok(raw)
}

fn entries(value: Value) -> Option<Map<String, Value>> {
    match value {
        Value::Array(values) => Some(
            values
                .into_iter()
                .enumerate()
                .map(|(i, value)| (i.to_string(), value))
                .collect(),
        ),
        Value::Object(values) => Some(values),
        _ => None,
    }
}

fn merge(target: Value, value: Value) -> Value {
    let Some(mut target) = entries(target) else {
        return value;
    };
    let Some(value) = entries(value.clone()) else {
        return value;
    };
    for (key, value) in value {
        let slot = target.entry(key).or_insert(Value::Null);
        *slot = merge(std::mem::take(slot), value);
    }
    shape(target)
}

fn shape(value: Map<String, Value>) -> Value {
    if value
        .keys()
        .enumerate()
        .all(|(index, key)| *key == index.to_string())
    {
        Value::Array(value.into_values().collect())
    } else {
        Value::Object(value)
    }
}

pub(crate) fn query(uri: &axum::http::Uri) -> Map<String, Value> {
    component_query(uri, false, &crate::Limits::default())
}

pub(crate) fn literal_query(uri: &axum::http::Uri, limits: &crate::Limits) -> BTreeMap<String, String> {
    let Some(raw) = uri.query().filter(|query| query.len() <= limits.max_string_bytes) else {
        return BTreeMap::new();
    };
    form_urlencoded::parse(raw.as_bytes())
        .take(1_000)
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

pub(crate) fn component_query(
    uri: &axum::http::Uri,
    normal_request: bool,
    limits: &crate::Limits,
) -> Map<String, Value> {
    let Some(raw) = uri.query().filter(|query| query.len() <= limits.max_string_bytes) else {
        return Map::new();
    };
    let mut params = Map::new();
    let mut exceeded = std::collections::BTreeSet::new();
    for (name, value) in form_urlencoded::parse(raw.as_bytes()).take(1_000) {
        let mut segments = name.split('[');
        let first = segments.next().unwrap_or_default();
        let first = first.trim_start_matches(' ').replace([' ', '.'], "_");
        if first.is_empty() {
            continue;
        }
        let nested = segments
            .take(11)
            .map(|part| part.split_once(']').map(|(key, _)| key))
            .collect::<Option<Vec<_>>>();
        let Some(nested) = nested.filter(|segments| segments.len() <= 10) else {
            continue;
        };
        let value = if normal_request {
            let value = value.trim();
            if value.is_empty() {
                Value::Null
            } else {
                Value::String(value.to_owned())
            }
        } else {
            Value::String(value.into_owned())
        };
        if !exceeded.contains(&first)
            && !insert(
                params.entry(first.clone()).or_insert(Value::Null),
                &nested,
                value,
                limits.max_container_entries,
            )
        {
            params.shift_remove(&first);
            exceeded.insert(first);
        }
    }
    params
        .into_iter()
        .map(|(key, value)| (key, finish(value)))
        .collect()
}

fn finish(value: Value) -> Value {
    if let Value::Object(fields) = value {
        return shape(
            fields
                .into_iter()
                .map(|(key, value)| (key, finish(value)))
                .collect(),
        );
    }
    value
}

fn insert(slot: &mut Value, remaining: &[&str], value: Value, max_entries: usize) -> bool {
    let Some((head, tail)) = remaining.split_first() else {
        *slot = value;
        return true;
    };
    if !slot.is_object() {
        *slot = Value::Object(Map::new());
    }
    let Value::Object(fields) = slot else {
        return false;
    };
    let key = if head.is_empty() {
        let largest = fields
            .keys()
            .filter_map(|key| {
                let number: i64 = key.parse().ok()?;
                (number.to_string() == *key).then_some(number)
            })
            .max();
        match largest {
            Some(number) => {
                let Some(next) = number.checked_add(1) else {
                    // Ignore only this append. The existing map is still valid.
                    return true;
                };
                next.to_string()
            }
            None => "0".into(),
        }
    } else {
        (*head).to_owned()
    };
    if fields.len() >= max_entries && !fields.contains_key(&key) {
        return false;
    }
    insert(fields.entry(key).or_insert(Value::Null), tail, value, max_entries)
}

/// An explicitly registered legacy query-string binding.
///
/// ```
/// let binding = oxwire::QueryBinding::form("filters.query");
/// assert_eq!(binding.path, "filters.query");
/// ```
#[non_exhaustive]
pub struct QueryBinding {
    /// Declared component or nested form path.
    pub path: &'static str,
    /// Mount effect and decoding options.
    pub options: Url,
}

impl QueryBinding {
    /// Bind a declared path with explicit query options.
    ///
    /// ```
    /// let mut binding = oxwire::QueryBinding::form("filters.query");
    /// binding.options.alias = Some("q");
    /// let binding = oxwire::QueryBinding::new("filters.query", binding.options);
    /// assert_eq!(binding.options.alias, Some("q"));
    /// ```
    pub fn new(path: &'static str, options: Url) -> Self {
        Self { path, options }
    }

    /// Bind a nested form field with the field name as its default alias.
    ///
    /// ```
    /// let binding = oxwire::QueryBinding::form("filters.query");
    /// assert_eq!(binding.path, "filters.query");
    /// ```
    pub fn form(path: &'static str) -> Self {
        Self {
            path,
            options: Url {
                alias: None,
                history: false,
                keep: false,
                except: Value::Null,
                nullable: None,
            },
        }
    }

    /// Laravel's legacy defaults use push history and the full path as alias.
    ///
    /// ```
    /// let binding = oxwire::QueryBinding::legacy("filters.query");
    /// assert!(binding.options.history);
    /// ```
    pub fn legacy(path: &'static str) -> Self {
        Self {
            path,
            options: Url {
                alias: Some(path),
                history: true,
                keep: false,
                except: Value::Null,
                nullable: None,
            },
        }
    }
}

/// Opt into runtime query contributions. Feature registrations merge in
/// order, then component registrations override options for the same path.
///
/// ```
/// use oxwire::{QueryBinding, QueryString, Wire};
/// #[derive(Wire, serde::Serialize, serde::Deserialize)]
/// struct Search { query: String }
/// impl QueryString for Search {
///     fn query_string(&self) -> Vec<QueryBinding> { vec![QueryBinding::legacy("query")] }
/// }
/// ```
pub trait QueryString: Wire {
    /// Trait-equivalent contributions in registration order.
    ///
    /// ```
    /// use oxwire::{QueryBinding, QueryString, Wire};
    /// #[derive(Wire, serde::Serialize, serde::Deserialize)]
    /// struct Search { query: String }
    /// impl QueryString for Search {
    ///     fn query_features(&self) -> Vec<QueryBinding> { vec![QueryBinding::legacy("query")] }
    /// }
    /// ```
    fn query_features(&self) -> Vec<QueryBinding> {
        Vec::new()
    }

    /// Final component overrides.
    ///
    /// ```
    /// use oxwire::{QueryBinding, QueryString, Wire};
    /// #[derive(Wire, serde::Serialize, serde::Deserialize)]
    /// struct Search { query: String }
    /// impl QueryString for Search {
    ///     fn query_string(&self) -> Vec<QueryBinding> { vec![QueryBinding::legacy("query")] }
    /// }
    /// ```
    fn query_string(&self) -> Vec<QueryBinding> {
        Vec::new()
    }
}

/// Generated bound for optional query-string registration.
#[doc(hidden)]
pub struct QueryTarget<'a, T>(pub &'a mut T);

impl<T: QueryString> QueryTarget<'_, T> {
    /// Apply runtime registrations after the declared property attributes.
    pub fn mount(self, cx: &mut Cx) -> Result<()> {
        let mut bindings = Vec::<QueryBinding>::new();
        let features = crate::runtime::user_callback(|| self.0.query_features())?;
        let query = crate::runtime::user_callback(|| self.0.query_string())?;
        for binding in features.into_iter().chain(query) {
            if let Some(slot) = bindings.iter_mut().find(|old| old.path == binding.path) {
                *slot = binding;
            } else {
                bindings.push(binding);
            }
        }
        for binding in bindings {
            binding.options.mount(cx, binding.path, self.0)?;
        }
        Ok(())
    }
}

/// Generated fallback for components without runtime query registration.
#[doc(hidden)]
pub trait NoQueryString {
    /// Leave undeclared query state alone.
    fn mount(self, cx: &mut Cx) -> Result<()>;
}

impl<T> NoQueryString for QueryTarget<'_, T> {
    fn mount(self, _: &mut Cx) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_mount_stops_nested_factories_in_path_lookup_and_assignment() {
        use oxwire_core::__private::{Edit, Field};
        use std::cell::Cell;

        thread_local! {
            static STOP_AT: Cell<usize> = const { Cell::new(0) };
            static OUTER: Cell<usize> = const { Cell::new(0) };
            static INNER: Cell<usize> = const { Cell::new(0) };
        }

        fn tagged(inner: fn() -> Shape) -> Shape {
            Shape::Tagged {
                key: "test",
                form: false,
                class: "Test",
                inner,
            }
        }

        fn outer() -> Shape {
            let count = OUTER.get() + 1;
            OUTER.set(count);
            if count == STOP_AT.get() {
                crate::runtime::poison_request();
            }
            tagged(inner)
        }

        fn inner() -> Shape {
            INNER.set(INNER.get() + 1);
            Shape::named::<Tagged>(
                &[Field {
                    name: "label",
                    shape: String::shape,
                    locked: false,
                    as_string: false,
                }],
                None,
            )
        }

        #[derive(serde::Serialize, serde::Deserialize)]
        struct Tagged {
            label: String,
        }

        impl Wire for Tagged {
            fn shape() -> Shape {
                tagged(outer)
            }

            fn read(&self, path: &[&str]) -> std::result::Result<Value, crate::PathError> {
                assert_eq!(path, ["label"]);
                Ok(Value::String(self.label.clone()))
            }

            fn edit(
                &self,
                path: &[&str],
                value: Option<Value>,
            ) -> std::result::Result<Edit<Self>, crate::PathError> {
                assert_eq!(path, ["label"]);
                let label = serde_json::from_value(value.unwrap()).unwrap();
                Ok(Box::new(move |state| state.label = label))
            }
        }

        #[derive(serde::Serialize, serde::Deserialize, crate::Wire)]
        struct State {
            value: Tagged,
        }

        // Decoded URL mount walks the metadata for admission, tagged field
        // lookup, default Wire::assign, then the derived Wire::edit.
        // Literal URL mount skips tagged field lookup, but still assigns.
        for (literal, passes) in [(false, 4), (true, 3)] {
            for stop in 0..=passes {
                STOP_AT.set(stop);
                OUTER.set(0);
                INNER.set(0);
                let request = axum::http::Request::builder()
                    .uri("/?label=next")
                    .body(axum::body::Body::empty())
                    .unwrap();
                let mut cx = Cx::new(laravel::http::Request::from_http(request), "/".into(), false);
                let mut state = State {
                    value: Tagged { label: "old".into() },
                };
                let result = crate::runtime::REQUEST_POISON.sync_scope(Default::default(), || {
                    QueryBinding::form("value.label").options.mount_with_mode(
                        &mut cx,
                        "value.label",
                        &mut state,
                        literal,
                    )
                });
                if stop == 0 {
                    result.unwrap();
                    assert_eq!(OUTER.get(), passes);
                    assert_eq!(INNER.get(), passes);
                    assert_eq!(state.value.label, "next");
                } else {
                    assert_eq!(
                        result.unwrap_err().status(),
                        413,
                        "literal={literal}, pass={stop}"
                    );
                    assert_eq!(OUTER.get(), stop);
                    assert_eq!(INNER.get(), stop - 1);
                    assert_eq!(state.value.label, "old");
                }
            }
        }
    }

    #[test]
    fn url_map_traversal_does_not_dispatch_past_the_gate() {
        fn next() -> Shape {
            panic!("nested map factory ran after exhaustion");
        }
        fn stop() -> Shape {
            crate::runtime::poison_request();
            Shape::Map(next)
        }

        for check in [true, false] {
            crate::runtime::REQUEST_POISON.sync_scope(Default::default(), || {
                Shape::with_factory_gate(
                    || crate::runtime::check_request_poison().is_ok(),
                    || {
                        let shape = Shape::Map(stop);
                        if check {
                            assert!(shape.check_path(&["row", "key"]).is_err());
                        } else {
                            assert!(path_shape(shape, &["row", "key"]).is_none());
                        }
                        assert_eq!(crate::runtime::check_request_poison().unwrap_err().status(), 413);
                    },
                );
            });
        }
    }

    #[test]
    fn empty_referer_query_does_not_clear_an_optional_f32() {
        #[derive(serde::Serialize, serde::Deserialize, crate::Wire)]
        struct State {
            value: Option<f32>,
        }
        let request = axum::http::Request::builder()
            .header(axum::http::header::REFERER, "http://app.test/?value")
            .body(axum::body::Body::empty())
            .unwrap();
        let request = laravel::http::Request::from_http(request);
        let mut cx = Cx::new(request, "http://app.test/".into(), true);
        let mut state = State { value: Some(2.0) };
        QueryBinding::legacy("value")
            .options
            .mount(&mut cx, "value", &mut state)
            .unwrap();
        assert_eq!(state.value, Some(2.0));
    }

    #[test]
    fn space_only_top_level_query_key_is_ignored() {
        let uri = "/?+=3&+a=1&a.b+c=2".parse().unwrap();
        let parsed = component_query(&uri, false, &crate::Limits::default());
        assert!(!parsed.contains_key(""));
        assert_eq!(parsed["a"], serde_json::json!("1"));
        assert_eq!(parsed["a_b_c"], serde_json::json!("2"));
    }

    #[test]
    fn component_query_ignores_duplicates_past_the_first_thousand_pairs() {
        let padding = "pad=x&".repeat(998);
        let uri: axum::http::Uri = format!("/?q=first&{padding}q=at-limit&q=after-limit&late=ignored")
            .parse()
            .unwrap();
        let limits = crate::Limits::default();
        for normal_request in [false, true] {
            let query = component_query(&uri, normal_request, &limits);
            assert_eq!(query["q"], serde_json::json!("at-limit"));
            assert!(!query.contains_key("late"));
        }
    }

    #[test]
    fn literal_query_uses_the_last_duplicate_within_the_first_thousand_pairs() {
        let padding = "pad=x&".repeat(998);
        let uri = format!("/?q=first&{padding}q=at-limit&q=after-limit&late=ignored")
            .parse()
            .unwrap();
        let limits = crate::Limits::default();
        let query = literal_query(&uri, &limits);
        assert_eq!(query["q"], "at-limit");
        assert!(!query.contains_key("late"));

        let limits = limits.with(|limits| {
            limits.max_string_bytes = uri.query().unwrap().len() - 1;
        });
        assert!(literal_query(&uri, &limits).is_empty());
    }

    #[test]
    fn overflowing_append_preserves_earlier_and_later_named_siblings() {
        let uri = "/?q%5Bfirst%5D=a&q%5B9223372036854775807%5D=max&q%5B%5D=ignored&q%5Blast%5D=b"
            .parse()
            .unwrap();
        assert_eq!(
            component_query(&uri, false, &crate::Limits::default())["q"],
            serde_json::json!({"first":"a","9223372036854775807":"max","last":"b"})
        );
    }

    #[test]
    fn brackets_and_json_obey_the_same_entry_limit() {
        let limits = crate::Limits::default().with(|limits| {
            limits.max_container_entries = 1;
        });
        let over = "/?q%5Ba%5D=first&q%5Bb%5D=second".parse().unwrap();
        assert!(!component_query(&over, false, &limits).contains_key("q"));
        let within = "/?q%5Ba%5D=first&q%5Ba%5D=last".parse().unwrap();
        assert_eq!(
            component_query(&within, false, &limits)["q"],
            serde_json::json!({"a":"last"})
        );
        let raw = Value::String(r#"{"a":"first","b":"second"}"#.into());
        assert_eq!(decode(raw, &limits).unwrap_err().status(), 413);
    }

    #[test]
    fn strict_url_json_preserves_malformed_text() {
        for input in [r#"{"a":1,"a":2}"#, r#"{"$serde_json::private::Number":"5"}"#] {
            let input = Value::String(input.into());
            assert_eq!(decode(input.clone(), &crate::Limits::default()).unwrap(), input);
        }
        assert_eq!(
            decode(Value::String(r#"{"a":1}"#.into()), &crate::Limits::default()).unwrap(),
            serde_json::json!({"a":1})
        );
        let limits = crate::Limits::default().with(|limits| {
            limits.max_container_entries = 1;
        });
        let oversized = Value::String(r#"{"a":1,"b":2}"#.into());
        assert_eq!(decode(oversized, &limits).unwrap_err().status(), 413);
    }
}
