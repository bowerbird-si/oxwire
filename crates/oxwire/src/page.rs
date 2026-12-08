use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    future::Future,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use axum::{
    body::{Body, to_bytes},
    http::request::Parts,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use laravel::{
    http::{Middleware, Next, Request, Response, StatusCode, header},
    session::Session,
    view::{Html, View},
};
use oxblade::{
    MarkedHtml,
    engine::{RenderBudget, RequestContext},
    extend::{MarkedResponse, StructuralInstrumentation},
    shape::Html as BladeHtml,
    value::ValueMap as BladeValues,
};
use oxblade::{
    attributes::{AttributeBag, AttributeValue},
    check::Signature,
    error::{Error as BladeError, ErrorKind},
    extend::{
        AttributeBagMethod, DirectiveArgs, DirectiveContext, PrecompilerContext, PrefixComponentOptions,
        PrefixComponentRender,
    },
    lexer::{DirectiveTable, TagNamespace},
    shape::TypeDesc,
    value::{Object as BladeObject, Value as BladeValue},
};
use oxblade_laravel::BladeExtensions;

mod directives;
mod injection;
mod inline;
mod wire_attribute;
pub(crate) use inline::finalize_hook_view;
pub use inline::{render_hook_view, render_hook_view_marked};

use oxwire_core::__private::Shape;
use rand::distr::{Alphanumeric, SampleString as _};
use serde_json::{Value, json};

use crate::{
    ChildDescriptor, ChildHint, Component, Cx, Effects, Error, Lifecycle, Memo, OxwireConfig, ParentLink,
    Result,
    assets::{self, ScriptOptions, Scripts},
    blade_effects::{Capture, Captures, EffectsBuffer, Kind},
    component::{ComponentViewData, Instance, Props, Registration, protocol},
    computed::{ComputedState, RenderValues},
    escape_attribute,
    provider::Runtime,
    root_tag,
    routes::RouteIdentity,
    runtime::{check, in_place, wait},
    splice_root, update_html,
};

tokio::task_local! { static FRAME: RefCell<Frame>; }

/// Force client injection into this request's successful full HTML document.
///
/// This overrides `inject_assets = false` but respects explicit asset directives.
///
/// ```no_run
/// # fn dashboard() -> oxwire::Result<oxwire::PageView> {
/// oxwire::force_assets()?;
/// Ok(oxwire::view("dashboard", ()))
/// # }
/// ```
pub fn force_assets() -> Result<()> {
    if crate::runtime::in_lifecycle() {
        return Err(laravel::abort_with(500, "only Oxwire web pages can force assets"));
    }
    FRAME
        .try_with(|frame| frame.borrow().budget.force_assets.store(true, Ordering::Relaxed))
        .map_err(|_| laravel::abort_with(500, "Oxwire assets require its web middleware"))
}

/// Return a Blade page that embeds Oxwire tags.
///
/// The web middleware admits the response before Blade evaluates the view.
///
/// ```
/// let page = oxwire::view("dashboard", ()).with_status(200);
/// # let _ = page;
/// ```
pub fn view(name: impl Into<String>, data: impl laravel::view::IntoViewData) -> PageView {
    PageView {
        view: laravel::view::view(name, data),
        head: Response::new(Html::raw("")),
        fragment: None,
    }
}

/// A deferred Blade page. Construct it with [`view`].
///
/// ```
/// let page = oxwire::view("dashboard", ()).fragment("summary");
/// # let _ = page;
/// ```
#[must_use]
pub struct PageView {
    view: View,
    head: Response,
    fragment: Option<String>,
}

impl PageView {
    /// Set the response status.
    ///
    /// ```
    /// let page = oxwire::view("dashboard", ()).with_status(202);
    /// # let _ = page;
    /// ```
    pub fn with_status(mut self, status: impl laravel::http::IntoStatusCode) -> Self {
        self.head = self.head.with_status(status);
        self
    }

    /// Set a response header.
    ///
    /// ```
    /// let page = oxwire::view("dashboard", ()).with_header("x-page", "dashboard");
    /// # let _ = page;
    /// ```
    pub fn with_header<K, V>(mut self, key: K, value: V) -> Self
    where
        K: TryInto<header::HeaderName>,
        V: TryInto<header::HeaderValue>,
        K::Error: std::error::Error + Send + Sync + 'static,
        V::Error: std::error::Error + Send + Sync + 'static,
    {
        self.head = self.head.with_header(key, value);
        self
    }

    /// Pass trusted markup to the view.
    ///
    /// ```
    /// let page = oxwire::view("dashboard", ()).with_html("title", laravel::view::Html::raw("<b>Dashboard</b>"));
    /// # let _ = page;
    /// ```
    pub fn with_html(mut self, name: impl Into<String>, html: Html) -> Self {
        self.view = self.view.with_html(name, html);
        self
    }

    /// Render a named fragment instead of the full view.
    ///
    /// ```
    /// let page = oxwire::view("dashboard", ()).fragment("summary");
    /// # let _ = page;
    /// ```
    pub fn fragment(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.view = self.view.fragment(name.clone());
        self.fragment = Some(name);
        self
    }

    /// Render a fragment only when the condition is true.
    ///
    /// ```
    /// let page = oxwire::view("dashboard", ()).fragment_if(true, "summary");
    /// # let _ = page;
    /// ```
    pub fn fragment_if(self, condition: bool, name: impl Into<String>) -> Self {
        if condition { self.fragment(name) } else { self }
    }
}

impl laravel::http::IntoResponse for PageView {
    fn into_response(mut self) -> Response {
        if FRAME.try_with(|_| ()).is_err() {
            return laravel::abort_with(500, "Oxwire views must use the web middleware").into_response();
        }
        self.head
            .extensions_mut()
            .insert(Document::View(Box::new(self.view), self.fragment));
        self.head
    }
}

#[derive(Clone)]
enum Document {
    View(Box<View>, Option<String>),
    Full(FullPage),
    #[cfg(feature = "testing")]
    Test(String, Props),
}

#[cfg(feature = "testing")]
pub(crate) fn test_document(name: &str, props: Props) -> Response {
    let mut response = Response::new(Html::raw(""));
    response
        .extensions_mut()
        .insert(Document::Test(name.to_owned(), props));
    response
}

/// Build a web route that mounts a registered component inside a Blade layout.
///
/// ```
/// use oxwire::page;
/// # #[oxwire::component]
/// # #[derive(serde::Serialize, serde::Deserialize, Default)]
/// # struct Dashboard {}
/// # fn routes(r: &mut laravel::routing::Router) {
/// r.get("/dashboard", page::<Dashboard>().layout("layouts.app").title("Dashboard").handler());
/// # }
/// ```
pub fn page<T: Component>() -> Page<T> {
    Page {
        name: T::NAME.to_owned(),
        layout: T::LAYOUT.map(str::to_owned),
        title: T::TITLE.map(str::to_owned),
        slot: "slot".into(),
        load: PageLoad::Inherit,
        component: std::marker::PhantomData,
    }
}

/// Build a full-page route for a component name or alias registered with Oxwire.
///
/// ```
/// # fn routes(r: &mut laravel::routing::Router) {
/// r.get("/inbox", oxwire::page_named("pages::inbox").layout("layouts.app").handler());
/// # }
/// ```
pub fn page_named(name: impl Into<String>) -> Page<()> {
    Page {
        name: name.into(),
        layout: None,
        title: None,
        slot: "slot".into(),
        load: PageLoad::Inherit,
        component: std::marker::PhantomData,
    }
}

#[derive(Clone, Copy)]
enum PageLoad {
    Inherit,
    Lazy,
    Defer,
}

/// Options for a full-page component. Create them with [`page`].
///
/// ```
/// let page = oxwire::page_named("pages::orders").layout("layouts.app").title("Orders");
/// ```
pub struct Page<T> {
    name: String,
    layout: Option<String>,
    title: Option<String>,
    slot: String,
    load: PageLoad,
    component: std::marker::PhantomData<fn() -> T>,
}

impl<T: 'static> Page<T> {
    /// Override the component's layout with a Blade view, e.g. `layouts.dashboard`.
    ///
    /// ```
    /// let page = oxwire::page_named("pages::orders").layout("layouts.dashboard");
    /// ```
    #[must_use]
    pub fn layout(mut self, layout: impl Into<String>) -> Self {
        self.layout = Some(layout.into());
        self
    }

    /// Override the title, available as `title` in the layout.
    ///
    /// ```
    /// let page = oxwire::page_named("pages::orders").title("Open orders");
    /// ```
    #[must_use]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Place the component in a layout slot other than the default `slot`.
    ///
    /// ```
    /// let page = oxwire::page_named("pages::orders").slot("dashboard_body");
    /// ```
    #[must_use]
    pub fn slot(mut self, name: impl Into<String>) -> Self {
        self.slot = name.into();
        self
    }

    /// Wait for the page placeholder to intersect the viewport before mounting.
    ///
    /// ```
    /// let page = oxwire::page_named("pages::orders").lazy();
    /// ```
    #[must_use]
    pub fn lazy(mut self) -> Self {
        self.load = PageLoad::Lazy;
        self
    }

    /// Mount this page after the browser initializes its placeholder.
    ///
    /// ```
    /// let page = oxwire::page_named("pages::orders").defer();
    /// ```
    #[must_use]
    pub fn defer(mut self) -> Self {
        self.load = PageLoad::Defer;
        self
    }

    /// Make a handler for a route in the application's web middleware group.
    ///
    /// Mount receives same-named route parameters. Use `#[route_model]` on a
    /// mount parameter to resolve the named parameter with Laravel's model binder.
    ///
    /// ```
    /// # fn routes(router: &mut laravel::routing::Router) {
    /// router.get("/orders", oxwire::page_named("pages::orders").handler());
    /// # }
    /// ```
    pub fn handler<M: 'static>(
        self,
    ) -> impl laravel::routing::Handler<(M, Request)> + laravel::routing::RouteHandler<(Request,)>
    where
        Request: axum::extract::FromRequest<(), M>,
    {
        let Self {
            name,
            layout,
            title,
            slot,
            load,
            ..
        } = self;
        move |request: Request| async move {
            let name = crate::finder::normalize(&name)
                .ok_or_else(|| laravel::abort_with(500, "invalid Oxwire page component name"))?;
            capture_security_owned(request)?;
            if FRAME.try_with(|_| ()).is_err() {
                return Err(laravel::abort_with(
                    500,
                    "Oxwire pages must use the web middleware",
                ));
            }
            let mut response = Response::new(Html::raw(""));
            response.extensions_mut().insert(Document::Full(FullPage {
                name,
                layout,
                title,
                slot,
                load,
            }));
            Ok(response)
        }
    }
}

#[derive(Clone)]
struct FullPage {
    name: String,
    layout: Option<String>,
    title: Option<String>,
    slot: String,
    load: PageLoad,
}

type LayoutSlots = BTreeMap<String, MarkedHtml>;
type TagSlots = Vec<(String, MarkedHtml)>;

const INVALID_DIRECTIVE_PROPS: &str = "Oxwire directive props must be an object";
const NO_UPDATE_URL: &str = "Missing, invalid or shadowed Oxwire update URL";
pub(crate) const SIGNED_UPDATE_PATH: &str = "oxwireUpdatePath";
pub(crate) const SIGNED_UPDATE_PARAMS: &str = "oxwireUpdateParams";

struct UpdateEndpoint {
    path: String,
    params: Vec<(String, String)>,
}

struct PageUpdate {
    runtime: Arc<Runtime>,
    request: Arc<crate::guard::RequestHead>,
    // Both the snapshot and the script must use the same result. Remember
    // failure too, so catching a Blade error cannot publish a partial page.
    resolved: OnceLock<Option<UpdateEndpoint>>,
}

impl PageUpdate {
    fn resolve(&self) -> Result<&UpdateEndpoint> {
        let resolved = self.resolved.get_or_init(|| {
            let request = crate::guard::GuardSource::Head(&self.request).request().ok()?;
            let runtime = &self.runtime;
            let mut params = Vec::new();
            let endpoint = crate::config::resolve_endpoint(&runtime.config.update_path(), |name| {
                let resolve = runtime.update_parameter.as_ref()?;
                let value = crate::runtime::user_callback(|| resolve(&request, name)).ok()??;
                if runtime.config.bind == crate::BindMode::Strict {
                    params.push((name.to_owned(), value.clone()));
                }
                Some(value)
            })
            .filter(|path| {
                request
                    .extension::<Arc<crate::routes::Replay>>()
                    .is_some_and(|replay| replay.matches_update(&request.host(), path))
            })
            .map(|path| UpdateEndpoint { path, params });
            #[cfg(feature = "testing")]
            if let Some(probe) = request.extension::<crate::test::Probe>() {
                probe.update_path(endpoint.as_ref().map(|endpoint| endpoint.path.clone()));
            }
            endpoint
        });
        crate::runtime::check_request_poison()?;
        resolved
            .as_ref()
            .ok_or_else(|| laravel::abort_with(500, NO_UPDATE_URL))
    }
}

#[derive(Clone)]
pub(crate) struct PageRender(pub Arc<Runtime>);

impl Middleware for PageRender {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if request.route_is(crate::endpoint::update) {
            return Ok(next.run(request).await);
        }
        let facts = PageFacts::from_request(&request);
        let token = request
            .extension::<Session>()
            .map_or_else(String::new, Session::token);
        let runtime = &self.0;
        let request = request.into_http();
        let parts = Arc::new(crate::guard::RequestHead::new(clone_parts(&request)));
        let budget = Arc::new(Budget::new(&runtime.config));
        let mut frame = Frame::new(budget.clone(), facts.origin.clone(), token, true);
        frame.update = Some(Box::new(PageUpdate {
            runtime: runtime.clone(),
            request: parts.clone(),
            resolved: OnceLock::new(),
        }));
        frame.capture_security = runtime.capture_security;

