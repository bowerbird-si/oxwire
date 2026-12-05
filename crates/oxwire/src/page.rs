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
use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use laravel::{
    http::{Method, Middleware, Next, Request, Response, StatusCode, header},
    session::Session,
    view::{Html, View},
};
use oxblade::{
    attributes::AttributeValue,
    error::{Error as BladeError, ErrorKind},
    extend::PrefixComponentRender,
    value::Value as BladeValue,
};
use oxblade_laravel::BladeExtensions;
use rand::distr::{Alphanumeric, SampleString as _};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::{
    ChildDescriptor, ChildHint, Component, Cx, Error, Lifecycle, Memo, OxwireConfig, ParentLink, Result,
    assets::{self, Scripts},
    component::{Instance, Props, Registration, protocol},
    computed::{ComputedState, RenderValues},
    escape_attribute, mount_html,
    provider::Runtime,
    root_tag,
    routes::RouteIdentity,
    splice_root, update_html,
};

tokio::task_local! { static FRAME: RefCell<Frame>; }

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
        layout: T::LAYOUT.map(str::to_owned),
        title: T::TITLE.map(str::to_owned),
        slot: "slot".into(),
        load: PageLoad::Immediate,
        component: std::marker::PhantomData,
    }
}

#[derive(Clone, Copy)]
enum PageLoad {
    Immediate,
    Lazy,
    Defer,
}

/// Options for a full-page component. Create them with [`page`].
pub struct Page<T> {
    layout: Option<String>,
    title: Option<String>,
    slot: String,
    load: PageLoad,
    component: std::marker::PhantomData<fn() -> T>,
}

