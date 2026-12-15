use std::{
    any::{TypeId, type_name},
    collections::{BTreeSet, HashMap},
    fmt::Write,
    future::Future,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::{
    body::Body,
    http::{Extensions, Uri},
};
use futures_util::future::BoxFuture;
use laravel::{
    Application,
    auth::{Authenticate, RedirectIfAuthenticated, RequestGuard, RequireVerifiedEmail},
    config::Env,
    context::Context,
    cookie::EncryptCookies,
    http::{
        IntoMiddleware, Method, Middleware, MiddlewareGroup, Next, Request, Response, StatusCode, header,
        middleware,
    },
    routing::{CurrentRoute, RouteInfo, RouteTable, Router},
    session::Session,
};
use tower::ServiceExt as _;

use crate::{Memo, Result, page::PageRender};

/// An authorization check for an update, run with the current user and session
/// and the original page's method, path and fresh route parameters.
///
/// ```
/// use laravel::http::{Request, Response};
/// use oxwire::PersistentPolicy;
///
/// struct CheckTeam;
/// impl PersistentPolicy for CheckTeam {
///     async fn check(&self, request: &Request) -> oxwire::Result<Option<Response>> {
///         let permitted = request.session()?.get::<String>("team");
///         if permitted.is_some() && permitted.as_deref() == request.route("team") {
///             Ok(None)
///         } else {
///             Err(laravel::abort(403))
///         }
///     }
/// }
/// ```
pub trait PersistentPolicy: Send + Sync + 'static {
    /// Allow with `Ok(None)`, or stop replay with an HTTP response or error.
    /// Use `request.model::<T>(name)` to load a bound model for the matched route.
    ///
    /// ```
    /// use laravel::http::{Request, Response};
    /// use oxwire::PersistentPolicy;
    ///
    /// struct CheckTeam;
    /// impl PersistentPolicy for CheckTeam {
    ///     async fn check(&self, request: &Request) -> oxwire::Result<Option<Response>> {
    ///         let permitted = request.session()?.get::<String>("team");
    ///         if permitted.is_some() && permitted.as_deref() == request.route("team") {
    ///             Ok(None)
    ///         } else {
    ///             Err(laravel::abort(403))
    ///         }
    ///     }
    /// }
    /// ```
    fn check(&self, request: &Request) -> impl Future<Output = Result<Option<Response>>> + Send;
}

struct CheckPolicy<P>(P);

impl<P: PersistentPolicy> Middleware for CheckPolicy<P> {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if let Some(response) =
            crate::runtime::user_callback_async(async { self.0.check(&request).await }).await??
        {
            return Ok(response);
        }
        Ok(next.run(request).await)
    }
}

/// A replay policy keyed by the original route middleware's Rust type.
///
/// ```
/// use oxwire::{OxwireServiceProvider, PersistentMiddleware};
/// let provider = OxwireServiceProvider::default().persistent_middleware([
///     PersistentMiddleware::native(laravel::auth::Authenticate),
/// ]);
/// ```
#[derive(Clone)]
pub struct PersistentMiddleware {
    name: &'static str,
    group: MiddlewareGroup,
}

impl PersistentMiddleware {
    /// Replay `policy` wherever the route lists middleware type `M`.
    ///
    /// ```
    /// # struct CheckTeam;
    /// # struct TeamMiddleware;
    /// # impl oxwire::PersistentPolicy for CheckTeam {
    /// #     async fn check(&self, _: &laravel::http::Request) -> oxwire::Result<Option<laravel::http::Response>> {
    /// #         Ok(None)
    /// #     }
    /// # }
    /// let replay = oxwire::PersistentMiddleware::new::<TeamMiddleware>(CheckTeam);
    /// ```
    pub fn new<M: 'static>(policy: impl PersistentPolicy) -> Self {
        Self {
            name: type_name::<M>(),
            group: CheckPolicy(policy).into_group(),
        }
    }

    /// Replay middleware itself when it is safe to run on a bodyless request.
    /// Supply the same configuration as the original route.
    ///
    /// ```
    /// let replay = oxwire::PersistentMiddleware::native(laravel::auth::Authenticate);
    /// ```
    pub fn native<M: Middleware>(middleware: M) -> Self {
        Self {
            name: type_name::<M>(),
            group: CheckedMiddleware(middleware).into_group(),
        }
    }

    /// Replay the same guard as `Authenticate::via::<G>()` on a page route.
    /// Each request guard has a distinct middleware type and must be listed.
    ///
    /// ```
    /// # fn register<G: laravel::auth::RequestGuard>() {
    /// let replay = oxwire::PersistentMiddleware::guard::<G>();
    /// # }
    /// ```
    pub fn guard<G: RequestGuard>() -> Self {
        Self::native(Authenticate::via::<G>())
    }

    /// Replay a route middleware's authorization check. Call the framework's
    /// `request.authorize` in the check to preserve policy denial statuses.
    ///
    /// ```
    /// # use laravel::http::{Middleware, Next, Request, Response};
    /// # struct CanEdit;
    /// # impl Middleware for CanEdit {
    /// #     async fn handle(&self, request: Request, next: Next) -> oxwire::Result<Response> {
    /// #         Ok(next.run(request).await)
    /// #     }
    /// # }
    /// use oxwire::PersistentMiddleware;
    /// let policy = PersistentMiddleware::authorize::<CanEdit>(|request| Box::pin(async move {
    ///     if request.route("post").is_none() {
    ///         return Err(laravel::abort(404));
    ///     }
    ///     Ok(())
    /// }));
    /// ```
    pub fn authorize<M: 'static>(check: for<'a> fn(&'a Request) -> BoxFuture<'a, Result<()>>) -> Self {
        Self::new::<M>(Authorize(check))
    }

    pub(crate) fn into_entry(self) -> (&'static str, MiddlewareGroup) {
        (self.name, self.group)
    }
}

struct CheckedMiddleware<M>(M);

impl<M: Middleware> Middleware for CheckedMiddleware<M> {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        crate::runtime::user_callback_async(async { self.0.handle(request, next).await }).await?
    }
}

struct Authorize(for<'a> fn(&'a Request) -> BoxFuture<'a, Result<()>>);

impl PersistentPolicy for Authorize {
    async fn check(&self, request: &Request) -> Result<Option<Response>> {
        (self.0)(request).await?;
        Ok(None)
    }
}

pub(crate) fn defaults() -> HashMap<&'static str, MiddlewareGroup> {
    [
        PersistentMiddleware::native(Authenticate),
        PersistentMiddleware::native(RequireVerifiedEmail),
        PersistentMiddleware::native(RedirectIfAuthenticated),
    ]
    .into_iter()
    .map(PersistentMiddleware::into_entry)
    .collect()
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RouteIdentity {
    uri: String,
    domain: Option<String>,
}

impl RouteIdentity {
    pub(crate) fn of(request: &Request) -> Option<Self> {
        let route = request.current_route()?;
        Some(Self::new(route.uri(), route.domain()))
    }

    pub(crate) fn new(uri: &str, domain: Option<&str>) -> Self {
        Self {
            uri: uri.trim_start_matches('/').to_owned(),
            domain: domain.map(str::to_owned),
        }
    }
}