        let (mut response, mut frame) = crate::runtime::REQUEST_POISON
            .scope(
                budget.poison.clone(),
                scoped(frame, next.run(Request::from_http(request))),
            )
            .await;
        budget.check_limits()?;
        frame.check_update_url()?;
        let document = response.extensions_mut().remove::<Document>();
        if document.is_none()
            && ((frame.captures.is_empty() && !budget.force_assets.load(Ordering::Relaxed))
                || !is_html_page(&response))
        {
            return Ok(response);
        }
        if response.headers().contains_key(header::CONTENT_ENCODING) {
            return Err(laravel::abort(500));
        }

        let (mut head, body) = response.into_http().into_parts();
        let route = facts.route.ok_or_else(|| laravel::abort(404))?;
        let memo = Memo {
            path: facts.path,
            method: facts.method,
            origin: facts.origin,
            route: Some(serde_json::to_value(route).map_err(|_| protocol(Error::Dehydrate))?),
            locale: current_locale(),
            ..Default::default()
        };
        let budget = &budget;
        let deferred = document.is_some();
        // Keep the frame-bearing future off the stack before passing it
        // through admission and the request-local poison scope.
        let process = Box::pin(async {
            let rendered = if let Some(document) = document {
                if let Document::View(view, fragment) = &document {
                    head.extensions.insert(laravel_http::view::RenderedView {
                        name: view.name().to_owned(),
                        data: Arc::new(view.data().clone()),
                        fragment: fragment.clone(),
                    });
                }
                inline::page(runtime, budget, parts, &memo, document, frame)
            } else {
                let html = read_html(body, runtime.config.max_output_bytes).await?;
                budget.effects.stage(std::mem::take(&mut frame.captures), None)?;
                Ok((html, frame, false, None))
            };
            let history_cache = &budget.disable_history_cache;
            let (html, frame, rendered_component, mutator) = match rendered {
                Err(error) if error.downcast_ref::<MountRedirect>().is_some() => {
                    let target = &error
                        .downcast_ref::<MountRedirect>()
                        .ok_or_else(|| laravel::abort(500))?
                        .0;
                    let location = header::HeaderValue::from_str(target).map_err(|_| laravel::abort(500))?;
                    let mut response = Response::new(StatusCode::FOUND);
                    response.headers_mut().insert(header::LOCATION, location);
                    if budget.disable_history_cache.load(Ordering::Relaxed) {
                        cache_headers(&mut response);
                    }
                    return Ok(response);
                }
                result => result?,
            };
            let page_assets = budget.take_assets()?;
            if html.len() > runtime.config.max_output_bytes {
                return Err(protocol(Error::Limit));
            }
            head.headers.remove(header::CONTENT_LENGTH);
            head.headers.remove(header::ETAG);
            let mut html = html;
            if let Some(mutate) = mutator {
                let mut response =
                    Response::from_http(axum::http::Response::from_parts(head, Body::from(html)));
                crate::runtime::user_callback(|| mutate(&mut response))?;
                if !is_html_page(&response) || response.headers().contains_key(header::CONTENT_ENCODING) {
                    if history_cache.load(Ordering::Relaxed) {
                        cache_headers(&mut response);
                    }
                    return Ok(response);
                }
                let (modified, body) = response.into_http().into_parts();
                head = modified;
                html = read_html(body, runtime.config.max_output_bytes).await?;
            }
            if is_html(&head.headers, head.status)
                && let Some(placement) = injection::Placement::detect(&html)
            {
                let mut head_markup = page_assets.values().filter_map(Value::as_str).collect::<String>();
                for (name, hash) in budget.take_modules()? {
                    head_markup.push_str(&crate::modules::preload(
                        &runtime.config.path,
                        &memo.origin,
                        &name,
                        hash,
                    ));
                }
                let mut body_markup = String::new();
                let inject_client = budget.force_assets.load(Ordering::Relaxed)
                    || (runtime.config.inject_assets && rendered_component);
                if inject_client && matches!(placement, injection::Placement::Native) {
                    if !frame.styles {
                        head_markup.push_str(&assets::styles(&runtime.config));
                    }
                    if !frame.scripts {
                        body_markup = assets::scripts(
                            &runtime.config,
                            &memo.origin,
                            frame.update_path()?,
                            &frame.token,
                            Scripts::Tag,
                        );
                    }
                }
                let original_len = html.len();
                placement.insert(
                    &mut html,
                    &head_markup,
                    &body_markup,
                    runtime.config.max_output_bytes,
                )?;
                if html.len() != original_len {
                    head.headers.remove(header::CONTENT_LENGTH);
                    head.headers.remove(header::ETAG);
                }
            }
            let mut response = Response::from_http(axum::http::Response::from_parts(head, Body::from(html)));
            if history_cache.load(Ordering::Relaxed) {
                cache_headers(&mut response);
            }
            Ok(response)
        });
        crate::runtime::REQUEST_POISON
            .scope(budget.poison.clone(), async {
                if deferred {
                    runtime
                        .admission
                        .get()
                        .ok_or_else(|| laravel::abort(500))?
                        .run(process)
                        .await
                } else {
                    process.await
                }
            })
            .await
    }
}

#[derive(Debug)]
struct MountRedirect(String);

impl std::fmt::Display for MountRedirect {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Oxwire mount redirect")
    }
}

impl std::error::Error for MountRedirect {}

pub(crate) fn cache_headers(response: &mut Response) {
    // Livewire v4.4.11, DisableBackButtonCacheMiddleware (MIT).
    let headers = response.headers_mut();
    headers.insert(header::PRAGMA, header::HeaderValue::from_static("no-cache"));
    headers.insert(
        header::EXPIRES,
        header::HeaderValue::from_static("Fri, 01 Jan 1990 00:00:00 GMT"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache, must-revalidate, no-store, max-age=0, private"),
    );
}

// oxblade-laravel 0.2 exposes its setter but not the getter. Read the
// request-local value used by that adapter rather than changing app config.
pub(crate) fn current_locale() -> String {
    laravel::context::get_hidden::<String>("oxblade.locale").unwrap_or_else(|| {
        laravel::config()
            .get::<oxblade_laravel::translation::TranslationConfig>()
            .map_or_else(|| "en".to_owned(), |settings| settings.locale.clone())
    })
}

pub(crate) fn restore_locale(locale: &str) -> Result<()> {
    // Livewire v4.4.11, SupportLocales (MIT).
    if !locale.is_empty() {
        oxblade_laravel::translation::set_locale(locale)?;
    }
    Ok(())
}

fn is_html_page(response: &Response) -> bool {
    is_html(response.headers(), response.status())
}

fn is_html(headers: &header::HeaderMap, status: StatusCode) -> bool {
    status == StatusCode::OK
        && headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| {
                s.split(';')
                    .next()
                    .is_some_and(|p| p.trim().eq_ignore_ascii_case("text/html"))
            })
}

async fn read_html(body: Body, max: usize) -> Result<String> {
    let data = to_bytes(body, max).await.map_err(|_| protocol(Error::Limit))?;
    String::from_utf8(data.to_vec()).map_err(|_| laravel::abort(500))
}

pub(crate) fn clone_parts(request: &axum::http::Request<Body>) -> Parts {
    let mut clone = axum::http::Request::new(());
    *clone.method_mut() = request.method().clone();
    *clone.uri_mut() = request.uri().clone();
    *clone.version_mut() = request.version();
    *clone.headers_mut() = request.headers().clone();
    *clone.extensions_mut() = request.extensions().clone();
    clone.into_parts().0
}

fn captures_security() -> bool {
    FRAME
        .try_with(|frame| frame.borrow().capture_security)
        .unwrap_or(false)
}

fn store_security(request: Arc<Request>) {
    let _ = FRAME.try_with(|frame| frame.borrow_mut().security_request = Some(request));
}

pub(crate) fn capture_security(request: &axum::http::Request<Body>) -> Result<()> {
    if captures_security() {
        let request = crate::runtime::user_callback(|| crate::guard::from_parts(clone_parts(request)))?;
        store_security(request);
    }
    Ok(())
}

fn capture_security_owned(request: Request) -> Result<()> {
    if captures_security() {
        crate::runtime::check_request_poison()?;
        let (parts, _) = request.into_http().into_parts();
        store_security(crate::guard::from_parts(parts));
    }
    Ok(())
}

struct PageFacts {
    route: Option<RouteIdentity>,
    origin: String,
    path: String,
    method: String,
}

impl PageFacts {
    fn from_request(request: &Request) -> Self {
        Self {
            route: RouteIdentity::of(request),
            origin: request.origin(),
            path: request
                .uri()
                .path()
                .strip_prefix('/')
                .unwrap_or(request.uri().path())
                .to_owned(),
            method: request.method().to_string(),
        }
    }
}

pub(crate) struct Budget {
    effects: EffectsBuffer,
    force_assets: AtomicBool,
    modules: std::sync::Mutex<BTreeMap<String, u32>>,
    count: AtomicUsize,
    pub(crate) disable_history_cache: AtomicBool,
    output: AtomicUsize,
    poison: crate::runtime::RequestPoison,
    limit: usize,
    max_output: usize,
    pub(crate) validation: crate::validation::SharedValidationBudget,
    seeds: std::sync::Mutex<BTreeMap<String, ChildSeed>>,
}

pub(crate) struct ChildSeed {
    pub(crate) props: Props,
    pub(crate) model: Option<(String, Value)>,
}

impl Budget {
    pub(crate) fn new(config: &OxwireConfig) -> Self {
        let poison = crate::runtime::RequestPoison::current();
        Self {
            validation: std::sync::Arc::new(std::sync::Mutex::new(
                crate::validation::ValidationBudget::for_request(
                    config.max_validation_paths,
                    config.max_validation_path_bytes,
                    poison.clone(),
                ),
            )),
            effects: EffectsBuffer::default(),
            force_assets: AtomicBool::new(false),
            limit: config.max_mounts,
            max_output: config.max_output_bytes,
            count: AtomicUsize::new(0),
            disable_history_cache: Default::default(),
            output: AtomicUsize::new(0),
            poison,
            seeds: Default::default(),
            modules: Default::default(),
        }
    }

    pub(crate) fn check_limits(&self) -> Result<()> {
        self.poison.check()
    }

    pub(crate) fn record_history_cache(&self, cx: &Cx) {
        // One component allowing history caching must not make a sibling's private output cacheable.
        self.disable_history_cache
            .fetch_or(cx.disable_history_cache, Ordering::Relaxed);
    }

    fn module(&self, name: &str, module: Option<&str>, include: bool) -> Result<()> {
        if include && let Some(source) = module {
            self.modules
                .lock()
                .map_err(|_| protocol(Error::Dehydrate))?
                .insert(name.to_owned(), crate::modules::version(source));
        }
        Ok(())
    }

    fn take_modules(&self) -> Result<BTreeMap<String, u32>> {
        let mut modules = self.modules.lock().map_err(|_| protocol(Error::Dehydrate))?;
        Ok(std::mem::take(&mut *modules))
    }

    pub(crate) fn take_assets(&self) -> Result<Props> {
        self.effects.take_assets().map_err(Into::into)
    }

    pub(crate) fn take_seed(&self, id: &str) -> Result<Option<ChildSeed>> {
        Ok(self
            .seeds
            .lock()
            .map_err(|_| protocol(Error::Dehydrate))?
            .remove(id))
    }

    fn next_mount(&self) -> Option<usize> {
        self.count
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |total| {
                (total < self.limit).then_some(total.saturating_add(1))
            })
            .map_err(|_| self.poison.trip())
            .ok()
    }

    fn charge(&self, bytes: usize) -> Result<()> {
        self.output
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |total| {
                total.checked_add(bytes).filter(|total| *total <= self.max_output)
            })
            .map_err(|_| {
                self.poison.trip();
                protocol(Error::Limit)
            })?;
        Ok(())
    }
}

pub(super) fn random_id(length: usize) -> String {
    Alphanumeric.sample_string(&mut rand::rng(), length)
}

struct Mount {
    name: String,
    key: Option<String>,
    props: Props,
    template_attributes: bool,
    forwarded: BTreeSet<String>,
    slots: TagSlots,
    page: Option<PageLoad>,
}

struct Frame {
    budget: Arc<Budget>,
    styles: bool,
    scripts: bool,
    origin: String,
    token: String,
    update: Option<Box<PageUpdate>>,
    page: bool,
    inline: Option<Arc<str>>,
    placeholder: bool,
    capturing_effect: bool,
    capture_security: bool,
    security_request: Option<Arc<Request>>,
    layout_slots: Option<LayoutSlots>,
    computed: Option<RenderValues>,
    binding: Option<directives::BindingPolicy>,
    islands: crate::islands::Inline,
    island_cx: Option<Box<Cx>>,
    // Inline islands use the enclosing view's defaults. A targeted island
    // has no enclosing render and gets its defaults from its own with() pass.
    island_view_defaults: Option<crate::ComponentViewData>,
    checking_island: bool,
    island_markup: LayoutSlots,
    attributes: AttributeBag,
    captures: Captures,
    dispatch: Option<inline::FrameState>,
}

impl Frame {
    fn restore_island_cx(&mut self, cx: &mut Cx) -> Result<()> {
        *cx = *self.island_cx.take().ok_or_else(|| protocol(Error::Dehydrate))?;
        Ok(())
    }

