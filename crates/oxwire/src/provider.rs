use std::{
    any::TypeId,
    collections::{HashMap, HashSet},
    sync::{Arc, OnceLock},
};

use laravel::{
    Application,
    config::{Config, Env},
    container::{Container, Registrar},
    crypt::Encrypter,
    foundation::ServiceProvider,
    http::{IntoMiddleware, Method, MiddlewareGroup, middleware::LimitBody},
};

use oxblade::lexer::TagNamespace;

use crate::{
    BindMode, BindingScope, GuardCx, GuardFuture, OxwireConfig, PersistentMiddleware, ReplayExtension,
    Result, SnapshotKeys, binding,
    component::{Registration, protocol},
    endpoint::{Ingress, ReplayIngress, update},
    finder::{Catalogue, Found, MissingResolver},
    guard,
    page::{OXWIRE_PREFIX, PageRender, extensions},
    routes,
};

type UpdateParameter = Arc<dyn Fn(&laravel::http::Request, &str) -> Option<String> + Send + Sync>;

type RequestHook = Arc<dyn Fn(&[u8], &mut crate::UpdateRequest) -> Result<()> + Send + Sync>;
type ResponseHook = Arc<dyn Fn(&mut serde_json::Value) -> Result<()> + Send + Sync>;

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
    replay_extensions: routes::ReplayExtensions,
    scopes: routes::Scopes,
    update_middleware: MiddlewareGroup,
    update_parameter: Option<UpdateParameter>,
    script_middleware: MiddlewareGroup,
    upload_middleware: Option<MiddlewareGroup>,
    preview_signer: Option<Arc<crate::upload::PreviewSigner>>,
    request_hooks: Vec<RequestHook>,
    response_hooks: Vec<ResponseHook>,
    default_guard: Option<guard::DefaultGuard>,
    binding_user: Option<binding::User>,
    binding_tenant: Option<binding::Tenant>,
    missing_components: Vec<MissingResolver>,
    tag_namespaces: Vec<TagNamespace>,
}

impl Default for OxwireServiceProvider {
    fn default() -> Self {
        Self {
            persistent: routes::defaults(),
            replay_extensions: Default::default(),
            scopes: routes::Scopes::new(),
            update_middleware: MiddlewareGroup::default(),
            update_parameter: None,
            script_middleware: MiddlewareGroup::default(),
            upload_middleware: None,
            preview_signer: None,
            request_hooks: Vec::new(),
            response_hooks: Vec::new(),
            default_guard: None,
            binding_user: None,
            binding_tenant: None,
            missing_components: Vec::new(),
            tag_namespaces: Vec::new(),
        }
    }
}

impl OxwireServiceProvider {
    /// Register an additional Blade tag namespace for Oxwire mounts.
    ///
    /// The namespace uses the same slot syntax and attribute validation as
    /// `oxwire:`. You can also register the alias on `BladeEngine` with
    /// `tag_namespace("widgets", "oxwire")`.
    ///
    /// ```
    /// # fn main() -> oxblade::error::Result<()> {
    /// let provider = oxwire::OxwireServiceProvider::default().tag_namespace("widgets")?;
    /// // After adding the provider, <widgets:counter /> mounts the Oxwire counter.
    /// # let _ = provider;
    /// # Ok(())
    /// # }
    /// ```
    pub fn tag_namespace(mut self, namespace: impl Into<String>) -> oxblade::error::Result<Self> {
        self.tag_namespaces
            .push(TagNamespace::new(namespace, OXWIRE_PREFIX)?);
        Ok(self)
    }

    /// Try a resolver after registered names, aliases and discoverable views miss.
    ///
    /// Return the name of an already registered Rust component, or `None` to let
    /// the next resolver try. Lookups also occur during updates and asset requests,
    /// so resolvers must be deterministic and should not perform I/O.
    ///
    /// ```
    /// let provider = oxwire::OxwireServiceProvider::default()
    ///     .resolve_missing_component(|name| (name == "legacy-inbox").then_some("inbox"));
    /// ```
    pub fn resolve_missing_component(
        mut self,
        resolve: impl Fn(&str) -> Option<&'static str> + Send + Sync + 'static,
    ) -> Self {
        self.missing_components.push(Arc::new(resolve));
        self
    }

