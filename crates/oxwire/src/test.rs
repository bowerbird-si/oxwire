//! In-process component tests through the real Oxwire web router.
//!
//! Enable the `testing` feature only in dev-dependencies. Do not enable it in
//! production builds. The test route only handles requests carrying a private
//! in-process extension.

mod assertions;
mod http_assertions;

pub use crate::runtime::run_test as run;
pub use assertions::{ErrorExpectation, PageAssertions};

use std::{
    any::Any,
    collections::BTreeMap,
    future::Future,
    marker::PhantomData,
    pin::Pin,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::{
    Router,
    body::Body,
    extract::FromRequestParts as _,
    http::{Extensions, HeaderMap, HeaderValue, Method, Request, StatusCode, Uri, header},
};
use cookie::Cookie;
use futures_util::StreamExt as _;
use laravel::{
    Application,
    auth::{Auth, Authenticatable},
    cookie::Cookie as WebCookie,
    http::{NoContent, Request as LaravelRequest, Response as LaravelResponse},
};
use laravel_http::{
    errors::{Handled, RecordReports},
    session::Session,
    view::RenderedView,
};
use serde::Serialize;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use crate::{Component, Cx, Memo, OxwireConfig, OxwireServiceProvider, Path, Result, component::Props};

#[derive(Clone)]
pub(crate) struct Eager;

pub(crate) const PAGE: &str = "/_oxwire/testing";
pub(crate) fn parameterized_page(update: &str) -> String {
    use std::fmt::Write as _;
    let mut page = PAGE.to_owned();
    for name in update.split('/').filter_map(crate::config::route_parameter) {
        let _ = write!(page, "/{{{name}}}");
    }
    page
}

const SNAPSHOT: &str = "wire:snapshot";
const EFFECTS: &str = "wire:effects";

#[derive(Clone)]
pub(crate) struct Mount {
    name: &'static str,
    props: Props,
}

type Login = Arc<dyn Fn(LaravelRequest) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;

#[derive(Clone)]
struct Setup {
    login: Option<Login>,
    cookies: BTreeMap<String, String>,
}

pub(crate) async fn mount_page(request: LaravelRequest) -> Result<LaravelResponse> {
    if let Some(setup) = request.extension::<Setup>().cloned() {
        if let Some(login) = setup.login {
            login(request).await?;
        }
        let mut response = LaravelResponse::new(NoContent);
        for (name, value) in setup.cookies {
            response = response.with_cookie(WebCookie::new(name, value).path("/"));
        }
        return Ok(response);
    }

    let mount = request.extension::<Mount>().ok_or_else(|| laravel::abort(404))?;
    Ok(crate::page::test_document(mount.name, mount.props.clone()))
}

#[derive(Default)]
struct Observed {
    instance: Option<Box<dyn Any + Send>>,
    view_data: Option<Value>,
    view_name: Option<String>,
    csrf: Option<String>,
    update_path: Option<String>,
    rules: crate::ValidationErrors,
}

#[derive(Clone)]
pub(crate) struct Probe {
    name: &'static str,
    id: Option<String>,
    observed: Arc<Mutex<Observed>>,
    previous_rules: Arc<crate::ValidationErrors>,
}

impl Probe {
    fn matches(&self, memo: &Memo) -> bool {
        memo.name == self.name && self.id.as_ref().is_none_or(|id| id == &memo.id)
    }

    pub(crate) fn update_path(&self, path: Option<String>) {
        self.observed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .update_path = path;
    }

    pub(crate) fn restore_rules(&self, memo: &Memo, cx: &mut Cx) {
        if self.matches(memo) {
            cx.failed_rules.clone_from(&self.previous_rules);
        }
    }

    pub(crate) fn view(&self, memo: &Memo, name: &str, data: &Value) {
        if self.matches(memo) {
            let mut observed = self.observed.lock().unwrap_or_else(PoisonError::into_inner);
            observed.view_data = Some(data.clone());
            observed.view_name = Some(name.to_owned());
        }
    }

    pub(crate) fn finish(&self, memo: &Memo, instance: Box<dyn crate::component::Instance>, cx: &Cx) {
        if self.matches(memo) {
            let mut observed = self.observed.lock().unwrap_or_else(PoisonError::into_inner);
            observed.csrf = cx.session().map(|session| session.token());
            observed.rules = cx.failed_rules.clone();
            observed.instance = Some(instance.into_any());
        }
    }
}

/// Configure an in-process test for the registered component `T`.
///
/// Stock Tokio and Laravel test runtimes fail on the first render. Use
/// a plain `#[test]` with [`run`] to exercise the supported request runtime.
///
/// ```no_run
/// # use oxwire::prelude::*;
/// # #[oxwire::component(template = "<div>{{ count }}</div>")]
/// # #[derive(Default, Serialize, Deserialize)]
/// # struct Counter { count: u32 }
/// # fn make_test_app() -> laravel::Application { unimplemented!() }
/// # // In a test file, add #[test] here.
/// fn changes_count() {
///     oxwire::test::run(async {
///         let app = make_test_app();
///         oxwire::test::<Counter>(&app).mount(()).await
///             .set("count", 2).await.assert_set("count", 2);
///     });
/// }
/// ```
pub fn test<T: Component>(app: &Application) -> TestBuilder<T> {
    TestBuilder {
        app: app.clone(),
        query: Props::new(),
        route_params: BTreeMap::new(),
        headers: HeaderMap::new(),
        cookies: BTreeMap::new(),
        login: None,
        eager: false,
        component: PhantomData,
    }
}

/// Options for mounting a component in a fresh test browser.
/// See [`test()`] for a complete example.
///
/// ```
/// # fn example<T: oxwire::Component>(app: &laravel::Application) {
/// let test = oxwire::test::<T>(app).with_query_params(serde_json::json!({"page": 2}));
/// # }
/// ```
#[must_use]
pub struct TestBuilder<T> {
    app: Application,
    query: Props,
    route_params: BTreeMap<String, String>,
    headers: HeaderMap,
    cookies: BTreeMap<String, String>,
    login: Option<Login>,
    eager: bool,
    component: PhantomData<T>,
}

impl<T: Component> TestBuilder<T> {
    /// Log in through the configured Laravel session guard before mounting.
    ///
    /// The guard's user provider must be able to reload the supplied user on
    /// subsequent requests. For example, `oxwire::test::<Profile>(&app).acting_as(&user)`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component, U: laravel::auth::Authenticatable>(
    /// #     test: oxwire::test::TestBuilder<T>, user: &U,
    /// # ) {
    /// let mut mounted = test.acting_as(user).mount(serde_json::json!({})).await;
    /// mounted.assert_successful();
    /// # }
    /// ```
    pub fn acting_as<U: Authenticatable>(mut self, user: &U) -> Self {
        let user = user.clone();
        self.login = Some(Arc::new(move |request| {
            let user = user.clone();
            Box::pin(async move {
                let (mut parts, _) = request.into_http().into_parts();
                Auth::<U>::from_request_parts(&mut parts, &())
                    .await?
                    .login(&user)
                    .await?;
                Ok(())
            })
        }));
        self
    }

    /// Set the initial query string, e.g. `.with_query_params(json!({"q": "draft"}))`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(test: oxwire::test::TestBuilder<T>) {
    /// test.with_query_params(serde_json::json!({"q": "draft"}));
    /// # }
    /// ```
    pub fn with_query_params(mut self, query: impl Serialize) -> Self {
        self.query.extend(object(encode(query)));
        self
    }

    /// Alias for [`Self::with_query_params`], e.g. `.with_url_params(json!({"page": 2}))`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(test: oxwire::test::TestBuilder<T>) {
    /// test.with_url_params(serde_json::json!({"page": 2}));
    /// # }
    /// ```
    pub fn with_url_params(self, query: impl Serialize) -> Self {
        self.with_query_params(query)
    }

    /// Supply named parameters on the synthetic page route so the app's
    /// update URL resolver can read them with `request.route(name)`.
    /// For example, `.with_route_params([("tenant", "orchard")])`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(test: oxwire::test::TestBuilder<T>) {
    /// test.with_route_params([("tenant", "orchard")]);
    /// # }
    /// ```
    pub fn with_route_params(
        mut self,
        params: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        self.route_params
            .extend(params.into_iter().map(|(key, value)| (key.into(), value.into())));
        self
    }

    /// Seed plaintext cookies, e.g. `.with_cookies([("theme", "dark")])`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(test: oxwire::test::TestBuilder<T>) {
    /// test.with_cookies([("theme", "dark"), ("region", "eu")]);
    /// # }
    /// ```
    pub fn with_cookies(
        mut self,
        cookies: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        self.cookies
            .extend(cookies.into_iter().map(|(key, value)| (key.into(), value.into())));
        self
    }

    /// Send headers on every request, e.g. `.with_headers([("x-tenant", "demo")])`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(test: oxwire::test::TestBuilder<T>) {
    /// test.with_headers([("accept-language", "nl")]);
    /// # }
    /// ```
    pub fn with_headers(
        mut self,
        headers: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<str>)>,
    ) -> Self {
        for (name, value) in headers {
            self.headers.insert(
                name.as_ref()
                    .parse::<header::HeaderName>()
                    .unwrap_or_else(|error| panic!("invalid test header: {error}")),
                value
                    .as_ref()
                    .parse::<HeaderValue>()
                    .unwrap_or_else(|error| panic!("invalid test header value: {error}")),
            );
        }
        self
    }

    /// Seed one cookie, e.g. `.with_cookie("theme", "dark")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(test: oxwire::test::TestBuilder<T>) {
    /// test.with_cookie("theme", "dark");
    /// # }
    /// ```
    pub fn with_cookie(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.cookies.insert(name.into(), value.into());
        self
    }

    /// Mount the test component and its children eagerly.
    /// For example, `.without_lazy_loading().mount(()).await`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(test: oxwire::test::TestBuilder<T>) {
    /// test.without_lazy_loading();
    /// # }
    /// ```
    pub fn without_lazy_loading(mut self) -> Self {
        self.eager = true;
        self
    }

    /// Boot the prepared router and mount through web middleware.
    /// Pass `()` for no props or an object such as `json!({"start": 5})`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(test: oxwire::test::TestBuilder<T>) {
    /// let mut mounted = test.mount(serde_json::json!({"title": "Draft"})).await;
    /// mounted.assert_successful();
    /// # }
    /// ```
    pub async fn mount(self, props: impl Serialize) -> Testable<T> {
        let config = self.app.config().section::<OxwireConfig>().clone();
        let uri: Uri = self
            .app
            .config()
            .app
            .url
            .parse()
            .unwrap_or_else(|error| panic!("invalid test app URL: {error}"));
        let scheme = uri.scheme_str().unwrap_or("http");
        let host = uri
            .authority()
            .map_or("localhost", axum::http::uri::Authority::as_str);
        let origin = format!("{scheme}://{host}");
        let query = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(self.query.iter().map(|(key, value)| {
                (
                    key,
                    value.as_str().map_or_else(|| value.to_string(), str::to_owned),
                )
            }))
            .finish();
        let path = if self.route_params.is_empty() {
            PAGE.to_owned()
        } else {
            crate::config::resolve_endpoint(&parameterized_page(&config.update_path()), |name| {
                self.route_params.get(name).cloned()
            })
            .unwrap_or_else(|| panic!("missing or invalid Oxwire test page route parameter"))
        };
        let page = if query.is_empty() {
            format!("{origin}{path}")
        } else {
            format!("{origin}{path}?{query}")
        };
        let router = OxwireServiceProvider::router(self.app.clone())
            .await
            .unwrap_or_else(|error| panic!("could not prepare Oxwire test router: {error}"));
        let mut mounted = Testable {
            browser: Browser {
                router,
                headers: self.headers,
                jar: BTreeMap::new(),
                output_limit: config.max_output_bytes,
                app: self.app.clone(),
            },
            app: self.app,
            update: None,
            origin,
            page,
            csrf: String::new(),
            state: Value::Null,
            raw_snapshot: String::new(),
            effects: Value::Null,
            html: String::new(),
            view_data: Value::Null,
            instance: None,
            rules: Default::default(),
            rendered: None,
            response: None,
        };
        if self.login.is_some() || !self.cookies.is_empty() {
            // Let the real web middleware issue the session and encrypt any
            // seed cookies before the browser makes its first mount request.
            let mut extensions = Extensions::new();
            extensions.insert(Setup {
                login: self.login,
                cookies: self.cookies,
            });
            let (response, _) = mounted
                .request(Method::GET, &mounted.page.clone(), None, extensions, false)
                .await;
            if response.status != StatusCode::NO_CONTENT {
                mounted.response = Some(response);
                return mounted;
            }
        }
        let mut extensions = Extensions::new();
        if self.eager {
            extensions.insert(Eager);
        }
        extensions.insert(Mount {
            name: T::NAME,
            props: object(encode(props)),
        });
        let (mut response, observed) = mounted
            .request(Method::GET, &mounted.page.clone(), None, extensions, false)
            .await;
        response.record_view(&observed);
        if response.status == StatusCode::OK && !response.body_failed {
            if let Some(path) = &observed.update_path {
                mounted.update = Some(format!("{}{path}", mounted.origin));
            }
            mounted.rendered = Some(observed.view_data.is_some());
            let (snapshot, effects) = mount_attributes::<T>(response.body());
            mounted.raw_snapshot = snapshot;
            mounted.effects = effects;
            mounted.html = response.body().to_owned();
            mounted.observe(observed);
        }
        mounted.response = Some(response);
        mounted
    }
}

