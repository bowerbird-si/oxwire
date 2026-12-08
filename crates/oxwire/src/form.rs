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
    ///
    /// ```
    /// use oxwire::{Cx, FormHooks, Result};
    /// struct Address { city: String }
    /// impl FormHooks for Address {
    ///     fn boot(&mut self, _: &mut Cx) -> Result<()> {
    ///         self.city = self.city.trim().into();
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn boot(&mut self, _: &mut Cx) -> Result<()> {
        Ok(())
    }

    /// Observe an incoming write using the path relative to the form.
    ///
    /// ```
    /// # use oxwire::{Cx, FormHooks, Result};
    /// # struct Profile;
    /// impl FormHooks for Profile {
    ///     fn updating(&mut self, path: &str, _: &serde_json::Value, _: &mut Cx) -> Result<()> {
    ///         assert!(!path.starts_with("profile."));
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn updating(&mut self, _: &str, _: &serde_json::Value, _: &mut Cx) -> Result<()> {
        Ok(())
    }

    /// Observe a written relative path after all writes in the batch.
    ///
    /// ```
    /// use oxwire::{Cx, FormHooks, Result};
    /// struct Address { dirty: bool }
    /// impl FormHooks for Address {
    ///     fn updated(&mut self, path: &str, _: &mut Cx) -> Result<()> {
    ///         self.dirty |= path == "city";
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn updated(&mut self, _: &str, _: &mut Cx) -> Result<()> {
        Ok(())
    }
}

impl<T: FormHooks> FormHooks for Option<T> {
    fn boot(&mut self, cx: &mut Cx) -> Result<()> {
        self.as_mut().map_or(Ok(()), |form| form.boot(cx))
    }

    fn updating(&mut self, path: &str, value: &serde_json::Value, cx: &mut Cx) -> Result<()> {
        self.as_mut()
            .map_or(Ok(()), |form| form.updating(path, value, cx))
    }

    fn updated(&mut self, path: &str, cx: &mut Cx) -> Result<()> {
        self.as_mut().map_or(Ok(()), |form| form.updated(path, cx))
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

    pub fn update(self, path: &str, value: Option<&serde_json::Value>, cx: &mut Cx) -> Result<()> {
        match value {
            Some(value) => self.0.updating(path, value, cx),
            None => self.0.updated(path, cx),
        }
    }
}

/// Generated fallback for fields without an opt-in hook.
#[doc(hidden)]
pub trait NoFormHooks {
    /// Leave a field without a hook unchanged.
    fn boot(self, cx: &mut Cx) -> Result<()>;
    fn update(self, path: &str, value: Option<&serde_json::Value>, cx: &mut Cx) -> Result<()>;
}

impl<T> NoFormHooks for FormTarget<'_, T> {
    fn boot(self, _: &mut Cx) -> Result<()> {
        Ok(())
    }

    fn update(self, _: &str, _: Option<&serde_json::Value>, _: &mut Cx) -> Result<()> {
        Ok(())
    }
}
