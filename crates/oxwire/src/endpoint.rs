use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::body::{Body, Bytes, to_bytes};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use laravel::{
    container::Inject,
    http::{Json, Middleware, Next, Request, Response, header},
    rate_limit::{self, Limit},
};

use oxwire_core::__private::Shape;
use serde_json::Value;

use crate::{
    BindMode, CallParams, ComponentResponse, Error, Lifecycle, Memo, Path, Result, SnapshotKeys,
    UpdateRequest, VerifiedSnapshot,
    component::{Denied, Instance, InvalidArguments, protocol},
    guard::{GuardInput, GuardSource, RequestHead, scoped},
    page::{
        Budget, Render, SIGNED_UPDATE_PARAMS, SIGNED_UPDATE_PATH, cache_headers, reactive_values,
        restore_locale,
    },
    provider::Runtime,
    routes::{Authorized, Reenter, Replay, ReplayOutcome},
    validate_bundle,
};

// Livewire v4.4.11, SupportNestingComponents (MIT): a child's render
// depends on whether its parent still includes it. Do not rely on the client
// for execution order, and keep response entries in the original order.
fn render_order(snapshots: &[VerifiedSnapshot]) -> Result<Vec<usize>> {
    let mut waiting: BTreeSet<_> = (0..snapshots.len()).collect();
    let mut outstanding: BTreeSet<_> = snapshots.iter().map(|item| item.memo().id.as_str()).collect();
    let mut order = Vec::with_capacity(snapshots.len());
    while !waiting.is_empty() {
        let next = waiting
            .iter()
            .copied()
            .find(|&index| {
                snapshots[index]
                    .memo()
                    .parent
                    .as_ref()
                    .is_none_or(|parent| !outstanding.contains(parent.0.as_str()))
            })
            .ok_or_else(|| protocol(Error::Child))?;
        waiting.remove(&next);
        outstanding.remove(snapshots[next].memo().id.as_str());
        order.push(next);
    }
    Ok(order)
}

/// Enter the handler-free replay router without re-running the web group.
#[derive(Clone, Copy)]
pub(crate) struct ReplayIngress;

impl Middleware for ReplayIngress {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if let Some(replay) = request.extension::<Reenter>().cloned() {
            return replay.dispatch(request).await;
        }
        Ok(next.run(request).await)
    }
}

/// Read the matched update's unchanged bytes before the web group runs CSRF.
#[derive(Clone)]
pub(crate) struct Ingress(pub Arc<Runtime>);

#[derive(Clone)]
struct RawUpdate(Bytes);

#[derive(Clone)]
struct UpdateEntered(Arc<AtomicBool>);

impl Middleware for Ingress {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if !request.route_is(update) {
            return Ok(next.run(request).await);
        }
        crate::runtime::REQUEST_POISON
            .scope(
                crate::runtime::RequestPoison::current(),
                Box::pin(async move {
                    if request.extension::<crate::stream::Writer>().is_none() {
                        return Err(laravel::abort_with(
                            500,
                            "serve the application with OxwireServiceProvider::router",
                        ));
                    }
                    let is_json = request
                        .header(header::CONTENT_TYPE)
                        .and_then(|value| value.parse::<mime::Mime>().ok())
                        .is_some_and(|content| {
                            content.subtype() == mime::JSON || content.suffix() == Some(mime::JSON)
                        });
                    if !crate::has_livewire_header(&request) || !is_json {
                        return Err(laravel::abort(404));
                    }
                    let (mut parts, body) = request.into_http().into_parts();
                    let bytes = to_bytes(body, self.0.config.payload.max_body_bytes.unwrap_or(usize::MAX))
                        .await
                        .map_err(|_| protocol(Error::Limit))?;
                    let entered = Arc::new(AtomicBool::new(false));
                    parts.extensions.insert(RawUpdate(bytes.clone()));
                    parts.extensions.insert(UpdateEntered(entered.clone()));
                    let mut response = next
                        .run(Request::from_http(axum::http::Request::from_parts(
                            parts,
                            Body::from(bytes.clone()),
                        )))
                        .await;
                    crate::runtime::check_request_poison()?;
                    // Laravel for Rust 0.3 returns 403 + X-CSRF-Error: token-mismatch from
                    // PreventRequestForgery. Livewire's unchanged JS client prompts to reload
                    // only on 419, so map stock pre-handler TokenMismatch responses to 419
                    // while keeping X-CSRF-Error and leaving authorization 403s untouched.
                    if !entered.load(Ordering::Relaxed)
                        && response.status() == laravel::http::StatusCode::FORBIDDEN
                        && response
                            .headers()
                            .get("x-csrf-error")
                            .is_some_and(|value| value == "token-mismatch")
                        && let Ok(expired) = laravel::http::StatusCode::from_u16(419)
                    {
                        *response.status_mut() = expired;
                    }
                    // The framework's stock CSRF middleware can reject invalid JSON with
                    // 400 before the handler sees it. Only translate invalid JSON here.
                    // Leave application or middleware errors at their own status.
                    if response.status() == 400
                        && serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_err()
                    {
                        // This branch runs after CSRF translation so 419 never becomes 404.
                        *response.status_mut() = laravel::http::StatusCode::NOT_FOUND;
                    }
                    Ok(response)
                }),
            )
            .await
    }
}

