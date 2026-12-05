use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use axum::{
    body::{Body, to_bytes},
    http::request::Parts,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use laravel::{
    http::{Middleware, Next, Request, Response, StatusCode, header},
    session::Session,
    view::{Html, View},
};
use oxblade::engine::RequestContext;
use oxblade::{
    attributes::AttributeValue,
    error::{Error as BladeError, ErrorKind},
    extend::{DirectiveArgs, DirectiveContext, PrefixComponentRender},
    value::Value as BladeValue,
};
use oxblade_laravel::{BladeExtensions, CaptureRenderRecipe, RecordedView, RenderRecipe};

#[cfg(feature = "spike-inline")]
pub(crate) mod inline;
mod replay;
use rand::distr::{Alphanumeric, SampleString as _};
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;

use crate::{
    ChildDescriptor, ChildHint, Component, Cx, Effects, Error, Lifecycle, Memo, OxwireConfig, ParentLink,
    Result,
    assets::{self, Scripts},
    blade_effects::{self, Capture, Captures, EffectsBuffer, Kind},
    component::{Instance, Props, Registration, protocol},
    computed::{ComputedState, RenderValues},
    escape_attribute, mount_html,
    provider::Runtime,
    root_tag,
    routes::RouteIdentity,
    splice_root, update_html,
};

tokio::task_local! { static FRAME: RefCell<Frame>; }

/// Return a Blade page that embeds Oxwire tags.
///
/// Use this in place of Laravel's ordinary view helper so Oxwire can render
/// prepared children before the layout reads its stacks.
///
/// ```
/// # fn example() {
/// let page = oxwire::view("dashboard", ());
/// # let _ = page;
/// # }
/// ```
pub fn view(name: impl Into<String>, data: impl laravel::view::IntoViewData) -> RecordedView {
    recorded_view(laravel::view::view(name, data))
}

/// Return an existing Laravel view as an Oxwire Blade page.
///
/// ```
/// # fn example() {
/// use laravel::view::{Html, view};
/// let page = view("dashboard", ()).with_html("header", Html::raw("<h1>Dashboard</h1>"));
/// let _ = oxwire::recorded_view(page);
/// # }
/// ```
pub fn recorded_view(view: View) -> RecordedView {
    let mut request = axum::http::Request::new(Body::empty());
    if let Ok(Some(marker)) = FRAME.try_with(|frame| frame.borrow().recipe_marker.clone()) {
        request.extensions_mut().insert(marker);
    }
    RecordedView::new(view, &Request::from_http(request))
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
    #[must_use]
    pub fn layout(mut self, layout: impl Into<String>) -> Self {
        self.layout = Some(layout.into());
        self
    }

    /// Override the title, available as `title` in the layout.
    #[must_use]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Place the component in a layout slot other than the default `slot`.
    #[must_use]
    pub fn slot(mut self, name: impl Into<String>) -> Self {
        self.slot = name.into();
        self
    }

    /// Wait for the page placeholder to intersect the viewport before mounting.
    #[must_use]
    pub fn lazy(mut self) -> Self {
        self.load = PageLoad::Lazy;
        self
    }

    /// Mount this page after the browser initializes its placeholder.
    #[must_use]
    pub fn defer(mut self) -> Self {
        self.load = PageLoad::Defer;
        self
    }

    /// Make a handler for a route in the application's web middleware group.
    ///
    /// Mount receives same-named route parameters. Use `#[route_model]` on a
    /// mount parameter to resolve the named parameter with Laravel's model binder.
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
            capture_security(&request.into_http());
            FRAME
                .try_with(|frame| {
                    frame.borrow_mut().full_page = Some(FullPage {
                        name,
                        layout,
                        title,
                        slot,
                        load,
                    });
                    Html::raw("")
                })
                .map_err(|_| laravel::abort_with(500, "Oxwire pages must use the web middleware"))
        }
    }
}

struct FullPage {
    name: String,
    layout: Option<String>,
    title: Option<String>,
    slot: String,
    load: PageLoad,
}

type LayoutSlots = BTreeMap<String, String>;

#[derive(Clone)]
pub(crate) struct PageRender(pub Arc<Runtime>);

