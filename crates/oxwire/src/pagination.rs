use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};

#[cfg(any(
    feature = "database-sqlite",
    feature = "database-postgres",
    feature = "database-mysql"
))]
use laravel::{
    db::Builder,
    model::Model,
    pagination::{CursorPaginator, Paginator, SimplePaginator},
};
use oxwire_core::__private::{Edit, Shape};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};

use crate::{Cx, PathError, Result, Wire};

/// Theme used by the `oxwirePaginationView` Blade helper.
///
/// ```
/// let config = oxwire::OxwireConfig::default().with(|config| {
///     config.pagination_theme = oxwire::PaginationTheme::Bootstrap;
/// });
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PaginationTheme {
    /// Tailwind pagination controls.
    #[default]
    Tailwind,
    /// Bootstrap pagination controls.
    Bootstrap,
}

impl PaginationTheme {
    /// Resolve the bundled view name, using the simple view for cursor or simple pagination.
    ///
    /// ```
    /// assert_eq!(oxwire::PaginationTheme::Bootstrap.view(true), "oxwire-pagination::simple-bootstrap");
    /// ```
    pub const fn view(self, simple: bool) -> &'static str {
        match (self, simple) {
            (Self::Tailwind, false) => "oxwire-pagination::tailwind",
            (Self::Tailwind, true) => "oxwire-pagination::simple-tailwind",
            (Self::Bootstrap, false) => "oxwire-pagination::bootstrap",
            (Self::Bootstrap, true) => "oxwire-pagination::simple-bootstrap",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, oxwire_macros::Wire)]
#[serde(untagged)]
enum Position {
    Page(u64),
    Cursor(String),
}

/// State for any number of component paginators.
///
/// ```
/// use oxwire::Paginators;
/// let pages = Paginators::default();
/// pages.reset("page");
/// assert_eq!(pages.page("page"), 1);
/// ```
#[derive(Default, Debug)]
pub struct Paginators(Mutex<BTreeMap<String, Position>>);

impl Paginators {
    /// Select a numbered page, e.g. `pages.set_page(2, "orders")`.
    ///
    /// ```
    /// let pages = oxwire::Paginators::default();
    /// pages.set_page(3, "comments");
    /// assert_eq!(pages.page("comments"), 3);
    /// ```
    pub fn set_page(&self, page: u64, name: &str) {
        self.goto_page(page, name);
    }

    /// Set the cursor for a named paginator, e.g. `pages.set_cursor("", "orders")`.
    ///
    /// ```
    /// let pages = oxwire::Paginators::default();
    /// pages.set_cursor("previously-issued-cursor", "orders");
    /// ```
    pub fn set_cursor(&self, cursor: impl Into<String>, name: &str) {
        self.set(name, Position::Cursor(cursor.into()));
    }

    /// Reset a numbered paginator to page one, e.g. `pages.reset_page("orders")`.
    ///
    /// ```
    /// let pages = oxwire::Paginators::default();
    /// pages.set_page(3, "comments");
    /// pages.reset_page("comments");
    /// assert_eq!(pages.page("comments"), 1);
    /// ```
    pub fn reset_page(&self, name: &str) {
        self.reset(name);
    }

    /// Read the current positive page, defaulting to page 1.
    ///
    /// ```
    /// let pages = oxwire::Paginators::default();
    /// assert_eq!(pages.page("comments"), 1);
    /// ```
    pub fn page(&self, name: &str) -> u64 {
        match self.0.lock().unwrap_or_else(PoisonError::into_inner).get(name) {
            Some(Position::Page(page)) => (*page).max(1),
            _ => 1,
        }
    }

    /// Reset a paginator to its first page.
    ///
    /// ```
    /// let pages = oxwire::Paginators::default();
    /// pages.set_page(3, "comments");
    /// pages.reset("comments");
    /// assert_eq!(pages.page("comments"), 1);
    /// ```
    pub fn reset(&self, name: &str) {
        self.set(name, Position::Page(1));
    }