#[laravel::routing::debug_handler]
pub(crate) async fn update(runtime: Inject<Arc<Runtime>>, request: Request) -> Result<Response> {
    if let Some(entered) = request.extension::<UpdateEntered>() {
        entered.0.store(true, Ordering::Relaxed);
    }
    let origin = request.origin();
    let raw = request
        .extension::<RawUpdate>()
        .ok_or_else(|| laravel::abort(404))?
        .0
        .clone();
    let client = request.ip();
    let quota_key = format!("oxwire:snapshot:{client}");
    let quota = Limit::per(10, Duration::from_secs(600));
    rate_limit::check(&quota_key, quota).await??;
    let input = parse_update(&raw, &runtime.config)?;
    let replay = request.extension::<Arc<Replay>>().cloned().ok_or_else(|| {
        laravel::abort_with(500, "serve the application with OxwireServiceProvider::router")
    })?;
    let update_params = if runtime.config.bind == BindMode::Strict {
        let route = request
            .current_route()
            .filter(|route| route.is(update))
            .ok_or_else(|| protocol(Error::Snapshot))?;
        Some(serde_json::to_value(route.params()).map_err(|_| protocol(Error::Snapshot))?)
    } else {
        None
    };
    let session = request.extension::<laravel::session::Session>().cloned();
    let (parts, _) = request.into_http().into_parts();
    let head = Arc::new(RequestHead::new(parts));
    let admission = runtime.admission.get().ok_or_else(|| laravel::abort(500))?;
    // Keep the update future out of the admission, timeout and task-local
    // wrappers' inline state. The S3 upload path needs that stack space in
    // unoptimized builds. Polling still happens in the same middleware scope.
    admission
        .run(Box::pin(crate::upload::with_update_request(
            Arc::clone(&head),
            process_update(
                &runtime,
                replay,
                update_params,
                session,
                head,
                origin,
                client,
                raw,
                input,
                &quota_key,
                quota,
            ),
        )))
        .await
}

fn parse_update(bytes: &[u8], config: &crate::OxwireConfig) -> Result<UpdateRequest> {
    UpdateRequest::parse(bytes, &config.payload).map_err(|error| {
        if matches!(error, Error::Call) && laravel::config().app.debug {
            laravel::abort_with(500, "Invalid Oxwire call structure")
        } else {
            protocol(error)
        }
    })
}

type LazyMount = Option<(crate::component::Props, Option<laravel::routing::CurrentRoute>)>;

struct Preflight {
    verified: Vec<VerifiedSnapshot>,
    memos: Vec<Memo>,
    registry: Vec<&'static crate::component::Registration>,
    lazy_mounts: Vec<LazyMount>,
    routes: Vec<Option<Authorized>>,
    bindings: Vec<Option<String>>,
    loads: Vec<IslandLoads>,
    order: Vec<usize>,
}

type IslandLoads = std::collections::HashMap<String, BTreeSet<String>>;

