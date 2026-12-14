use std::{future::Future, pin::Pin};

use axum::{body::Body, extract::FromRequestParts, response::IntoResponse as _};
use laravel::{http::Request, session::Session, view::Html};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use crate::{Call, CallParams, Error, Handled, Lifecycle, Wire};

/// A result from a component's mount or action.
///
/// ```
/// fn save() -> oxwire::Result<()> { Ok(()) }
/// assert!(save().is_ok());
/// ```
pub type Result<T> = laravel::Result<T>;

/// A named Blade view selected for a single component render.
///
/// ```
/// use oxwire::RenderView;
/// let view = RenderView::named("inbox.compact");
/// ```
pub struct RenderView {
    pub(crate) source: RenderSource,
    pub(crate) presentation: PagePresentation,
    pub(crate) data: ComponentViewData,
}

pub(crate) enum RenderSource {
    Named(String),
    Inline { identity: String, blade: String },
}

pub(crate) type PageResponse = std::sync::Arc<dyn Fn(&mut laravel::http::Response) + Send + Sync>;

#[derive(Default)]
pub(crate) struct PagePresentation {
    pub(crate) layout: Option<String>,
    pub(crate) data: Vec<laravel::view::ViewData>,
    pub(crate) slot: Option<String>,
    pub(crate) extends: bool,
    pub(crate) response: Option<PageResponse>,
}

impl RenderView {
    /// Select a name from the application's Blade view finder.
    ///
    /// ```
    /// let view = oxwire::RenderView::named("mail::inbox");
    /// ```
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            source: RenderSource::Named(name.into()),
            presentation: PagePresentation::default(),
            data: ComponentViewData::default(),
        }
    }

    /// Select trusted inline Blade source with an app-relative logical identity.
    ///
    /// Do not pass client-controlled text as a template. Pass it as view data instead.
    ///
    /// ```
    /// let view = oxwire::RenderView::inline("inbox/compact", "<article>{{ caption }}</article>");
    /// ```
    pub fn inline(identity: impl Into<String>, blade: impl Into<String>) -> Self {
        Self {
            source: RenderSource::Inline {
                identity: identity.into(),
                blade: blade.into(),
            },
            presentation: PagePresentation::default(),
            data: ComponentViewData::default(),
        }
    }

    /// Select the layout of an initial full-page mount. The route slot remains
    /// the default unless a slot is selected after this call.
    ///
    /// ```
    /// let view = oxwire::RenderView::named("inbox").layout("layouts::account");
    /// ```
    pub fn layout(mut self, name: impl Into<String>) -> Self {
        self.presentation.layout = Some(name.into());
        self.presentation.slot = None;
        self.presentation.extends = false;
        self
    }

    /// Supply data to the full-page layout only. Earlier layout data wins on duplicate keys.
    ///
    /// ```
    /// let view = oxwire::RenderView::named("inbox").layout_data(serde_json::json!({"heading": "Mail"}));
    /// ```
    pub fn layout_data(mut self, data: impl laravel::view::IntoViewData) -> Self {
        self.presentation.data.push(data.into_view_data());
        self
    }

    /// Send the component markup to a different variable in a component layout.
    ///
    /// ```
    /// let view = oxwire::RenderView::named("inbox").layout("layouts.app").slot("body");
    /// ```
    pub fn slot(mut self, name: impl Into<String>) -> Self {
        self.presentation.slot = Some(name.into());
        self
    }

    /// Use a Blade inheritance layout. The default section is `content`.
    ///
    /// ```
    /// let view = oxwire::RenderView::named("inbox").extends("layouts.app").section("main");
    /// ```
    pub fn extends(mut self, name: impl Into<String>) -> Self {
        self.presentation.layout = Some(name.into());
        self.presentation.slot = Some("content".into());
        self.presentation.extends = true;
        self
    }

    /// Select a section in an inheritance layout.
    ///
    /// ```
    /// let view = oxwire::RenderView::named("inbox").extends("layouts.app").section("main");
    /// ```
    pub fn section(self, name: impl Into<String>) -> Self {
        self.slot(name)
    }

    /// Mutate the initial full-page response after the layout renders and before automatic asset injection.
    ///
    /// ```
    /// use laravel::http::StatusCode;
    /// let view = oxwire::RenderView::named("inbox").response(|response| {
    ///     *response.status_mut() = StatusCode::CREATED;
    /// });
    /// ```
    pub fn response(
        mut self,
        mutator: impl Fn(&mut laravel::http::Response) + Send + Sync + 'static,
    ) -> Self {
        self.presentation.response = Some(std::sync::Arc::new(mutator));
        self
    }

    /// Select the title supplied to an initial full-page layout. Earlier layout
    /// data, including an earlier title, wins on duplicate keys.
    ///
    /// ```
    /// let view = oxwire::RenderView::named("inbox").title("Inbox");
    /// ```
    pub fn title(self, title: impl Into<String>) -> Self {
        self.layout_data(serde_json::json!({"title": title.into()}))
    }

    /// Supply data to the selected view. Component fields and `with()` take precedence.
    ///
    /// ```
    /// let view = oxwire::RenderView::named("mail::inbox").with("caption", "Inbox");
    /// ```
    pub fn with(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.data = self.data.with(key, value);
        self
    }

    /// Supply trusted HTML to this view only. Component fields and `with()` take precedence.
    ///
    /// Pass only server-rendered or sanitized markup, not raw client input.
    ///
    /// ```
    /// let view = oxwire::RenderView::named("inbox")
    ///     .with_html("caption", laravel::view::Html::raw("<b>Inbox</b>"));
    /// ```
    pub fn with_html(mut self, name: impl Into<String>, value: Html) -> Self {
        self.data = self.data.with_html(name, value);
        self
    }
}

/// Presentation-only values that a component can return from its `with()` hook.
///
/// These values are not writable component properties or snapshot data.
///
/// ```
/// use laravel::view::Html;
/// use oxwire::ComponentViewData;
/// let data = ComponentViewData::default()
///     .with("title", "Inbox")
///     .with_html("intro", Html::raw("<b>Welcome</b>"));
/// ```
#[derive(Clone, Default)]
pub struct ComponentViewData {
    pub(crate) values: Props,
    pub(crate) html: std::collections::BTreeMap<String, Html>,
}

impl ComponentViewData {
    /// Add an ordinary value, which Blade does not treat as trusted HTML.
    ///
    /// ```
    /// let data = oxwire::ComponentViewData::default().with("title", "Inbox");
    /// ```
    pub fn with(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.insert(name.into(), value.into());
        self
    }

    /// Add trusted HTML without compiling it as Blade source.
    ///
    /// ```
    /// let data = oxwire::ComponentViewData::default()
    ///     .with_html("intro", laravel::view::Html::raw("<b>Welcome</b>"));
    /// ```
    pub fn with_html(mut self, name: impl Into<String>, value: Html) -> Self {
        let name = name.into();
        self.values.remove(&name);
        self.html.insert(name, value);
        self
    }

    pub(crate) fn insert(&mut self, name: String, value: Value) {
        self.html.remove(&name);
        self.values.insert(name, value);
    }

    pub(crate) fn extend_values(&mut self, values: Props) {
        for (name, value) in values {
            self.insert(name, value);
        }
    }

    pub(crate) fn extend(&mut self, other: Self) {
        self.extend_values(other.values);
        for (name, value) in other.html {
            self.values.remove(&name);
            self.html.insert(name, value);
        }
    }
}

#[doc(hidden)]
pub type ViewDataFuture<'a> = Pin<Box<dyn Future<Output = Result<ComponentViewData>> + Send + 'a>>;

#[doc(hidden)]
pub trait IntoComponentViewData {
    fn into_component_view_data(self) -> Result<ComponentViewData>;
}

impl IntoComponentViewData for ComponentViewData {
    fn into_component_view_data(self) -> Result<ComponentViewData> {
        Ok(self)
    }
}

impl<T: Serialize> IntoComponentViewData for T {
    fn into_component_view_data(self) -> Result<ComponentViewData> {
        match action_value(self)? {
            Value::Null => Ok(ComponentViewData::default()),
            Value::Object(values) => Ok(ComponentViewData {
                values,
                ..Default::default()
            }),
            _ => Err(laravel::abort_with(
                500,
                "Oxwire with() must return a view-data object",
            )),
        }
    }
}

