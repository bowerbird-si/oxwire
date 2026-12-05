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
    ChildDescriptor, ChildHint, Cx, Error, Lifecycle, Memo, OxwireConfig, ParentLink, Result,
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

#[derive(Clone)]
pub(crate) struct PageRender(pub Arc<Runtime>);

impl Middleware for PageRender {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if request.method() == Method::HEAD || request.path() == self.0.update_path {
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
        if frame.pending.is_empty() || !is_html_page(&response) {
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
        let rendered_component = frame.pending.iter().any(|item| html.contains(&item.marker));
        let route = facts.route.ok_or_else(|| laravel::abort(404))?;
        let memo = Memo {
            path: facts.path,
            method: facts.method,
            origin: facts.origin,
            route: Some(serde_json::to_value(route).map_err(|_| protocol(Error::Dehydrate))?),
            locale: "en".into(),
            ..Default::default()
        };
        let render = Render {
            runtime,
            budget,
            request: &parts,
        };
        let (mut html, _, _) = render.expand(html, frame.pending, &memo, None, 1).await?;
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
        Ok(Response::from_http(axum::http::Response::from_parts(
            head,
            Body::from(html),
        )))
    }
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

fn record(name: &str, mut props: Props, slot: String) -> oxblade::error::Result<String> {
    FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            let budget = &frame.budget;
            let id = budget
                .count
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |total| {
                    (total < budget.limit).then_some(total.saturating_add(1))
                })
                .map_err(|_| {
                    budget.exceeded.store(true, Ordering::Relaxed);
                    blade_error("Oxwire request mount limit exceeded")
                })?;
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