impl Middleware for PageRender {
    async fn handle(&self, mut request: Request, next: Next) -> Result<Response> {
        if self.0.config.is_update_route(&request) {
            return Ok(next.run(request).await);
        }
        let marker = CaptureRenderRecipe::install(&mut request)?;
        let facts = PageFacts::from_request(&request);
        let token = request
            .extension::<Session>()
            .map_or_else(String::new, Session::token);
        let request = request.into_http();
        let parts = clone_parts(&request);
        let runtime = &self.0;
        let budget = Arc::new(Budget::new(&runtime.config));
        let mut frame = Frame::new(budget.clone(), facts.origin.clone(), token, true);
        frame.capture_security = runtime.capture_security;
        frame.recipe_marker = Some(marker.clone());

        let (mut response, mut frame) = scoped(frame, next.run(Request::from_http(request))).await;
        if budget.exceeded.load(Ordering::Relaxed) {
            return Err(protocol(Error::Limit));
        }
        if (frame.pending.is_empty() && frame.full_page.is_none() && frame.captures.is_empty())
            || !is_html_page(&response)
        {
            return Ok(response);
        }
        if response.headers().contains_key(header::CONTENT_ENCODING) {
            return Err(laravel::abort(500));
        }

        let has_tags = frame.pending.iter().any(|tag| tag.address.is_some());
        let recipe = if has_tags && frame.full_page.is_none() {
            marker.take(&mut response).await?
        } else {
            None
        };
        if has_tags && recipe.is_none() && frame.full_page.is_none() {
            const MISSING_RECIPE: &str = "Oxwire Blade pages with component tags must return oxwire::view(...) for shared layout stacks";
            if cfg!(debug_assertions) {
                return Err(laravel::abort_with(500, MISSING_RECIPE));
            }
            tracing::warn!("{MISSING_RECIPE}");
        }
        #[cfg(feature = "spike-inline")]
        let inline = inline::enabled();
        #[cfg(not(feature = "spike-inline"))]
        let inline = false;
        let discover = (!inline && frame.full_page.is_some()) || recipe.is_some();
        budget.discover.store(discover, Ordering::Relaxed);

        let (mut head, body) = response.into_http().into_parts();
        let data = to_bytes(body, runtime.config.max_output_bytes)
            .await
            .map_err(|_| protocol(Error::Limit))?;
        let html = String::from_utf8(data.to_vec()).map_err(|_| laravel::abort(500))?;
        let route = facts.route.ok_or_else(|| laravel::abort(404))?;
        let memo = Memo {
            path: facts.path,
            method: facts.method,
            origin: facts.origin,
            route: Some(serde_json::to_value(route).map_err(|_| protocol(Error::Dehydrate))?),
            locale: current_locale(),
            ..Default::default()
        };
        let security_request = frame.security_request.take();
        let render = Render {
            runtime,
            budget: budget.clone(),
            request: &parts,
            security_request: security_request.as_ref(),
            security_context: None,
        };
        let rendered = render
            .page_document(html, frame, &memo, recipe, runtime.clone())
            .await;
        let history_cache = &budget.disable_history_cache;
        let (mut html, frame, rendered_component, budget) = match rendered {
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
        let mut page_assets = Map::new();
        budget.drain_assets(&mut html, &mut page_assets)?;
        if let Some(head) = closing_tag(&html, "</head>") {
            let markup = page_assets.values().filter_map(Value::as_str).collect::<String>();
            html.insert_str(head, &markup);
        }
        if runtime.config.inject_assets && rendered_component && closing_tag(&html, "</html>").is_some() {
            if !frame.styles
                && let Some(index) = closing_tag(&html, "</head>")
            {
                html.insert_str(index, &assets::styles(&runtime.config));
            }
            if !frame.scripts
                && let Some(index) = closing_tag(&html, "</body>")
            {
                html.insert_str(
                    index,
                    &assets::scripts(&runtime.config, &memo.origin, &frame.token, Scripts::Tag),
                );
            }
        }
        if let Some(head) = closing_tag(&html, "</head>") {
            let links = budget
                .take_modules()?
                .into_iter()
                .map(|(name, hash)| crate::modules::preload(&runtime.config.path, &memo.origin, &name, hash))
                .collect::<String>();
            html.insert_str(head, &links);
        }
        if html.len() > runtime.config.max_output_bytes {
            return Err(protocol(Error::Limit));
        }
        head.headers.remove(header::CONTENT_LENGTH);
        head.headers.remove(header::ETAG);
        let mut response = Response::from_http(axum::http::Response::from_parts(head, Body::from(html)));
        if history_cache.load(Ordering::Relaxed) {
            cache_headers(&mut response);
        }
        Ok(response)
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
    response.status() == StatusCode::OK
        && response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| {
                s.split(';')
                    .next()
                    .is_some_and(|p| p.trim().eq_ignore_ascii_case("text/html"))
            })
}

fn closing_tag(html: &str, tag: &str) -> Option<usize> {
    html.as_bytes()
        .windows(tag.len())
        .rposition(|window| window.eq_ignore_ascii_case(tag.as_bytes()))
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

pub(crate) fn capture_security(request: &axum::http::Request<Body>) {
    let _ = FRAME.try_with(|frame| {
        let mut frame = frame.borrow_mut();
        if frame.capture_security {
            frame.security_request = Some(clone_parts(request));
        }
    });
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
    nonce: String,
    effects: EffectsBuffer,
    modules: std::sync::Mutex<BTreeMap<String, u32>>,
    count: AtomicUsize,
    pub(crate) disable_history_cache: AtomicBool,
    output: AtomicUsize,
    exceeded: AtomicBool,
    limit: usize,
    max_output: usize,
    semaphore: Semaphore,
    seeds: std::sync::Mutex<BTreeMap<String, ChildSeed>>,
    discover: AtomicBool,
    prepared: replay::Tree,
}

pub(crate) struct ChildSeed {
    pub(crate) props: Props,
    pub(crate) model: Option<(String, Value)>,
}

impl Budget {
    pub(crate) fn new(config: &OxwireConfig) -> Self {
        Self {
            nonce: random_id(32),
            effects: EffectsBuffer::default(),
            limit: config.max_mounts,
            max_output: config.max_output_bytes,
            count: AtomicUsize::new(0),
            disable_history_cache: Default::default(),
            output: AtomicUsize::new(0),
            exceeded: AtomicBool::new(false),
            semaphore: Semaphore::new(config.concurrent_mounts),
            seeds: Default::default(),
            modules: Default::default(),
            discover: AtomicBool::new(false),
            prepared: Default::default(),
        }
    }

    pub(crate) fn record_history_cache(&self, cx: &Cx) {
        // Mounts can run concurrently. One component allowing history caching
        // must not make a sibling's private output cacheable.
        self.disable_history_cache
            .fetch_or(cx.disable_history_cache, Ordering::Relaxed);
    }

    fn module(&self, name: &str, entry: &Registration, include: bool) -> Result<()> {
        if include && let Some(source) = entry.modules[0] {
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

    pub(crate) fn drain_assets(&self, html: &mut String, output: &mut Map<String, Value>) -> Result<()> {
        self.effects.drain(&self.nonce, html, output)?;
        Ok(())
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
            .map_err(|_| self.exceeded.store(true, Ordering::Relaxed))
            .ok()
    }

    fn charge(&self, bytes: usize) -> Result<()> {
        self.output
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |total| {
                total.checked_add(bytes).filter(|total| *total <= self.max_output)
            })
            .map_err(|_| protocol(Error::Limit))?;
        Ok(())
    }
}

fn random_id(length: usize) -> String {
    Alphanumeric.sample_string(&mut rand::rng(), length)
}

struct Pending {
    address: Option<replay::Address>,
    original_props: Props,
    name: String,
    key: Option<String>,
    props: Props,
    slots: LayoutSlots,
    slot_children: Vec<Pending>,
    marker: String,
    page: Option<PageLoad>,
}

struct Frame {
    budget: Arc<Budget>,
    pending: Vec<Pending>,
    named_slots: LayoutSlots,
    next_slot: usize,
    styles: bool,
    scripts: bool,
    origin: String,
    token: String,
    page: bool,
    inline: Option<&'static str>,
    full_page: Option<FullPage>,
    capture_security: bool,
    security_request: Option<Parts>,
    layout_slots: Option<LayoutSlots>,
    computed: Option<RenderValues>,
    captures: Captures,
    recipe_marker: Option<CaptureRenderRecipe>,
    owner: String,
    occurrences: BTreeMap<String, usize>,
    replay: Option<replay::Session>,
    #[cfg(feature = "spike-inline")]
    inline_mount: Option<inline::FrameState>,
}

impl Frame {
    fn new(budget: Arc<Budget>, origin: String, token: String, page: bool) -> Self {
        Self {
            budget,
            pending: Vec::new(),
            named_slots: LayoutSlots::new(),
            next_slot: 0,
            styles: false,
            scripts: false,
            origin,
            token,
            page,
            inline: None,
            full_page: None,
            capture_security: false,
            security_request: None,
            layout_slots: None,
            computed: None,
            captures: Captures::new(),
            recipe_marker: None,
            owner: String::new(),
            occurrences: BTreeMap::new(),
            replay: None,
            #[cfg(feature = "spike-inline")]
            inline_mount: None,
        }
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

fn tag_slots(frame: &Frame, mut slot: String) -> oxblade::error::Result<LayoutSlots> {
    let mut slots = LayoutSlots::new();
    for (marker_and_name, content) in &frame.named_slots {
        let (marker, name) = marker_and_name
            .split_once(' ')
            .ok_or_else(|| blade_error("invalid Oxwire slot marker"))?;
        if !slot.contains(marker) {
            continue;
        }
        if slot.match_indices(marker).count() != 1 || slots.insert(name.to_owned(), content.clone()).is_some()
        {
            return Err(blade_error("duplicate Oxwire slot"));
        }
        slot = slot.replace(marker, "");
    }
    if !slot.trim().is_empty() {
        slots.insert("default".into(), slot);
    }
    Ok(slots)
}

#[cfg(feature = "testing")]
pub(crate) fn record(name: &str, props: Props, slot: String) -> oxblade::error::Result<String> {
    render_tag(name, props, slot, None, &RequestContext::default())
}

fn render_tag(
    name: &str,
    mut props: Props,
    slot: String,
    site: Option<&str>,
    request: &RequestContext<'_>,
) -> oxblade::error::Result<String> {
    let name = tag_name(name, &mut props)?;
    #[cfg(feature = "spike-inline")]
    if inline::active() {
        return inline::tag(name, props, slot, request);
    }

    let final_render = FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            let budget = frame.budget.clone();
            let track = frame.page || frame.replay.is_some() || budget.discover.load(Ordering::Relaxed);
            let address = if track {
                site.map(|site| replay::Address::next(&mut frame, site))
            } else {
                None
            };
            let mut slots = tag_slots(&frame, slot)?;
            if let Some(session) = frame.replay.clone() {
                let address =
                    address.ok_or_else(|| blade_error("Oxwire final render requires a tag site"))?;
                let mut anchors = String::new();
                for slot in slots.values_mut() {
                    blade_effects::lift(&budget.nonce, slot, &mut anchors);
                }
                return Ok((None, Some((session, address, budget, slots, anchors, props))));
            }
            let id = budget
                .next_mount()
                .ok_or_else(|| blade_error("Oxwire request mount limit exceeded"))?;
            let original_props = if track { props.clone() } else { Props::new() };
            let key = props
                .shift_remove("wire:key")
                .or_else(|| props.shift_remove("key"))
                .and_then(|value| match value {
                    Value::String(s) => Some(s),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                });
            let marker = format!("<!--oxwire:{}:{id}-->", budget.nonce);
            frame.pending.push(Pending {
                address,
                original_props,
                name: name.clone(),
                key,
                props,
                slots,
                slot_children: Vec::new(),
                marker: marker.clone(),
                page: None,
            });
            Ok((Some(marker), None))
        })
        .map_err(|_| blade_error("Oxwire tags must render in its web middleware"))??;
    match final_render {
        (Some(marker), _) => Ok(marker),
        (_, Some((session, address, budget, slots, mut anchors, props))) => {
            let (html, _) =
                replay::render_tag(&session, budget, &address, &name, Some(props), slots, request)?;
            anchors.push_str(&html);
            Ok(anchors)
        }
        _ => Err(blade_error("Oxwire tag produced no markup")),
    }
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

fn owned_blade_value<'a>(value: Value) -> BladeValue<'a> {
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

pub(crate) fn extensions(builder: BladeExtensions, config: &laravel::config::Config) -> BladeExtensions {
    // The 0.3 Laravel adapter still requires an infallible package configurator.
    // Report registration conflicts at boot, with the original Blade diagnostic.
    try_extensions(builder, config)
        .unwrap_or_else(|error| panic!("Oxwire Blade registration failed: {error}"))
}

fn try_extensions(
    mut builder: BladeExtensions,
    config: &laravel::config::Config,
) -> oxblade::error::Result<BladeExtensions> {
    // The Laravel adapter passes JSON and HTML layers only. Introduce a
    // real object binding inside Oxblade while this render's frame is active.
    builder = builder.prepare_source(|source| {
        FRAME
            .try_with(|frame| {
                let frame = frame.borrow();
                if frame.computed.is_none() {
                    return source.to_owned();
                }
                let source = if source == include_str!("../assets/views/component.blade.html") {
                    frame.inline.unwrap_or(source)
                } else {
                    source
                };
                format!("@inject(this: OxwireComponent){source}")
            })
            .unwrap_or_else(|_| source.to_owned())
    });
    let style_options = config.section::<OxwireConfig>().clone();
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
            "oxwire::temporary_url",
            Arc::new(|args| {
                let [value] = args else {
                    return Err(blade_error("expected one temporary upload"));
                };
                let json = oxblade::encode::json(value, None, None)
                    .map_err(|_| blade_error("invalid temporary upload"))?;
                let upload =
                    serde_json::from_str(&json).map_err(|_| blade_error("invalid temporary upload"))?;
                crate::temporary_url(&upload)
                    .map(BladeValue::string)
                    .map_err(|_| blade_error("temporary upload is not previewable"))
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
        .tag_namespace("oxwire", "oxwire")?
        .component_prefix("oxwire", |_, name, context, output| {
            if name == "layout-slot" {
                let name = context
                    .attributes()
                    .all()
                    .get("name")
                    .map(attribute)
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| blade_error("Oxwire layout slots require a name"))?;
                FRAME
                    .try_with(|frame| {
                        if let Some(slots) = &mut frame.borrow_mut().layout_slots {
                            slots.insert(name, context.slots().text("slot"));
                        }
                    })
                    .map_err(|_| blade_error("Oxwire layout slots require a component view"))?;
                return Ok(PrefixComponentRender::Direct);
            }
            if name == "slot" {
                let name = context
                    .attributes()
                    .all()
                    .get("name")
                    .map(attribute)
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .filter(|value| valid_slot_name(value) && value != "default")
                    .ok_or_else(|| blade_error("Oxwire named slots require a valid name"))?;
                let marker = FRAME
                    .try_with(|frame| {
                        let mut frame = frame.borrow_mut();
                        let marker = format!("<!--oxwire-slot:{}:{}-->", frame.budget.nonce, frame.next_slot);
                        frame.next_slot += 1;
                        frame
                            .named_slots
                            .insert(format!("{marker} {name}"), context.slots().text("slot"));
                        marker
                    })
                    .map_err(|_| blade_error("Oxwire slots require a component view"))?;
                output.raw(&marker)?;
                return Ok(PrefixComponentRender::Direct);
            }
            let props = context
                .attributes()
                .all()
                .iter()
                .map(|(name, value)| (name.clone(), attribute(value)))
                .collect();
            let site = context.site().ok_or_else(|| {
                BladeError::new(
                    ErrorKind::Render,
                    format!("Oxwire component {name} has no tag site"),
                    None,
                )
            })?;
            if context.plain_text() {
                return Err(blade_error("Oxwire mounts require HTML views"));
            }
            let html = render_tag(
                name,
                props,
                context.slots().text("slot"),
                Some(site.key()),
                context.request(),
            )?;
            oxblade_laravel::RenderedView::Html(Html::raw(html)).write_to(output)?;
            Ok(PrefixComponentRender::Direct)
        })
        .directive_fn("oxwire", |args, output, context| {
            let name = args.string(0)?;
            let props = match args.values().get(1) {
                None => Props::new(),
                Some(value) => match blade_value(value)? {
                    Value::Object(props) => props,
                    _ => return Err(blade_error("Oxwire directive props must be an object")),
                },
            };
            output.raw(&render_tag(
                name,
                props,
                String::new(),
                Some(context.site().key()),
                context.request(),
            )?)
        })?
        .directive_fn("oxwireStyles", move |_, output, _| {
            FRAME
                .try_with(|frame| {
                    let mut frame = frame.borrow_mut();
                    if frame.page && !std::mem::replace(&mut frame.styles, true) {
                        output.raw(&assets::styles(&style_options))?;
                    }
                    Ok(())
                })
                .map_err(|_| blade_error("Oxwire assets must render inside the web middleware"))?
        })?
        .directive_fn("oxwireScripts", move |_, output, _| {
            output.raw(&script_directive(&script_options, Scripts::Tag)?)
        })?
        .directive_fn("oxwireScriptConfig", move |_, output, _| {
            output.raw(&script_directive(&script_config_options, Scripts::Config)?)
        })?
        .block_directive_fn("script", "endscript", |args, body, out, context| {
            out.raw(&capture(Kind::Script, args, body.as_str(), context)?)
        })?
        .block_directive_fn("assets", "endassets", |args, body, out, context| {
            out.raw(&capture(Kind::Asset, args, body.as_str(), context)?)
        })
}

fn capture(
    kind: Kind,
    args: DirectiveArgs<'_, '_>,
    html: &str,
    context: &DirectiveContext<'_, '_>,
) -> oxblade::error::Result<String> {
    let key = match args.values() {
        [] => None,
        [_] => Some(args.string(0)?),
        _ => {
            return Err(blade_error(
                "Oxwire script and asset blocks accept at most one key",
            ));
        }
    };
    FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            if matches!(kind, Kind::Script) && frame.computed.is_none() {
                return Err(blade_error("@script must be rendered inside an Oxwire component"));
            }
            // Block captures are not counted in the rendered document bytes.
            frame
                .budget
                .charge(html.len().saturating_add(key.map_or(0, str::len)))
                .map_err(|_| {
                    frame.budget.exceeded.store(true, Ordering::Relaxed);
                    blade_error("Oxwire request output limit exceeded")
                })?;
            let nonce = &frame.budget.nonce;
            if html.contains(&format!("<!--oxwire:{nonce}:"))
                || html.contains(&format!("<!--oxwire-effect:{nonce}:"))
            {
                return Err(blade_error(
                    "Oxwire effect bodies cannot contain mounts or nested effects",
                ));
            }
            let (id, marker) = frame.budget.effects.marker(&frame.budget.nonce);
            // The component memo scopes scripts to an instance. A site key
            // stays the same across instances so assets can be shared.
            let key = key.map_or_else(|| context.site().key().to_owned(), Capture::explicit_key);
            frame.captures.insert(id, Capture::new(kind, key, html));
            Ok(marker)
        })
        .map_err(|_| blade_error("Oxwire effects must render in its web middleware"))?
}

fn script_directive(config: &OxwireConfig, mode: Scripts) -> oxblade::error::Result<String> {
    FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            if frame.page && !std::mem::replace(&mut frame.scripts, true) {
                assets::scripts(config, &frame.origin, &frame.token, mode)
            } else {
                String::new()
            }
        })
        .map_err(|_| blade_error("Oxwire assets must render inside the web middleware"))
}

type Kids = BTreeMap<String, ChildDescriptor>;
type Hints = BTreeMap<String, ChildHint>;
type Expanded = (String, Kids, Hints, Vec<String>);
type Expansion<'a> = Pin<Box<dyn Future<Output = Result<Expanded>> + Send + 'a>>;

struct MountPreparation {
    item: Pending,
    registration: &'static Registration,
    memo: Memo,
    cx: Cx,
    instance: Option<Box<dyn Instance>>,
    placeholder: Option<String>,
    lazy: Option<(bool, bool)>,
}

impl MountPreparation {
    fn take_instance(&mut self) -> Result<Box<dyn Instance>> {
        self.instance.take().ok_or_else(|| protocol(Error::Dehydrate))
    }

    fn fixed_view(&mut self) -> Option<ComponentView> {
        let html = self.placeholder.take().or_else(|| {
            self.cx.skip_render.then(|| {
                self.cx
                    .replacement_html
                    .take()
                    .unwrap_or_else(|| "<div></div>".into())
            })
        })?;
        Some((
            html,
            Vec::new(),
            self.instance.take()?,
            LayoutSlots::new(),
            Captures::new(),
            None,
        ))
    }
}

pub(crate) struct Render<'a> {
    pub runtime: &'a Runtime,
    pub budget: Arc<Budget>,
    pub request: &'a Parts,
    pub security_request: Option<&'a Parts>,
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
        let _permit = self
            .budget
            .semaphore
            .acquire()
            .await
            .map_err(|_| protocol(Error::Limit))?;
        instance.mount(cx, props).await?;
        Ok(())
    }

