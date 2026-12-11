use std::{
    any::TypeId,
    collections::HashMap,
    future::Future,
    sync::{Arc, OnceLock},
};

use axum::{body::Body, http::request::Parts};
use futures_util::future::BoxFuture;
use laravel::{
    auth::{Ability, Authenticatable},
    http::Request,
};
use oxwire_core::__private::Shape;
use serde_json::Value;

use crate::{
    Result,
    component::{Props, Registration},
    provider::Runtime,
};

/// Future returned by a provider-level guard registered with `default_guard`.
///
/// ```
/// use oxwire::{GuardCx, GuardFuture};
/// fn guard(cx: &mut GuardCx) -> GuardFuture<'_> {
///     Box::pin(async move { if cx.page_url().is_empty() { Err(laravel::abort(403)) } else { Ok(()) } })
/// }
/// ```
pub type GuardFuture<'a> = BoxFuture<'a, Result<()>>;

pub(crate) type Guard = for<'a> fn(&'a mut GuardCx) -> GuardFuture<'a>;

/// Authorization context available before Oxwire loads models or runs component hooks.
///
/// ```
/// async fn guard(cx: &mut oxwire::GuardCx) -> oxwire::Result<()> {
///     if !cx.page_url().starts_with("https://") {
///         return Err(laravel::abort(403));
///     }
///     Ok(())
/// }
/// ```
pub struct GuardCx {
    request: Arc<Request>,
    page_url: String,
    keys: Props,
}

impl GuardCx {
    /// The original page's origin and path, without query parameters.
    ///
    /// ```
    /// fn page(cx: &oxwire::GuardCx) -> &str { cx.page_url() }
    /// ```
    pub fn page_url(&self) -> &str {
        &self.page_url
    }

    /// The bodyless request after the applicable request middleware.
    ///
    /// ```
    /// fn expects_json(cx: &oxwire::GuardCx) -> bool { cx.request().expects_json() }
    /// ```
    pub fn request(&self) -> &Request {
        &self.request
    }

    /// Resolve the current user, or return Laravel's normal guest rejection.
    ///
    /// ```
    /// async fn check<U: laravel::auth::Authenticatable>(cx: &mut oxwire::GuardCx) -> oxwire::Result<()> {
    ///     let _user = cx.require_auth::<U>().await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn require_auth<U: Authenticatable>(&mut self) -> Result<U> {
        self.request
            .user()
            .await?
            .ok_or_else(laravel_http::auth::unauthenticated)
    }

    /// Check a Laravel policy against the current user. Laravel controls the denial response.
    ///
    /// ```
    /// async fn check<U: laravel::auth::Authenticatable, M>(
    ///     cx: &mut oxwire::GuardCx,
    ///     policy: impl laravel::auth::Ability<U, serde_json::Value, M>,
    /// ) -> oxwire::Result<()> {
    ///     cx.authorize(policy, cx.key_of("project")?).await
    /// }
    /// ```
    pub async fn authorize<U: Authenticatable, Args: Send, M>(
        &self,
        ability: impl Ability<U, Args, M>,
        args: Args,
    ) -> Result<()> {
        self.request.authorize(ability, args).await
    }

    /// Read a top-level model key (or a collection's keys) as JSON, without loading rows.
    ///
    /// Uses signed state on update and explicit server-supplied props on mount.
    /// A missing key, null model, or non-model field returns 403.
    ///
    /// ```
    /// fn key(cx: &oxwire::GuardCx) -> oxwire::Result<serde_json::Value> { cx.key_of("project") }
    /// ```
    pub fn key_of(&self, field: &str) -> Result<Value> {
        self.keys.get(field).cloned().ok_or_else(crate::component::denied)
    }
}

pub(crate) struct GuardInput<'a> {
    pub source: GuardSource<'a>,
    pub memo: &'a crate::Memo,
    pub data: &'a Props,
    pub signed: bool,
}

// The private built-in behavior has its own type even when a user component
// chooses the same name. Aliases and bound views reuse the registered type.
pub(crate) struct GuardModels(HashMap<TypeId, Vec<GuardField>>);