    fn method(
        &self,
        name: &str,
        args: Vec<oxblade::value::Arg<'a, '_>>,
    ) -> Option<oxblade::error::Result<BladeValue<'a>>> {
        if !args.is_empty() {
            return Some(Err(blade_error("computed properties do not take arguments")));
        }
        Some(
            FRAME
                .try_with(|frame| {
                    let mut frame = frame.borrow_mut();
                    let values = frame
                        .computed
                        .as_mut()
                        .ok_or_else(|| blade_error("computed property outside a component view"))?;
                    values
                        .read(name)
                        .map(owned_blade_value)
                        .map_err(|_| blade_error("could not read Oxwire computed property"))
                })
                .unwrap_or_else(|_| Err(blade_error("computed property outside a component view"))),
        )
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
    if inventory::iter::<Registration>
        .into_iter()
        .any(|entry| !entry.files.is_empty())
    {
        // The finder sees a real embedded view. Supply the selected component's
        // static Rust literal before Blade parses it, using the same engine,
        // render data and extensions as any other Blade view.
        builder = builder.prepare_source(|source| {
            if source == include_str!("../assets/views/component.blade.html")
                && let Ok(Some(template)) = FRAME.try_with(|frame| frame.borrow().inline)
            {
                return template.to_owned();
            }
            source.to_owned()
        });
    }
    let style_options = config.section::<OxwireConfig>().clone();
    let script_options = style_options.clone();
    let script_config_options = style_options.clone();
    builder
        .helper(
            "oxwire",
            Arc::new(|args| {
                if !args.is_empty()
                    || !FRAME
                        .try_with(|frame| frame.borrow().computed.is_some())
                        .unwrap_or_default()
                {
                    return Err(blade_error(
                        "oxwire() requires an active component view and no arguments",
                    ));
                }
                Ok(BladeValue::object(CurrentComponent))
            }),
        )
        .component_prefix("oxwire", |_, name, context, output| {
            // Oxblade 0.2 recognizes <x-oxwire-name>. Keep the spelling local
            // to this registration so a tag namespace can later use the same path.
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
        cx.computed_state = ComputedState::new(memo.id.clone(), memo.name.clone(), (registration.computed)());
        cx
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
            for (index, item) in pending.into_iter().enumerate() {
                let mut matches = html.match_indices(&item.marker);
                let Some((at, _)) = matches.next() else {
                    continue;
                };
                if matches.next().is_some()
                    || item.slot.contains(&format!("<!--oxwire:{}:", self.budget.nonce))
                {
                    return Err(laravel::abort(500));
                }
                let key =
                    crate::encode_child_key(item.key.as_deref().unwrap_or(&format!("{}-{index}", item.name)));
                if parent.is_some() && !keys.insert(key.clone()) {
                    return Err(protocol(Error::Child));
                }
                active.push((at, item, key));
            }
            active.sort_unstable_by_key(|(at, _, _)| *at);

            let mounts = stream::iter(active.into_iter().map(|(at, item, key)| async move {
                let marker_len = item.marker.len();
                let (markup, child) = if let Some((parent, existing)) = parent {
                    if let Some(child) = existing.get(&key).filter(|kid| kid.name == item.name) {
                        (stub(child, &key), child.clone())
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
    ) -> Result<(String, ChildDescriptor)> {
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
        let (html, pending, mut instance) = self
            .component_view(registration, instance, &mut cx, &memo)
            .await?;
        let existing = Kids::new();
        let (html, kids, hints) = self
            .expand(html, pending, &memo, Some((&memo.id, &existing)), depth + 1)
            .await?;
        memo.kids = kids;
        let tag = root_tag(&html).map_err(protocol)?.to_owned();
        let for_hook = update_html(&html, &memo.id, &memo.name).map_err(protocol)?;
        instance.hook(Lifecycle::Rendered(&for_hook), &mut cx).await?;
        dehydrate_hooks(instance.as_mut(), &mut cx).await?;
        memo.errors = cx.snapshot_errors()?;
        let snapshot = self
            .runtime
            .keys()?
            .sign(&memo, &hints, &instance.dehydrate()?)
            .map_err(protocol)?;
        let rendered = mount_html(&html, &snapshot, cx.effects(), &memo.id, &memo.name).map_err(protocol)?;
        let markup = match item.key.as_deref() {
            Some(key) => splice_root(&rendered, &[("wire:key", key)]).map_err(protocol)?,
            None => rendered,
        };
        self.budget.charge(markup.len())?;
        Ok((
            markup,
            ChildDescriptor {
                id: memo.id,
                name: memo.name,
                tag,
            },
        ))
    }

    pub(crate) async fn update(
        &self,
        registration: &Registration,
        instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &mut Memo,
        retained: &Kids,
    ) -> Result<(String, Hints, Box<dyn Instance>)> {
        let (html, pending, mut instance) = self.component_view(registration, instance, cx, memo).await?;
        let (html, kids, hints) = self
            .expand(html, pending, memo, Some((&memo.id, retained)), 1)
            .await?;
        memo.kids = kids;
        let html = update_html(&html, &memo.id, &memo.name).map_err(protocol)?;
        self.budget.charge(html.len())?;
        instance.hook(Lifecycle::Rendered(&html), cx).await?;
        dehydrate_hooks(instance.as_mut(), cx).await?;
        Ok((html, hints, instance))
    }

    async fn component_view(
        &self,
        registration: &Registration,
        mut instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &Memo,
    ) -> Result<(String, Vec<Pending>, Box<dyn Instance>)> {
        let data = instance.view_data(cx).await?;
        instance.hook(Lifecycle::Rendering, cx).await?;
        cx.computed_state.prefetch().await;
        let values = RenderValues {
            instance,
            state: std::mem::take(&mut cx.computed_state),
        };
        let (html, pending, values) = self.view(registration, data, cx, memo, values)?;
        cx.computed_state = values.state;
        cx.computed_state.flush().await?;
        Ok((html, pending, values.instance))
    }

    fn view(
        &self,
        registration: &Registration,
        mut data: Value,
        cx: &Cx,
        memo: &Memo,
        values: RenderValues,
    ) -> Result<(String, Vec<Pending>, RenderValues)> {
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
        let mut view: View = laravel::view::view(name, data);
        if let Some(slot) = memo.extra.get("oxwireSlot").and_then(Value::as_str) {
            view = view.with_html("slot", Html::raw(slot));
        }
        let mut frame = Frame::new(self.budget.clone(), memo.origin.clone(), String::new(), false);
        frame.inline = inline;
        frame.computed = Some(values);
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
        let values = frame.computed.ok_or_else(|| protocol(Error::Dehydrate))?;
        Ok((rendered?.into_string(), frame.pending, values))
    }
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