struct MethodMatch {
    index: usize,
    pattern: Box<str>,
}

#[derive(Default)]
struct Host {
    methods: HashMap<Method, matchit::Router<MethodMatch>>,
}

impl Host {
    fn match_method<'a>(
        &'a self,
        method: &Method,
        path: &'a str,
    ) -> Option<matchit::Match<'a, 'a, &'a MethodMatch>> {
        let lookup = |target: &Method| self.methods.get(target)?.at(path).ok();
        let found = lookup(method);
        if *method != Method::HEAD {
            return found;
        }
        // A `GET` route also answers `HEAD`; compare both trees and keep `HEAD` on a tie.
        match (found, lookup(&Method::GET)) {
            (Some(head), Some(get)) if is_more_specific(&get.value.pattern, &head.value.pattern) => Some(get),
            (Some(head), _) => Some(head),
            (None, get) => get,
        }
    }
}

/// Whether `left` outranks `right` in `matchit` for a path both patterns match: static segments
/// beat wildcards, longer static prefixes beat shorter ones, and `{param}` beats `{*catchall}`.
fn is_more_specific(left: &str, right: &str) -> bool {
    let rank = |segment: &str| match segment.find('{') {
        None => (usize::MAX, true),
        Some(prefix) => (prefix, !segment[prefix + 1..].starts_with('*')),
    };

    left.split('/').map(rank).gt(right.split('/').map(rank))
}

#[derive(Clone)]
struct Entry {
    identity: RouteIdentity,
    methods: Vec<Method>,
    info: RouteInfo,
    has_policy: bool,
}

struct Matcher {
    hosts: HashMap<Option<String>, Host>,
    entries: Vec<Entry>,
    ambiguous: Vec<RouteInfo>,
    guaranteed_fallback_start: usize,
}

// Replace this matcher and the handler-free replay router when the framework
// exposes matching and middleware/binding metadata:
// https://github.com/laravel/rust-framework/issues/860
// https://github.com/laravel/rust-framework/issues/911
impl Matcher {
    fn new(table: &RouteTable) -> Result<Self> {
        let mut entries = Vec::new();
        let mut groups = HashMap::<_, HashMap<Method, HashMap<String, usize>>>::new();
        // Laravel records every ordinary route before every fallback. Real
        // Applications append the private `/_workflow/resume` sentinel as the
        // last ordinary route, and API route files add the private
        // `<api_prefix>/{fallback}` record first among fallbacks. Every record
        // at or after either verified boundary is provably a fallback.
        let workflow_end = table
            .iter()
            .enumerate()
            .filter(|(_, route)| is_framework_workflow_sentinel(route))
            .map(|(index, _)| index + 1)
            .last();
        let api_fallback_start = table.iter().position(is_framework_api_fallback_route);
        let guaranteed_fallback_start = workflow_end
            .into_iter()
            .chain(api_fallback_start)
            .min()
            .unwrap_or_else(|| table.len());
        // Before that marker, RouteInfo does not expose the ordinary/fallback
        // boundary. Do not replay ambiguous trailing records as ordinary page
        // routes. Update URL and replay checks handle that suffix separately.
        let fallback_like = |route: &RouteInfo| {
            route.uri.ends_with("/{fallback}") && route.methods.as_slice() == ["GET", "HEAD"]
        };
        let first_fallback = table
            .iter()
            .take(guaranteed_fallback_start)
            .enumerate()
            .filter(|(_, route)| !fallback_like(route))
            .map(|(index, _)| index + 1)
            .last()
            .unwrap_or_default();
        for info in table.iter().take(first_fallback) {
            let methods = if info.methods.iter().any(|m| m == "ANY") {
                vec![
                    Method::GET,
                    Method::HEAD,
                    Method::POST,
                    Method::PUT,
                    Method::PATCH,
                    Method::DELETE,
                    Method::OPTIONS,
                ]
            } else {
                info.methods
                    .iter()
                    .map(|m| m.parse().map_err(|error| laravel::Error::new(500, error)))
                    .collect::<Result<_>>()?
            };
            let entry = Entry {
                identity: RouteIdentity::new(&info.uri, info.domain.as_deref()),
                methods,
                info: info.clone(),
                has_policy: false,
            };
            let implicit = implicit_head(&entry);
            let index = entries.len();
            let by_method = groups.entry(info.domain.clone()).or_default();
            for pattern in patterns(&info.uri) {
                for method in &entry.methods {
                    if *method == Method::HEAD && implicit {
                        continue;
                    }
                    by_method
                        .entry(method.clone())
                        .or_default()
                        .insert(pattern.clone(), index);
                }
            }
            entries.push(entry);
        }

        let mut hosts = HashMap::new();
        for (domain, by_method) in groups {
            let mut host = Host::default();
            for (method, paths) in by_method {
                let mut tree = matchit::Router::new();
                for (pattern, index) in paths {
                    let matched = MethodMatch {
                        index,
                        pattern: pattern.as_str().into(),
                    };
                    tree.insert(pattern, matched)
                        .map_err(|error| laravel::Error::new(500, error))?;
                }
                host.methods.insert(method, tree);
            }
            hosts.insert(domain, host);
        }
        Ok(Self {
            hosts,
            entries,
            ambiguous: table
                .iter()
                .take(guaranteed_fallback_start)
                .skip(first_fallback)
                .cloned()
                .collect(),
            guaranteed_fallback_start,
        })
    }

    fn matches_update(&self, update: usize, host: &str, path: &str) -> bool {
        self.resolve(host, path, &Method::POST)
            .is_some_and(|(index, _)| index == update)
    }

    fn ambiguous_shadows_entry(&self, winner_index: usize, host: &str, path: &str, method: &Method) -> bool {
        let winner = &self.entries[winner_index];
        let winner_patterns: Vec<String> = patterns(&winner.info.uri)
            .into_iter()
            .filter(|pattern| route_pattern_matches(pattern, path))
            .collect();
        self.ambiguous.iter().any(|route| {
            if is_framework_api_fallback_route(route)
                || !route_accepts_method(route, method)
                || domain_captures(route.domain.as_deref(), host).is_none()
            {
                return false;
            }
            if route.domain == winner.info.domain {
                // Same host group: a strictly more specific ordinary route in
                // the ambiguous suffix wins per-method lookup in matchit when it
                // accepts the requested method.
                !winner_patterns.is_empty()
                    && patterns(&route.uri).into_iter().any(|candidate| {
                        winner_patterns
                            .iter()
                            .all(|winner_pattern| strictly_more_specific(winner_pattern, &candidate, path))
                    })
            } else if route.domain.is_some() && winner.info.domain.is_none() {
                // Named-domain ordinary route takes priority over a generic-host
                // route only if it wins per-method lookup within its own domain.
                patterns(&route.uri).into_iter().any(|candidate| {
                    route_pattern_matches(&candidate, path)
                        && self.candidate_wins_in_domain(&route.domain, &candidate, path, method)
                })
            } else {
                // Winner is either on a named domain against a generic candidate
                // (named domain beats generic), or on an earlier-registered named
                // domain (earlier order beats suffix).
                false
            }
        })
    }