    /// Run an optional app-wide guard before each component's own guard.
    ///
    /// ```
    /// let provider = oxwire::OxwireServiceProvider::default().default_guard(|cx| Box::pin(async move {
    ///     if cx.page_url().ends_with("/disabled") { return Err(laravel::abort(403)); }
    ///     Ok(())
    /// }));
    /// ```
    pub fn default_guard(
        mut self,
        guard: impl for<'a> Fn(&'a mut GuardCx) -> GuardFuture<'a> + Send + Sync + 'static,
    ) -> Self {
        self.default_guard = Some(Arc::new(guard));
        self
    }

    /// Set the Laravel user type whose ID is bound in strict mode.
    ///
    /// ```
    /// fn provider<U: laravel::auth::Authenticatable>() -> oxwire::OxwireServiceProvider {
    ///     oxwire::OxwireServiceProvider::default().binding_user::<U>()
    /// }
    /// ```
    pub fn binding_user<U: laravel::auth::Authenticatable>(mut self) -> Self {
        self.binding_user = Some(binding::user::<U>);
        self
    }

    /// Read a stable tenant ID from trusted request state in strict mode.
    /// Resolve the same identity on the actual update POST and on the
    /// original page, including when its middleware is replayed.
    ///
    /// ```
    /// #[derive(Clone)]
    /// struct TenantId(String);
    /// let provider = oxwire::OxwireServiceProvider::default().binding_tenant(|request| {
    ///     Ok(request.extension::<TenantId>().map(|tenant| tenant.0.clone()))
    /// });
    /// ```
    pub fn binding_tenant(mut self, resolve: fn(&laravel::http::Request) -> Result<Option<String>>) -> Self {
        self.binding_tenant = Some(resolve);
        self
    }

    /// Add or replace replay middleware whose type occurs on the original
    /// route. Unregistered middleware is skipped, as in Livewire.
    ///
    /// ```
    /// use oxwire::{OxwireServiceProvider, PersistentMiddleware};
    /// let provider = OxwireServiceProvider::default().persistent_middleware([
    ///     PersistentMiddleware::native(laravel::auth::Authenticate),
    /// ]);
    /// ```
    pub fn persistent_middleware(
        mut self,
        middleware: impl IntoIterator<Item = PersistentMiddleware>,
    ) -> Self {
        self.persistent
            .extend(middleware.into_iter().map(PersistentMiddleware::into_entry));
        self
    }

    /// Copy an app-owned extension from the actual update into original-route replay.
    ///
    /// Register only trusted request context. The app-owned [`ReplayExtension`]
    /// opt-in excludes framework types such as route-match metadata. Missing
    /// values stay missing. Nothing is stored in the snapshot.
    ///
    /// ```
    /// #[derive(Clone)]
    /// struct AccountContext(String);
    /// impl oxwire::ReplayExtension for AccountContext {}
    /// let provider = oxwire::OxwireServiceProvider::default().replay_extension::<AccountContext>();
    /// ```
    ///
    /// ```compile_fail,E0277
    /// use laravel::routing::CurrentRoute;
    /// use oxwire::OxwireServiceProvider;
    ///
    /// let provider = OxwireServiceProvider::default().replay_extension::<CurrentRoute>();
    /// ```
    pub fn replay_extension<T: ReplayExtension>(mut self) -> Self {
        self.replay_extensions.insert::<T>();
        self
    }

    /// Replace the replay allowlist, including the built-in entries.
    /// Keep every original-route security check you need to enforce on updates.
    ///
    /// ```
    /// let provider = oxwire::OxwireServiceProvider::default().set_persistent_middleware([
    ///     oxwire::PersistentMiddleware::native(laravel::auth::Authenticate),
    /// ]);
    /// ```
    pub fn set_persistent_middleware(
        mut self,
        middleware: impl IntoIterator<Item = PersistentMiddleware>,
    ) -> Self {
        self.persistent = middleware
            .into_iter()
            .map(PersistentMiddleware::into_entry)
            .collect();
        self
    }

    /// Configure middleware for the local multipart route, replacing the default throttle.
    /// The web group and Oxwire's signed, session-bound upload guard always run.
    /// This does not affect the update route or direct S3 PUTs.
    ///
    /// ```
    /// let provider = oxwire::OxwireServiceProvider::default()
    ///     .upload_middleware(laravel::auth::Authenticate);
    /// ```
    pub fn upload_middleware(mut self, middleware: impl IntoMiddleware) -> Self {
        self.upload_middleware
            .get_or_insert_with(MiddlewareGroup::default)
            .append(middleware);
        self
    }

    /// Build a provider preview URL after Oxwire verifies the preview request and file.
    /// Return `None` to serve the file through Oxwire. Returned URLs are bearer URLs.
    /// Only install a signer for a trusted private disk or gateway.
    ///
    /// ```
    /// let provider = oxwire::OxwireServiceProvider::default().preview_signer(|file| async move {
    ///     if file.disk_name != "fixture-s3" {
    ///         return Ok(None);
    ///     }
    ///     file.disk.temporary_url(&file.key, file.expires_at).await.map(Some)
    /// });
    /// ```
    pub fn preview_signer<F, Fut>(mut self, signer: F) -> Self
    where
        F: Fn(crate::PreviewFile) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Option<String>>> + Send + 'static,
    {
        self.preview_signer = Some(Arc::new(move |file| Box::pin(signer(file))));
        self
    }

    /// Append middleware to the single update route, after the web group.
    /// Set [`OxwireConfig::update_uri`] to change the path it serves.
    ///
    /// ```
    /// let provider = oxwire::OxwireServiceProvider::default()
    ///     .update_middleware(laravel::auth::Authenticate);
    /// ```
    pub fn update_middleware(mut self, middleware: impl IntoMiddleware) -> Self {
        self.update_middleware.append(middleware);
        self
    }

    /// Supply request-local values for named update route segments, like Laravel URL defaults.
    /// Resolution starts when a page mounts a component or emits the script or script config.
    /// The callback gets the original page request with no body stream. The result is reused
    /// for the rest of the page.
    ///
    /// ```
    /// let provider = oxwire::OxwireServiceProvider::default()
    ///     .update_route_parameter(|request, name| request.route(name).map(str::to_owned));
    /// ```
    pub fn update_route_parameter(
        mut self,
        parameter: impl Fn(&laravel::http::Request, &str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.update_parameter = Some(Arc::new(parameter));
        self
    }

    /// Append middleware to the custom script route. Set `OxwireConfig::script_uri`
    /// to enable that route.
    ///
    /// ```
    /// let provider = oxwire::OxwireServiceProvider::default()
    ///     .script_middleware(laravel::http::middleware::LimitBody::none());
    /// ```
    pub fn script_middleware(mut self, middleware: impl IntoMiddleware) -> Self {
        self.script_middleware.append(middleware);
        self
    }

    /// Inspect or transform the update envelope after bundle preflight.
    /// The hook also receives the untouched request bytes. A transformed
    /// envelope goes through preflight again before component callbacks.
    ///
    /// ```
    /// let provider = oxwire::OxwireServiceProvider::default()
    ///     .on_request(|_raw, payload| {
    ///         tracing::debug!(components = payload.components.len());
    ///         Ok(())
    ///     });
    /// ```
    pub fn on_request(
        mut self,
        hook: impl Fn(&[u8], &mut crate::UpdateRequest) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.request_hooks.push(Arc::new(hook));
        self
    }

    /// Inspect or transform the successful update payload before it is sent.
    /// Hooks run in registration order. HTTP failures are handled by Laravel.
    ///
    /// ```
    /// let provider = oxwire::OxwireServiceProvider::default()
    ///     .on_response(|payload| {
    ///         payload["appVersion"] = serde_json::json!("2");
    ///         Ok(())
    ///     });
    /// ```
    pub fn on_response(
        mut self,
        hook: impl Fn(&mut serde_json::Value) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.response_hooks.push(Arc::new(hook));
        self
    }

    /// Mirror a route's explicit binding setting. Without an override, only
    /// child parameters with a custom key (such as `{post:slug}`) are scoped.
    /// Use the same HTTP method, URI template and domain as the page route.
    ///
    /// ```
    /// use oxwire::{BindingScope, OxwireServiceProvider};
    /// let provider = OxwireServiceProvider::default().binding_scope(
    ///     laravel::http::Method::GET, "/teams/{team}/posts/{post}", None, BindingScope::Scoped,
    /// );
    /// ```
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
    /// calling `Application::into_router` directly. Build and serve it on the
    /// same multi-thread Tokio runtime.
    ///
    /// ```no_run
    /// # async fn serve(app: laravel::Application) -> oxwire::Result<()> {
    /// let router = oxwire::OxwireServiceProvider::router(app).await?;
    /// # drop(router);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn router(app: Application) -> Result<axum::Router> {
        crate::runtime::render_handle()?;
        app.boot().await?;
        let runtime = app.resolve::<Arc<Runtime>>().await;
        if let Some(admission) = runtime.admission.get() {
            admission.check_runtime()?;
        }
        // Laravel 0.2 exposes booted callbacks on ApplicationBuilder, not
        // on a provider's Registrar. This is the provider's post-boot step.
        app.scope(async || {
            runtime.blade_warmed.get_or_init(|| {
                if let Err(error) = oxblade_laravel::warm() {
                    tracing::error!(%error, "Oxwire could not warm the Blade view finder");
                }
            });
        })
        .await;
        Ok(routes::Replay::new(
            app,
            &runtime.persistent,
            &runtime.scopes,
            runtime.replay_extensions.clone(),
        )?
        .router(runtime.config.max_output_bytes))
    }
}

