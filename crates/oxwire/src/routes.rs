use std::{
    any::type_name,
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::body::Body;
use laravel::{
    auth::{Authenticate, RedirectIfAuthenticated, RequireVerifiedEmail},
    context::Context,
    http::{
        IntoMiddleware, Method, Middleware, MiddlewareConfig, MiddlewareGroup, Next, Request, Response,
        StatusCode, header,
    },
    routing::{RouteInfo, RouteTable, Router, Routing},
    session::Session,
};
use laravel_core::context::Internals as _;
use laravel_http::routing::{
    assets::Assets,
    table::{Serving, compile},
};
use tower::{ServiceExt as _, layer::util::Identity};

use crate::{Memo, Result, page::PageRender};

/// A configured middleware to replay when it appears on the original page route.
///
/// Use the same configuration for the original route and replay. Applications that
/// need different policy settings should give each policy its own middleware type.
///
/// ```
/// use oxwire::{OxwireServiceProvider, PersistentMiddleware};
/// let provider = OxwireServiceProvider::default().persistent_middleware([
///     PersistentMiddleware::new(laravel::auth::Authenticate),
/// ]);
/// ```
#[derive(Clone)]
pub struct PersistentMiddleware {
    name: &'static str,
    group: MiddlewareGroup,
}

impl PersistentMiddleware {
    /// Register one middleware value, such as a tenant or authorization policy.
    pub fn new<M: Middleware>(middleware: M) -> Self {
        Self {
            name: type_name::<M>(),
            group: middleware.into_group(),
        }
    }
}

impl IntoMiddleware for PersistentMiddleware {
    fn into_group(self) -> MiddlewareGroup {
        self.group
    }
}

pub(crate) fn defaults() -> HashMap<&'static str, MiddlewareGroup> {
    [
        PersistentMiddleware::new(Authenticate),
        PersistentMiddleware::new(RequireVerifiedEmail),
        PersistentMiddleware::new(RedirectIfAuthenticated),
    ]
    .into_iter()
    .map(PersistentMiddleware::into_entry)
    .collect()
}