struct GuardField {
    name: &'static str,
    kind: &'static str,
    member: &'static str,
    legacy: bool,
}

impl GuardModels {
    pub(crate) fn build(
        entries: impl Iterator<Item = &'static Registration>,
        has_default_guard: bool,
    ) -> Self {
        // Mount props have no signed synth tuple yet. Resolve the declared model
        // layouts once at app boot, never by calling Wire::shape during a request.
        Self(
            entries
                .filter(|entry| has_default_guard || entry.guard.is_some())
                .filter_map(|entry| {
                    let Shape::Struct { fields, .. } = Shape::invoke(entry.shape) else {
                        return None;
                    };
                    let models: Vec<_> = fields
                        .iter()
                        .filter_map(|field| GuardField::from_shape(field.name, Shape::invoke(field.shape)))
                        .collect();
                    (!models.is_empty()).then_some((entry.component_type, models))
                })
                .collect(),
        )
    }

    fn fields(&self, entry: &Registration) -> &[GuardField] {
        self.0.get(&entry.component_type).map_or(&[], Vec::as_slice)
    }
}

impl GuardField {
    fn from_shape(name: &'static str, mut shape: Shape) -> Option<Self> {
        while let Shape::Option(inner) = shape {
            shape = Shape::invoke(inner);
        }
        let (legacy, collection) = match shape {
            Shape::Model => (false, false),
            Shape::Models => (false, true),
            Shape::LegacyModel => (true, false),
            Shape::TypedModel(codec) => (codec.legacy, codec.collection.is_some()),
            _ => return None,
        };
        let (kind, member) = match (legacy, collection) {
            (false, false) => ("mdl", "key"),
            (false, true) => ("elcln", "keys"),
            (true, false) => ("elmdl", "key"),
            (true, true) => ("elcl", "keys"),
        };
        Some(Self {
            name,
            kind,
            member,
            legacy,
        })
    }
}

impl Runtime {
    pub(crate) async fn guard(&self, entry: &Registration, input: GuardInput<'_>) -> Result<()> {
        if entry.guard.is_none() && self.default_guard.is_none() {
            return Ok(());
        }
        let mut keys = Props::new();
        let models = self.guard_models.get().ok_or_else(|| laravel::abort(500))?;
        for &GuardField {
            name: field,
            kind,
            member,
            legacy,
        } in models.fields(entry)
        {
            let Some(value) = input.data.get(field) else {
                continue;
            };
            let key = if input.signed {
                value
                    .as_array()
                    .filter(|pair| pair.len() == 2)
                    .and_then(|pair| pair[1].as_object())
                    .filter(|meta| meta.get("s").and_then(Value::as_str) == Some(kind))
                    .and_then(|meta| meta.get(member))
            } else if legacy {
                value.get(member)
            } else {
                Some(value)
            };
            if let Some(key) =
                key.filter(|value| !value.is_null() && value.get("unsaved") != Some(&Value::Bool(true)))
            {
                keys.insert(field.into(), key.clone());
            }
        }
        let mut cx = GuardCx {
            request: input.source.request()?,
            page_url: format!("{}/{}", input.memo.origin, input.memo.path),
            keys,
        };
        if let Some(guard) = &self.default_guard {
            crate::runtime::user_callback_async(async { guard(&mut cx).await }).await??;
        }
        if let Some(guard) = entry.guard {
            crate::runtime::user_callback_async(async { guard(&mut cx).await }).await??;
        }
        Ok(())
    }
}

pub(crate) type DefaultGuard =
    std::sync::Arc<dyn for<'a> Fn(&'a mut GuardCx) -> GuardFuture<'a> + Send + Sync>;

/// Keep the original parts for lifecycle extractors and replay. Materialize
/// a read-only Laravel request at most once for bodyless lookups.
pub(crate) struct RequestHead {
    pub parts: Parts,
    bodyless: OnceLock<Option<Arc<Request>>>,
}

impl RequestHead {
    pub(crate) fn new(parts: Parts) -> Self {
        Self {
            parts,
            bodyless: OnceLock::new(),
        }
    }