    fn set(&self, name: &str, position: Position) {
        if valid_name(name) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(name.into(), position);
        }
    }

    /// Initialize a numbered paginator from the page query and return its current page.
    ///
    /// ```
    /// # fn example(cx: &mut oxwire::Cx, pages: &oxwire::Paginators) -> oxwire::Result<()> {
    /// let number = pages.resolve_page(cx, "orders")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn resolve_page(&self, cx: &mut Cx, name: &str) -> Result<u64> {
        if let Position::Cursor(text) = self.position(cx, name, false)? {
            self.goto_page(text.parse::<u64>().unwrap_or(1), name);
        }
        Ok(self.page(name))
    }

    /// Initialize a cursor paginator from the page query and return its current cursor.
    ///
    /// ```
    /// # fn example(cx: &mut oxwire::Cx, pages: &oxwire::Paginators) -> oxwire::Result<()> {
    /// let cursor = pages.resolve_cursor(cx, "orders")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn resolve_cursor(&self, cx: &mut Cx, name: &str) -> Result<String> {
        Ok(match self.position(cx, name, true)? {
            Position::Cursor(cursor) => cursor,
            Position::Page(_) => String::new(),
        })
    }

    // Livewire v4.4.11, SupportPagination::ensurePaginatorIsInitialized (MIT).
    fn position(&self, cx: &mut Cx, name: &str, cursor: bool) -> Result<Position> {
        if !valid_name(name) {
            return Err(laravel::abort_with(500, "Invalid Oxwire paginator name"));
        }
        let mut pages = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(position) = pages.get(name) {
            return Ok(position.clone());
        }
        let raw = cx.mount_query().get(name).and_then(Value::as_str);
        let position = if cursor {
            Position::Cursor(raw.unwrap_or_default().into())
        } else {
            Position::Page(
                raw.and_then(|number| number.parse::<u64>().ok())
                    .unwrap_or(1)
                    .max(1),
            )
        };
        pages.insert(name.into(), position.clone());
        if !cx.without_url_pagination {
            cx.url(
                &format!("paginators.{name}"),
                json!({
                    "as": name,
                    "use": "push",
                    "alwaysShow": false,
                    "except": null,
                }),
            );
        }
        Ok(position)
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl Serialize for Paginators {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let pages = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if pages.is_empty() {
            [0_u8; 0].serialize(serializer)
        } else {
            pages.serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for Paginators {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if value.as_array().is_some_and(Vec::is_empty) {
            return Ok(Self::default());
        }
        serde_json::from_value(value)
            .map(|pages| Self(Mutex::new(pages)))
            .map_err(serde::de::Error::custom)
    }
}

impl Wire for Paginators {
    const __STATIC_SHAPE: oxwire_core::__private::StaticShape =
        <BTreeMap<String, Position> as Wire>::__STATIC_SHAPE;

    fn shape() -> Shape {
        Shape::invoke(<BTreeMap<String, Position> as Wire>::shape)
    }

    fn read(&self, path: &[&str]) -> std::result::Result<Value, PathError> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).read(path)
    }

    fn edit(&self, path: &[&str], value: Option<Value>) -> std::result::Result<Edit<Self>, PathError> {
        if path.first().is_some_and(|name| !valid_name(name)) {
            return Err(PathError::Unknown);
        }
        let apply = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .edit(path, value)?;
        Ok(Box::new(move |state| {
            apply(state.0.get_mut().unwrap_or_else(PoisonError::into_inner));
        }))
    }
}

