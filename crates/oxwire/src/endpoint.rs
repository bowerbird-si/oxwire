use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use axum::body::{Body, Bytes, to_bytes};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use laravel::{
    container::Inject,
    http::{Json, Middleware, Next, Request, Response, header},
    rate_limit::{self, Limit},
};

use serde_json::Value;

use crate::{
    BindMode, CallParams, ComponentResponse, Error, Lifecycle, Memo, Path, Result, SnapshotKeys,
    UpdateRequest, VerifiedSnapshot,
    component::{Denied, Instance, InvalidArguments, protocol},
    guard::{GuardInput, bodyless, scoped},
    page::{Budget, Render, cache_headers, reactive_values, restore_locale},
    provider::Runtime,
    routes::{Reenter, Replay, ReplayOutcome},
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

/// Catch update requests before the web group reads the body for CSRF. The
/// framework's TrimStrings and ConvertEmptyStringsToNull normalize only
/// parsed input, not these raw bytes (nor the reconstituted HTTP body).
#[derive(Clone)]
pub(crate) struct Ingress(pub Arc<Runtime>);

#[derive(Clone)]
struct RawUpdate(Bytes);

impl Middleware for Ingress {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if let Some(replay) = request.extension::<Reenter>().cloned() {
            return replay.dispatch(request).await;
        }
        if !self.0.config.is_update_route(&request) {
            return Ok(next.run(request).await);
        }
        let is_json = request
            .header(header::CONTENT_TYPE)
            .and_then(|value| value.parse::<mime::Mime>().ok())
            .is_some_and(|content| content.subtype() == mime::JSON || content.suffix() == Some(mime::JSON));
        if !crate::has_livewire_header(&request) || !is_json {
            return Err(laravel::abort(404));
        }
        let (mut parts, body) = request.into_http().into_parts();
        let bytes = to_bytes(body, self.0.config.payload.max_body_bytes.unwrap_or(usize::MAX))
            .await
            .map_err(|_| protocol(Error::Limit))?;
        parts.extensions.insert(RawUpdate(bytes.clone()));
        // Dispatch the stream outside the web group. StartSession can then
        // persist the session once, after the update and before the final
        // frame, while earlier frames are already being sent.
        let check_json = bytes.clone();
        let mut response = crate::stream::run(self.0.config.max_output_bytes, move |writer| async move {
            parts.extensions.insert(writer);
            Ok(next
                .run(Request::from_http(axum::http::Request::from_parts(
                    parts,
                    Body::from(bytes),
                )))
                .await)
        })
        .await?;
        // The framework's stock CSRF middleware can reject invalid JSON with
        // 400 before the handler sees it. Only translate invalid JSON here.
        // Leave application or middleware errors at their own status.
        if response.status() == 400 && serde_json::from_slice::<serde::de::IgnoredAny>(&check_json).is_err() {
            // This branch is finalized after CSRF so 419 never becomes 404.
            *response.status_mut() = laravel::http::StatusCode::NOT_FOUND;
        }
        Ok(response)
    }
}