#[allow(clippy::too_many_arguments)]
async fn preflight(
    runtime: &Runtime,
    replay: &Replay,
    head: &RequestHead,
    origin: &str,
    client: std::net::IpAddr,
    input: &UpdateRequest,
    quota_key: &str,
    quota: Limit,
    resolved: &mut crate::islands::Resolved,
    render: &Render<'_>,
    update_params: Option<&Value>,
    previous: Option<&Preflight>,
) -> Result<std::ops::ControlFlow<Response, Preflight>> {
    let parts = &head.parts;
    // Authenticate every snapshot before authorizing routes or running any
    // application action. Never inspect a release token from unauthenticated data.
    let mut verified = Vec::with_capacity(input.components.len());
    for component in &input.components {
        let snapshot = match runtime.keys()?.verify(&component.snapshot) {
            Ok(snapshot) => snapshot,
            Err(Error::Checksum) => {
                rate_limit::attempt(quota_key, quota).await??;
                tracing::warn!("Oxwire snapshot authentication failed");
                return Err(protocol(Error::Checksum));
            }
            Err(error) => return Err(protocol(error)),
        };
        let memo = snapshot.memo();
        // Authenticate the actual action endpoint for the whole bundle before
        // replay, guards or hydration can enter any component code.
        if let Some(params) = update_params
            && (memo.extra.get(SIGNED_UPDATE_PATH).and_then(Value::as_str) != Some(parts.uri.path())
                || memo.extra.get(SIGNED_UPDATE_PARAMS) != Some(params))
        {
            return Err(protocol(Error::Snapshot));
        }
        verified.push(snapshot);
    }

    if verified.iter().any(|snapshot| snapshot.memo().origin != origin) {
        return Err(laravel::abort(404));
    }
    let mut registry = Vec::with_capacity(verified.len());
    for snapshot in &verified {
        let memo = snapshot.memo();
        let entry = runtime
            .component(&memo.name)
            .ok_or_else(|| protocol(Error::Snapshot))?;
        if memo.release != runtime.release(&memo.name, entry)
            || (runtime.config.bind == BindMode::Off) != memo.bind.is_none()
        {
            return Err(protocol(Error::Snapshot));
        }
        registry.push(entry);
    }

    let previous_indices: BTreeMap<_, _> = previous
        .into_iter()
        .flat_map(|previous| &previous.verified)
        .enumerate()
        .map(|(index, snapshot)| (snapshot.memo().id.as_str(), index))
        .collect();
    let mut last_route = None;
    let mut lazy_mounts = Vec::with_capacity(verified.len());
    let mut routes = Vec::with_capacity(verified.len());
    let mut last_authorized: Option<Authorized> = None;
    let mut bindings = Vec::with_capacity(verified.len());
    // Resolve the identity of the actual POST, not only the replay of the
    // original page. One update URL can serve several trusted tenants.
    for snapshot in &verified {
        let binding = if runtime.config.bind == BindMode::Off {
            None
        } else {
            let request = GuardSource::Head(head).request()?;
            runtime
                .check_binding(&request, snapshot.memo().bind.as_deref())
                .await?
        };
        bindings.push(binding);
    }
    for (index, (snapshot, update)) in verified.iter().zip(&input.components).enumerate() {
        let memo = snapshot.memo();
        let lazy = if memo.extra.get("lazyLoaded") == Some(&Value::Bool(false)) {
            let [call] = update.calls.as_slice() else {
                return Err(protocol(Error::Snapshot));
            };
            if call.method != "__lazyLoad" || !update.updates.is_empty() {
                return Err(protocol(Error::Snapshot));
            }
            let CallParams::Positional(arguments) = &call.params else {
                return Err(protocol(Error::Snapshot));
            };
            let [Value::String(argument)] = arguments.as_slice() else {
                return Err(protocol(Error::Snapshot));
            };
            Some(lazy_container(runtime.keys()?, argument, memo)?)
        } else {
            None
        };
        let capture_route = lazy.as_ref().is_some_and(|(_, page)| *page);
        let route = replay_key(memo);
        // The hook can rewrite update data, calls or even the signed snapshot.
        // The HTTP request is unchanged. Match components even if the hook
        // reordered them, and reuse only if the signed replay inputs match.
        let prior = previous.and_then(|previous| {
            let index = previous_indices.get(memo.id.as_str()).copied().unwrap_or(index);
            let old = previous.verified.get(index)?.memo();
            (replay_key(old) == route)
                .then(|| previous.routes[index].clone())
                .filter(|authorized| !capture_route || authorized.is_some())
        });
        let authorized = if !capture_route && last_route == Some(route) {
            last_authorized.clone()
        } else if let Some(prior) = prior {
            prior
        } else {
            match replay
                .authorize(
                    parts,
                    client,
                    parts.uri.path(),
                    memo,
                    capture_route,
                    runtime.capture_security,
                )
                .await?
            {
                ReplayOutcome::Skipped => None,
                ReplayOutcome::Allowed(authorized) => Some(authorized),
                ReplayOutcome::Denied(response) => return Ok(std::ops::ControlFlow::Break(response)),
            }
        };
        if let Some(authorized) = &authorized {
            last_route = Some(route);
            last_authorized = Some(authorized.clone());
        }
        let current_security = authorized.as_ref().and_then(|state| state.security.as_ref());
        if runtime.config.bind == BindMode::Strict {
            let state = current_security.ok_or_else(|| protocol(Error::Snapshot))?;
            scoped(Some(&state.context), async {
                runtime.check_binding(&state.request, memo.bind.as_deref()).await
            })
            .await?;
        }
        lazy_mounts.push(lazy.map(|(props, _)| {
            let route = authorized
                .as_ref()
                .filter(|_| capture_route)
                .map(|state| state.route.clone());
            (props, route)
        }));
        routes.push(authorized);
    }
    validate_bundle(&verified).map_err(protocol)?;
    // Pin every signed occurrence before bundle lifecycle or actions.
    // This uses signed metadata and engine bindings, never hydrated state.
    resolved.reset_intent();
    let keys = runtime.keys()?;
    let loads = verified
        .iter()
        .zip(&input.components)
        .zip(&registry)
        .map(|((snapshot, update), registration)| {
            let memo = snapshot.memo();
            crate::islands::Inline::visited(memo).map_err(protocol)?;
            runtime
                .islands
                .preflight(resolved, keys, snapshot, &update.calls, |descriptor| {
                    render.remint_island(memo, registration, descriptor)
                })
        })
        .collect::<Result<Vec<_>>>()?;
    let order = render_order(&verified)?;

    render.check_island_selections(resolved)?;
    let memos = verified
        .iter()
        .zip(&loads)
        .map(|(snapshot, loads)| {
            let mut memo = snapshot.memo().clone();
            resolved
                .remove_claimed_grants(keys, &mut memo, loads)
                .map_err(protocol)?;
            Ok(memo)
        })
        .collect::<Result<Vec<_>>>()?;
    runtime.islands.reserve_loads(resolved).map_err(protocol)?;
    for ((snapshot, entry), update) in verified.iter().zip(&registry).zip(&input.components) {
        let memo = snapshot.memo();
        for call in &update.calls {
            if call.method != "__lazyLoadIsland"
                && runtime.is_json_action(entry, &call.method)
                && !["json", "async"].iter().all(|key| {
                    memo.extra
                        .get(*key)
                        .and_then(Value::as_array)
                        .is_some_and(|names| {
                            names
                                .iter()
                                .any(|name| name.as_str() == Some(call.method.as_str()))
                        })
                })
            {
                return Err(protocol(Error::Snapshot));
            }
        }
        for (name, value) in &update.updates {
            let path = checked_path(name, runtime)?;
            oxwire_core::__private::check_edit_depth(path.segments().len(), value)
                .map_err(|error| protocol(error.into()))?;
        }
    }
    Ok(std::ops::ControlFlow::Continue(Preflight {
        verified,
        memos,
        registry,
        lazy_mounts,
        routes,
        bindings,
        loads,
        order,
    }))
}