    fn new(budget: Arc<Budget>, origin: String, token: String, page: bool) -> Self {
        Self {
            budget,
            styles: false,
            scripts: false,
            origin,
            token,
            update: None,
            page,
            inline: None,
            placeholder: false,
            capturing_effect: false,
            capture_security: false,
            security_request: None,
            layout_slots: None,
            computed: None,
            binding: None,
            islands: Default::default(),
            island_cx: None,
            island_view_defaults: None,
            checking_island: false,
            island_markup: LayoutSlots::new(),
            attributes: AttributeBag::default(),
            captures: Captures::new(),
            dispatch: None,
        }
    }

    fn update_path(&self) -> Result<&str> {
        let update = self
            .update
            .as_ref()
            .ok_or_else(|| laravel::abort_with(500, NO_UPDATE_URL))?;
        Ok(&update.resolve()?.path)
    }

    fn mount_memo(&self, mut memo: Memo) -> Result<Memo> {
        if let Some(update) = &self.update {
            let endpoint = update.resolve()?;
            if update.runtime.config.bind == crate::BindMode::Strict {
                memo.extra.insert(SIGNED_UPDATE_PATH.into(), json!(endpoint.path));
                memo.extra
                    .insert(SIGNED_UPDATE_PARAMS.into(), json!(endpoint.params));
            }
        }
        Ok(memo)
    }

    fn check_update_url(&self) -> Result<()> {
        if self
            .update
            .as_ref()
            .and_then(|update| update.resolved.get())
            .is_some_and(Option::is_none)
        {
            return Err(laravel::abort_with(500, NO_UPDATE_URL));
        }
        Ok(())
    }
}

async fn scoped<T>(frame: Frame, future: impl Future<Output = T>) -> (T, Frame) {
    FRAME
        .scope(RefCell::new(frame), async move {
            let value = future.await;
            let finished = FRAME.with(|frame| {
                let frame = frame.borrow();
                Frame::new(frame.budget.clone(), String::new(), String::new(), false)
            });
            (value, FRAME.with(|frame| frame.replace(finished)))
        })
        .await
}

fn blade_error(message: &'static str) -> BladeError {
    BladeError::new(ErrorKind::Render, message, None)
}

fn sync_scoped<T>(frame: Frame, render: impl FnOnce() -> T) -> (T, Frame) {
    FRAME.sync_scope(RefCell::new(frame), || {
        let rendered = render();
        let finished = FRAME
            .with(|frame| Frame::new(frame.borrow().budget.clone(), String::new(), String::new(), false));
        (rendered, FRAME.with(|frame| frame.replace(finished)))
    })
}

pub(super) fn record_island_site(site: String) {
    let _ = FRAME.try_with(|frame| {
        let mut frame = frame.borrow_mut();
        if frame.computed.is_some() {
            frame.islands.site = Some(site);
        }
    });
}

pub(super) fn take_island_site() -> oxblade::error::Result<Option<(String, bool)>> {
    FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            if frame.computed.is_none() {
                return Ok(None);
            }
            let site = frame
                .islands
                .site
                .take()
                .ok_or_else(|| blade_error("missing @island site"))?;
            Ok(Some((site, frame.islands.mounting)))
        })
        .unwrap_or(Ok(None))
}

pub(super) fn island_source() -> Option<Arc<str>> {
    FRAME
        .try_with(|frame| frame.borrow().inline.clone())
        .ok()
        .flatten()
}

pub(super) fn with_islands<T>(
    record: impl FnOnce(&mut crate::islands::Inline) -> T,
) -> oxblade::error::Result<T> {
    FRAME
        .try_with(|frame| record(&mut frame.borrow_mut().islands))
        .map_err(|_| blade_error("missing @island component context"))
}

pub(super) fn island_scope<'a>(
    invocation: Props,
    budget: &RenderBudget,
) -> oxblade::error::Result<oxblade::value::ValueMap<'a>> {
    let (mut values, mut cx, defaults) = FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            Some((
                frame.computed.take()?,
                frame.island_cx.take()?,
                frame.island_view_defaults.clone(),
            ))
        })
        .ok()
        .flatten()
        .ok_or_else(|| blade_error("missing @island scope"))?;
    let previous_selection = cx.selected_view.take();
    std::mem::swap(&mut values.state, &mut cx.computed_state);
    let result = wait(async {
        let mut fields = values.instance.view_fields()?;
        values.fields = fields.clone();
        fields.extend(invocation);
        let island_data = values.instance.view_data(&mut cx, fields).await?;
        let mut data = defaults
            .or_else(|| cx.selected_view.take().map(|view| view.data))
            .or_else(|| previous_selection.as_ref().map(|view| view.data.clone()))
            .unwrap_or_default();
        data.extend(island_data);
        data.extend_values(cx.view_attributes.clone());
        data.insert("errors".into(), crate::component::action_value(cx.errors())?);
        Ok(data)
    });
    std::mem::swap(&mut values.state, &mut cx.computed_state);
    cx.selected_view = previous_selection;
    let data = match result {
        Ok(data) => Some(data),
        Err(error) => {
            values.error = Some(error);
            None
        }
    };
    FRAME.with(|frame| {
        let mut frame = frame.borrow_mut();
        frame.computed = Some(values);
        frame.island_cx = Some(cx);
        let data = data.ok_or_else(|| blade_error("Oxwire island view data failed"))?;
        let mut scope = data
            .values
            .into_iter()
            .map(|(key, value)| (key, owned_blade_value(value)))
            .collect::<oxblade::value::ValueMap<'a>>();
        scope.extend(
            data.html
                .into_iter()
                .map(|(key, value)| (key, BladeValue::html(value.into_string()))),
        );
        scope.insert("attributes".into(), BladeValue::object(frame.attributes.clone()));
        for (name, html) in &frame.island_markup {
            scope.insert(name.clone(), BladeValue::marked_html(html.forward_copy(budget)?));
        }
        scope.insert("this".into(), BladeValue::object(CurrentComponent));
        scope.insert("__livewire".into(), BladeValue::object(CurrentComponent));
        Ok(scope)
    })
}

fn tag_name(name: &str, props: &mut Props) -> oxblade::error::Result<String> {
    let name = if name == "dynamic-component" {
        props
            .shift_remove("is")
            .and_then(|value| value.as_str().map(str::to_owned))
            .ok_or_else(|| blade_error("Oxwire dynamic components require a registered name"))?
    } else {
        name.to_owned()
    };
    crate::finder::normalize(&name).ok_or_else(|| blade_error("invalid Oxwire component name"))
}

fn tag_slots(
    slots: oxblade::render::components::Slots<'_, '_>,
    paired: bool,
) -> oxblade::error::Result<TagSlots> {
    let mut captured = Vec::new();
    for name in slots.named_names() {
        if name == "default" {
            return Err(blade_error("Oxwire named slots cannot use the default name"));
        }
        if !valid_slot_name(name) {
            return Err(blade_error("Oxwire named slots require a valid name"));
        }
        // Oxblade renders each body against the shared budget before replacing
        // an earlier capture of the same name, as Livewire's slot map does.
        if let Some(content) = slots.marked(name)? {
            captured.push((name.to_owned(), content));
        }
    }

    // Livewire's paired closing tag assigns the entire output buffer to
    // "default", even if empty. A self-closing tag never makes that assignment.
    if paired {
        captured.push(("default".into(), slots.default_marked()?));
    }
    Ok(captured)
}

/// PHP's default `trim()` strips only space, tab, LF, CR, NUL and vertical
/// tab. Rust's `str::trim` also strips Unicode whitespace such as NBSP.
fn php_trim(text: &str) -> &str {
    text.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\0' | '\x0B'))
}

enum TagMarkup {
    Host(String),
    Component(MarkedHtml),
}

fn render_tag(
    name: &str,
    mut props: Props,
    slots: TagSlots,
    template_attributes: bool,
    forwarded: BTreeSet<String>,
    request: &RequestContext<'_>,
) -> oxblade::error::Result<TagMarkup> {
    let valid = |prop: &String| {
        valid_mount_prop_name(prop) && (name != "dynamic-component" || !prop.eq_ignore_ascii_case("is"))
    };
    if !forwarded.iter().all(valid) || (!template_attributes && !props.keys().all(valid)) {
        return Err(inline::reject_attribute_name());
    }
    let name = tag_name(name, &mut props)?;
    inline::tag(name, props, slots, template_attributes, forwarded, request)
}

// Oxblade merges named and forwarded attributes before calling us. Track
// the forwarded names so they can be validated as mount props after the merge.
pub(crate) const OXWIRE_PREFIX: &str = "oxwire";
const FORWARDED_ATTRIBUTE_PREFIX: &str = "oxwire-forwarded-attributes-";
// The component attribute grammar stops at `(`. Only a precompiled spread
// can add one of these names to a mount. They never reach the child view.
const SPREAD_NAMES_PREFIX: &str = "oxwire-forwarded-attributes-(";
const SPREAD_COUNT_ATTR: &str = "oxwire-forwarded-attributes-count";
const SPREAD_COUNT_DATA: &str = "oxwire_forwarded_attributes_count";
const SPREAD_CAPTURE_METHOD: &str = "oxwireCaptureSpread";

// A bound attribute survives in Blade's component data with its original
// type. A forwarded bag only supplies AttributeValues, so it cannot produce
// this record even if it supplies the same attribute name.
#[derive(Debug)]
struct SpreadCount(usize);

#[derive(Debug)]
struct CapturedSpread(AttributeBag);

impl BladeObject<'_> for SpreadCount {
    fn type_name(&self) -> &'static str {
        "Oxwire spread count"
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn display(&self) -> oxblade::error::Result<String> {
        Ok(String::new())
    }
}

impl BladeObject<'_> for CapturedSpread {
    fn type_name(&self) -> &'static str {
        "Oxwire captured spread"
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

fn captured<'v, T: 'static>(value: &'v BladeValue<'_>) -> Option<&'v T> {
    let BladeValue::Object(object) = value else {
        return None;
    };
    object.as_any()?.downcast_ref()
}

fn capture_spread_method() -> AttributeBagMethod {
    AttributeBagMethod::new(
        SPREAD_CAPTURE_METHOD,
        Signature::new(vec![TypeDesc::Int], TypeDesc::Any),
        |bag, args, _| {
            let [BladeValue::Int(index)] = args else {
                return Err(inline::reject_attribute_name());
            };
            // Oxblade calls this registration only after extracting its
            // native bag by type. Never dispatch a callback on a view object.
            let mut names = oxblade::attributes::Attributes::new();
            for (position, name) in bag.all().keys().enumerate() {
                if !valid_mount_prop_name(name) {
                    return Err(inline::reject_attribute_name());
                }
                names.insert(position.to_string(), AttributeValue::Text(name.clone()));
            }
            let mut bag = bag.clone();
            bag.offset_set(
                format!("{SPREAD_NAMES_PREFIX}{index}"),
                AttributeValue::Array(names),
            );
            Ok(BladeValue::object(CapturedSpread(bag)))
        },
    )
}

fn is_oxwire_tag(name: &str) -> bool {
    name.strip_prefix(OXWIRE_PREFIX)
        .is_some_and(|suffix| suffix.starts_with('-'))
}