    fn candidate_wins_in_domain(
        &self,
        domain: &Option<String>,
        candidate: &str,
        path: &str,
        method: &Method,
    ) -> bool {
        let Some(host) = self.hosts.get(domain) else {
            return true;
        };
        let Some(found) = host.match_method(method, path) else {
            return true;
        };
        let winner_pattern = found.value.pattern.as_ref();
        if strictly_more_specific(winner_pattern, candidate, path) {
            return true;
        }
        winner_pattern == candidate
            && (*method != Method::HEAD || implicit_head(&self.entries[found.value.index]))
    }

    fn resolve(&self, host: &str, path: &str, method: &Method) -> Option<(usize, Params)> {
        let mut best = None;
        for (domain, routes) in &self.hosts {
            let Some(mut params) = domain_captures(domain.as_deref(), host) else {
                continue;
            };
            let Some(found) = routes.match_method(method, path) else {
                continue;
            };
            let index = found.value.index;
            let priority = (domain.is_none(), index);
            if best.as_ref().is_some_and(|(winner, _)| *winner <= priority) {
                continue;
            }
            // Decode only the winning route, just like Axum. Bad UTF-8
            // cannot fall through to a different domain or path.
            params.extend(
                found
                    .params
                    .iter()
                    .map(|(key, value)| (key.to_owned(), value.to_owned())),
            );
            let first_path = params.len() - found.params.len();
            best = Some((priority, (params, first_path)));
        }
        let ((_, index), (mut params, first_path)) = best?;
        for (_, value) in &mut params[first_path..] {
            *value = percent_encoding::percent_decode_str(value)
                .decode_utf8()
                .ok()?
                .into_owned();
        }
        Some((index, params))
    }
}

type Params = Vec<(String, String)>;

fn domain_captures(pattern: Option<&str>, host: &str) -> Option<Params> {
    let Some(pattern) = pattern else {
        return Some(Vec::new());
    };
    let mut labels = host.split('.');
    let mut params = Vec::new();
    for label in pattern.split('.') {
        let value = labels.next()?;
        if let Some(name) = label.strip_prefix('{').and_then(|label| label.strip_suffix('}')) {
            if value.is_empty()
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            {
                return None;
            }
            params.push((name.to_owned(), value.to_ascii_lowercase()));
        } else if !label.eq_ignore_ascii_case(value) {
            return None;
        }
    }
    labels.next().is_none().then_some(params)
}

// These are diagnostic samples, not a proof over all parameter values.
const BOOT_ROUTE_LIMIT: usize = 1024;
const BOOT_FILLS: [&str; 2] = ["oxwire", "oxwire-alt"];

fn check_update_shadows(table: &RouteTable, update: &RouteInfo, matcher: &Matcher) -> Result<()> {
    if update.domain.is_some() {
        return Err(laravel::abort_with(
            500,
            "Oxwire update route must not be restricted to a domain",
        ));
    }
    for (index, route) in table
        .iter()
        .enumerate()
        .take(BOOT_ROUTE_LIMIT.min(matcher.guaranteed_fallback_start))
    {
        if std::ptr::eq(route, update) {
            continue;
        }
        if !route_accepts_post(route) {
            continue;
        }
        // Take one intersection with this route, including shortened optional
        // paths. No choices from another route feed into either sample.
        let route_patterns = patterns(&route.uri);
        let Some((pattern, parts)) = route_patterns
            .iter()
            .find_map(|pattern| update_overlap(&update.uri, pattern).map(|parts| (pattern, parts)))
        else {
            continue;
        };
        for fill in BOOT_FILLS {
            let path = parts.iter().fold(String::new(), |mut path, part| {
                path.push('/');
                match part {
                    Overlap::Literal(text) => path.push_str(text),
                    Overlap::Sample(prefix) => {
                        path.push_str(prefix);
                        path.push_str(fill);
                    }
                }
                path
            });
            if !is_generated_update_path(&update.uri, &path) {
                continue;
            }
            let shadows = if route.domain.is_none() {
                if pattern == &update.uri {
                    true
                } else {
                    competing_path(&update.uri, pattern, &path)
                }
            } else if index >= matcher.entries.len() {
                // This could be an ordinary route in the ambiguous suffix.
                // It cannot prove the path safe.
                true
            } else {
                // Within a named domain, check whether this POST route actually
                // matches the concrete sample path (e.g. prefixed trailing
                // parameters cannot match an empty suffix).
                matcher.hosts.get(&route.domain).is_some_and(|host| {
                    host.match_method(&Method::POST, &path)
                        .is_some_and(|found| found.value.index == index)
                })
            };
            if shadows {
                return Err(laravel::abort_with(
                    500,
                    format!("Oxwire update route may be shadowed at {path} by {}", route.uri),
                ));
            }
        }
    }
    Ok(())
}

// Laravel matches the encoded path before decoding captured parameters. A
// competing literal can supply a sample that Oxwire would never advertise,
// such as a raw plus or a percent-encoded slash. Require an exact round trip
// through the same endpoint resolver used when rendering the update URL.
fn is_generated_update_path(update: &str, path: &str) -> bool {
    use crate::config::{resolve_endpoint, route_parameter};

    let mut segments = update.split('/').zip(path.split('/'));
    resolve_endpoint(update, |name| {
        let (_, encoded) = segments.find(|(segment, _)| route_parameter(segment) == Some(name))?;
        percent_encoding::percent_decode_str(encoded)
            .decode_utf8()
            .ok()
            .map(std::borrow::Cow::into_owned)
    })
    .is_some_and(|resolved| resolved == path)
}

fn route_accepts_post(route: &RouteInfo) -> bool {
    route_accepts_method(route, &Method::POST)
}

fn route_accepts_method(route: &RouteInfo, method: &Method) -> bool {
    route.methods.iter().any(|candidate| {
        candidate == "ANY" || candidate == method.as_str() || (*method == Method::HEAD && candidate == "GET")
    })
}

fn is_framework_workflow_sentinel(route: &RouteInfo) -> bool {
    route.domain.is_none()
        && route.uri == "/_workflow/resume"
        && route.handler == "laravel::workflow::url::accept"
}

// Laravel for Rust 0.3 registers a private fallback (`table::not_found`) at
// `<api_prefix>/{fallback}` whenever an application loads API routes. Because
// Laravel dispatches ordinary routes before consulting fallbacks, this
// guaranteed framework fallback cannot shadow an ordinary route.
fn is_framework_api_fallback_route(route: &RouteInfo) -> bool {
    route.domain.is_none()
        && route.uri.ends_with("/{fallback}")
        && route.methods.as_slice() == ["GET", "HEAD"]
        && route.handler == "laravel::routing::table::not_found"
}

fn strictly_more_specific(winner: &str, other: &str, path: &str) -> bool {
    let mut pair = matchit::Router::new();
    pair.insert(winner, false).is_ok()
        && pair.insert(other, true).is_ok()
        && pair.at(path).is_ok_and(|matched| *matched.value)
}

fn competing_path(update: &str, other: &str, path: &str) -> bool {
    let mut pair = matchit::Router::new();
    if pair.insert(update, false).is_err() || pair.insert(other, true).is_err() {
        // With indistinguishable patterns, deny only where the competitor
        // can actually match the concrete path.
        route_pattern_matches(other, path)
    } else {
        pair.at(path).is_ok_and(|matched| *matched.value)
    }
}