fn replay_key(memo: &Memo) -> (&str, &str, &str, Option<&Value>) {
    (&memo.origin, &memo.method, &memo.path, memo.route.as_ref())
}

#[allow(clippy::too_many_arguments)]
async fn process_update(
    runtime: &Arc<Runtime>,
    replay: Arc<Replay>,
    update_params: Option<Value>,
    session: Option<laravel::session::Session>,
    head: Arc<RequestHead>,
    origin: String,
    client: std::net::IpAddr,
    raw: Bytes,
    mut input: UpdateRequest,
    quota_key: &str,
    quota: Limit,
) -> Result<Response> {
    use std::ops::ControlFlow::{Break, Continue};

    let parts = &head.parts;
    let render = Render {
        runtime,
        budget: Arc::new(Budget::new(&runtime.config)),
        request: &head,
        security_request: None,
        security_context: None,
    };
    let mut resolved = crate::islands::Resolved::default();
    let mut previous = None;
    let Preflight {
        verified,
        memos,
        registry,
        mut lazy_mounts,
        routes,
        mut bindings,
        loads,
        order,
    } = loop {
        let admitted = preflight(
            runtime,
            &replay,
            &head,
            &origin,
            client,
            &input,
            quota_key,
            quota,
            &mut resolved,
            &render,
            update_params.as_ref(),
            previous.as_ref(),
        )
        .await
        .map_err(|error| {
            if previous.is_some() && error.status().as_u16() == 419 {
                laravel::abort_with(500, "Oxwire request hook produced an invalid update")
            } else {
                error
            }
        })?;
        let admitted = match admitted {
            Continue(admitted) => admitted,
            Break(response) => return Ok(response),
        };
        if previous.is_none() && !runtime.request_hooks.is_empty() {
            let before = serde_json::to_vec(&input).map_err(|_| protocol(Error::Dehydrate))?;
            for hook in &runtime.request_hooks {
                crate::runtime::user_callback(|| hook(&raw, &mut input))??;
            }
            let after = serde_json::to_vec(&input).map_err(|_| protocol(Error::Dehydrate))?;
            if after != before {
                input = parse_update(&after, &runtime.config)?;
                previous = Some(admitted);
                continue;
            }
        }
        break admitted;
    };

    // Check built-in integer ranges and typed list indices for the final
    // authenticated bundle without calling any Wire shape, validator or codec.
    for (entry, component) in registry.iter().zip(&input.components) {
        for (name, value) in &component.updates {
            let path = checked_path(name, runtime)?;
            if !entry.static_shape.in_range(path.segments(), value) {
                return Err(protocol(Error::Snapshot));
            }
        }
    }

    let zone =
        jiff::tz::TimeZone::get(&runtime.config.timezone).map_err(|error| laravel::Error::new(500, error))?;
    let mut updates: Vec<_> = input.components.into_iter().map(Some).collect();
    let mut memos: Vec<_> = memos.into_iter().map(Some).collect();
    let mut responses: Vec<_> = (0..verified.len()).map(|_| None).collect();
    let mut removed = BTreeSet::new();
    let mut redirected = false;
    for index in order {
        let island_loads = &loads[index];
        let snapshot = &verified[index];
        let entry = registry[index];
        let mut component = updates[index].take().ok_or_else(|| protocol(Error::Child))?;
        let security = routes[index].as_ref().and_then(|state| state.security.as_deref());
        let source = security.map_or(GuardSource::Head(&head), |state| {
            GuardSource::Captured(&state.request)
        });
        // Livewire updates each component to completion before hydrating the
        // next one. Oxwire guards precede that component's application decoders.
        scoped(
            security.map(|state| &state.context),
            runtime.guard(
                entry,
                GuardInput {
                    source,
                    memo: snapshot.memo(),
                    data: snapshot.encoded_data(),
                    signed: true,
                },
            ),
        )
        .await?;
        oxwire_core::with_date_timezone(zone.clone(), || {
            validate_update_limits(entry, &component.updates, runtime)
        })?;
        let mut instance = crate::model::hydrate(|| (entry.hydrate)(snapshot)).await?;
        let mut memo = memos[index].take().ok_or_else(|| protocol(Error::Dehydrate))?;
        memo.bind = bindings[index].take();
        let render = Render {
            runtime: render.runtime,
            budget: render.budget.clone(),
            request: render.request,
            security_request: security.map(|state| &state.request),
            security_context: security.map(|state| &state.context),
        };
        let seed = render.budget.take_seed(&memo.id)?;
        let current = reactive_values(instance.as_ref(), &memo.props)?;
        // Livewire v4.4.11, SupportReactiveProps::shouldSkipUpdate (MIT).
        // No real call or client update can be suppressed by this optimization.
        if !memo.props.is_empty()
            && memo.bindings.is_empty()
            && component.updates.is_empty()
            && component.calls.iter().all(|call| call.method == "$commit")
            && seed.as_ref().is_some_and(|seed| {
                current.iter().all(|(name, old)| {
                    // PHP compares ordinary parent values against dehydrated data.
                    // A synthesized collection is a tuple, never the plain array.
                    !old.is_array() && !old.is_object() && seed.props.get(name).unwrap_or(&Value::Null) == old
                })
            })
        {
            responses[index] = Some(ComponentResponse::Skipped { id: memo.id });
            continue;
        }
        restore_locale(&memo.locale)?;
        let mut cx = render.cx(&memo, entry);
        cx.stream_writer = parts.extensions.get::<crate::stream::Writer>().cloned();
        cx.restore_errors(&memo.errors);
        #[cfg(feature = "testing")]
        if let Some(probe) = parts.extensions.get::<crate::test::Probe>() {
            probe.restore_rules(&memo, &mut cx);
        }
        let mut reactive_updates = Vec::new();
        let mut model_seed = None;
        if let Some(seed) = seed {
            for (name, old) in current {
                let value = seed.props.get(&name).cloned().unwrap_or(Value::Null);
                if old != value {
                    set_server(instance.as_mut(), &name, value.clone())?;
                    reactive_updates.push((name, old, value));
                }
            }
            if let Some((outer, value)) = seed.model
                && let Some(inner) = memo.bindings.get(&outer).and_then(Value::as_str)
                && entry.modelable == Some(inner)
            {
                set_server(instance.as_mut(), inner, value.clone())?;
                model_seed = Some((inner.to_owned(), value));
            }
        }
        cx.reactive_values = reactive_values(instance.as_ref(), &memo.props)?;

        let removed_by_parent = removed.contains(&memo.id)
            || memo
                .parent
                .as_ref()
                .is_some_and(|parent| removed.contains(&parent.0));
        if removed_by_parent {
            removed.insert(memo.id.clone());
            cx.skip_render();
        }
        let lazy_mounted = if let Some((mut props, route)) = lazy_mounts[index].take() {
            if let Some(route) = route {
                cx.page_mount = true;
                cx.bind_mount_route(route);
            }
            for (name, _, value) in reactive_updates.drain(..) {
                props.insert(name, value);
            }
            if let Some((inner, value)) = &model_seed {
                props.insert(inner.clone(), value.clone());
            }
            render
                .resume_mount(instance.as_mut(), &mut cx, &mut props)
                .await?;
            memo.extra.insert("lazyLoaded".into(), Value::Bool(true));
            memo.extra.shift_remove("lazyIsolated");
            if memo.extra.shift_remove("mountPropsOnly").is_none() {
                if let Some(Value::Array(forwarded)) = memo.extra.shift_remove("forwardedMountProps") {
                    for name in forwarded.iter().filter_map(Value::as_str) {
                        props.shift_remove(name);
                    }
                }
                crate::page::keep_scalar_attributes(&mut memo, &mut cx, props);
            }
            true
        } else {
            instance.hook(Lifecycle::Boot, &mut cx).await?;
            instance.hook(Lifecycle::Initialize, &mut cx).await?;
            instance.hook(Lifecycle::Hydrate, &mut cx).await?;
            for field in instance.wire_properties() {
                if !matches!(Shape::invoke(field.shape), Shape::Skip) {
                    instance
                        .hook(Lifecycle::HydrateProperty(field.name), &mut cx)
                        .await?;
                }
            }
            instance.hook(Lifecycle::Booted, &mut cx).await?;
            false
        };
        // SupportReactiveProps::provide (MIT): hydrate sees the new value,
        // updating sees the old value, and updated sees the new value again.
        for (name, old, new) in reactive_updates {
            let path = checked_path(&name, runtime)?;
            set_server(instance.as_mut(), &name, old)?;
            instance.hook(Lifecycle::Updating(&path, &new), &mut cx).await?;
            set_server(instance.as_mut(), &name, new.clone())?;
            crate::component::finish_write(instance.as_mut(), &path, new, &mut cx).await?;
        }

        // Livewire 4.4.11 checks, invokes updating, and writes each path
        // in order. Its updated callbacks are deferred until all writes finish.
        let literals = expand_form_updates(instance.as_ref(), &mut component.updates, runtime)?;
        let mut writes = Vec::with_capacity(component.updates.len());
        for (name, value) in &component.updates {
            let path = checked_path(name, runtime)?;
            if path
                .segments()
                .first()
                .is_some_and(|field| memo.props.iter().any(|prop| prop == field))
            {
                return Err(laravel::abort_with(
                    500,
                    "Cannot mutate a reactive Oxwire property",
                ));
            }
            if !instance
                .wire_properties()
                .iter()
                .any(|field| path.segments().first() == Some(&field.name))
            {
                return Err(laravel::abort(500));
            }
            let literal = literals.contains(name);
            let approved = oxwire_core::with_date_timezone(zone.clone(), || {
                instance.approve_write(&path, value.clone(), literal, snapshot.encoded_data())
            })?;
            let Some(approved) = approved else {
                continue;
            };
            let bound = if let Some((inner, _)) = &model_seed
                && path.segments().first() == Some(&inner.as_str())
            {
                let current = instance
                    .get(&checked_path(inner, runtime)?)
                    .map_err(|error| protocol(error.into()))?;
                Some((inner, current))
            } else {
                None
            };
            instance
                .hook(Lifecycle::Updating(&path, &approved.hook_value), &mut cx)
                .await?;
            let value =
                oxwire_core::with_date_timezone(zone.clone(), || instance.set_approved(&path, approved))
                    .map_err(|error| protocol(error.into()))?;
            writes.push((path, value, bound));
        }
        for (path, value, bound) in writes {
            if let Some((inner, value)) = bound {
                // BaseModelable::update (MIT) restores the value captured
                // before this write, just before that write's updated hook.
                set_server(instance.as_mut(), inner, value)?;
            }
            crate::component::finish_write(instance.as_mut(), &path, value, &mut cx).await?;
        }
        resolved.commit_claims(island_loads);
        let mut retained: BTreeMap<_, _> = snapshot
            .retained_children()
            .map(|(key, child)| (key.to_owned(), child.clone()))
            .collect();
        let mut morphs = indexmap::IndexMap::<String, crate::Island>::new();
        let calls = component.calls;
        let mut returns = Vec::with_capacity(calls.len());
        let mut all_renderless = !calls.is_empty();
        for (index, call) in calls.into_iter().enumerate() {
            cx.__check_request_limits()?;
            cx.call_renderless = call
                .metadata
                .get("renderless")
                .and_then(serde_json::Value::as_bool)
                == Some(true);
            let target = crate::islands::target(&call, snapshot.memo());
            let call_is_lazy = call.method == "__lazyLoadIsland";
            let is_json = !call_is_lazy && runtime.is_json_action(entry, &call.method);
            let result = if is_json {
                // Livewire v4.4.11, SupportJson (MIT): action errors are returned
                // as call-local metadata, never as the update status.
                cx.skip_render();
                #[cfg(feature = "testing")]
                let previous_rules = std::mem::take(&mut cx.failed_rules);
                let previous = cx.take_errors();
                let result = instance.call(&mut cx, call).await;
                cx.__check_request_limits()?;
                let errors = cx.take_errors();
                cx.put_errors(previous);
                #[cfg(feature = "testing")]
                {
                    cx.failed_rules = previous_rules;
                }
                match result {
                    Ok(value) => value,
                    Err(error) if error.is::<crate::validation::ExpansionLimit>() => return Err(error),
                    Err(error) => {
                        let meta = if error.downcast_ref::<Denied>().is_some() {
                            serde_json::json!({"status": 403})
                        } else if error.downcast_ref::<crate::validation::Rejected>().is_some() {
                            serde_json::json!({"errors": errors})
                        } else if let Some(invalid) =
                            error.downcast_ref::<laravel::validation::InvalidInput>()
                        {
                            serde_json::json!({"errors": invalid.errors()})
                        } else if error.is::<InvalidArguments>() {
                            // Livewire catches argument binding failures as non-HTTP errors.
                            serde_json::json!({"status": 500})
                        } else {
                            serde_json::json!({"status": error.status().as_u16()})
                        };
                        cx.effects.returns_meta.insert(index, meta);
                        serde_json::Value::Null
                    }
                }
            } else {
                let result = match call.method.as_str() {
                    "$refresh" | "$commit" | "$sync" | "$set" | "__lazyLoadIsland" => Ok(Value::Null),
                    "__lazyLoad" if memo.extra.get("lazyLoaded") == Some(&Value::Bool(true)) => {
                        Ok(Value::Null)
                    }
                    // Livewire 4.4.11 rejects a direct lifecycle call before
                    // searching its action table.
                    method if lifecycle_method(method) => return Err(laravel::abort(500)),
                    "_startUpload" | "_finishUpload" | "_uploadErrored" | "_removeUpload" => {
                        // Keep the storage future out of the update state machine. In
                        // debug builds the S3 client can overflow a Tokio worker stack
                        // when its future is nested inline in the update handler.
                        Box::pin(crate::upload::call(
                            entry,
                            instance.as_mut(),
                            runtime,
                            &memo,
                            &mut cx,
                            &call,
                        ))
                        .await
                    }
                    _ => instance.call(&mut cx, call).await,
                };
                cx.__check_request_limits()?;
                result?
            };
            all_renderless &= cx.call_renderless;
            returns.push(result);
            let mut islands = std::mem::take(&mut cx.island_calls);
            if let Some(mut target) = target.filter(|_| !cx.call_renderless && !is_json) {
                if call_is_lazy {
                    target.mounts = island_loads
                        .get(&target.name)
                        .cloned()
                        .ok_or_else(|| protocol(Error::Dehydrate))?;
                }
                cx.skip_render();
                if target.mode == crate::IslandMode::Morph {
                    morphs
                        .entry(target.name.clone())
                        .and_modify(|saved| saved.mounts.append(&mut target.mounts))
                        .or_insert(target);
                } else {
                    islands.push(target);
                }
            }
            if !islands.is_empty() && !removed_by_parent {
                instance = render.render_islands(
                    runtime.clone(),
                    entry,
                    instance,
                    &mut cx,
                    &mut memo,
                    &mut retained,
                    &mut resolved,
                    islands,
                )?;
            }
        }
        let islands = std::mem::take(&mut cx.island_calls);
        if !islands.is_empty() && !removed_by_parent {
            instance = render.render_islands(
                runtime.clone(),
                entry,
                instance,
                &mut cx,
                &mut memo,
                &mut retained,
                &mut resolved,
                islands,
            )?;
        }
        if removed_by_parent {
            morphs.clear();
        }
        if all_renderless || removed_by_parent {
            cx.skip_render();
        }
        let (html, hints, instance) = render.update(
            runtime.clone(),
            entry,
            instance,
            &mut cx,
            &mut memo,
            lazy_mounted.then_some(snapshot),
            retained,
            lazy_mounted,
            &mut resolved,
            morphs.into_values(),
        )?;
        cx.__check_request_limits()?;
        if html.is_some() {
            for (key, old) in &snapshot.memo().kids {
                if memo.kids.get(key).is_none_or(|new| new.id != old.id) {
                    removed.insert(old.id.clone());
                }
            }
        }
        render.budget.record_history_cache(&cx);
        cx.effects.html = html;
        cx.effects.returns = Some(returns);
        redirected |= cx.effects.redirect.is_some();
        let signed = runtime
            .keys()?
            .sign(&memo, &hints, &instance.dehydrate()?)
            .map_err(protocol)?;
        #[cfg(feature = "testing")]
        if let Some(probe) = parts.extensions.get::<crate::test::Probe>() {
            probe.finish(&memo, instance, &cx);
        }
        responses[index] = Some(ComponentResponse::Updated {
            snapshot: signed,
            effects: Box::new(cx.effects),
        });
    }
    // Livewire v4.4.11, SupportRedirects::provide (MIT). Old flash is aged
    // by the web session middleware; discard newly flashed values here.
    if !redirected && let Some(session) = session {
        for key in session.get::<Vec<String>>("_flash.new").unwrap_or_default() {
            session.forget(&key);
        }
        session.forget("_flash.new");
    }
    let components = responses
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| protocol(Error::Child))?;
    let assets = render.budget.take_assets()?;
    // The ordered map follows component dehydrate order. Livewire uses []
    // when it has no assets.
    let assets = if assets.is_empty() {
        Value::Array(Vec::new())
    } else {
        Value::Object(assets)
    };
    #[derive(serde::Serialize)]
    struct Payload {
        components: Vec<ComponentResponse>,
        assets: Value,
    }
    let payload = Payload { components, assets };
    let mut response = if runtime.response_hooks.is_empty() {
        Response::new(Json(payload))
    } else {
        let mut payload = serde_json::to_value(payload).map_err(|_| protocol(Error::Dehydrate))?;
        for hook in &runtime.response_hooks {
            crate::runtime::user_callback(|| hook(&mut payload))??;
        }
        Response::new(Json(payload))
    };
    if render
        .budget
        .disable_history_cache
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        cache_headers(&mut response);
    }
    Ok(response)
}