fn mark_template_attributes(source: &str, context: PrecompilerContext<'_>) -> String {
    use oxblade::{
        ast::{ComponentAttrKind, NodeKind},
        lexer::{Mode, TokenKind},
        span::FileId,
    };

    let file = FileId(0);
    let mut table = DirectiveTable::new();
    for (namespace, prefix) in context.tag_namespaces() {
        if let Ok(registration) = TagNamespace::new(namespace, prefix) {
            table.register_tag_namespace(registration);
        }
    }
    let lexed = oxblade::lexer::lex(file, source, &table, Mode::Template);
    let mut marked = source.to_owned();
    for mut token in lexed.tokens.into_iter().rev() {
        let TokenKind::Tag(tag) = &mut token.kind else {
            continue;
        };
        if tag.name == "oxwire-slot" {
            let at = token.span.start as usize + if tag.closing { 2 } else { 1 };
            marked.replace_range(at..tag.attributes.start as usize, "x-slot");
            continue;
        }
        if tag.closing || !is_oxwire_tag(&tag.name) {
            continue;
        }
        // Parse just this opener with the same attribute grammar as Oxblade.
        tag.self_closing = true;
        let attributes_start = tag.attributes.start as usize;
        let parsed = oxblade::parser::parse_tokens(file, source, &[token], Vec::new());
        if !parsed.errors.is_empty() {
            continue;
        }
        let [node] = &parsed.template.nodes[..] else {
            continue;
        };
        let NodeKind::Component(component) = &node.kind else {
            continue;
        };
        let spreads = component
            .attributes
            .iter()
            .rev()
            .filter_map(|attr| match &attr.kind {
                ComponentAttrKind::Bound { name, value } if name == "attributes" => Some((attr, value)),
                ComponentAttrKind::Spread(expr) => Some((attr, expr)),
                _ => None,
            })
            .map(|(attr, expr)| Some((attr, expr.span.slice(source)?)))
            .collect::<Option<Vec<_>>>();
        let Some(spreads) = spreads else { continue };
        for (index, (attr, expr)) in spreads.iter().enumerate() {
            // An ordinary object can implement the same method name, but it
            // cannot return our opaque capture with a substituted bag.
            let wrapped =
                format!("{{{{ oxwire::captured_spread(({expr}).{SPREAD_CAPTURE_METHOD}({index})) }}}}");
            marked.replace_range(attr.span.start as usize..attr.span.end as usize, &wrapped);
        }
        let count = spreads.len();
        // Insert even for zero spreads. Template directive expansions bypass
        // this precompiler, so an absent record must not mean zero.
        marked.insert_str(
            attributes_start,
            &format!(r#" :{SPREAD_COUNT_ATTR}="oxwire::spread_count({count})" "#),
        );
    }
    marked
}

fn mount_tag_attributes(
    attributes: &AttributeBag,
    spread_count: Option<usize>,
) -> oxblade::error::Result<(Props, BTreeSet<String>)> {
    let mut props = Props::new();
    let mut forwarded = BTreeSet::new();
    let mut records = 0;
    for (name, value) in attributes.all() {
        let Some(count) = spread_count else {
            props.insert(name.clone(), attribute(value));
            continue;
        };
        if name == SPREAD_COUNT_ATTR {
            continue;
        }
        let Some(index) = name.strip_prefix(SPREAD_NAMES_PREFIX) else {
            props.insert(name.clone(), attribute(value));
            continue;
        };
        if !index
            .parse::<usize>()
            .is_ok_and(|number| number < count && index == number.to_string())
        {
            return Err(inline::reject_attribute_name());
        }
        records += 1;
        let AttributeValue::Array(names) = value else {
            return Err(inline::reject_attribute_name());
        };
        for name in names.values() {
            let AttributeValue::Text(name) = name else {
                return Err(inline::reject_attribute_name());
            };
            if !valid_mount_prop_name(name) {
                return Err(inline::reject_attribute_name());
            }
            forwarded.insert(name.clone());
        }
    }
    if spread_count.is_some_and(|count| count != records) {
        return Err(unproven_spreads());
    }
    Ok((props, forwarded))
}

fn unproven_spreads() -> BladeError {
    const MESSAGE: &str = "missing Oxwire mount attribute provenance";
    tracing::error!(MESSAGE);
    inline::reject_render_input(MESSAGE)
}

fn blade_value(value: &BladeValue<'_>) -> oxblade::error::Result<Value> {
    Ok(match value {
        BladeValue::Null => Value::Null,
        BladeValue::Bool(b) => json!(b),
        BladeValue::Int(i) => json!(i),
        BladeValue::Float(f) => json!(f),
        BladeValue::Str(s) | BladeValue::Html(s) => json!(s),
        BladeValue::Json(v) => (*v).clone(),
        BladeValue::List(items) => Value::Array(
            items
                .iter()
                .map(blade_value)
                .collect::<oxblade::error::Result<_>>()?,
        ),
        BladeValue::Map(map) => Value::Object(
            map.iter()
                .map(|(key, value)| Ok((key.to_owned(), blade_value(value)?)))
                .collect::<oxblade::error::Result<_>>()?,
        ),
        _ => return Err(blade_error("Oxwire props must be JSON values")),
    })
}

#[derive(Debug)]
struct CurrentComponent;

impl<'a> oxblade::value::Object<'a> for CurrentComponent {
    fn type_name(&self) -> &'static str {
        "OxwireComponent"
    }

    fn field(&self, name: &str) -> Option<BladeValue<'a>> {
        FRAME
            .try_with(|frame| {
                let mut frame = frame.borrow_mut();
                let values = frame.computed.as_mut()?;
                if let Some(value) = values.fields.get(name) {
                    return Some(owned_blade_value(value.clone()));
                }
                if let Some(value) = values.context.get(name) {
                    return Some(owned_blade_value(value.clone()));
                }
                if !values.state.contains(name) {
                    return None;
                }
                match values.read(name) {
                    Ok(value) => Some(owned_blade_value(value)),
                    Err(error) => {
                        // Object::field is infallible. Preserve the original error
                        // and fail the whole render once control comes back to us.
                        values.error.get_or_insert(error);
                        Some(BladeValue::Null)
                    }
                }
            })
            .ok()
            .flatten()
    }
}

pub(super) fn owned_blade_value<'a>(value: Value) -> BladeValue<'a> {
    match value {
        Value::Null => BladeValue::Null,
        Value::Bool(value) => BladeValue::Bool(value),
        Value::Number(value) => value
            .as_i64()
            .map(BladeValue::Int)
            .or_else(|| value.as_f64().map(BladeValue::Float))
            .unwrap_or(BladeValue::Null),
        Value::String(value) => BladeValue::string(value),
        Value::Array(values) => BladeValue::List(values.into_iter().map(owned_blade_value).collect()),
        Value::Object(values) => BladeValue::Map(
            values
                .into_iter()
                .map(|(key, value)| (key, owned_blade_value(value)))
                .collect(),
        ),
    }
}

fn attribute(value: &AttributeValue) -> Value {
    match value {
        AttributeValue::Null => Value::Null,
        AttributeValue::Bool(b) => json!(b),
        AttributeValue::Integer(i) => json!(i),
        AttributeValue::Float(f) => json!(f),
        AttributeValue::Text(s)
        | AttributeValue::Html(s)
        | AttributeValue::Stringable(s)
        | AttributeValue::Escapable { text: s, .. } => json!(s),
        AttributeValue::Prepended(value) => attribute(value),
        AttributeValue::Array(values) => Value::Object(
            values
                .iter()
                .map(|(name, value)| (name.clone(), attribute(value)))
                .collect(),
        ),
        _ => Value::Null,
    }
}

fn morph_instrumentation() -> StructuralInstrumentation {
    StructuralInstrumentation::new(oxblade::region::Registration::new("oxwire.morph", "1"))
        .markers("<!--[if BLOCK]><![endif]-->", "<!--[if ENDBLOCK]><![endif]-->")
}

pub(crate) fn extensions(
    mut builder: BladeExtensions,
    config: &laravel::config::Config,
    tag_namespaces: &[TagNamespace],
) -> oxblade::error::Result<BladeExtensions> {
    // CurrentComponent is a request-local receiver rather than owned
    // view data. Bind it through Oxblade's service layer in the active frame.
    builder = builder.prepare_source(|source| {
        FRAME
            .try_with(|frame| {
                let frame = frame.borrow();
                let source = if source == include_str!("../assets/views/component.blade.html") {
                    frame.inline.as_deref().unwrap_or(source)
                } else {
                    source
                };
                if frame.computed.is_some() || frame.checking_island {
                    // Rebind the native top-level bag as a lexical view
                    // variable. Ordinary includes inherit lexical bindings
                    // but do not inherit the adapter's top-level native map.
                    format!("@inject(this: OxwireComponent)@let(attributes = attributes ?? None){source}")
                } else {
                    source.to_owned()
                }
            })
            .unwrap_or_else(|_| source.to_owned())
    });
    builder = builder
        .structural_instrumentation(morph_instrumentation())?
        .attribute_bag_method(wire_attribute::registration())?
        .attribute_bag_method(capture_spread_method())?;
    builder = directives::register(builder)?;
    builder = crate::islands::register(builder)?.directive_fn("oxwireSelectedRegion", |_, _, cx| {
        inline::selected_region(cx.request())
    })?;
    let view_path = &config.section::<OxwireConfig>().view_path;
    for entry in inventory::iter::<Registration> {
        builder = builder.region_view(
            entry
                .view
                .map_or_else(|| format!("{view_path}.{}", entry.name), str::to_owned),
        );
    }
    let default_namespace = TagNamespace::new(OXWIRE_PREFIX, OXWIRE_PREFIX)?;
    for registration in std::iter::once(default_namespace).chain(tag_namespaces.iter().cloned()) {
        builder = builder.with_tag_namespace(registration);
    }
    let style_options = config.section::<OxwireConfig>().clone();
    let markers = style_options.inject_morph_markers;
    builder = builder.precompiler_with_context(mark_template_attributes);
    let pagination_theme = style_options.pagination_theme;
    let script_options = style_options.clone();
    let script_config_options = style_options.clone();
    builder
        .service(
            "OxwireComponent",
            Arc::new(|_| {
                if FRAME
                    .try_with(|frame| frame.borrow().computed.is_some())
                    .unwrap_or_default()
                {
                    Ok(BladeValue::object(CurrentComponent))
                } else {
                    Err(blade_error("no active Oxwire component view"))
                }
            }),
        )
        .helper(
            "oxwire::spread_count",
            Arc::new(|args| {
                let [BladeValue::Int(count)] = args else {
                    return Err(unproven_spreads());
                };
                let count = usize::try_from(*count).map_err(|_| unproven_spreads())?;
                Ok(BladeValue::object(SpreadCount(count)))
            }),
        )
        .helper(
            "oxwire::captured_spread",
            Arc::new(|args| {
                let [value] = args else {
                    return Err(unproven_spreads());
                };
                let spread = captured::<CapturedSpread>(value).ok_or_else(unproven_spreads)?;
                Ok(BladeValue::object(spread.0.clone()))
            }),
        )
        .helper(
            "oxwire::temporary_url",
            Arc::new(|args| {
                let [value] = args else {
                    return Err(blade_error("expected one temporary upload"));
                };
                let json = oxblade::encode::json(value, None, None)
                    .map_err(|_| blade_error("invalid temporary upload"))?;
                crate::upload::view_preview_url(&json)
                    .map(BladeValue::string)
                    .map_err(|_| blade_error("temporary upload is not previewable"))
            }),
        )
        .helper(
            "oxwireAttributes",
            Arc::new(|args| {
                let defaults = match args {
                    [] => Props::new(),
                    [value] => attribute_default_values(value)?,
                    _ => return Err(blade_error("expected at most one map of attribute defaults")),
                };
                let defaults = attribute_defaults(&defaults)?;
                FRAME
                    .try_with(|frame| {
                        let frame = frame.borrow();
                        if frame.computed.is_none() {
                            return Err(blade_error("oxwireAttributes requires a component view"));
                        }
                        frame
                            .attributes
                            .invoke(defaults.all())
                            .map(BladeValue::html)
                            .map_err(|error| BladeError::new(ErrorKind::Render, error.to_string(), None))
                    })
                    .map_err(|_| blade_error("oxwireAttributes requires a component view"))?
            }),
        )
        .helper(
            "oxwirePaginationView",
            Arc::new(move |args| match args {
                [] | [BladeValue::Bool(false)] => Ok(BladeValue::string(pagination_theme.view(false))),
                [BladeValue::Bool(true)] => Ok(BladeValue::string(pagination_theme.view(true))),
                _ => Err(blade_error("expected a boolean for simple pagination")),
            }),
        )
        .helper(
            "oxwirePaginationLabel",
            Arc::new(|args| {
                let [value] = args else {
                    return Err(blade_error("expected one pagination label"));
                };
                // Tailwind uses Blade's escaped echo in aria-label, unlike
                // the trusted @lang used for the visible previous/next text.
                if value.as_str().is_some() || value.is_trusted_html() {
                    return value.display().map(BladeValue::string);
                }
                Err(blade_error("pagination label must be text"))
            }),
        )
        .helper(
            "oxwirePaginationOptions",
            Arc::new(|args| {
                let [name, cursor, scroll] = args else {
                    return Err(blade_error("invalid Oxwire pagination view arguments"));
                };
                crate::pagination::link_options(
                    name.as_str(),
                    matches!(cursor, BladeValue::Bool(true)),
                    scroll.as_str(),
                    !matches!(scroll, BladeValue::Bool(false)),
                )
                .map(owned_blade_value)
                .map_err(|_| blade_error("invalid Oxwire paginator name"))
            }),
        )
        .helper(
            "oxwireCursor",
            Arc::new(|args| {
                let [value] = args else {
                    return Err(blade_error("expected a paginator cursor"));
                };
                let cursor = value
                    .as_str()
                    .ok_or_else(|| blade_error("pagination cursor must be text"))?;
                if !cursor
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                {
                    return Err(blade_error("invalid Oxwire paginator cursor"));
                }
                Ok(BladeValue::string(cursor.to_owned()))
            }),
        )
        .component_prefix_with_options(
            OXWIRE_PREFIX,
            PrefixComponentOptions::new()
                .preserve_slots(true)
                .preserve_closing_newline(markers),
            move |_, name, context, output| {
                let opener = context.opener();
                if opener.is_some_and(|tag| tag.is_dynamic()) {
                    return Err(blade_error("Blade <x-dynamic-component> cannot mount Oxwire components. Use <oxwire:dynamic-component> instead."));
                }
                // Rust invocations have no template opener. Treat their props
                // like the @oxwire directive, without HTML attributes or a body.
                let template_attributes = opener.is_some_and(|tag| {
                    is_oxwire_tag(tag.name())
                        && (tag.namespace().is_some()
                            || tag.source_name().starts_with("x-")
                            || tag.source_name().starts_with("x:"))
                });
                let paired = opener.is_some_and(|tag| !tag.self_closing());
                let spread_count = if template_attributes {
                    Some(
                        context
                            .data()
                            .get(SPREAD_COUNT_DATA)
                            .and_then(captured::<SpreadCount>)
                            .ok_or_else(unproven_spreads)?
                            .0,
                    )
                } else {
                    None
                };
                let (props, forwarded) = mount_tag_attributes(context.attributes(), spread_count)?;
                if name == "layout-slot" {
                    let name = props
                        .get("name")
                        .and_then(|value| value.as_str().map(str::to_owned))
                        .filter(|name| !name.is_empty())
                        .ok_or_else(|| blade_error("Oxwire layout slots require a name"))?;
                    let content = context.slots().default_marked()?;
                    FRAME
                        .try_with(|frame| {
                            if let Some(slots) = &mut frame.borrow_mut().layout_slots {
                                slots.insert(name, content);
                            }
                        })
                        .map_err(|_| blade_error("Oxwire layout slots require a component view"))?;
                    return Ok(PrefixComponentRender::Direct);
                }
                if context.plain_text() {
                    return Err(blade_error("Oxwire mounts require HTML views"));
                }
                let slots = tag_slots(context.slots(), paired)?;
                let html = render_tag(
                    name,
                    props,
                    slots,
                    template_attributes,
                    forwarded,
                    context.request(),
                )?;
                match html {
                    TagMarkup::Host(html) => output.raw(&html)?,
                    TagMarkup::Component(html) => output.write_marked(html)?,
                }
                Ok(PrefixComponentRender::Direct)
            },
        )
        .directive_fn("oxwire", |args, output, context| {
            let name = args.string(0)?;
            let props = match args.values().get(1) {
                None => Props::new(),
                Some(value) => match blade_value(value)? {
                    Value::Object(props) => props,
                    _ => return Err(blade_error(INVALID_DIRECTIVE_PROPS)),
                },
            };
            match render_tag(
                name,
                props,
                TagSlots::new(),
                false,
                BTreeSet::new(),
                context.request(),
            )? {
                TagMarkup::Host(html) => output.raw(&html),
                TagMarkup::Component(html) => output.write_marked(html),
            }
        })?
        .directive_fn("oxwireStyles", move |args, output, _| {
            let options = parse_script_options(args, false)?;

            FRAME
                .try_with(|frame| {
                    let mut frame = frame.borrow_mut();
                    if frame.page && !std::mem::replace(&mut frame.styles, true) {
                        output.raw(&assets::styles_with_nonce(&style_options, options.nonce))?;
                    }
                    Ok(())
                })
                .map_err(|_| blade_error("Oxwire assets must render inside the web middleware"))?
        })?
        .directive_fn("oxwireScripts", move |args, output, _| {
            output.raw(&script_directive(
                &script_options,
                Scripts::Tag,
                parse_script_options(args, true)?,
            )?)
        })?
        .directive_fn("oxwireScriptConfig", move |args, output, _| {
            output.raw(&script_directive(
                &script_config_options,
                Scripts::Config,
                parse_script_options(args, false)?,
            )?)
        })?
        .block_directive_fn_lazy("script", "endscript", |args, body, output, context| {
            capture(Kind::Script, args, body, output, context)
        })?
        .block_directive_fn_lazy("assets", "endassets", |args, body, output, context| {
            capture(Kind::Asset, args, body, output, context)
        })
}