/// The current request and the mounted page's URL.
///
/// ```
/// fn page(cx: &oxwire::Cx) -> &str { cx.page_url() }
/// ```
pub struct Cx {
    request: Request,
    page_url: String,
    mount_query: std::sync::OnceLock<Props>,
    raw_mount_query: std::sync::OnceLock<std::collections::BTreeMap<String, String>>,
    pub(crate) effects: crate::Effects,
    pub(crate) max_download_bytes: usize,
    pub(crate) island_mount: bool,
    pub(crate) island_calls: Vec<crate::Island>,
    pub(crate) stream_writer: Option<crate::stream::Writer>,
    pub(crate) skip_render: bool,
    pub(crate) replacement_html: Option<String>,
    pub(crate) disable_history_cache: bool,
    pub(crate) call_renderless: bool,
    pub(crate) render_on_redirect: bool,
    pub(crate) page_mount: bool,
    is_update: bool,
    #[cfg(feature = "testing")]
    pub(crate) failed_rules: crate::ValidationErrors,
    #[cfg(feature = "testing")]
    pub(crate) testing: bool,
    errors: crate::ValidationErrors,
    // Keep Cx Sync (shared by async authorization) while accepting Send-only
    // callbacks. Both storing and taking the callback require exclusive access.
    validator: std::sync::Mutex<Option<crate::validation::ConfigureValidator>>,
    pub(crate) validation_uploads: bool,
    pub(crate) request_budget: Option<std::sync::Arc<crate::page::Budget>>,
    pub(crate) computed_state: crate::computed::ComputedState,
    pub(crate) persisted: Option<crate::PersistedKeys>,
    pub(crate) input_limits: crate::Limits,
    pub(crate) reactive_roots: &'static [&'static str],
    pub(crate) session_instance: String,
    pub(crate) date_timezone: jiff::tz::TimeZone,
    pub(crate) session_owners: std::collections::BTreeMap<String, String>,
    pub(crate) reactive_values: Props,
    updated_value: Option<Value>,
    pub(crate) view_attributes: Props,
    pub(crate) selected_view: Option<RenderView>,
    pub(crate) view_presentation: PagePresentation,
    pub(crate) without_url_pagination: bool,
}

impl Cx {
    #[doc(hidden)]
    pub fn __check_request_limits(&self) -> Result<()> {
        if let Some(budget) = &self.request_budget {
            budget.check_limits()?;
        }
        crate::runtime::check_request_poison()
    }

    pub(crate) fn new(request: Request, page_url: String, is_update: bool) -> Self {
        Self {
            #[cfg(feature = "testing")]
            testing: request.extension::<crate::test::Probe>().is_some(),
            #[cfg(feature = "testing")]
            failed_rules: Default::default(),
            request,
            page_url,
            is_update,
            mount_query: Default::default(),
            raw_mount_query: Default::default(),
            effects: Default::default(),
            max_download_bytes: 0,
            island_mount: false,
            island_calls: Vec::new(),
            stream_writer: None,
            skip_render: false,
            replacement_html: None,
            disable_history_cache: true,
            call_renderless: false,
            render_on_redirect: false,
            page_mount: false,
            errors: Default::default(),
            validator: Default::default(),
            validation_uploads: false,
            request_budget: None,
            computed_state: Default::default(),
            persisted: None,
            input_limits: crate::Limits::default(),
            reactive_roots: &[],
            session_instance: String::new(),
            date_timezone: jiff::tz::TimeZone::UTC,
            session_owners: Default::default(),
            reactive_values: Props::new(),
            updated_value: None,
            view_attributes: Props::new(),
            selected_view: None,
            view_presentation: Default::default(),
            without_url_pagination: false,
        }
    }

    /// The incoming hook value during the updated lifecycle event.
    ///
    /// This is the same projection passed to `updating`, not a fresh read of
    /// the property after assignment. Outside that event it is absent.
    ///
    /// ```
    /// fn received(cx: &oxwire::Cx) -> Option<&serde_json::Value> {
    ///     cx.updated_value()
    /// }
    /// ```
    pub fn updated_value(&self) -> Option<&Value> {
        self.updated_value.as_ref()
    }

    /// Choose a view for the next component render, typically from `with()`.
    ///
    /// The selection is render-local. It does not change the component's name,
    /// signed state or action table.
    ///
    /// ```
    /// # fn select(cx: &mut oxwire::Cx, compact: bool) {
    /// if compact {
    ///     cx.select_view(oxwire::RenderView::named("inbox.compact"));
    /// }
    /// # }
    /// ```
    pub fn select_view(&mut self, view: RenderView) {
        self.selected_view = Some(view);
    }

    fn mount_referer(&self) -> Option<axum::http::Uri> {
        self.request.header(laravel::http::header::REFERER)?.parse().ok()
    }

    pub(crate) fn mount_query(&self) -> &Props {
        self.mount_query.get_or_init(|| {
            if self.is_update {
                self.mount_referer()
                    .as_ref()
                    .map(|uri| crate::url::component_query(uri, false, &self.input_limits))
                    .unwrap_or_default()
            } else {
                crate::url::component_query(self.request.uri(), true, &self.input_limits)
            }
        })
    }

    pub(crate) fn raw_mount_query(&self, key: &str) -> Option<&str> {
        self.raw_mount_query
            .get_or_init(|| {
                if self.is_update {
                    self.mount_referer()
                        .as_ref()
                        .map(|uri| crate::url::literal_query(uri, &self.input_limits))
                        .unwrap_or_default()
                } else {
                    crate::url::literal_query(self.request.uri(), &self.input_limits)
                }
            })
            .get(key)
            .map(String::as_str)
    }

    pub(crate) fn url(&mut self, field: &str, value: Value) {
        let urls = self
            .effects
            .extra
            .entry("url")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(urls) = urls {
            urls.insert(field.to_owned(), value);
        }
    }

    pub(crate) fn effects(&self) -> &crate::Effects {
        &self.effects
    }

