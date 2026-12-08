use std::{
    marker::PhantomData,
    sync::{Arc, OnceLock},
};

use laravel::validation::{IntoRules, Rules};
use oxwire_core::__private::{Edit, ModelCodec, Shape, StaticShape};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::{Map, Value};

use crate::{
    LegacyRelation, Model, PathError, PhpArray, Result, Wire, WireModel,
    model::{self, LoadPolicy},
};

/// Declare which paths a legacy model shares with the browser.
///
/// ```
/// use laravel::validation::Rule;
/// use oxwire::{LegacyPolicy, LegacyRelation, LegacyRules};
/// struct EditPost;
/// impl LegacyPolicy for EditPost {
///     const CONNECTION: Option<Option<&'static str>> = Some(Some("archive"));
///     const RELATIONS: &'static [&'static str] = &["author"];
///     const RELATION_CODECS: &'static [LegacyRelation] = &[
///         LegacyRelation::one("author", "id", "App\\Models\\User"),
///     ];
///
///     fn rules() -> LegacyRules {
///         LegacyRules::default().field("title", [Rule::required()])
///     }
/// }
/// ```
pub trait LegacyPolicy: Send + 'static {
    /// A named connection override, or an explicit null connection marker.
    const CONNECTION: Option<Option<&'static str>> = None;
    /// Eager relation paths the model's declared legacy loader can restore.
    const RELATIONS: &'static [&'static str] = &[];
    /// Raw serialized relation members to synthesize with static labels.
    const RELATION_CODECS: &'static [LegacyRelation] = &[];

    /// Apply a declared application cast to edited values before validation or
    /// saving them. The default keeps raw input, including numeric text.
    ///
    /// ```
    /// use oxwire::{LegacyPolicy, LegacyRules, PathError, Rule};
    /// use serde_json::Value;
    /// struct EditTitle;
    /// impl LegacyPolicy for EditTitle {
    ///     fn rules() -> LegacyRules { LegacyRules::default().field("title", [Rule::required()]) }
    ///     fn cast(path: &str, value: Value) -> Result<Value, PathError> {
    ///         match (path, value) {
    ///             ("title", Value::String(title)) => Ok(Value::String(title.trim().into())),
    ///             (_, value) => Ok(value),
    ///         }
    ///     }
    /// }
    /// ```
    fn cast(_path: &str, value: Value) -> std::result::Result<Value, PathError> {
        Ok(value)
    }

    /// Build matching validation and disclosure rules, e.g. for `comments.*.body`.
    ///
    /// ```
    /// use oxwire::{LegacyPolicy, LegacyRules, Rule};
    /// struct EditTitle;
    /// impl LegacyPolicy for EditTitle {
    ///     fn rules() -> LegacyRules { LegacyRules::default().field("title", [Rule::required()]) }
    /// }
    /// ```
    fn rules() -> LegacyRules;
}

/// Rules for one explicitly opted-in legacy model.
///
/// ```
/// let rules = oxwire::LegacyRules::default().field("title", [oxwire::Rule::required()]);
/// ```
#[derive(Default)]
pub struct LegacyRules {
    paths: Vec<String>,
    rules: Rules,
}

impl LegacyRules {
    /// Share a field and declare its validation, e.g. `.field("title", [Rule::required()])`.
    ///
    /// ```
    /// let rules = oxwire::LegacyRules::default().field("comments.*.body", [oxwire::Rule::required()]);
    /// ```
    #[must_use]
    pub fn field<M>(mut self, path: impl Into<String>, rules: impl IntoRules<M>) -> Self {
        let path = path.into();
        self.rules = self.rules.field(path.clone(), rules);
        self.paths.push(path);
        self
    }