fn capture(
    kind: Kind,
    args: DirectiveArgs<'_, '_>,
    body: oxblade::extend::Body<'_>,
    output: &mut oxblade::extend::DirectiveOutput<'_>,
    context: &DirectiveContext<'_, '_>,
) -> oxblade::error::Result<()> {
    if crate::runtime::in_lifecycle() {
        return Err(blade_error(
            "Oxwire effects cannot render inside a lifecycle hook",
        ));
    }
    let key = match args.values() {
        [] => None,
        [_] => Some(args.string(0)?),
        _ => {
            return Err(blade_error(
                "Oxwire script and asset blocks accept at most one key",
            ));
        }
    };
    // Livewire 4.4.11's SupportScriptsAndAssets heredocs leave four literal
    // spaces before each generated <?php. At the opener those bytes precede
    // ob_start() and belong to the enclosing output. At the closer they
    // precede ob_get_clean() and belong to the effect, after any end marker.
    // Oxblade already handles the newline consumed by each closing PHP tag.
    const BEFORE_CAPTURE_TAG: &str = "    ";
    FRAME.try_with(|frame| {
        let mut frame = frame.borrow_mut();
        if frame.capturing_effect || frame.placeholder {
            return Err(blade_error("Oxwire effect bodies cannot contain nested effects, and placeholders cannot capture effects"));
        }
        if matches!(kind, Kind::Script) && frame.computed.is_none() {
            return Err(blade_error("@script must be rendered inside an Oxwire component"));
        }
        frame.capturing_effect = true;
        Ok(())
    }).map_err(|_| blade_error("Oxwire effects must render in its web middleware"))??;
    let html = output.raw(BEFORE_CAPTURE_TAG).and_then(|()| body.render_marked());
    FRAME.with(|frame| frame.borrow_mut().capturing_effect = false);
    let html = html?;
    // The effect is a separate transport, not template input. Finalize it with
    // the same Blade budget and also charge the emitted bytes to Oxwire.
    let budget = context
        .request()
        .budget
        .as_ref()
        .ok_or_else(|| blade_error("Oxwire Blade request requires a budget"))?;
    let mut html = String::from_utf8(finalize_bytes(html, budget)?)
        .map_err(|_| blade_error("Oxwire effect body is not UTF-8"))?;
    budget.charge_output(BEFORE_CAPTURE_TAG.len())?;
    html.push_str(BEFORE_CAPTURE_TAG);
    FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            // Block captures are not counted in the rendered document bytes.
            frame
                .budget
                .charge(html.len().saturating_add(key.map_or(0, str::len)))
                .map_err(|_| blade_error("Oxwire request output limit exceeded"))?;
            // The component memo scopes scripts to an instance. A site key
            // stays the same across instances so assets can be shared.
            let key = key.map_or_else(|| context.site().key().to_owned(), Capture::explicit_key);
            if matches!(kind, Kind::Script) || frame.budget.effects.claim_asset(&key)? {
                frame.captures.push(Capture::new(kind, key, &html));
            }
            Ok(())
        })
        .map_err(|_| blade_error("Oxwire effects must render in its web middleware"))?
}

fn parse_script_options<'r>(
    args: DirectiveArgs<'r, '_>,
    script: bool,
) -> oxblade::error::Result<ScriptOptions<'r>> {
    let mut options = ScriptOptions::default();
    let mut legacy_url = None;
    for (name, value) in args.iter_labeled() {
        let value = value
            .as_str()
            .ok_or_else(|| blade_error("Oxwire asset options must be text"))?;
        match name {
            Some("nonce") if options.nonce.is_none() => options.nonce = Some(value),
            Some("url") if script && options.url.is_none() && assets::valid_script_url(value) => {
                options.url = Some(value)
            }
            Some("asset_url") if script && legacy_url.is_none() && assets::valid_script_url(value) => {
                legacy_url = Some(value)
            }
            _ => return Err(blade_error("invalid Oxwire asset directive option")),
        }
    }
    options.url = options.url.or(legacy_url);
    Ok(options)
}

fn script_directive(
    config: &OxwireConfig,
    mode: Scripts,
    options: ScriptOptions<'_>,
) -> oxblade::error::Result<String> {
    FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            if frame.page && !std::mem::replace(&mut frame.scripts, true) {
                let path = frame.update_path().map_err(|_| blade_error(NO_UPDATE_URL))?;
                Ok(assets::scripts_with_options(
                    config,
                    &frame.origin,
                    path,
                    &frame.token,
                    mode,
                    &options,
                ))
            } else {
                Ok(String::new())
            }
        })
        .map_err(|_| blade_error("Oxwire assets must render inside the web middleware"))?
}

type Kids = BTreeMap<String, ChildDescriptor>;
type Hints = BTreeMap<String, ChildHint>;

pub(crate) struct Render<'a> {
    pub runtime: &'a Runtime,
    pub budget: Arc<Budget>,
    pub request: &'a Arc<crate::guard::RequestHead>,
    pub security_request: Option<&'a Arc<Request>>,
    pub security_context: Option<&'a laravel::context::Context>,
}

