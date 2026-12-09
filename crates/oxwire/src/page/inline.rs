//! Synchronous Blade frames alternate with asynchronous lifecycle stages on the request task.

use std::borrow::Cow;

use laravel::context::Context;
use oxblade::engine::{RenderBudget, RenderState};
use oxblade::extend::StructuralRender;
use oxblade_laravel::{RenderedView, render_view_marked_with_request_and_values, render_view_with_request};

use super::*;
use crate::islands::{Binding, Resolved};

struct RequestState {
    runtime: Arc<Runtime>,
    request: Arc<crate::guard::RequestHead>,
    security_request: Option<Arc<Request>>,
    security_context: Option<Context>,
}

impl RequestState {
    fn render(&self, budget: Arc<Budget>) -> Render<'_> {
        Render {
            runtime: &self.runtime,
            budget,
            request: &self.request,
            security_request: self.security_request.as_ref(),
            security_context: self.security_context.as_ref(),
        }
    }
}

struct Parent {
    id: String,
    retained: Kids,
    state: Value,
}

// Only resolver-backed children need metadata beyond the public descriptor.
// The map is signed alongside kids, never read from the client hint map.
const CHILD_REGISTRATIONS: &str = "childRegistrations";

fn child_registration<'a>(memo: &'a Memo, key: &str) -> Option<&'a str> {
    memo.extra.get(CHILD_REGISTRATIONS)?.get(key)?.as_str()
}

pub(super) struct RenderedChild {
    pub(super) descriptor: ChildDescriptor,
    pub(super) registration: Option<String>,
}

#[derive(Default)]
pub(super) struct Children {
    kids: Kids,
    registrations: Props,
    pub(super) hints: Hints,
    pub(super) fragments: Vec<String>,
    occurrences: BTreeMap<(String, String), u32>,
}

impl Children {
    fn insert_registration(&mut self, key: &str, registration: Option<String>) {
        if let Some(registration) = registration {
            self.registrations
                .insert(key.to_owned(), Value::String(registration));
        }
    }

    pub(super) fn replace_kids(&mut self, memo: &mut Memo) {
        memo.kids = std::mem::take(&mut self.kids);
        if self.registrations.is_empty() {
            memo.extra.shift_remove(CHILD_REGISTRATIONS);
        } else {
            memo.extra.insert(
                CHILD_REGISTRATIONS.into(),
                Value::Object(std::mem::take(&mut self.registrations)),
            );
        }
    }

    fn extend_kids(self, memo: &mut Memo, retained: &mut Kids) -> Vec<String> {
        if self.kids.is_empty() {
            return self.fragments;
        }
        let mut registrations = match memo.extra.shift_remove(CHILD_REGISTRATIONS) {
            Some(Value::Object(registrations)) => registrations,
            _ => Props::new(),
        };
        // A new child can replace a resolver-backed child at the same key.
        registrations.retain(|key, _| !self.kids.contains_key(key));
        registrations.extend(self.registrations);
        retained.extend(self.kids.clone());
        memo.kids.extend(self.kids);
        if !registrations.is_empty() {
            memo.extra
                .insert(CHILD_REGISTRATIONS.into(), Value::Object(registrations));
        }
        self.fragments
    }
}

pub(super) struct FrameState {
    request: Arc<RequestState>,
    memo: Memo,
    depth: usize,
    parent: Option<Arc<Parent>>,
    children: Children,
    error: Option<laravel::Error>,
    selected: Option<(Arc<Binding>, crate::Island)>,
    selected_html: Option<Result<MarkedHtml>>,
}

impl FrameState {
    fn new(request: Arc<RequestState>, memo: &Memo, depth: usize, parent: Option<Parent>) -> Self {
        Self {
            request,
            memo: memo.clone(),
            depth,
            parent: parent.map(Arc::new),
            children: Children::default(),
            error: None,
            selected: None,
            selected_html: None,
        }
    }

    fn reject_render_input(&mut self, message: &'static str) -> BladeError {
        // Blade's diagnostic crosses the view adapter. Preserve the HTTP
        // response on this frame, just like an error from a nested child.
        self.error
            .get_or_insert_with(|| laravel::abort_with(422, message));
        blade_error(message)
    }
}

const INVALID_ATTRIBUTE_NAME: &str = "invalid Oxwire mount or default attribute name";

// Only Oxwire's mount handlers create these errors. Blade may reject an
// attribute expression before calling a handler; that remains a render error.
pub(super) enum MountInputError {
    AttributeName,
    DirectiveProps,
    MissingProvenance,
}

