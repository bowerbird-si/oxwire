//! Throwaway experiment. Only full-page component routes and update rendering opt in.
//! Ordinary RecordedView routes still use discovery and replay.
#[cfg(not(feature = "spike-in-place"))]
use futures_util::FutureExt as _;
use laravel::context::Context;
use oxblade_laravel::render_view_with_request;
use tokio::runtime::Handle;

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
struct Children {
    kids: Kids,
    hints: Hints,
    fragments: Vec<String>,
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

pub(super) fn active() -> bool {
    FRAME
        .try_with(|frame| frame.borrow().inline_mount.is_some())
        .unwrap_or_default()
}

pub(super) fn enabled() -> bool {
    !cfg!(feature = "spike-in-place")
        || matches!(
            Handle::try_current().map(|handle| handle.runtime_flavor()),
            Ok(tokio::runtime::RuntimeFlavor::MultiThread),
        )
}

#[cfg(feature = "spike-in-place")]
async fn blocking<T>(run: impl FnOnce() -> Result<T>) -> Result<T> {
    // Stay in the request's poll and on its thread, but exit Tokio's entered
    // runtime around synchronous Blade. Only wait() re-enters it.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tokio::task::block_in_place(run))).map_err(
        |_| {
            tracing::error!("in-place Oxwire render panicked");
            laravel::abort(500)
        },
    )?
}

#[cfg(not(feature = "spike-in-place"))]
async fn blocking<T: Send + 'static>(run: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let context = Context::current().ok_or_else(|| laravel::abort(500))?;
    let span = tracing::Span::current();
    tokio::task::spawn_blocking(move || {
        let _entered = span.enter();
        // Install Laravel's request task-locals during the synchronous render.
        // This single poll does NOT enter Tokio's async executor. In particular
        // a blade prefix callback can use block_on and then recurse in Blade.
        context
            .scope(async move { run() })
            .now_or_never()
            .ok_or_else(|| laravel::abort(500))?
    })
    .await
    .map_err(|error| {
        tracing::error!(%error, "inline Oxwire render failed to join");
        laravel::abort(500)
    })?
}

fn wait<F: Future>(future: F) -> F::Output {
    // Do not call any synchronous view rendering from these futures.
    // A nested block_on while this future is being polled would panic.
    Handle::current().block_on(future)
}

fn render_view(view: &View, request: &RequestContext<'_>, frame: Frame) -> (Result<Html>, Frame) {
    let (rendered, mut frame) = sync_scoped(frame, || {
        render_view_with_request(view, request).and_then(replay::html)
    });
    let failure = frame.inline_mount.as_mut().and_then(|state| state.error.take());
    (failure.map_or(rendered, Err), frame)
}

pub(super) fn page(
    runtime: Arc<Runtime>,
    budget: Arc<Budget>,
    request: Parts,
    security_request: Option<Parts>,
    memo: Memo,
    options: FullPage,
    mut frame: Frame,
) -> impl Future<Output = Result<(String, Frame, bool, Arc<Budget>)>> {
    blocking(move || {
        let state = Arc::new(RequestState {
            runtime,
            request,
            security_request,
            security_context: None,
        });
        let request = RequestContext {
            budget: Some(replay::budget(&state.runtime.config)),
            ..Default::default()
        };
        budget.next_mount().ok_or_else(|| protocol(Error::Limit))?;
        let (markup, _, slots) = mount(
            &state,
            &budget,
            Pending {
                address: None,
                original_props: Props::new(),
                name: options.name.clone(),
                key: None,
                props: Props::new(),
                slots: LayoutSlots::new(),
                slot_children: Vec::new(),
                marker: String::new(),
                page: Some(options.load),
            },
            &memo,
            None,
            None,
            1,
            &request,
        )?;
        let view = layout_view(&options, &state.runtime.config, markup, slots);
        frame.inline_mount = Some(FrameState::new(state, &memo, 1, None));
        let (html, mut frame) = render_view(&view, &request, frame);
        let mut html = html?.into_string();
        budget.effects.stage(
            &budget.nonce,
            &mut html,
            std::mem::take(&mut frame.captures),
            None,
        )?;
        Ok((html, frame, true, budget))
    })
}