    /// Queue a browser event, optionally with a payload and a target.
    ///
    /// ```
    /// # fn save(cx: &mut oxwire::Cx) {
    /// cx.dispatch("saved").to_self();
    /// # }
    /// ```
    pub fn dispatch(&mut self, name: impl Into<String>) -> crate::Dispatch<'_> {
        crate::Dispatch {
            effects: &mut self.effects,
            event: Map::from_iter([
                ("name".into(), Value::String(name.into())),
                ("params".into(), Value::Array(Vec::new())),
            ]),
        }
    }

    /// Redirect the current page. Call `.navigate()` to use Livewire navigation on updates.
    ///
    /// ```
    /// # fn save(cx: &mut oxwire::Cx) {
    /// cx.redirect("/done");
    /// # }
    /// ```
    pub fn redirect(&mut self, url: impl Into<String>) -> crate::Redirect<'_> {
        self.effects.redirect = Some(url.into());
        if !self.render_on_redirect {
            self.skip_render();
        }
        crate::Redirect(&mut self.effects)
    }

    /// Redirect to the registered page route for a component.
    ///
    /// ```
    /// # #[oxwire::component]
    /// # #[derive(serde::Serialize, serde::Deserialize, Default)]
    /// # struct Dashboard {}
    /// # fn save(cx: &mut oxwire::Cx) -> oxwire::Result<()> {
    /// cx.redirect_page::<Dashboard>(())?.navigate();
    /// # Ok(())
    /// # }
    /// ```
    pub fn redirect_page<T: Component + 'static>(
        &mut self,
        params: impl laravel::url::RouteParams,
    ) -> Result<crate::Redirect<'_>> {
        let url = laravel::url::route(crate::page::<T>().handler(), params)?;
        Ok(self.redirect(url))
    }

    /// Omit the HTML effect and keep the component's existing children.
    ///
    /// ```
    /// # fn save(cx: &mut oxwire::Cx) {
    /// cx.skip_render();
    /// # }
    /// ```
    pub fn skip_render(&mut self) {
        self.skip_render = true;
        self.replacement_html = None;
    }

    /// Skip the view and send a server-authored replacement root instead.
    ///
    /// ```
    /// # fn save(cx: &mut oxwire::Cx) {
    /// cx.skip_render_with_html("<article>Saved</article>");
    /// # }
    /// ```
    pub fn skip_render_with_html(&mut self, html: impl Into<String>) {
        self.skip_render = true;
        self.replacement_html = Some(html.into());
    }

    /// Suppress Oxwire's history-cache headers on the current response.
    /// This does not override headers added by the application.
    ///
    /// ```
    /// # fn public_page(cx: &mut oxwire::Cx) {
    /// cx.enable_back_button_cache();
    /// # }
    /// ```
    pub fn enable_back_button_cache(&mut self) {
        self.disable_history_cache = false;
    }

    /// Mark the current response as unsafe to cache for back navigation.
    ///
    /// ```
    /// # fn account_page(cx: &mut oxwire::Cx) {
    /// cx.disable_back_button_cache();
    /// # }
    /// ```
    pub fn disable_back_button_cache(&mut self) {
        self.disable_history_cache = true;
    }

    /// Authorize an ability against the current request with typed arguments.
    ///
    /// ```
    /// async fn check<U: laravel::auth::Authenticatable>(cx: &oxwire::Cx) -> oxwire::Result<()> {
    ///     fn permitted<U>(_: &U, id: u64) -> bool { id > 0 }
    ///     cx.authorize(permitted::<U>, 12).await
    /// }
    /// ```
    pub async fn authorize<U: laravel::auth::Authenticatable, Args: Send, M>(
        &self,
        ability: impl laravel::auth::Ability<U, Args, M>,
        args: Args,
    ) -> Result<()> {
        self.request.authorize(ability, args).await
    }

    /// Evaluate a server-authored JavaScript expression on the client.
    ///
    /// ```
    /// # fn save(cx: &mut oxwire::Cx) {
    /// cx.js("$wire.$refresh()");
    /// # }
    /// ```
    pub fn js(&mut self, expression: impl Into<String>) {
        self.js_with(expression, Value::Array(Vec::new()));
    }

    /// Evaluate JavaScript with separate JSON arguments rather than interpolating values into code.
    ///
    /// ```
    /// # fn save(cx: &mut oxwire::Cx) {
    /// cx.js_with("notify", serde_json::json!(["saved"]));
    /// # }
    /// ```
    pub fn js_with(&mut self, expression: impl Into<String>, params: Value) {
        // Livewire v4.4.11, SupportJsEvaluation (MIT).
        let js = self
            .effects
            .extra
            .entry("xjs")
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(entries) = js {
            entries.push(serde_json::json!({"expression": expression.into(), "params": params}));
        }
    }

    /// Select a view transition type.
    ///
    /// ```
    /// # fn next(cx: &mut oxwire::Cx) {
    /// cx.transition("forward");
    /// # }
    /// ```
    pub fn transition(&mut self, kind: impl Into<String>) {
        let kind = kind.into();
        if !kind.is_empty() {
            self.transition_option("type", Value::String(kind));
        }
    }

    /// Disable the view transition for this update.
    ///
    /// ```
    /// # fn next(cx: &mut oxwire::Cx) {
    /// cx.skip_transition();
    /// # }
    /// ```
    pub fn skip_transition(&mut self) {
        self.transition_option("skip", Value::Bool(true));
    }

    fn transition_option(&mut self, key: &str, value: Value) {
        // Livewire v4.4.11, SupportTransitions (MIT).
        let transition = self
            .effects
            .extra
            .entry("transition")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(options) = transition {
            options.insert(key.into(), value);
        }
    }

    pub(crate) fn take_errors(&mut self) -> crate::ValidationErrors {
        std::mem::take(&mut self.errors)
    }

    pub(crate) fn put_errors(&mut self, errors: crate::ValidationErrors) {
        self.errors = errors;
    }

    /// Validate every declared field in a component or form.
    ///
    /// ```
    /// # #[derive(serde::Serialize, oxwire::Rules)]
    /// # struct Profile { #[rules(required)] title: String }
    /// async fn save(cx: &mut oxwire::Cx, profile: &Profile) -> oxwire::Result<()> {
    ///     cx.validate(profile).await.map(|_| ())
    /// }
    /// ```
    pub fn validate<'a, T: crate::Rules>(&'a mut self, state: &'a T) -> crate::Validate<'a> {
        crate::Validate::new(self, state, None)
    }

    /// Check only a named field, with cross-field lookups against the entire form.
    ///
    /// ```
    /// # #[derive(serde::Serialize, oxwire::Rules)]
    /// # struct Profile { #[rules(required)] title: String }
    /// async fn check(cx: &mut oxwire::Cx, profile: &Profile) -> oxwire::Result<()> {
    ///     cx.validate_only("title", profile).prefix("profile").await.map(|_| ())
    /// }
    /// ```
    pub fn validate_only<'a, T: crate::Rules>(
        &'a mut self,
        field: &str,
        state: &'a T,
    ) -> crate::Validate<'a> {
        crate::Validate::new(self, state, Some(field))
    }

    /// Run explicit typed rules instead of this state's default rules.
    ///
    /// ```
    /// # #[derive(serde::Serialize, oxwire::Rules)] struct Input { title: String }
    /// # async fn save(cx: &mut oxwire::Cx, input: &Input) -> oxwire::Result<()> {
    /// let rules = oxwire::ValidationRules::new().field("title", [("required", oxwire::Rule::required())]);
    /// let valid = cx.validate_with(input, rules).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn validate_with<'a, T: crate::Rules>(
        &'a mut self,
        state: &'a T,
        rules: crate::ValidationRules,
    ) -> crate::Validate<'a> {
        crate::Validate::explicit(self, state, None, rules)
    }

    /// Check only a named path against explicitly supplied rules.
    ///
    /// ```
    /// # #[derive(serde::Serialize, oxwire::Rules)] struct Input { title: String }
    /// # async fn check(cx: &mut oxwire::Cx, input: &Input, rules: oxwire::ValidationRules) -> oxwire::Result<()> {
    /// let valid = cx.validate_only_with("title", input, rules).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn validate_only_with<'a, T: crate::Rules>(
        &'a mut self,
        field: &str,
        state: &'a T,
        rules: crate::ValidationRules,
    ) -> crate::Validate<'a> {
        crate::Validate::explicit(self, state, Some(field), rules)
    }

    /// Customize the next validator used by this component. The callback is consumed once.
    ///
    /// ```
    /// # fn configure(cx: &mut oxwire::Cx) {
    /// cx.with_validator(|validator| validator.after(|_, _| {}));
    /// # }
    /// ```
    pub fn with_validator(
        &mut self,
        configure: impl FnOnce(&mut crate::Validator) + Send + 'static,
    ) -> &mut Self {
        self.validator = std::sync::Mutex::new(Some(Box::new(configure)));
        self
    }

    pub(crate) fn take_validator(&mut self) -> Option<crate::validation::ConfigureValidator> {
        self.validator
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// Add a message to the component's next snapshot and rendered error bag.
    ///
    /// ```
    /// # fn save(cx: &mut oxwire::Cx) {
    /// cx.add_error("title", "That title is already in use.");
    /// # }
    /// ```
    pub fn add_error(&mut self, field: impl Into<String>, message: impl Into<String>) {
        let messages = self.errors.entry(field.into()).or_default();
        let message = message.into();
        if !messages.contains(&message) {
            messages.push(message);
        }
    }

    pub(crate) fn validation_messages(&mut self, field: String) -> &mut Vec<String> {
        self.errors.entry(field).or_default()
    }

    /// Clear the component's validation error bag.
    ///
    /// ```
    /// # fn clear(cx: &mut oxwire::Cx) {
    /// cx.reset_validation();
    /// # }
    /// ```
    pub fn reset_validation(&mut self) {
        self.reset_error_bag(&[]);
    }

    /// Clear only the supplied error keys or wildcard patterns. An empty
    /// slice clears the entire bag.
    ///
    /// ```
    /// # fn clear(cx: &mut oxwire::Cx) {
    /// cx.reset_error_bag(&["form.title", "lines.*.quantity"]);
    /// # }
    /// ```
    pub fn reset_error_bag(&mut self, fields: &[&str]) {
        let keep = |name: &String, _: &mut Vec<String>| {
            !fields.is_empty()
                && !fields
                    .iter()
                    .any(|field| crate::validation::matches_error(field, name))
        };
        self.errors.retain(keep);
        #[cfg(feature = "testing")]
        self.failed_rules.retain(keep);
    }

    /// Clear validation messages for exact fields or wildcard patterns.
    ///
    /// ```
    /// # fn clear(cx: &mut oxwire::Cx) {
    /// cx.reset_validation_fields(&["form.title"]);
    /// # }
    /// ```
    pub fn reset_validation_fields(&mut self, fields: &[&str]) {
        self.reset_error_bag(fields);
    }

    /// Inspect the current validation errors, including errors scoped to form fields.
    ///
    /// ```
    /// # fn has_errors(cx: &oxwire::Cx) -> bool {
    /// cx.get_error_bag().contains_key("form.title")
    /// # }
    /// ```
    pub fn get_error_bag(&self) -> &crate::ValidationErrors {
        &self.errors
    }

    /// Read the component's current validation errors.
    ///
    /// ```
    /// # fn has_errors(cx: &oxwire::Cx) -> bool {
    /// !cx.errors().is_empty()
    /// # }
    /// ```
    pub fn errors(&self) -> &crate::ValidationErrors {
        self.get_error_bag()
    }

    /// Replace the entire validation error bag.
    ///
    /// ```
    /// # fn replace(cx: &mut oxwire::Cx) {
    /// cx.set_error_bag([("title".into(), vec!["Required".into()])].into());
    /// # }
    /// ```
    pub fn set_error_bag(&mut self, bag: crate::ValidationErrors) {
        self.reset_validation();
        for (field, messages) in bag {
            for message in messages {
                self.add_error(field.clone(), message);
            }
        }
    }

    /// Validate component and form rules together, returning only validated values.
    ///
    /// ```
    /// # async fn save<T: oxwire::Component>(cx: &mut oxwire::Cx, state: &T) -> oxwire::Result<()> {
    /// let validated = cx.validate_component(state).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn validate_component<'a, T: Component>(&'a mut self, state: &'a T) -> crate::Validate<'a> {
        crate::Validate::component(self, state, None)
    }

    /// Validate one component path, including a path scoped to a form.
    ///
    /// ```
    /// # async fn check<T: oxwire::Component>(cx: &mut oxwire::Cx, state: &T) -> oxwire::Result<()> {
    /// cx.validate_component_only("profile.city", state).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn validate_component_only<'a, T: Component>(
        &'a mut self,
        field: &str,
        state: &'a T,
    ) -> crate::Validate<'a> {
        crate::Validate::component(self, state, Some(field))
    }

    pub(crate) fn restore_errors(&mut self, errors: &Value) {
        self.errors = serde_json::from_value(errors.clone()).unwrap_or_default();
    }

    pub(crate) fn snapshot_errors(&self, fields: &[oxwire_core::__private::Field]) -> Result<Value> {
        let errors = self
            .errors
            .iter()
            .filter(|(name, _)| {
                let root = name.split('.').next().unwrap_or_default();
                fields.iter().any(|field| field.name == root)
            })
            .collect::<indexmap::IndexMap<_, _>>();
        if errors.is_empty() {
            Ok(Value::Array(Vec::new()))
        } else {
            action_value(errors)
        }
    }

    /// The original page URL without its query string, e.g. `https://app.test/counter`.
    ///
    /// ```
    /// # fn origin(cx: &oxwire::Cx) -> &str {
    /// cx.page_url()
    /// # }
    /// ```
    pub fn page_url(&self) -> &str {
        &self.page_url
    }

    /// The web session of the current request, if one is active.
    ///
    /// ```
    /// # fn example(cx: &oxwire::Cx) {
    /// let has_session = cx.session().is_some();
    /// # }
    /// ```
    pub fn session(&self) -> Option<Session> {
        self.request.extension::<Session>().cloned()
    }

    pub(crate) fn request(&self) -> &Request {
        &self.request
    }

    pub(crate) fn bind_mount_route(&mut self, route: laravel::routing::CurrentRoute) {
        let request = std::mem::replace(
            &mut self.request,
            Request::from_http(axum::http::Request::new(Body::empty())),
        );
        let mut http = request.into_http();
        http.extensions_mut().insert(route);
        self.request = Request::from_http(http);
    }

    pub(crate) fn is_update(&self) -> bool {
        self.is_update
    }

    #[doc(hidden)]
    pub fn page_parameter<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        if self.page_mount && self.request.route(name).is_some() {
            self.route_arg(name).map(Some)
        } else {
            Ok(None)
        }
    }

    #[doc(hidden)]
    pub fn route_arg<T: DeserializeOwned>(&self, name: &str) -> Result<T> {
        self.request.route_as(name)
    }

    #[doc(hidden)]
    pub async fn route_model<T: laravel::routing::RouteModel>(&mut self, name: &str) -> Result<T> {
        self.request.model(name).await
    }

    #[doc(hidden)]
    pub fn renderless_call(&mut self) {
        self.call_renderless = true;
    }

    /// Run a request-parts extractor against the current request. On updates this
    /// sees the update endpoint, not the original page's route parameters.
    ///
    /// ```
    /// async fn read(cx: &mut oxwire::Cx) -> oxwire::Result<laravel::session::Session> {
    ///     cx.extract().await
    /// }
    /// ```
    pub async fn extract<T: FromRequestParts<()>>(&mut self) -> Result<T> {
        let request = std::mem::replace(
            &mut self.request,
            Request::from_http(axum::http::Request::new(Body::empty())),
        );
        let (mut parts, body) = request.into_http().into_parts();
        let result = T::from_request_parts(&mut parts, &()).await;
        self.request = Request::from_http(axum::http::Request::from_parts(parts, body));
        result.map_err(|rejection| laravel::abort(rejection.into_response().status()))
    }
}