impl MountInputError {
    fn message(self) -> &'static str {
        match self {
            Self::AttributeName => INVALID_ATTRIBUTE_NAME,
            Self::DirectiveProps => "Oxwire directive props must be an object",
            Self::MissingProvenance => "missing Oxwire mount attribute provenance",
        }
    }

    fn into_http(self) -> laravel::Error {
        laravel::abort_with(422, self.message())
    }

    pub(super) fn reject(self) -> BladeError {
        reject_render_input(self.message())
    }
}

pub(super) fn reject_attribute_name() -> BladeError {
    reject_render_input(INVALID_ATTRIBUTE_NAME)
}

pub(super) fn reject_render_input(message: &'static str) -> BladeError {
    FRAME
        .try_with(|frame| {
            frame
                .borrow_mut()
                .dispatch
                .as_mut()
                .map(|dispatch| dispatch.reject_render_input(message))
        })
        .ok()
        .flatten()
        .unwrap_or_else(|| blade_error(message))
}

pub(super) fn html(rendered: RenderedView) -> Result<Html> {
    match rendered {
        RenderedView::Html(html) => Ok(html),
        RenderedView::PlainText(_) => Err(laravel::abort_with(500, "Oxwire mounts require HTML views")),
    }
}

pub(super) fn region_budget() -> Result<RenderBudget> {
    crate::runtime::check_request_poison()?;
    crate::runtime::BLADE_BUDGET
        .try_with(RenderBudget::from_shared)
        .map_err(|_| laravel::abort_with(500, "Oxwire Blade render entered without admission"))
}

fn blade_request(markers: bool) -> Result<RequestContext<'static>> {
    Ok(RequestContext::default().with_budget(
        region_budget()?
            .with_render_state(RenderState::with_shared_sections())
            .with_extension(StructuralRender::new().markers(markers)),
    ))
}

fn component_request<'r, 'a>(
    request: &'r RequestContext<'a>,
    config: &OxwireConfig,
) -> Result<Cow<'r, RequestContext<'a>>> {
    if config.inject_morph_markers == writes_markers(request) {
        return Ok(Cow::Borrowed(request));
    }
    let mut scoped = request.clone();
    scoped.budget = Some(
        request_budget(request)?
            .clone()
            .with_extension(StructuralRender::new().markers(config.inject_morph_markers)),
    );
    Ok(Cow::Owned(scoped))
}

fn writes_markers(request: &RequestContext<'_>) -> bool {
    request
        .extension::<StructuralRender>()
        .is_some_and(StructuralRender::__adapter_writes_markers)
}

pub(super) fn render_blade(view: &View, request: &RequestContext<'_>) -> Result<RenderedView> {
    render_view_with_request(view, request).map_err(blade_failure)
}

pub(super) fn request_budget<'r>(request: &'r RequestContext<'_>) -> Result<&'r RenderBudget> {
    request
        .budget
        .as_ref()
        .ok_or_else(|| laravel::abort_with(500, "Oxwire Blade request requires a budget"))
}

pub(super) fn render_marked(
    view: &View,
    request: &RequestContext<'_>,
    native: BladeValues<'static>,
) -> Result<MarkedHtml> {
    render_view_marked_with_request_and_values(view, request, native).map_err(blade_failure)
}

pub(super) fn blade_failure(error: laravel::Error) -> laravel::Error {
    for cause in error.chain() {
        let Some(blade) = cause.downcast_ref::<BladeError>() else {
            continue;
        };
        let status = match blade.kind {
            ErrorKind::Limit if blade.limit_kind().is_some_and(|kind| kind.is_budget()) => {
                crate::runtime::poison_request();
                Error::Limit.status()
            }
            ErrorKind::Limit => {
                tracing::error!(kind = ?blade.limit_kind(), diagnostic = %blade, "Oxwire Blade template limit exceeded");
                500
            }
            _ => continue,
        };
        return laravel::Error::new(status, blade.clone());
    }
    error
}

fn region_failure(error: laravel::Error) -> laravel::Error {
    if error.chain().any(|cause| {
        cause.downcast_ref::<BladeError>().is_some_and(|blade| {
            blade.kind == ErrorKind::Load && blade.message.starts_with("missing or stale region selection")
        })
    }) {
        protocol(Error::Snapshot)
    } else {
        blade_failure(error)
    }
}

