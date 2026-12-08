use std::{
    any::{Any, TypeId},
    cell::RefCell,
    collections::HashMap,
    future::Future,
    hash::Hash,
    pin::Pin,
    sync::{Arc, OnceLock},
};

use oxwire_core::__private::{Edit, ModelCodec, Shape, StaticShape, leaf_get};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{DeserializeOwned, Error as _},
};
use serde_json::Value;

use crate::{PathError, Result, Wire};

/// A model that can be restored by its database key, independently of route binding.
///
/// ```
/// use oxwire::WireModel;
/// struct Note(u64);
/// impl WireModel for Note {
///     type Key = u64;
///     const PHP_CLASS: Option<&'static str> = Some("App\\Models\\Note");
///     const MORPH_ALIAS: Option<&'static str> = Some("note");
///     const PHP_COLLECTION: &'static str = "Illuminate\\Database\\Eloquent\\Collection";
///     fn wire_key(&self) -> u64 { self.0 }
///     async fn load(key: u64) -> oxwire::Result<Option<Self>> { Ok(Some(Note(key))) }
/// }
/// ```
pub trait WireModel: Sized + Send + Sync + 'static {
    /// Database primary key type, e.g. `u64` or `String`.
    type Key: Serialize + DeserializeOwned + Clone + Eq + Hash + Send + Sync + 'static;
    /// Optional PHP class name. The default is the Rust model type name.
    const PHP_CLASS: Option<&'static str> = None;
    /// Optional model morph label used by modern models and single legacy models.
    const MORPH_ALIAS: Option<&'static str> = None;
    /// PHP collection class name.
    const PHP_COLLECTION: &'static str = "Illuminate\\Database\\Eloquent\\Collection";

    /// Construct explicitly supported unsaved state, without querying for a key.
    ///
    /// ```
    /// # use oxwire::{Result, WireModel};
    /// # struct Note(Option<u64>);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0.unwrap_or_default() }
    /// #     fn new_unsaved() -> Option<Self> { Some(Note(None)) }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok((key == 5).then_some(Note(Some(key)))) }
    /// # }
    /// assert!(Note::new_unsaved().is_some());
    /// ```
    fn new_unsaved() -> Option<Self> {
        None
    }

    /// Restore a legacy model graph through an application-declared loader.
    /// Override this to support a nondefault connection or eager relations.
    ///
    /// ```
    /// # use oxwire::{Result, WireModel};
    /// # struct Note(Option<u64>);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0.unwrap_or_default() }
    /// #     fn new_unsaved() -> Option<Self> { Some(Note(None)) }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok((key == 5).then_some(Note(Some(key)))) }
    /// # }
    /// # async fn example() -> oxwire::Result<()> {
    /// let rows = Note::load_legacy(vec![5], None, &[]).await?;
    /// assert_eq!(rows.len(), 1);
    /// # Ok(())
    /// # }
    /// ```
    fn load_legacy(
        keys: Vec<Self::Key>,
        connection: Option<&'static str>,
        relations: &'static [&'static str],
    ) -> impl Future<Output = Result<Vec<Self>>> + Send {
        async move {
            if connection.is_some() || !relations.is_empty() {
                return Err(laravel::abort_with(500, "Legacy model loader not registered"));
            }
            crate::runtime::user_callback_async(async { Self::load_many(keys).await }).await?
        }
    }

    /// Read the database key. A custom route binding key is not used.
    ///
    /// ```
    /// # use oxwire::{Result, WireModel};
    /// # struct Note(Option<u64>);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0.unwrap_or_default() }
    /// #     fn new_unsaved() -> Option<Self> { Some(Note(None)) }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok((key == 5).then_some(Note(Some(key)))) }
    /// # }
    /// assert_eq!(Note(Some(5)).wire_key(), 5);
    /// ```
    fn wire_key(&self) -> Self::Key;

    /// Restore one model, returning `None` if its row no longer exists.
    ///
    /// ```
    /// # use oxwire::{Result, WireModel};
    /// # struct Note(Option<u64>);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0.unwrap_or_default() }
    /// #     fn new_unsaved() -> Option<Self> { Some(Note(None)) }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok((key == 5).then_some(Note(Some(key)))) }
    /// # }
    /// # async fn example() -> oxwire::Result<()> {
    /// assert!(Note::load(5).await?.is_some());
    /// # Ok(())
    /// # }
    /// ```
    fn load(key: Self::Key) -> impl Future<Output = Result<Option<Self>>> + Send;

    /// Restore a batch. The default calls `load`. The framework model derive
    /// uses a primary-key query, not route model binding.
    ///
    /// Both snapshot restoration and action binding use this method. If you
    /// override it, enforce applicable tenant and soft-delete visibility
    /// filters here too. Omit scoped-out rows so action binding treats them as
    /// missing (404), rather than revealing their existence with a later 403.
    ///
    /// ```
    /// # use oxwire::{Result, WireModel};
    /// # struct Note(Option<u64>);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0.unwrap_or_default() }
    /// #     fn new_unsaved() -> Option<Self> { Some(Note(None)) }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok((key == 5).then_some(Note(Some(key)))) }
    /// # }
    /// # async fn example() -> oxwire::Result<()> {
    /// let rows = Note::load_many(vec![5, 6]).await?;
    /// assert_eq!(rows.len(), 1);
    /// # Ok(())
    /// # }
    /// ```
    fn load_many(keys: Vec<Self::Key>) -> impl Future<Output = Result<Vec<Self>>> + Send {
        async move {
            let mut rows = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(model) =
                    crate::runtime::user_callback_async(async { Self::load(key).await }).await??
                {
                    rows.push(model);
                }
            }
            Ok(rows)
        }
    }
}