/// A component registered by [`crate::component`].
///
/// ```
/// use oxwire::{Component, Paginators};
///
/// #[oxwire::component(
///     view = "reports::summary", release = "2", layout = "layouts::admin",
///     title = "Reports", isolate, lazy, without_url_pagination
/// )]
/// #[derive(serde::Serialize, serde::Deserialize, Default)]
/// struct ReportSummary {
///     #[reactive]
///     total: u32,
///     #[modelable]
///     filter: String,
///     paginators: Paginators,
/// }
///
/// #[oxwire::actions]
/// impl ReportSummary {
///     fn mount(&mut self, filter: String) { self.filter = filter; }
///     fn placeholder() -> &'static str { "<div>Loading reports</div>" }
/// }
///
/// assert_eq!(ReportSummary::NAME, "report-summary");
/// assert_eq!(ReportSummary::VIEW, Some("reports::summary"));
/// assert_eq!(ReportSummary::TEMPLATE, None);
/// assert_eq!(ReportSummary::RELEASE, "2");
/// assert_eq!(ReportSummary::LAYOUT, Some("layouts::admin"));
/// assert_eq!(ReportSummary::TITLE, Some("Reports"));
/// assert!(ReportSummary::ISOLATE && ReportSummary::LAZY && ReportSummary::WITHOUT_URL_PAGINATION);
/// assert_eq!(ReportSummary::REACTIVE, &["total"]);
/// assert_eq!(ReportSummary::MODELABLE, Some("filter"));
/// assert!(ReportSummary::mount_args().contains(&"filter"));
/// assert_eq!(<ReportSummary as Component>::placeholder(), "<div>Loading reports</div>");
///
/// let mut report = ReportSummary::default();
/// assert!(report.paginators().is_some());
/// report.set_composition_prop("total", serde_json::json!(4))?;
/// assert_eq!(report.total, 4);
/// # Ok::<(), laravel::Error>(())
/// ```
pub trait Component: Wire + Default + Send + 'static {
    /// The registry name that appears on the wire, e.g. `counter`.
    const NAME: &'static str;
    /// Optional explicit Blade view name, e.g. `widgets.counter`.
    const VIEW: Option<&'static str> = None;
    /// Optional inline Blade template, e.g. `<div>{{ count }}</div>`.
    const TEMPLATE: Option<&'static str> = None;
    /// Per-component release suffix, for example `"2"` for a new state shape.
    const RELEASE: &'static str = "1";

    /// Isolate the component's updates from request bundles.
    const ISOLATE: bool = false;
    /// Optional full-page layout view, e.g. `layouts.app`.
    const LAYOUT: Option<&'static str> = None;
    /// Optional full-page document title.
    const TITLE: Option<&'static str> = None;
    /// Disable history synchronization for every paginator on this component.
    const WITHOUT_URL_PAGINATION: bool = false;

    /// Borrow the component's `paginators` field if it declares one.
    fn paginators(&self) -> Option<&crate::Paginators> {
        None
    }

    /// Wait for viewport intersection before mounting this component.
    const LAZY: bool = false;

    /// Argument names accepted by the user mount method.
    fn mount_args() -> &'static [&'static str] {
        &[]
    }

    /// One-element HTML skeleton for deferred and lazy mounts.
    fn placeholder() -> &'static str {
        "<div></div>"
    }

    #[doc(hidden)]
    fn __has_placeholder() -> bool {
        false
    }

    /// Initialize view properties from authenticated mount parameters.
    /// The component macro implements this without running mount hooks.
    ///
    /// ```
    /// fn restore<T: oxwire::Component>(
    ///     component: &mut T,
    ///     cx: &oxwire::Cx,
    ///     mount_props: &serde_json::Map<String, serde_json::Value>,
    /// ) -> oxwire::Result<()> {
    ///     component.apply_mount_props(cx, mount_props)
    /// }
    /// ```
    fn apply_mount_props(&mut self, _: &Cx, _: &Props) -> Result<()> {
        Ok(())
    }

    /// State fields supplied by the rendered parent, e.g. `&["total"]`.
    const REACTIVE: &'static [&'static str] = &[];
    /// State field declared as the target of an outer `wire:model`, e.g. `Some("value")`.
    const MODELABLE: Option<&'static str> = None;

    /// Assign a field declared for parent-to-child composition.
    /// The component macro implements this for declared fields only.
    fn set_composition_prop(&mut self, _: &str, _: Value) -> Result<()> {
        Err(protocol(Error::Child))
    }

    #[doc(hidden)]
    fn __validation_plans(
        &self,
        _: Option<&str>,
        _: &Props,
    ) -> Result<Vec<(String, crate::validation::ValidationPlan)>> {
        Ok(Vec::new())
    }

    #[doc(hidden)]
    fn __methods() -> &'static [MethodSpec] {
        &[]
    }

    #[doc(hidden)]
    fn __listeners() -> &'static [(&'static str, Action<Self>)] {
        &[]
    }

    #[doc(hidden)]
    fn __dynamic_listeners(&self) -> Vec<(String, &'static str)> {
        Vec::new()
    }

    #[doc(hidden)]
    fn __client_js_names() -> &'static [&'static str] {
        &[]
    }

    #[doc(hidden)]
    fn __client_js(&mut self) -> Result<Props> {
        Ok(Props::new())
    }

    #[doc(hidden)]
    fn __mount<'a>(&'a mut self, cx: &'a mut Cx, props: &'a mut Props) -> ActionFuture<'a>;

    #[doc(hidden)]
    fn __hook<'a>(&'a mut self, _: Lifecycle<'a>, _: &'a mut Cx) -> HookFuture<'a> {
        Box::pin(async { Ok(()) })
    }

    #[doc(hidden)]
    fn __exception(&mut self, _: &laravel::Error, _: &mut Cx) -> Handled {
        Handled::No
    }

    #[doc(hidden)]
    fn __before_action(&mut self, _method: &str, _cx: &mut Cx) -> Result<Option<Value>> {
        Ok(None)
    }

    #[doc(hidden)]
    fn __with<'a>(&'a mut self, _: &'a mut Cx) -> ActionFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
    }

    #[doc(hidden)]
    fn __with_view_data<'a>(&'a mut self, cx: &'a mut Cx) -> ViewDataFuture<'a> {
        Box::pin(async { self.__with(cx).await?.into_component_view_data() })
    }

    #[doc(hidden)]
    fn __session_declarations() -> &'static [(&'static str, Option<&'static str>)] {
        &[]
    }

    #[doc(hidden)]
    fn __computed() -> &'static [(crate::__adapter::ComputedSpec, crate::__adapter::Compute<Self>)] {
        &[]
    }

    #[doc(hidden)]
    fn __dispatch<'a>(&'a mut self, cx: &'a mut Cx, call: Call) -> ActionFuture<'a>;
}