fn lifecycle_method(method: &str) -> bool {
    matches!(
        method,
        "mount" | "boot" | "booted" | "exception" | "rendering" | "rendered" | "scriptSrc"
    ) || ["hydrate", "dehydrate", "updating", "updated"]
        .iter()
        .any(|prefix| method.starts_with(prefix))
}

/// Decode a `__lazyLoad` argument: base64 of a container signed for this instance.
pub(crate) fn lazy_container(
    keys: &SnapshotKeys,
    argument: &str,
    memo: &Memo,
) -> Result<(serde_json::Map<String, Value>, bool)> {
    let container = STANDARD.decode(argument).map_err(|_| protocol(Error::Checksum))?;
    let container = std::str::from_utf8(&container).map_err(|_| protocol(Error::Checksum))?;
    let mut payload = keys
        .verify_lazy(container, &memo.id, &memo.name)
        .map_err(protocol)?;
    let Some(Value::Bool(page)) = payload.shift_remove("page") else {
        return Err(protocol(Error::Snapshot));
    };
    let Some(Value::Object(props)) = payload.shift_remove("props") else {
        return Err(protocol(Error::Snapshot));
    };
    Ok((props, page))
}

fn validate_update_limits(
    entry: &crate::component::Registration,
    updates: &serde_json::Map<String, Value>,
    runtime: &Runtime,
) -> Result<()> {
    use oxwire_core::__private::Shape;

    let mut names = BTreeSet::new();
    let mut forms = Vec::new();
    for (name, value) in updates {
        let path = checked_path(name, runtime)?;
        let shape = Shape::invoke(entry.shape);
        // Full Wire shapes and opaque range validators can run application
        // code, so these checks follow the component guard.
        if !shape.browser_integers_in_range(path.segments(), value) {
            return Err(protocol(Error::Snapshot));
        }
        if path.segments().len() == 1
            && let Some(field_shape) = shape.shape_at(path.segments())
            && field_shape.is_form()
            && let Value::Object(children) = value
        {
            // Validate consolidated values as literal child edits. A present
            // form is patched, so the object need not be a full replacement.
            for (field, child) in children {
                if field.contains('.') {
                    return Err(protocol(Error::Snapshot));
                }
                let name = format!("{name}.{field}");
                let child_path = checked_path(&name, runtime)?;
                oxwire_core::__private::check_edit_depth(child_path.segments().len(), child)
                    .map_err(|error| protocol(error.into()))?;
            }
            forms.push((name, children, matches!(field_shape, Shape::Option(_))));
        } else {
            names.insert(name.as_str());
        }
    }
    // A lifecycle hook can install or remove an optional form. Budget the
    // larger of retaining its root and expanding it. Required forms always
    // expand. Discount collisions with explicit dotted writes, since
    // different form roots never share children.
    let mut expanded = names.len();
    for (name, children, optional) in forms {
        let additional = children
            .keys()
            .filter(|field| !names.contains(format!("{name}.{field}").as_str()))
            .count();
        expanded = expanded.saturating_add(additional.max(usize::from(optional)));
    }
    if expanded > runtime.config.payload.max_container_entries {
        return Err(protocol(Error::Limit));
    }
    Ok(())
}