fn route_pattern_matches(pattern: &str, path: &str) -> bool {
    let mut candidate = matchit::Router::new();
    candidate.insert(pattern, ()).is_err() || candidate.at(path).is_ok()
}

enum Overlap<'a> {
    Literal(&'a str),
    Sample(&'a str),
}

// The update uses ASCII literals and whole required parameters. The other
// pattern has Laravel's percent-encoded literals, parameter prefixes and
// optional variants.
fn update_overlap<'a>(update: &'a str, other: &'a str) -> Option<Vec<Overlap<'a>>> {
    use crate::config::route_parameter;
    let mut candidates = other.strip_prefix('/')?.split('/');
    let mut remaining = update.strip_prefix('/')?.split('/').peekable();
    let mut catch_all = false;
    let mut overlap = Vec::new();
    while let Some(segment) = remaining.next() {
        let other = if catch_all { "{*rest}" } else { candidates.next()? };
        let (prefix, dynamic) = other.split_once('{').unwrap_or((other, ""));
        catch_all = dynamic.starts_with('*');
        // A prefixed catch-all can start at the separator and consume it
        // and the remaining path. At the end, its capture must be nonempty.
        let has_more = remaining.peek().is_some();
        let parameterized = route_parameter(segment).is_some();
        match (parameterized, dynamic.is_empty()) {
            (true, false) => overlap.push(Overlap::Sample(prefix)),
            (true, true) if !prefix.is_empty() => overlap.push(Overlap::Literal(prefix)),
            (false, true) if segment == prefix => overlap.push(Overlap::Literal(segment)),
            (false, false) if segment.starts_with(prefix) && (has_more || segment != prefix) => {
                overlap.push(Overlap::Literal(segment));
            }
            _ => return None,
        }
    }
    candidates.next().is_none().then_some(overlap)
}

fn patterns(template: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut path = String::new();
    for segment in template.trim_start_matches('/').split('/') {
        let mut chars = segment.char_indices().peekable();
        let mut tail = None;
        let mut text = String::new();
        while let Some((index, c)) = chars.next() {
            if matches!(c, '{' | '}') && chars.peek().is_some_and(|&(_, next)| next == c) {
                chars.next();
            } else if c == '{' {
                tail = segment[index + 1..].strip_suffix('}');
                break;
            }
            text.push(c);
        }
        let parameter = tail.map(|tail| tail.strip_suffix('?').map_or((tail, false), |name| (name, true)));
        if parameter.is_some_and(|(_, optional)| optional) {
            result.push(if path.is_empty() {
                "/".to_owned()
            } else {
                path.clone()
            });
        }
        path.push('/');
        for byte in text.bytes() {
            if !(b'!'..b'\x7f').contains(&byte) || b"\"#<>?^`{}".contains(&byte) {
                let _ = write!(path, "%{byte:02X}");
            } else {
                path.push(char::from(byte));
            }
        }
        if let Some((parameter, _)) = parameter {
            let name = parameter.split_once(':').map_or(parameter, |(name, _)| name);
            let _ = write!(path, "{{{name}}}");
        }
    }
    result.push(path);
    result
}

/// An explicit binding setting the framework's route list cannot describe.
///
/// ```
/// use laravel::http::Method;
/// use oxwire::{BindingScope, OxwireServiceProvider};
/// let provider = OxwireServiceProvider::default().binding_scope(
///     Method::GET, "/teams/{team}/posts/{post}", None, BindingScope::Scoped,
/// );
/// ```
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BindingScope {
    /// Like `Route::scope_bindings`: scope every child to its parent.
    Scoped,
    /// Like `Route::without_scoped_bindings`: bind each parameter independently.
    Unscoped,
}

pub(crate) type Scopes = HashMap<(RouteIdentity, Method), BindingScope>;

pub(crate) enum ReplayOutcome {
    Skipped,
    Allowed(Authorized),
    Denied(Response),
}

/// App-owned request context eligible for original-route replay.
///
/// Implement this trait for a type defined by your app. Rust's orphan rules
/// prevent apps from opting framework types into replay. Oxwire does not
/// implement this trait for any framework metadata.
///
/// ```
/// use oxwire::{OxwireServiceProvider, ReplayExtension};
///
/// #[derive(Clone)]
/// struct AccountContext(String);
/// impl ReplayExtension for AccountContext {}
///
/// let provider = OxwireServiceProvider::default().replay_extension::<AccountContext>();
/// ```
pub trait ReplayExtension: Clone + Send + Sync + 'static {}

type CopyExtension = fn(&Extensions, &mut Extensions);

#[derive(Clone, Default)]
pub(crate) struct ReplayExtensions(HashMap<TypeId, CopyExtension>);

impl ReplayExtensions {
    pub(crate) fn insert<T: ReplayExtension>(&mut self) {
        self.0.insert(TypeId::of::<T>(), |source, destination| {
            if let Some(value) = source.get::<T>() {
                destination.insert(value.clone());
            }
        });
    }

    fn copy(&self, source: &Extensions, destination: &mut Extensions) -> Result<()> {
        for copy in self.0.values() {
            crate::runtime::user_callback(|| copy(source, destination))?;
        }
        Ok(())
    }
}

pub(crate) struct Replay {
    matcher: Matcher,
    update: usize,
    shadow: axum::Router,
    real: axum::Router,
    extensions: ReplayExtensions,
}

impl Replay {
    pub(crate) fn new(
        app: Application,
        policies: &HashMap<&'static str, MiddlewareGroup>,
        scopes: &Scopes,
        extensions: ReplayExtensions,
    ) -> Result<Self> {
        let table = app.routes();
        let update_route = table
            .handled_by(crate::endpoint::update)
            .next()
            .ok_or_else(|| laravel::abort_with(500, "Oxwire update route was not registered"))?;
        let update = table
            .iter()
            .position(|route| std::ptr::eq(route, update_route))
            .ok_or_else(|| laravel::abort(500))?;
        let mut matcher = Matcher::new(table)?;
        check_update_shadows(table, update_route, &matcher)?;
        let scopes = resolve_scopes(&matcher.entries, scopes)?;
        let mut skipped = HashMap::<_, BTreeSet<_>>::new();
        for entry in &mut matcher.entries {
            for name in &entry.info.middleware {
                if policies.contains_key(name.as_str()) {
                    entry.has_policy = true;
                } else if app.config().app.debug
                    && entry
                        .info
                        .middleware
                        .iter()
                        .any(|name| name == type_name::<PageRender>())
                {
                    skipped.entry(&entry.identity).or_default().insert(name);
                }
            }
        }
        for (route, skipped) in skipped {
            tracing::warn!(uri = %route.uri, domain = ?route.domain, ?skipped,
                "Oxwire will not replay unlisted route middleware");
        }
        let entries = matcher.entries.clone();
        let policies = policies.clone();
        let base_path = app.config().app.base_path.clone();
        let shadow = Application::configure()
            .replace_env(Env::default())
            .with_config(move |config, _| {
                config.app.base_path = base_path;
            })
            .with_middleware(|global, _| {
                global.prepend(ReplayScope);
                global.remove::<middleware::SecurityHeaders>();
                global.remove::<middleware::TrustHosts>();
                global.remove::<middleware::HandleCors>();
                global.remove::<middleware::SpoofMethods>();
                global.remove::<middleware::TrimStrings>();
                global.remove::<middleware::ConvertEmptyStringsToNull>();
            })
            .with_routing(move |routing, _| {
                routing.routes(move |router| {
                    for (id, entry) in entries.iter().enumerate() {
                        // Only the page layer can issue a mounted snapshot. The
                        // matcher still considers *all* routes, including ones
                        // that would now shadow a page route.
                        if !entry
                            .info
                            .middleware
                            .iter()
                            .any(|name| name == type_name::<PageRender>())
                        {
                            continue;
                        }
                        if let Some(domain) = &entry.info.domain {
                            router.domain(domain).group(|router| {
                                register(router, id, entry, &policies, scopes.get(&id).copied())
                            });
                        } else {
                            register(router, id, entry, &policies, scopes.get(&id).copied());
                        }
                    }
                });
            })
            .try_create()
            .map_err(|error| laravel::Error::new(500, error))?
            .into_router();
        let real = app.into_router();
        Ok(Self {
            matcher,
            update,
            shadow,
            real,
            extensions,
        })
    }

    pub(crate) fn matches_update(&self, host: &str, path: &str) -> bool {
        self.matcher.matches_update(self.update, host, path)
            && !self
                .matcher
                .ambiguous_shadows_entry(self.update, host, path, &Method::POST)
    }

    pub(crate) fn router(self, output_limit: usize) -> axum::Router {
        let replay = Arc::new(self);
        let real = replay.real.clone();
        real.layer(axum::middleware::from_fn(
            move |mut request: axum::extract::Request, next: axum::middleware::Next| {
                let replay = replay.clone();
                async move {
                    let path = request.uri().path();
                    // Before the Laravel kernel, proxy and route metadata are
                    // unavailable. This generic-host check only chooses where
                    // to start the producer. Web ingress checks the actual
                    // handler before consuming any bytes or exposing a writer.
                    let candidate = request.method() == Method::POST
                        && replay.matcher.matches_update(replay.update, "", path);
                    request.extensions_mut().insert(replay);
                    if !candidate {
                        return next.run(request).await;
                    }
                    // Start the whole kernel in the producer, including app
                    // middleware explicitly prepended ahead of our provider.
                    // Session finalization still runs before the last frame.
                    crate::stream::run(output_limit, move |writer| async move {
                        request.extensions_mut().insert(writer);
                        Ok(Response::from_http(next.run(request).await))
                    })
                    .await
                    .map_or_else(
                        |error| axum::response::IntoResponse::into_response(error.status()),
                        Response::into_http,
                    )
                }
            },
        ))
    }

    pub(crate) async fn authorize(
        &self,
        source: &axum::http::request::Parts,
        client: IpAddr,
        update_path: &str,
        memo: &Memo,
        capture_route: bool,
        capture_security: bool,
    ) -> Result<ReplayOutcome> {
        let identity: RouteIdentity =
            serde_json::from_value(memo.route.clone().ok_or_else(|| laravel::abort(404))?)
                .map_err(|_| laravel::abort(404))?;
        let original: Uri = format!("{}/{}", memo.origin, memo.path)
            .parse()
            .map_err(|_| laravel::abort(404))?;
        let method: Method = memo.method.parse().map_err(|_| laravel::abort(404))?;
        let host = original.host().ok_or_else(|| laravel::abort(404))?;
        let path = original.path();
        let (id, params) = self
            .matcher
            .resolve(host, path, &method)
            .filter(|(index, _)| {
                self.matcher.entries[*index].identity == identity
                    && !self.matcher.ambiguous_shadows_entry(*index, host, path, &method)
            })
            .ok_or_else(|| laravel::abort(404))?;
        if !capture_route && !capture_security && !self.matcher.entries[id].has_policy {
            return Ok(ReplayOutcome::Skipped);
        }
        let matched = Arc::new(AtomicBool::new(false));
        // Enter the real app's kernel on the update URI, never the page URI.
        // Ingress takes this private extension into the handler-free router,
        // under a fresh context with the real app's container and origin.
        let mut request = axum::http::Request::builder()
            .uri(format!("{}{update_path}", memo.origin))
            .method(Method::POST)
            .body(Body::empty())
            .map_err(|_| laravel::abort(404))?;
        *request.headers_mut() = source.headers.clone();
        // Keep credentials used by request guards, but do not claim the empty
        // replay carries the update's transport/body or forwarding metadata.
        request.headers_mut().retain(|name, _| {
            !matches!(
                name,
                &header::HOST
                    | &header::CONTENT_TYPE
                    | &header::CONTENT_LENGTH
                    | &header::CONTENT_ENCODING
                    | &header::TRANSFER_ENCODING
            ) && name.as_str() != "forwarded"
                && !name.as_str().starts_with("x-forwarded-")
        });
        if let Some(authority) = original.authority() {
            let host = authority.as_str().parse().map_err(|_| laravel::abort(404))?;
            request.headers_mut().insert(header::HOST, host);
        }
        self.extensions
            .copy(&source.extensions, request.extensions_mut())?;
        if let Some(session) = source.extensions.get::<Session>() {
            request.extensions_mut().insert(session.clone());
        }
        if let Some(cookies) = source.extensions.get::<EncryptCookies>() {
            request.extensions_mut().insert(cookies.clone());
        }
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(SocketAddr::new(client, 0)));
        request.extensions_mut().insert(Reenter {
            shadow: self.shadow.clone(),
            original,
            method,
            expected: Expected {
                id,
                params,
                matched: matched.clone(),
                capture_security,
            },
        });
        let response = crate::runtime::user_callback_async(async {
            self.real
                .clone()
                .oneshot(request)
                .await
                .unwrap_or_else(|never| match never {})
        })
        .await?;
        if !matched.load(Ordering::Relaxed) {
            return Err(laravel::abort(404));
        }
        if response.status().is_success()
            && let Some(authorized) = response.extensions().get::<Authorized>()
        {
            return Ok(ReplayOutcome::Allowed(authorized.clone()));
        }
        Ok(ReplayOutcome::Denied(Response::from_http(response)))
    }
}