/// Owned mount properties.
pub type Props = Map<String, Value>;

/// A boxed component invocation borrowing state and request context.
pub type ActionFuture<'a> = Pin<Box<dyn Future<Output = Result<Value>> + Send + 'a>>;

/// A boxed callback for a lifecycle phase.
pub type HookFuture<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

/// A statically declared action shim.
pub type Action<T> = for<'a> fn(&'a mut T, &'a mut Cx, CallParams) -> ActionFuture<'a>;

#[doc(hidden)]
pub type ClientJs<T> = fn(&mut T) -> String;

#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct MethodSpec {
    pub name: &'static str,
    pub asynchronous: bool,
    pub json: bool,
}

#[derive(Debug)]
pub(crate) struct Denied;

impl std::fmt::Display for Denied {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Oxwire action authorization denied")
    }
}

impl std::error::Error for Denied {}

#[doc(hidden)]
pub fn unknown_action() -> laravel::Error {
    laravel::abort(if laravel::config().app.debug { 500 } else { 419 })
}

#[doc(hidden)]
pub fn denied() -> laravel::Error {
    laravel::Error::new(403, Denied)
}

#[doc(hidden)]
pub fn authorize_decision(decision: impl laravel::auth::Decision) -> Result<()> {
    match decision.into_access() {
        Ok(access) => access.authorize().map_err(|error| {
            if error.status() == axum::http::StatusCode::FORBIDDEN {
                denied()
            } else {
                error
            }
        }),
        Err(error) if error.status() == axum::http::StatusCode::FORBIDDEN => Err(denied()),
        Err(error) => Err(error),
    }
}

/// Allows a component without an actions block (or without a mount method).
pub trait Defaults: Sized + 'static {
    /// No computed properties without an actions block.
    const __OXWIRE_COMPUTED: &'static [(crate::__adapter::ComputedSpec, crate::__adapter::Compute<Self>)] =
        &[];

    /// No client actions without an actions block.
    const __OXWIRE_JS_NAMES: &'static [&'static str] = &[];

    /// No actions or event listeners without an actions block.
    const __OXWIRE_METHODS: &'static [MethodSpec] = &[];
    /// No event listeners without an actions block.
    const __OXWIRE_LISTENERS: &'static [(&'static str, Action<Self>)] = &[];

    /// No runtime listeners without a listener provider.
    fn __oxwire_dynamic_listeners(&self) -> Vec<(String, &'static str)> {
        Vec::new()
    }

    /// No client-side methods without an actions block.
    fn __oxwire_client_js(&mut self) -> Result<Props> {
        Ok(Props::new())
    }

    /// Argument names accepted without a declared mount method.
    const __OXWIRE_MOUNT_ARGS: &'static [&'static str] = &[];

    /// Default lazy markup when no placeholder is declared.
    fn __oxwire_placeholder() -> &'static str {
        "<div></div>"
    }

    /// Whether a generated component declares a placeholder.
    const __OXWIRE_HAS_PLACEHOLDER: bool = false;

    /// Default mount when the component does not declare one.
    fn __oxwire_mount<'a>(&'a mut self, _: &'a mut Cx, _: &'a mut Props) -> ActionFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
    }

    /// No attributed lifecycle hooks.
    fn __oxwire_property_hooks<'a>(&'a mut self, _: Lifecycle<'a>, _: &'a mut Cx) -> HookFuture<'a> {
        Box::pin(async { Ok(()) })
    }

    /// No additional async view data.
    fn __oxwire_with<'a>(&'a mut self, _: &'a mut Cx) -> ViewDataFuture<'a> {
        Box::pin(async { Ok(ComponentViewData::default()) })
    }

    /// Reject calls when the component has no actions.
    fn __oxwire_dispatch<'a>(&'a mut self, _: &'a mut Cx, _: Call) -> ActionFuture<'a> {
        Box::pin(async { Err(unknown_action()) })
    }
}
impl<T: Component> Defaults for T {}

#[derive(Debug)]
pub(crate) struct InvalidArguments;

impl std::fmt::Display for InvalidArguments {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Page Expired")
    }
}

impl std::error::Error for InvalidArguments {}

impl InvalidArguments {
    fn error() -> laravel::Error {
        laravel::Error::new(Error::Snapshot.status(), Self)
    }
}

/// An invocation’s positional or named argument binder.
pub struct Arguments {
    values: CallParams,
    index: usize,
    models: crate::model::Batches,
    uploads: Option<crate::upload::ResolvedArguments>,
}

impl Arguments {
    /// Begin binding the client arguments.
    pub fn new(values: CallParams) -> Self {
        Self {
            values,
            index: 0,
            models: Default::default(),
            uploads: None,
        }
    }

    /// Begin binding action arguments, resolving signed temporary file references.
    #[doc(hidden)]
    pub async fn for_action(cx: &Cx, values: CallParams) -> Result<Self> {
        let mut arguments = Self::new(values);
        if cx.validation_uploads {
            arguments.uploads =
                Some(Box::pin(crate::upload::resolve_arguments(cx, &arguments.values)).await?);
        }
        Ok(arguments)
    }

    /// Decode the next argument into its declared type.
    pub fn take<T: DeserializeOwned>(&mut self, name: &str, optional: bool) -> Result<T> {
        let value = match &mut self.values {
            CallParams::Positional(values) => values.get_mut(self.index).map(std::mem::take),
            CallParams::Named(values) => values.shift_remove(name),
        };
        self.index += 1;
        let value = match value {
            Some(value) => value,
            None if optional => Value::Null,
            None => return Err(InvalidArguments::error()),
        };
        let decode = || oxwire_core::__private::decode_argument(value);
        let decoded = match &self.uploads {
            Some(uploads) => uploads.decode(decode),
            None => decode(),
        };
        decoded.map_err(|_| InvalidArguments::error())
    }

    /// Reject extra positional or named arguments.
    pub fn finish(self) -> Result<()> {
        self.check_finished()
    }