pub(crate) struct MountLayout {
    props: HashSet<String>,
    pub modelable: Option<&'static str>,
}

impl MountLayout {
    fn build(entry: &Registration) -> Self {
        use heck::ToKebabCase as _;
        use oxwire_core::__private::Shape;

        let mut props: HashSet<_> = (entry.mount_args)()
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        if let Shape::Struct { fields, .. } = Shape::invoke(entry.shape) {
            for field in fields {
                if !matches!(Shape::invoke(field.shape), Shape::Skip) {
                    props.insert(field.name.to_owned());
                    props.insert(field.name.to_kebab_case());
                }
            }
        }
        Self {
            props,
            modelable: entry.modelable,
        }
    }

    pub(crate) fn declares(&self, name: &str) -> bool {
        self.props.contains(name)
    }
}

pub(crate) struct Runtime {
    pub config: OxwireConfig,
    pub islands: crate::islands::Bindings,
    blade_warmed: OnceLock<()>,
    pub admission: OnceLock<crate::runtime::Admission>,
    pub update_parameter: Option<UpdateParameter>,
    catalogue: std::result::Result<Catalogue, String>,
    scopes: routes::Scopes,
    persistent: HashMap<&'static str, MiddlewareGroup>,
    replay_extensions: routes::ReplayExtensions,
    keys: OnceLock<SnapshotKeys>,
    pub default_guard: Option<guard::DefaultGuard>,
    pub guard_models: OnceLock<guard::GuardModels>,
    mount_layouts: OnceLock<HashMap<TypeId, MountLayout>>,
    json_actions: OnceLock<HashMap<TypeId, Vec<&'static str>>>,
    pub binding_user: Option<binding::User>,
    pub binding_tenant: Option<binding::Tenant>,
    pub capture_security: bool,
    pub request_hooks: Vec<RequestHook>,
    pub response_hooks: Vec<ResponseHook>,
    pub preview_signer: Option<Arc<crate::upload::PreviewSigner>>,
    pub upload_cleanup_at: std::sync::Mutex<Option<std::time::Instant>>,
    pub default_upload_throttle: bool,
    #[cfg(feature = "s3")]
    pub upload_s3: tokio::sync::OnceCell<aws_sdk_s3::Client>,
}