fn register(
    router: &mut Router,
    id: usize,
    entry: &Entry,
    policy: &HashMap<&'static str, MiddlewareGroup>,
    scope: Option<BindingScope>,
) {
    // The listing appends implicit HEAD after GET. Register explicit HEAD
    // separately so it wins over that implicit fallback, as in the real app.
    let mut methods = entry.methods.clone();
    if implicit_head(entry) {
        methods.retain(|method| *method != Method::HEAD);
    }
    let route = router.on(&methods, &entry.info.uri, authorized);
    if let Some(scope) = scope {
        match scope {
            BindingScope::Scoped => route.scope_bindings(),
            BindingScope::Unscoped => route.without_scoped_bindings(),
        };
    }
    route.middleware(CheckMatch(id));
    for name in &entry.info.middleware {
        if let Some(middleware) = policy.get(name.as_str()) {
            route.middleware(middleware.clone());
        }
    }
}

fn resolve_scopes(entries: &[Entry], scopes: &Scopes) -> Result<HashMap<usize, BindingScope>> {
    let mut resolved = HashMap::new();
    for ((identity, method), scope) in scopes {
        let matching = || {
            entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| &entry.identity == identity && entry.methods.contains(method))
        };
        let found = matching()
            .find(|(_, entry)| *method != Method::HEAD || !implicit_head(entry))
            .or_else(|| matching().next());
        let Some((id, _)) = found else {
            return Err(laravel::abort_with(
                500,
                format!(
                    "no listed route for Oxwire binding scope: {method} /{}",
                    identity.uri
                ),
            ));
        };
        if resolved
            .insert(id, *scope)
            .is_some_and(|earlier| earlier != *scope)
        {
            return Err(laravel::abort_with(
                500,
                format!("conflicting Oxwire binding scopes for /{}", identity.uri),
            ));
        }
    }
    Ok(resolved)
}

