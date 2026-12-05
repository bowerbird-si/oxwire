use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use axum::body::{Body, Bytes, to_bytes};
use laravel::{
    container::Inject,
    http::{Json, Method, Middleware, Next, Request, Response, header},
    rate_limit::{self, Limit},
};

use crate::{
    ComponentResponse, Error, Lifecycle, Path, Result, UpdateRequest, UpdateResponse, VerifiedSnapshot,
    component::{Denied, protocol},
    page::{Budget, Render, cache_headers, current_locale, restore_locale},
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
        if request.method() != Method::POST || request.path() != self.0.update_path {
            return Ok(next.run(request).await);
        }
        let is_json = request
            .header(header::CONTENT_TYPE)
            .and_then(|value| value.parse::<mime::Mime>().ok())
            .is_some_and(|content| {
                content.type_() == mime::APPLICATION
                    && content.subtype() == mime::JSON
                    && content.suffix().is_none()
            });
        if !request.headers().contains_key("x-livewire") || !is_json {
            return Err(laravel::abort(404));
        }
        let (mut parts, body) = request.into_http().into_parts();
        let bytes = to_bytes(body, self.0.config.payload.max_body_bytes)
            .await
            .map_err(|_| protocol(Error::Limit))?;
        parts.extensions.insert(RawUpdate(bytes.clone()));
        let mut response = next
            .run(Request::from_http(axum::http::Request::from_parts(
                parts,
                Body::from(bytes.clone()),
            )))
            .await;
        // The framework's stock CSRF middleware can reject invalid JSON with
        // 400 before the handler sees it. Only translate invalid JSON here.
        // Leave application or middleware errors at their own status.
        if response.status() == 400 && serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_err() {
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
    let input = UpdateRequest::parse(&raw, &runtime.config.payload).map_err(protocol)?;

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
            .components
            .get(memo.name.as_str())
            .ok_or_else(|| protocol(Error::Snapshot))?;
        if memo.release != runtime.release(entry) || memo.bind.is_some() {
            return Err(protocol(Error::Snapshot));
        }
        verified.push(snapshot);
        registry.push(*entry);
    }

    let replay = request.extension::<Arc<Replay>>().cloned().ok_or_else(|| {
        laravel::abort_with(500, "serve the application with OxwireServiceProvider::router")
    })?;
    let session = request.extension::<laravel::session::Session>().cloned();
    let (parts, _) = request.into_http().into_parts();
    let mut last_route = None;
    for snapshot in &verified {
        let memo = snapshot.memo();
        if memo.origin != origin {
            return Err(laravel::abort(404));
        }
        let route = (&memo.method, &memo.path, &memo.route);
        if last_route != Some(route) {
            match replay
                .authorize(&parts, client, &runtime.update_path, memo)
                .await?
            {
                ReplayOutcome::Skipped => {}
                ReplayOutcome::Allowed => last_route = Some(route),
                ReplayOutcome::Denied(response) => return Ok(response),
            }
        }
    }
    validate_bundle(&verified).map_err(protocol)?;
    let order = render_order(&verified)?;

    let render = Render {
        runtime: &runtime,
        budget: Arc::new(Budget::new(&runtime.config)),
        request: &parts,
    };
    // Finish typed writes in all components before running any browser calls.
    let mut prepared = Vec::with_capacity(verified.len());
    for ((snapshot, entry), component) in verified.iter().zip(&registry).zip(input.components) {
        restore_locale(&snapshot.memo().locale)?;
        let mut instance = (entry.hydrate)(snapshot)?;
        let mut cx = render.cx(snapshot.memo(), entry);
        cx.restore_errors(&snapshot.memo().errors);
        #[cfg(feature = "testing")]
        if let Some(probe) = parts.extensions.get::<crate::test::Probe>() {
            probe.restore_rules(snapshot.memo(), &mut cx);
        }
        let updates = component
            .updates
            .iter()
            .map(|(path, value)| {
                let path = Path::parse_with_limit(path, runtime.config.payload.max_path_depth)
                    .map_err(|error| protocol(error.into()))?;
                if !instance.permits_path(&path) {
                    return Err(protocol(Error::Snapshot));
                }
                Ok((path, value))
            })
            .collect::<Result<Vec<_>>>()?;
        instance.hook(Lifecycle::Boot, &mut cx).await?;
        instance.hook(Lifecycle::Hydrate, &mut cx).await?;
        for field in instance.wire_properties() {
            if !matches!((field.shape)(), oxwire_core::__private::Shape::Skip) {
                instance
                    .hook(Lifecycle::HydrateProperty(field.name), &mut cx)
                    .await?;
            }
        }
        instance.hook(Lifecycle::Booted, &mut cx).await?;

        // Livewire v4.4.11, HandleComponents::updateProperties (MIT):
        // each updating hook sees previous writes, but updated hooks see the whole batch.
        for (path, value) in &updates {
            instance.hook(Lifecycle::Updating(path, value), &mut cx).await?;
            instance
                .set(path, (*value).clone())
                .map_err(|error| protocol(error.into()))?;
        }
        for (path, _) in &updates {
            instance.hook(Lifecycle::Updated(path), &mut cx).await?;
        }
        prepared.push(Some((instance, cx, component.calls, current_locale())));
    }

    let mut responses: Vec<_> = (0..verified.len()).map(|_| None).collect();
    let mut removed = BTreeSet::new();
    let mut redirected = false;
    for index in order {
        let snapshot = &verified[index];
        let entry = registry[index];
        let (mut instance, mut cx, calls, locale) =
            prepared[index].take().ok_or_else(|| protocol(Error::Child))?;
        restore_locale(&locale)?;
        let mut memo = snapshot.memo().clone();
        let removed_by_parent = removed.contains(&memo.id)
            || memo
                .parent
                .as_ref()
                .is_some_and(|parent| removed.contains(&parent.0));
        if removed_by_parent {
            removed.insert(memo.id.clone());
            cx.skip_render();
        }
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

                // Livewire v4.4.11, SupportJson (MIT). Oxwire intentionally
                // suppresses every non-validation error other than a policy denial.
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
                        } else {
                            serde_json::json!({"status": 500})
                        };
                        cx.effects.returns_meta.insert(index, meta);
                        serde_json::Value::Null
                    }
                }
            } else {
                match call.method.as_str() {
                    "$refresh" | "$commit" | "$sync" | "$set" => serde_json::Value::Null,
                    // Livewire 4.4.11 rejects a direct lifecycle call before
                    // searching its action table.
                    "mount" => return Err(laravel::abort(500)),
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
            .update(entry, instance, &mut cx, &mut memo, &retained)
            .await?;
        if html.is_some() {
            for (key, old) in &snapshot.memo().kids {
                if memo.kids.get(key).is_none_or(|new| new.id != old.id) {
                    removed.insert(old.id.clone());
                }
            }
        }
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
    let mut response = Response::new(Json(UpdateResponse {
        components: responses
            .into_iter()
            .collect::<Option<_>>()
            .ok_or_else(|| protocol(Error::Child))?,
        ..Default::default()
    }));
    if !verified.is_empty() {
        cache_headers(&mut response);
    }
    Ok(response)
}