impl<T: Component + 'static> Page<T> {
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

    /// Store the lazy-loading default for this page (execution is not yet implemented).
    #[must_use]
    pub fn lazy(mut self) -> Self {
        self.load = PageLoad::Lazy;
        self
    }

    /// Store the deferred-loading default for this page (execution is not yet implemented).
    #[must_use]
    pub fn defer(mut self) -> Self {
        self.load = PageLoad::Defer;
        self
    }

    /// Make a handler for a route in the application's web middleware group.
    ///
    /// Mount receives same-named route parameters. Use `#[route_model]` on a
    /// mount parameter to resolve the named parameter with Laravel's model binder.
    pub fn handler(self) -> impl laravel::routing::Handler<()> + laravel::routing::RouteHandler<()> {
        let Self {
            layout,
            title,
            slot,
            load,
            ..
        } = self;
        move || async move {
            FRAME
                .try_with(|frame| {
                    frame.borrow_mut().full_page = Some(FullPage {
                        name: T::NAME,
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
    name: &'static str,
    layout: Option<String>,
    title: Option<String>,
    slot: String,
    load: PageLoad,
}

type LayoutSlots = BTreeMap<String, String>;

#[derive(Clone)]
pub(crate) struct PageRender(pub Arc<Runtime>);

impl Middleware for PageRender {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if request.path() == self.0.update_path {
            return Ok(next.run(request).await);
        }
        let facts = PageFacts::from_request(&request);
        let token = request
            .extension::<Session>()
            .map_or_else(String::new, Session::token);
        let request = request.into_http();
        let parts = clone_parts(&request);
        let runtime = &self.0;
        let budget = Arc::new(Budget::new(&runtime.config));
        let frame = Frame::new(budget.clone(), facts.origin.clone(), token, true);

        let (response, frame) = scoped(frame, next.run(Request::from_http(request))).await;
        if budget.exceeded.load(Ordering::Relaxed) {
            return Err(protocol(Error::Limit));
        }
        if (frame.pending.is_empty() && frame.full_page.is_none()) || !is_html_page(&response) {
            return Ok(response);
        }
        if response.headers().contains_key(header::CONTENT_ENCODING) {
            return Err(laravel::abort(500));
        }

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
        let render = Render {
            runtime,
            budget,
            request: &parts,
        };
        let rendered = render.page_document(html, frame, &memo).await;
        let (mut html, frame, rendered_component) = match rendered {
            Err(error) if error.downcast_ref::<MountRedirect>().is_some() => {
                let target = &error
                    .downcast_ref::<MountRedirect>()
                    .ok_or_else(|| laravel::abort(500))?
                    .0;
                let location = header::HeaderValue::from_str(target).map_err(|_| laravel::abort(500))?;
                let mut response = Response::new(StatusCode::FOUND);
                response.headers_mut().insert(header::LOCATION, location);
                cache_headers(&mut response);
                return Ok(response);
            }
            result => result?,
        };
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
        if html.len() > runtime.config.max_output_bytes {
            return Err(protocol(Error::Limit));
        }
        head.headers.remove(header::CONTENT_LENGTH);
        head.headers.remove(header::ETAG);
        let mut response = Response::from_http(axum::http::Response::from_parts(head, Body::from(html)));
        if rendered_component {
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
    count: AtomicUsize,
    output: AtomicUsize,
    exceeded: AtomicBool,
    limit: usize,
    max_output: usize,
    semaphore: Semaphore,
}

impl Budget {
    pub(crate) fn new(config: &OxwireConfig) -> Self {
        Self {
            nonce: random_id(32),
            limit: config.max_mounts,
            max_output: config.max_output_bytes,
            count: AtomicUsize::new(0),
            output: AtomicUsize::new(0),
            exceeded: AtomicBool::new(false),
            semaphore: Semaphore::new(config.concurrent_mounts),
        }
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
    name: String,
    key: Option<String>,
    props: Props,
    slot: String,
    marker: String,
    page: Option<PageLoad>,
}

struct Frame {
    budget: Arc<Budget>,
    pending: Vec<Pending>,
    styles: bool,
    scripts: bool,
    origin: String,
    token: String,
    page: bool,
    inline: Option<&'static str>,
    full_page: Option<FullPage>,
    layout_slots: Option<LayoutSlots>,
    computed: Option<RenderValues>,
}

impl Frame {
    fn new(budget: Arc<Budget>, origin: String, token: String, page: bool) -> Self {
        Self {
            budget,
            pending: Vec::new(),
            styles: false,
            scripts: false,
            origin,
            token,
            page,
            inline: None,
            full_page: None,
            layout_slots: None,
            computed: None,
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

pub(crate) fn record(name: &str, mut props: Props, slot: String) -> oxblade::error::Result<String> {
    FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            let budget = &frame.budget;
            let id = budget
                .next_mount()
                .ok_or_else(|| blade_error("Oxwire request mount limit exceeded"))?;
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
                name: name.into(),
                key,
                props,
                slot,
                marker: marker.clone(),
                page: None,
            });
            Ok(marker)
        })
        .map_err(|_| blade_error("Oxwire tags must render in its web middleware"))?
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

pub(crate) fn extensions(mut builder: BladeExtensions, config: &laravel::config::Config) -> BladeExtensions {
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
        .component_prefix("oxwire", |_, name, context, output| {
            // Oxblade 0.2 recognizes <x-oxwire-name>. Keep the spelling local
            // to this registration so a tag namespace can later use the same path.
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
            let props = context
                .attributes()
                .all()
                .iter()
                .map(|(name, value)| (name.clone(), attribute(value)))
                .collect();
            output.raw(&record(name, props, context.slots().text("slot"))?)?;
            Ok(PrefixComponentRender::Direct)
        })
        .directive_fn("oxwire", |args, output, _| {
            let name = args.string(0)?;
            let props = match args.values().get(1) {
                None => Props::new(),
                Some(value) => match blade_value(value)? {
                    Value::Object(props) => props,
                    _ => return Err(blade_error("Oxwire directive props must be an object")),
                },
            };
            output.raw(&record(name, props, String::new())?)
        })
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
        })
        .directive_fn("oxwireScripts", move |_, output, _| {
            output.raw(&script_directive(&script_options, Scripts::Tag)?)
        })
        .directive_fn("oxwireScriptConfig", move |_, output, _| {
            output.raw(&script_directive(&script_config_options, Scripts::Config)?)
        })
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
type Expansion<'a> = Pin<Box<dyn Future<Output = Result<(String, Kids, Hints)>> + Send + 'a>>;

pub(crate) struct Render<'a> {
    pub runtime: &'a Runtime,
    pub budget: Arc<Budget>,
    pub request: &'a Parts,
}

impl Render<'_> {
    pub(crate) fn cx(&self, memo: &Memo, registration: &Registration) -> Cx {
        let request = Request::from_http(axum::http::Request::from_parts(
            self.request.clone(),
            Body::empty(),
        ));
        let is_update = request.method() == Method::POST && request.path() == self.runtime.update_path;
        let mut cx = Cx::new(request, format!("{}/{}", memo.origin, memo.path), is_update);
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
    ) -> Result<(String, Frame, bool)> {
        let full_page = frame.full_page.take();
        let mut mounted = false;
        if let Some(options) = full_page {
            self.budget.next_mount().ok_or_else(|| protocol(Error::Limit))?;
            // Livewire v4.4.11, SupportPageComponents (MIT). Mount before
            // rendering the layout so redirects bypass layout rendering too.
            let (markup, _, slots) = self
                .mount(
                    Pending {
                        name: options.name.into(),
                        props: Props::new(),
                        key: None,
                        slot: String::new(),
                        marker: String::new(),
                        page: Some(options.load),
                    },
                    memo,
                    None,
                    1,
                )
                .await?;
            let layout = options
                .layout
                .as_deref()
                .unwrap_or(&self.runtime.config.component_layout);
            let mut view = laravel::view::view(layout, json!({"title": options.title.unwrap_or_default()}));
            for (name, content) in slots {
                view = view.with_html(name, Html::raw(content));
            }
            view = view.with_html(options.slot, Html::raw(markup.trim().to_owned()));
            let (rendered, layout_frame) = scoped(frame, async move { view.render() }).await;
            html = rendered?.into_string();
            frame = layout_frame;
            mounted = true;
        }
        let rendered = mounted || frame.pending.iter().any(|item| html.contains(&item.marker));
        let (html, _, _) = self
            .expand(html, std::mem::take(&mut frame.pending), memo, None, 1)
            .await?;
        Ok((html, frame, rendered))
    }

    fn expand<'a>(
        &'a self,
        html: String,
        pending: Vec<Pending>,
        page: &'a Memo,
        parent: Option<(&'a str, &'a Kids)>,
        depth: usize,
    ) -> Expansion<'a> {
        Box::pin(async move {
            self.budget.charge(html.len())?;
            if pending.is_empty() {
                return Ok((html, Kids::new(), Hints::new()));
            }
            if depth > self.runtime.config.max_mount_depth {
                return Err(protocol(Error::Limit));
            }

            // Only markers occurring once in the rendered document are accepted.
            // Treat copied placeholders as an error instead of mounting twice.
            let mut active = Vec::new();
            let mut keys = HashSet::new();
            let mut occurrences = BTreeMap::new();
            for item in pending {
                let mut matches = html.match_indices(&item.marker);
                let Some((at, _)) = matches.next() else {
                    continue;
                };
                if matches.next().is_some()
                    || item.slot.contains(&format!("<!--oxwire:{}:", self.budget.nonce))
                {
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
            active.sort_unstable_by_key(|(at, _, _)| *at);

            let mounts = stream::iter(active.into_iter().map(|(at, item, key)| async move {
                let marker_len = item.marker.len();
                let (markup, child, _) = if let Some((parent, existing)) = parent {
                    if let Some(child) = existing.get(&key).filter(|kid| kid.name == item.name) {
                        (stub(child, &key), child.clone(), LayoutSlots::new())
                    } else {
                        self.mount(
                            item,
                            page,
                            Some(ParentLink(parent.to_owned(), key.clone())),
                            depth,
                        )
                        .await?
                    }
                } else {
                    self.mount(item, page, None, depth).await?
                };
                Ok::<_, laravel::Error>((at, marker_len, key, markup, child))
            }));
            let mut mounts = mounts.buffered(self.runtime.config.concurrent_mounts);
            let mut cursor = 0;
            let mut kids = Kids::new();
            let mut hints = Hints::new();
            let mut output = String::new();
            while let Some((at, len, key, markup, descriptor)) = mounts.try_next().await? {
                output.push_str(&html[cursor..at]);
                output.push_str(&markup);
                cursor = at + len;
                if parent.is_some() {
                    hints.insert(
                        key.clone(),
                        ChildHint(descriptor.tag.clone(), descriptor.id.clone()),
                    );
                    kids.insert(key, descriptor);
                }
                if output.len() > self.runtime.config.max_output_bytes {
                    return Err(protocol(Error::Limit));
                }
            }
            output.push_str(&html[cursor..]);
            Ok((output, kids, hints))
        })
    }

    async fn mount(
        &self,
        mut item: Pending,
        page: &Memo,
        parent: Option<ParentLink>,
        depth: usize,
    ) -> Result<(String, ChildDescriptor, LayoutSlots)> {
        let registration = self
            .runtime
            .components
            .get(item.name.as_str())
            .ok_or_else(|| laravel::abort_with(500, format!("unknown Oxwire component {}", item.name)))?;
        let mut memo = page.clone();
        memo.id = random_id(20);
        memo.name = item.name;
        memo.release = self.runtime.release(registration);
        memo.parent = parent;
        memo.kids.clear();
        memo.extra.clear();
        let mut instance = (registration.new)();
        let mut cx = self.cx(&memo, registration);
        cx.page_mount = item.page.is_some();
        let generated = nested_listeners(&mut item.props);
        if !generated.is_empty() {
            memo.extra
                .insert("generatedAttributes".into(), Value::Object(generated));
        }
        {
            let _permit = self
                .budget
                .semaphore
                .acquire()
                .await
                .map_err(|_| protocol(Error::Limit))?;
            instance.mount(&mut cx, &mut item.props).await?;
        }
        if !item.props.is_empty() {
            memo.extra.insert("attributes".into(), Value::Object(item.props));
        }
        if !item.slot.is_empty() {
            memo.extra.insert("oxwireSlot".into(), Value::String(item.slot));
        }
        let mounting_html = if cx.skip_render {
            ("<div></div>".to_owned(), Vec::new(), instance, LayoutSlots::new())
        } else {
            self.component_view(registration, instance, &mut cx, &memo)
                .await?
        };
        let (html, pending, mut instance, slots) = mounting_html;
        let existing = Kids::new();
        let (html, kids, hints) = self
            .expand(html, pending, &memo, Some((&memo.id, &existing)), depth + 1)
            .await?;
        memo.kids = kids;
        let tag = root_tag(&html).map_err(protocol)?.to_owned();
        if !cx.skip_render {
            let for_hook = update_html(&html, &memo.id, &memo.name).map_err(protocol)?;
            let for_hook = generated_attributes(for_hook, &memo)?;
            instance.hook(Lifecycle::Rendered(&for_hook), &mut cx).await?;
        }
        dehydrate(registration, instance.as_mut(), &mut cx, &mut memo, true).await?;
        if !cx.is_update()
            && let Some(target) = &cx.effects.redirect
        {
            return Err(laravel::Error::new(302, MountRedirect(target.clone())));
        }
        let snapshot = self
            .runtime
            .keys()?
            .sign(&memo, &hints, &instance.dehydrate()?)
            .map_err(protocol)?;
        let rendered = mount_html(&html, &snapshot, cx.effects(), &memo.id, &memo.name).map_err(protocol)?;
        let rendered = generated_attributes(rendered, &memo)?;
        // The implicit key is just as much a part of the child identity as
        // an explicit key. Use the same HTML key on the first mount and stub.
        let markup = match memo
            .parent
            .as_ref()
            .map(|link| link.1.as_str())
            .or(item.key.as_deref())
        {
            Some(key) => splice_root(&rendered, &[("wire:key", key)]).map_err(protocol)?,
            None => rendered,
        };
        self.budget.charge(markup.len())?;
        #[cfg(feature = "testing")]
        if memo.parent.is_none()
            && let Some(probe) = self.request.extensions.get::<crate::test::Probe>()
        {
            probe.finish(&memo, instance, &cx);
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
    ) -> Result<(Option<String>, Hints, Box<dyn Instance>)> {
        let (html, hints, mut instance) = if cx.skip_render {
            let hints = retained
                .iter()
                .map(|(key, child)| (key.clone(), ChildHint(child.tag.clone(), child.id.clone())))
                .collect();
            // The unsigned hint map cannot delete authenticated child identities.
            (None, hints, instance)
        } else {
            let (html, pending, mut instance, _) =
                self.component_view(registration, instance, cx, memo).await?;
            let (html, kids, hints) = self
                .expand(html, pending, memo, Some((&memo.id, retained)), 1)
                .await?;
            memo.kids = kids;
            let html = update_html(&html, &memo.id, &memo.name).map_err(protocol)?;
            let html = generated_attributes(html, memo)?;
            self.budget.charge(html.len())?;
            instance.hook(Lifecycle::Rendered(&html), cx).await?;
            (Some(html), hints, instance)
        };
        dehydrate(registration, instance.as_mut(), cx, memo, false).await?;
        Ok((html, hints, instance))
    }

    async fn component_view(
        &self,
        registration: &Registration,
        mut instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &Memo,
    ) -> Result<(String, Vec<Pending>, Box<dyn Instance>, LayoutSlots)> {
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
        let (html, pending, values, slots) = self.view(registration, data, cx, memo, values)?;
        cx.computed_state = values.state;
        cx.computed_state.flush().await?;
        Ok((html, pending, values.instance, slots))
    }

    fn view(
        &self,
        registration: &Registration,
        mut data: Value,
        cx: &Cx,
        memo: &Memo,
        values: RenderValues,
    ) -> Result<(String, Vec<Pending>, RenderValues, LayoutSlots)> {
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
        if let Some(data) = data.as_object_mut()
            && let Some(attributes) = memo.extra.get("attributes")
        {
            data.insert("attributes".into(), attributes.clone());
        }
        if let Some(data) = data.as_object_mut() {
            // The Blade adapter reads this view-local value into RequestContext.errors.
            data.insert("errors".into(), crate::component::action_value(cx.errors())?);
        }
        #[cfg(feature = "testing")]
        if memo.parent.is_none()
            && let Some(probe) = self.request.extensions.get::<crate::test::Probe>()
        {
            probe.view(memo, &data);
        }
        let mut view: View = laravel::view::view(name, data);
        if let Some(slot) = memo.extra.get("oxwireSlot").and_then(Value::as_str) {
            view = view.with_html("slot", Html::raw(slot));
        }
        let mut frame = Frame::new(self.budget.clone(), memo.origin.clone(), String::new(), false);
        frame.inline = inline;
        frame.computed = Some(values);
        frame.layout_slots = (cx.page_mount).then(LayoutSlots::new);
        let (rendered, frame) = FRAME.sync_scope(RefCell::new(frame), || {
            let rendered = view.render();
            let frame = FRAME.with(|frame| {
                frame.replace(Frame::new(
                    self.budget.clone(),
                    String::new(),
                    String::new(),
                    false,
                ))
            });
            (rendered, frame)
        });
        if self.budget.exceeded.load(Ordering::Relaxed) {
            return Err(protocol(Error::Limit));
        }
        let mut values = frame.computed.ok_or_else(|| protocol(Error::Dehydrate))?;
        if let Some(error) = values.error.take() {
            return Err(error);
        }
        Ok((
            rendered?.into_string(),
            frame.pending,
            values,
            frame.layout_slots.unwrap_or_default(),
        ))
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
    let Some(attributes) = memo.extra.get("generatedAttributes").and_then(Value::as_object) else {
        return Ok(html);
    };
    let attributes: Vec<_> = attributes
        .iter()
        .filter_map(|(name, value)| Some((name.as_str(), value.as_str()?)))
        .collect();
    splice_root(&html, &attributes).map_err(protocol)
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
