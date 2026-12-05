use crate::{Cx, Result};

/// Opt into a form boot hook before the component's boot hook. The form has
/// already been initialized from mount props or the authenticated snapshot.
///
/// ~~~
/// #[oxwire::form]
/// #[derive(Default, serde::Serialize, serde::Deserialize)]
/// struct Profile { city: String }
/// impl oxwire::FormHooks for Profile {
///     fn boot(&mut self, _cx: &mut oxwire::Cx) -> oxwire::Result<()> {
///         Ok(())
///     }
/// }
/// ~~~
pub trait FormHooks {
    /// Boot a populated form. This does not run again on a consolidated edit.
    fn boot(&mut self, cx: &mut Cx) -> Result<()>;
}

impl<T: FormHooks> FormHooks for Option<T> {
    fn boot(&mut self, cx: &mut Cx) -> Result<()> {
        self.as_mut().map_or(Ok(()), |form| form.boot(cx))
    }
}

/// Generated form hook target.
#[doc(hidden)]
pub struct FormTarget<'a, T>(pub &'a mut T);

impl<T: FormHooks> FormTarget<'_, T> {
    /// Invoke the configured hook.
    pub fn boot(self, cx: &mut Cx) -> Result<()> {
        self.0.boot(cx)
    }
}

/// Generated fallback for fields without an opt-in hook.
#[doc(hidden)]
pub trait NoFormHooks {
    /// Leave a field without a hook unchanged.
    fn boot(self, cx: &mut Cx) -> Result<()>;
}

impl<T> NoFormHooks for FormTarget<'_, T> {
    fn boot(self, _: &mut Cx) -> Result<()> {
        Ok(())
    }
}