impl Render<'_> {
    pub(crate) async fn resume_mount(
        &self,
        instance: &mut dyn Instance,
        cx: &mut Cx,
        props: &mut Props,
    ) -> Result<()> {
        self.budget.next_mount().ok_or_else(|| protocol(Error::Limit))?;
        instance.mount(cx, props).await?;
        Ok(())
    }

    pub(crate) fn cx(&self, memo: &Memo, registration: &Registration) -> Cx {
        let request = Request::from_http(axum::http::Request::from_parts(
            self.request.parts.clone(),
            Body::empty(),
        ));
        let is_update = self.runtime.config.is_update_route(&request);
        let mut cx = Cx::new(request, format!("{}/{}", memo.origin, memo.path), is_update);
        cx.input_limits = self.runtime.config.payload;
        cx.request_budget = Some(self.budget.clone());
        cx.reactive_roots = registration.reactive;
        cx.validation_uploads = !registration.uploads.is_empty();
        cx.session_instance = memo.id.clone();
        cx.without_url_pagination = registration.without_url_pagination;
        cx.max_download_bytes = self.runtime.config.max_download_bytes;
        cx.render_on_redirect = self.runtime.config.render_on_redirect;
        cx.persisted = self.runtime.keys().ok().map(crate::SnapshotKeys::persisted);
        if let Ok(zone) = jiff::tz::TimeZone::get(&self.runtime.config.timezone) {
            cx.date_timezone = zone;
        }
        cx.computed_state = ComputedState::new(
            memo.id.clone(),
            memo.name.clone(),
            (registration.computed)(),
            cx.persisted.clone(),
        );
        cx
    }

    async fn prepare_mount(
        &self,
        mut item: Mount,
        page: &Memo,
        parent: Option<ParentLink>,
        parent_state: Option<&Value>,
    ) -> Result<(Mounted, Box<dyn Instance>)> {
        let registration = self
            .runtime
            .component(&item.name)
            .ok_or_else(|| laravel::abort_with(500, format!("unknown Oxwire component {}", item.name)))?;
        inline::validate_mount_props(
            self.runtime,
            Some(registration),
            &item.props,
            item.template_attributes,
            &item.forwarded,
        )?;
        let mut memo = Memo {
            id: random_id(20),
            release: self.runtime.release(&item.name, registration),
            name: item.name,
            parent,
            path: page.path.clone(),
            method: page.method.clone(),
            origin: page.origin.clone(),
            route: page.route.clone(),
            locale: current_locale(),
            ..Default::default()
        };
        for key in [SIGNED_UPDATE_PATH, SIGNED_UPDATE_PARAMS] {
            if let Some(value) = page.extra.get(key) {
                memo.extra.insert(key.into(), value.clone());
            }
        }
        let mut cx = self.cx(&memo, registration);
        cx.page_mount = item.page.is_some();
        let lazy = lazy_mode(&mut item.props, item.page, registration.lazy);
        #[cfg(feature = "testing")]
        let lazy = lazy.filter(|_| {
            self.request
                .parts
                .extensions
                .get::<crate::test::Eager>()
                .is_none()
        });
        if item.template_attributes
            && let Some(reference) = item.props.shift_remove("wire:ref")
        {
            memo.extra.insert("ref".into(), reference);
        }
        if item.template_attributes
            && memo.parent.is_some()
            && let Some(inner) = self
                .runtime
                .mount_layout(registration)
                .and_then(|layout| layout.modelable)
            && let Some((directive, outer)) = model_attribute(&item.props)
        {
            let (directive, outer) = (directive.to_owned(), outer.to_owned());
            let value = get_outer(parent_state, &outer);
            item.props.insert(inner.into(), value);
            memo.bindings.insert(outer.clone(), json!(inner));
            memo.extra
                .insert("bindingsDirectives".into(), json!({ (outer): directive }));
        }
        let generated = if item.template_attributes {
            nested_listeners(&mut item.props)
        } else {
            Props::new()
        };
        if !generated.is_empty() {
            memo.extra
                .insert("generatedAttributes".into(), Value::Object(generated));
        }
        let source = self.security_request.map_or(
            crate::guard::GuardSource::Head(self.request),
            crate::guard::GuardSource::Captured,
        );
        crate::guard::scoped(self.security_context, async {
            self.runtime
                .guard(
                    registration,
                    crate::guard::GuardInput {
                        source,
                        memo: &memo,
                        data: &item.props,
                        signed: false,
                    },
                )
                .await?;
            memo.bind = self.runtime.bind_mount(source).await?;
            Ok::<(), laravel::Error>(())
        })
        .await?;
        if registration.guard.is_some() {
            memo.extra.insert("guard".into(), Value::Bool(true));
        }
        let mut instance = (registration.new)();
        let placeholder = if let Some((defer, isolated)) = lazy {
            let params = Props::from_iter([
                ("props".into(), Value::Object(item.props.clone())),
                ("page".into(), json!(cx.page_mount)),
            ]);
            let container = self
                .runtime
                .keys()?
                .sign_lazy(&memo.id, &memo.name, &params)
                .map_err(protocol)?;
            let argument = STANDARD.encode(container);
            let expression = format!("$wire.__lazyLoad('{argument}')");
            memo.extra.insert("lazyLoaded".into(), json!(false));
            memo.extra.insert("lazyIsolated".into(), json!(isolated));
            instance.apply_mount_props(&cx, &item.props)?;
            cx.skip_render();
            let params = item.props.clone();
            let known = instance.state()?;
            item.props.retain(|name, _| {
                known.get(name).is_none() && !(registration.mount_args)().contains(&name.as_str())
            });
            Some((defer, expression, params))
        } else {
            instance.mount(&mut cx, &mut item.props).await?;
            None
        };
        memo.props = registration
            .reactive
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        if placeholder.is_some() {
            cx.reactive_values = reactive_values(instance.as_ref(), &memo.props)?;
        }
        if item.template_attributes {
            item.props.retain(|name, _| !item.forwarded.contains(name));
            if placeholder.is_some() && !item.forwarded.is_empty() {
                memo.extra
                    .insert("forwardedMountProps".into(), json!(item.forwarded));
            }
            keep_scalar_attributes(&mut memo, &mut cx, item.props);
        } else if placeholder.is_some() {
            // The lazy container keeps mount values, not permission to turn
            // any unclaimed values into attributes on the second request.
            memo.extra.insert("mountPropsOnly".into(), Value::Bool(true));
        }
        set_slots(&mut memo, &item.slots);
        Ok((
            Mounted {
                registration,
                memo,
                cx,
                placeholder,
                slots: item.slots,
                key: item.key,
            },
            instance,
        ))
    }

    async fn finish_mount(
        &self,
        mounted: Mounted,
        mut view: ComponentView,
        mut children: inline::Children,
        blade_budget: &RenderBudget,
    ) -> Result<(
        MarkedHtml,
        inline::RenderedChild,
        LayoutSlots,
        crate::component::PagePresentation,
    )> {
        let Mounted {
            registration,
            mut memo,
            mut cx,
            key,
            placeholder,
            slots,
        } = mounted;
        let lazy = placeholder.is_some();
        let html = view.html.html().as_str();
        self.budget
            .effects
            .component(view.captures, &mut memo, &mut cx.effects)?;
        children.replace_kids(&mut memo);
        finish_slots(&mut memo, &mut cx, children.fragments);
        if cx.skip_render {
            persist_slots(&mut memo, slots, blade_budget)?;
        }
        let tag = root_tag(html).map_err(protocol)?.to_owned();
        let mut html = update_html(html, &memo.id, &memo.name).map_err(protocol)?;
        if view.ran_view {
            view.instance.hook(Lifecycle::Rendered(&html), &mut cx).await?;
            html = generated_attributes(html, &memo)?;
        }
        dehydrate(registration, view.instance.as_mut(), &mut cx, &mut memo, !lazy).await?;
        self.budget.record_history_cache(&cx);
        if !cx.is_update()
            && let Some(target) = &cx.effects.redirect
        {
            return Err(laravel::Error::new(302, MountRedirect(target.clone())));
        }
        let modules = crate::modules::sources(self.runtime, &memo.name, registration);
        crate::modules::effects(&mut cx, modules, !lazy, true);
        self.budget
            .module(&memo.name, modules[0], !cx.is_update() || !lazy)?;
        let data = view.instance.dehydrate()?;
        let snapshot = self
            .runtime
            .keys()?
            .sign(&memo, &children.hints, &data)
            .map_err(protocol)?;
        let markup = wrap_mount(&html, &snapshot, &memo, cx.effects(), key.as_deref())?;
        let markup = insert_root_markup(view.html, markup, blade_budget)?;
        self.budget.charge(markup.html().as_str().len())?;
        #[cfg(feature = "testing")]
        if memo.parent.is_none()
            && let Some(probe) = self.request.parts.extensions.get::<crate::test::Probe>()
        {
            probe.finish(&memo, view.instance, &cx);
        }
        Ok((
            markup,
            inline::RenderedChild {
                registration: self
                    .runtime
                    .static_component(&memo.name)
                    .is_none()
                    .then(|| registration.name.to_owned()),
                descriptor: ChildDescriptor {
                    id: memo.id,
                    name: memo.name,
                    tag,
                },
            },
            view.slots,
            cx.view_presentation,
        ))
    }

    async fn finish_updated_view(
        &self,
        mut view: ComponentView,
        cx: &mut Cx,
        memo: &mut Memo,
        mut children: inline::Children,
        blade_budget: &RenderBudget,
    ) -> Result<(Option<String>, Hints, Box<dyn Instance>)> {
        self.budget
            .effects
            .component(view.captures, memo, &mut cx.effects)?;
        children.replace_kids(memo);
        finish_slots(memo, cx, children.fragments);
        let html = update_html(view.html.html().as_str(), &memo.id, &memo.name).map_err(protocol)?;
        view.instance.hook(Lifecycle::Rendered(&html), cx).await?;
        let html = generated_attributes(html, memo)?;
        let html = finalize(insert_root_markup(view.html, html, blade_budget)?, blade_budget)?;
        self.budget.charge(html.len())?;
        Ok((Some(html), children.hints, view.instance))
    }

    fn skipped_update(
        &self,
        instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &mut Memo,
        retained: &Kids,
    ) -> Result<(Option<String>, Hints, Box<dyn Instance>)> {
        if let Some(html) = cx.replacement_html.take() {
            let html = update_html(&html, &memo.id, &memo.name).map_err(protocol)?;
            self.budget.charge(html.len())?;
            memo.kids.clear();
            Ok((Some(html), Hints::new(), instance))
        } else {
            // Skipping HTML does not let the unsigned hint map delete authenticated children.
            let hints = retained
                .iter()
                .map(|(key, child)| (key.clone(), ChildHint(child.tag.clone(), child.id.clone())))
                .collect();
            Ok((None, hints, instance))
        }
    }

    async fn finish_update(
        &self,
        registration: &Registration,
        instance: &mut dyn Instance,
        cx: &mut Cx,
        memo: &mut Memo,
        send_listeners: bool,
    ) -> Result<()> {
        dehydrate(registration, instance, cx, memo, send_listeners).await?;
        crate::modules::effects(
            cx,
            crate::modules::sources(self.runtime, &memo.name, registration),
            send_listeners,
            false,
        );
        let modules = self.budget.take_modules()?;
        if !modules.is_empty() {
            cx.effects.extra.insert(
                "childScriptModules".into(),
                Value::Array(
                    modules
                        .into_iter()
                        .map(|(name, hash)| json!({ "name": name, "hash": hash }))
                        .collect(),
                ),
            );
        }
        Ok(())
    }

    fn placeholder(
        &self,
        registration: &Registration,
        instance: &dyn Instance,
        memo: &Memo,
        params: &Props,
        request: &RequestContext<'_>,
    ) -> Result<MarkedHtml> {
        let budget = inline::request_budget(request)?;
        let explicit = crate::runtime::user_callback(registration.placeholder)?;
        if crate::runtime::user_callback(registration.has_placeholder)? || explicit != "<div></div>" {
            return clean_html(explicit, budget);
        }

        let mut frame = Frame::new(self.budget.clone(), memo.origin.clone(), String::new(), false);
        frame.placeholder = true;
        let view = if let Some(inline) = self
            .runtime
            .prepared_source(&memo.name)
            .and_then(|view| view.placeholder.clone())
        {
            let mut data = crate::runtime::user_callback(|| instance.view_fields())??;
            data.insert("params".into(), Value::Object(params.clone()));
            frame.inline = Some(inline);
            laravel::view::view("oxwire-inline::component", data)
        } else if let Some(name) = &self.runtime.config.component_placeholder {
            laravel::view::view(name.clone(), ())
        } else {
            return clean_html(explicit, budget);
        };
        let attributes = component_attributes(memo);
        let native = native_values(&attributes, &LayoutSlots::new(), budget)?;
        let (rendered, frame) = sync_scoped(frame, || {
            crate::runtime::user_callback(|| inline::render_marked(&view, request, native))?
        });
        if !frame.captures.is_empty() {
            return Err(laravel::abort_with(
                500,
                "Oxwire placeholders cannot mount components or capture effects",
            ));
        }
        rendered
    }

    async fn prepare_component_view(mut instance: Box<dyn Instance>, cx: &mut Cx) -> Result<PreparedView> {
        let fields = instance.view_fields()?;
        let data = instance.view_data(cx, fields.clone()).await?;
        let selection = cx.selected_view.take();
        instance.hook(Lifecycle::Rendering, cx).await?;
        Ok(PreparedView {
            selection,
            data,
            fields,
            instance,
        })
    }

    fn render_values(
        instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &Memo,
        fields: Props,
    ) -> Result<RenderValues> {
        Ok(RenderValues {
            instance,
            state: std::mem::take(&mut cx.computed_state),
            fields,
            context: Props::from_iter([
                ("id".into(), json!(memo.id)),
                ("name".into(), json!(memo.name)),
                ("page_url".into(), json!(cx.page_url())),
                (
                    "attributes".into(),
                    memo.extra.get("attributes").cloned().unwrap_or_else(|| json!({})),
                ),
                (
                    "slot".into(),
                    json!(
                        memo.extra
                            .get("oxwireSlot")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                    ),
                ),
                ("errors".into(), crate::component::action_value(cx.errors())?),
            ]),
            error: None,
        })
    }

    fn park_island_cx(&self, frame: &mut Frame, cx: &mut Cx, memo: &Memo, registration: &Registration) {
        frame.island_cx = Some(Box::new(std::mem::replace(cx, self.cx(memo, registration))));
    }

    fn registered_inline_source(&self, registration: &Registration, memo: &Memo) -> Result<Option<Arc<str>>> {
        if let Some(source) = self.runtime.prepared_source(&memo.name) {
            Ok(Some(Arc::clone(&source.view)))
        } else {
            registration
                .files
                .first()
                .map(|(_, source)| std::str::from_utf8(source))
                .transpose()
                .map_err(|error| laravel::Error::new(500, error))
                .map(|source| source.map(Arc::from))
        }
    }

    fn view_sync(
        &self,
        registration: &Registration,
        inputs: ViewInputs<'_>,
        cx: &mut Cx,
        memo: &mut Memo,
        resolved: Option<&mut crate::islands::Resolved>,
        render: impl FnOnce(&View, Frame, &Memo) -> (Result<MarkedHtml>, Frame),
    ) -> Result<ComponentView> {
        let ViewInputs {
            selection,
            mut data,
            values,
            slots,
            blade_budget,
        } = inputs;
        let island_view_defaults = selection
            .as_ref()
            .map(|view| view.data.clone())
            .unwrap_or_default();
        let (name, inline) = if let Some(mut selection) = selection {
            selection.data.extend(data);
            data = selection.data;
            cx.view_presentation = selection.presentation;
            match selection.source {
                crate::component::RenderSource::Named(name) => (name, None),
                crate::component::RenderSource::Inline { identity, blade } => (
                    "oxwire-inline::component".to_owned(),
                    Some(crate::view_sources::inline(&identity, "view", &blade)),
                ),
            }
        } else {
            let inline = self.registered_inline_source(registration, memo)?;
            let name = if inline.is_some() {
                "oxwire-inline::component".to_owned()
            } else {
                registration.view.map_or_else(
                    || format!("{}.{}", self.runtime.config.view_path, registration.name),
                    str::to_owned,
                )
            };
            (name, inline)
        };
        data.extend_values(cx.view_attributes.clone());
        data.insert("errors".into(), crate::component::action_value(cx.errors())?);
        #[cfg(feature = "testing")]
        if memo.parent.is_none()
            && let Some(probe) = self.request.parts.extensions.get::<crate::test::Probe>()
        {
            probe.view(memo, &name, &Value::Object(data.values.clone()));
        }
        let attributes = component_attributes(memo);
        let markup = component_markup(memo, slots, blade_budget)?;
        let view = component_template(name, data);
        let mut frame = Frame::new(self.budget.clone(), memo.origin.clone(), String::new(), false);
        frame.inline = inline;
        frame.islands.component_id.clone_from(&memo.id);
        frame.islands.mounting = cx.island_mount;
        frame.island_view_defaults = Some(island_view_defaults);
        frame.islands.known = crate::islands::Inline::visited(memo).map_err(protocol)?;
        frame.island_markup = markup;
        frame.attributes = attributes;
        frame.computed = Some(values);
        frame.binding = Some(directives::BindingPolicy::new(registration, cx));
        frame.layout_slots = (cx.page_mount).then(LayoutSlots::new);
        self.park_island_cx(&mut frame, cx, memo, registration);
        let (rendered, mut frame) = render(&view, frame, memo);
        frame.restore_island_cx(cx)?;
        self.budget.check_limits()?;
        let mut values = frame.computed.ok_or_else(|| protocol(Error::Dehydrate))?;
        if let Some(error) = values.error.take() {
            return Err(error);
        }
        let html = rendered?;
        frame
            .islands
            .finish(memo, self.runtime.keys()?, &self.runtime.islands, resolved)
            .map_err(protocol)?;
        cx.computed_state = values.state;
        Ok(ComponentView {
            ran_view: true,
            html,
            instance: values.instance,
            slots: frame.layout_slots.unwrap_or_default(),
            captures: frame.captures,
        })
    }
}

struct Mounted {
    registration: &'static Registration,
    memo: Memo,
    cx: Cx,
    placeholder: Option<(bool, String, Props)>,
    slots: TagSlots,
    key: Option<String>,
}

struct PreparedView {
    selection: Option<crate::RenderView>,
    data: ComponentViewData,
    fields: Props,
    instance: Box<dyn Instance>,
}

struct ViewInputs<'a> {
    slots: &'a TagSlots,
    blade_budget: &'a RenderBudget,
    selection: Option<crate::RenderView>,
    data: ComponentViewData,
    values: RenderValues,
}

struct ComponentView {
    ran_view: bool,
    html: MarkedHtml,
    instance: Box<dyn Instance>,
    slots: LayoutSlots,
    captures: Captures,
}

fn component_template(name: String, data: ComponentViewData) -> View {
    data.html
        .into_iter()
        .fold(laravel::view::view(name, data.values), |view, (key, html)| {
            view.with_html(key, html)
        })
}

fn native_values<'a>(
    attributes: &AttributeBag,
    markup: &LayoutSlots,
    budget: &RenderBudget,
) -> Result<BladeValues<'a>> {
    let mut values = BladeValues::new();
    values.insert("attributes".into(), BladeValue::object(attributes.clone()));
    for (name, html) in markup {
        values.insert(
            name.clone(),
            BladeValue::marked_html(html.forward_copy(budget).map_err(marked_failure)?),
        );
    }
    Ok(values)
}

fn marked_failure(error: BladeError) -> laravel::Error {
    inline::blade_failure(laravel::Error::new(500, error))
}

fn clean_html(html: impl Into<String>, budget: &RenderBudget) -> Result<MarkedHtml> {
    let mut writer = MarkedResponse::new(budget);
    writer
        .write_html(&BladeHtml::new(html.into()))
        .map_err(marked_failure)?;
    Ok(writer.into_marked_html())
}

fn finalize_bytes(html: MarkedHtml, budget: &RenderBudget) -> oxblade::error::Result<Vec<u8>> {
    let mut writer = MarkedResponse::new(budget);
    writer.write_marked(html)?;
    Ok(writer.into_response().into_response_bytes())
}

