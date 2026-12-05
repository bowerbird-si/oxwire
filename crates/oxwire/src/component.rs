use std::{future::Future, pin::Pin};

use axum::{body::Body, extract::FromRequestParts, response::IntoResponse as _};
use laravel::{http::Request, session::Session};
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

/// The current request and the mounted page's URL.
///
/// ```
/// fn page(cx: &oxwire::Cx) -> &str { cx.page_url() }
/// ```
pub struct Cx {
    request: Request,
    page_url: String,
    mount_query: std::cell::OnceCell<Props>,
    effects: crate::Effects,
    is_update: bool,
    errors: crate::ValidationErrors,
    pub(crate) computed_state: crate::computed::ComputedState,
}

impl Cx {
    pub(crate) fn new(request: Request, page_url: String, is_update: bool) -> Self {
        Self {
            request,
            page_url,
            is_update,
            mount_query: Default::default(),
            effects: Default::default(),
            errors: Default::default(),
            computed_state: Default::default(),
        }
    }

    pub(crate) fn mount_query(&self) -> &Props {
        self.mount_query.get_or_init(|| {
            if self.is_update {
                let referer = self
                    .request
                    .header(laravel::http::header::REFERER)
                    .and_then(|value| value.parse::<axum::http::Uri>().ok());
                referer.as_ref().map(crate::url::query).unwrap_or_default()
            } else {
                crate::url::query(self.request.uri())
            }
        })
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

    /// Validate every declared field in a component or form.
    ///
    /// ```
    /// # #[derive(serde::Serialize, oxwire::Rules)]
    /// # struct Profile { #[rules(required)] title: String }
    /// async fn save(cx: &mut oxwire::Cx, profile: &Profile) -> oxwire::Result<()> {
    ///     cx.validate(profile).await
    /// }
    /// ```
    pub fn validate<T: crate::Rules>(&mut self, state: &T) -> crate::Validate<'_> {
        crate::Validate::new(self, state, None)
    }

