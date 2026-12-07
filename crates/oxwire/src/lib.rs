//! Server-driven Blade components for Laravel for Rust, using the Livewire
//! update protocol and typed state. The protocol is also usable on its own.
//!
//! ```
//! use oxwire::{Path, Wire};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, Wire)]
//! struct State {
//!     #[locked]
//!     owner: u32,
//!     title: String,
//!     #[wire(skip)]
//!     #[serde(skip)]
//!     server_cache: String,
//! }
//!
//! let mut state = State { owner: 42, title: String::new(), server_cache: String::new() };
//! assert!(state.set(&Path::parse("owner")?, serde_json::json!(1)).is_err());
//! state.set(&Path::parse("title")?, serde_json::json!("Draft"))?;
//! # Ok::<(), oxwire::PathError>(())
//! ```
//!
//! The standalone derive never modifies serde attributes. The component macro
//! applies `#[serde(skip)]` to its input before invoking the derives.
//!
//! ```compile_fail
//! use oxwire::Wire;
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, Wire)]
//! struct MissingSerdeSkip {
//!     #[wire(skip)]
//!     cache: String,
//! }
//! ```
//!
//! Enum variants are opaque values. Field policies require a named struct.
//!
//! ```compile_fail
//! use oxwire::Wire;
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, Wire)]
//! enum EnumFieldsAreNotWirePaths {
//!     Active { #[locked] owner: u32 },
//! }
//! ```

extern crate self as oxwire;

pub use oxwire_core::*;
pub use oxwire_macros::{BackedEnum, Wire, form};

mod binding;
#[cfg(unix)]
mod commands;
mod component;
mod computed;
mod effects;
mod form;
mod guard;
pub use form::FormHooks;
mod islands;
pub use islands::{Island, IslandMode};
mod legacy;
mod lifecycle;
mod model;
mod modules;
mod properties;
mod session;
mod stream;
pub use stream::{Stream, StreamTarget};
mod upload;
mod url;
pub use url::{QueryBinding, QueryString, Url};

pub use upload::{PreviewFile, TemporaryUpload, UploadConfig, UploadRule, UploadStore, temporary_url};
mod validation;

pub use component::{Component, Cx, RenderView, Result};
pub use effects::{Dispatch, Download, Redirect};
pub use guard::{CaptureGuardContext, GuardCx, GuardFuture};
pub use laravel::validation::Rule;
pub use legacy::{LegacyModel, LegacyModels, LegacyPolicy, LegacyRules};
pub use lifecycle::{Feature, Handled, Hooks, Lifecycle};
pub use model::{Model, ModelState, Models, WireModel};
pub use oxwire_macros::WireModel;
pub use oxwire_macros::{Rules, actions, component};
pub use properties::Properties;
pub use validation::{
    DeferredRuleKind, Rules, Validate, ValidationErrors, ValidationHooks, ValidationRules, Validator,
};

/// Common imports for declaring Oxwire components and actions.
///
/// ```
/// use oxwire::prelude::*;
///
/// #[oxwire::component]
/// #[derive(Serialize, Deserialize, Default)]
/// struct Counter { count: i64 }
/// ```
pub mod prelude {
    pub use crate::{Component, Cx, Properties, Result, Wire};
    pub use serde::{Deserialize, Serialize};
    pub use serde_json::{Value, json};
}

#[doc(hidden)]
pub mod __adapter {
    pub use crate::component::{
        Action, ActionFuture, Argument, Arguments, BoundArguments, DecodeArgument, Defaults, HookFuture,
        InvokeLocal, MethodSpec, Props, Registration, action_value, authorize_decision, capture_reactive,
        mount_arg, prop, protocol, unknown_action,
    };
    pub use crate::computed::{Compute, ComputedScope, ComputedSpec, PersistedComputed};
    pub use crate::effects::{ActionReturn, Return, SerializeReturn};
    pub use crate::form::{FormTarget, NoFormHooks};
    pub use crate::lifecycle::{HookTarget, NoHooks, recover, recover_validation};
    pub use crate::pagination::{NoPagination, PaginationTarget};
    pub use crate::session::{restore as restore_session, session_key, store as store_session};
    pub use crate::upload::UploadField;
    pub use crate::url::{NoQueryString, QueryTarget, Url};
    pub use crate::validation::{
        NoRules, NoValidationHooks, RulesTarget, ValidationPlan, ValidationTarget, resolve_dependent_value,
    };
    pub use inventory;
    pub use laravel::Error as ApplicationError;
    pub use laravel::validation::{Rule, Rules as FrameworkRules};
    pub use serde_json::Value;
}

mod assets;
mod blade_effects;
mod config;
mod endpoint;
mod finder;
mod page;
mod pagination;
mod provider;
mod routes;
mod runtime;
mod view_sources;

/// Detect a Livewire request signal, regardless of route, MIME type or header value.
/// Do not use the header as proof of authenticity.
///
/// ```
/// fn from_client(request: &laravel::http::Request) -> bool {
///     oxwire::has_livewire_header(request)
/// }
/// ```
pub fn has_livewire_header(request: &laravel::http::Request) -> bool {
    request.headers().contains_key("x-livewire")
}

pub use config::{BindMode, MakeCommand, MakeFormat, MakeWith, OxwireConfig};
/// Recommended starting allowance for opt-in Blade work metering.
///
/// ```
/// let config = oxwire::OxwireConfig {
///     work_limit: Some(oxwire::RECOMMENDED_WORK_LIMIT),
///     ..Default::default()
/// };
/// ```
pub use oxblade::engine::RECOMMENDED_WORK_LIMIT;
pub use page::{Page, PageView, force_assets, page, page_named, render_hook_view, view};
pub use pagination::{PaginationTheme, Paginators};
pub use provider::OxwireServiceProvider;
pub use routes::{BindingScope, PersistentMiddleware, PersistentPolicy};
pub use runtime::{RenderRuntime, build_runtime, spawn_blocking};

#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzzing;
#[cfg(feature = "testing")]
pub mod test;
#[cfg(not(feature = "testing"))]
/// Run tests on the same kind of Tokio runtime used for Oxwire requests.
pub mod test {
    pub use crate::runtime::run_test as run;
}

#[cfg(feature = "testing")]
pub use test::test;

// Compile the Rust examples directly from the user guides without publishing
// those pages a second time in the API docs.
#[cfg(doctest)]
mod guide_examples {
    #[doc = include_str!("../../../docs/configuration.md")]
    mod configuration {}
    #[doc = include_str!("../../../docs/getting-started.md")]
    mod getting_started {}
    #[doc = include_str!("../../../docs/islands.md")]
    mod islands {}
    #[doc = include_str!("../../../docs/migrating-from-livewire.md")]
    mod migrating {}
    #[doc = include_str!("../../../docs/pages.md")]
    mod pages {}
    #[cfg(feature = "testing")]
    #[doc = include_str!("../../../docs/testing.md")]
    mod testing {}
    #[doc = include_str!("../../../docs/uploads.md")]
    mod uploads {}
    #[doc = include_str!("../../../docs/validation.md")]
    mod validation {}
}