    pub(crate) fn cx(&self, memo: &Memo, registration: &Registration) -> Cx {
        let request = Request::from_http(axum::http::Request::from_parts(
            self.request.clone(),
            Body::empty(),
        ));
        let is_update = self.runtime.config.is_update_route(&request);
        let mut cx = Cx::new(request, format!("{}/{}", memo.origin, memo.path), is_update);
        cx.without_url_pagination = registration.without_url_pagination;
        cx.max_download_bytes = self.runtime.config.max_download_bytes;
        cx.render_on_redirect = self.runtime.config.render_on_redirect;
        cx.computed_state = ComputedState::new(memo.id.clone(), memo.name.clone(), (registration.computed)());
        cx
    }

    async fn page_document(
        &self,
        mut html: String,
        mut frame: Frame,
        memo: &Memo,
        recipe: Option<RenderRecipe>,
        runtime: Arc<Runtime>,
    ) -> Result<(String, Frame, bool, Arc<Budget>)> {
        let full_page = frame.full_page.take();
        #[cfg(feature = "spike-inline")]
        if inline::enabled()
            && let Some(options) = full_page
        {
            return inline::page(
                runtime,
                self.budget.clone(),
                self.request.clone(),
                self.security_request.cloned(),
                memo.clone(),
                options,
                frame,
            )
            .await;
        }
        if let Some(options) = &full_page {
            self.budget.next_mount().ok_or_else(|| protocol(Error::Limit))?;
            let (markup, _, slots) = self
                .mount(
                    Pending {
                        address: Some(replay::Address::full_page()),
                        original_props: Props::new(),
                        name: options.name.clone(),
                        props: Props::new(),
                        key: None,
                        slots: LayoutSlots::new(),
                        slot_children: Vec::new(),
                        marker: String::new(),
                        page: Some(options.load),
                    },
                    memo,
                    None,
                    None,
                    1,
                )
                .await?;
            let view = layout_view(options, &self.runtime.config, markup, slots);
            let (rendered, layout_frame) =
                sync_scoped(frame, || replay::discover(&view, &self.runtime.config));
            html = rendered?.into_string();
            frame = layout_frame;
        }
        let rendered = full_page.is_some() || frame.pending.iter().any(|item| html.contains(&item.marker));
        let (mut html, _, _, _) = self
            .expand(html, std::mem::take(&mut frame.pending), memo, None, None, 1)
            .await?;
        if full_page.is_none() && recipe.is_none() {
            self.budget.effects.stage(
                &self.budget.nonce,
                &mut html,
                std::mem::take(&mut frame.captures),
                None,
            )?;
            return Ok((html, frame, rendered, self.budget.clone()));
        }
        let (session, budget) = replay::start(runtime, &self.budget)?;
        let mut frame = Frame::new(budget.clone(), frame.origin, frame.token, true);
        frame.replay = Some(session.clone());
        let render_budget = replay::budget(&self.runtime.config);
        let (mut html, mut frame) = if let Some(options) = full_page {
            replay::full_page(&options, &self.runtime.config, frame, render_budget, &session)?
        } else {
            replay::from_recipe(&recipe.ok_or_else(|| laravel::abort(500))?, frame, render_budget)?
        };
        replay::finish(&session, &budget, &mut html, &mut frame)?;
        Ok((html, frame, rendered, budget))
    }