pub(super) fn tag(
    name: String,
    mut props: Props,
    slot: String,
    request: &RequestContext<'_>,
) -> oxblade::error::Result<String> {
    let key = props
        .shift_remove("wire:key")
        .or_else(|| props.shift_remove("key"))
        .and_then(|value| match value {
            Value::String(s) => Some(s),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
    let (state, budget, memo, depth, parent, encoded, mut slots) = FRAME.with(|frame| {
        let mut frame = frame.borrow_mut();
        let budget = frame.budget.clone();
        let slots = tag_slots(&frame, slot)?;
        let state = frame
            .inline_mount
            .as_mut()
            .ok_or_else(|| blade_error("missing inline render frame"))?;
        let encoded = key.as_deref().map_or_else(
            || {
                let index = state.children.occurrences.entry(name.clone()).or_default();
                let key = crate::encode_child_key(&format!("{}-{index}", name));
                *index += 1;
                key
            },
            crate::encode_child_key,
        );
        Ok::<_, BladeError>((
            state.request.clone(),
            budget,
            state.memo.clone(),
            state.depth,
            state.parent.clone(),
            encoded,
            slots,
        ))
    })?;
    // No FRAME borrow is held across child hooks or nested rendering.
    let result = (|| -> Result<String> {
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
            let item = Pending {
                address: None,
                original_props: Props::new(),
                name,
                key,
                props,
                slots,
                slot_children: Vec::new(),
                marker: String::new(),
                page: None,
            };
            let (markup, child, _) = mount(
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
                    .inline_mount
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
            if let Some(state) = frame.borrow_mut().inline_mount.as_mut() {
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
    item: Pending,
    page: &Memo,
    parent: Option<ParentLink>,
    parent_state: Option<&Value>,
    depth: usize,
    request: &RequestContext<'_>,
) -> Result<(String, ChildDescriptor, LayoutSlots)> {
    if depth > state.runtime.config.max_mount_depth {
        return Err(protocol(Error::Limit));
    }
    let render = state.render(budget.clone());
    let mut prepared = wait(render.prepare_mount(item, page, parent, parent_state))?;
    let (view, children) = if let Some(view) = prepared.fixed_view() {
        (view, Children::default())
    } else {
        component_view(
            state,
            &render,
            prepared.registration,
            prepared.take_instance()?,
            &mut prepared.cx,
            &prepared.memo,
            Kids::new(),
            depth + 1,
            request,
        )?
    };
    let (html, _, instance, slots, captures, _) = view;
    budget.charge(html.len())?;
    wait(render.finish_mount(
        prepared,
        instance,
        slots,
        captures,
        None,
        (html, children.kids, children.hints, children.fragments),
    ))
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
    let (data, values) = wait(Render::prepare_component_view(instance, cx, memo))?;
    let parent = Parent {
        id: memo.id.clone(),
        retained,
        state: values.instance.state()?,
    };
    let mut children = Children::default();
    let rendered = render.view_sync(registration, data, cx, memo, values, |view, mut frame| {
        frame.inline_mount = Some(FrameState::new(state.clone(), memo, depth, Some(parent)));
        let (result, mut frame) = render_view(view, request, frame);
        if let Some(state) = frame.inline_mount.take() {
            children = state.children;
        }
        (result, frame)
    })?;
    wait(cx.computed_state.flush())?;
    Ok((rendered, children))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn update(
    runtime: Arc<Runtime>,
    render: &Render<'_>,
    registration: &'static Registration,
    instance: Box<dyn Instance>,
    mut cx: Cx,
    mut memo: Memo,
    retained: Kids,
    send_listeners: bool,
) -> Result<(Option<String>, Hints, Box<dyn Instance>, Cx, Memo)> {
    if !enabled() {
        let (html, hints, instance) = render
            .update(
                registration,
                instance,
                &mut cx,
                &mut memo,
                &retained,
                send_listeners,
            )
            .await?;
        return Ok((html, hints, instance, cx, memo));
    }
    let budget = render.budget.clone();
    let state = Arc::new(RequestState {
        runtime,
        request: render.request.clone(),
        security_request: render.security_request.cloned(),
        security_context: render.security_context.cloned(),
    });
    blocking(move || {
        let render = state.render(budget);
        let (html, hints, instance) = if cx.skip_render {
            wait(render.update(
                registration,
                instance,
                &mut cx,
                &mut memo,
                &retained,
                send_listeners,
            ))?
        } else {
            let request = RequestContext {
                budget: Some(replay::budget(&state.runtime.config)),
                ..Default::default()
            };
            let ((html, _, instance, _, captures, _), children) = component_view(
                &state,
                &render,
                registration,
                instance,
                &mut cx,
                &memo,
                retained,
                1,
                &request,
            )?;
            // Keep the baseline update's Oxwire output accounting as well.
            render.budget.charge(html.len())?;
            let (html, hints, mut instance) = wait(render.finish_updated_view(
                instance,
                &mut cx,
                &mut memo,
                captures,
                (html, children.kids, children.hints, children.fragments),
            ))?;
            wait(render.finish_update(registration, &mut instance, &mut cx, &mut memo, send_listeners))?;
            (html, hints, instance)
        };
        Ok((html, hints, instance, cx, memo))
    })
    .await
}
