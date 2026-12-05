use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use laravel::{
    Application,
    config::{Config, Env},
    container::{Container, Registrar},
    crypt::Encrypter,
    foundation::ServiceProvider,
    http::{Method, MiddlewareGroup, middleware::LimitBody},
};

use crate::{
    BindingScope, OxwireConfig, PersistentMiddleware, Result, SnapshotKeys,
    component::{Registration, protocol},
    endpoint::{Ingress, update},
    page::{PageRender, extensions},
    routes,
};

/// Registers Oxwire's Blade extensions, web middleware, update route and assets.
///
/// ```no_run
/// use laravel::Application;
/// use oxblade_laravel::{BladeEngine, BladeServiceProvider};
/// use oxwire::OxwireServiceProvider;
///
/// # async fn app() -> oxwire::Result<axum::Router> {
/// let app = Application::configure().with_providers(|providers| {
///     providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
///     providers.add(OxwireServiceProvider::default());
/// }).create();
/// OxwireServiceProvider::router(app).await
/// # }
/// ```
pub struct OxwireServiceProvider {
    persistent: HashMap<&'static str, MiddlewareGroup>,
    scopes: routes::Scopes,
}

impl Default for OxwireServiceProvider {
    fn default() -> Self {
        Self {
            persistent: routes::defaults(),
            scopes: routes::Scopes::new(),
        }
    }
}

impl OxwireServiceProvider {
    /// Add or replace replay middleware whose type occurs on the original
    /// route. Unregistered middleware is skipped, as in Livewire.
    pub fn persistent_middleware(
        mut self,
        middleware: impl IntoIterator<Item = PersistentMiddleware>,
    ) -> Self {
        self.persistent
            .extend(middleware.into_iter().map(PersistentMiddleware::into_entry));
        self
    }

    /// Mirror a route's explicit binding setting. Without an override, only
    /// child parameters with a custom key (such as `{post:slug}`) are scoped.
    /// Use the same HTTP method, URI template and domain as the page route.
    pub fn binding_scope(
        mut self,
        method: Method,
        uri: &str,
        domain: Option<&str>,
        scope: BindingScope,
    ) -> Self {
        self.scopes
            .insert((routes::RouteIdentity::new(uri, domain), method), scope);
        self
    }

    /// Boot an application with Oxwire and prepare its router for update replay.
    ///
    /// The public route list is available only on the built application, not
    /// in a provider's boot hook. Serve the router returned here instead of
    /// calling `Application::into_router` directly.
    ///
    /// ```no_run
    /// # async fn serve(app: laravel::Application) -> oxwire::Result<()> {
    /// let router = oxwire::OxwireServiceProvider::router(app).await?;
    /// # drop(router);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn router(app: Application) -> Result<axum::Router> {
        app.boot().await?;
        let runtime = app.resolve::<Arc<Runtime>>().await;
        Ok(routes::Replay::new(app, &runtime.persistent, &runtime.scopes)?.router())
    }
}

pub(crate) struct Runtime {
    pub config: OxwireConfig,
    pub update_path: String,
    pub components: HashMap<&'static str, &'static Registration>,
    scopes: routes::Scopes,
    persistent: HashMap<&'static str, MiddlewareGroup>,
    keys: OnceLock<SnapshotKeys>,
}

impl Runtime {
    pub(crate) fn keys(&self) -> Result<&SnapshotKeys> {
        self.keys.get().ok_or_else(|| laravel::abort(500))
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
        let js_path = format!("{}/js/{{filename}}", config.path);
        let css_path = format!("{}/css/{{filename}}", config.path);
        let update_path = config.update_path();
        let max_body = config.payload.max_body_bytes;
        let mut components = HashMap::new();
        for entry in inventory::iter::<Registration> {
            components.insert(entry.name, entry);
        }
        if components.values().any(|entry| !entry.files.is_empty()) {
            app.views()
                .namespace("oxwire-inline", laravel::embed!("assets/views"));
        }
        app.views()
            .namespace("oxwire-pagination", laravel::embed!("assets/pagination"));
        let runtime = Arc::new(Runtime {
            config,
            update_path: update_path.clone(),
            components,
            persistent: self.persistent.clone(),
            keys: OnceLock::new(),
            scopes: self.scopes.clone(),
        });
        app.commands().add::<crate::upload::CleanUploads>();
        crate::commands::register(app.commands());
        #[cfg(feature = "s3")]
        app.commands().add::<crate::upload::s3::ConfigureCleanup>();
        app.instance(runtime.clone());
        app.middleware().prepend(Ingress(runtime.clone()));
        let upload_guard = crate::upload::Guard(runtime.clone());
        app.middleware().web(|web| {
            web.append(PageRender(runtime));
        });
        let upload_path = format!("{}/upload", app.config().section::<OxwireConfig>().path);
        let preview_path = format!(
            "{}/preview/{{filename}}",
            app.config().section::<OxwireConfig>().path
        );
        app.routing().web(move |route| {
            route
                .post(&upload_path, crate::upload::upload)
                .middleware(upload_guard);
            route.get(&preview_path, crate::upload::preview);
            route.get(&js_path, crate::modules::javascript);
            route.get(&css_path, crate::modules::stylesheet);
            route
                .post(&update_path, update)
                .middleware(LimitBody::bytes(max_body));
        });
        #[cfg(feature = "testing")]
        app.routing().web(|route| {
            route.get(crate::test::PAGE, crate::test::mount_page);
        });
        app.routing().assets("oxwire", laravel::embed!("assets/livewire"));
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
        if runtime.config.temporary_file_upload.requests_per_minute == 0 {
            return Err(laravel::abort_with(500, "Oxwire upload quota must be nonzero"));
        }
        let encrypter =
            Encrypter::from_config(&app.config().app).map_err(|error| laravel::Error::new(500, error))?;
        let mut keys = encrypter.keys();
        let current = keys.next().ok_or_else(|| laravel::abort(500))?;
        let previous = keys.collect::<Vec<_>>();
        let _ = runtime
            .keys
            .set(SnapshotKeys::new(current, &previous).map_err(protocol)?);
        Ok(())
    }
}