    fn finish_local(self) -> Result<()> {
        self.check_finished()?;
        if !self.models.is_empty() {
            return Err(laravel::abort_with(
                500,
                "Oxwire actions that load model arguments require Send parameters",
            ));
        }
        Ok(())
    }

    fn check_finished(&self) -> Result<()> {
        let extra = match &self.values {
            CallParams::Positional(values) => values.len() > self.index,
            CallParams::Named(values) => !values.is_empty(),
        };
        if extra {
            Err(InvalidArguments::error())
        } else {
            Ok(())
        }
    }

    /// Validate the complete call before invoking any model loader.
    pub async fn resolve(self) -> Result<()> {
        self.check_finished()?;
        self.models.restore().await
    }
}

/// Invoke a synchronous action after checking its decoded arguments.
pub struct BoundArguments<T>(pub T);

impl<T: Send> BoundArguments<T> {
    /// Resolve queued models before invoking an action with sendable arguments.
    pub async fn invoke<R>(self, args: Arguments, call: impl FnOnce(T) -> Result<R> + Send) -> Result<R> {
        args.resolve().await?;
        call(self.0)
    }
}

/// Keep thread-local values out of the action future when no model needs loading.
pub trait InvokeLocal<T> {
    /// Invoke synchronously and carry only the prepared result into the future.
    fn invoke<R>(self, args: Arguments, call: impl FnOnce(T) -> Result<R>) -> std::future::Ready<Result<R>>;
}

impl<T> InvokeLocal<T> for BoundArguments<T> {
    fn invoke<R>(self, args: Arguments, call: impl FnOnce(T) -> Result<R>) -> std::future::Ready<Result<R>> {
        std::future::ready(args.finish_local().and_then(|()| call(self.0)))
    }
}

/// Select typed model binding without interpreting type names in the macro.
pub struct Argument<T>(std::marker::PhantomData<T>);

impl<T> Argument<T> {
    /// A marker for the action parameter type.
    pub const TYPE: Self = Self(std::marker::PhantomData);
}

/// Fallback binding for ordinary deserializable parameters.
pub trait DecodeArgument<T> {
    /// Decode the positional or named argument without loading a model.
    fn decode(self, args: &mut Arguments, name: &str, optional: bool) -> Result<T>;
}

impl<T: DeserializeOwned> DecodeArgument<T> for Argument<T> {
    fn decode(self, args: &mut Arguments, name: &str, optional: bool) -> Result<T> {
        args.take(name, optional)
    }
}

impl<T: crate::WireModel> Argument<crate::Model<T>> {
    /// Bind a required key and queue its loader.
    pub fn decode(self, args: &mut Arguments, name: &str, _: bool) -> Result<crate::Model<T>> {
        let key = args.take::<T::Key>(name, false)?;
        Ok(crate::Model::action_argument(key, &mut args.models))
    }
}

impl<T: crate::WireModel> Argument<Option<crate::Model<T>>> {
    /// Queue the loader when a non-null key was supplied.
    pub fn decode(self, args: &mut Arguments, name: &str, _: bool) -> Result<Option<crate::Model<T>>> {
        let key = args.take::<Option<T::Key>>(name, true)?;
        Ok(key.map(|key| crate::Model::action_argument(key, &mut args.models)))
    }
}

/// Decode a named mount parameter, accepting its kebab-case spelling.
pub fn mount_arg<T: DeserializeOwned>(
    props: &mut Props,
    name: &str,
    kebab: &str,
    optional: bool,
) -> Result<T> {
    let value = match props.shift_remove(kebab).or_else(|| props.shift_remove(name)) {
        Some(value) => value,
        None if optional => Value::Null,
        None => {
            return Err(laravel::abort_with(
                500,
                format!("missing Oxwire mount prop {name}"),
            ));
        }
    };
    prop(name, value)
}

/// Convert an owned Blade prop to its declared type.
pub fn prop<T: DeserializeOwned>(name: &str, value: Value) -> Result<T> {
    serde_json::from_value(value)
        .map_err(|_| laravel::abort_with(500, format!("invalid Oxwire mount prop {name}")))
}

/// Serialize an action’s return value before its borrows end.
pub fn action_value(value: impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|_| protocol(Error::Dehydrate))
}

/// Map a protocol error to a framework error without exposing state.
pub fn protocol(error: Error) -> laravel::Error {
    if matches!(
        error,
        Error::Limit | Error::CallLimit | Error::ComponentLimit | Error::Path(crate::PathError::Depth)
    ) {
        crate::runtime::poison_request();
    }
    if matches!(
        error,
        Error::RootElement | Error::RootMarkup { .. } | Error::Attribute
    ) {
        tracing::error!(%error, "Oxwire could not inject component root attributes");
    }
    laravel::abort(error.status())
}

/// Split a `__dispatch` call into the event name and the listener's arguments.
pub(crate) fn event_params(params: CallParams) -> Result<(String, CallParams)> {
    // Livewire v4.4.11, SupportEvents::call (MIT).
    let CallParams::Positional(params) = params else {
        return Err(protocol(Error::Malformed));
    };
    let Ok([Value::String(event), params]) = <[Value; 2]>::try_from(params) else {
        return Err(protocol(Error::Malformed));
    };
    let params = match params {
        Value::Array(values) => CallParams::Positional(values),
        Value::Object(values) if values.keys().all(|key| key.parse::<i64>().is_err()) => {
            CallParams::Named(values)
        }
        _ => return Err(protocol(Error::Malformed)),
    };
    Ok((event, params))
}

pub(crate) struct ApprovedWrite {
    pub(crate) hook_value: Value,
    value: Option<Value>,
    collection_owners: Option<Vec<Value>>,
}

// This fingerprint is used only for whole-collection replacements. Named
// fields are stable; an indexed or mapped slot needs a unique row identity.
fn collection_owners<T: Wire>(state: &T, path: &[&str]) -> Option<Vec<Value>> {
    use oxwire_core::__private::Shape;

    let mut owners = Vec::new();
    let mut parent = Shape::invoke(T::shape).unwrapped();
    for (i, segment) in path.iter().enumerate() {
        let child = parent.shape_at(&[segment])?.unwrapped();
        let container = matches!(
            parent,
            Shape::List(_) | Shape::Map(_) | Shape::OrderedMap(_) | Shape::Ordered(_, _)
        );
        if let Shape::Struct { key: Some(key), .. } = child {
            let id = if container {
                let mut ids = state.read_column(&path[..i], key).ok()?;
                let id = ids.shift_remove(*segment)?;
                if ids.values().any(|other| other == &id) {
                    return None;
                }
                id
            } else {
                let mut key_path = path[..=i].to_vec();
                key_path.push(key);
                state.read(&key_path).ok()?
            };
            if !matches!(id, Value::Number(_) | Value::String(_) | Value::Bool(_)) {
                return None;
            }
            owners.push(id);
        } else if container {
            return None;
        }
        parent = child;
    }
    Some(owners)
}

pub(crate) async fn finish_write(
    instance: &mut dyn Instance,
    path: &crate::Path<'_>,
    value: Value,
    cx: &mut Cx,
) -> Result<()> {
    let previous = cx.updated_value.replace(value.clone());
    let result = instance.hook(Lifecycle::Updated(path, &value), cx).await;
    cx.updated_value = previous;
    result
}

pub(crate) trait Instance: Send {
    #[cfg(feature = "testing")]
    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any + Send>;
    fn apply_mount_props(&mut self, cx: &Cx, props: &Props) -> Result<()>;
    fn mount<'a>(&'a mut self, cx: &'a mut Cx, props: &'a mut Props) -> ActionFuture<'a>;
    fn call<'a>(&'a mut self, cx: &'a mut Cx, call: Call) -> ActionFuture<'a>;
    fn set_approved(
        &mut self,
        path: &crate::Path<'_>,
        write: ApprovedWrite,
    ) -> std::result::Result<Value, crate::PathError>;
    fn get(&self, path: &crate::Path<'_>) -> std::result::Result<Value, crate::PathError>;
    fn seed(&mut self, name: &str, value: Value) -> Result<()>;
    fn state(&self) -> Result<Value>;
    fn listener_names(&self) -> Result<Vec<String>>;
    fn client_js(&mut self) -> Result<Props>;
    fn approve_write(
        &self,
        path: &crate::Path<'_>,
        value: Value,
        literal: bool,
        snapshot: &Props,
    ) -> Result<Option<ApprovedWrite>>;
    fn hook<'a>(&'a mut self, phase: Lifecycle<'a>, cx: &'a mut Cx) -> HookFuture<'a>;
    fn wire_properties(&self) -> &'static [oxwire_core::__private::Field];
    fn paginators(&self) -> Option<&crate::Paginators>;
    fn view_data<'a>(&'a mut self, cx: &'a mut Cx, data: Props) -> ViewDataFuture<'a>;
    fn view_fields(&self) -> Result<Props>;
    fn compute(&self, name: &str) -> Result<Value>;
    fn dehydrate(&self) -> Result<Props>;
}

