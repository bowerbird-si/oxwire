use serde_json::Value;

use crate::{Cx, Path, Result};

/// Whether the rest of the lifecycle should continue after an application hook fails.
///
/// ```
/// use oxwire::Handled;
/// assert_ne!(Handled::Yes, Handled::No);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Handled {
    /// Stop propagation and continue at the next lifecycle step.
    Yes,
    /// Propagate the original application error.
    #[default]
    No,
}

/// Optional component lifecycle callbacks. Implement only those the component uses.
///
/// ```
/// use oxwire::{Cx, Hooks, Result};
/// struct Cart { hydrated: bool }
/// impl Hooks for Cart {
///     fn hydrate(&mut self, _: &mut Cx) -> Result<()> {
///         self.hydrated = true;
///         Ok(())
///     }
/// }
/// ```
pub trait Hooks {
    /// Start a mount or update, before the corresponding lifecycle callback.
    ///
    /// ```
    /// use oxwire::{Cx, Hooks, Result};
    /// struct Cart { labels: Vec<String> }
    /// impl Hooks for Cart {
    ///     fn boot(&mut self, _: &mut Cx) -> Result<()> {
    ///         self.labels.clear();
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn boot(&mut self, _cx: &mut Cx) -> Result<()> {
        Ok(())
    }
    /// Run after mount or hydration and before rendering or updates, respectively.
    ///
    /// ```
    /// use oxwire::{Cx, Hooks, Result};
    /// struct Cart { limit: usize }
    /// impl Hooks for Cart {
    ///     fn booted(&mut self, _: &mut Cx) -> Result<()> {
    ///         self.limit = self.limit.max(1);
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn booted(&mut self, _cx: &mut Cx) -> Result<()> {
        Ok(())
    }
    /// Run after restoring the authenticated snapshot and before accepting updates.
    ///
    /// ```
    /// use oxwire::{Cx, Hooks, Result};
    /// struct Cart { hydrated: bool }
    /// impl Hooks for Cart {
    ///     fn hydrate(&mut self, _: &mut Cx) -> Result<()> {
    ///         self.hydrated = true;
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn hydrate(&mut self, _cx: &mut Cx) -> Result<()> {
        Ok(())
    }
    /// Run for each wire property after the global hydrate callback.
    ///
    /// ```
    /// use oxwire::{Cx, Hooks, Result};
    /// struct Cart { title: String }
    /// impl Hooks for Cart {
    ///     fn hydrate_property(&mut self, property: &str, _: &mut Cx) -> Result<()> {
    ///         if property == "title" { self.title = self.title.trim().into(); }
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn hydrate_property(&mut self, _property: &str, _cx: &mut Cx) -> Result<()> {
        Ok(())
    }
    /// Observe an incoming update immediately before its write.
    ///
    /// ```
    /// use oxwire::{Cx, Hooks, Result};
    /// struct Cart;
    /// impl Hooks for Cart {
    ///     fn updating(&mut self, path: &oxwire::Path<'_>, value: &serde_json::Value, _: &mut Cx) -> Result<()> {
    ///         if path.segments() == ["quantity"] && value.as_i64().is_some_and(|n| n < 0) {
    ///             return Err(laravel::abort_with(422, "Quantity cannot be negative"));
    ///         }
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn updating(&mut self, _path: &Path<'_>, _value: &Value, _cx: &mut Cx) -> Result<()> {
        Ok(())
    }
    /// Observe a written path after the update batch has been applied.
    /// Use [`Cx::updated_value`] to read the incoming hook value.
    ///
    /// ```
    /// use oxwire::{Cx, Hooks, Result};
    /// struct Cart { dirty: bool }
    /// impl Hooks for Cart {
    ///     fn updated(&mut self, path: &oxwire::Path<'_>, _: &mut Cx) -> Result<()> {
    ///         self.dirty |= path.segments().first() == Some(&"quantity");
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn updated(&mut self, _path: &Path<'_>, _cx: &mut Cx) -> Result<()> {
        Ok(())
    }
    /// Run before rendering the component view.
    ///
    /// ```
    /// use oxwire::{Cx, Hooks};
    /// struct Cart { lines: Vec<String> }
    /// impl Hooks for Cart {
    ///     fn rendering(&mut self, _: &mut Cx) { self.lines.sort(); }
    /// }
    /// ```
    fn rendering(&mut self, _cx: &mut Cx) {}
    /// Run with the component markup before dehydration.
    ///
    /// The root has `wire:id` and `wire:name`, before render finishers like
    /// `wire:ref` or mount attributes decorate it. Nested children are complete.
    ///
    /// ```
    /// use oxwire::{Cx, Hooks};
    /// struct Cart { rendered_bytes: usize }
    /// impl Hooks for Cart {
    ///     fn rendered(&mut self, html: &str, _: &mut Cx) { self.rendered_bytes = html.len(); }
    /// }
    /// ```
    fn rendered(&mut self, _html: &str, _cx: &mut Cx) {}
    /// Run before the component is serialized into its next snapshot.
    ///
    /// ```
    /// use oxwire::{Cx, Hooks};
    /// struct Cart { transient: Vec<String> }
    /// impl Hooks for Cart {
    ///     fn dehydrate(&mut self, _: &mut Cx) { self.transient.clear(); }
    /// }
    /// ```
    fn dehydrate(&mut self, _cx: &mut Cx) {}
    /// Run for each wire property after the global dehydrate callback.
    ///
    /// ```
    /// use oxwire::{Cx, Hooks, Result};
    /// struct Cart { title: String }
    /// impl Hooks for Cart {
    ///     fn dehydrate_property(&mut self, property: &str, _: &mut Cx) -> Result<()> {
    ///         if property == "title" { self.title = self.title.trim().into(); }
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn dehydrate_property(&mut self, _property: &str, _cx: &mut Cx) -> Result<()> {
        Ok(())
    }
    /// Observe a component callback error. Return `Handled::Yes` to stop propagation.
    ///
    /// ```
    /// use oxwire::{Cx, Hooks};
    /// struct Cart;
    /// impl Hooks for Cart {
    ///     fn exception(&mut self, error: &laravel::Error, _: &mut Cx) -> oxwire::Handled {
    ///         tracing::debug!(%error, "Cart callback failed");
    ///         oxwire::Handled::No
    ///     }
    /// }
    /// ```
    fn exception(&mut self, _error: &laravel::Error, _cx: &mut Cx) -> Handled {
        Handled::No
    }
}

