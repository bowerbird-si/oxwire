use std::sync::Mutex;

use oxblade::engine::{Limits, RenderBudget, RenderState, RequestContext};
use oxblade_laravel::{RenderRecipe, RenderedView, render_view_with_request};

use super::*;

pub(super) fn budget(config: &OxwireConfig) -> RenderBudget {
    RenderBudget::new(Limits {
        output: config.max_output_bytes,
        ..Limits::default()
    })
    .with_render_state(RenderState::new())
}

pub(super) fn discover(view: &View, config: &OxwireConfig) -> Result<Html> {
    // TODO(GIN-4847): switch to oxblade SharedBudget (WP62)
    match config.discovery_budget {
        crate::DiscoveryBudget::PerRender => html(render_view_with_request(
            view,
            &RequestContext {
                budget: Some(budget(config)),
                ..Default::default()
            },
        )?),
    }
}

pub(super) fn html(rendered: RenderedView) -> Result<Html> {
    match rendered {
        RenderedView::Html(html) => Ok(html),
        RenderedView::PlainText(_) => Err(laravel::abort_with(500, "Oxwire mounts require HTML views")),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Address {
    owner: String,
    site: String,
    occurrence: usize,
}

impl Address {
    pub(super) fn next(frame: &mut Frame, site: &str) -> Self {
        let index = frame.occurrences.entry(site.to_owned()).or_default();
        let occurrence = *index;
        *index += 1;
        Self {
            owner: frame.owner.clone(),
            site: site.to_owned(),
            occurrence,
        }
    }

    pub(super) fn full_page() -> Self {
        Self {
            owner: String::new(),
            site: "<full-page>".into(),
            occurrence: 0,
        }
    }

    fn mismatch(&self, name: &str, detail: &str) -> BladeError {
        BladeError::new(
            ErrorKind::Render,
            format!(
                "Oxwire component {name} at site {} (occurrence {}): {detail}",
                self.site, self.occurrence,
            ),
            None,
        )
    }
}

pub(super) struct Template {
    pub(super) name: String,
    pub(super) inline: Option<&'static str>,
    pub(super) data: Value,
    pub(super) fields: Props,
    pub(super) context: Props,
    pub(super) computed: crate::computed::ComputedState,
    pub(super) page_mount: bool,
}

impl Template {
    pub(super) fn view(&self, memo: &Memo) -> View {
        let mut view = laravel::view::view(self.name.clone(), self.data.clone());
        let attributes = memo
            .extra
            .get("attributes")
            .and_then(Value::as_object)
            .map(forwarded_attributes)
            .unwrap_or_default();
        view = view.with_html("attributes", Html::raw(attributes));
        if let Some(slots) = memo.extra.get("slots").and_then(Value::as_array) {
            for entry in slots {
                let Some(name) = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| valid_slot_name(name))
                else {
                    continue;
                };
                let content = entry.get("content").and_then(Value::as_str);
                let fragment = slot_fragment(
                    name,
                    &memo.id,
                    memo.parent.as_ref().map(|link| link.0.as_str()),
                    content,
                );
                let binding = if name == "default" {
                    "slot".into()
                } else {
                    format!("slot_{}", name.replace('-', "_"))
                };
                view = view.with_html(binding, Html::raw(fragment));
            }
        }
        view
    }
}

pub(super) enum Body {
    Template(Box<Template>, Box<dyn Instance>),
    Fixed(String),
}

pub(super) struct Prepared {
    pub(super) original_props: Props,
    pub(super) key: Option<String>,
    pub(super) body: Body,
    pub(super) memo: Memo,
    pub(super) effects: Effects,
    pub(super) data: Props,
    pub(super) lazy: bool,
}

pub(super) type Tree = Mutex<BTreeMap<Address, Prepared>>;

pub(super) struct Replay {
    runtime: Arc<Runtime>,
    tree: BTreeMap<Address, Prepared>,
    tags: BTreeMap<String, String>,
}

pub(super) type Session = Arc<Mutex<Replay>>;

pub(super) fn render_tag(
    session: &Session,
    budget: Arc<Budget>,
    address: &Address,
    name: &str,
    props: Option<Props>,
    slots: LayoutSlots,
    request: &RequestContext<'_>,
) -> std::result::Result<(String, LayoutSlots), BladeError> {
    let (mut child, runtime) = {
        let mut replay = session
            .lock()
            .map_err(|_| blade_error("Oxwire replay unavailable"))?;
        let child = replay
            .tree
            .remove(address)
            .ok_or_else(|| address.mismatch(name, "tag was not prepared during discovery"))?;
        (child, replay.runtime.clone())
    };
    if child.memo.name != name {
        return Err(address.mismatch(name, &format!("discovery prepared {}", child.memo.name)));
    }
    if let Some(props) = props {
        if cfg!(debug_assertions) && props != child.original_props {
            let changed = props
                .keys()
                .chain(child.original_props.keys())
                .filter(|key| props.get(*key) != child.original_props.get(*key))
                .collect::<std::collections::BTreeSet<_>>();
            tracing::debug!(
                component = name,
                site = address.site,
                ?changed,
                "Oxwire final render ignored changed props"
            );
        }
        // Keep only the final caller's actual slot output. Discovery HTML must not
        // escape into the signed snapshot, even when shared once state changes it.
        set_slots(&mut child.memo, &slots);
    }
    let render = || -> Result<(String, LayoutSlots)> {
        let (mut html, slots, captures) = match child.body {
            Body::Fixed(html) => (html, LayoutSlots::new(), Captures::new()),
            Body::Template(template, instance) => {
                let view = template.view(&child.memo);
                // Only lazy or skipped views carry slot bodies in their signed state.
                strip_slot_content(&mut child.memo);
                let mut frame = Frame::new(budget.clone(), child.memo.origin.clone(), String::new(), false);
                frame.owner = child.memo.id.clone();
                frame.inline = template.inline;
                frame.computed = Some(RenderValues {
                    instance,
                    fields: template.fields,
                    context: template.context,
                    state: template.computed,
                    error: None,
                });
                frame.layout_slots = template.page_mount.then(LayoutSlots::new);
                frame.replay = Some(session.clone());
                let (rendered, frame) = sync_scoped(frame, || render_view_with_request(&view, request));
                if let Some(error) = frame.computed.and_then(|values| values.error) {
                    return Err(error);
                }
                (
                    self::html(rendered?)?.into_string(),
                    frame.layout_slots.unwrap_or_default(),
                    frame.captures,
                )
            }
        };
        budget.effects.component(
            &budget.nonce,
            &mut html,
            captures,
            &mut child.memo,
            &mut child.effects,
        )?;
        let tag = root_tag(&html).map_err(protocol)?.to_owned();
        let hints = {
            let mut replay = session.lock().map_err(|_| protocol(Error::Dehydrate))?;
            replay.tags.insert(child.memo.id.clone(), tag);
            child
                .memo
                .kids
                .iter_mut()
                .map(|(key, descriptor)| {
                    if let Some(tag) = replay.tags.get(&descriptor.id) {
                        descriptor.tag = tag.clone();
                    }
                    (
                        key.clone(),
                        ChildHint(descriptor.tag.clone(), descriptor.id.clone()),
                    )
                })
                .collect()
        };
        let snapshot = runtime
            .keys()?
            .sign(&child.memo, &hints, &child.data)
            .map_err(protocol)?;
        let markup = wrap_mount(
            &html,
            &snapshot,
            &child.memo,
            &child.effects,
            child.lazy,
            child.key.as_deref(),
        )?;
        budget.charge(markup.len())?;
        Ok((markup, slots))
    };
    render().map_err(|error| BladeError::new(ErrorKind::Render, error.to_string(), None))
}

pub(super) fn start(runtime: Arc<Runtime>, discovery: &Budget) -> Result<(Session, Arc<Budget>)> {
    let mut budget = Budget::new(&runtime.config);
    *budget.modules.get_mut().map_err(|_| protocol(Error::Dehydrate))? = discovery.take_modules()?;
    let tree = std::mem::take(
        &mut *discovery
            .prepared
            .lock()
            .map_err(|_| protocol(Error::Dehydrate))?,
    );
    Ok((
        Arc::new(Mutex::new(Replay {
            runtime,
            tree,
            tags: BTreeMap::new(),
        })),
        Arc::new(budget),
    ))
}

pub(super) fn finish(session: &Session, budget: &Budget, html: &mut String, frame: &mut Frame) -> Result<()> {
    if let Some((address, child)) = session
        .lock()
        .map_err(|_| protocol(Error::Dehydrate))?
        .tree
        .first_key_value()
    {
        return Err(address
            .mismatch(
                &child.memo.name,
                "prepared tag was not reached during final render",
            )
            .into());
    }
    budget
        .effects
        .stage(&budget.nonce, html, std::mem::take(&mut frame.captures), None)?;
    Ok(())
}

pub(super) fn from_recipe(
    recipe: &RenderRecipe,
    frame: Frame,
    render_budget: RenderBudget,
) -> Result<(String, Frame)> {
    let (rendered, frame) = sync_scoped(frame, || {
        recipe.with_request_context(|mut request| {
            request.budget = Some(render_budget);
            recipe.render(&request)
        })?
    });
    Ok((html(rendered?)?.into_string(), frame))
}

pub(super) fn full_page(
    options: &FullPage,
    config: &OxwireConfig,
    frame: Frame,
    render_budget: RenderBudget,
    session: &Session,
) -> Result<(String, Frame)> {
    let request = RequestContext {
        budget: Some(render_budget),
        ..Default::default()
    };
    let (markup, slots) = render_tag(
        session,
        frame.budget.clone(),
        &Address::full_page(),
        &options.name,
        None,
        LayoutSlots::new(),
        &request,
    )?;
    let view = layout_view(options, config, markup, slots);
    let (rendered, frame) = sync_scoped(frame, || render_view_with_request(&view, &request));
    Ok((html(rendered?)?.into_string(), frame))
}