/// Renders an HTML Blade view from an admitted Oxwire lifecycle hook or action.
///
/// Use this instead of Laravel's ordinary `View::render` to spend from the
/// same output, iteration, expansion and work allowance as the component views.
/// The hook view has its own stacks and once keys. It cannot mount Oxwire tags
/// or capture Oxwire effects. Page asset directives still claim their slots
/// in the enclosing page, even if the caller discards the returned HTML.
///
/// ```no_run
/// fn render_receipt() -> oxwire::Result<laravel::view::Html> {
///     oxwire::render_hook_view(&laravel::view::view("receipt", ()))
/// }
/// ```
pub fn render_hook_view(view: &View) -> Result<Html> {
    let request = blade_request(false)?;
    crate::runtime::in_place(|| {
        crate::runtime::sync_lifecycle(|| render_blade(view, &request).and_then(html))
    })
}

/// Render trusted Blade markup for a marked transport, such as a stream frame.
///
/// Like [`render_hook_view`], this spends the current request's Blade budget.
/// Use [`crate::Stream::append_marked`] or [`crate::Stream::replace_marked`] to
/// send the carrier without converting it to template text.
/// ```no_run
/// # async fn action(cx: &oxwire::Cx) -> oxwire::Result<()> {
/// let markup = oxwire::render_hook_view_marked(&laravel::view::view("receipt", ()))?;
/// cx.stream("status").replace_marked(markup).await
/// # }
/// ```
pub fn render_hook_view_marked(view: &View) -> Result<MarkedHtml> {
    // Check admission before reading the active app's configuration.
    let budget = region_budget()?;
    let markers = laravel::config().section::<OxwireConfig>().inject_morph_markers;
    let request = RequestContext::default().with_budget(
        budget
            .with_render_state(RenderState::with_shared_sections())
            .with_extension(StructuralRender::new().markers(markers)),
    );
    in_place(|| crate::runtime::sync_lifecycle(|| render_marked(view, &request, BladeValues::new())))
}

pub(crate) fn finalize_hook_view(markup: MarkedHtml) -> Result<String> {
    finalize(markup, &region_budget()?)
}

fn render_view<T>(frame: Frame, render: impl FnOnce() -> Result<T>) -> (Result<T>, Frame) {
    let (rendered, mut frame) = sync_scoped(frame, || {
        check()?;
        let rendered = render();
        check()?;
        rendered
    });
    let failure = frame.dispatch.as_mut().and_then(|state| state.error.take());
    (frame.check_update_url().and(failure.map_or(rendered, Err)), frame)
}

pub(super) fn page(
    runtime: &Arc<Runtime>,
    budget: &Arc<Budget>,
    parts: Arc<crate::guard::RequestHead>,
    memo: &Memo,
    document: Document,
    mut frame: Frame,
) -> Result<(String, Frame, bool, Option<crate::component::PageResponse>)> {
    in_place(|| {
        let state = Arc::new(RequestState {
            runtime: runtime.clone(),
            request: parts,
            security_request: frame.security_request.take(),
            security_context: None,
        });
        let request = blade_request(false)?;
        let blade_budget = request_budget(&request)?;
        let (view, mutator) = match document {
            Document::View(view, _) => (*view, None),
            Document::Full(options) => {
                let memo = frame.mount_memo(memo.clone())?;
                budget.next_mount().ok_or_else(|| protocol(Error::Limit))?;
                let (markup, _, slots, presentation) = mount(
                    &state,
                    budget,
                    Mount {
                        name: options.name.clone(),
                        key: None,
                        props: Props::new(),
                        template_attributes: true,
                        forwarded: BTreeSet::new(),
                        slots: TagSlots::new(),
                        page: Some(options.load),
                    },
                    &memo,
                    None,
                    None,
                    1,
                    &request,
                )?;
                let mutator = presentation.response.clone();
                let component_request = component_request(&request, &runtime.config)?;
                let markup = trim_page_markup(markup, &component_request)?;
                let view = layout_view(
                    &options,
                    &runtime.config,
                    presentation,
                    markup,
                    slots,
                    blade_budget,
                )?;
                (view, mutator)
            }
            #[cfg(feature = "testing")]
            Document::Test(name, props) => {
                let memo = frame.mount_memo(memo.clone())?;
                budget.next_mount().ok_or_else(|| protocol(Error::Limit))?;
                let (html, _, _, _) = mount(
                    &state,
                    budget,
                    Mount {
                        name,
                        key: None,
                        props,
                        template_attributes: true,
                        forwarded: BTreeSet::new(),
                        slots: TagSlots::new(),
                        page: None,
                    },
                    &memo,
                    None,
                    None,
                    1,
                    &request,
                )?;
                return Ok((finalize(html, blade_budget)?, frame, true, None));
            }
        };
        frame.dispatch = Some(FrameState::new(state, memo, 1, None));
        let (rendered, mut frame) = render_view(frame, || {
            render_blade(&view, &request)
                .and_then(html)
                .map(Html::into_string)
        });
        let html = rendered?;
        budget.effects.stage(std::mem::take(&mut frame.captures), None)?;
        Ok((html, frame, budget.count.load(Ordering::Relaxed) != 0, mutator))
    })
}