impl<T: Component> Instance for T {
    fn apply_mount_props(&mut self, cx: &Cx, props: &Props) -> Result<()> {
        T::apply_mount_props(self, cx, props)
    }

    #[cfg(feature = "testing")]
    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any + Send> {
        self
    }

    fn mount<'a>(&'a mut self, cx: &'a mut Cx, props: &'a mut Props) -> ActionFuture<'a> {
        Box::pin(async move {
            cx.__check_request_limits()?;
            let result = crate::runtime::callback_gate(self.__mount(cx, props).await);
            cx.__check_request_limits()?;
            result
        })
    }

    fn call<'a>(&'a mut self, cx: &'a mut Cx, call: Call) -> ActionFuture<'a> {
        if call.method == "__dispatch" {
            return Box::pin(async move {
                let (event, params) = event_params(call.params)?;
                let listeners = crate::runtime::user_callback(|| resolved_listeners(self))??;
                let action = listeners
                    .iter()
                    .find(|(name, _)| name == &event)
                    .map(|(_, action)| action)
                    .ok_or_else(|| laravel::abort(500))?;
                match action {
                    Listener::Attributed(action) => {
                        crate::runtime::user_callback_async(async { action(self, cx, params).await }).await?
                    }
                    Listener::Method("$refresh" | "$commit") => Ok(Value::Null),
                    Listener::Method(method)
                        if T::__methods()
                            .iter()
                            .any(|spec| spec.name == *method && !spec.json) =>
                    {
                        self.__dispatch(
                            cx,
                            Call {
                                method: (*method).into(),
                                params,
                                metadata: Default::default(),
                            },
                        )
                        .await
                    }
                    Listener::Method(_) => Err(laravel::abort(500)),
                }
            });
        }
        Box::pin(async move {
            if !T::__methods().iter().any(|method| method.name == call.method)
                && let Some(result) = crate::pagination::call(self, cx, &call).await?
            {
                return Ok(result);
            }
            crate::runtime::callback_gate(Ok(()))?;
            crate::runtime::callback_gate(self.__dispatch(cx, call).await)
        })
    }

    fn listener_names(&self) -> Result<Vec<String>> {
        Ok(crate::runtime::user_callback(|| resolved_listeners(self))??
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }

    fn client_js(&mut self) -> Result<Props> {
        self.__client_js()
    }

    fn set_approved(
        &mut self,
        path: &crate::Path<'_>,
        write: ApprovedWrite,
    ) -> std::result::Result<Value, crate::PathError> {
        let segments = path.segments();
        let edit = if let Some(owners) = write.collection_owners {
            if collection_owners(self, segments).as_ref() != Some(&owners) {
                return Err(crate::PathError::Protected);
            }
            self.edit_after_hook(segments, write.value)?
        } else {
            self.edit(segments, write.value)?
        };
        edit(self);
        Ok(write.hook_value)
    }

    fn get(&self, path: &crate::Path<'_>) -> std::result::Result<Value, crate::PathError> {
        Wire::get(self, path)
    }

    fn seed(&mut self, name: &str, value: Value) -> Result<()> {
        self.set_composition_prop(name, value)
    }

    fn state(&self) -> Result<Value> {
        action_value(self)
    }

    fn approve_write(
        &self,
        path: &crate::Path<'_>,
        value: Value,
        literal: bool,
        snapshot: &Props,
    ) -> Result<Option<ApprovedWrite>> {
        use oxwire_core::__private::{Leaf, Shape, snapshot_synth_at, wire_echo_eq};
        let shape = Shape::invoke(T::shape);
        let target = shape.shape_at(path.segments());
        let remove = !literal && path.segments().len() > 1 && value.as_str() == Some("__rm__");
        if shape.check_path(path.segments()).is_err() {
            if !remove
                && self.read(path.segments()).is_ok_and(|current| {
                    target.map_or_else(
                        || wire_echo_eq(&current, &value),
                        |shape| shape.same_protected_value(&current, &value),
                    )
                })
            {
                return Ok(None);
            }
            return Err(protocol(Error::Snapshot));
        }
        // Check the live merge, but do not retain its edit closure across a hook.
        // Setters re-resolve the same declared path after the hook.
        match self.edit(path.segments(), (!remove).then(|| value.clone())) {
            Ok(_) => {}
            Err(crate::PathError::Value)
                if !remove
                    && target.is_some_and(|shape| matches!(shape.unwrapped(), Shape::Leaf(leaf) if !matches!(leaf, Leaf::Opaque | Leaf::Serde(_) | Leaf::DeferredSerde(_)))) =>
            {
                // A plain scalar type mismatch is an assignment failure.
                // Livewire passes the scalar through updating before PHP
                // rejects the write. Custom synths still decode before it.
            }
            Err(error) => return Err(protocol(error.into())),
        }
        let Some(target) = target.filter(|_| !remove) else {
            return Ok(Some(ApprovedWrite {
                hook_value: value.clone(),
                value: (!remove).then_some(value),
                collection_owners: None,
            }));
        };

        let segments = path.segments();
        if target.without_echoes(value.clone()).is_none()
            && self
                .read(segments)
                .is_ok_and(|current| target.same_echo_layout(&current, &value))
        {
            return Ok(None);
        }

        let hook_value = target
            .hook_value(value.clone(), self, segments)
            .unwrap_or_default();
        let is_new = if let Shape::Struct { key: Some(key), .. } = target.unwrapped() {
            let mut full_path = segments.to_vec();
            full_path.push(key);
            self.read(&full_path).is_err()
        } else {
            false
        };
        let value = target
            .writable_value(value, is_new)
            .ok_or_else(|| protocol(Error::Snapshot))?;
        // Livewire v4.4.11 HandleSynths::hydrateForUpdate (MIT) looks at
        // authenticated metadata before the actual parent's declared type.
        let hook_value = if let Some(encoded) = snapshot_synth_at(snapshot, segments) {
            target.snapshot_enum_hook_argument(hook_value, encoded)
        } else {
            let typed_property = segments.len() == 1
                || shape
                    .shape_at(&segments[..segments.len() - 1])
                    .is_some_and(|mut parent| {
                        while let Shape::Option(inner) = parent {
                            parent = Shape::invoke(inner);
                        }
                        matches!(parent, Shape::Tagged { inner, .. } if matches!(Shape::invoke(inner), Shape::Struct { .. }))
                    })
                    // A Rust Option or missing collection entry need not
                    // contain the object named by the static declaration.
                    && self.read(segments).is_ok();
            if typed_property {
                target.hook_argument(hook_value)
            } else {
                hook_value
            }
        };
        let collection_owners = if target.guards_collection_members() {
            collection_owners(self, segments)
        } else {
            None
        };
        Ok(Some(ApprovedWrite {
            hook_value,
            value: Some(value),
            collection_owners,
        }))
    }

    fn hook<'a>(&'a mut self, phase: Lifecycle<'a>, cx: &'a mut Cx) -> HookFuture<'a> {
        Box::pin(async move {
            cx.__check_request_limits()?;
            let result = crate::runtime::callback_gate(self.__hook(phase, cx).await);
            cx.__check_request_limits()?;
            result
        })
    }

    fn wire_properties(&self) -> &'static [oxwire_core::__private::Field] {
        match oxwire_core::__private::Shape::invoke(T::shape) {
            oxwire_core::__private::Shape::Struct { fields, .. } => fields,
            _ => &[],
        }
    }

    fn view_fields(&self) -> Result<Props> {
        match action_value(self)? {
            Value::Object(data) => Ok(data),
            _ => Err(protocol(Error::Dehydrate)),
        }
    }

    fn paginators(&self) -> Option<&crate::Paginators> {
        T::paginators(self)
    }

    fn view_data<'a>(&'a mut self, cx: &'a mut Cx, fields: Props) -> ViewDataFuture<'a> {
        Box::pin(async move {
            let mut data = ComponentViewData {
                values: fields,
                ..Default::default()
            };
            cx.__check_request_limits()?;
            let result = crate::runtime::callback_gate(self.__with_view_data(cx).await);
            cx.__check_request_limits()?;
            data.extend(result?);
            Ok(data)
        })
    }

    fn compute(&self, name: &str) -> Result<Value> {
        T::__computed()
            .iter()
            .filter(|(spec, _)| spec.name == name)
            .min_by_key(|(spec, _)| spec.legacy)
            .ok_or_else(|| laravel::abort_with(500, "Unknown Oxwire computed property"))
            .and_then(|(_, compute)| crate::runtime::user_callback(|| compute(self))?)
    }

    fn dehydrate(&self) -> Result<Props> {
        crate::dehydrate(self).map_err(protocol)
    }
}