    /// Check only a named field, with cross-field lookups against the entire form.
    ///
    /// ```
    /// # #[derive(serde::Serialize, oxwire::Rules)]
    /// # struct Profile { #[rules(required)] title: String }
    /// async fn check(cx: &mut oxwire::Cx, profile: &Profile) -> oxwire::Result<()> {
    ///     cx.validate_only("title", profile).prefix("profile").await
    /// }
    /// ```
    pub fn validate_only<T: crate::Rules>(&mut self, field: &str, state: &T) -> crate::Validate<'_> {
        crate::Validate::new(self, state, Some(field))
    }

    /// Add a message to the component's next snapshot and rendered error bag.
    ///
    /// ```
    /// # fn save(cx: &mut oxwire::Cx) {
    /// cx.add_error("title", "That title is already in use.");
    /// # }
    /// ```
    pub fn add_error(&mut self, field: impl Into<String>, message: impl Into<String>) {
        self.errors.entry(field.into()).or_default().push(message.into());
    }

    /// Clear the component's validation error bag.
    ///
    /// ```
    /// # fn clear(cx: &mut oxwire::Cx) {
    /// cx.reset_validation();
    /// # }
    /// ```
    pub fn reset_validation(&mut self) {
        self.errors.clear();
    }

    /// Read the component's current validation errors.
    ///
    /// ```
    /// # fn has_errors(cx: &oxwire::Cx) -> bool {
    /// !cx.errors().is_empty()
    /// # }
    /// ```
    pub fn errors(&self) -> &crate::ValidationErrors {
        &self.errors
    }

    pub(crate) fn clear_error_scope(&mut self, path: &str) {
        if path.is_empty() {
            self.reset_validation();
        } else {
            self.errors.retain(|name, _| {
                name != path
                    && !name
                        .strip_prefix(path)
                        .is_some_and(|suffix| suffix.starts_with('.'))
            });
        }
    }

    pub(crate) fn restore_errors(&mut self, errors: &Value) {
        self.errors = serde_json::from_value(errors.clone()).unwrap_or_default();
    }

    pub(crate) fn snapshot_errors(&self) -> Result<Value> {
        if self.errors.is_empty() {
            Ok(Value::Array(Vec::new()))
        } else {
            action_value(&self.errors)
        }
    }

    /// The original page URL without its query string, e.g. `https://app.test/counter`.
    pub fn page_url(&self) -> &str {
        &self.page_url
    }

    /// The web session of the current request, if one is active.
    pub fn session(&self) -> Option<Session> {
        self.request.extension::<Session>().cloned()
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
/// #[oxwire::component]
/// #[derive(serde::Serialize, serde::Deserialize, Default)]
/// struct Counter { count: i64 }
/// assert_eq!(<Counter as oxwire::Component>::NAME, "counter");
/// ```
pub trait Component: Wire + Default + Send {
    /// The registry name that appears on the wire, e.g. `counter`.
    const NAME: &'static str;
    /// Optional explicit Blade view name, e.g. `widgets.counter`.
    const VIEW: Option<&'static str> = None;
    /// Optional inline Blade template, e.g. `<div>{{ count }}</div>`.
    const TEMPLATE: Option<&'static str> = None;
    /// Per-component release suffix, for example `"2"` for a new state shape.
    const RELEASE: &'static str = "1";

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
    fn __with<'a>(&'a mut self, _: &'a mut Cx) -> ActionFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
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

/// Allows a component without an actions block (or without a mount method).
pub trait Defaults: Sized + 'static {
    /// No computed properties without an actions block.
    const __OXWIRE_COMPUTED: &'static [(crate::__adapter::ComputedSpec, crate::__adapter::Compute<Self>)] =
        &[];

    /// Default mount when the component does not declare one.
    fn __oxwire_mount<'a>(&'a mut self, _: &'a mut Cx, _: &'a mut Props) -> ActionFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
    }

    /// No attributed lifecycle hooks.
    fn __oxwire_property_hooks<'a>(&'a mut self, _: Lifecycle<'a>, _: &'a mut Cx) -> HookFuture<'a> {
        Box::pin(async { Ok(()) })
    }

    /// No additional async view data.
    fn __oxwire_with<'a>(&'a mut self, _: &'a mut Cx) -> ActionFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
    }

    /// Reject calls when the component has no actions.
    fn __oxwire_dispatch<'a>(&'a mut self, _: &'a mut Cx, _: Call) -> ActionFuture<'a> {
        Box::pin(async { Err(protocol(Error::Snapshot)) })
    }
}
impl<T: Component> Defaults for T {}

/// An invocation’s positional or named argument binder.
pub struct Arguments {
    values: CallParams,
    index: usize,
}

impl Arguments {
    /// Begin binding the client arguments.
    pub fn new(values: CallParams) -> Self {
        Self { values, index: 0 }
    }

    /// Decode the next argument into its declared type.
    pub fn take<T: DeserializeOwned>(&mut self, name: &str, optional: bool) -> Result<T> {
        let value = match &mut self.values {
            CallParams::Positional(values) => values.get_mut(self.index).map(std::mem::take),
            CallParams::Named(values) => values.shift_remove(name),
        };
        self.index += 1;
        serde_json::from_value(match value {
            Some(value) => value,
            None if optional => Value::Null,
            None => return Err(protocol(Error::Snapshot)),
        })
        .map_err(|_| protocol(Error::Snapshot))
    }

