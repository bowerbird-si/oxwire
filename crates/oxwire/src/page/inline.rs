//! Synchronous Blade frames alternate with asynchronous lifecycle stages on the request task.

use laravel::context::Context;
use oxblade::engine::{RenderBudget, RenderState};
use oxblade_laravel::{RenderedView, render_view_with_request};

use super::*;

struct RequestState {
    runtime: Arc<Runtime>,
    request: Parts,
    security_request: Option<Parts>,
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

#[derive(Default)]
pub(super) struct Children {
    pub(super) kids: Kids,
    pub(super) hints: Hints,
    pub(super) fragments: Vec<String>,
    occurrences: BTreeMap<String, u32>,
}

pub(super) struct FrameState {
    request: Arc<RequestState>,
    memo: Memo,
    depth: usize,
    parent: Option<Arc<Parent>>,
    children: Children,
    error: Option<laravel::Error>,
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
        }
    }
}

pub(super) fn html(rendered: RenderedView) -> Result<Html> {
    match rendered {
        RenderedView::Html(html) => Ok(html),
        RenderedView::PlainText(_) => Err(laravel::abort_with(500, "Oxwire mounts require HTML views")),
    }
}

fn blade_request() -> Result<RequestContext<'static>> {
    let budget = crate::runtime::BLADE_BUDGET
        .try_with(RenderBudget::from_shared)
        .map_err(|_| laravel::abort_with(500, "Oxwire Blade render entered without admission"))?;
    Ok(RequestContext {
        budget: Some(budget.with_render_state(RenderState::new())),
        ..Default::default()
    })
}

pub(super) fn render_blade(view: &View, request: &RequestContext<'_>) -> Result<RenderedView> {
    render_view_with_request(view, request).map_err(|error| {
        let limit = error.chain().find_map(|cause| {
            cause
                .downcast_ref::<BladeError>()
                .filter(|error| error.kind == oxblade::error::ErrorKind::Limit)
        });
        match limit {
            Some(limit) => laravel::Error::new(Error::Limit.status(), limit.clone()),
            None => error,
        }
    })
}

/// Renders an HTML Blade view from an admitted Oxwire lifecycle hook or action.
///
/// Use this instead of Laravel's ordinary `View::render` to spend from the
/// same output, iteration, expansion and work allowance as the component views.
/// The hook view has its own stacks and once keys. It cannot mount Oxwire tags
/// or capture Oxwire effects.
///
/// ```no_run
/// fn render_receipt() -> oxwire::Result<laravel::view::Html> {
///     oxwire::render_hook_view(&laravel::view::view("receipt", ()))
/// }
/// ```
pub fn render_hook_view(view: &View) -> Result<Html> {
    let request = blade_request()?;
    crate::runtime::in_place(|| {
        crate::runtime::sync_lifecycle(|| render_blade(view, &request).and_then(html))
    })
}

fn render_view(view: &View, request: &RequestContext<'_>, frame: Frame) -> (Result<Html>, Frame) {
    let (rendered, mut frame) = sync_scoped(frame, || {
        check()?;
        let rendered = render_blade(view, request).and_then(html);
        check()?;
        rendered
    });
    let failure = frame.dispatch.as_mut().and_then(|state| state.error.take());
    (failure.map_or(rendered, Err), frame)
}

pub(super) fn page(
    runtime: &Arc<Runtime>,
    budget: &Arc<Budget>,
    parts: Parts,
    memo: &Memo,
    document: Document,
    mut frame: Frame,
) -> Result<(String, Frame, bool)> {
    in_place(|| {
        let state = Arc::new(RequestState {
            runtime: runtime.clone(),
            request: parts,
            security_request: frame.security_request.take(),
            security_context: None,
        });
        let request = blade_request()?;
        let view = match document {
            Document::View(view, _) => *view,
            Document::Full(mut options) => {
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
                        slots: LayoutSlots::new(),
                        page: Some(options.load),
                    },
                    memo,
                    None,
                    None,
                    1,
                    &request,
                )?;
                options.layout = presentation.layout.or(options.layout);
                options.title = presentation.title.or(options.title);
                layout_view(&options, &runtime.config, markup, slots)
            }
            #[cfg(feature = "testing")]
            Document::Test(name, props) => {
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
                        slots: LayoutSlots::new(),
                        page: None,
                    },
                    memo,
                    None,
                    None,
                    1,
                    &request,
                )?;
                return Ok((html, frame, true));
            }
        };
        frame.dispatch = Some(FrameState::new(state, memo, 1, None));
        let (rendered, mut frame) = render_view(&view, &request, frame);
        let mut html = rendered?.into_string();
        budget.effects.stage(
            &budget.nonce,
            &mut html,
            std::mem::take(&mut frame.captures),
            None,
        )?;
        Ok((html, frame, budget.count.load(Ordering::Relaxed) != 0))
    })
}