fn implicit_head(entry: &Entry) -> bool {
    // An explicitly combined GET+HEAD entry has the same behavior on both
    // methods. Ambiguity only matters when a separate HEAD record exists.
    entry.methods.contains(&Method::GET) && !entry.info.methods.iter().any(|m| m == "ANY")
}

#[derive(Clone)]
pub(crate) struct Reenter {
    shadow: axum::Router,
    original: Uri,
    method: Method,
    expected: Expected,
}

impl Reenter {
    pub(crate) async fn dispatch(self, request: Request) -> Result<Response> {
        let context = Context::current().ok_or_else(|| laravel::abort(500))?;
        let mut request = request.into_http();
        *request.uri_mut() = self.original;
        *request.method_mut() = self.method;
        request.extensions_mut().remove::<axum::extract::OriginalUri>();
        request.extensions_mut().insert(UseContext(context));
        request.extensions_mut().insert(self.expected);
        let response = crate::runtime::user_callback_async(async {
            self.shadow
                .oneshot(request)
                .await
                .unwrap_or_else(|never| match never {})
        })
        .await?;
        Ok(Response::from_http(response))
    }
}

#[derive(Clone)]
struct UseContext(Context);

struct ReplayScope;

impl Middleware for ReplayScope {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        let context = request
            .extension::<UseContext>()
            .ok_or_else(|| laravel::abort(404))?
            .0
            .clone();
        Ok(context.scope(next.run(request)).await)
    }
}

#[derive(Clone)]
struct Expected {
    id: usize,
    params: Params,
    matched: Arc<AtomicBool>,
    capture_security: bool,
}

struct CheckMatch(usize);

impl Middleware for CheckMatch {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        let expected = request
            .extension::<Expected>()
            .ok_or_else(|| laravel::abort(404))?;
        if expected.id != self.0
            || request
                .current_route()
                .is_none_or(|route| route.params() != expected.params)
        {
            return Err(laravel::abort(404));
        }
        crate::runtime::check_request_poison()?;
        expected.matched.store(true, Ordering::Relaxed);
        Ok(next.run(request).await)
    }
}

#[derive(Clone)]
pub(crate) struct Authorized {
    pub route: CurrentRoute,
    pub security: Option<Arc<SecurityRequest>>,
}

pub(crate) struct SecurityRequest {
    pub request: Arc<Request>,
    pub context: Context,
}

async fn authorized(request: Request) -> Result<Response> {
    let route = request
        .current_route()
        .ok_or_else(|| laravel::abort(404))?
        .clone();
    let security = if request
        .extension::<Expected>()
        .is_some_and(|expected| expected.capture_security)
    {
        let context = Context::current().ok_or_else(|| laravel::abort(500))?;
        let (parts, _) = request.into_http().into_parts();
        Some(Arc::new(SecurityRequest {
            request: crate::guard::from_parts(parts),
            context,
        }))
    } else {
        None
    };
    let mut response = Response::default()
        .with_status(StatusCode::NO_CONTENT)
        .into_http();
    response.extensions_mut().insert(Authorized { route, security });
    Ok(Response::from_http(response))
}

#[cfg(test)]
mod replay_extension_gate_tests {
    use super::*;
    use crate::runtime::{REQUEST_POISON, RequestPoison, poison_request};

    struct Exhaust<const ID: u8>;

    impl<const ID: u8> ReplayExtension for Exhaust<ID> {}

    impl<const ID: u8> Clone for Exhaust<ID> {
        fn clone(&self) -> Self {
            poison_request();
            Self
        }
    }

    #[test]
    fn each_replay_extension_clone_is_dispatched_individually() {
        let mut registry = ReplayExtensions::default();
        registry.insert::<Exhaust<1>>();
        registry.insert::<Exhaust<2>>();
        registry.insert::<Exhaust<3>>();
        let mut source = Extensions::new();
        source.insert(Exhaust::<1>);
        source.insert(Exhaust::<2>);
        source.insert(Exhaust::<3>);
        let mut destination = Extensions::new();
        let result = REQUEST_POISON.sync_scope(RequestPoison::default(), || {
            registry.copy(&source, &mut destination)
        });
        assert_eq!(result.unwrap_err().status(), 413);
        // HashMap iteration order is immaterial. The first clone exhausts
        // the request and its siblings must not clone at all.
        assert_eq!(destination.len(), 1);
    }
}

#[cfg(test)]
mod tests {
    use laravel::http::{HeaderValue, header::HeaderName};

    use super::*;

    async fn report(request: Request) -> Result<Response> {
        let route = request.current_route().ok_or_else(|| laravel::abort(500))?;
        let data = serde_json::to_string(&(RouteIdentity::of(&request), route.params()))
            .map_err(|error| laravel::Error::new(500, error))?;
        let value =
            HeaderValue::from_bytes(data.as_bytes()).map_err(|error| laravel::Error::new(500, error))?;
        Ok(Response::default().with_header(HeaderName::from_static("x-route"), value))
    }

    async fn fallback() -> Response {
        Response::default().with_header("x-fallback", "true")
    }