struct Browser {
    router: Router,
    headers: HeaderMap,
    jar: BTreeMap<(String, String, String), Cookie<'static>>,
    output_limit: usize,
    app: Application,
}

impl Browser {
    async fn send(&mut self, mut request: Request<Body>) -> Response {
        let records = RecordReports::default();
        request.extensions_mut().insert(records.clone());
        let (parts, body) = self.send_http(request).await.into_parts();
        let time = self.app.scope(async || laravel_http::clock::system_now()).await;
        let received_at = cookie::time::OffsetDateTime::from(time);
        let session = parts
            .extensions
            .get::<Session>()
            .map(|session| Value::Object(session.all()));
        // The JSON envelope can be larger than its component HTML due to
        // escaping, snapshots and effects.
        let limit = self.output_limit.saturating_mul(8).max(1024 * 1024);
        let mut data = Vec::new();
        let mut body_failed = false;
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let Ok(chunk) = chunk else {
                body_failed = true;
                break;
            };
            assert!(
                data.len().saturating_add(chunk.len()) <= limit,
                "Oxwire test response exceeded its body limit"
            );
            data.extend_from_slice(&chunk);
        }
        let reports = std::mem::take(&mut *records.0.lock().unwrap_or_else(PoisonError::into_inner));
        Response {
            status: parts.status,
            headers: parts.headers,
            body: data,
            lossy_body: OnceLock::new(),
            body_failed,
            asserted_body_failure: AtomicBool::new(false),
            session,
            handled: parts.extensions.get::<Handled>().cloned(),
            reports,
            view: parts.extensions.get::<RenderedView>().cloned(),
            component_view: None,
            app: self.app.clone(),
            received_at,
        }
    }

    async fn send_http(&mut self, mut request: Request<Body>) -> axum::http::Response<Body> {
        let uri = request.uri().clone();
        let host = uri.host().unwrap_or_default();
        let path = uri.path();
        let mut cookies = self
            .jar
            .values()
            .filter(|cookie| {
                (!cookie.secure().unwrap_or(false) || uri.scheme_str() == Some("https"))
                    && cookie
                        .expires_datetime()
                        .is_none_or(|time| time > cookie::time::OffsetDateTime::now_utc())
                    && cookie.domain().is_none_or(|domain| {
                        host == domain
                            || host
                                .strip_suffix(domain)
                                .is_some_and(|prefix| prefix.ends_with('.'))
                    })
                    && cookie.path().is_none_or(|prefix| {
                        path == prefix
                            || path
                                .strip_prefix(prefix)
                                .is_some_and(|tail| prefix.ends_with('/') || tail.starts_with('/'))
                    })
            })
            .collect::<Vec<_>>();
        cookies.sort_by_key(|cookie| std::cmp::Reverse(cookie.path().map_or(0, str::len)));
        let mut fields = cookies
            .iter()
            .map(|cookie| cookie.encoded().stripped().to_string())
            .collect::<Vec<_>>();
        if !fields.is_empty() {
            if let Some(own) = request
                .headers()
                .get(header::COOKIE)
                .and_then(|value| value.to_str().ok())
            {
                fields.insert(0, own.to_owned());
            }
            request.headers_mut().insert(
                header::COOKIE,
                HeaderValue::from_str(&fields.join("; "))
                    .unwrap_or_else(|error| panic!("invalid test cookie: {error}")),
            );
        }
        let Ok(response) = self.router.clone().oneshot(request).await;
        let (parts, body) = response.into_parts();
        for header in parts.headers.get_all(header::SET_COOKIE) {
            let Some(mut cookie) = header
                .to_str()
                .ok()
                .and_then(|value| Cookie::parse_encoded(value.to_owned()).ok())
            else {
                continue;
            };
            let domain = cookie.domain().unwrap_or(host).to_owned();
            if host != domain
                && !host
                    .strip_suffix(&domain)
                    .is_some_and(|prefix| prefix.ends_with('.'))
            {
                continue;
            }
            let default_path = path
                .rsplit_once('/')
                .map_or("/", |(prefix, _)| if prefix.is_empty() { "/" } else { prefix });
            let path = cookie
                .path()
                .filter(|path| path.starts_with('/'))
                .unwrap_or(default_path)
                .to_owned();
            let key = (domain, path.clone(), cookie.name().to_owned());
            cookie.set_path(path);
            if let Some(age) = cookie.max_age() {
                cookie.set_expires(cookie::time::OffsetDateTime::now_utc().saturating_add(age));
            }
            if cookie
                .expires_datetime()
                .is_some_and(|time| time <= cookie::time::OffsetDateTime::now_utc())
            {
                self.jar.remove(&key);
            } else {
                self.jar.insert(key, cookie);
            }
        }
        axum::http::Response::from_parts(parts, body)
    }
}