fn is_island_child(key: &str) -> bool {
    key.starts_with("oxwire-island:")
}

const FACTS_VIEW: &str = "oxwire-inline::island-request";

// Enter a package-owned, output-free view through Laravel so the adapter
// builds its current request facts exactly as it does for a root render.
pub(super) fn selected_region(request: &RequestContext<'_>) -> oxblade::error::Result<()> {
    let (binding, island) = FRAME
        .try_with(|frame| {
            frame
                .borrow_mut()
                .dispatch
                .as_mut()
                .and_then(|state| state.selected.take())
        })
        .ok()
        .flatten()
        .ok_or_else(|| blade_error("selected island entry requires an active selection"))?;
    let selected = oxblade::region::RegionState::new(crate::islands::Selected(island));
    let values = FRAME.with(|frame| {
        let frame = frame.borrow();
        native_values(&frame.attributes, &frame.island_markup, request_budget(request)?)
    });
    let rendered = values.and_then(|values| {
        oxblade_laravel::render_region_marked_with_request_and_values(
            &binding.selection,
            &selected,
            request,
            values,
        )
        .map_err(region_failure)
    });
    FRAME.with(|frame| {
        if let Some(state) = frame.borrow_mut().dispatch.as_mut() {
            state.selected_html = Some(rendered);
        }
    });
    Ok(())
}

pub(super) fn tag(
    name: String,
    mut props: Props,
    slots: TagSlots,
    template_attributes: bool,
    forwarded: BTreeSet<String>,
    request: &RequestContext<'_>,
) -> oxblade::error::Result<TagMarkup> {
    if crate::runtime::in_lifecycle() {
        return Err(blade_error(
            "Oxwire component tags cannot render inside a lifecycle hook",
        ));
    }
    let key = template_attributes
        .then(|| {
            props
                .shift_remove("wire:key")
                .or_else(|| props.shift_remove("key"))
                .and_then(|value| match value {
                    Value::String(s) => Some(s),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
        })
        .flatten();
    let (state, budget, memo, depth, parent, encoded) = FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            let budget = frame.budget.clone();
            if frame.placeholder {
                return Err(blade_error("Oxwire placeholders cannot mount a component"));
            }
            if frame.capturing_effect {
                return Err(blade_error("Oxwire effect bodies cannot contain component tags"));
            }
            let scope = frame.islands.child_scope.clone();
            let state = frame
                .dispatch
                .as_mut()
                .ok_or_else(|| blade_error("Oxwire tags require an admitted view or component route"))?;
            if state.error.is_some() {
                return Err(blade_error("Oxwire cannot mount after an earlier child failed"));
            }
            let key = key.clone().unwrap_or_else(|| {
                let index = state
                    .children
                    .occurrences
                    .entry((scope.clone(), name.clone()))
                    .or_default();
                let key = format!("{name}-{index}");
                *index += 1;
                key
            });
            let encoded = if scope.is_empty() {
                if is_island_child(&key) {
                    crate::encode_child_key(&format!("\0{key}"))
                } else {
                    crate::encode_child_key(&key)
                }
            } else {
                format!("oxwire-island:{scope}:{}", crate::encode_child_key(&key))
            };
            if state.parent.is_some() && state.children.kids.contains_key(&encoded) {
                return Err(blade_error("duplicate Oxwire child key"));
            }
            Ok::<_, BladeError>((
                state.request.clone(),
                budget,
                state.memo.clone(),
                state.depth,
                state.parent.clone(),
                encoded,
            ))
        })
        .map_err(|_| blade_error("Oxwire tags must render in its web middleware"))??;
    // No FRAME borrow is held across child hooks or nested rendering.
    let result = (|| -> Result<TagMarkup> {
        check()?;
        let blade_budget = request_budget(request)?;
        let memo = FRAME.with(|frame| frame.borrow().mount_memo(memo))?;
        budget.next_mount().ok_or_else(|| protocol(Error::Limit))?;
        if depth > state.runtime.config.max_mount_depth {
            return Err(protocol(Error::Limit));
        }
        let mut fragments = Vec::new();
        let (markup, child) = if let Some((parent, child)) = parent
            .as_ref()
            .and_then(|p| p.retained.get(&encoded).map(|child| (p, child)))
            .filter(|(_, c)| c.name == name)
        {
            // Validate evaluated values against the signed child's original
            // registration, never by calling a missing-component resolver again.
            let target = child_registration(&memo, &encoded);
            let registration = state.runtime.static_component(target.unwrap_or(&child.name));
            validate_mount_props(
                &state.runtime,
                registration,
                &props,
                template_attributes,
                &forwarded,
            )?;
            for (slot, content) in slots {
                let copy = content.forward_copy(blade_budget).map_err(marked_failure)?;
                let fragment = slot_fragment(&slot, &child.id, Some(&parent.id), Some(copy), blade_budget)?;
                let fragment = finalize(fragment, blade_budget)?;
                budget.charge(fragment.len())?;
                fragments.push(fragment);
            }
            let model = model_attribute(&props)
                .map(|(_, path)| (path.to_owned(), get_outer(Some(&parent.state), path)));
            budget
                .seeds
                .lock()
                .map_err(|_| protocol(Error::Dehydrate))?
                .insert(child.id.clone(), ChildSeed { props, model });
            (
                clean_html(stub(child, &encoded), blade_budget)?,
                RenderedChild {
                    descriptor: child.clone(),
                    registration: target.map(str::to_owned),
                },
            )
        } else {
            let item = Mount {
                name,
                key,
                props,
                template_attributes,
                forwarded,
                slots,
                page: None,
            };
            let (markup, child, _, _) = mount(
                &state,
                &budget,
                item,
                &memo,
                parent.as_ref().map(|p| ParentLink(p.id.clone(), encoded.clone())),
                parent.as_ref().map(|p| &p.state),
                depth,
                request,
            )?;
            (markup, child)
        };
        if parent.is_some() {
            FRAME.with(|frame| {
                let mut frame = frame.borrow_mut();
                let children = &mut frame
                    .dispatch
                    .as_mut()
                    .ok_or_else(|| protocol(Error::Child))?
                    .children;
                let RenderedChild {
                    descriptor,
                    registration,
                } = child;
                children.hints.insert(
                    encoded.clone(),
                    ChildHint(descriptor.tag.clone(), descriptor.id.clone()),
                );
                children.fragments.append(&mut fragments);
                children.insert_registration(&encoded, registration);
                if children.kids.insert(encoded, descriptor).is_some() {
                    return Err(protocol(Error::Child));
                }
                Ok(())
            })?;
        }
        // The enclosing host is outside Livewire's component render scope.
        // Deliver the child's response before entering the unmarked view.
        if state.runtime.config.inject_morph_markers && !writes_markers(request) {
            Ok(TagMarkup::Host(finalize(markup, blade_budget)?))
        } else {
            Ok(TagMarkup::Component(markup))
        }
    })();
    result.map_err(|error| {
        FRAME.with(|frame| {
            if let Some(state) = frame.borrow_mut().dispatch.as_mut()
                && state.error.is_none()
            {
                state.error = Some(error);
            }
        });
        blade_error("Oxwire inline child failed")
    })
}