    /// Build the framework validator for the same set of paths.
    ///
    /// ```
    /// let validator = oxwire::LegacyRules::default().field("title", [oxwire::Rule::required()]).into_validator();
    /// ```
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
///
/// ```
/// # use oxwire::{LegacyModel, LegacyModels, LegacyPolicy, LegacyRules, Result, Rule, WireModel};
/// # #[derive(serde::Serialize)]
/// # struct Note { id: u64, title: &'static str }
/// # impl WireModel for Note {
/// #     type Key = u64;
/// #     fn wire_key(&self) -> u64 { self.id }
/// #     async fn load(_: u64) -> Result<Option<Self>> { Ok(None) }
/// # }
/// # struct EditTitle;
/// # impl LegacyPolicy for EditTitle {
/// #     fn rules() -> LegacyRules { LegacyRules::default().field("title", [Rule::required()]) }
/// # }
/// # let row = Note { id: 1, title: "Draft" };
/// let note = LegacyModel::<_, EditTitle>::new(row)?;
/// assert_eq!(note.attributes()["title"], "Draft");
/// # Ok::<(), laravel::Error>(())
/// ```
pub struct LegacyModel<T: WireModel + Serialize, P: LegacyPolicy> {
    model: Model<T>,
    attributes: Value,
    relations: Map<String, Value>,
    policy: PhantomData<fn() -> P>,
}

impl<T: WireModel + Serialize, P: LegacyPolicy> LegacyModel<T, P> {
    /// Build the rule-filtered projection from a loaded database row.
    ///
    /// ```
    /// # use oxwire::{LegacyModel, LegacyModels, LegacyPolicy, LegacyRules, Result, Rule, WireModel};
    /// # #[derive(serde::Serialize)]
    /// # struct Note { id: u64, title: &'static str }
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.id }
    /// #     async fn load(_: u64) -> Result<Option<Self>> { Ok(None) }
    /// # }
    /// # struct EditTitle;
    /// # impl LegacyPolicy for EditTitle {
    /// #     fn rules() -> LegacyRules { LegacyRules::default().field("title", [Rule::required()]) }
    /// # }
    /// # let row = Note { id: 1, title: "Draft" };
    /// let note = LegacyModel::<_, EditTitle>::new(row)?;
    /// assert_eq!(note.attributes()["title"], "Draft");
    /// # Ok::<(), laravel::Error>(())
    /// ```
    pub fn new(row: T) -> Result<Self> {
        let raw = serde_json::to_value(&row).map_err(|error| laravel::Error::new(500, error))?;
        let attributes = project_new(&P::rules(), &raw);
        let relations = P::RELATION_CODECS
            .iter()
            .filter_map(|relation| {
                let data = raw.get(relation.name)?;
                let attrs = attributes.get(relation.name)?;
                (!data.is_null() && !attrs.is_null())
                    .then(|| (relation.name.to_owned(), relation_carrier(relation, data, attrs)))
            })
            .collect();
        Ok(Self {
            model: Model::new(row),
            attributes,
            relations,
            policy: PhantomData,
        })
    }

    fn restore(key: T::Key, mut attributes: Value, required: bool) -> std::result::Result<Self, PathError> {
        let mut relations = Map::new();
        if let Some(fields) = attributes.as_object_mut() {
            for relation in P::RELATION_CODECS {
                if let Some(value) = fields.get_mut(relation.name)
                    && !value.is_null()
                {
                    let carrier = std::mem::take(value);
                    if !relation_ids_match(relation, &carrier) {
                        return Err(PathError::Protected);
                    }
                    *value = relation_visible(relation, &carrier);
                    relations.insert(relation.name.into(), carrier);
                }
            }
        }
        Ok(Self {
            model: Model::from_key(key, required, load_policy::<P>()),
            attributes: project(&P::rules(), &attributes, &mut Vec::new()).unwrap_or_else(empty),
            relations,
            policy: PhantomData,
        })
    }

    fn snapshot_attributes(&self) -> Value {
        let mut value = project(&P::rules(), &self.attributes, &mut Vec::new()).unwrap_or_else(empty);
        if let Some(fields) = value.as_object_mut() {
            for relation in P::RELATION_CODECS {
                if let Some(overlay) = fields.get_mut(relation.name)
                    && let Some(carrier) = self.relations.get(relation.name)
                {
                    *overlay = relation_overlay(relation, carrier, overlay);
                }
            }
        }
        value
    }