/// The last response from the prepared router.
/// For example, `component.response().headers().get("content-type")`.
///
/// ```
/// # fn example<T: oxwire::Component>(component: &oxwire::test::Testable<T>) {
/// let response = component.response();
/// assert_eq!(response.status().as_u16(), 200);
/// # }
/// ```
#[derive(Debug)]
pub struct Response {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
    lossy_body: OnceLock<String>,
    body_failed: bool,
    asserted_body_failure: AtomicBool,
    session: Option<Value>,
    handled: Option<Handled>,
    reports: Vec<Arc<laravel::Error>>,
    view: Option<RenderedView>,
    component_view: Option<(String, Value)>,
    app: Application,
    received_at: cookie::time::OffsetDateTime,
}

impl Drop for Response {
    fn drop(&mut self) {
        assert!(
            !self.body_failed
                || self.asserted_body_failure.load(Ordering::Relaxed)
                || std::thread::panicking(),
            "Oxwire test response body failed; use assert_body_failed if the truncation was expected"
        );
    }
}

impl Response {
    /// HTTP status, e.g. `component.response().status().as_u16()`.
    ///
    /// ```
    /// # fn example(response: &oxwire::test::Response) {
    /// assert_eq!(response.status().as_u16(), 200);
    /// # }
    /// ```
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// HTTP headers, e.g. `component.response().headers().get("location")`.
    ///
    /// ```
    /// # fn example(response: &oxwire::test::Response) {
    /// assert!(response.headers().contains_key("content-type"));
    /// # }
    /// ```
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// Response body, e.g. `component.response().body().contains("components")`.
    /// Invalid UTF-8 is replaced for display. JSON assertions use the original bytes.
    ///
    /// ```
    /// # fn example(response: &oxwire::test::Response) {
    /// assert!(response.body().contains("Order confirmed"));
    /// # }
    /// ```
    pub fn body(&self) -> &str {
        std::str::from_utf8(&self.body).unwrap_or_else(|_| {
            self.lossy_body
                .get_or_init(|| String::from_utf8_lossy(&self.body).into_owned())
        })
    }
}