fn finalize(html: MarkedHtml, budget: &RenderBudget) -> Result<String> {
    String::from_utf8(finalize_bytes(html, budget).map_err(marked_failure)?)
        .map_err(|error| laravel::Error::new(500, error))
}

// The wire protocol only inserts attributes after the root name. Perform
// the same splice on the opaque carrier without rewriting any marker sites.
fn insert_root_markup(html: MarkedHtml, spliced: String, budget: &RenderBudget) -> Result<MarkedHtml> {
    let clean = html.html().as_str();
    let tag = root_tag(clean).map_err(protocol)?;
    let at = tag.as_ptr() as usize - clean.as_ptr() as usize + tag.len();
    let end = spliced.len() - (clean.len() - at);
    debug_assert_eq!(&clean[..at], &spliced[..at]);
    debug_assert_eq!(&clean[at..], &spliced[end..]);
    html.with_html_inserted(at, &BladeHtml::new(spliced[at..end].to_owned()), budget)
        .map_err(marked_failure)
}

fn component_attributes(memo: &Memo) -> AttributeBag {
    memo.extra
        .get("attributes")
        .and_then(Value::as_object)
        .map(scalar_attributes)
        .unwrap_or_default()
}

fn component_markup(memo: &Memo, captured: &TagSlots, budget: &RenderBudget) -> Result<LayoutSlots> {
    let mut markup = LayoutSlots::new();
    if let Some(slots) = memo.extra.get("slots").and_then(Value::as_array) {
        for entry in slots {
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| valid_slot_name(name))
                .ok_or_else(|| protocol(Error::Snapshot))?;
            let content = match captured.iter().find(|(slot, _)| slot == name) {
                Some((_, html)) => Some(html.forward_copy(budget).map_err(marked_failure)?),
                None => None,
            };
            let fragment = slot_fragment(
                name,
                &memo.id,
                memo.parent.as_ref().map(|link| link.0.as_str()),
                content,
                budget,
            )?;
            let binding = if name == "default" {
                "slot".into()
            } else {
                format!("slot_{}", name.replace('-', "_"))
            };
            markup.insert(binding, fragment);
        }
    }
    Ok(markup)
}

// Layout delivery trims the component like Livewire. A native slot
// capture trims the carrier and moves its sites together, so no response
// bytes have to be finalized and turned back into template data.
fn trim_page_markup(markup: MarkedHtml, request: &RequestContext<'_>) -> Result<MarkedHtml> {
    use oxblade::{engine::Environment, extend::StructuralRender, loader::MemoryLoader};

    let clean = markup.html().as_str();
    if php_trim(clean) == clean {
        return Ok(markup);
    }
    if !request
        .extension::<StructuralRender>()
        .is_some_and(StructuralRender::__adapter_writes_markers)
    {
        return clean_html(php_trim(clean), inline::request_budget(request)?);
    }
    static TRIM: OnceLock<oxblade::error::Result<Environment<MemoryLoader>>> = OnceLock::new();
    let env = TRIM
        .get_or_init(|| {
            Ok(Environment::builder(
                MemoryLoader::new().view("page", "<x-layouttrim-trim>{{ content }}</x-layouttrim-trim>"),
            )
            .structural_instrumentation(morph_instrumentation())?
            .component_prefix("layouttrim", |_, _, cx, out| {
                out.write_marked(cx.slots().default_marked()?)?;
                Ok(PrefixComponentRender::Direct)
            })
            .build())
        })
        .as_ref()
        .map_err(|error| marked_failure(error.clone()))?;
    let data = BladeValues::from([("content".into(), BladeValue::marked_html(markup))]);
    env.render_marked_layers("page", [data], request, None)
        .map_err(marked_failure)
}

fn layout_view(
    options: &FullPage,
    config: &OxwireConfig,
    presentation: crate::component::PagePresentation,
    markup: MarkedHtml,
    slots: LayoutSlots,
    budget: &RenderBudget,
) -> Result<View> {
    let layout = presentation
        .layout
        .or_else(|| options.layout.clone())
        .unwrap_or_else(|| config.component_layout.clone());
    let slot = presentation.slot.as_deref().unwrap_or(&options.slot);
    let mut data = Props::new();
    for layer in presentation.data {
        let layer = serde_json::to_value(layer).map_err(|error| laravel::Error::new(500, error))?;
        let Value::Object(layer) = layer else {
            return Err(laravel::abort(500));
        };
        for (key, value) in layer {
            data.entry(key).or_insert(value);
        }
    }
    data.entry("title")
        .or_insert_with(|| json!(options.title.as_deref().unwrap_or_default()));
    let markup = Html::raw(finalize(markup, budget)?);
    if presentation.extends {
        data.insert("oxwire_page_layout".into(), json!(layout));
        data.insert("oxwire_page_section".into(), json!(slot));
        return Ok(
            laravel::view::view("oxwire-inline::page-section", data).with_html("oxwire_page_markup", markup)
        );
    }
    let mut view = laravel::view::view(layout, data);
    for (name, content) in slots {
        // Laravel closes named layout slots with trim(), unlike mount slots.
        let content = finalize(content, budget)?;
        view = view.with_html(name, Html::raw(php_trim(&content).to_owned()));
    }
    Ok(view.with_html(slot, markup))
}

fn set_slots(memo: &mut Memo, slots: &TagSlots) {
    if slots.is_empty() {
        memo.extra.remove("slots");
        return;
    }
    let entries = slots.iter().map(|(name, _)| {
        json!({"name":name, "componentId":memo.id, "parentId":memo.parent.as_ref().map(|link| &link.0)})
    }).collect::<Vec<_>>();
    memo.extra.insert("slots".into(), json!(entries));
}

const MAX_MARKED_SLOT_BYTES: usize = 16 * 1024 * 1024;
const MAX_ENCODED_SLOT_BYTES: usize = MAX_MARKED_SLOT_BYTES.div_ceil(3) * 4;

fn persist_slots(memo: &mut Memo, slots: TagSlots, budget: &RenderBudget) -> Result<()> {
    if let Some(entries) = memo.extra.get_mut("slots").and_then(Value::as_array_mut) {
        for (entry, (_, html)) in entries.iter_mut().zip(slots) {
            let bytes = html.to_bytes();
            if bytes.len() > MAX_MARKED_SLOT_BYTES {
                return Err(protocol(Error::Limit));
            }
            budget.charge_work(bytes.len()).map_err(marked_failure)?;
            let encoded = STANDARD.encode(bytes);
            budget.charge_output(encoded.len()).map_err(marked_failure)?;
            entry["marked"] = json!(encoded);
        }
    }
    Ok(())
}

// The caller may only supply an already authenticated snapshot. In
// particular, the unsigned child hint map never supplies slot content.
pub(crate) fn restore_slots(snapshot: &crate::VerifiedSnapshot, budget: &RenderBudget) -> Result<TagSlots> {
    let mut restored = TagSlots::new();
    if let Some(entries) = snapshot.memo().extra.get("slots").and_then(Value::as_array) {
        for entry in entries {
            let Some(content) = entry.get("marked") else {
                if entry.get("content").is_some() {
                    return Err(protocol(Error::Snapshot));
                }
                continue;
            };
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| valid_slot_name(name))
                .ok_or_else(|| protocol(Error::Snapshot))?;
            let encoded = content.as_str().ok_or_else(|| protocol(Error::Snapshot))?;
            if encoded.len() > MAX_ENCODED_SLOT_BYTES {
                return Err(protocol(Error::Limit));
            }
            budget.charge_work(encoded.len()).map_err(marked_failure)?;
            let bytes = STANDARD.decode(encoded).map_err(|_| protocol(Error::Snapshot))?;
            if bytes.len() > MAX_MARKED_SLOT_BYTES {
                return Err(protocol(Error::Limit));
            }
            let html = MarkedHtml::from_trusted_bytes(&bytes, budget)
                .map_err(marked_failure)?
                .ok_or_else(|| protocol(Error::Snapshot))?;
            restored.push((name.to_owned(), html));
        }
    }
    Ok(restored)
}

fn wrap_mount(
    html: &str,
    snapshot: &str,
    memo: &Memo,
    effects: &Effects,
    key: Option<&str>,
) -> Result<String> {
    let mut effects = serde_json::to_string(effects).map_err(|_| protocol(Error::Dehydrate))?;
    if effects == "{}" {
        effects = "[]".into();
    }
    let markup =
        splice_root(html, &[("wire:snapshot", snapshot), ("wire:effects", &effects)]).map_err(protocol)?;
    // Use the same HTML key on the first mount and the subsequent stub.
    match memo.parent.as_ref().map(|link| link.1.as_str()).or(key) {
        Some(key) => splice_root(&markup, &[("wire:key", key)]).map_err(protocol),
        None => Ok(markup),
    }
}

async fn dehydrate(
    registration: &Registration,
    instance: &mut dyn Instance,
    cx: &mut Cx,
    memo: &mut Memo,
    send_listeners: bool,
) -> Result<()> {
    dehydrate_hooks(instance, cx).await?;
    if cx.skip_render {
        // Actions can compute persisted values even when no view was rendered.
        cx.computed_state.flush().await?;
    }
    if cx.reactive_values != reactive_values(instance, &memo.props)? {
        return Err(laravel::abort_with(
            500,
            "Cannot mutate a reactive Oxwire property",
        ));
    }
    if send_listeners {
        cx.effects.listeners = instance.listener_names()?;
    }
    let js = crate::runtime::user_callback(|| instance.client_js())??;
    if !js.is_empty() {
        cx.effects.extra.insert("js".into(), Value::Object(js));
    }
    let methods = (registration.methods)();
    for (key, select) in [
        (
            "async",
            (|s: &crate::__adapter::MethodSpec| s.asynchronous) as fn(&crate::__adapter::MethodSpec) -> bool,
        ),
        ("json", |s| s.json),
    ] {
        let names: Vec<_> = methods
            .iter()
            .filter(|spec| select(spec))
            .map(|spec| spec.name)
            .collect();
        if !names.is_empty() {
            memo.extra.insert(key.into(), json!(names));
        }
    }
    if registration.isolate {
        memo.extra.insert("isolate".into(), Value::Bool(true));
    }
    memo.errors = cx.snapshot_errors(instance.wire_properties())?;
    memo.locale = current_locale();
    Ok(())
}

// Livewire v4.4.11, SupportNestedComponentListeners (MIT). These are
// server-authored Blade expressions and subsequently authenticated by the memo.
fn nested_listeners(props: &mut Props) -> Props {
    let mut generated = Props::new();
    props.retain(|key, value| {
        let Some(event) = key.strip_prefix('@') else {
            return true;
        };
        if let Some(action) = value.as_str() {
            generated.insert(format!("x-on:{event}"), json!(format!("$wire.$parent.{action}")));
        }
        false
    });
    generated
}

fn generated_attributes(html: String, memo: &Memo) -> Result<String> {
    // Livewire v4.4.11, ComponentHookRegistry::proxyCallToHooks and
    // LivewireServiceProvider::bootFeatures (MIT). Every render callback sees
    // the same HTML, so the last callback that replaces it wins. Modeling
    // runs before nested listeners, then WireRef. The memo is unchanged.
    let mut replacement = None;
    if let Some((outer, inner)) = memo.bindings.iter().next()
        && let Some(inner) = inner.as_str()
        && let Some(directive) = memo
            .extra
            .get("bindingsDirectives")
            .and_then(|map| map.get(outer))
            .and_then(Value::as_str)
    {
        replacement = Some(
            splice_root(
                &html,
                &[
                    (directive, &format!("$parent.{outer}")),
                    ("x-modelable", &format!("$wire.{inner}")),
                ],
            )
            .map_err(protocol)?,
        );
    }
    if let Some(attributes) = memo.extra.get("generatedAttributes").and_then(Value::as_object) {
        let attributes: Vec<_> = attributes
            .iter()
            .filter_map(|(name, value)| Some((name.as_str(), value.as_str()?)))
            .collect();
        if !attributes.is_empty() {
            replacement = Some(splice_root(&html, &attributes).map_err(protocol)?);
        }
    }
    if let Some(reference) = memo.extra.get("ref").and_then(Value::as_str)
        && !reference.is_empty()
        && reference != "0"
    {
        replacement = Some(splice_root(&html, &[("wire:ref", reference)]).map_err(protocol)?);
    }
    Ok(replacement.unwrap_or(html))
}