    /// Read one explicitly cast edited attribute for application use.
    ///
    /// ```
    /// # use oxwire::{LegacyModel, LegacyModels, LegacyPolicy, LegacyRules, Result, Rule, WireModel};
    /// # #[derive(serde::Serialize)]
    /// # struct Note { id: u64, title: &'static str }
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.id }
    /// #     async fn load(_: u64) -> Result<Option<Self>> { Ok(None) }
    /// # }
    /// # struct EditTitle;
    /// # impl LegacyPolicy for EditTitle {
    /// #     fn rules() -> LegacyRules { LegacyRules::default().field("title", [Rule::required()]) }
    /// # }
    /// # let row = Note { id: 1, title: "Draft" };
    /// let note = LegacyModel::<_, EditTitle>::new(row)?;
    /// assert_eq!(note.cast("title").unwrap(), "Draft");
    /// # Ok::<(), laravel::Error>(())
    /// ```
    pub fn cast(&self, path: &str) -> std::result::Result<Value, PathError> {
        let path = crate::Path::parse(path)?;
        if !P::rules().allows(&path.segments().iter().map(|s| (*s).into()).collect::<Vec<_>>()) {
            return Err(PathError::LegacyRule);
        }
        let name = path.segments().join(".");
        P::cast(&name, self.get(&path)?)
    }

    /// Get the original database record, independent of the edited attributes.
    ///
    /// ```
    /// # use oxwire::{LegacyModel, LegacyModels, LegacyPolicy, LegacyRules, Result, Rule, WireModel};
    /// # #[derive(serde::Serialize)]
    /// # struct Note { id: u64, title: &'static str }
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.id }
    /// #     async fn load(_: u64) -> Result<Option<Self>> { Ok(None) }
    /// # }
    /// # struct EditTitle;
    /// # impl LegacyPolicy for EditTitle {
    /// #     fn rules() -> LegacyRules { LegacyRules::default().field("title", [Rule::required()]) }
    /// # }
    /// # let row = Note { id: 1, title: "Draft" };
    /// let note = LegacyModel::<_, EditTitle>::new(row)?;
    /// assert_eq!(note.record()?.id, 1);
    /// # Ok::<(), laravel::Error>(())
    /// ```
    pub fn record(&self) -> Result<&T> {
        self.model.get()
    }

    /// View the rule-filtered attributes and relations, including unsaved edits.
    ///
    /// ```
    /// # use oxwire::{LegacyModel, LegacyModels, LegacyPolicy, LegacyRules, Result, Rule, WireModel};
    /// # #[derive(serde::Serialize)]
    /// # struct Note { id: u64, title: &'static str }
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.id }
    /// #     async fn load(_: u64) -> Result<Option<Self>> { Ok(None) }
    /// # }
    /// # struct EditTitle;
    /// # impl LegacyPolicy for EditTitle {
    /// #     fn rules() -> LegacyRules { LegacyRules::default().field("title", [Rule::required()]) }
    /// # }
    /// # let row = Note { id: 1, title: "Draft" };
    /// let note = LegacyModel::<_, EditTitle>::new(row)?;
    /// assert!(note.attributes().get("id").is_none());
    /// # Ok::<(), laravel::Error>(())
    /// ```
    pub fn attributes(&self) -> &Value {
        &self.attributes
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Data<K> {
    key: K,
    attributes: Value,
}

impl<T: WireModel + Serialize, P: LegacyPolicy> Serialize for LegacyModel<T, P> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.model.note_unresolved_mount();
        Data {
            key: self.model.key(),
            attributes: self.snapshot_attributes(),
        }
        .serialize(serializer)
    }
}

impl<'de, T: WireModel + Serialize, P: LegacyPolicy> Deserialize<'de> for LegacyModel<T, P> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let data = Data::<T::Key>::deserialize(deserializer)?;
        Self::restore(data.key, data.attributes, true).map_err(D::Error::custom)
    }
}

impl<T: WireModel + Serialize, P: LegacyPolicy> Wire for LegacyModel<T, P> {
    const __STATIC_SHAPE: StaticShape = StaticShape::TOKENS;