pub(crate) fn class<T: WireModel>() -> &'static str {
    T::PHP_CLASS.unwrap_or_else(|| {
        let name = std::any::type_name::<T>();
        let (name, _) = name.split_once('<').unwrap_or((name, ""));
        name.rsplit("::").next().unwrap_or(name)
    })
}

pub(crate) fn alias<T: WireModel>() -> &'static str {
    T::MORPH_ALIAS.unwrap_or_else(class::<T>)
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) struct LoadPolicy {
    pub(crate) legacy: bool,
    pub(crate) connection: Option<&'static str>,
    pub(crate) relations: &'static [&'static str],
}

type Cell<T> = Arc<OnceLock<Arc<T>>>;

/// A key-only, locked wire property holding a request-local model.
///
/// A direct `Model<T>` or `Option<Model<T>>` action parameter instead takes
/// a browser-supplied key. Authorize the current user against the loaded row
/// before reading or mutating it on their behalf.
///
/// Use `Option<Model<Post>>` in a component with a derived `Default`. Set it
/// from a loaded row in `mount`, for example `self.post = Some(Model::new(post))`.
///
/// ```
/// # use oxwire::{Model, Models, ModelState, Result, WireModel};
/// # struct Note(u64);
/// # impl WireModel for Note {
/// #     type Key = u64;
/// #     fn wire_key(&self) -> u64 { self.0 }
/// #     async fn load(key: u64) -> Result<Option<Self>> { Ok(Some(Note(key))) }
/// # }
/// let note = Model::new(Note(42));
/// assert_eq!(*note.key(), 42);
/// ```
pub struct Model<T: WireModel> {
    key: T::Key,
    cell: Cell<T>,
}

impl<T: WireModel> Model<T> {
    /// Wrap an already loaded row, e.g. `Model::new(post)`.
    ///
    /// ```
    /// # use oxwire::{Model, Models, ModelState, Result, WireModel};
    /// # struct Note(u64);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0 }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok(Some(Note(key))) }
    /// # }
    /// let note = Model::new(Note(42));
    /// assert_eq!(*note.key(), 42);
    /// ```
    pub fn new(row: T) -> Self {
        Self {
            key: row.wire_key(),
            cell: Arc::new(OnceLock::from(Arc::new(row))),
        }
    }

    pub(crate) fn from_key(key: T::Key, required: bool, policy: LoadPolicy) -> Self {
        let cell = COLLECT
            .with(|batches| {
                batches
                    .borrow_mut()
                    .as_mut()
                    .map(|batches| batches.register::<T>(&key, required, policy))
            })
            .unwrap_or_default();
        Self { key, cell }
    }

    pub(crate) fn action_argument(key: T::Key, batches: &mut Batches) -> Self {
        let cell = batches.register::<T>(&key, true, LoadPolicy::default());
        Self { key, cell }
    }

    pub(crate) fn is_loaded(&self) -> bool {
        self.cell.get().is_some()
    }

    /// Borrow the database key without loading the model.
    ///
    /// ```
    /// # use oxwire::{Model, Models, ModelState, Result, WireModel};
    /// # struct Note(u64);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0 }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok(Some(Note(key))) }
    /// # }
    /// let note = Model::new(Note(42));
    /// assert_eq!(*note.key(), 42);
    /// ```
    pub fn key(&self) -> &T::Key {
        &self.key
    }

