use std::marker::PhantomData;

use laravel::validation::{IntoRules, Rules};
use oxwire_core::__private::{Edit, Shape};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::{Model, PathError, Result, Wire, WireModel};

/// Declare which paths a legacy model shares with the browser.
///
/// ```
/// use laravel::validation::Rule;
/// use oxwire::{LegacyPolicy, LegacyRules};
/// struct EditPost;
/// impl LegacyPolicy for EditPost {
///     fn rules() -> LegacyRules {
///         LegacyRules::default().field("title", [Rule::required()])
///     }
/// }
/// ```
pub trait LegacyPolicy: Send + 'static {
    /// Build matching validation and disclosure rules, e.g. for `comments.*.body`.
    fn rules() -> LegacyRules;
}

/// Rules for one explicitly opted-in legacy model.
#[derive(Default)]
pub struct LegacyRules {
    paths: Vec<String>,
    rules: Rules,
}

impl LegacyRules {
    /// Share a field and declare its validation, e.g. `.field("title", [Rule::required()])`.
    #[must_use]
    pub fn field<M>(mut self, path: impl Into<String>, rules: impl IntoRules<M>) -> Self {
        let path = path.into();
        self.rules = self.rules.field(path.clone(), rules);
        self.paths.push(path);
        self
    }

    /// Build the framework validator for the same set of paths.
    pub fn into_validator(self) -> Rules {
        self.rules
    }

    fn allows(&self, path: &[String]) -> bool {
        self.paths.iter().any(|rule| matches_path(rule, path, false))
    }

    fn contains(&self, path: &[String]) -> bool {
        self.paths.iter().any(|rule| matches_path(rule, path, true))
    }
}

/// A model with an explicitly rule-filtered editable projection.
///
/// Setting properties on this wrapper only edits its projection. Validate
/// and save those values explicitly in an action. Unlike a normal `Model<T>`,
/// each listed attribute or relation leaf is visible to the browser.
pub struct LegacyModel<T: WireModel + Serialize, P: LegacyPolicy> {
    model: Model<T>,
    attributes: Value,
    policy: PhantomData<P>,
}

impl<T: WireModel + Serialize, P: LegacyPolicy> LegacyModel<T, P> {
    /// Build the rule-filtered projection from a loaded database row.
    pub fn new(row: T) -> Result<Self> {
        let raw = serde_json::to_value(&row).map_err(|error| laravel::Error::new(500, error))?;
        let attributes = project(&P::rules(), &raw, &mut Vec::new()).unwrap_or_else(empty);
        Ok(Self {
            model: Model::new(row),
            attributes,
            policy: PhantomData,
        })
    }

    /// Get the original database record, independent of the edited attributes.
    pub fn record(&self) -> Result<&T> {
        self.model.get()
    }

    /// View the rule-filtered attributes and relations, including unsaved edits.
    pub fn attributes(&self) -> &Value {
        &self.attributes
    }
}

#[derive(Serialize, Deserialize)]
struct Data<K> {
    key: K,
    attributes: Value,
}

impl<T: WireModel + Serialize, P: LegacyPolicy> Serialize for LegacyModel<T, P> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        Data {
            key: self.model.key(),
            attributes: project(&P::rules(), &self.attributes, &mut Vec::new()).unwrap_or_else(empty),
        }
        .serialize(serializer)
    }
}

impl<'de, T: WireModel + Serialize, P: LegacyPolicy> Deserialize<'de> for LegacyModel<T, P> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let Data {
            key: model,
            attributes,
        } = Data::<Model<T>>::deserialize(deserializer)?;
        Ok(Self {
            model,
            attributes: project(&P::rules(), &attributes, &mut Vec::new()).unwrap_or_else(empty),
            policy: PhantomData,
        })
    }
}

impl<T: WireModel + Serialize, P: LegacyPolicy> Wire for LegacyModel<T, P> {
    fn shape() -> Shape {
        Shape::LegacyModel
    }

    fn read(&self, path: &[&str]) -> std::result::Result<Value, PathError> {
        let mut current = &self.attributes;
        for segment in path {
            current = if let Some(values) = current.as_array() {
                segment
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| values.as_slice().get(index))
            } else {
                current.get(segment)
            }
            .ok_or(PathError::LegacyRule)?;
        }
        Ok(current.clone())
    }

    fn edit(&self, path: &[&str], value: Option<Value>) -> std::result::Result<Edit<Self>, PathError> {
        if path.is_empty() && !value.as_ref().is_some_and(Value::is_object) {
            return Err(PathError::LegacyRule);
        }
        let rules = P::rules();
        let mut absolute = path.iter().map(|part| (*part).to_owned()).collect();
        if let Some(value) = &value {
            if !allowed_tree(&rules, value, &mut absolute) {
                return Err(PathError::LegacyRule);
            }
        } else if path.is_empty() || !rules.allows(&absolute) {
            return Err(PathError::LegacyRule);
        }
        let mut next = self.attributes.clone();
        write(&mut next, path, value)?;
        let safe = project(&rules, &next, &mut Vec::new()).unwrap_or_else(empty);
        if safe != next {
            return Err(PathError::LegacyRule);
        }
        Ok(Box::new(move |state| state.attributes = next))
    }
}