pub(super) fn tag(
    name: String,
    mut props: Props,
    slot: String,
    template_attributes: bool,
    forwarded: BTreeSet<String>,
    request: &RequestContext<'_>,
) -> oxblade::error::Result<String> {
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
    let (state, budget, memo, depth, parent, encoded, mut slots) = FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            let budget = frame.budget.clone();
            if frame.placeholder {
                return Err(blade_error("Oxwire placeholders cannot mount a component"));
            }
            if frame.capturing_effect {
                return Err(blade_error("Oxwire effect bodies cannot contain component tags"));
            }
            let slots = tag_slots(&frame, slot)?;
            let state = frame
                .dispatch
                .as_mut()
                .ok_or_else(|| blade_error("Oxwire tags require an admitted view or component route"))?;
            if state.error.is_some() {
                return Err(blade_error("Oxwire cannot mount after an earlier child failed"));
            }
            if !template_attributes || !forwarded.is_empty() {
                let registration = state
                    .request
                    .runtime
                    .component(&name)
                    .ok_or_else(|| blade_error("unknown Oxwire component"))?;
                if !forwarded.iter().all(|key| declared_mount_prop(registration, key))
                    || (!template_attributes
                        && !props.keys().all(|key| declared_mount_prop(registration, key)))
                {
                    return Err(blade_error(
                        "evaluated Oxwire mount maps accept only declared props",
                    ));
                }
            }
            let encoded = key.as_deref().map_or_else(
                || {
                    let index = state.children.occurrences.entry(name.clone()).or_default();
                    let key = crate::encode_child_key(&format!("{}-{index}", name));
                    *index += 1;
                    key
                },
                crate::encode_child_key,
            );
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
                slots,
            ))
        })
        .map_err(|_| blade_error("Oxwire tags must render in its web middleware"))??;
    // No FRAME borrow is held across child hooks or nested rendering.
    let result = (|| -> Result<String> {
        check()?;
        budget.next_mount().ok_or_else(|| protocol(Error::Limit))?;
        if depth > state.runtime.config.max_mount_depth {
            return Err(protocol(Error::Limit));
        }
        let mut anchors = String::new();
        for slot in slots.values_mut() {
            blade_effects::lift(&budget.nonce, slot, &mut anchors);
        }
        let mut fragments = Vec::new();
        let (markup, child) = if let Some((parent, child)) = parent
            .as_ref()
            .and_then(|p| p.retained.get(&encoded).map(|child| (p, child)))
            .filter(|(_, c)| c.name == name)
        {
            for (slot, content) in slots {
                let fragment = slot_fragment(&slot, &child.id, Some(&parent.id), Some(&content));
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
            (stub(child, &encoded), child.clone())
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
                children
                    .hints
                    .insert(encoded.clone(), ChildHint(child.tag.clone(), child.id.clone()));
                children.fragments.append(&mut fragments);
                if children.kids.insert(encoded, child).is_some() {
                    return Err(protocol(Error::Child));
                }
                Ok(())
            })?;
        }
        anchors.push_str(&markup);
        Ok(anchors)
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
    String,
    ChildDescriptor,
    LayoutSlots,
    crate::component::PagePresentation,
)> {
    if depth > state.runtime.config.max_mount_depth {
        return Err(protocol(Error::Limit));
    }
    let render = state.render(budget.clone());
    let (mut mounted, instance) = wait(render.prepare_mount(item, page, parent, parent_state))?;
    let (view, children) = if mounted.cx.skip_render {
        let html = if let Some((defer, expression, params)) = &mounted.placeholder {
            let skeleton = render.placeholder(
                mounted.registration,
                instance.as_ref(),
                &mounted.memo,
                params,
                request,
            )?;
            splice_root(
                &skeleton,
                &[(if *defer { "x-init" } else { "x-intersect" }, expression)],
            )
            .map_err(protocol)?
        } else {
            mounted
                .cx
                .replacement_html
                .take()
                .unwrap_or_else(|| "<div></div>".into())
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
        component_view(
            state,
            &render,
            mounted.registration,
            instance,
            &mut mounted.cx,
            &mounted.memo,
            Kids::new(),
            depth + 1,
            request,
        )?
    };
    budget.charge(view.html.len())?;
    wait(render.finish_mount(mounted, view, children))
}

#[allow(clippy::too_many_arguments)]
fn component_view(
    state: &Arc<RequestState>,
    render: &Render<'_>,
    registration: &Registration,
    instance: Box<dyn Instance>,
    cx: &mut Cx,
    memo: &Memo,
    retained: Kids,
    depth: usize,
    request: &RequestContext<'_>,
) -> Result<(ComponentView, Children)> {
    let inputs = wait(Render::prepare_component_view(instance, cx, memo))?;
    let parent = Parent {
        id: memo.id.clone(),
        retained,
        state: inputs.values.instance.state()?,
    };
    let mut children = Children::default();
    let rendered = render.view_sync(registration, inputs, cx, memo, |view, mut frame| {
        frame.dispatch = Some(FrameState::new(state.clone(), memo, depth, Some(parent)));
        let (result, mut frame) = render_view(view, request, frame);
        if let Some(state) = frame.dispatch.take() {
            children = state.children;
        }
        (result, frame)
    })?;
    wait(cx.computed_state.flush())?;
    Ok((rendered, children))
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
        retained: Kids,
        send_listeners: bool,
    ) -> Result<(Option<String>, Hints, Box<dyn Instance>)> {
        in_place(|| {
            let (html, hints, mut instance) = if cx.skip_render {
                self.skipped_update(instance, cx, memo, &retained)?
            } else {
                let request = blade_request()?;
                let state = Arc::new(RequestState {
                    runtime,
                    request: self.request.clone(),
                    security_request: self.security_request.cloned(),
                    security_context: self.security_context.cloned(),
                });
                let (view, children) = component_view(
                    &state,
                    self,
                    registration,
                    instance,
                    cx,
                    memo,
                    retained,
                    1,
                    &request,
                )?;
                self.budget.charge(view.html.len())?;
                wait(self.finish_updated_view(view, cx, memo, children))?
            };
            wait(self.finish_update(registration, instance.as_mut(), cx, memo, send_listeners))?;
            Ok((html, hints, instance))
        })
    }
}