pub(super) fn validate_mount_props(
    runtime: &Runtime,
    registration: Option<&Registration>,
    props: &Props,
    template_attributes: bool,
    forwarded: &BTreeSet<String>,
) -> Result<()> {
    let layout = registration.and_then(|entry| runtime.mount_layout(entry));
    let declared = |key: &String| layout.is_some_and(|layout| layout.declares(key));
    if forwarded.iter().all(declared) && (template_attributes || props.keys().all(declared)) {
        Ok(())
    } else {
        Err(MountInputError::AttributeName.into_http())
    }
}

#[allow(clippy::too_many_arguments)]
fn mount(
    state: &Arc<RequestState>,
    budget: &Arc<Budget>,
    item: Mount,
    page: &Memo,
    parent: Option<ParentLink>,
    parent_state: Option<&Value>,
    depth: usize,
    request: &RequestContext<'_>,
) -> Result<(
    MarkedHtml,
    RenderedChild,
    LayoutSlots,
    crate::component::PagePresentation,
)> {
    if depth > state.runtime.config.max_mount_depth {
        return Err(protocol(Error::Limit));
    }
    let blade_budget = request_budget(request)?;
    let render = state.render(budget.clone());
    let (mut mounted, instance) = wait(render.prepare_mount(item, page, parent, parent_state))?;
    mounted.cx.island_mount = true;
    let (view, children) = if mounted.cx.skip_render {
        let html = if let Some((defer, expression, params)) = &mounted.placeholder {
            let skeleton = render.placeholder(
                mounted.registration,
                instance.as_ref(),
                &mounted.memo,
                params,
                request,
            )?;
            let decorated = splice_root(
                skeleton.html().as_str(),
                &[(if *defer { "x-init" } else { "x-intersect" }, expression)],
            )
            .map_err(protocol)?;
            insert_root_markup(skeleton, decorated, blade_budget)?
        } else {
            clean_html(
                mounted
                    .cx
                    .replacement_html
                    .take()
                    .unwrap_or_else(|| "<div></div>".into()),
                blade_budget,
            )?
        };
        (
            ComponentView {
                ran_view: false,
                html,
                instance,
                slots: LayoutSlots::new(),
                captures: Captures::new(),
            },
            Children::default(),
        )
    } else {
        // Livewire enters component scope on its render event, not while
        // evaluating a lazy placeholder. A placeholder inherits its caller.
        let request = component_request(request, &state.runtime.config)?;
        let prepared = wait(Render::prepare_component_view(instance, &mut mounted.cx))?;
        component_view(
            state,
            &render,
            mounted.registration,
            prepared,
            &mut mounted.cx,
            &mut mounted.memo,
            &mounted.slots,
            Kids::new(),
            depth + 1,
            &request,
            None,
        )?
    };
    budget.charge(view.html.html().as_str().len())?;
    wait(render.finish_mount(mounted, view, children, blade_budget))
}

