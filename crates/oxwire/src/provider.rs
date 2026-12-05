use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use laravel::{
    config::{Config, Env},
    container::{Container, Registrar},
    foundation::ServiceProvider,
    http::{MiddlewareGroup, middleware::LimitBody},
};
use laravel_core::{crypt::Encrypter, embed::Embedded};

use crate::{
    OxwireConfig, PersistentMiddleware, Result, SnapshotKeys, assets,
    component::{Registration, protocol},
    endpoint::{Ingress, update},
    page::{PageRender, extensions, inline_namespace},
    routes,
};

/// Registers Oxwire's Blade extensions, web middleware, update route and assets.
///
/// ```no_run
/// use laravel::Application;
/// use oxblade_laravel::{BladeEngine, BladeServiceProvider};
/// use oxwire::OxwireServiceProvider;
///
/// let app = Application::configure().with_providers(|providers| {
///     providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
///     providers.add(OxwireServiceProvider::default());
/// });
/// ```
pub struct OxwireServiceProvider {
    persistent: HashMap<&'static str, MiddlewareGroup>,
}

impl Default for OxwireServiceProvider {
    fn default() -> Self {
        Self {
            persistent: routes::defaults(),
        }
    }
}

impl OxwireServiceProvider {
    /// Add or replace replay middleware whose type occurs on the original
    /// route. Unrecognized route middleware makes updates fail closed.
    pub fn persistent_middleware(
        mut self,
        middleware: impl IntoIterator<Item = PersistentMiddleware>,
    ) -> Self {
        self.persistent
            .extend(middleware.into_iter().map(PersistentMiddleware::into_entry));
        self
    }
}

pub(crate) struct Runtime {
    pub config: OxwireConfig,
    pub update_path: String,
    pub components: HashMap<&'static str, &'static Registration>,
    pub shadow: OnceLock<axum::Router>,
    persistent: HashMap<&'static str, MiddlewareGroup>,
    keys: OnceLock<SnapshotKeys>,
}

impl Runtime {
    pub(crate) fn keys(&self) -> Result<&SnapshotKeys> {
        self.keys.get().ok_or_else(|| laravel::abort(500))
    }

    pub(crate) fn routes(&self) -> Result<&axum::Router> {
        self.shadow.get().ok_or_else(|| laravel::abort(500))
    }

    pub(crate) fn release(&self, component: &Registration) -> String {
        format!("o1-{}-{}", self.config.release, component.release)
    }
}

impl ServiceProvider for OxwireServiceProvider {
    fn config(&self, config: &mut Config, _: &Env) {
        config.set(OxwireConfig::default());
        oxblade_laravel::register_blade_extensions(config, extensions);
    }

    fn register(&self, app: &mut Registrar) {
        let config = app.config().section::<OxwireConfig>().clone();
        let update_path = config.update_path();
        let max_body = config.payload.max_body_bytes;
        let mut components = HashMap::new();
        for entry in inventory::iter::<Registration> {
            components.insert(entry.name, entry);
            if !entry.files.is_empty() {
                app.views()
                    .namespace(&inline_namespace(entry.name), Embedded::__new("", entry.files));
            }
        }
        let runtime = Arc::new(Runtime {
            config,
            update_path: update_path.clone(),
            components,
            persistent: self.persistent.clone(),
            keys: OnceLock::new(),
            shadow: OnceLock::new(),
        });
        app.instance(runtime.clone());
        app.middleware().prepend(Ingress(runtime.clone()));
        app.middleware().web(|web| {
            web.append(PageRender(runtime));
        });
        app.routing().web(move |route| {
            route
                .post(&update_path, update)
                .middleware(LimitBody::bytes(max_body));
        });
        app.routing().assets("oxwire", assets::EMBEDDED);
    }

    async fn boot(&self, app: &Container) -> Result<()> {
        let runtime = app.resolve::<Arc<Runtime>>().await?;
        if runtime.components.len() != inventory::iter::<Registration>.into_iter().count() {
            return Err(laravel::abort_with(500, "duplicate Oxwire component name"));
        }
        if runtime.config.concurrent_mounts == 0
            || runtime.config.concurrent_mounts > tokio::sync::Semaphore::MAX_PERMITS
        {
            return Err(laravel::abort_with(500, "invalid Oxwire mount concurrency"));
        }
        let encrypter =
            Encrypter::from_config(&app.config().app).map_err(|error| laravel::Error::new(500, error))?;
        let mut keys = encrypter.keys();
        let current = keys.next().ok_or_else(|| laravel::abort(500))?;
        let previous = keys.collect::<Vec<_>>();
        let _ = runtime
            .keys
            .set(SnapshotKeys::new(current, &previous).map_err(protocol)?);
        let _ = runtime.shadow.set(routes::shadow(&runtime.persistent)?);
        Ok(())
    }
}
