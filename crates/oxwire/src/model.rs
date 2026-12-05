use std::{
    any::{Any, TypeId},
    cell::RefCell,
    collections::HashMap,
    future::Future,
    hash::Hash,
    pin::Pin,
    sync::{Arc, OnceLock},
};

use oxwire_core::__private::{Edit, Shape, leaf_get};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};
use serde_json::Value;

use crate::{PathError, Result, Wire};

/// A model that can be restored by its database key, independently of route binding.
///
/// ```
/// use oxwire::WireModel;
/// struct Note(u64);
/// impl WireModel for Note {
///     type Key = u64;
///     fn wire_key(&self) -> u64 { self.0 }
///     async fn load(key: u64) -> oxwire::Result<Option<Self>> { Ok(Some(Note(key))) }
/// }
/// ```
pub trait WireModel: Sized + Send + Sync + 'static {
    /// Database primary key type, e.g. `u64` or `String`.
    type Key: Serialize + DeserializeOwned + Clone + Eq + Hash + Send + Sync + 'static;

    /// Read the database key. A custom route binding key is not used.
    fn wire_key(&self) -> Self::Key;

    /// Restore one model, returning `None` if its row no longer exists.
    fn load(key: Self::Key) -> impl Future<Output = Result<Option<Self>>> + Send;

    /// Restore a batch. For framework models the derive uses a single query.
    fn load_many(keys: Vec<Self::Key>) -> impl Future<Output = Result<Vec<Self>>> + Send {
        async move {
            let mut rows = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(model) = Self::load(key).await? {
                    rows.push(model);
                }
            }
            Ok(rows)
        }
    }
}

type Cell<T> = Arc<OnceLock<Arc<T>>>;

/// A key-only, locked wire property holding a request-local model.
///
/// Use `Option<Model<Post>>` in a component with a derived `Default`. Set it
/// from a loaded row in `mount`, for example `self.post = Some(Model::new(post))`.
pub struct Model<T: WireModel> {
    key: T::Key,
    cell: Cell<T>,
}

impl<T: WireModel> Model<T> {
    /// Wrap an already loaded row, e.g. `Model::new(post)`.
    pub fn new(row: T) -> Self {
        Self {
            key: row.wire_key(),
            cell: Arc::new(OnceLock::from(Arc::new(row))),
        }
    }

    /// Borrow the database key without loading the model.
    pub fn key(&self) -> &T::Key {
        &self.key
    }

    /// Borrow the row, e.g. `post.get()?.title`. Update hydration resolves
    /// every model before entering application hooks or actions.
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

impl<T: WireModel> Serialize for Model<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        if self.cell.get().is_none() {
            MOUNT_UNRESOLVED.with(|probe| {
                if probe.get().is_some() {
                    probe.set(Some(true));
                }
            });
        }
        self.key.serialize(serializer)
    }
}

impl<'de, T: WireModel> Deserialize<'de> for Model<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let key = T::Key::deserialize(deserializer)?;
        let cell = COLLECT
            .try_with(|batches| {
                batches
                    .borrow_mut()
                    .as_mut()
                    .map(|batches| batches.register::<T>(&key))
            })
            .ok()
            .flatten()
            .unwrap_or_default();
        Ok(Self { key, cell })
    }
}

impl<T: WireModel> Wire for Model<T> {
    fn shape() -> Shape {
        Shape::Model
    }

    fn read(&self, path: &[&str]) -> std::result::Result<Value, PathError> {
        leaf_get(&(), path)
    }

    fn edit(&self, _: &[&str], _: Option<Value>) -> std::result::Result<Edit<Self>, PathError> {
        Err(PathError::Protected)
    }
}

/// A locked ordered model collection, restored in the same pass as individual models.
///
/// Construct a collection from loaded rows with `Models::from_rows(posts)`.
pub struct Models<T: WireModel>(Vec<Model<T>>);

impl<T: WireModel> Models<T> {
    /// Wrap rows in the supplied order, for example `Models::from_rows(posts)`.
    pub fn from_rows(rows: impl IntoIterator<Item = T>) -> Self {
        Self(rows.into_iter().map(Model::new).collect())
    }

    /// Borrow the model handles in their original order.
    pub fn entries(&self) -> &[Model<T>] {
        &self.0
    }
}

impl<T: WireModel> Default for Models<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: WireModel> Clone for Models<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: WireModel> Serialize for Models<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de, T: WireModel> Deserialize<'de> for Models<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        Vec::deserialize(deserializer).map(Self)
    }
}

impl<T: WireModel> Wire for Models<T> {
    fn shape() -> Shape {
        Shape::Models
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
    restore: fn(Box<dyn Any + Send>) -> Restore,
}

#[derive(Default)]
struct Batches(HashMap<TypeId, Batch>);

impl Batches {
    fn register<T: WireModel>(&mut self, key: &T::Key) -> Cell<T> {
        let batch = self.0.entry(TypeId::of::<T>()).or_insert_with(|| Batch {
            cells: Box::new(HashMap::<T::Key, Cell<T>>::new()),
            restore: restore::<T>,
        });
        // The type id and aggregate are always created from the same concrete T.
        batch
            .cells
            .downcast_mut::<HashMap<T::Key, Cell<T>>>()
            .map(|cells| cells.entry(key.clone()).or_default().clone())
            .unwrap_or_default()
    }

    async fn restore(self) -> Result<()> {
        for batch in self.0.into_values() {
            (batch.restore)(batch.cells).await?;
        }
        Ok(())
    }
}

fn restore<T: WireModel>(cells: Box<dyn Any + Send>) -> Restore {
    Box::pin(async move {
        let mut cells = cells
            .downcast::<HashMap<T::Key, Cell<T>>>()
            .map_err(|_| laravel::abort(500))?;
        let keys = cells.keys().cloned().collect::<Vec<_>>();
        let mut rows = T::load_many(keys).await?;
        for row in rows.drain(..) {
            if let Some(cell) = cells.remove(&row.wire_key()) {
                let _ = cell.set(Arc::new(row));
            }
        }
        if !cells.is_empty() {
            return Err(laravel::abort(404));
        }
        Ok(())
    })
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