    #[test]
    fn preflight_rejects_an_ordinary_route_in_the_ambiguous_suffix() -> Result<()> {
        use laravel_http::routing::{assets::Assets, table};
        use tower::layer::util::Identity;

        // Compile the actual framework table without the workflow route
        // normally appended by Application. It would disambiguate the suffix.
        let mut routing = laravel::routing::Routing::default();
        routing.routes(|routes| {
            routes.post("/{tenant}/actions", report);
            routes.get("/{section}/{item}", report);
            routes.get("/reports/{fallback}", report);
            routes.fallback(fallback);
        });
        let (_, table) = table::compile(
            routing.collect(),
            None,
            &laravel::http::MiddlewareConfig::default(),
            &table::Serving {
                boundary: Identity::new(),
                leaf_boundary: Identity::new(),
                unmatched: |request| Box::pin(async move { Err(request) }),
            },
            std::path::Path::new("public"),
            &Arc::new(Assets::new(Vec::new(), false)),
        )
        .map_err(|errors| laravel::abort_with(500, errors.join("\n")))?;
        assert_eq!(
            table.iter().map(|route| route.uri.as_str()).collect::<Vec<_>>(),
            [
                "/{tenant}/actions",
                "/{section}/{item}",
                "/reports/{fallback}",
                "/{fallback}"
            ]
        );
        let update = table.iter().next().ok_or_else(|| laravel::abort(500))?;
        let matcher = Matcher::new(&table)?;
        assert_eq!(matcher.ambiguous.len(), 2);
        // Under per-method routing, a trailing GET does not shadow a POST update
        // route, but it still shadows a less-specific GET page route during replay.
        check_update_shadows(&table, update, &matcher)?;
        let (page_index, _) = matcher
            .resolve("app.test", "/reports/q1", &Method::GET)
            .ok_or_else(|| laravel::abort(500))?;
        assert!(matcher.ambiguous_shadows_entry(page_index, "app.test", "/reports/q1", &Method::GET));

        // A competing POST-accepting route still blocks startup preflight.
        let mut post_routing = laravel::routing::Routing::default();
        post_routing.routes(|routes| {
            routes.post("/{tenant}/actions", report);
            routes.any("/reports/{fallback}", report);
            routes.fallback(fallback);
        });
        let (_, post_table) = table::compile(
            post_routing.collect(),
            None,
            &laravel::http::MiddlewareConfig::default(),
            &table::Serving {
                boundary: Identity::new(),
                leaf_boundary: Identity::new(),
                unmatched: |request| Box::pin(async move { Err(request) }),
            },
            std::path::Path::new("public"),
            &Arc::new(Assets::new(Vec::new(), false)),
        )
        .map_err(|errors| laravel::abort_with(500, errors.join("\n")))?;
        let post_update = post_table.iter().next().ok_or_else(|| laravel::abort(500))?;
        let post_matcher = Matcher::new(&post_table)?;
        let Err(error) = check_update_shadows(&post_table, post_update, &post_matcher) else {
            panic!("an ordinary competing ANY route must block startup");
        };
        assert!(error.to_string().contains("/reports/actions"));
        Ok(())
    }

    #[test]
    fn ambiguous_named_domain_get_respects_within_domain_masking() -> Result<()> {
        use laravel_http::routing::{assets::Assets, table};
        use tower::layer::util::Identity;

        // Direct table::compile fixture (without Application's workflow route)
        // keeps the trailing named-domain GET in `matcher.ambiguous`.
        let mut routing = laravel::routing::Routing::default();
        routing.routes(|routes| {
            routes.get("/reports/q1", report);
            routes.get("/reports/q2", report);
            routes.domain("blue.example.test").group(|routes| {
                routes.post("/reports/q1", report);
                routes.get("/reports/pinned", report);
                routes.get("/reports/{fallback}", report);
            });
            routes.fallback(fallback);
        });
        let (_, table) = table::compile(
            routing.collect(),
            None,
            &laravel::http::MiddlewareConfig::default(),
            &table::Serving {
                boundary: Identity::new(),
                leaf_boundary: Identity::new(),
                unmatched: |request| Box::pin(async move { Err(request) }),
            },
            std::path::Path::new("public"),
            &Arc::new(Assets::new(Vec::new(), false)),
        )
        .map_err(|errors| laravel::abort_with(500, errors.join("\n")))?;

        let matcher = Matcher::new(&table)?;
        assert!(
            matcher
                .ambiguous
                .iter()
                .any(|route| route.domain.as_deref() == Some("blue.example.test")
                    && route.uri == "/reports/{fallback}"),
            "named-domain trailing GET must be in matcher.ambiguous"
        );

        // Under per-method routing, named-domain POST /reports/q1 does NOT mask
        // named-domain GET /reports/{fallback}; both /reports/q1 and /reports/q2
        // are shadowed on blue.example.test, while named-domain GET /reports/pinned
        // wins over the trailing GET within its own domain.
        let (q1_index, _) = matcher
            .resolve("blue.example.test", "/reports/q1", &Method::GET)
            .ok_or_else(|| laravel::abort(500))?;
        assert_eq!(matcher.entries[q1_index].info.uri, "/reports/q1");
        assert!(
            matcher.ambiguous_shadows_entry(q1_index, "blue.example.test", "/reports/q1", &Method::GET),
            "POST /reports/q1 does not mask named-domain trailing GET under per-method routing"
        );

        let (pinned_index, _) = matcher
            .resolve("blue.example.test", "/reports/pinned", &Method::GET)
            .ok_or_else(|| laravel::abort(500))?;
        assert_eq!(matcher.entries[pinned_index].info.uri, "/reports/pinned");
        assert!(
            !matcher.ambiguous_shadows_entry(
                pinned_index,
                "blue.example.test",
                "/reports/pinned",
                &Method::GET,
            ),
            "literal named-domain GET /reports/pinned beats trailing GET /reports/{{fallback}}"
        );

        let (q2_index, _) = matcher
            .resolve("blue.example.test", "/reports/q2", &Method::GET)
            .ok_or_else(|| laravel::abort(500))?;
        assert_eq!(matcher.entries[q2_index].info.uri, "/reports/q2");
        assert!(
            matcher.ambiguous_shadows_entry(q2_index, "blue.example.test", "/reports/q2", &Method::GET),
            "unmasked named-domain trailing GET must shadow generic /reports/q2"
        );
        Ok(())
    }

    fn preflight_app(
        update: &'static str,
        register: impl FnOnce(&mut Router) + 'static,
    ) -> Result<Application> {
        Application::configure()
            .replace_env(Env::default())
            .with_middleware(|global, _| {
                global.remove::<middleware::TrustHosts>();
            })
            .with_routing(move |routing, _| {
                routing.routes(move |routes| {
                    routes.post(update, report);
                    register(routes);
                });
            })
            .try_create()
            .map_err(|error| laravel::Error::new(500, error))
    }

    fn preflight(app: &Application) -> Result<()> {
        let table = app.routes();
        let update = table.iter().next().ok_or_else(|| laravel::abort(500))?;
        check_update_shadows(table, update, &Matcher::new(table)?)
    }

    async fn dispatched_post(app: Application, path: &str) -> Result<(Option<RouteIdentity>, Params)> {
        let request = axum::http::Request::builder()
            .uri(format!("http://blue.example.test{path}"))
            .method(Method::POST)
            .body(Body::empty())
            .map_err(|error| laravel::Error::new(500, error))?;
        let response = app
            .into_router()
            .oneshot(request)
            .await
            .unwrap_or_else(|never| match never {});
        let matched = response
            .headers()
            .get("x-route")
            .ok_or_else(|| laravel::abort_with(500, format!("no route report for {path}")))?;
        serde_json::from_slice(matched.as_bytes()).map_err(|error| laravel::Error::new(500, error))
    }

    #[tokio::test]
    async fn prefixed_parameter_can_be_empty_before_a_slash_but_not_at_the_end() -> Result<()> {
        let domain = "blue.example.test";
        let app = preflight_app("/pre-/actions", move |routes| {
            routes.domain(domain).group(|routes| {
                routes.post("/pre-{id}/actions", report);
            });
        })?;
        let Err(error) = preflight(&app) else {
            panic!("a named-domain POST captures the empty intermediate value");
        };
        assert!(error.to_string().contains("/pre-/actions"));
        assert_eq!(
            dispatched_post(app, "/pre-/actions").await?,
            (
                Some(RouteIdentity::new("/pre-{id}/actions", Some(domain))),
                vec![("id".into(), String::new())],
            )
        );

        let app = preflight_app("/actions/pre-", move |routes| {
            routes.domain(domain).group(|routes| {
                routes.post("/actions/pre-{id}", report);
            });
        })?;
        preflight(&app)?;
        assert_eq!(
            dispatched_post(app, "/actions/pre-").await?,
            (Some(RouteIdentity::new("/actions/pre-", None)), vec![])
        );
        Ok(())
    }