    fn shape() -> Shape {
        Shape::TypedModel(codec::<T, P>(false))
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
        if let Some(relation) = P::RELATION_CODECS
            .iter()
            .find(|relation| path.first() == Some(&relation.name))
        {
            let minimum = if relation.codec.collection.is_some() { 3 } else { 2 };
            if path.get(minimum - 1) == Some(&relation.key) {
                return Err(PathError::Protected);
            }
            if path.len() < minimum
                || self
                    .get(&crate::Path::parse(&path[..minimum - 1].join("."))?)
                    .is_err()
            {
                return Err(PathError::Protected);
            }
        }
        if path.is_empty()
            && let Some(incoming) = value.as_ref().and_then(Value::as_object)
        {
            for relation in P::RELATION_CODECS {
                if let Some(projection) = incoming.get(relation.name)
                    && self.attributes.get(relation.name) != Some(projection)
                {
                    return Err(PathError::Protected);
                }
            }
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
        if path.is_empty()
            && let Some(next) = next.as_object_mut()
        {
            for relation in P::RELATION_CODECS {
                if let Some(current) = self.attributes.get(relation.name) {
                    next.insert(relation.name.into(), current.clone());
                }
            }
        }
        let safe = project(&rules, &next, &mut Vec::new()).unwrap_or_else(empty);
        if safe != next {
            return Err(PathError::LegacyRule);
        }
        Ok(Box::new(move |state| state.attributes = next))
    }
}

fn load_policy<P: LegacyPolicy>() -> LoadPolicy {
    LoadPolicy {
        legacy: true,
        connection: P::CONNECTION.flatten(),
        relations: P::RELATIONS,
    }
}

fn codec<T: WireModel, P: LegacyPolicy>(many: bool) -> ModelCodec {
    ModelCodec {
        model: if many {
            model::class::<T>()
        } else {
            model::alias::<T>()
        },
        collection: many.then_some(T::PHP_COLLECTION),
        row_alias: many.then_some(model::alias::<T>()),
        legacy: true,
        connection: P::CONNECTION,
        relations: P::RELATIONS,
        relation_codecs: P::RELATION_CODECS,
        keyless: false,
    }
}

fn project_new(rules: &LegacyRules, raw: &Value) -> Value {
    let mut visible = project(rules, raw, &mut Vec::new()).unwrap_or_else(empty);
    for field in &rules.paths {
        if !field.contains('.')
            && field != "*"
            && visible.get(field).is_none()
            && let Some(fields) = visible.as_object_mut()
        {
            fields.insert(field.clone(), Value::Null);
        }
    }
    visible
}

impl<T: WireModel + Serialize, P: LegacyPolicy> Clone for LegacyModel<T, P> {
    fn clone(&self) -> Self {
        Self {
            model: self.model.clone(),
            attributes: self.attributes.clone(),
            relations: self.relations.clone(),
            policy: PhantomData,
        }
    }
}

/// A rule-filtered editable model collection. Identity and membership remain
/// server-owned. Missing rows are dropped during hydration.
///
/// ```
/// # use oxwire::{LegacyModel, LegacyModels, LegacyPolicy, LegacyRules, Result, Rule, WireModel};
/// # #[derive(serde::Serialize)]
/// # struct Note { id: u64, title: &'static str }
/// # impl WireModel for Note {
/// #     type Key = u64;
/// #     fn wire_key(&self) -> u64 { self.id }
/// #     async fn load(_: u64) -> Result<Option<Self>> { Ok(None) }
/// # }
/// # struct EditTitle;
/// # impl LegacyPolicy for EditTitle {
/// #     fn rules() -> LegacyRules { LegacyRules::default().field("title", [Rule::required()]) }
/// # }
/// # let row = Note { id: 1, title: "Draft" };
/// let notes = LegacyModels::<_, EditTitle>::from_rows([row])?;
/// assert!(notes.entries().get(0).is_some());
/// # Ok::<(), laravel::Error>(())
/// ```
pub struct LegacyModels<T: WireModel + Serialize, P: LegacyPolicy> {
    rows: PhpArray<LegacyModel<T, P>>,
    filtered: Arc<OnceLock<PhpArray<LegacyModel<T, P>>>>,
}

impl<T: WireModel + Serialize, P: LegacyPolicy> LegacyModels<T, P> {
    /// Construct a collection from loaded rows in key order.
    ///
    /// ```
    /// # use oxwire::{LegacyModel, LegacyModels, LegacyPolicy, LegacyRules, Result, Rule, WireModel};
    /// # #[derive(serde::Serialize)]
    /// # struct Note { id: u64, title: &'static str }
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.id }
    /// #     async fn load(_: u64) -> Result<Option<Self>> { Ok(None) }
    /// # }
    /// # struct EditTitle;
    /// # impl LegacyPolicy for EditTitle {
    /// #     fn rules() -> LegacyRules { LegacyRules::default().field("title", [Rule::required()]) }
    /// # }
    /// # let row = Note { id: 1, title: "Draft" };
    /// let notes = LegacyModels::<_, EditTitle>::from_rows([row])?;
    /// assert!(notes.entries().get(0).is_some());
    /// # Ok::<(), laravel::Error>(())
    /// ```
    pub fn from_rows(rows: impl IntoIterator<Item = T>) -> Result<Self> {
        let mut entries = PhpArray::default();
        for (index, row) in rows.into_iter().enumerate() {
            let key = i64::try_from(index).map_err(|error| laravel::Error::new(500, error))?;
            entries.insert(key, LegacyModel::new(row)?);
        }
        Ok(Self {
            rows: entries,
            filtered: Arc::default(),
        })
    }