fn empty() -> Value {
    Value::Object(Map::new())
}

fn matches_path(rule: &str, path: &[String], prefix: bool) -> bool {
    let parts: Vec<_> = rule.split('.').collect();
    (prefix && path.len() <= parts.len() || parts.len() == path.len())
        && parts
            .into_iter()
            .zip(path)
            .all(|(rule, part)| rule == part || (rule == "*" && part.parse::<usize>().is_ok()))
}

// Livewire v4.4.11, SupportLegacyModels::getRulesFor (MIT). A container
// rule alone is not authority for its children.
fn project(rules: &LegacyRules, raw: &Value, path: &mut Vec<String>) -> Option<Value> {
    if !rules.contains(path) {
        return None;
    }
    match raw {
        Value::Object(values) => {
            let attrs: Map<_, _> = values
                .iter()
                .filter_map(|(name, value)| {
                    path.push(name.clone());
                    let allowed = project(rules, value, path);
                    path.pop();
                    allowed.map(|value| (name.clone(), value))
                })
                .collect();
            (!attrs.is_empty() || rules.allows(path)).then_some(Value::Object(attrs))
        }
        Value::Array(values) => {
            let mut projected = Vec::new();
            for (index, value) in values.iter().enumerate() {
                path.push(index.to_string());
                let allowed = project(rules, value, path);
                path.pop();
                // Preserve wildcard indices without disclosing unrelated rows.
                if let Some(value) = allowed {
                    projected.resize(index, Value::Null);
                    projected.push(value);
                }
            }
            (!projected.is_empty() || rules.allows(path)).then_some(Value::Array(projected))
        }
        _ => rules.allows(path).then(|| raw.clone()),
    }
}

fn allowed_tree(rules: &LegacyRules, node: &Value, path: &mut Vec<String>) -> bool {
    match node {
        Value::Object(values) if !values.is_empty() => values.iter().all(|(name, value)| {
            path.push(name.clone());
            let allowed = allowed_tree(rules, value, path);
            path.pop();
            allowed
        }),
        Value::Array(values) if !values.is_empty() => values.iter().enumerate().all(|(index, value)| {
            path.push(index.to_string());
            let allowed = allowed_tree(rules, value, path);
            path.pop();
            allowed
        }),
        Value::Object(_) if path.is_empty() => true,
        _ => rules.allows(path),
    }
}

fn write(node: &mut Value, path: &[&str], replacement: Option<Value>) -> std::result::Result<(), PathError> {
    let Some((head, tail)) = path.split_first() else {
        *node = replacement.ok_or(PathError::LegacyRule)?;
        return Ok(());
    };
    if let Some(values) = node.as_object_mut() {
        if tail.is_empty() && replacement.is_none() {
            values.shift_remove(*head);
            return Ok(());
        }
        return write(
            values.entry((*head).to_owned()).or_insert_with(empty),
            tail,
            replacement,
        );
    }
    if let Some(values) = node.as_array_mut() {
        let index = head.parse::<usize>().map_err(|_| PathError::LegacyRule)?;
        if index == values.len() && replacement.is_some() {
            values.push(empty());
        }
        if index >= values.len() {
            return Err(PathError::LegacyRule);
        }
        if tail.is_empty() && replacement.is_none() {
            values.remove(index);
            return Ok(());
        }
        return write(&mut values[index], tail, replacement);
    }
    Err(PathError::LegacyRule)
}

pub(crate) fn contains_legacy(shape: Shape, path: &[&str]) -> bool {
    use std::collections::BTreeSet;

    fn walk(shape: Shape, path: &[&str], visited: &mut BTreeSet<&'static str>) -> bool {
        match (shape, path.split_first()) {
            (Shape::LegacyModel, _) => true,
            (Shape::Option(inner), _) => walk(inner(), path, visited),
            (
                Shape::List(inner) | Shape::Map(inner) | Shape::OrderedMap(inner) | Shape::Ordered(_, inner),
                Some((_, rest)),
            ) => walk(inner(), rest, visited),
            (
                Shape::List(inner) | Shape::Map(inner) | Shape::OrderedMap(inner) | Shape::Ordered(_, inner),
                None,
            ) => walk(inner(), &[], visited),
            (Shape::Struct { fields, .. }, Some((head, rest))) => fields
                .iter()
                .find(|field| field.name == *head)
                .is_some_and(|field| walk((field.shape)(), rest, visited)),
            (Shape::Struct { name, fields, .. }, None) => {
                visited.insert(name) && fields.iter().any(|field| walk((field.shape)(), &[], visited))
            }
            _ => false,
        }
    }

    walk(shape, path, &mut BTreeSet::new())
}