/// A file to submit from Oxwire's in-process test browser.
///
/// ```
/// let photo = oxwire::test::Upload::new("test.png", vec![1, 2, 3]).content_type("image/png");
/// ```
pub struct Upload {
    name: String,
    contents: Vec<u8>,
    content_type: String,
}

impl Upload {
    /// Construct a file with a name and exact bytes.
    ///
    /// ```
    /// let file = oxwire::test::Upload::new("note.txt", b"Ready".to_vec());
    /// ```
    pub fn new(name: impl Into<String>, contents: impl Into<Vec<u8>>) -> Self {
        Self {
            name: name.into(),
            contents: contents.into(),
            content_type: "application/octet-stream".into(),
        }
    }

    /// Set the browser-declared MIME type. This does not bypass content detection.
    ///
    /// ```
    /// let file = oxwire::test::Upload::new("note.txt", b"Ready".to_vec()).content_type("text/plain");
    /// ```
    pub fn content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = content_type.into();
        self
    }
}

fn multipart_request(url: &str, csrf: &str, files: &[Upload]) -> Result<Request<Body>> {
    let boundary = laravel::str::random(48);
    let mut body = Vec::new();
    for file in files {
        if file
            .name
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\u{005c}'))
            || file.content_type.parse::<mime::Mime>().is_err()
        {
            return Err(laravel::abort(400));
        }
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files[]\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
            file.name, file.content_type,
        );
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(&file.contents);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Request::post(url)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header(header::ACCEPT, "application/json")
        .header("x-csrf-token", csrf)
        .body(Body::from(body))
        .map_err(|error| laravel::Error::new(400, error))
}