    /// Reject extra positional or named arguments.
    pub fn finish(self) -> Result<()> {
        let extra = match self.values {
            CallParams::Positional(values) => values.len() > self.index,
            CallParams::Named(values) => !values.is_empty(),
        };
        if extra {
            Err(protocol(Error::Snapshot))
        } else {
            Ok(())
        }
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
    laravel::abort(error.status())
}

pub(crate) trait Instance: Send {
    fn mount<'a>(&'a mut self, cx: &'a mut Cx, props: &'a mut Props) -> ActionFuture<'a>;
    fn call<'a>(&'a mut self, cx: &'a mut Cx, call: Call) -> ActionFuture<'a>;
    fn set(&mut self, path: &crate::Path<'_>, value: Value) -> std::result::Result<(), crate::PathError>;
    fn permits_path(&self, path: &crate::Path<'_>) -> bool;
    fn hook<'a>(&'a mut self, phase: Lifecycle<'a>, cx: &'a mut Cx) -> HookFuture<'a>;
    fn wire_properties(&self) -> &'static [oxwire_core::__private::Field];
    fn view_data<'a>(&'a mut self, cx: &'a mut Cx) -> ActionFuture<'a>;
    fn compute(&self, name: &str) -> Result<Value>;
    fn dehydrate(&self) -> Result<Props>;
}

impl<T: Component> Instance for T {
    fn mount<'a>(&'a mut self, cx: &'a mut Cx, props: &'a mut Props) -> ActionFuture<'a> {
        self.__mount(cx, props)
    }

    fn call<'a>(&'a mut self, cx: &'a mut Cx, call: Call) -> ActionFuture<'a> {
        self.__dispatch(cx, call)
    }

    fn set(&mut self, path: &crate::Path<'_>, value: Value) -> std::result::Result<(), crate::PathError> {
        Wire::set(self, path, value)
    }

    fn permits_path(&self, path: &crate::Path<'_>) -> bool {
        !T::locked(path)
    }

    fn hook<'a>(&'a mut self, phase: Lifecycle<'a>, cx: &'a mut Cx) -> HookFuture<'a> {
        self.__hook(phase, cx)
    }

    fn wire_properties(&self) -> &'static [oxwire_core::__private::Field] {
        match T::shape() {
            oxwire_core::__private::Shape::Struct { fields, .. } => fields,
            _ => &[],
        }
    }

    fn view_data<'a>(&'a mut self, cx: &'a mut Cx) -> ActionFuture<'a> {
        Box::pin(async move {
            let Value::Object(mut data) = action_value(&*self)? else {
                return Err(protocol(Error::Dehydrate));
            };
            match self.__with(cx).await? {
                Value::Null => {}
                Value::Object(additional) => data.extend(additional),
                _ => {
                    return Err(laravel::abort_with(
                        500,
                        "Oxwire with() must return a view-data object",
                    ));
                }
            }
            Ok(Value::Object(data))
        })
    }

    fn compute(&self, name: &str) -> Result<Value> {
        T::__computed()
            .iter()
            .find(|(spec, _)| spec.name == name)
            .ok_or_else(|| laravel::abort_with(500, "Unknown Oxwire computed property"))
            .and_then(|(_, compute)| compute(self))
    }

    fn dehydrate(&self) -> Result<Props> {
        crate::dehydrate(self).map_err(protocol)
    }
}

/// An inventory entry with the type-erased state factory.
pub struct Registration {
    pub(crate) name: &'static str,
    pub(crate) view: Option<&'static str>,
    pub(crate) files: &'static [(&'static str, &'static [u8])],
    pub(crate) release: &'static str,
    pub(crate) computed: fn() -> Vec<crate::__adapter::ComputedSpec>,
    pub(crate) new: fn() -> Box<dyn Instance>,
    pub(crate) hydrate: fn(&crate::VerifiedSnapshot) -> Result<Box<dyn Instance>>,
}

impl Registration {
    /// Build an inventory entry for a concrete component type.
    pub const fn new<T: Component>(files: &'static [(&'static str, &'static [u8])]) -> Self {
        Self {
            name: T::NAME,
            view: T::VIEW,
            files,
            release: T::RELEASE,
            computed: || T::__computed().iter().map(|(spec, _)| *spec).collect(),
            new: || Box::new(T::default()),
            hydrate: |snapshot| Ok(Box::new(snapshot.hydrate::<T>().map_err(protocol)?)),
        }
    }
}

inventory::collect!(Registration);