/// A lifecycle step observed by a component feature.
///
/// ```
/// use oxwire::Lifecycle;
/// assert!(matches!(Lifecycle::Boot, Lifecycle::Boot));
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum Lifecycle<'a> {
    /// Before mount or hydrate.
    Boot,
    /// Initialize a feature after boot and before mount or hydrate.
    Initialize,
    /// After mount props have been applied and the component's mount method has run.
    Mount,
    /// After the mount or hydrate callbacks.
    Booted,
    /// After the signed state has been restored.
    Hydrate,
    /// The named wire property has been hydrated.
    HydrateProperty(&'a str),
    /// The path and incoming value about to be written.
    Updating(&'a Path<'a>, &'a Value),
    /// The written path and the incoming value for that write.
    Updated(&'a Path<'a>, &'a Value),
    /// Just before rendering the component's view.
    Rendering,
    /// Rendered markup, including nested components but without the snapshot.
    Rendered(&'a str),
    /// Before snapshot serialization.
    Dehydrate,
    /// The named wire property is about to be serialized.
    DehydrateProperty(&'a str),
}

/// A reusable lifecycle extension. Supply features in declaration order.
///
/// A component's callback runs first, followed by its features, then any attributed
/// property callbacks. Features are server code and are never exposed as actions.
///
/// ```
/// use oxwire::{Cx, Feature, Lifecycle, Result};
/// struct Audit;
/// impl<T> Feature<T> for Audit {
///     fn hook(&self, _: &mut T, event: Lifecycle<'_>, _: &mut Cx) -> Result<()> {
///         if let Lifecycle::Dehydrate = event { /* record the event */ }
///         Ok(())
///     }
/// }
/// #[oxwire::component(features(Audit))]
/// #[derive(serde::Serialize, serde::Deserialize, Default)]
/// struct Profile { email: String }
/// ```
pub trait Feature<T> {
    /// Observe or modify server-side component state at this step.
    ///
    /// ```
    /// use oxwire::{Cx, Feature, Lifecycle, Result};
    /// struct TrimTitle;
    /// impl Feature<String> for TrimTitle {
    ///     fn hook(&self, title: &mut String, step: Lifecycle<'_>, _: &mut Cx) -> Result<()> {
    ///         if let Lifecycle::Dehydrate = step { *title = title.trim().into(); }
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn hook(&self, _state: &mut T, _step: Lifecycle<'_>, _cx: &mut Cx) -> Result<()> {
        Ok(())
    }
    /// Intercept an authorized action after decoding its arguments.
    /// Return `Some(value)` to use that value without executing the action.
    /// The first feature to return a value wins.
    ///
    /// ```
    /// struct Intercept;
    /// impl<T> oxwire::Feature<T> for Intercept {
    ///     fn call(&self, _: &mut T, action: &str, _: &mut oxwire::Cx)
    ///         -> oxwire::Result<Option<serde_json::Value>>
    ///     {
    ///         Ok((action == "ping").then(|| serde_json::json!("pong")))
    ///     }
    /// }
    /// ```
    fn call(&self, _state: &mut T, _method: &str, _cx: &mut Cx) -> Result<Option<Value>> {
        Ok(None)
    }

    /// Observe an application error if no previous handler stopped propagation.
    ///
    /// ```
    /// use oxwire::{Cx, Feature, Handled};
    /// struct Report;
    /// impl<T> Feature<T> for Report {
    ///     fn exception(&self, _: &mut T, error: &laravel::Error, _: &mut Cx) -> Handled {
    ///         tracing::debug!(%error, "Component callback failed");
    ///         Handled::No
    ///     }
    /// }
    /// ```
    fn exception(&self, _state: &mut T, _error: &laravel::Error, _cx: &mut Cx) -> Handled {
        Handled::No
    }
}

/// Dispatch optional Hooks on a concrete type from the component macro.
pub struct HookTarget<'a, T>(pub &'a mut T);

impl<T: Hooks> HookTarget<'_, T> {
    /// Call the component callback for this phase.
    pub fn invoke(self, step: Lifecycle<'_>, cx: &mut Cx) -> Result<()> {
        let state = self.0;
        match step {
            Lifecycle::Boot => state.boot(cx),
            Lifecycle::Initialize => Ok(()),
            Lifecycle::Mount => Ok(()), // The inherent mount can consume named props.
            Lifecycle::Booted => state.booted(cx),
            Lifecycle::Hydrate => state.hydrate(cx),
            Lifecycle::HydrateProperty(name) => state.hydrate_property(name, cx),
            Lifecycle::Updating(path, value) => state.updating(path, value, cx),
            Lifecycle::Updated(path, _) => state.updated(path, cx),
            Lifecycle::Rendering => {
                state.rendering(cx);
                Ok(())
            }
            Lifecycle::Rendered(html) => {
                state.rendered(html, cx);
                Ok(())
            }
            Lifecycle::Dehydrate => {
                state.dehydrate(cx);
                Ok(())
            }
            Lifecycle::DehydrateProperty(name) => state.dehydrate_property(name, cx),
        }
    }

    /// Let the component handle the callback error.
    pub fn caught(self, error: &laravel::Error, cx: &mut Cx) -> Handled {
        self.0.exception(error, cx)
    }
}

/// No-op dispatch for a concrete component that does not implement Hooks.
pub trait NoHooks {
    /// Default to doing nothing for this phase.
    fn invoke(self, step: Lifecycle<'_>, cx: &mut Cx) -> Result<()>;
    /// Default to propagating the error.
    fn caught(self, error: &laravel::Error, cx: &mut Cx) -> Handled;
}

impl<T> NoHooks for HookTarget<'_, T> {
    fn invoke(self, _: Lifecycle<'_>, _: &mut Cx) -> Result<()> {
        Ok(())
    }
    fn caught(self, _: &laravel::Error, _: &mut Cx) -> Handled {
        Handled::No
    }
}

// Livewire v4.4.11, Wrapped::__call (MIT): handle errors from application
// callbacks, not errors while decoding arguments, authorizing or signing.
/// Translate a handled application error into an absent callback result.
pub fn recover<T: crate::Component, R>(state: &mut T, cx: &mut Cx, result: Result<R>) -> Result<Option<R>> {
    cx.__check_request_limits()?;
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is::<crate::validation::ExpansionLimit>() => Err(error),
        Err(error) => {
            let handled = state.__exception(&error, cx);
            cx.__check_request_limits()?;
            if handled == Handled::Yes || error.downcast_ref::<crate::validation::Rejected>().is_some() {
                Ok(None)
            } else {
                Err(error)
            }
        }
    }
}

#[doc(hidden)]
pub fn recover_validation<T: crate::Component>(state: &mut T, cx: &mut Cx, result: Result<()>) -> Result<()> {
    recover(state, cx, result).map(|_| ())
}