    /// Borrow the filtered collection of model edits.
    ///
    /// ```
    /// # use oxwire::{LegacyModel, LegacyModels, LegacyPolicy, LegacyRules, Result, Rule, WireModel};
    /// # #[derive(serde::Serialize)]
    /// # struct Note { id: u64, title: &'static str }
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.id }
    /// #     async fn load(_: u64) -> Result<Option<Self>> { Ok(None) }
    /// # }
    /// # struct EditTitle;
    /// # impl LegacyPolicy for EditTitle {
    /// #     fn rules() -> LegacyRules { LegacyRules::default().field("title", [Rule::required()]) }
    /// # }
    /// # let row = Note { id: 1, title: "Draft" };
    /// let notes = LegacyModels::<_, EditTitle>::from_rows([row])?;
    /// assert!(notes.entries().get(0).is_some());
    /// # Ok::<(), laravel::Error>(())
    /// ```
    pub fn entries(&self) -> &PhpArray<LegacyModel<T, P>> {
        self.filtered.get().unwrap_or(&self.rows)
    }
}

impl<T: WireModel + Serialize, P: LegacyPolicy> Default for LegacyModels<T, P> {
    fn default() -> Self {
        Self {
            rows: PhpArray::default(),
            filtered: Arc::default(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(bound(deserialize = "K: serde::de::DeserializeOwned"))]
struct ManyData<K> {
    keys: Vec<K>,
    attributes: PhpArray<Data<K>>,
}

impl<T: WireModel + Serialize, P: LegacyPolicy> Serialize for LegacyModels<T, P> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let rules = P::rules();
        let mut data = ManyData {
            keys: Vec::new(),
            attributes: PhpArray::default(),
        };
        for (index, row) in self.entries().iter() {
            row.model.note_unresolved_mount();
            let key = row.model.key().clone();
            data.keys.push(key.clone());
            if !rules.paths.is_empty() {
                data.attributes.insert(
                    index,
                    Data {
                        key,
                        attributes: row.snapshot_attributes(),
                    },
                );
            }
        }
        data.serialize(serializer)
    }
}

impl<'de, T: WireModel + Serialize, P: LegacyPolicy> Deserialize<'de> for LegacyModels<T, P> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let data = ManyData::<T::Key>::deserialize(deserializer)?;
        let mut rows = PhpArray::default();
        if data.attributes.iter().next().is_none() {
            for (index, key) in data.keys.into_iter().enumerate() {
                rows.insert(
                    i64::try_from(index).map_err(D::Error::custom)?,
                    LegacyModel::<T, P>::restore(key, empty(), false).map_err(D::Error::custom)?,
                );
            }
        } else {
            if !data
                .attributes
                .iter()
                .map(|(_, item)| &item.key)
                .eq(data.keys.iter())
            {
                return Err(D::Error::custom(
                    "legacy model collection keys and attributes disagree",
                ));
            }
            for (index, item) in data.attributes.iter() {
                rows.insert(
                    index,
                    LegacyModel::<T, P>::restore(item.key.clone(), item.attributes.clone(), false)
                        .map_err(D::Error::custom)?,
                );
            }
        }
        let filtered = Arc::<OnceLock<PhpArray<LegacyModel<T, P>>>>::default();
        model::after_restore({
            let filtered = filtered.clone();
            let rows = rows.clone();
            move || {
                let mut live = PhpArray::default();
                for (key, row) in rows.iter() {
                    if row.model.is_loaded() {
                        live.insert(key, row.clone());
                    }
                }
                let _ = filtered.set(live);
            }
        });
        Ok(Self { rows, filtered })
    }
}