impl Runtime {
    pub(crate) fn find_component(&self, name: &str) -> Option<Found<'_>> {
        self.catalogue.as_ref().ok()?.find(name)
    }

    pub(crate) fn component(&self, name: &str) -> Option<&'static Registration> {
        let name = crate::finder::normalize(name)?;
        Some(Self::registration(self.find_component(&name)?))
    }

    pub(crate) fn static_component(&self, name: &str) -> Option<&'static Registration> {
        let name = crate::finder::normalize(name)?;
        Some(Self::registration(
            self.catalogue.as_ref().ok()?.find_static(&name)?,
        ))
    }

    fn registration(found: Found<'_>) -> &'static Registration {
        match found {
            Found::Class(entry) => entry,
            Found::View(source) => source.behavior,
        }
    }

    pub(crate) fn prepared_source(&self, name: &str) -> Option<&crate::view_sources::PreparedSource> {
        self.catalogue.as_ref().ok()?.prepared(name)
    }

    pub(crate) fn keys(&self) -> Result<&SnapshotKeys> {
        self.keys.get().ok_or_else(|| laravel::abort(500))
    }

    pub(crate) fn mount_layout(&self, entry: &Registration) -> Option<&MountLayout> {
        self.mount_layouts.get()?.get(&entry.component_type)
    }

    pub(crate) fn is_json_action(&self, entry: &Registration, method: &str) -> bool {
        self.json_actions
            .get()
            .and_then(|actions| actions.get(&entry.component_type))
            .is_some_and(|names| names.contains(&method))
    }

    pub(crate) fn release(&self, name: &str, component: &Registration) -> String {
        // Reject snapshots signed before mount attribute provenance was enforced.
        let release = format!(
            "o5-{}-{}-p{}",
            self.config.release,
            component.release,
            crate::PERSISTED_FORMAT
        );
        if let Some(source) = self.prepared_source(name) {
            format!("view:{}:{release}", source.release_identity)
        } else if name == component.name {
            release
        } else {
            // Alias rebinding must not hydrate an old snapshot into another type.
            format!("alias:{}:{}:{release}", component.name.len(), component.name)
        }
    }
}