    /// Borrow the row, e.g. `post.get()?.title`. Update hydration resolves
    /// model properties before hooks run. Action binding resolves model
    /// arguments before typed authorization policies and the action body.
    ///
    /// ```
    /// # use oxwire::{Model, Models, ModelState, Result, WireModel};
    /// # struct Note(u64);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0 }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok(Some(Note(key))) }
    /// # }
    /// let note = Model::new(Note(42));
    /// assert_eq!(note.get()?.0, 42);
    /// # Ok::<(), laravel::Error>(())
    /// ```
    pub fn get(&self) -> Result<&T> {
        self.cell
            .get()
            .map(Arc::as_ref)
            .ok_or_else(|| laravel::abort_with(500, "Accessed an unresolved Oxwire model"))
    }
}

impl<T: WireModel> Clone for Model<T> {
    fn clone(&self) -> Self {
        Self {
            key: self.key.clone(),
            cell: self.cell.clone(),
        }
    }
}

impl<T: WireModel> Model<T> {
    pub(crate) fn note_unresolved_mount(&self) {
        if self.cell.get().is_none() {
            MOUNT_UNRESOLVED.with(|probe| {
                if probe.get().is_some() {
                    probe.set(Some(true));
                }
            });
        }
    }
}

impl<T: WireModel> Serialize for Model<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.note_unresolved_mount();
        self.key.serialize(serializer)
    }
}

impl<'de, T: WireModel> Deserialize<'de> for Model<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let key = T::Key::deserialize(deserializer)?;
        Ok(Self::from_key(key, true, LoadPolicy::default()))
    }
}

impl<T: WireModel> Wire for Model<T> {
    const __STATIC_SHAPE: StaticShape = StaticShape::TOKENS;

    fn shape() -> Shape {
        Shape::TypedModel(ModelCodec::identity(alias::<T>()))
    }

    fn read(&self, path: &[&str]) -> std::result::Result<Value, PathError> {
        leaf_get(&(), path)
    }

    fn edit(&self, _: &[&str], _: Option<Value>) -> std::result::Result<Edit<Self>, PathError> {
        Err(PathError::Protected)
    }
}

/// A keyed model or explicitly declared unsaved state. Unlike Option, the
/// unsaved case emits a model tuple without a key rather than plain null.
///
/// ~~~
/// # use oxwire::{ModelState, WireModel, Result};
/// # struct Draft;
/// # impl WireModel for Draft {
/// #    type Key = u64;
/// #    fn wire_key(&self) -> u64 { 0 }
/// #    async fn load(_: u64) -> Result<Option<Self>> { Ok(None) }
/// #    fn new_unsaved() -> Option<Self> { Some(Self) }
/// # }
/// let draft = ModelState::Unsaved(Draft);
/// assert!(draft.key().is_none());
/// ~~~
#[non_exhaustive]
pub enum ModelState<T: WireModel> {
    /// An existing row, resolved by primary key.
    Persisted(Model<T>),
    /// An application-constructed empty model.
    Unsaved(T),
}

impl<T: WireModel> ModelState<T> {
    /// Read the key for persisted state.
    ///
    /// ```
    /// # use oxwire::{Model, Models, ModelState, Result, WireModel};
    /// # struct Note(u64);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0 }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok(Some(Note(key))) }
    /// # }
    /// let note = ModelState::Persisted(Model::new(Note(42)));
    /// assert_eq!(note.key(), Some(&42));
    /// ```
    pub fn key(&self) -> Option<&T::Key> {
        match self {
            Self::Persisted(model) => Some(model.key()),
            Self::Unsaved(_) => None,
        }
    }

    /// Borrow either the preloaded row or the unsaved value.
    ///
    /// ```
    /// # use oxwire::{Model, Models, ModelState, Result, WireModel};
    /// # struct Note(u64);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0 }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok(Some(Note(key))) }
    /// # }
    /// let note = ModelState::Unsaved(Note(0));
    /// assert_eq!(note.get()?.0, 0);
    /// # Ok::<(), laravel::Error>(())
    /// ```
    pub fn get(&self) -> Result<&T> {
        match self {
            Self::Persisted(model) => model.get(),
            Self::Unsaved(row) => Ok(row),
        }
    }
}

impl<T: WireModel> Serialize for ModelState<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Persisted(model) => model.serialize(serializer),
            Self::Unsaved(_) => serde_json::json!({"unsaved": true}).serialize(serializer),
        }
    }
}