impl<T: WireModel + Serialize, P: LegacyPolicy> Wire for LegacyModels<T, P> {
    const __STATIC_SHAPE: StaticShape = StaticShape::TOKENS;

    fn shape() -> Shape {
        Shape::TypedModel(codec::<T, P>(true))
    }

    fn read(&self, path: &[&str]) -> std::result::Result<Value, PathError> {
        if let Some((head, tail)) = path.split_first() {
            return self.entries().get(*head).ok_or(PathError::LegacyRule)?.read(tail);
        }
        if P::rules().paths.is_empty() {
            return Ok(Value::Array(Vec::new()));
        }
        self.entries().read(path)
    }

    fn edit(&self, path: &[&str], value: Option<Value>) -> std::result::Result<Edit<Self>, PathError> {
        let Some((head, tail)) = path.split_first() else {
            return Err(PathError::Protected);
        };
        if tail.is_empty() {
            return Err(PathError::Protected);
        }
        let mut row = self.entries().get(*head).cloned().ok_or(PathError::LegacyRule)?;
        row.edit(tail, value)?(&mut row);
        let key = (*head).to_owned();
        Ok(Box::new(move |state| {
            let filtered = std::mem::take(&mut state.filtered);
            match Arc::try_unwrap(filtered) {
                Ok(filtered) => {
                    if let Some(rows) = filtered.into_inner() {
                        state.rows = rows;
                    }
                }
                Err(shared) => {
                    if let Some(rows) = shared.get() {
                        state.rows = rows.clone();
                    }
                }
            }
            state.rows.insert(key.as_str(), row);
        }))
    }
}

fn relation_carrier(relation: &LegacyRelation, raw: &Value, attrs: &Value) -> Value {
    if relation.codec.collection.is_some() {
        let keys: Vec<_> = raw
            .as_array()
            .into_iter()
            .flatten()
            .map(|child| child.get(relation.key).cloned().unwrap_or(Value::Null))
            .collect();
        let rows: Vec<_> = attrs
            .as_array()
            .into_iter()
            .flatten()
            .zip(keys.iter())
            .map(|(value, key)| serde_json::json!({"key": key, "attributes": value}))
            .collect();
        serde_json::json!({"keys": keys, "attributes": rows})
    } else {
        serde_json::json!({"key": raw.get(relation.key), "attributes": attrs})
    }
}

fn relation_ids_match(relation: &LegacyRelation, carrier: &Value) -> bool {
    let matches_row = |row: &Value, key: Option<&Value>| {
        row.get("attributes")
            .and_then(|attrs| attrs.get(relation.key))
            .is_none_or(|projected| Some(projected) == key)
    };
    if relation.codec.collection.is_some() {
        let Some(keys) = carrier.get("keys").and_then(Value::as_array) else {
            return false;
        };
        let Some(rows) = carrier.get("attributes").and_then(Value::as_array) else {
            return false;
        };
        rows.iter().enumerate().all(|(i, row)| {
            row.get("key") == keys.as_slice().get(i) && matches_row(row, keys.as_slice().get(i))
        })
    } else {
        matches_row(carrier, carrier.get("key"))
    }
}

fn relation_visible(relation: &LegacyRelation, carrier: &Value) -> Value {
    let attributes = carrier.get("attributes");
    if relation.codec.collection.is_some() {
        Value::Array(
            attributes
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|item| item.get("attributes").cloned().unwrap_or(Value::Null))
                .collect(),
        )
    } else {
        attributes.cloned().unwrap_or(Value::Null)
    }
}

fn relation_overlay(relation: &LegacyRelation, carrier: &Value, overlay: &Value) -> Value {
    if relation.codec.collection.is_some() {
        let keys = carrier.get("keys").and_then(Value::as_array);
        let rows: Vec<_> = overlay
            .as_array()
            .into_iter()
            .flatten()
            .zip(keys.into_iter().flatten())
            .map(|(value, key)| serde_json::json!({"key": key, "attributes": value}))
            .collect();
        serde_json::json!({"keys": keys, "attributes": rows})
    } else {
        serde_json::json!({"key": carrier.get("key"), "attributes": overlay})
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