// Livewire decomposes consolidated top-level form updates before update hooks.
fn expand_form_updates(
    instance: &dyn crate::component::Instance,
    updates: &mut serde_json::Map<String, Value>,
    runtime: &Runtime,
) -> Result<BTreeSet<String>> {
    let mut expanded = serde_json::Map::new();
    let mut literals = BTreeSet::new();
    for (name, value) in std::mem::take(updates) {
        let is_form = instance
            .wire_properties()
            .iter()
            .any(|field| field.name == name && Shape::invoke(field.shape).is_form());
        let root = checked_path(&name, runtime)?;
        if is_form
            && instance.get(&root).is_ok_and(|value| !value.is_null())
            && let Value::Object(object) = value
        {
            for (field, child) in object {
                let name = format!("{name}.{field}");
                if field.contains('.') {
                    return Err(protocol(Error::Snapshot));
                }
                literals.insert(name.clone());
                expanded.insert(name, child);
            }
        } else {
            literals.remove(&name);
            expanded.insert(name, value);
        }
        if expanded.len() > runtime.config.payload.max_container_entries {
            return Err(protocol(Error::Limit));
        }
    }
    *updates = expanded;
    Ok(literals)
}

fn checked_path<'a>(name: &'a str, runtime: &Runtime) -> Result<Path<'a>> {
    Path::parse_with_limit(name, runtime.config.payload.max_path_depth.unwrap_or(usize::MAX))
        .map_err(|error| protocol(error.into()))
}

fn set_server(instance: &mut dyn Instance, name: &str, value: Value) -> Result<()> {
    instance.seed(name, value)
}