#[allow(clippy::too_many_arguments)]
fn component_view(
    state: &Arc<RequestState>,
    render: &Render<'_>,
    registration: &Registration,
    prepared: PreparedView,
    cx: &mut Cx,
    memo: &mut Memo,
    slots: &TagSlots,
    retained: Kids,
    depth: usize,
    request: &RequestContext<'_>,
    resolved: Option<&mut Resolved>,
) -> Result<(ComponentView, Children)> {
    let PreparedView {
        selection,
        data,
        fields,
        instance,
    } = prepared;
    let blade_budget = request_budget(request)?;
    let inputs = wait(async {
        cx.computed_state.prefetch().await;
        Ok(ViewInputs {
            slots,
            blade_budget,
            selection,
            data,
            values: Render::render_values(instance, cx, memo, fields)?,
        })
    })?;
    let parent = Parent {
        id: memo.id.clone(),
        retained,
        state: inputs.values.instance.state()?,
    };
    let mut children = Children::default();
    let rendered = render.view_sync(
        registration,
        inputs,
        cx,
        memo,
        resolved,
        |view, mut frame, memo| {
            frame.dispatch = Some(FrameState::new(state.clone(), memo, depth, Some(parent)));
            let native = native_values(&frame.attributes, &frame.island_markup, blade_budget);
            let (result, mut frame) = render_view(frame, || render_marked(view, request, native?));
            if let Some(mut state) = frame.dispatch.take() {
                if let Some(parent) = state.parent {
                    for (key, child) in &parent.retained {
                        if let Some((scope, _)) = key
                            .strip_prefix("oxwire-island:")
                            .and_then(|key| key.split_once(':'))
                            && (frame.islands.skipped.contains(scope)
                                || scope
                                    .match_indices('.')
                                    .any(|(at, _)| frame.islands.skipped.contains(&scope[..at])))
                            && let std::collections::btree_map::Entry::Vacant(entry) =
                                state.children.kids.entry(key.clone())
                        {
                            entry.insert(child.clone());
                            state.children.insert_registration(
                                key,
                                child_registration(&state.memo, key).map(str::to_owned),
                            );
                        }
                    }
                }
                children = state.children;
            }
            (result, frame)
        },
    )?;
    wait(cx.computed_state.flush())?;
    Ok((rendered, children))
}