    fn expand<'a>(
        &'a self,
        html: String,
        pending: Vec<Pending>,
        page: &'a Memo,
        parent: Option<(&'a str, &'a Kids)>,
        parent_state: Option<&'a Value>,
        depth: usize,
    ) -> Expansion<'a> {
        Box::pin(async move {
            self.budget.charge(html.len())?;
            if pending.is_empty() {
                return Ok((html, Kids::new(), Hints::new(), Vec::new()));
            }
            if depth > self.runtime.config.max_mount_depth {
                return Err(protocol(Error::Limit));
            }

            // Only markers occurring once in the rendered document are accepted.
            // Treat copied placeholders as an error instead of mounting twice.
            let pending = own_slot_children(&html, pending, parent.is_some())?;
            let discover = self.budget.discover.load(Ordering::Relaxed);
            let mut active = Vec::new();
            let mut keys = HashSet::new();
            let mut occurrences = BTreeMap::new();
            for item in pending {
                let mut matches = html.match_indices(&item.marker);
                let at = matches.next().map(|(at, _)| at);
                // Even a discarded section can evaluate a tag whose child
                // contributes to a later stack. The final pass will reach it.
                if at.is_none() && !discover {
                    continue;
                }
                if matches.next().is_some() {
                    return Err(laravel::abort(500));
                }
                let key = item.key.as_deref().map_or_else(
                    || {
                        let index = occurrences.entry(item.name.clone()).or_insert(0_u32);
                        let key = crate::encode_child_key(&format!("{}-{index}", item.name));
                        *index += 1;
                        key
                    },
                    crate::encode_child_key,
                );
                if parent.is_some() && !keys.insert(key.clone()) {
                    return Err(protocol(Error::Child));
                }
                active.push((at, item, key));
            }
            active.sort_by_key(|(at, _, _)| at.unwrap_or(usize::MAX));

            let mounts = stream::iter(active.into_iter().map(|(at, mut item, key)| async move {
                let marker_len = item.marker.len();
                let mut fragments = Vec::new();
                let mut slot_kids = Kids::new();
                let mut slot_hints = Hints::new();
                let mut slot_children = std::mem::take(&mut item.slot_children);
                // The slots were rendered in the caller's scope. Components
                // mounted inside them belong to that same caller.
                let mut anchors = String::new();
                for slot in item.slots.values_mut() {
                    let (owned, remaining) = slot_children
                        .into_iter()
                        .partition(|child| slot.contains(&child.marker));
                    slot_children = remaining;
                    let (html, kids, hints, effects) = self
                        .expand(std::mem::take(slot), owned, page, parent, parent_state, depth + 1)
                        .await?;
                    *slot = html;
                    blade_effects::lift(&self.budget.nonce, slot, &mut anchors);
                    merge_children(&mut slot_kids, kids)?;
                    slot_hints.extend(hints);
                    fragments.extend(effects);
                }
                let (markup, child, _) = if let Some((parent, existing)) = parent {
                    if let Some(child) = existing.get(&key).filter(|kid| kid.name == item.name) {
                        for (name, content) in &item.slots {
                            let fragment = slot_fragment(name, &child.id, Some(parent), Some(content));
                            self.budget.charge(fragment.len())?;
                            fragments.push(fragment);
                        }
                        let model = model_attribute(&item.props)
                            .map(|(_, path)| (path.to_owned(), get_outer(parent_state, path)));
                        self.budget
                            .seeds
                            .lock()
                            .map_err(|_| protocol(Error::Dehydrate))?
                            .insert(
                                child.id.clone(),
                                ChildSeed {
                                    props: item.props,
                                    model,
                                },
                            );
                        (stub(child, &key), child.clone(), LayoutSlots::new())
                    } else {
                        self.mount(
                            item,
                            page,
                            Some(ParentLink(parent.to_owned(), key.clone())),
                            parent_state,
                            depth,
                        )
                        .await?
                    }
                } else {
                    self.mount(item, page, None, None, depth).await?
                };
                anchors.push_str(&markup);
                Ok::<_, laravel::Error>((
                    at, marker_len, key, anchors, child, slot_kids, slot_hints, fragments,
                ))
            }));
            let mut mounts = mounts.buffered(self.runtime.config.concurrent_mounts);
            let mut cursor = 0;
            let mut kids = Kids::new();
            let mut hints = Hints::new();
            let mut output = String::new();
            let mut fragments = Vec::new();
            while let Some((at, len, key, markup, descriptor, slot_kids, slot_hints, child_fragments)) =
                mounts.try_next().await?
            {
                let Some(at) = at else { continue };
                merge_children(&mut kids, slot_kids)?;
                hints.extend(slot_hints);
                fragments.extend(child_fragments);
                output.push_str(&html[cursor..at]);
                output.push_str(&markup);
                cursor = at + len;
                if parent.is_some() {
                    hints.insert(
                        key.clone(),
                        ChildHint(descriptor.tag.clone(), descriptor.id.clone()),
                    );
                    if kids.insert(key, descriptor).is_some() {
                        return Err(protocol(Error::Child));
                    }
                }
                if output.len() > self.runtime.config.max_output_bytes {
                    return Err(protocol(Error::Limit));
                }
            }
            output.push_str(&html[cursor..]);
            Ok((output, kids, hints, fragments))
        })
    }

    async fn mount(
        &self,
        item: Pending,
        page: &Memo,
        parent: Option<ParentLink>,
        parent_state: Option<&Value>,
        depth: usize,
    ) -> Result<(String, ChildDescriptor, LayoutSlots)> {
        let mut prepared = self.prepare_mount(item, page, parent, parent_state).await?;
        let mounting_html = if let Some(view) = prepared.fixed_view() {
            view
        } else {
            self.component_view(
                prepared.registration,
                prepared.take_instance()?,
                &mut prepared.cx,
                &prepared.memo,
            )
            .await?
        };
        let (html, pending, instance, slots, captures, template) = mounting_html;
        let existing = Kids::new();
        let parent_state = (!pending.is_empty()).then(|| instance.state()).transpose()?;
        let expanded = self
            .expand(
                html,
                pending,
                &prepared.memo,
                Some((&prepared.memo.id, &existing)),
                parent_state.as_ref(),
                depth + 1,
            )
            .await?;
        self.finish_mount(prepared, instance, slots, captures, template, expanded)
            .await
    }

    async fn prepare_mount(
        &self,
        mut item: Pending,
        page: &Memo,
        parent: Option<ParentLink>,
        parent_state: Option<&Value>,
    ) -> Result<MountPreparation> {
        let registration = match self.runtime.find_component(&item.name) {
            Some(crate::finder::Found::Class(entry)) => entry,
            Some(crate::finder::Found::View(source)) => {
                tracing::debug!(source = %source.identity, kind = ?source.kind, "Oxwire discovered a view-first component");
                return Err(laravel::abort_with(
                    500,
                    "Oxwire view-first component rendering is not enabled",
                ));
            }
            None => {
                return Err(laravel::abort_with(
                    500,
                    format!("unknown Oxwire component {}", item.name),
                ));
            }
        };
        let mut memo = page.clone();
        memo.id = random_id(20);
        memo.name = std::mem::take(&mut item.name);
        memo.release = self.runtime.release(&memo.name, registration);
        memo.parent = parent;
        memo.kids.clear();
        memo.extra.clear();
        let mut cx = self.cx(&memo, registration);
        cx.page_mount = item.page.is_some();
        let lazy = lazy_mode(&mut item.props, item.page, registration.lazy);
        #[cfg(feature = "testing")]
        let lazy = lazy.filter(|_| self.request.extensions.get::<crate::test::Eager>().is_none());
        if let Some(reference) = item.props.shift_remove("wire:ref") {
            memo.extra.insert("ref".into(), reference);
        }
        if memo.parent.is_some()
            && let Some(inner) = registration.modelable
            && let Some((directive, outer)) = model_attribute(&item.props)
        {
            let (directive, outer) = (directive.to_owned(), outer.to_owned());
            let value = get_outer(parent_state, &outer);
            item.props.insert(inner.into(), value);
            memo.bindings.insert(outer.clone(), json!(inner));
            memo.extra
                .insert("bindingsDirectives".into(), json!({ (outer): directive }));
        }
        let generated = nested_listeners(&mut item.props);
        if !generated.is_empty() {
            memo.extra
                .insert("generatedAttributes".into(), Value::Object(generated));
        }
        let parts = self.security_request.unwrap_or(self.request);
        crate::guard::scoped(self.security_context, async {
            self.runtime
                .guard(
                    registration,
                    crate::guard::GuardInput {
                        parts,
                        memo: &memo,
                        data: &item.props,
                        signed: false,
                    },
                )
                .await?;
            memo.bind = self.runtime.bind_mount(parts).await?;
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
            let known = instance.state()?;
            item.props.retain(|name, _| {
                known.get(name).is_none() && !(registration.mount_args)().contains(&name.as_str())
            });
            Some(
                splice_root(
                    (registration.placeholder)(),
                    &[(if defer { "x-init" } else { "x-intersect" }, &expression)],
                )
                .map_err(protocol)?,
            )
        } else {
            let _permit = self
                .budget
                .semaphore
                .acquire()
                .await
                .map_err(|_| protocol(Error::Limit))?;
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
        item.props.retain(|name, value| {
            if value.is_object() || value.is_array() {
                cx.view_attributes.insert(name.clone(), value.clone());
                false
            } else {
                true
            }
        });
        if !item.props.is_empty() {
            memo.extra.insert(
                "attributes".into(),
                Value::Object(std::mem::take(&mut item.props)),
            );
        }
        set_slots(&mut memo, &item.slots);
        Ok(MountPreparation {
            item,
            registration,
            memo,
            cx,
            instance: Some(instance),
            placeholder,
            lazy,
        })
    }

    async fn finish_mount(
        &self,
        prepared: MountPreparation,
        mut instance: Box<dyn Instance>,
        slots: LayoutSlots,
        captures: Captures,
        template: Option<replay::Template>,
        (mut html, kids, hints, fragments): Expanded,
    ) -> Result<(String, ChildDescriptor, LayoutSlots)> {
        let MountPreparation {
            item,
            registration,
            mut memo,
            mut cx,
            lazy,
            ..
        } = prepared;
        self.budget.effects.component(
            &self.budget.nonce,
            &mut html,
            captures,
            &mut memo,
            &mut cx.effects,
        )?;
        memo.kids = kids;
        finish_slots(&mut memo, &mut cx, fragments);
        let tag = root_tag(&html).map_err(protocol)?.to_owned();
        if !cx.skip_render {
            let for_hook = update_html(
                &blade_effects::clean(&self.budget.nonce, &html),
                &memo.id,
                &memo.name,
            )
            .map_err(protocol)?;
            let for_hook = generated_attributes(for_hook, &memo)?;
            instance.hook(Lifecycle::Rendered(&for_hook), &mut cx).await?;
        }
        dehydrate(
            registration,
            instance.as_mut(),
            &mut cx,
            &mut memo,
            lazy.is_none(),
        )
        .await?;
        self.budget.record_history_cache(&cx);
        if !cx.is_update()
            && let Some(target) = &cx.effects.redirect
        {
            return Err(laravel::Error::new(302, MountRedirect(target.clone())));
        }
        crate::modules::effects(&mut cx, registration, lazy.is_none(), true);
        self.budget
            .module(&memo.name, registration, !cx.is_update() || lazy.is_none())?;
        let data = instance.dehydrate()?;
        let snapshot = self
            .runtime
            .keys()?
            .sign(&memo, &hints, &data)
            .map_err(protocol)?;
        let markup = wrap_mount(
            &html,
            &snapshot,
            &memo,
            cx.effects(),
            lazy.is_some(),
            item.key.as_deref(),
        )?;
        self.budget.charge(markup.len())?;
        if self.budget.discover.load(Ordering::Relaxed) {
            let address = item
                .address
                .ok_or_else(|| laravel::abort_with(500, "Oxwire discovery mount has no tag site"))?;
            let mut memo = memo.clone();
            memo.scripts.clear();
            memo.assets.clear();
            let mut effects = cx.effects().clone();
            effects.extra.remove("scripts");
            let body = match template {
                Some(template) => replay::Body::Template(Box::new(template), instance),
                None => replay::Body::Fixed(html),
            };
            let prepared = replay::Prepared {
                original_props: item.original_props,
                key: item.key,
                body,
                memo,
                effects,
                data,
                lazy: lazy.is_some(),
            };
            if self
                .budget
                .prepared
                .lock()
                .map_err(|_| protocol(Error::Dehydrate))?
                .insert(address, prepared)
                .is_some()
            {
                return Err(protocol(Error::Child));
            }
        } else {
            #[cfg(feature = "testing")]
            if memo.parent.is_none()
                && let Some(probe) = self.request.extensions.get::<crate::test::Probe>()
            {
                probe.finish(&memo, instance, &cx);
            }
        }

        Ok((
            markup,
            ChildDescriptor {
                id: memo.id,
                name: memo.name,
                tag,
            },
            slots,
        ))
    }

    pub(crate) async fn update(
        &self,
        registration: &Registration,
        instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &mut Memo,
        retained: &Kids,
        send_listeners: bool,
    ) -> Result<(Option<String>, Hints, Box<dyn Instance>)> {
        let (html, hints, mut instance) = if cx.skip_render {
            if let Some(html) = cx.replacement_html.take() {
                let html = update_html(&html, &memo.id, &memo.name).map_err(protocol)?;
                let html = generated_attributes(html, memo)?;
                self.budget.charge(html.len())?;
                memo.kids.clear();
                (Some(html), Hints::new(), instance)
            } else {
                // Skipping HTML does not let the unsigned hint map delete
                // authenticated child identities.
                let hints = retained
                    .iter()
                    .map(|(key, child)| (key.clone(), ChildHint(child.tag.clone(), child.id.clone())))
                    .collect();
                (None, hints, instance)
            }
        } else {
            let (html, pending, instance, _, captures, _) =
                self.component_view(registration, instance, cx, memo).await?;
            let parent_state = (!pending.is_empty()).then(|| instance.state()).transpose()?;
            let (html, kids, hints, fragments) = self
                .expand(
                    html,
                    pending,
                    memo,
                    Some((&memo.id, retained)),
                    parent_state.as_ref(),
                    1,
                )
                .await?;
            self.finish_updated_view(instance, cx, memo, captures, (html, kids, hints, fragments))
                .await?
        };
        self.finish_update(registration, &mut instance, cx, memo, send_listeners)
            .await?;
        Ok((html, hints, instance))
    }

    async fn finish_updated_view(
        &self,
        mut instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &mut Memo,
        captures: Captures,
        (mut html, kids, hints, fragments): Expanded,
    ) -> Result<(Option<String>, Hints, Box<dyn Instance>)> {
        self.budget
            .effects
            .component(&self.budget.nonce, &mut html, captures, memo, &mut cx.effects)?;
        memo.kids = kids;
        finish_slots(memo, cx, fragments);
        let html = update_html(&html, &memo.id, &memo.name).map_err(protocol)?;
        let html = generated_attributes(html, memo)?;
        self.budget.charge(html.len())?;
        let for_hook = blade_effects::clean(&self.budget.nonce, &html);
        instance.hook(Lifecycle::Rendered(&for_hook), cx).await?;
        Ok((Some(html), hints, instance))
    }

    async fn finish_update(
        &self,
        registration: &Registration,
        instance: &mut Box<dyn Instance>,
        cx: &mut Cx,
        memo: &mut Memo,
        send_listeners: bool,
    ) -> Result<()> {
        dehydrate(registration, instance.as_mut(), cx, memo, send_listeners).await?;
        crate::modules::effects(cx, registration, send_listeners, false);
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

    async fn component_view(
        &self,
        registration: &Registration,
        instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &Memo,
    ) -> Result<ComponentView> {
        let (data, values) = Self::prepare_component_view(instance, cx, memo).await?;
        let discover = self.budget.discover.load(Ordering::Relaxed);
        let rendered = self.view_sync(registration, data, cx, memo, values, |view, frame| {
            sync_scoped(frame, || {
                if discover {
                    replay::discover(view, &self.runtime.config)
                } else {
                    view.render()
                }
            })
        })?;
        cx.computed_state.flush().await?;
        Ok(rendered)
    }

    async fn prepare_component_view(
        mut instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &Memo,
    ) -> Result<(Value, RenderValues)> {
        let fields = instance.view_fields()?;
        let data = instance.view_data(cx, fields.clone()).await?;
        instance.hook(Lifecycle::Rendering, cx).await?;
        cx.computed_state.prefetch().await;
        let values = RenderValues {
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
        };
        Ok((data, values))
    }

    fn view_sync(
        &self,
        registration: &Registration,
        mut data: Value,
        cx: &mut Cx,
        memo: &Memo,
        values: RenderValues,
        render: impl FnOnce(&View, Frame) -> (Result<Html>, Frame),
    ) -> Result<ComponentView> {
        let inline = registration
            .files
            .first()
            .map(|(_, source)| std::str::from_utf8(source))
            .transpose()
            .map_err(|error| laravel::Error::new(500, error))?;
        let name = if inline.is_some() {
            "oxwire-inline::component".to_owned()
        } else {
            registration.view.map_or_else(
                || format!("{}.{}", self.runtime.config.view_path, registration.name),
                str::to_owned,
            )
        };
        if let Some(data) = data.as_object_mut() {
            data.extend(cx.view_attributes.clone());
            data.insert("errors".into(), crate::component::action_value(cx.errors())?);
        }
        #[cfg(feature = "testing")]
        if memo.parent.is_none()
            && let Some(probe) = self.request.extensions.get::<crate::test::Probe>()
        {
            probe.view(memo, &data);
        }
        let mut template = replay::Template {
            name,
            inline,
            data,
            fields: Props::new(),
            context: Props::new(),
            computed: Default::default(),
            page_mount: cx.page_mount,
        };
        let view = template.view(memo);
        let discover = self.budget.discover.load(Ordering::Relaxed);
        let mut frame = Frame::new(self.budget.clone(), memo.origin.clone(), String::new(), false);
        frame.owner = memo.id.clone();
        frame.inline = inline;
        frame.computed = Some(values);
        frame.layout_slots = (cx.page_mount).then(LayoutSlots::new);
        let (rendered, frame) = render(&view, frame);
        if self.budget.exceeded.load(Ordering::Relaxed) {
            return Err(protocol(Error::Limit));
        }
        let mut values = frame.computed.ok_or_else(|| protocol(Error::Dehydrate))?;
        if let Some(error) = values.error.take() {
            return Err(error);
        }
        let html = rendered?.into_string();
        let template = discover.then(|| {
            template.fields = values.fields;
            template.context = values.context;
            template.computed = values.state.for_replay();
            template
        });
        cx.computed_state = values.state;
        Ok((
            html,
            frame.pending,
            values.instance,
            frame.layout_slots.unwrap_or_default(),
            frame.captures,
            template,
        ))
    }
}

type ComponentView = (
    String,
    Vec<Pending>,
    Box<dyn Instance>,
    LayoutSlots,
    Captures,
    Option<replay::Template>,
);

fn layout_view(options: &FullPage, config: &OxwireConfig, markup: String, slots: LayoutSlots) -> View {
    let layout = options.layout.as_deref().unwrap_or(&config.component_layout);
    let mut view = laravel::view::view(
        layout,
        json!({"title": options.title.as_deref().unwrap_or_default()}),
    );
    for (name, content) in slots {
        view = view.with_html(name, Html::raw(content));
    }
    view.with_html(options.slot.clone(), Html::raw(markup.trim().to_owned()))
}

fn set_slots(memo: &mut Memo, slots: &LayoutSlots) {
    if slots.is_empty() {
        memo.extra.remove("slots");
        return;
    }
    let entries = slots.iter().map(|(name, content)| {
        json!({"name":name, "componentId":memo.id, "parentId":memo.parent.as_ref().map(|link| &link.0), "content":content})
    }).collect::<Vec<_>>();
    memo.extra.insert("slots".into(), json!(entries));
}

fn wrap_mount(
    html: &str,
    snapshot: &str,
    memo: &Memo,
    effects: &Effects,
    lazy: bool,
    key: Option<&str>,
) -> Result<String> {
    let markup = mount_html(html, snapshot, effects, &memo.id, &memo.name).map_err(protocol)?;
    let markup = if lazy {
        markup
    } else {
        generated_attributes(markup, memo)?
    };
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
    let js = instance.client_js();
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
    memo.errors = cx.snapshot_errors()?;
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
        if !matches!((field.shape)(), oxwire_core::__private::Shape::Skip) {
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
fn slot_fragment(name: &str, id: &str, parent: Option<&str>, content: Option<&str>) -> String {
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
    format!(
        "<!--[if FRAGMENT:{meta}]><![endif]-->{}<!--[if ENDFRAGMENT:{meta}]><![endif]-->",
        content.unwrap_or_default()
    )
}

fn finish_slots(memo: &mut Memo, cx: &mut Cx, fragments: Vec<String>) {
    if !fragments.is_empty() {
        cx.effects.extra.insert("slotFragments".into(), json!(fragments));
    }
    if !cx.skip_render {
        strip_slot_content(memo);
    }
}

fn strip_slot_content(memo: &mut Memo) {
    if let Some(entries) = memo.extra.get_mut("slots").and_then(Value::as_array_mut) {
        for entry in entries.iter_mut().filter_map(Value::as_object_mut) {
            entry.shift_remove("content");
        }
    }
}

fn merge_children(children: &mut Kids, incoming: Kids) -> Result<()> {
    for (key, child) in incoming {
        if children.insert(key, child).is_some() {
            return Err(protocol(Error::Child));
        }
    }
    Ok(())
}

fn own_slot_children(html: &str, pending: Vec<Pending>, keyed: bool) -> Result<Vec<Pending>> {
    let mut owners = vec![None; pending.len()];
    let mut keys = BTreeMap::new();
    let mut pending = pending;
    for item in &mut pending {
        // Count in collection order within this caller, including its slots.
        // Later per-slot splices must not assign each slot the same first key.
        if keyed && item.key.is_none() {
            let index = keys.entry(item.name.clone()).or_insert(0_u32);
            item.key = Some(crate::encode_child_key(&format!("{}-{index}", item.name)));
            *index += 1;
        }
    }
    for (index, item) in pending.iter().enumerate() {
        for slot in item.slots.values() {
            for (child_index, child) in pending.iter().enumerate() {
                let mut matches = slot.match_indices(&child.marker);
                if matches.next().is_some()
                    && (child_index >= index
                        || matches.next().is_some()
                        || html.contains(&child.marker)
                        || owners[child_index].replace(index).is_some())
                {
                    return Err(protocol(Error::Child));
                }
            }
        }
        // Recursion already grouped these children. Do not lose their keys
        // or attempt to infer new parents from authenticated slot HTML.
    }
    let mut grouped = (0..pending.len()).map(|_| Vec::new()).collect::<Vec<_>>();
    let mut roots = Vec::new();
    for (index, mut item) in pending.into_iter().enumerate() {
        item.slot_children.append(&mut grouped[index]);
        if let Some(owner) = owners[index] {
            grouped[owner].push(item);
        } else {
            roots.push(item);
        }
    }
    Ok(roots)
}

// Livewire v4.4.11, SupportHtmlAttributeForwarding (MIT). Only signed
// server-authored attribute names and escaped scalar values become HTML.
fn forwarded_attributes(attributes: &Props) -> String {
    use std::fmt::Write as _;
    let mut html = String::new();
    for (name, value) in attributes {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
        {
            continue;
        }
        let value = match value {
            Value::String(value) => std::borrow::Cow::Borrowed(value.as_str()),
            Value::Number(value) => std::borrow::Cow::Owned(value.to_string()),
            Value::Bool(true) => std::borrow::Cow::Borrowed(name.as_str()),
            _ => continue,
        };
        if !html.is_empty() {
            html.push(' ');
        }
        let _ = write!(html, "{name}=\"{}\"", escape_attribute(&value));
    }
    html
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