impl ServiceProvider for OxwireServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.set(OxwireConfig::from_env(env));
        let tag_namespaces = self.tag_namespaces.clone();
        oxblade_laravel::try_register_blade_extensions(config, move |builder, config| {
            extensions(builder, config, &tag_namespaces)
        });
    }

    fn register(&self, app: &mut Registrar) {
        let config = app.config().section::<OxwireConfig>().clone();
        let js_path = format!("{}/js/{{filename}}", config.path);
        let css_path = format!("{}/css/{{filename}}", config.path);
        let update_path = config.update_path();
        let script_path = config.script_uri.clone();
        let max_body = config.payload.max_body_bytes;
        let base = app.config().app.base_path.clone();
        let catalogue = Catalogue::build(
            &config,
            &base,
            inventory::iter::<Registration>,
            self.missing_components.clone(),
        );
        if catalogue.is_ok() {
            for (name, root) in &config.component_namespaces {
                if base.join(root).is_dir() {
                    app.views().namespace(name, root.clone());
                }
            }
        }
        app.views()
            .namespace("oxwire-inline", laravel::embed!("assets/views"));
        app.views()
            .namespace("oxwire-pagination", laravel::embed!("assets/pagination"));
        let capture_security = config.bind == BindMode::Strict
            || self.default_guard.is_some()
            || inventory::iter::<Registration>
                .into_iter()
                .any(|entry| entry.guard.is_some());
        let runtime = Arc::new(Runtime {
            admission: OnceLock::new(),
            islands: Default::default(),
            blade_warmed: OnceLock::new(),
            config,
            update_parameter: self.update_parameter.clone(),
            catalogue,
            persistent: self.persistent.clone(),
            replay_extensions: self.replay_extensions.clone(),
            keys: OnceLock::new(),
            scopes: self.scopes.clone(),
            default_guard: self.default_guard.clone(),
            guard_models: OnceLock::new(),
            mount_layouts: OnceLock::new(),
            json_actions: OnceLock::new(),
            binding_user: self.binding_user,
            binding_tenant: self.binding_tenant,
            capture_security,
            request_hooks: self.request_hooks.clone(),
            response_hooks: self.response_hooks.clone(),
            preview_signer: self.preview_signer.clone(),
            upload_cleanup_at: Default::default(),
            default_upload_throttle: self.upload_middleware.is_none(),
            #[cfg(feature = "s3")]
            upload_s3: Default::default(),
        });
        app.commands().add::<crate::upload::CleanUploads>();
        #[cfg(unix)]
        crate::commands::register(app.commands());
        #[cfg(feature = "s3")]
        app.commands().add::<crate::upload::s3::ConfigureCleanup>();
        app.instance(runtime.clone());
        app.middleware().prepend(ReplayIngress);
        let upload_guard = crate::upload::Guard(runtime.clone());
        app.middleware().web(|web| {
            web.prepend(Ingress(runtime.clone()));
            web.append(PageRender(runtime));
        });
        let upload_path = format!("{}/upload", app.config().section::<OxwireConfig>().path);
        let preview_path = format!(
            "{}/preview/{{filename}}",
            app.config().section::<OxwireConfig>().path
        );
        let update_middleware = self.update_middleware.clone();
        let upload_middleware = self.upload_middleware.clone().unwrap_or_default();
        app.routing().web(move |route| {
            route
                .post(&upload_path, crate::upload::upload)
                .middleware(upload_middleware)
                .middleware(upload_guard);
            route.get(&preview_path, crate::upload::preview);
            route.get(&js_path, crate::modules::javascript);
            route.get(&css_path, crate::modules::stylesheet);
            if crate::config::valid_endpoint(&update_path, true) {
                route
                    .post(&update_path, update)
                    .middleware(max_body.map_or_else(LimitBody::none, LimitBody::bytes))
                    .middleware(update_middleware);
            }
        });
        #[cfg(feature = "testing")]
        {
            let page = crate::test::parameterized_page(&app.config().section::<OxwireConfig>().update_path());
            app.routing().web(move |route| {
                route.get(crate::test::PAGE, crate::test::mount_page);
                if page != crate::test::PAGE {
                    route.get(&page, crate::test::mount_page);
                }
            });
        }
        if let Some(path) = script_path {
            if crate::config::valid_endpoint(&path, false) {
                let middleware = self.script_middleware.clone();
                app.routing().routes(move |routes| {
                    routes.get(&path, crate::assets::script).middleware(middleware);
                });
            }
        } else {
            app.routing().assets("oxwire", laravel::embed!("assets/livewire"));
        }
    }

    async fn boot(&self, app: &Container) -> Result<()> {
        let runtime = app.resolve::<Arc<Runtime>>().await?;
        if runtime
            .config
            .script_tag_attributes
            .iter()
            .any(|(name, value)| !crate::assets::valid_script_attribute(name, value))
        {
            return Err(laravel::Error::msg("invalid Oxwire script tag attribute"));
        }
        if !crate::config::valid_endpoint(&runtime.config.update_path(), true) {
            return Err(laravel::abort_with(
                500,
                "Oxwire update URI must be root-relative and may contain required named segments such as {tenant}",
            ));
        }
        if runtime
            .config
            .script_uri
            .as_deref()
            .is_some_and(|path| !crate::config::valid_endpoint(path, false))
        {
            return Err(laravel::abort_with(
                500,
                "Oxwire script URI must be a literal root-relative path",
            ));
        }
        let catalogue = runtime
            .catalogue
            .as_ref()
            .map_err(|error| laravel::abort_with(500, error.clone()))?;
        crate::runtime::Admission::boot(&runtime.config, &runtime.admission)?;
        if runtime.default_upload_throttle && runtime.config.temporary_file_upload.requests_per_minute == 0 {
            return Err(laravel::abort_with(500, "Oxwire upload quota must be nonzero"));
        }
        if runtime.config.bind == BindMode::Strict && runtime.binding_user.is_none() {
            return Err(laravel::abort_with(
                500,
                "Oxwire strict binding requires binding_user::<User>()",
            ));
        }
        if runtime.config.temporary_file_upload.session_binding == crate::UploadSessionBinding::SessionBinding
            && runtime.config.bind == BindMode::Off
        {
            return Err(laravel::abort_with(
                500,
                "Oxwire UploadSessionBinding::SessionBinding requires BindMode::Session or BindMode::Strict",
            ));
        }
        jiff::tz::TimeZone::get(&runtime.config.timezone).map_err(|error| laravel::Error::new(500, error))?;
        validate_storage_keys(catalogue.registrations())?;
        runtime.guard_models.get_or_init(|| {
            guard::GuardModels::build(catalogue.registrations(), runtime.default_guard.is_some())
        });
        // Both fresh and retained children need mount metadata while the
        // parent renders, before any child guard or application callbacks.
        runtime.mount_layouts.get_or_init(|| {
            catalogue
                .registrations()
                .chain(std::iter::once(&crate::view_sources::VIEW_ONLY))
                .map(|entry| (entry.component_type, MountLayout::build(entry)))
                .collect()
        });
        // Bundle preflight checks signed JSON action flags without invoking
        // the component's method discovery callback before its guard.
        runtime.json_actions.get_or_init(|| {
            catalogue
                .registrations()
                .filter_map(|entry| {
                    let names: Vec<_> = (entry.methods)()
                        .iter()
                        .filter(|spec| spec.json)
                        .map(|spec| spec.name)
                        .collect();
                    (!names.is_empty()).then_some((entry.component_type, names))
                })
                .collect()
        });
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

fn validate_storage_keys(components: impl Iterator<Item = &'static Registration>) -> Result<()> {
    use crate::__adapter::ComputedScope;
    let mut cache_keys = std::collections::BTreeSet::new();
    let mut session_keys = std::collections::BTreeSet::new();
    for entry in components {
        let mut names = std::collections::BTreeSet::new();
        for spec in crate::computed::effective((entry.computed)()) {
            if !names.insert(spec.name) {
                return Err(laravel::abort_with(500, "Duplicate Oxwire computed property"));
            }
            if matches!(spec.scope, ComputedScope::Request) {
                continue;
            }
            let explicit = spec.key.filter(|key| !matches!(*key, "" | "0"));
            let key = explicit.map(str::to_owned).or_else(|| {
                matches!(spec.scope, ComputedScope::Component)
                    .then(|| format!("lw_computed.{}.{}", entry.name, spec.name))
            });
            if let Some(key) = key
                && !cache_keys.insert(key)
            {
                return Err(laravel::abort_with(500, "Colliding Oxwire computed storage key"));
            }
        }
        for (path, key) in (entry.sessions)() {
            let key = key
                .filter(|key| !matches!(*key, "" | "0"))
                .map(str::to_owned)
                .unwrap_or_else(|| crate::session::default_key(entry.name, path));
            if !session_keys.insert(key) {
                return Err(laravel::abort_with(500, "Colliding Oxwire session property key"));
            }
        }
    }
    Ok(())
}