/// A mounted component and the simulated browser driving it.
/// See [`test()`] for a complete example.
///
/// ```
/// # async fn example<T: oxwire::Component>(app: &laravel::Application) {
/// let mut mounted = oxwire::test::<T>(app).mount(serde_json::json!({})).await;
/// mounted.assert_successful();
/// # }
/// ```
pub struct Testable<T> {
    app: Application,
    browser: Browser,
    origin: String,
    page: String,
    update: Option<String>,
    csrf: String,
    state: Value,
    raw_snapshot: String,
    effects: Value,
    html: String,
    view_data: Value,
    instance: Option<T>,
    rules: crate::ValidationErrors,
    rendered: Option<bool>,
    response: Option<Response>,
}

impl<T: Component> Testable<T> {
    async fn request(
        &mut self,
        method: Method,
        uri: &str,
        body: Option<Value>,
        extensions: Extensions,
        cross_site: bool,
    ) -> (Response, Observed) {
        let probe = Probe {
            name: T::NAME,
            id: self.state["memo"]["id"].as_str().map(str::to_owned),
            observed: Default::default(),
            previous_rules: Arc::new(self.rules.clone()),
        };
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .body(
                body.as_ref()
                    .map_or_else(Body::empty, |value| Body::from(value.to_string())),
            )
            .unwrap_or_else(|error| panic!("invalid Oxwire test request: {error}"));
        request.extensions_mut().extend(extensions);
        request.extensions_mut().insert(probe.clone());
        *request.headers_mut() = self.browser.headers.clone();
        if body.is_some() {
            request
                .headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
            request
                .headers_mut()
                .insert("x-livewire", HeaderValue::from_static("1"));
            request.headers_mut().entry(header::REFERER).or_insert_with(|| {
                self.page
                    .parse()
                    .unwrap_or_else(|error| panic!("invalid test referer: {error}"))
            });
        }
        if cross_site {
            request
                .headers_mut()
                .insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
            request.headers_mut().remove("x-csrf-token");
            request.headers_mut().remove("x-xsrf-token");
        }
        let response = self.browser.send(request).await;
        let observed = std::mem::take(&mut *probe.observed.lock().unwrap_or_else(PoisonError::into_inner));
        (response, observed)
    }