// Livewire v4.4.11, SupportWireModelingNestedComponents (MIT).
fn model_attribute(props: &Props) -> Option<(&str, &str)> {
    props.iter().find_map(|(name, value)| {
        let suffix = name.strip_prefix("wire:model")?;
        (suffix.is_empty() || suffix.starts_with('.')).then_some(())?;
        let path = value.as_str()?;
        let parsed = crate::Path::parse(path).ok()?;
        parsed
            .segments()
            .iter()
            .all(|segment| segment.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .then_some((name.as_str(), path))
    })
}

fn get_outer(state: Option<&Value>, path: &str) -> Value {
    let mut value = state.unwrap_or(&Value::Null);
    for field in path.split('.') {
        value = match value {
            Value::Array(values) => field.parse::<usize>().ok().and_then(|index| values.get(index)),
            _ => value.get(field),
        }
        .unwrap_or(&Value::Null);
    }
    value.clone()
}

pub(crate) fn reactive_values(instance: &dyn Instance, fields: &[String]) -> Result<Props> {
    fields
        .iter()
        .map(|field| {
            let path = crate::Path::parse(field).map_err(|error| protocol(error.into()))?;
            let value = instance.get(&path).map_err(|error| protocol(error.into()))?;
            Ok((field.clone(), value))
        })
        .collect()
}

// Livewire v4.4.11, SupportLifecycleHooks::dehydrate (MIT).
async fn dehydrate_hooks(instance: &mut dyn Instance, cx: &mut Cx) -> Result<()> {
    instance.hook(Lifecycle::Dehydrate, cx).await?;
    for field in instance.wire_properties() {
        if !matches!(Shape::invoke(field.shape), Shape::Skip) {
            instance
                .hook(Lifecycle::DehydrateProperty(field.name), cx)
                .await?;
        }
    }
    Ok(())
}

fn stub(child: &ChildDescriptor, key: &str) -> String {
    // All values originate in the signed child descriptor or in the server's
    // own mount key. Never copy a tag out of the unsigned client child map.
    let id = escape_attribute(&child.id);
    let name = escape_attribute(&child.name);
    let key = escape_attribute(key);
    let tag = &child.tag;
    format!("<{tag} wire:id=\"{id}\" wire:name=\"{name}\" wire:key=\"{key}\"></{tag}>")
}

fn valid_slot_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

// Livewire v4.4.11, SupportSlots::Slot and PlaceholderSlot (MIT).
fn slot_fragment(
    name: &str,
    id: &str,
    parent: Option<&str>,
    content: Option<MarkedHtml>,
    budget: &RenderBudget,
) -> Result<MarkedHtml> {
    let token = crate::session::crc32(
        name.bytes()
            .chain(id.bytes())
            .chain(parent.unwrap_or_default().bytes()),
    );
    let mode = if content.is_some() { "morph" } else { "skip" };
    let mut meta = format!("name={name}|type=slot|id={id}|token={token}|mode={mode}");
    if let Some(parent) = parent {
        meta.push_str("|parent=");
        meta.push_str(parent);
    }
    let mut writer = MarkedResponse::new(budget);
    writer
        .write_html(&BladeHtml::new(format!("<!--[if FRAGMENT:{meta}]><![endif]-->")))
        .map_err(marked_failure)?;
    if let Some(content) = content {
        writer.write_marked(content).map_err(marked_failure)?;
    }
    writer
        .write_html(&BladeHtml::new(format!(
            "<!--[if ENDFRAGMENT:{meta}]><![endif]-->"
        )))
        .map_err(marked_failure)?;
    Ok(writer.into_marked_html())
}

fn finish_slots(memo: &mut Memo, cx: &mut Cx, fragments: Vec<String>) {
    if !fragments.is_empty() {
        let fragments_out = cx
            .effects
            .extra
            .entry("slotFragments")
            .or_insert_with(|| json!([]));
        if let Some(output) = fragments_out.as_array_mut() {
            output.extend(fragments.into_iter().map(Value::String));
        }
    }
    if !cx.skip_render {
        strip_slot_content(memo);
    }
}

fn strip_slot_content(memo: &mut Memo) {
    if let Some(entries) = memo.extra.get_mut("slots").and_then(Value::as_array_mut) {
        for entry in entries.iter_mut().filter_map(Value::as_object_mut) {
            entry.shift_remove("marked");
        }
    }
}

// Evaluated maps can supply values for declared fields and mount parameters,
// but cannot supply mount controls or anything that might be emitted as markup.
fn valid_mount_prop_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        && !["key", "lazy", "defer", "oxwire-static-attributes"]
            .iter()
            .any(|reserved| name.eq_ignore_ascii_case(reserved))
        && !name.to_ascii_lowercase().starts_with(FORWARDED_ATTRIBUTE_PREFIX)
}

fn attribute_default_values(value: &BladeValue<'_>) -> oxblade::error::Result<Props> {
    let invalid_shape = || inline::reject_render_input("Oxwire attribute defaults must be a map or list");
    match value {
        BladeValue::Map(map) => map
            .iter()
            .map(|(key, value)| Ok((key.to_owned(), blade_value(value)?)))
            .collect(),
        BladeValue::Json(value) => match *value {
            Value::Object(defaults) => Ok(defaults.clone()),
            Value::Array(items) => indexed_attribute_defaults(items.is_empty()),
            _ => Err(invalid_shape()),
        },
        BladeValue::List(items) => indexed_attribute_defaults(items.is_empty()),
        _ => Err(invalid_shape()),
    }
}

fn indexed_attribute_defaults(empty: bool) -> oxblade::error::Result<Props> {
    // Every native list key is an index, which our closed name policy rejects.
    if empty {
        Ok(Props::new())
    } else {
        Err(inline::reject_attribute_name())
    }
}

// A defaults map can come from hydrated state. There is no provenance for
// its keys, so keep a closed set of names. In both pinned Livewire bundles,
// data-* includes request configuration and navigation/Alpine markers.
// Template-owned attributes still go through the ordinary Blade bag.
fn attribute_defaults(defaults: &Props) -> std::result::Result<AttributeBag, BladeError> {
    let mut names = Props::new();
    for (name, value) in defaults {
        let name = match name.to_ascii_lowercase().as_str() {
            "class" => "class",
            "id" => "id",
            "role" => "role",
            "title" => "title",
            "tabindex" => "tabindex",
            _ => return Err(inline::reject_attribute_name()),
        };
        if names.insert(name.into(), value.clone()).is_some() {
            return Err(inline::reject_attribute_name());
        }
    }
    Ok(scalar_attributes(&names))
}

fn scalar_attributes(attributes: &Props) -> AttributeBag {
    AttributeBag::new(
        attributes
            .iter()
            .filter_map(|(name, value)| {
                if name.is_empty()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
                {
                    return None;
                }
                let value = match value {
                    Value::Null => AttributeValue::Null,
                    Value::Bool(value) => AttributeValue::Bool(*value),
                    Value::String(value) => AttributeValue::Text(value.clone()),
                    Value::Number(value) => {
                        if let Some(value) = value.as_i64() {
                            AttributeValue::Integer(value)
                        } else if let Some(value) = value.as_u64() {
                            AttributeValue::Text(value.to_string())
                        } else {
                            AttributeValue::Float(value.as_f64()?)
                        }
                    }
                    _ => return None,
                };
                Some((name.clone(), value))
            })
            .collect(),
    )
}

pub(crate) fn keep_scalar_attributes(memo: &mut Memo, cx: &mut Cx, mut props: Props) {
    props.retain(|name, value| {
        if value.is_object() || value.is_array() {
            cx.view_attributes.insert(name.clone(), value.clone());
            false
        } else {
            true
        }
    });
    if props.is_empty() {
        memo.extra.shift_remove("attributes");
    } else {
        memo.extra.insert("attributes".into(), Value::Object(props));
    }
}

// Livewire v4.4.11, SupportLazyLoading::mount (MIT).
fn lazy_mode(props: &mut Props, page: Option<PageLoad>, default_lazy: bool) -> Option<(bool, bool)> {
    let lazy = props.shift_remove("lazy");
    let deferred = props.shift_remove("defer");
    let lazy_bundle = props.shift_remove("lazy.bundle");
    let defer_bundle = props.shift_remove("defer.bundle");
    let enabled = |value: &Option<Value>| match value.as_ref() {
        None | Some(Value::Null | Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(Value::Number(value)) => value.as_f64() != Some(0.0),
        Some(Value::String(value)) => !matches!(value.as_str(), "" | "0"),
        Some(Value::Array(value)) => !value.is_empty(),
        // JSON maps are the Rust representation of associative arrays.
        Some(Value::Object(value)) => !value.is_empty(),
    };
    let bundled = enabled(&lazy_bundle) || enabled(&defer_bundle);
    let load_now = matches!(page, Some(PageLoad::Defer))
        || enabled(&deferred)
        || enabled(&defer_bundle)
        || lazy.as_ref().and_then(Value::as_str) == Some("on-load")
        || lazy_bundle.as_ref().and_then(Value::as_str) == Some("on-load");
    (load_now
        || matches!(page, Some(PageLoad::Lazy))
        || enabled(&lazy)
        || bundled
        || default_lazy && lazy != Some(Value::Bool(false)))
    .then_some((load_now, !bundled))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_tag_flags_use_php_truthiness() {
        for (flag, mode) in [
            ("lazy", (false, true)),
            ("lazy.bundle", (false, false)),
            ("defer", (true, true)),
            ("defer.bundle", (true, false)),
        ] {
            for value in [
                json!(null),
                json!(false),
                json!(0),
                json!(-0.0),
                json!(""),
                json!("0"),
                json!([]),
                json!({}),
            ] {
                let mut props = Props::from_iter([(flag.into(), value.clone())]);
                assert_eq!(lazy_mode(&mut props, None, false), None, "{flag}={value}");
                assert!(props.is_empty());
            }
            for value in [
                json!(true),
                json!(-1),
                json!(0.01),
                json!("00"),
                json!("false"),
                json!([false]),
                json!({"a": 0}),
            ] {
                let mut props = Props::from_iter([(flag.into(), value.clone())]);
                assert_eq!(lazy_mode(&mut props, None, false), Some(mode), "{flag}={value}");
            }
        }

        for (flag, isolate) in [("lazy", true), ("lazy.bundle", false)] {
            let mut props = Props::from_iter([(flag.into(), json!("on-load"))]);
            assert_eq!(lazy_mode(&mut props, None, false), Some((true, isolate)));
        }

        let mut props = Props::from_iter([("lazy".into(), json!(0))]);
        assert_eq!(lazy_mode(&mut props, None, true), Some((false, true)));
        let mut props = Props::from_iter([("lazy".into(), json!(false))]);
        assert_eq!(lazy_mode(&mut props, None, true), None);
    }

    #[test]
    fn attribute_defaults_reject_active_names_and_encode_passive_values()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        for name in [
            "onClick",
            "wire:click",
            "x-data",
            "href",
            "srcdoc",
            "data-invalid name",
            "data-label",
            "aria-hidden",
            // data-* strings in Livewire 4.4.11 dist/livewire.js and
            // dist/livewire.csp.js, including client-written markers.
            "data-csrf",
            "DATA-UPDATE-URI",
            "data-module-url",
            "data-livewire-style",
            "data-no-progress-bar",
            "data-navigate-once",
            "data-navigate-track",
            "data-navigate-popover-open",
            "data-livewire-navigate-transition",
            "data-scroll-id",
            "data-scroll-x",
            "data-scroll-y",
            "data-teleport-template",
            "data-teleport-target",
            "data-has-alpine-state",
            "data-id",
            "data-loading",
            "data-current",
        ] {
            let defaults = Props::from_iter([(name.into(), json!("value"))]);
            assert!(attribute_defaults(&defaults).is_err(), "{name}");
        }
        let defaults = Props::from_iter([("title".into(), json!("quote \" and <tag>"))]);
        let defaults = attribute_defaults(&defaults)?;
        let html = AttributeBag::default().invoke(defaults.all())?;
        assert_eq!(html.as_str(), "title=\"quote &quot; and &lt;tag&gt;\"");
        Ok(())
    }

    #[test]
    fn generated_root_attributes_follow_livewire_render_hook_order() -> Result<()> {
        let render =
            |memo: &Memo| generated_attributes("<section data-origin=\"view\"></section>".into(), memo);
        let mut memo = Memo::default();
        memo.bindings.insert("draft".into(), json!("value"));
        memo.extra
            .insert("bindingsDirectives".into(), json!({"draft": "wire:model"}));

        let model = render(&memo)?;
        assert!(model.contains("wire:model=\"$parent.draft\" x-modelable=\"$wire.value\""));
        memo.extra
            .insert("generatedAttributes".into(), json!({"x-on:saved": "save"}));
        let listener = "<section x-on:saved=\"save\" data-origin=\"view\"></section>";
        assert_eq!(render(&memo)?, listener);

        memo.extra.insert("ref".into(), json!("editor"));
        assert_eq!(
            render(&memo)?,
            "<section wire:ref=\"editor\" data-origin=\"view\"></section>"
        );
        memo.extra.insert("ref".into(), json!("0"));
        assert_eq!(render(&memo)?, listener);
        Ok(())
    }
}

#[cfg(test)]
mod marked_slot_tests {
    use super::*;
    use oxblade::engine::Limits;

    fn signed_slot(bytes: &[u8]) -> crate::VerifiedSnapshot {
        let mut memo = Memo {
            id: "child".into(),
            name: "test-child".into(),
            ..Memo::default()
        };
        memo.extra.insert(
            "slots".into(),
            json!([{"name":"default", "marked": STANDARD.encode(bytes)}]),
        );
        let keys = crate::SnapshotKeys::new(b"0123456789abcdef0123456789abcdef", &[]).unwrap();
        let snapshot = keys
            .sign(&memo, &Default::default(), &Default::default())
            .unwrap();
        keys.verify(&snapshot).unwrap()
    }

    #[test]
    fn oversized_slot_record_is_413_even_inside_a_valid_snapshot() {
        let snapshot = signed_slot(&vec![0; MAX_MARKED_SLOT_BYTES + 1]);
        let error = restore_slots(&snapshot, &RenderBudget::new(Limits::default()))
            .err()
            .unwrap();
        assert_eq!(error.status().as_u16(), 413);
    }

    #[test]
    fn copying_and_restoring_slots_spend_the_same_allowance() {
        let source = RenderBudget::new(Limits::default());
        let html = clean_html("<b>slot</b>", &source).unwrap();
        let snapshot = signed_slot(&html.to_bytes());
        let budget = RenderBudget::new(Limits::default().with_output(21));
        let restored = restore_slots(&snapshot, &budget).unwrap();
        assert_eq!(restored[0].1.html().as_str(), "<b>slot</b>");
        assert!(html.forward_copy(&budget).is_err());
    }
}