impl<'de, T: WireModel> Deserialize<'de> for ModelState<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if value == serde_json::json!({"unsaved": true}) {
            return crate::runtime::user_callback(T::new_unsaved)
                .map_err(D::Error::custom)?
                .map(Self::Unsaved)
                .ok_or_else(|| D::Error::custom("unsaved model not configured"));
        }
        let key = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(Self::Persisted(Model::from_key(key, true, LoadPolicy::default())))
    }
}

impl<T: WireModel> Wire for ModelState<T> {
    const __STATIC_SHAPE: StaticShape = StaticShape::TOKENS;

    fn shape() -> Shape {
        Shape::TypedModel(ModelCodec {
            keyless: true,
            ..ModelCodec::identity(alias::<T>())
        })
    }

    fn read(&self, path: &[&str]) -> std::result::Result<Value, PathError> {
        leaf_get(&(), path)
    }

    fn edit(&self, _: &[&str], _: Option<Value>) -> std::result::Result<Edit<Self>, PathError> {
        Err(PathError::Protected)
    }
}

/// A locked ordered collection. Missing database rows are dropped, preserving
/// remaining key order and duplicates.
///
/// ~~~
/// # use oxwire::{Models, WireModel, Result};
/// # struct Row(u64);
/// # impl WireModel for Row {
/// #    type Key = u64;
/// #    fn wire_key(&self) -> u64 { self.0 }
/// #    async fn load(_: u64) -> Result<Option<Self>> { Ok(None) }
/// # }
/// let models = Models::from_rows([Row(1), Row(1)]);
/// assert_eq!(models.entries().len(), 2);
/// ~~~
pub struct Models<T: WireModel> {
    rows: Vec<Model<T>>,
    filtered: Arc<OnceLock<Vec<Model<T>>>>,
}

impl<T: WireModel> Models<T> {
    /// Wrap rows in the supplied order, for example `Models::from_rows(posts)`.
    ///
    /// ```
    /// # use oxwire::{Model, Models, ModelState, Result, WireModel};
    /// # struct Note(u64);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0 }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok(Some(Note(key))) }
    /// # }
    /// let notes = Models::from_rows([Note(42), Note(9)]);
    /// assert_eq!(*notes.entries()[0].key(), 42);
    /// ```
    pub fn from_rows(rows: impl IntoIterator<Item = T>) -> Self {
        Self {
            rows: rows.into_iter().map(Model::new).collect(),
            filtered: Arc::default(),
        }
    }

    /// Borrow the surviving model handles in their original order.
    ///
    /// ```
    /// # use oxwire::{Model, Models, ModelState, Result, WireModel};
    /// # struct Note(u64);
    /// # impl WireModel for Note {
    /// #     type Key = u64;
    /// #     fn wire_key(&self) -> u64 { self.0 }
    /// #     async fn load(key: u64) -> Result<Option<Self>> { Ok(Some(Note(key))) }
    /// # }
    /// let notes = Models::from_rows([Note(42), Note(9)]);
    /// assert_eq!(notes.entries().len(), 2);
    /// ```
    pub fn entries(&self) -> &[Model<T>] {
        self.filtered.get().unwrap_or(&self.rows)
    }
}

impl<T: WireModel> Default for Models<T> {
    fn default() -> Self {
        Self::from_rows([])
    }
}

impl<T: WireModel> Clone for Models<T> {
    fn clone(&self) -> Self {
        Self {
            rows: self.rows.clone(),
            filtered: self.filtered.clone(),
        }
    }
}

impl<T: WireModel> Serialize for Models<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.entries().serialize(serializer)
    }
}

impl<'de, T: WireModel> Deserialize<'de> for Models<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let keys = Vec::<T::Key>::deserialize(deserializer)?;
        let rows: Vec<_> = keys
            .into_iter()
            .map(|key| Model::<T>::from_key(key, false, LoadPolicy::default()))
            .collect();
        let filtered = Arc::<OnceLock<Vec<Model<T>>>>::default();
        after_restore({
            let filtered = filtered.clone();
            let rows = rows.clone();
            move || {
                let _ = filtered.set(rows.into_iter().filter(Model::is_loaded).collect());
            }
        });
        Ok(Self { rows, filtered })
    }
}

impl<T: WireModel> Wire for Models<T> {
    const __STATIC_SHAPE: StaticShape = StaticShape::TOKENS;

    fn shape() -> Shape {
        Shape::TypedModel(ModelCodec {
            collection: Some(T::PHP_COLLECTION),
            ..ModelCodec::identity(alias::<T>())
        })
    }

    fn read(&self, path: &[&str]) -> std::result::Result<Value, PathError> {
        leaf_get(&(), path)
    }