    fn observe(&mut self, observed: Observed) {
        self.state = decode(&self.raw_snapshot);
        if let Some(token) = observed.csrf {
            self.csrf = token;
        }
        if let Some(view_data) = observed.view_data {
            self.view_data = view_data;
        }
        self.rules = observed.rules;
        self.instance = observed
            .instance
            .and_then(|instance| instance.downcast::<T>().ok())
            .map(|value| *value);
    }

    async fn change(&mut self, updates: Props, calls: Value, cross_site: bool) -> &mut Self {
        assert!(
            !self.raw_snapshot.is_empty(),
            "Oxwire test never mounted successfully"
        );
        let mut payload = json!({
            "components": [{ "snapshot": self.raw_snapshot, "updates": updates, "calls": calls }],
        });
        if !cross_site {
            payload["_token"] = json!(self.csrf);
        }
        let (mut response, observed) = self
            .request(
                Method::POST,
                &self
                    .update
                    .clone()
                    .unwrap_or_else(|| panic!("Oxwire test page did not resolve an update URL")),
                Some(payload),
                Extensions::new(),
                cross_site,
            )
            .await;
        response.record_view(&observed);
        self.effects = Value::Null;
        self.rendered = None;
        if response.status == StatusCode::OK && !response.body_failed {
            let payload = if response.headers.contains_key("x-livewire-stream") {
                response.body().lines().last().unwrap_or_default()
            } else {
                response.body()
            };
            let result = decode(payload);
            let component = &result["components"][0];
            self.raw_snapshot = component["snapshot"]
                .as_str()
                .unwrap_or_else(|| panic!("Oxwire update did not return a signed snapshot"))
                .to_owned();
            self.effects = component["effects"].clone();
            self.rendered = Some(self.effects["html"].is_string());
            if let Some(html) = self.effects["html"].as_str() {
                self.html = html.to_owned();
            }
            self.observe(observed);
        }
        self.response = Some(response);
        self
    }

    /// Set a dot-separated property path, e.g. `.set("form.title", "Draft").await`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.set("title", "Draft").await;
    /// # }
    /// ```
    pub async fn set(&mut self, path: &str, value: impl Serialize) -> &mut Self {
        self.change(
            Props::from_iter([(path.to_owned(), encode(value))]),
            json!([]),
            false,
        )
        .await
    }

    /// Send ordered property updates in one browser commit.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.set_batch(serde_json::json!({"title": "Draft", "published": false})).await;
    /// # }
    /// ```
    pub async fn set_batch(&mut self, values: impl Serialize) -> &mut Self {
        self.change(object(encode(values)), json!([]), false).await
    }

    /// Send ordered property updates and calls in the same browser commit.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.commit_batch(serde_json::json!({"title": "Draft"}),
    ///     serde_json::json!([{"method": "save", "params": []}])).await;
    /// # }
    /// ```
    pub async fn commit_batch(&mut self, values: impl Serialize, calls: impl Serialize) -> &mut Self {
        self.change(object(encode(values)), encode(calls), false).await
    }

    /// Set several properties in order, e.g. `.set_many(json!({"a": 1, "b": 2})).await`.
    /// Like Livewire, this sends one request per property.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.set_many(serde_json::json!({"title": "Draft", "published": false})).await;
    /// # }
    /// ```
    pub async fn set_many(&mut self, values: impl Serialize) -> &mut Self {
        for (path, value) in object(encode(values)) {
            self.set(&path, value).await;
        }
        self
    }