#[cfg(any(
    feature = "database-sqlite",
    feature = "database-postgres",
    feature = "database-mysql"
))]
impl Cx {
    /// Fetch a length-aware paginator using the default `page` query parameter.
    ///
    /// ```
    /// # use laravel::{db::Builder, model::Model};
    /// # async fn example<T: Model>(cx: &mut oxwire::Cx, pages: &oxwire::Paginators, query: Builder<T>)
    /// #     -> oxwire::Result<()> {
    /// let results = cx.paginate(pages, query, 20).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn paginate<T: Model>(
        &mut self,
        state: &Paginators,
        query: Builder<T>,
        per_page: u64,
    ) -> Result<Paginator<T>> {
        self.paginate_named(state, query, per_page, "page").await
    }

    /// Fetch a length-aware paginator using a caller-named query parameter.
    ///
    /// ```
    /// # use laravel::{db::Builder, model::Model};
    /// # async fn example<T: Model>(cx: &mut oxwire::Cx, pages: &oxwire::Paginators, query: Builder<T>)
    /// #     -> oxwire::Result<()> {
    /// let results = cx.paginate_named(pages, query, 20, "orders").await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn paginate_named<T: Model>(
        &mut self,
        state: &Paginators,
        query: Builder<T>,
        per_page: u64,
        name: &str,
    ) -> Result<Paginator<T>> {
        Ok(query
            .paginate(per_page)
            .page_name(name)
            .page(state.resolve_page(self, name)?)
            .await?
            .with_path(self.page_url()))
    }

    /// Fetch a count-free paginator using a caller-named query parameter.
    ///
    /// ```
    /// # use laravel::{db::Builder, model::Model};
    /// # async fn example<T: Model>(cx: &mut oxwire::Cx, pages: &oxwire::Paginators, query: Builder<T>)
    /// #     -> oxwire::Result<()> {
    /// let results = cx.simple_paginate(pages, query, 20, "orders").await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn simple_paginate<T: Model>(
        &mut self,
        state: &Paginators,
        query: Builder<T>,
        per_page: u64,
        name: &str,
    ) -> Result<SimplePaginator<T>> {
        Ok(query
            .simple_paginate(per_page)
            .page_name(name)
            .page(state.resolve_page(self, name)?)
            .await?
            .with_path(self.page_url()))
    }

    /// Fetch a cursor paginator using a caller-named query parameter.
    /// The query must supply a stable ordering, for example by primary key.
    /// Qualified ordering keys (e.g. `posts.id`) are kept in the cursor.
    ///
    /// ```
    /// # use laravel::{db::Builder, model::Model};
    /// # async fn example<T: Model>(cx: &mut oxwire::Cx, pages: &oxwire::Paginators, query: Builder<T>)
    /// #     -> oxwire::Result<()> {
    /// let results = cx.cursor_paginate(pages, query, 20, "orders").await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn cursor_paginate<T: Model>(
        &mut self,
        state: &Paginators,
        query: Builder<T>,
        per_page: u64,
        name: &str,
    ) -> Result<CursorPaginator<T>> {
        Ok(query
            .cursor_paginate(per_page)
            .cursor_name(name)
            .cursor(state.resolve_cursor(self, name)?)
            .await?
            .with_path(self.page_url()))
    }
}

impl Paginators {
    /// Select a numbered page, clamping values below one.
    ///
    /// ```
    /// let pages = oxwire::Paginators::default();
    /// pages.goto_page(3, "comments");
    /// assert_eq!(pages.page("comments"), 3);
    /// ```
    pub fn goto_page(&self, page: u64, name: &str) {
        self.set(name, Position::Page(page.max(1)));
    }

    /// Advance a numbered paginator one page.
    ///
    /// ```
    /// let pages = oxwire::Paginators::default();
    /// pages.next_page("comments");
    /// assert_eq!(pages.page("comments"), 2);
    /// ```
    pub fn next_page(&self, name: &str) {
        self.goto_page(self.page(name).saturating_add(1), name);
    }

    /// Go back one numbered page without going below one.
    ///
    /// ```
    /// let pages = oxwire::Paginators::default();
    /// pages.set_page(2, "comments");
    /// pages.previous_page("comments");
    /// assert_eq!(pages.page("comments"), 1);
    /// ```
    pub fn previous_page(&self, name: &str) {
        self.goto_page(self.page(name).saturating_sub(1), name);
    }
}

/// Read the paginator field generated by the component macro.
pub struct PaginationTarget<'a, T>(
    /// A declared component field that may be a paginator.
    pub &'a T,
);

impl<'a> PaginationTarget<'a, Paginators> {
    /// Borrow the component's paginator state.
    pub fn values(&self) -> Option<&'a Paginators> {
        Some(self.0)
    }
}

/// Fallback for non-paging fields.
pub trait NoPagination<'a> {
    /// No paginator state on this field.
    fn values(&self) -> Option<&'a Paginators> {
        None
    }
}

