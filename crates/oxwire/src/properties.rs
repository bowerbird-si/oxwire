use serde_json::{Map, Value};

use crate::{Path, PathError, Wire};

/// Convenient read, fill, and reset operations on a component or form's wire state.
///
/// Mutations use the normal path policy. Change server-owned fields directly in Rust.
///
/// ```
/// use oxwire::{Properties, Wire};
/// use serde::{Deserialize, Serialize};
///
/// #[derive(Serialize, Deserialize, Default, Wire)]
/// struct Form { title: String }
///
/// let mut form = Form::default();
/// form.fill([("title", serde_json::json!("Draft"))])?;
/// assert_eq!(form.pull_one("title")?, "Draft");
/// assert_eq!(form.title, "");
/// # Ok::<(), oxwire::PathError>(())
/// ```
pub trait Properties: Wire + Default {
    /// Read all wire properties as an insertion-ordered map.
    fn all(&self) -> Result<Map<String, Value>, PathError> {
        match self.read(&[])? {
            Value::Object(data) => Ok(data),
            _ => Err(PathError::Value),
        }
    }

    /// Read the listed dot paths, using null for absent paths.
    fn only(&self, paths: &[&str]) -> Result<Map<String, Value>, PathError> {
        paths
            .iter()
            .map(|name| {
                let path = Path::parse(name)?;
                let value = match self.get(&path) {
                    Ok(value) => value,
                    Err(PathError::Unknown | PathError::Index) => Value::Null,
                    Err(error) => return Err(error),
                };
                Ok(((*name).into(), value))
            })
            .collect()
    }

    /// Read the top-level wire properties other than the listed ones.
    fn except(&self, names: &[&str]) -> Result<Map<String, Value>, PathError> {
        let mut data = self.all()?;
        for name in names {
            data.shift_remove(*name);
        }
        Ok(data)
    }

    /// Apply recognized paths in order, ignoring names that are not public properties.
    fn fill<K: AsRef<str>>(&mut self, values: impl IntoIterator<Item = (K, Value)>) -> Result<(), PathError> {
        let shape = Self::shape();
        for (name, value) in values {
            let path = Path::parse(name.as_ref())?;
            if !shape
                .fields()
                .iter()
                .any(|field| field.name == path.segments()[0])
            {
                continue;
            }
            // A server-side fill treats "__rm__" as a literal, not a browser deletion.
            self.edit(path.segments(), Some(value))?(self);
        }
        Ok(())
    }

    /// Reset the listed paths to `Default`, or reset all writable fields for an empty list.
    fn reset(&mut self, paths: &[&str]) -> Result<(), PathError> {
        let defaults = Self::default();
        if paths.is_empty() {
            return reset_top(self, &defaults, &[]);
        }
        for name in paths {
            let path = Path::parse(name)?;
            let value = match defaults.get(&path) {
                Ok(value) => Some(value),
                Err(PathError::Unknown | PathError::Index) => None,
                Err(error) => return Err(error),
            };
            self.edit(path.segments(), value)?(self);
        }
        Ok(())
    }

    /// Reset writable top-level fields other than the named fields.
    fn reset_except(&mut self, names: &[&str]) -> Result<(), PathError> {
        reset_top(self, &Self::default(), names)
    }

    /// Read and reset the listed paths, or all writable fields for an empty list.
    fn pull(&mut self, paths: &[&str]) -> Result<Map<String, Value>, PathError> {
        let result = if paths.is_empty() {
            self.all()?
        } else {
            self.only(paths)?
        };
        self.reset(paths)?;
        Ok(result)
    }

    /// Read a single value and reset its path.
    fn pull_one(&mut self, path: &str) -> Result<Value, PathError> {
        let value = match self.get(&Path::parse(path)?) {
            Ok(value) => value,
            Err(PathError::Unknown | PathError::Index) => Value::Null,
            Err(error) => return Err(error),
        };
        self.reset(&[path])?;
        Ok(value)
    }
}

impl<T: Wire + Default> Properties for T {}

fn reset_top<T: Properties>(state: &mut T, defaults: &T, except: &[&str]) -> Result<(), PathError> {
    for name in state
        .all()?
        .keys()
        .filter(|name| !except.contains(&name.as_str()))
    {
        let path = Path::parse(name)?;
        if !T::locked(&path) {
            match state.edit(path.segments(), Some(defaults.get(&path)?)) {
                Ok(edit) => edit(state),
                // Protected descendants cannot be replaced by a reset.
                Err(PathError::Protected) => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}