impl PersistentMiddleware {
    pub(crate) fn into_entry(self) -> (&'static str, MiddlewareGroup) {
        (self.name, self.group)
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RouteIdentity {
    uri: String,
    domain: Option<String>,
}

impl RouteIdentity {
    pub(crate) fn of(request: &Request) -> Option<Self> {
        let route = request.current_route()?;
        Some(Self {
            uri: route.uri().trim_start_matches('/').to_owned(),
            domain: route.domain().map(str::to_owned),
        })
    }
}

/// A compiled, handler-free copy of the app's registered routes. No page
/// handler can run during replay. Use the same router for matching (including
/// optional/custom parameters, host precedence and URI decoding), rather than
/// approximating it with a new pattern matcher. Replace this with the native
/// matching API when https://github.com/laravel/rust-framework/issues/860 lands.
pub(crate) fn shadow(persistent: &HashMap<&'static str, MiddlewareGroup>) -> Result<axum::Router> {
    let context = Context::current().ok_or_else(|| laravel::abort(500))?;
    let records = context.part::<RouteTable>().iter().cloned().collect::<Vec<_>>();
    let mut routing = Routing::default();
    let persistent = persistent.clone();
    routing.routes(move |router| {
        for route in records {
            if let Some(domain) = route.domain.clone() {
                router
                    .domain(&domain)
                    .group(|router| register(router, &route, &persistent));
            } else {
                register(router, &route, &persistent);
            }
        }
    });

    let assets = Arc::new(Assets::new(Vec::new(), false));
    let serving = Serving {
        boundary: Identity::new(),
        leaf_boundary: Identity::new(),
        unmatched: |request| Box::pin(async move { Err(request) }),
    };
    compile(
        routing.collect(),
        None,
        &MiddlewareConfig::default(),
        &serving,
        Path::new(""),
        &assets,
    )
    .map(|(router, _)| router)
    .map_err(|errors| {
        tracing::error!(?errors, "cannot compile the Oxwire persistent route table");
        laravel::abort(500)
    })
}

fn register(router: &mut Router, info: &RouteInfo, policy: &HashMap<&'static str, MiddlewareGroup>) {
    let skipped = [
        type_name::<laravel::cookie::EncryptCookies>(),
        type_name::<SessionStarter>(),
        type_name::<laravel::http::middleware::LimitBody>(),
        type_name::<laravel::http::middleware::LimitUploads>(),
        type_name::<laravel::http::middleware::Timeout>(),
        type_name::<laravel::http::middleware::PreventRequestForgery>(),
        type_name::<PageRender>(),
    ];
    // Unknown route middleware may be a policy. Never authorize a request by
    // silently dropping it. Register the configured policy with the provider.
    // RouteInfo exposes custom keys in the URI, but not scope_bindings or
    // without_scoped_bindings. With more than one parameter a binding could
    // authorize a model outside its parent on replay. Refuse that context
    // until the framework can return the original binding settings.
    let params = info.uri.bytes().filter(|&b| b == b'{').count()
        + info
            .domain
            .as_deref()
            .map_or(0, |domain| domain.bytes().filter(|&b| b == b'{').count());
    let supported = params <= 1
        && !info.handler.starts_with("redirect ")
        && info
            .middleware
            .iter()
            .all(|name| skipped.contains(&name.as_str()) || policy.contains_key(name.as_str()));
    let stack = info
        .middleware
        .iter()
        .filter_map(|name| policy.get(name.as_str()));
    let methods = info
        .methods
        .iter()
        .filter_map(|value| value.parse::<Method>().ok())
        .collect::<Vec<_>>();
    let route = if info.uri.ends_with("/{fallback}") {
        return;
    } else if info.methods.iter().any(|method| method == "ANY") {
        router.any(&info.uri, authorized)
    } else {
        router.on(&methods, &info.uri, authorized)
    };
    route.middleware(CheckMatch(supported));
    for policy in stack {
        route.middleware(policy.clone());
    }
}

type SessionStarter = laravel_http::session::StartSession;

#[derive(Clone)]
struct Expected(RouteIdentity, Arc<AtomicBool>);

struct CheckMatch(bool);

impl Middleware for CheckMatch {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if self.0
            && let Some(expected) = request.extension::<Expected>()
            && RouteIdentity::of(&request).as_ref() == Some(&expected.0)
        {
            expected.1.store(true, Ordering::Relaxed);
            return Ok(next.run(request).await);
        }
        Ok(Response::default().with_status(StatusCode::NOT_FOUND))
    }
}

#[derive(Clone)]
struct Authorized;

async fn authorized() -> Response {
    let mut response = Response::default().with_status(StatusCode::NO_CONTENT);
    response.extensions_mut().insert(Authorized);
    response
}

pub(crate) async fn authorize(
    router: &axum::Router,
    source: &axum::http::request::Parts,
    client: IpAddr,
    memo: &Memo,
) -> Result<Option<Response>> {
    let context = Context::current().ok_or_else(|| laravel::abort(500))?;
    let identity: RouteIdentity =
        serde_json::from_value(memo.route.clone().ok_or_else(|| laravel::abort(404))?)
            .map_err(|_| laravel::abort(404))?;
    let uri = format!("{}/{}", memo.origin, memo.path);
    let mut request = axum::http::Request::builder()
        .uri(uri)
        .method(memo.method.as_str())
        .body(Body::empty())
        .map_err(|_| laravel::abort(404))?;
    // Rebuild the HTTP request without the update's loaded input, stale route,
    // or cached principal. Only transfer facts that belong to this session.
    for name in [
        header::HOST,
        header::COOKIE,
        header::AUTHORIZATION,
        header::USER_AGENT,
    ] {
        for value in source.headers.get_all(&name) {
            request.headers_mut().append(name.clone(), value.clone());
        }
    }
    if let Some(session) = source.extensions.get::<Session>() {
        request.extensions_mut().insert(session.clone());
    }
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(SocketAddr::new(client, 0)));
    let matched = Arc::new(AtomicBool::new(false));
    request
        .extensions_mut()
        .insert(Expected(identity, matched.clone()));

    // A replay must not overwrite the outer request's route or reuse its
    // request-local authorizations. With no request state, Laravel attaches
    // its genuine CurrentRoute and route parameters to the rebuilt request.
    let response = context
        .of_application()
        .scope(router.clone().oneshot(request))
        .await;
    let response = match response {
        Ok(response) => response,
        Err(never) => match never {},
    };
    if !matched.load(Ordering::Relaxed) {
        return Err(laravel::abort(404));
    }
    if response.status().is_success() {
        if response.extensions().get::<Authorized>().is_some() {
            Ok(None)
        } else {
            // A 2xx short circuit did not reach the replay authorization gate.
            Err(laravel::abort(403))
        }
    } else {
        Ok(Some(Response::from_http(response)))
    }
}
