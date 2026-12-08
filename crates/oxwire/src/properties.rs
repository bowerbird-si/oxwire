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
    ///
    /// ```
    /// # use oxwire::{Properties, Wire};
    /// # #[derive(Default, Wire, serde::Serialize, serde::Deserialize)]
    /// # struct Draft { title: String, count: u32 }
    /// let draft = Draft { title: "New".into(), count: 1 };
    /// assert_eq!(draft.all().unwrap()["title"], "New");
    /// ```
    fn all(&self) -> Result<Map<String, Value>, PathError> {
        match self.read(&[])? {
            Value::Object(data) => Ok(data),
            _ => Err(PathError::Value),
        }
    }

    /// Read the listed dot paths, using null for absent paths.
    ///
    /// ```
    /// # use oxwire::{Properties, Wire};
    /// # #[derive(Default, Wire, serde::Serialize, serde::Deserialize)]
    /// # struct Draft { title: String, count: u32 }
    /// let draft = Draft { title: "New".into(), count: 1 };
    /// assert_eq!(draft.only(&["title"]).unwrap().len(), 1);
    /// ```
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
    ///
    /// ```
    /// # use oxwire::{Properties, Wire};
    /// # #[derive(Default, Wire, serde::Serialize, serde::Deserialize)]
    /// # struct Draft { title: String, count: u32 }
    /// let draft = Draft { title: "New".into(), count: 1 };
    /// assert_eq!(draft.except(&["title"]).unwrap()["count"], 1);
    /// ```
    fn except(&self, names: &[&str]) -> Result<Map<String, Value>, PathError> {
        let mut data = self.all()?;
        for name in names {
            data.shift_remove(*name);
        }
        Ok(data)
    }

    /// Apply recognized paths in order, ignoring names that are not public properties.
    ///
    /// ```
    /// # use oxwire::{Properties, Wire};
    /// # #[derive(Default, Wire, serde::Serialize, serde::Deserialize)]
    /// # struct Draft { title: String, count: u32 }
    /// let mut draft = Draft { title: "New".into(), count: 1 };
    /// draft.fill([("count", serde_json::json!(2))]).unwrap();
    /// assert_eq!(draft.count, 2);
    /// ```
    fn fill<K: AsRef<str>>(&mut self, values: impl IntoIterator<Item = (K, Value)>) -> Result<(), PathError> {
        let shape = oxwire_core::__private::Shape::invoke(Self::shape);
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
    ///
    /// ```
    /// # use oxwire::{Properties, Wire};
    /// # #[derive(Default, Wire, serde::Serialize, serde::Deserialize)]
    /// # struct Draft { title: String, count: u32 }
    /// let mut draft = Draft { title: "New".into(), count: 1 };
    /// draft.reset(&["title"]).unwrap();
    /// assert!(draft.title.is_empty());
    /// ```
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
    ///
    /// ```
    /// # use oxwire::{Properties, Wire};
    /// # #[derive(Default, Wire, serde::Serialize, serde::Deserialize)]
    /// # struct Draft { title: String, count: u32 }
    /// let mut draft = Draft { title: "New".into(), count: 1 };
    /// draft.reset_except(&["title"]).unwrap();
    /// assert_eq!(draft.count, 0);
    /// ```
    fn reset_except(&mut self, names: &[&str]) -> Result<(), PathError> {
        reset_top(self, &Self::default(), names)
    }

    /// Read and reset the listed paths, or all writable fields for an empty list.
    ///
    /// ```
    /// # use oxwire::{Properties, Wire};
    /// # #[derive(Default, Wire, serde::Serialize, serde::Deserialize)]
    /// # struct Draft { title: String, count: u32 }
    /// let mut draft = Draft { title: "New".into(), count: 1 };
    /// assert_eq!(draft.pull(&["count"]).unwrap()["count"], 1);
    /// assert_eq!(draft.count, 0);
    /// ```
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
    ///
    /// ```
    /// # use oxwire::{Properties, Wire};
    /// # #[derive(Default, Wire, serde::Serialize, serde::Deserialize)]
    /// # struct Draft { title: String, count: u32 }
    /// let mut draft = Draft { title: "New".into(), count: 1 };
    /// assert_eq!(draft.pull_one("count").unwrap(), 1);
    /// assert_eq!(draft.count, 0);
    /// ```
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
    use oxwire_core::__private::{Edit, Shape};
    fn stage<T: Properties>(
        state: &T,
        defaults: &T,
        mut shape: Shape,
        path: &mut Vec<&str>,
        edits: &mut Vec<Edit<T>>,
    ) -> Result<(), PathError> {
        Shape::invoke(T::shape).check_path(path)?;
        if !shape.protected() {
            edits.push(state.edit(path, Some(defaults.read(path)?))?);
            return Ok(());
        }
        let current = state.read(path)?;
        let default = defaults.read(path)?;
        if current == default {
            return Ok(());
        }
        if current.is_null() || default.is_null() {
            return Err(PathError::Protected);
        }
        while let Shape::Option(inner) = shape {
            shape = Shape::invoke(inner);
        }
        if let Shape::List(element) | Shape::Ordered(_, element) = shape
            && matches!(Shape::invoke(element), Shape::Struct { key: Some(_), .. })
        {
            let entries = |value: &Value| {
                value
                    .as_array()
                    .map(Vec::len)
                    .or_else(|| value.as_object().map(serde_json::Map::len))
            };
            if entries(&current) != entries(&default) {
                return Err(PathError::Protected);
            }
            edits.push(state.edit(path, Some(default))?);
            return Ok(());
        }
        let fields = shape.fields();
        if fields.is_empty() {
            return Err(PathError::Protected);
        }
        for field in fields {
            path.push(field.name);
            if Shape::invoke(T::shape).check_path(path).is_ok() {
                stage(state, defaults, Shape::invoke(field.shape), path, edits)?;
            }
            path.pop();
        }
        Ok(())
    }

    let mut edits = Vec::new();
    for field in Shape::invoke(T::shape).fields() {
        let path = Path::parse(field.name)?;
        if !except.contains(&field.name) && !T::locked(&path) {
            stage(
                state,
                defaults,
                Shape::invoke(field.shape),
                &mut vec![field.name],
                &mut edits,
            )?;
        }
    }
    // Preserve the trait's map behavior for roots without named fields.
    if Shape::invoke(T::shape).fields().is_empty() {
        for name in state
            .all()?
            .keys()
            .filter(|name| !except.contains(&name.as_str()))
        {
            let path = Path::parse(name)?;
            if !T::locked(&path) {
                edits.push(state.edit(path.segments(), Some(defaults.get(&path)?))?);
            }
        }
    }
    for edit in edits {
        edit(state);
    }
    Ok(())
}