    /// Fill several properties, e.g. `.fill(json!({"title": "Draft"})).await`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.fill(serde_json::json!({"title": "Draft", "published": false})).await;
    /// # }
    /// ```
    pub async fn fill(&mut self, values: impl Serialize) -> &mut Self {
        self.set_many(values).await
    }

    /// Invert a boolean property, e.g. `.toggle("open").await`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.toggle("published").await;
    /// # }
    /// ```
    pub async fn toggle(&mut self, path: &str) -> &mut Self {
        let value = self
            .get(path)
            .and_then(|value| value.as_bool())
            .unwrap_or_else(|| panic!("cannot toggle non-boolean Oxwire property {path:?}"));
        self.set(path, !value).await
    }

    /// Invoke an action with positional, named or no arguments.
    /// For example, `.call("increment", [2]).await` or `.call("save", ()).await`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.call("select", [42]).await;
    /// # }
    /// ```
    pub async fn call(&mut self, action: &str, arguments: impl Serialize) -> &mut Self {
        let args = encode(arguments);
        let args = if args.is_null() { json!([]) } else { args };
        match (action, args.as_array().map(Vec::as_slice)) {
            ("$refresh", _) => return self.commit().await,
            ("$set", Some([Value::String(path), value])) => return self.set(path, value).await,
            ("$set", Some([values @ Value::Object(_)])) => return self.set_many(values).await,
            ("$set", _) => panic!("$set requires [path, value] or [values]"),
            _ => {}
        }
        self.change(
            Props::new(),
            json!([{ "method": action, "params": args, "metadata": {} }]),
            false,
        )
        .await
    }

    /// Whether the last snapshot still represents a lazy or deferred placeholder.
    /// For example, `assert!(component.is_lazy_pending())` before calling `load_lazy`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// assert!(component.is_lazy_pending());
    /// # }
    /// ```
    pub fn is_lazy_pending(&self) -> bool {
        self.state["memo"]["lazyLoaded"] == Value::Bool(false)
    }

    /// Simulate the browser's lazy or deferred trigger for this component.
    /// For example, `component.load_lazy().await.assert_see("Loaded")`.
    /// Panics if the component has no pending lazy mount.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.load_lazy().await;
    /// assert!(!component.is_lazy_pending());
    /// # }
    /// ```
    pub async fn load_lazy(&mut self) -> &mut Self {
        assert!(
            self.is_lazy_pending(),
            "Oxwire test component is not awaiting a lazy mount"
        );
        let argument = lazy_argument(&self.html, self.id());
        self.call("__lazyLoad", [argument]).await
    }

    /// Commit without changing properties, e.g. `.commit().await.assert_ok()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.commit().await;
    /// # }
    /// ```
    pub async fn commit(&mut self) -> &mut Self {
        self.change(Props::new(), json!([]), false).await
    }

    /// Render again, e.g. `.refresh().await.assert_render_not_skipped()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.refresh().await;
    /// # }
    /// ```
    pub async fn refresh(&mut self) -> &mut Self {
        self.commit().await
    }

    /// Send a browser event, e.g. `.dispatch("saved", json!({"id": 5})).await`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.dispatch("post-selected", serde_json::json!({"id": 42})).await;
    /// # }
    /// ```
    pub async fn dispatch(&mut self, event: &str, arguments: impl Serialize) -> &mut Self {
        let args = encode(arguments);
        let args = if args.is_null() { json!([]) } else { args };
        self.call("__dispatch", json!([event, args])).await
    }