/// Record the initial reactive values before mount hooks. Generated by
/// `#[oxwire::component]` using its declared reactive fields.
pub fn capture_reactive<T: Component>(state: &T, cx: &mut Cx) -> Result<()> {
    let fields = T::REACTIVE
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    cx.reactive_values = crate::page::reactive_values(state, &fields)?;
    Ok(())
}

enum Listener<T> {
    Attributed(Action<T>),
    Method(&'static str),
}

// Livewire v4.4.11, SupportEvents::getComponentListeners (MIT).
// Merge declarations before expanding their server-owned patterns. Attributes
// replace runtime declarations of the same name.
fn resolved_listeners<T: Component>(state: &T) -> Result<Vec<(String, Listener<T>)>> {
    let mut declarations: indexmap::IndexMap<String, Listener<T>> = state
        .__dynamic_listeners()
        .into_iter()
        .map(|(pattern, method)| (pattern, Listener::Method(method)))
        .collect();
    for &(pattern, action) in T::__listeners() {
        declarations.insert(pattern.into(), Listener::Attributed(action));
    }
    let mut listeners = indexmap::IndexMap::new();
    let mut storage = None;
    for (pattern, listener) in declarations {
        let mut name = String::new();
        let mut rest = pattern.as_str();
        // The pinned PHP regex uses the /U (ungreedy) modifier, so each
        // opening brace pairs with the next closing brace.
        while let Some((before, after)) = rest.split_once('{')
            && let Some((path, tail)) = after.split_once('}')
        {
            name.push_str(before);
            let path: Vec<_> = path.split('.').collect();
            let value = state.read(&path).map_err(|_| protocol(Error::Dehydrate))?;
            match value {
                Value::String(value) => name.push_str(&value),
                Value::Number(value) => name.push_str(&value.to_string()),
                Value::Bool(true) => name.push('1'),
                Value::Bool(false) => {}
                Value::Null if event_array_entry(state, &path, &mut storage)? => {}
                _ => return Err(protocol(Error::Dehydrate)),
            }
            rest = tail;
        }
        name.push_str(rest);
        listeners.insert(name, listener);
    }
    Ok(listeners.into_iter().collect())
}

// Illuminate data_get uses isset on object properties and array_key_exists
// on arrays. A successful Wire read has already established that the key exists.
fn event_array_entry<T: Component>(state: &T, path: &[&str], storage: &mut Option<Value>) -> Result<bool> {
    use oxwire_core::__private::{OrderedKind, Shape};

    fn unwrap(mut shape: Shape) -> Shape {
        while let Shape::Option(inner) | Shape::Tagged { inner, .. } = shape {
            shape = Shape::invoke(inner);
        }
        shape
    }

    fn entry<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
        match value {
            Value::Array(values) => values.as_slice().get(key.parse::<usize>().ok()?),
            Value::Object(object) => object.get(key),
            _ => None,
        }
    }

    let Some((_, parent)) = path.split_last().filter(|(_, parent)| !parent.is_empty()) else {
        return Ok(false);
    };
    let shape = Shape::invoke(T::shape);
    if let Some(parent) = shape.shape_at(parent)
        && !matches!(unwrap(parent), Shape::Dynamic)
    {
        return Ok(matches!(
            unwrap(parent),
            Shape::List(_)
                | Shape::Map(_)
                | Shape::OrderedMap(_)
                | Shape::Ordered(OrderedKind::Array | OrderedKind::Collection(_), _)
        ));
    }
    // A plain Wire read erases the PHP container kind. Consult the typed
    // storage representation only for dynamic entries, at most once per pass.
    let mut shape = unwrap(shape);
    let mut rest = parent;
    while !matches!(shape, Shape::Dynamic) {
        let Some((key, tail)) = rest.split_first() else {
            return Ok(false);
        };
        let Some(next) = shape.shape_at(&[key]) else {
            return Ok(false);
        };
        shape = unwrap(next);
        rest = tail;
    }
    if storage.is_none() {
        *storage = Some(state.snapshot_value().map_err(|_| protocol(Error::Dehydrate))?);
    }
    let Some(dynamic) = parent[..parent.len() - rest.len()].iter().try_fold(
        storage.as_ref().ok_or_else(|| protocol(Error::Dehydrate))?,
        |value, key| entry(value, key),
    ) else {
        return Ok(false);
    };
    let Some(container) = rest
        .iter()
        .try_fold(dynamic, |value, key| match value.get("kind")?.as_str()? {
            "Array" | "Collection" | "Object" => entry(value.get("value")?, key),
            _ => None,
        })
    else {
        return Ok(false);
    };
    Ok(matches!(
        container.get("kind").and_then(Value::as_str),
        Some("Array" | "Collection")
    ))
}

/// An inventory entry with the type-erased state factory.
pub struct Registration {
    pub(crate) component_type: std::any::TypeId,
    pub(crate) guard: Option<crate::guard::Guard>,
    pub(crate) static_shape: oxwire_core::__private::StaticShape,
    pub(crate) shape: fn() -> oxwire_core::__private::Shape,
    pub(crate) name: &'static str,
    pub(crate) view: Option<&'static str>,
    pub(crate) files: &'static [(&'static str, &'static [u8])],
    pub(crate) release: &'static str,
    pub(crate) isolate: bool,
    pub(crate) without_url_pagination: bool,
    pub(crate) lazy: bool,
    pub(crate) mount_args: fn() -> &'static [&'static str],
    pub(crate) placeholder: fn() -> &'static str,
    pub(crate) has_placeholder: fn() -> bool,
    pub(crate) reactive: &'static [&'static str],
    pub(crate) modelable: Option<&'static str>,
    pub(crate) uploads: &'static [crate::upload::UploadField],
    pub(crate) modules: [Option<&'static str>; 3],
    pub(crate) methods: fn() -> &'static [MethodSpec],
    pub(crate) client_js: fn() -> &'static [&'static str],
    pub(crate) computed: fn() -> Vec<crate::__adapter::ComputedSpec>,
    pub(crate) sessions: fn() -> &'static [(&'static str, Option<&'static str>)],

    pub(crate) new: fn() -> Box<dyn Instance>,
    pub(crate) hydrate: fn(&crate::VerifiedSnapshot) -> Result<Box<dyn Instance>>,
}

impl Registration {
    pub(crate) fn view_name(&self, view_path: &str) -> String {
        self.view
            .map_or_else(|| format!("{view_path}.{}", self.name), str::to_owned)
    }

    /// Build an inventory entry for a concrete component type.
    pub const fn new<T: Component>(files: &'static [(&'static str, &'static [u8])]) -> Self {
        Self {
            component_type: std::any::TypeId::of::<T>(),
            guard: None,
            static_shape: T::__STATIC_SHAPE,
            shape: T::shape,
            name: T::NAME,
            view: T::VIEW,
            files,
            release: T::RELEASE,
            isolate: T::ISOLATE,
            without_url_pagination: T::WITHOUT_URL_PAGINATION,
            lazy: T::LAZY,
            mount_args: T::mount_args,
            placeholder: T::placeholder,
            has_placeholder: T::__has_placeholder,
            reactive: T::REACTIVE,
            modelable: T::MODELABLE,
            uploads: &[],
            modules: [None; 3],
            methods: T::__methods,
            client_js: T::__client_js_names,
            computed: || T::__computed().iter().map(|(spec, _)| *spec).collect(),
            sessions: T::__session_declarations,
            new: || Box::new(T::default()),
            hydrate: |snapshot| {
                Ok(Box::new(
                    crate::upload::decode_verified(|| snapshot.hydrate::<T>()).map_err(protocol)?,
                ))
            },
        }
    }
    /// Register the component's preflight guard.
    pub const fn with_guard(mut self, guard: crate::guard::Guard) -> Self {
        self.guard = Some(guard);
        self
    }
    /// Register the fields that accept temporary uploads.
    pub const fn with_uploads(mut self, uploads: &'static [crate::upload::UploadField]) -> Self {
        self.uploads = uploads;
        self
    }
    /// Add the compile-time JavaScript, scoped CSS and global CSS assets in that order.
    pub const fn with_modules(mut self, modules: [Option<&'static str>; 3]) -> Self {
        self.modules = modules;
        self
    }
}

inventory::collect!(Registration);