    #[tokio::test]
    async fn named_post_requires_the_winning_path_in_its_own_domain() -> Result<()> {
        let domain = "blue.example.test";
        // Under per-method routing, a named-domain GET never masks a named-domain POST.
        let get_only = preflight_app("/actions", move |routes| {
            routes.domain(domain).group(|routes| {
                routes.get("/actions", report);
            });
        })?;
        preflight(&get_only)?;
        assert_eq!(
            dispatched_post(get_only, "/actions").await?,
            (Some(RouteIdentity::new("/actions", None)), vec![])
        );

        let fixed = preflight_app("/actions", move |routes| {
            routes.domain(domain).group(|routes| {
                routes.post("/{*rest}", report);
                routes.get("/actions", report);
            });
        })?;
        let Err(error) = preflight(&fixed) else {
            panic!("named-domain POST /{{*rest}} wins POST /actions even alongside GET /actions");
        };
        assert!(error.to_string().contains("shadowed"));
        assert_eq!(
            dispatched_post(fixed, "/actions").await?,
            (
                Some(RouteIdentity::new("/{*rest}", Some(domain))),
                vec![("rest".into(), "actions".into())],
            )
        );

        let covered = preflight_app("/updates/{tenant}/actions", move |routes| {
            routes.domain(domain).group(|routes| {
                routes.post("/{*rest}", report);
                routes.get("/updates/{tenant}/actions", report);
            });
        })?;
        assert!(preflight(&covered).is_err());
        assert_eq!(
            dispatched_post(covered, "/updates/other/actions").await?.0,
            Some(RouteIdentity::new("/{*rest}", Some(domain)))
        );

        let partially_covered = preflight_app("/{tenant}/actions", move |routes| {
            routes.domain(domain).group(|routes| {
                routes.post("/{*rest}", report);
                routes.get("/oxwire/actions", report);
            });
        })?;
        let Err(error) = preflight(&partially_covered) else {
            panic!("a GET on one path cannot mask the entire update pattern");
        };
        assert!(error.to_string().contains("shadowed"));
        assert_eq!(
            dispatched_post(partially_covered, "/other/actions").await?.0,
            Some(RouteIdentity::new("/{*rest}", Some(domain)))
        );

        let different_domain = preflight_app("/actions", move |routes| {
            routes.domain(domain).group(|routes| {
                routes.get("/actions", report);
            });
            routes.domain("{team}.example.test").group(|routes| {
                routes.post("/{*rest}", report);
            });
        })?;
        assert!(preflight(&different_domain).is_err());
        assert_eq!(
            dispatched_post(different_domain, "/actions").await?.0,
            Some(RouteIdentity::new("/{*rest}", Some("{team}.example.test")))
        );
        Ok(())
    }

    #[test]
    fn unrelated_literal_routes_do_not_multiply_boot_samples() -> Result<()> {
        let app = preflight_app("/updates/{a}/{b}/{c}/{d}/{e}/{f}/actions", |routes| {
            routes.domain("blue.example.test").group(|routes| {
                routes.post("/other/{*rest}", report);
                for i in 0..12 {
                    routes.post(&format!("/unrelated/{i}/{i}/{i}/{i}/{i}/{i}/actions"), report);
                }
            });
        })?;
        preflight(&app)
    }

    #[tokio::test]
    async fn public_matcher_agrees_with_the_framework_router() -> Result<()> {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_middleware(|global, _| {
                global.remove::<middleware::TrustHosts>();
            })
            .with_routing(|routing, _| {
                routing.routes(|routes| {
                    routes.get("/items/{id}", report);
                    routes.post("/items/new", report);
                    routes.on(&[Method::HEAD], "/items/{id:key}", report);
                    routes.get("/archive/{year?}/{month?}", report);
                    routes.get("/doc/pre-{id}", report);
                    routes.get("/downloads/{id}/meta", report);
                    routes.on(&[Method::HEAD], "/downloads/{*rest}", report);
                    routes.get("/files/{*rest}", report);
                    routes.get("/café/{{map}}/{record:slug?}", report);
                    routes.any("/any", report);
                    routes.any("/ordinary/{fallback}", report);
                    routes.get("/host/fixed", report);
                    routes.domain("{team}.example.test").group(|routes| {
                        routes.get("/host/{id:key}", report);
                    });
                    routes.domain("blue.example.test").group(|routes| {
                        routes.get("/host/fixed", report);
                        routes.post("/host/fixed", report);
                    });
                    routes.fallback(fallback);
                });
            })
            .try_create()
            .map_err(|error| laravel::Error::new(500, error))?;
        let matcher = Matcher::new(app.routes())?;
        let real = app.into_router();
        let host = "app.test";
        for (domain, method, path) in [
            (host, Method::GET, "/items/%E2%98%83"),
            (host, Method::HEAD, "/items/9"),
            (host, Method::HEAD, "/archive"),
            (host, Method::GET, "/archive/2026"),
            (host, Method::GET, "/archive/2026/12"),
            (host, Method::GET, "/items/new"),
            (host, Method::POST, "/items/new"),
            (host, Method::GET, "/doc/pre-9"),
            (host, Method::HEAD, "/downloads/7/meta"),
            (host, Method::HEAD, "/downloads/a/b"),
            (host, Method::GET, "/files/a/b%2Fc"),
            (host, Method::GET, "/files/%FF"),
            (host, Method::GET, "/caf%C3%A9/%7Bmap%7D"),
            (host, Method::GET, "/caf%C3%A9/%7Bmap%7D/prent"),
            (host, Method::DELETE, "/any"),
            (host, Method::OPTIONS, "/any"),
            (host, Method::GET, "/ordinary/7"),
            (host, Method::TRACE, "/any"),
            ("BLUE.example.test", Method::GET, "/host/fixed"),
            ("blue.example.test", Method::POST, "/host/fixed"),
            ("red.example.test", Method::GET, "/host/fixed"),
            ("example.test", Method::GET, "/host/fixed"),
            (host, Method::GET, "/missing"),
        ] {
            let ours = matcher
                .resolve(domain, path, &method)
                .map(|(index, params)| (Some(matcher.entries[index].identity.clone()), params));
            let request = axum::http::Request::builder()
                .uri(format!("http://{domain}:8888{path}"))
                .method(method.clone())
                .body(Body::empty())
                .map_err(|error| laravel::Error::new(500, error))?;
            let response = real
                .clone()
                .oneshot(request)
                .await
                .unwrap_or_else(|never| match never {});
            let expected: Option<(Option<RouteIdentity>, Params)> = response
                .headers()
                .get("x-route")
                .map(|value| serde_json::from_slice(value.as_bytes()))
                .transpose()
                .map_err(|error| laravel::Error::new(500, error))?;
            assert_eq!(ours, expected, "{method} {domain}{path}");
            if path == "/missing" {
                assert!(response.headers().contains_key("x-fallback"));
            }
        }
        Ok(())
    }
}