    fn edit(&self, _: &[&str], _: Option<Value>) -> std::result::Result<Edit<Self>, PathError> {
        Err(PathError::Protected)
    }
}

type Restore = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

struct Batch {
    cells: Box<dyn Any + Send>,
    restore: fn(Box<dyn Any + Send>, LoadPolicy) -> Restore,
}

type Cells<T> = HashMap<<T as WireModel>::Key, (Cell<T>, bool)>;

#[derive(Default)]
pub(crate) struct Batches {
    by_type: HashMap<(TypeId, LoadPolicy), Batch>,
    after: Vec<Box<dyn FnOnce() + Send>>,
}

impl Batches {
    pub(crate) fn is_empty(&self) -> bool {
        self.by_type.is_empty() && self.after.is_empty()
    }

    fn register<T: WireModel>(&mut self, key: &T::Key, required: bool, policy: LoadPolicy) -> Cell<T> {
        let batch = self
            .by_type
            .entry((TypeId::of::<T>(), policy))
            .or_insert_with(|| Batch {
                cells: Box::new(Cells::<T>::new()),
                restore: restore::<T>,
            });
        batch
            .cells
            .downcast_mut::<Cells<T>>()
            .map(|cells| {
                let item = cells.entry(key.clone()).or_default();
                item.1 |= required;
                item.0.clone()
            })
            .unwrap_or_default()
    }

    pub(crate) async fn restore(self) -> Result<()> {
        for ((_, policy), batch) in self.by_type {
            crate::runtime::user_callback_async(async { (batch.restore)(batch.cells, policy).await })
                .await??;
        }
        for after in self.after {
            crate::runtime::user_callback(after)?;
        }
        Ok(())
    }
}

fn restore<T: WireModel>(cells: Box<dyn Any + Send>, policy: LoadPolicy) -> Restore {
    Box::pin(async move {
        let mut cells = cells.downcast::<Cells<T>>().map_err(|_| laravel::abort(500))?;
        let keys = cells.keys().cloned().collect::<Vec<_>>();
        let mut rows = if policy.legacy {
            crate::runtime::user_callback_async(async {
                T::load_legacy(keys, policy.connection, policy.relations).await
            })
            .await??
        } else {
            crate::runtime::user_callback_async(async { T::load_many(keys).await }).await??
        };
        for row in rows.drain(..) {
            if let Some((cell, _)) = cells.remove(&crate::runtime::user_callback(|| row.wire_key())?) {
                let _ = cell.set(Arc::new(row));
            }
        }
        if cells.into_values().any(|(_, required)| required) {
            return Err(laravel::abort(404));
        }
        Ok(())
    })
}

pub(crate) fn after_restore(callback: impl FnOnce() + Send + 'static) {
    COLLECT.with(|collector| {
        if let Some(batch) = collector.borrow_mut().as_mut() {
            batch.after.push(Box::new(callback));
        }
    });
}

thread_local! { static COLLECT: RefCell<Option<Batches>> = const { RefCell::new(None) }; }

struct Collect;

impl Drop for Collect {
    fn drop(&mut self) {
        COLLECT.with(|collector| {
            collector.take();
        });
    }
}

thread_local! {
    static MOUNT_UNRESOLVED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Observe whether serializing the current field encounters an unresolved row.
/// This only decides whether to reload an already approved identity.
pub(crate) fn mount_value(field: &impl Serialize) -> Result<(Value, bool)> {
    struct RestoreProbe(Option<bool>);
    impl Drop for RestoreProbe {
        fn drop(&mut self) {
            MOUNT_UNRESOLVED.with(|probe| probe.set(self.0));
        }
    }
    let guard = RestoreProbe(MOUNT_UNRESOLVED.with(|probe| probe.replace(Some(false))));
    let value = crate::component::action_value(field)?;
    let unresolved = MOUNT_UNRESOLVED.with(|probe| probe.get().unwrap_or_default());
    drop(guard);
    Ok((value, unresolved))
}

/// Decode authenticated keys synchronously without holding a borrow across
/// await. Only the resulting owned batch is resolved asynchronously.
pub(crate) async fn hydrate<T>(decode: impl FnOnce() -> Result<T>) -> Result<T> {
    COLLECT.with(|collector| collector.replace(Some(Batches::default())));
    let guard = Collect;
    let decoded = decode()?;
    let batches = COLLECT.with(RefCell::take).ok_or_else(|| laravel::abort(500))?;
    drop(guard);
    batches.restore().await?;
    Ok(decoded)
}