impl<'a, T> NoPagination<'a> for PaginationTarget<'a, T> {}

pub(crate) async fn call(
    instance: &mut dyn crate::component::Instance,
    cx: &mut Cx,
    call: &crate::Call,
) -> Result<Option<Value>> {
    use crate::{Lifecycle, Path, component::protocol};
    let Some(state) = instance.paginators() else {
        return Ok(None);
    };
    let value_first = match call.method.as_str() {
        "nextPage" | "previousPage" | "resetPage" => false,
        "gotoPage" | "setPage" => true,
        _ => return Ok(None),
    };
    let (page, name) = match &call.params {
        crate::CallParams::Positional(args) => (args.first(), args.as_slice().get(usize::from(value_first))),
        crate::CallParams::Named(args) => (
            args.get("page"),
            args.get("pageName").or_else(|| args.get("page_name")),
        ),
    };
    let name = name
        .map(Value::as_str)
        .unwrap_or(Some("page"))
        .filter(|name| valid_name(name))
        .ok_or_else(|| laravel::abort(404))?;
    let value = match call.method.as_str() {
        "nextPage" => json!(state.page(name).saturating_add(1)),
        "previousPage" => json!(state.page(name).saturating_sub(1).max(1)),
        "resetPage" => json!(1),
        _ => match page.ok_or_else(|| laravel::abort(404))? {
            Value::String(value) => value
                .parse::<i64>()
                .map_or_else(|_| json!(value), |n| json!(n.max(1))),
            Value::Number(value) => json!(value.as_i64().unwrap_or(1).max(1)),
            _ => return Err(laravel::abort(404)),
        },
    };
    let key = format!("paginators.{name}");
    let path = Path::parse(&key).map_err(|error| protocol(error.into()))?;
    // Livewire v4.4.11, HandlesPagination::setPage (MIT). Both
    // paginator-wide and per-name hooks observe the old and then new value.
    instance.hook(Lifecycle::Updating(&path, &value), cx).await?;
    if let Some(state) = instance.paginators() {
        let position = serde_json::from_value(value.clone()).map_err(|_| laravel::abort(404))?;
        state.set(name, position);
    }
    crate::component::finish_write(instance, &path, value, cx).await?;
    Ok(Some(Value::Null))
}

pub(crate) fn link_options(
    name: Option<&str>,
    cursor: bool,
    scroll: Option<&str>,
    scroll_enabled: bool,
) -> Result<Value> {
    let name = name
        .filter(|name| !name.is_empty())
        .unwrap_or(if cursor { "cursor" } else { "page" });
    if !valid_name(name) {
        return Err(laravel::abort_with(500, "Invalid Oxwire paginator name"));
    }
    let scroll = if scroll_enabled {
        let selector = scroll
            .unwrap_or("body")
            .replace('\\', "\\\\")
            .replace('\'', "\\'")
            .replace('\r', "\\r")
            .replace('\n', "\\n");
        format!("   ($el.closest('{selector}') || document.querySelector('{selector}')).scrollIntoView()")
    } else {
        String::new()
    };
    Ok(json!({
        "name": name,
        "suffix": if name == "page" { String::new() } else { format!(".{name}") },
        "scroll": scroll,
    }))
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use laravel::http::Request;

    use super::*;

    #[test]
    fn disabled_url_tracking_keeps_page_state_and_emits_no_binding() {
        let request = axum::http::Request::builder()
            .uri("https://example.test/items?other=4")
            .body(Body::empty())
            .unwrap_or_else(|error| panic!("invalid test request: {error}"));
        let mut cx = Cx::new(
            Request::from_http(request),
            "https://example.test/items".into(),
            false,
        );
        cx.without_url_pagination = true;
        let pages = Paginators::default();
        assert!(matches!(pages.resolve_page(&mut cx, "other"), Ok(4)));
        assert_eq!(pages.page("other"), 4);
        pages.previous_page("other");
        assert_eq!(pages.page("other"), 3);
        assert!(cx.effects.extra.get("url").is_none());
    }
}