    pub(crate) fn bodyless(&self) -> Result<Arc<Request>> {
        crate::runtime::check_request_poison()?;
        // A failed clone poisons this request and must not publish the snapshot.
        let request = self
            .bodyless
            .get_or_init(|| crate::runtime::user_callback(|| from_parts(self.parts.clone())).ok());
        crate::runtime::check_request_poison()?;
        request.clone().ok_or_else(|| laravel::abort(413))
    }
}

pub(crate) fn from_parts(parts: Parts) -> Arc<Request> {
    Arc::new(Request::from_http(axum::http::Request::from_parts(
        parts,
        Body::empty(),
    )))
}

#[derive(Clone, Copy)]
pub(crate) enum GuardSource<'a> {
    Head(&'a RequestHead),
    Captured(&'a Arc<Request>),
}

impl GuardSource<'_> {
    pub(crate) fn request(self) -> Result<Arc<Request>> {
        match self {
            Self::Head(head) => head.bodyless(),
            Self::Captured(request) => {
                crate::runtime::check_request_poison()?;
                Ok(Arc::clone(request))
            }
        }
    }
}

pub(crate) async fn scoped<T>(
    context: Option<&laravel::context::Context>,
    future: impl Future<Output = T>,
) -> T {
    match context {
        Some(context) => context.clone().scope(future).await,
        None => future.await,
    }
}

/// Captures route middleware request extensions for components embedded in a Blade page.
///
/// Put this middleware after authentication and tenancy middleware that populate
/// request extensions. Full-page handlers capture them automatically.
///
/// ```
/// # async fn dashboard() {}
/// # fn routes(r: &mut laravel::routing::Router) {
/// r.get("/dashboard", dashboard)
///     .middleware(laravel::auth::Authenticate)
///     .middleware(oxwire::CaptureGuardContext);
/// # }
/// ```
#[derive(Clone, Copy)]
pub struct CaptureGuardContext;

impl laravel::http::Middleware for CaptureGuardContext {
    async fn handle(&self, request: Request, next: laravel::http::Next) -> Result<laravel::http::Response> {
        let request = request.into_http();
        crate::page::capture_security(&request)?;
        Ok(next.run(Request::from_http(request)).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountClones(Arc<AtomicUsize>);
    impl Clone for CountClones {
        fn clone(&self) -> Self {
            self.0.fetch_add(1, Ordering::Relaxed);
            Self(Arc::clone(&self.0))
        }
    }

    #[test]
    fn bodyless_lookups_share_typed_extensions() -> Result<()> {
        let count = Arc::new(AtomicUsize::new(0));
        let mut http = axum::http::Request::new(());
        http.extensions_mut().insert(CountClones(Arc::clone(&count)));
        let head = RequestHead::new(http.into_parts().0);
        let source = GuardSource::Head(&head);
        let first = source.request()?;
        let next = source.request()?;
        assert!(Arc::ptr_eq(&first, &next));
        assert!(next.extension::<CountClones>().is_some());
        assert_eq!(count.load(Ordering::Relaxed), 1);

        let captured = from_parts(head.parts);
        assert!(
            GuardSource::Captured(&captured)
                .request()?
                .extension::<CountClones>()
                .is_some()
        );
        assert_eq!(count.load(Ordering::Relaxed), 1);
        Ok(())
    }

    #[test]
    fn concurrent_bodyless_lookups_initialize_once() {
        struct SlowClone(CountClones);
        impl Clone for SlowClone {
            fn clone(&self) -> Self {
                std::thread::sleep(std::time::Duration::from_millis(20));
                Self(self.0.clone())
            }
        }

        let count = Arc::new(AtomicUsize::new(0));
        let mut http = axum::http::Request::new(());
        http.extensions_mut()
            .insert(SlowClone(CountClones(Arc::clone(&count))));
        let head = RequestHead::new(http.into_parts().0);
        let source = GuardSource::Head(&head);
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let lookup = || {
                start.wait();
                source.request().unwrap()
            };
            let first = scope.spawn(lookup);
            let second = lookup();
            assert!(Arc::ptr_eq(&first.join().unwrap(), &second));
        });
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }
}