#[laravel::routing::debug_handler]
pub(crate) async fn update(runtime: Inject<Arc<Runtime>>, request: Request) -> Result<Response> {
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
    let parse = |bytes| {
        UpdateRequest::parse(bytes, &runtime.config.payload).map_err(|error| {
            if matches!(error, Error::Call) && laravel::config().app.debug {
                laravel::abort_with(500, "Invalid Oxwire call structure")
            } else {
                protocol(error)
            }
        })
    };
    let mut input = parse(&raw)?;
    if !runtime.request_hooks.is_empty() {
        for hook in &runtime.request_hooks {
            hook(&raw, &mut input)?;
        }
        let rewritten = serde_json::to_vec(&input).map_err(|_| protocol(Error::Dehydrate))?;
        input = parse(&rewritten)?;
    }

    // Authenticate every snapshot before authorizing routes or running any
    // application action. Never inspect a release token from unauthenticated data.
    let mut verified = Vec::with_capacity(input.components.len());
    let mut registry = Vec::with_capacity(input.components.len());
    for component in &input.components {
        let snapshot = match runtime.keys()?.verify(&component.snapshot) {
            Ok(snapshot) => snapshot,
            Err(Error::Checksum) => {
                rate_limit::attempt(&quota_key, quota).await??;
                tracing::warn!("Oxwire snapshot authentication failed");
                return Err(protocol(Error::Checksum));
            }
            Err(error) => return Err(protocol(error)),
        };
        let memo = snapshot.memo();
        let entry = runtime
            .component(&memo.name)
            .ok_or_else(|| protocol(Error::Snapshot))?;
        if memo.release != runtime.release(&memo.name, entry)
            || (runtime.config.bind == BindMode::Off) != memo.bind.is_none()
        {
            return Err(protocol(Error::Snapshot));
        }
        verified.push(snapshot);
        registry.push(entry);
    }

    let replay = request.extension::<Arc<Replay>>().cloned().ok_or_else(|| {
        laravel::abort_with(500, "serve the application with OxwireServiceProvider::router")
    })?;
    let session = request.extension::<laravel::session::Session>().cloned();
    let (parts, _) = request.into_http().into_parts();
    let mut last_route = None;
    let mut lazy_mounts = Vec::with_capacity(verified.len());
    let mut security = Vec::with_capacity(verified.len());
    let mut last_security = None;
    let mut bindings = Vec::with_capacity(verified.len());
    for ((snapshot, entry), update) in verified.iter().zip(&registry).zip(&input.components) {
        let memo = snapshot.memo();
        if memo.origin != origin {
            return Err(laravel::abort(404));
        }
        let mut binding = if runtime.config.bind == BindMode::Session {
            runtime
                .check_binding(&bodyless(&parts), memo.bind.as_deref())
                .await?
        } else {
            None
        };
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
        let mut original_route = None;
        let route = (&memo.method, &memo.path, &memo.route);
        let current_security = if capture_route || last_route != Some(route) {
            match replay
                .authorize(
                    &parts,
                    client,
                    &runtime.update_path,
                    memo,
                    capture_route,
                    runtime.capture_security,
                )
                .await?
            {
                ReplayOutcome::Skipped => None,
                ReplayOutcome::Allowed(authorized) => {
                    last_route = Some(route);
                    if capture_route {
                        original_route = Some(authorized.route);
                    }
                    last_security = authorized.security;
                    last_security.clone()
                }
                ReplayOutcome::Denied(response) => return Ok(response),
            }
        } else {
            last_security.clone()
        };
        let security_parts = current_security.as_ref().map_or(&parts, |state| &state.parts);
        scoped(current_security.as_ref().map(|state| &state.context), async {
            if runtime.config.bind == BindMode::Strict {
                binding = runtime
                    .check_binding(&bodyless(security_parts), memo.bind.as_deref())
                    .await?;
            }
            runtime
                .guard(
                    entry,
                    GuardInput {
                        parts: security_parts,
                        memo,
                        data: snapshot.encoded_data(),
                        signed: true,
                    },
                )
                .await
        })
        .await?;
        security.push(current_security);
        bindings.push(binding);
        lazy_mounts.push(lazy.map(|(props, _)| (props, original_route)));
    }
    validate_bundle(&verified).map_err(protocol)?;
    let order = render_order(&verified)?;

    let render = Render {
        runtime: &runtime,
        budget: Arc::new(Budget::new(&runtime.config)),
        request: &parts,
        security_request: None,
        security_context: None,
    };
    // Validate all signed identities and browser write paths before application code.
    let zone =
        jiff::tz::TimeZone::get(&runtime.config.timezone).map_err(|error| laravel::Error::new(500, error))?;
    let mut components = input.components;
    let mut plans = Vec::with_capacity(components.len());
    for ((snapshot, entry), component) in verified.iter().zip(&registry).zip(&mut components) {
        let mut writes = Vec::new();
        if component.updates.is_empty() {
            plans.push(writes);
            continue;
        }
        // Check the raw combined depth before expansion, cloning or projection.
        for (name, value) in &component.updates {
            let path = checked_path(name, &runtime)?;
            oxwire_core::__private::check_edit_depth(path.segments().len(), value)
                .map_err(|error| protocol(error.into()))?;
        }
        // Do not register a model load for the scratch copy. It exists only
        // to validate the evolving structure and the final row mapping.
        let mut staged = (entry.hydrate)(snapshot)?;
        let mut unique = std::collections::HashSet::new();
        let mut expected = Vec::new();
        let literals = expand_form_updates(staged.as_ref(), &mut component.updates, &runtime)?;
        for (name, value) in std::mem::take(&mut component.updates) {
            let path = checked_path(&name, &runtime)?;
            if path
                .segments()
                .first()
                .is_some_and(|field| snapshot.memo().props.iter().any(|prop| prop == field))
            {
                return Err(laravel::abort_with(
                    500,
                    "Cannot mutate a reactive Oxwire property",
                ));
            }
            if path
                .segments()
                .first()
                .is_none_or(|name| !staged.wire_properties().iter().any(|field| field.name == *name))
            {
                return Err(laravel::abort(500));
            }
            oxwire_core::__private::check_edit_depth(path.segments().len(), &value)
                .map_err(|error| protocol(error.into()))?;
            let literal = literals.contains(&name);
            if !staged.permits_path(&path) {
                let removal = !literal && path.segments().len() > 1 && value.as_str() == Some("__rm__");
                if !removal
                    && staged
                        .get(&path)
                        .is_ok_and(|current| oxwire_core::__private::wire_echo_eq(&current, &value))
                {
                    continue;
                }
                return Err(protocol(Error::Snapshot));
            }
            let locator = staged.keyed_identities(&path, &mut unique);
            let hook_value = staged.hook_value(&path, value.clone());
            let live_value = staged.writable_value(&path, value.clone());
            let before = hook_value.is_none().then(|| staged.get(&path).ok()).flatten();
            oxwire_core::with_date_timezone(zone.clone(), || staged.set(&path, value.clone(), literal))
                .map_err(|error| {
                    if error == crate::PathError::Value && laravel::config().app.debug {
                        laravel::abort_with(500, "Invalid Oxwire property value type")
                    } else {
                        protocol(error.into())
                    }
                })?;
            let hook_value = hook_value.or_else(|| {
                let after = staged.get(&path).ok()?;
                before
                    .as_ref()
                    .is_none_or(|before| !ordered_eq(before, &after))
                    .then_some(Value::Null)
            });
            if let Some(value) = hook_value {
                let identities = staged.keyed_identities(&path, &mut unique);
                let live_value = live_value.ok_or_else(|| protocol(Error::Snapshot))?;
                writes.push(PlannedWrite {
                    name,
                    hook_value: value,
                    live_value,
                    literal,
                    locator,
                });
                expected.push(identities);
            }
        }
        for (write, identities) in writes.iter().zip(expected) {
            let path = checked_path(&write.name, &runtime)?;
            if staged.keyed_identities(&path, &mut unique) != identities {
                return Err(protocol(Error::Snapshot));
            }
        }
        plans.push(writes);
    }

    // Only structurally approved requests reach application model loaders.
    let mut prepared = crate::model::hydrate(|| {
        verified
            .iter()
            .zip(&registry)
            .zip(components)
            .zip(plans)
            .map(|(((snapshot, entry), component), writes)| {
                Ok(Some(((entry.hydrate)(snapshot)?, component, writes)))
            })
            .collect::<Result<Vec<_>>>()
    })
    .await?;

    let mut responses: Vec<_> = (0..verified.len()).map(|_| None).collect();
    let mut removed = BTreeSet::new();
    let mut redirected = false;
    for index in order {
        let snapshot = &verified[index];
        let entry = registry[index];
        let (mut instance, component, writes) =
            prepared[index].take().ok_or_else(|| protocol(Error::Child))?;
        let mut memo = snapshot.memo().clone();
        memo.bind = bindings[index].take();
        let security = security[index].as_ref();
        let render = Render {
            runtime: render.runtime,
            budget: render.budget.clone(),
            request: render.request,
            security_request: security.map(|state| &state.parts),
            security_context: security.map(|state| &state.context),
        };
        let seed = render.budget.take_seed(&memo.id)?;
        let current = reactive_values(instance.as_ref(), &memo.props)?;
        // Livewire v4.4.11, SupportReactiveProps::shouldSkipUpdate (MIT).
        // No real call or client update can be suppressed by this optimization.
        if !memo.props.is_empty()
            && memo.bindings.is_empty()
            && writes.is_empty()
            && component.calls.iter().all(|call| call.method == "$commit")
            && seed.as_ref().is_some_and(|seed| {
                current
                    .iter()
                    .all(|(name, old)| seed.props.get(name).unwrap_or(&Value::Null) == old)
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
            if props.is_empty() {
                memo.extra.shift_remove("attributes");
            } else {
                memo.extra.insert("attributes".into(), Value::Object(props));
            }
            true
        } else {
            instance.hook(Lifecycle::Boot, &mut cx).await?;
            instance.hook(Lifecycle::Initialize, &mut cx).await?;
            instance.hook(Lifecycle::Hydrate, &mut cx).await?;
            for field in instance.wire_properties() {
                if !matches!((field.shape)(), oxwire_core::__private::Shape::Skip) {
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
            let path = checked_path(&name, &runtime)?;
            set_server(instance.as_mut(), &name, old)?;
            instance.hook(Lifecycle::Updating(&path, &new), &mut cx).await?;
            set_server(instance.as_mut(), &name, new)?;
            instance.hook(Lifecycle::Updated(&path), &mut cx).await?;
        }

        // Replay only approved writable input. Each updating hook sees
        // preceding writes and the live row located by its approved key.
        let mut paths = Vec::with_capacity(writes.len());
        for write in &writes {
            let submitted = checked_path(&write.name, &runtime)?;
            let name = instance.locate_rows(&submitted, &write.locator)?;
            let path = checked_path(&name, &runtime)?;
            instance
                .hook(Lifecycle::Updating(&path, &write.hook_value), &mut cx)
                .await?;
            // A trusted hook can move a row. Do not apply to a new occupant.
            let name = instance.locate_rows(&submitted, &write.locator)?;
            let path = checked_path(&name, &runtime)?;
            oxwire_core::with_date_timezone(zone.clone(), || {
                instance.set(&path, write.live_value.clone(), write.literal)
            })
            .map_err(|error| protocol(error.into()))?;
            paths.push((name, write));
        }
        for (name, write) in &paths {
            let submitted = checked_path(name, &runtime)?;
            let name = instance.locate_rows(&submitted, &write.locator)?;
            let path = checked_path(&name, &runtime)?;
            if let Some((inner, value)) = &model_seed
                && path.segments().first() == Some(&inner.as_str())
            {
                // BaseModelable::update (MIT). A stale browser write must
                // not undo an update seeded by the parent in this bundle.
                set_server(instance.as_mut(), inner, value.clone())?;
            }
            instance.hook(Lifecycle::Updated(&path), &mut cx).await?;
        }
        let calls = component.calls;
        let mut returns = Vec::with_capacity(calls.len());
        let mut all_renderless = !calls.is_empty();
        for (index, call) in calls.into_iter().enumerate() {
            cx.call_renderless = call
                .metadata
                .get("renderless")
                .and_then(serde_json::Value::as_bool)
                == Some(true);
            let is_json = (entry.methods)()
                .iter()
                .any(|spec| spec.json && spec.name == call.method);
            let result = if is_json {
                // Both the static table and authenticated snapshot must declare JSON.
                if !["json", "async"].iter().all(|key| {
                    memo.extra
                        .get(*key)
                        .and_then(serde_json::Value::as_array)
                        .is_some_and(|methods| {
                            methods
                                .iter()
                                .any(|name| name.as_str() == Some(call.method.as_str()))
                        })
                }) {
                    return Err(protocol(Error::Snapshot));
                }

                // Livewire v4.4.11, SupportJson (MIT): action errors are returned
                // as call-local metadata, never as the update status.
                cx.skip_render();
                #[cfg(feature = "testing")]
                let previous_rules = std::mem::take(&mut cx.failed_rules);
                let previous = cx.take_errors();
                let result = instance.call(&mut cx, call).await;
                let errors = cx.take_errors();
                cx.put_errors(previous);
                #[cfg(feature = "testing")]
                {
                    cx.failed_rules = previous_rules;
                }
                match result {
                    Ok(value) => value,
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
                match call.method.as_str() {
                    "$refresh" | "$commit" | "$sync" | "$set" => serde_json::Value::Null,
                    "__lazyLoad" if memo.extra.get("lazyLoaded") == Some(&Value::Bool(true)) => {
                        serde_json::Value::Null
                    }
                    // Livewire 4.4.11 rejects a direct lifecycle call before
                    // searching its action table.
                    method if lifecycle_method(method) => return Err(laravel::abort(500)),
                    "_startUpload" | "_finishUpload" | "_uploadErrored" | "_removeUpload" => {
                        crate::upload::call(entry, instance.as_mut(), &runtime, &memo, &mut cx, &call).await?
                    }
                    _ => instance.call(&mut cx, call).await?,
                }
            };
            all_renderless &= cx.call_renderless;
            returns.push(result);
        }
        let retained: BTreeMap<_, _> = snapshot
            .retained_children()
            .map(|(key, child)| (key.to_owned(), child.clone()))
            .collect();
        if all_renderless || removed_by_parent {
            cx.skip_render();
        }
        let (html, hints, instance) = render
            .update(entry, instance, &mut cx, &mut memo, &retained, lazy_mounted)
            .await?;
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
    let mut components = responses
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| protocol(Error::Child))?;
    let mut assets = serde_json::Map::new();
    for component in &mut components {
        if let ComponentResponse::Updated { effects, .. } = component
            && let Some(html) = &mut effects.html
        {
            render.budget.drain_assets(html, &mut assets)?;
        }
    }
    // serde_json's ordered map preserves the order in which the assets were
    // encountered in the rendered HTML. Livewire uses [] when it has none.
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
            hook(&mut payload)?;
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

struct PlannedWrite {
    name: String,
    hook_value: Value,
    live_value: Value,
    literal: bool,
    locator: Vec<crate::component::RowIdentity>,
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
            .any(|field| field.name == name && (field.shape)().is_form());
        let root = checked_path(&name, runtime)?;
        if is_form
            && instance.permits_path(&root)
            && instance.get(&root).is_ok_and(|value| !value.is_null())
            && let Value::Object(object) = value
        {
            for (field, child) in object {
                let name = format!("{name}.{field}");
                if field.contains('.') {
                    return Err(protocol(Error::Snapshot));
                }
                let path = checked_path(&name, runtime)?;
                if !instance.permits_path(&path) {
                    if instance
                        .get(&path)
                        .is_ok_and(|original| oxwire_core::__private::wire_echo_eq(&original, &child))
                    {
                        continue;
                    }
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

fn ordered_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|((ka, a), (kb, b))| ka == kb && ordered_eq(a, b))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| ordered_eq(a, b))
        }
        _ => a == b,
    }
}

fn checked_path<'a>(name: &'a str, runtime: &Runtime) -> Result<Path<'a>> {
    Path::parse_with_limit(name, runtime.config.payload.max_path_depth.unwrap_or(usize::MAX))
        .map_err(|error| protocol(error.into()))
}

fn set_server(instance: &mut dyn Instance, name: &str, value: Value) -> Result<()> {
    instance.seed(name, value)
}