    /// Submit multipart files through the same handshake as Livewire.
    ///
    /// ```no_run
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) -> oxwire::Result<()> {
    /// use oxwire::test::Upload;
    /// component.upload("resume", [Upload::new("resume.txt", b"Work history".to_vec())]).await?;
    /// # Ok(()) }
    /// ```
    pub async fn upload(&mut self, path: &str, files: impl IntoIterator<Item = Upload>) -> Result<&mut Self> {
        let files = files.into_iter().collect::<Vec<_>>();
        let multiple = files.len() > 1;
        let info = files
            .iter()
            .map(|file| {
                json!({
                    "name": file.name,
                    "size": file.contents.len(),
                    "type": file.content_type,
                })
            })
            .collect::<Vec<_>>();
        self.call("_startUpload", json!([path, info, multiple])).await;
        let url = self.effects["dispatches"]
            .as_array()
            .and_then(|events| {
                events
                    .iter()
                    .find(|event| event["name"] == "upload:generatedSignedUrl")
            })
            .and_then(|event| event["params"]["url"].as_str())
            .ok_or_else(|| laravel::abort_with(400, "test upload requires a local upload field"))?;
        let response = self
            .browser
            .send(multipart_request(url, &self.csrf, &files)?)
            .await;
        if !response.status.is_success() {
            let errors =
                (response.status == StatusCode::UNPROCESSABLE_ENTITY).then(|| response.body().to_owned());
            return Ok(self.call("_uploadErrored", json!([path, errors, multiple])).await);
        }
        let paths = decode(response.body())["paths"].clone();
        Ok(self
            .call("_finishUpload", json!([path, paths, multiple, multiple]))
            .await)
    }

    /// Attempt a cross-site POST with a real snapshot and session but no CSRF token.
    /// For example, `.cross_site_commit().await.assert_csrf_rejected()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// component.cross_site_commit().await.assert_csrf_rejected();
    /// # }
    /// ```
    pub async fn cross_site_commit(&mut self) -> &mut Self {
        self.change(Props::new(), json!([]), true).await
    }

    /// Read a property from the instance, e.g. `component.get("form.title")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// assert_eq!(component.get("title"), Some(serde_json::json!("Draft")));
    /// # }
    /// ```
    pub fn get(&self, path: &str) -> Option<Value> {
        let path = Path::parse(path).ok()?;
        self.instance.as_ref()?.get(&path).ok()
    }

    /// Read the last rendered HTML, e.g. `component.html().contains("<output")`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// assert!(component.html().contains("<article"));
    /// # }
    /// ```
    pub fn html(&self) -> &str {
        &self.html
    }

    /// Borrow the actual last successful server-side component, including
    /// skipped fields. For example, `component.instance().count`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// let state: &T = component.instance();
    /// # }
    /// ```
    pub fn instance(&self) -> &T {
        self.instance
            .as_ref()
            .unwrap_or_else(|| panic!("Oxwire test has no component instance"))
    }

    /// Inspect the last view's serializable data, e.g. `component.view_data()["title"]`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// assert_eq!(component.view_data()["heading"], "Drafts");
    /// # }
    /// ```
    pub fn view_data(&self) -> &Value {
        &self.view_data
    }

    /// Read the mounted identifier, e.g. `assert!(!component.id().is_empty())`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// assert!(!component.id().is_empty());
    /// # }
    /// ```
    pub fn id(&self) -> &str {
        self.state["memo"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("Oxwire test has no component id"))
    }

    /// Inspect the latest HTTP response, e.g. `component.response().status()`.
    ///
    /// ```
    /// # async fn example<T: oxwire::Component>(component: &mut oxwire::test::Testable<T>) {
    /// assert_eq!(component.response().status().as_u16(), 200);
    /// # }
    /// ```
    pub fn response(&self) -> &Response {
        self.response
            .as_ref()
            .unwrap_or_else(|| panic!("Oxwire test has no response"))
    }
}

fn encode(value: impl Serialize) -> Value {
    serde_json::to_value(value)
        .unwrap_or_else(|error| panic!("could not serialize Oxwire test input: {error}"))
}

fn object(value: Value) -> Props {
    match value {
        Value::Object(object) => object,
        Value::Null => Props::new(),
        _ => panic!("Oxwire test expected an object"),
    }
}

fn decode(input: &str) -> Value {
    serde_json::from_str(input)
        .unwrap_or_else(|error| panic!("could not decode Oxwire test response: {error}"))
}

fn lazy_argument(html: &str, id: &str) -> String {
    let document = scraper::Html::parse_fragment(html);
    document
        .tree
        .nodes()
        .filter_map(scraper::ElementRef::wrap)
        .find_map(|element| {
            if element.attr("wire:id") != Some(id) {
                return None;
            }
            ["x-intersect", "x-init"].into_iter().find_map(|key| {
                element
                    .attr(key)?
                    .strip_prefix("$wire.__lazyLoad('")?
                    .strip_suffix("')")
            })
        })
        .unwrap_or_else(|| panic!("Oxwire lazy placeholder has no resume argument"))
        .to_owned()
}

fn mount_attributes<T: Component>(html: &str) -> (String, Value) {
    let document = scraper::Html::parse_fragment(html);
    let (snapshot, effects) = document
        .tree
        .nodes()
        .filter_map(scraper::ElementRef::wrap)
        .find_map(|element| {
            (element.attr("wire:name") == Some(T::NAME))
                .then_some((element.attr(SNAPSHOT)?, element.attr(EFFECTS)?))
        })
        .unwrap_or_else(|| panic!("Oxwire test mount did not return a snapshot for {}", T::NAME));
    (snapshot.to_owned(), decode(effects))
}

#[cfg(test)]
mod tests;