impl Render<'_> {
    pub(crate) fn remint_island(
        &self,
        memo: &Memo,
        registration: &Registration,
        descriptor: &oxblade::region::SelectionDescriptor,
    ) -> Result<(oxblade::region::RegionSelection, Option<Arc<str>>)> {
        in_place(|| {
            check()?;
            // Recover only server-owned sources, without invoking with(),
            // composers or the component lifecycle during authentication.
            let source = self.registered_inline_source(registration, memo)?;
            let mut frame = Frame::new(self.budget.clone(), String::new(), String::new(), false);
            frame.inline = source.clone();
            frame.checking_island = true;
            let (result, _) = sync_scoped(frame, || {
                oxblade_laravel::remint_region_selection_with_budget(descriptor, &region_budget()?)
                    .map_err(region_failure)
            });
            Ok((result?, source))
        })
    }

    pub(crate) fn check_island_selections(&self, resolved: &Resolved) -> Result<()> {
        let mut targets = resolved.targets().peekable();
        if targets.peek().is_none() {
            return Ok(());
        }
        in_place(|| {
            let budget = region_budget()?;
            let mut seen = std::collections::HashSet::new();
            for binding in targets {
                if !seen.insert(&binding.selection) {
                    continue;
                }
                check()?;
                let mut frame = Frame::new(self.budget.clone(), String::new(), String::new(), false);
                frame.inline = binding.source.clone();
                frame.checking_island = true;
                let (result, _) = sync_scoped(frame, || {
                    oxblade_laravel::check_region_selection_with_budget(&binding.selection, &budget)
                });
                result.map_err(region_failure)?;
            }
            Ok(())
        })
    }

    fn request_state(&self, runtime: Arc<Runtime>) -> Arc<RequestState> {
        Arc::new(RequestState {
            runtime,
            request: Arc::clone(self.request),
            security_request: self.security_request.cloned(),
            security_context: self.security_context.cloned(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_islands(
        &self,
        runtime: Arc<Runtime>,
        registration: &Registration,
        instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &mut Memo,
        retained: &mut Kids,
        resolved: &mut Resolved,
        islands: impl IntoIterator<Item = crate::Island>,
    ) -> Result<Box<dyn Instance>> {
        in_place(|| {
            let state = self.request_state(runtime);
            self.islands_sync(
                &state,
                registration,
                instance,
                cx,
                memo,
                retained,
                resolved,
                islands,
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn islands_sync(
        &self,
        state: &Arc<RequestState>,
        registration: &Registration,
        mut instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &mut Memo,
        retained: &mut Kids,
        resolved: &mut Resolved,
        islands: impl IntoIterator<Item = crate::Island>,
    ) -> Result<Box<dyn Instance>> {
        for island in islands {
            let occurrences = memo.islands.clone();
            let visited = crate::islands::Inline::visited(memo).map_err(protocol)?;
            for (index, occurrence) in occurrences.iter().enumerate() {
                if occurrence["name"].as_str() != Some(&island.name) {
                    continue;
                }
                crate::runtime::check_request_poison()?;
                check()?;
                let token = occurrence["token"]
                    .as_str()
                    .ok_or_else(|| protocol(Error::Snapshot))?;
                let html = if let Some(content) = &island.content {
                    content.as_str().to_owned()
                } else {
                    let id = crate::islands::binding_id(memo, index).map_err(protocol)?;
                    let binding = resolved.get(id).map_err(protocol)?;
                    let fields = crate::runtime::user_callback(|| instance.view_fields())??;
                    let parent = Parent {
                        id: memo.id.clone(),
                        retained: retained.clone(),
                        state: crate::runtime::user_callback(|| instance.state())??,
                    };
                    let mut frame =
                        Frame::new(self.budget.clone(), memo.origin.clone(), String::new(), false);
                    frame.inline = binding.source.clone();
                    frame.attributes = component_attributes(memo);
                    let request = blade_request(self.runtime.config.inject_morph_markers)?;
                    let blade_budget = request_budget(&request)?;
                    frame.island_markup = component_markup(memo, &TagSlots::new(), blade_budget)?;
                    frame.computed = Some(Self::render_values(instance, cx, memo, fields)?);
                    frame.binding = Some(directives::BindingPolicy::new(registration, cx));
                    self.park_island_cx(&mut frame, cx, memo, registration);
                    frame.islands.component_id.clone_from(&memo.id);
                    frame.islands.mounting = island.mounts.contains(id);
                    frame.islands.known = visited.clone();
                    frame.islands.child_scope.clone_from(&binding.child_scope);
                    frame.islands.parents.clone_from(&binding.parents);
                    frame.islands.parents.push(id.to_owned());
                    let mut dispatch = FrameState::new(state.clone(), memo, 1, Some(parent));
                    dispatch.selected = Some((binding, island.clone()));
                    frame.dispatch = Some(dispatch);
                    // Livewire renders each selected occurrence as a separate Blade view.
                    // Share sections with its nested views, not with other occurrences or
                    // the component root. The admitted budget still spans all renders.
                    let (bridge, mut frame) = render_view(frame, || {
                        crate::runtime::user_callback(|| {
                            render_marked(&laravel::view::view(FACTS_VIEW, ()), &request, BladeValues::new())
                        })?
                    });
                    frame.restore_island_cx(cx)?;
                    let _ = bridge?;
                    let rendered = frame
                        .dispatch
                        .as_mut()
                        .and_then(|state| state.selected_html.take())
                        .ok_or_else(|| {
                            laravel::abort_with(500, "Oxwire island request view did not dispatch")
                        })?;
                    let mut values = frame.computed.ok_or_else(|| protocol(Error::Dehydrate))?;
                    if let Some(error) = values.error.take() {
                        return Err(error);
                    }
                    let rendered = finalize(rendered?, blade_budget)?;
                    frame
                        .islands
                        .finish(memo, self.runtime.keys()?, &self.runtime.islands, Some(resolved))
                        .map_err(protocol)?;
                    self.budget
                        .effects
                        .component(frame.captures, memo, &mut cx.effects)?;
                    if let Some(state) = frame.dispatch.take() {
                        let fragments = state.children.extend_kids(memo, retained);
                        finish_slots(memo, cx, fragments);
                    }
                    cx.computed_state = values.state;
                    instance = values.instance;
                    wait(cx.computed_state.flush())?;
                    rendered
                };
                let fragment = crate::islands::wrapped(&island.name, token, island.mode, &html);
                self.budget.charge(fragment.len())?;
                if island.stream {
                    let writer = cx.stream_writer.as_ref().ok_or_else(|| {
                        laravel::abort_with(500, "Oxwire streaming requires an update request")
                    })?;
                    wait(writer.island(&memo.id, &fragment))?;
                } else {
                    let fragments = cx
                        .effects
                        .extra
                        .entry("islandFragments")
                        .or_insert_with(|| json!([]));
                    if let Some(fragments) = fragments.as_array_mut() {
                        fragments.push(Value::String(fragment));
                    }
                }
            }
        }
        Ok(instance)
    }
}

impl Render<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update(
        &self,
        runtime: Arc<Runtime>,
        registration: &'static Registration,
        instance: Box<dyn Instance>,
        cx: &mut Cx,
        memo: &mut Memo,
        lazy_snapshot: Option<&crate::VerifiedSnapshot>,
        mut retained: Kids,
        send_listeners: bool,
        resolved: &mut Resolved,
        morphs: impl IntoIterator<Item = crate::Island>,
    ) -> Result<(Option<String>, Hints, Box<dyn Instance>)> {
        in_place(|| {
            let request = blade_request(self.runtime.config.inject_morph_markers)?;
            let blade_budget = request_budget(&request)?;
            let state = self.request_state(runtime);
            cx.island_mount = send_listeners;
            let replaced = cx.skip_render && cx.replacement_html.is_some();
            let (html, mut hints, instance) = if cx.skip_render {
                self.skipped_update(instance, cx, memo, &retained)?
            } else {
                // In Livewire 4.4.11, rendering runs before Blade and
                // rendered before dehydrate. Both can explicitly render
                // or stream islands, independent of the implicit morphs.
                let mut prepared = wait(Self::prepare_component_view(instance, cx))?;
                let islands = std::mem::take(&mut cx.island_calls);
                prepared.instance = self.islands_sync(
                    &state,
                    registration,
                    prepared.instance,
                    cx,
                    memo,
                    &mut retained,
                    resolved,
                    islands,
                )?;
                let slots = lazy_snapshot
                    .map(|snapshot| restore_slots(snapshot, blade_budget))
                    .transpose()?
                    .unwrap_or_default();
                let (view, children) = component_view(
                    &state,
                    self,
                    registration,
                    prepared,
                    cx,
                    memo,
                    &slots,
                    retained.clone(),
                    1,
                    &request,
                    Some(resolved),
                )?;
                self.budget.charge(view.html.html().as_str().len())?;
                let result = wait(self.finish_updated_view(view, cx, memo, children, blade_budget))?;
                retained.retain(|key, child| memo.kids.get(key) == Some(child));
                result
            };
            let islands = std::mem::take(&mut cx.island_calls);
            let mut instance = self.islands_sync(
                &state,
                registration,
                instance,
                cx,
                memo,
                &mut retained,
                resolved,
                islands.into_iter().chain(morphs),
            )?;
            // Replacement HTML drops the old child map, but pending island
            // renders above can still retain a child from the signed snapshot.
            if replaced && let Some(Value::Object(registrations)) = memo.extra.get_mut(CHILD_REGISTRATIONS) {
                registrations.retain(|key, _| memo.kids.contains_key(key));
                if registrations.is_empty() {
                    memo.extra.shift_remove(CHILD_REGISTRATIONS);
                }
            }
            hints.extend(
                retained
                    .into_iter()
                    .filter(|(key, child)| memo.kids.get(key) == Some(child))
                    .map(|(key, child)| (key, ChildHint(child.tag, child.id))),
            );
            wait(self.finish_update(registration, instance.as_mut(), cx, memo, send_listeners))?;
            Ok((html, hints, instance))
        })
    }
}
