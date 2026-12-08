use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _, ser::Error as _};
use serde_json::Value;

use crate::{
    Error, PathError, Wire,
    wire::{Edit, Shape, decode_new},
};

/// A custom typed codec with a statically declared wire tag and array-shaped
/// representation. Applications never choose a synthesizer from request data.
///
/// ~~~
/// use oxwire_core::{PhpArray, Synth, SynthValue, PathError};
/// struct Tags(PhpArray<String>);
/// impl Synth for Tags {
///     type Repr = PhpArray<String>;
///     const KEY: &'static str = "wrbl";
///     const PHP_CLASS: Option<&'static str> = Some("App\\Tags");
///     fn to_wire(&self) -> Result<Self::Repr, PathError> { Ok(self.0.clone()) }
///     fn from_wire(value: Self::Repr) -> Result<Self, PathError> { Ok(Self(value)) }
/// }
/// let tags = SynthValue::new(Tags(["rust".into()].into()));
/// assert_eq!(tags.get().0.get(0).map(String::as_str), Some("rust"));
/// ~~~
pub trait Synth: Sized + 'static {
    /// Array-shaped schema. A derive, an ordered array or a typed map works.
    type Repr: Wire;
    /// The Livewire Wireable key, or an application-owned custom key.
    const KEY: &'static str = "wrbl";
    /// Explicit PHP class label where the default Rust type name is not enough.
    const PHP_CLASS: Option<&'static str> = None;

    /// Convert to a typed wire representation.
    ///
    /// ```
    /// # use oxwire_core::{PathError, PhpArray, Synth};
    /// # struct Tags(PhpArray<String>);
    /// # impl Synth for Tags {
    /// #     type Repr = PhpArray<String>;
    /// #     fn to_wire(&self) -> Result<Self::Repr, PathError> { Ok(self.0.clone()) }
    /// #     fn from_wire(value: Self::Repr) -> Result<Self, PathError> { Ok(Self(value)) }
    /// # }
    /// assert_eq!(Tags(["rust".into()].into()).to_wire()?.get(0).map(String::as_str), Some("rust"));
    /// # Ok::<(), PathError>(())
    /// ```
    fn to_wire(&self) -> Result<Self::Repr, PathError>;
    /// Restore and validate the representation.
    ///
    /// ```
    /// # use oxwire_core::{PathError, PhpArray, Synth};
    /// # struct Tags(PhpArray<String>);
    /// # impl Synth for Tags {
    /// #     type Repr = PhpArray<String>;
    /// #     fn to_wire(&self) -> Result<Self::Repr, PathError> { Ok(self.0.clone()) }
    /// #     fn from_wire(value: Self::Repr) -> Result<Self, PathError> { Ok(Self(value)) }
    /// # }
    /// let tags = Tags::from_wire(["rust".into()].into())?;
    /// assert_eq!(tags.0.get(0).map(String::as_str), Some("rust"));
    /// # Ok::<(), PathError>(())
    /// ```
    fn from_wire(value: Self::Repr) -> Result<Self, PathError>;

    /// Opt in to direct child deletion. Stock Wireable has no unset method.
    ///
    /// ```
    /// # use oxwire_core::{PathError, PhpArray, Synth};
    /// # struct Tags(PhpArray<String>);
    /// # impl Synth for Tags {
    /// #     type Repr = PhpArray<String>;
    /// #     fn to_wire(&self) -> Result<Self::Repr, PathError> { Ok(self.0.clone()) }
    /// #     fn from_wire(value: Self::Repr) -> Result<Self, PathError> { Ok(Self(value)) }
    /// # }
    /// assert!(!Tags::supports_unset());
    /// ```
    fn supports_unset() -> bool {
        false
    }
}

/// Opt a field into its custom synth. Reading exposes the plain projection.
/// Snapshot restore validates the declared representation before constructing T.
///
/// ```
/// # use oxwire_core::{PhpArray, Synth, SynthValue, PathError};
/// # struct Tags(PhpArray<String>);
/// # impl Synth for Tags {
/// #     type Repr = PhpArray<String>;
/// #     fn to_wire(&self) -> Result<Self::Repr, PathError> { Ok(self.0.clone()) }
/// #     fn from_wire(value: Self::Repr) -> Result<Self, PathError> { Ok(Self(value)) }
/// # }
/// let tags = SynthValue::new(Tags(["rust".into()].into()));
/// assert_eq!(tags.get().0.get(0).map(String::as_str), Some("rust"));
/// ```
pub struct SynthValue<T: Synth>(T);

impl<T: Synth> SynthValue<T> {
    /// Wrap an app-owned value for synthesis.
    ///
    /// ```
    /// # use oxwire_core::{PhpArray, Synth, SynthValue, PathError};
    /// # struct Tags(PhpArray<String>);
    /// # impl Synth for Tags {
    /// #     type Repr = PhpArray<String>;
    /// #     fn to_wire(&self) -> Result<Self::Repr, PathError> { Ok(self.0.clone()) }
    /// #     fn from_wire(value: Self::Repr) -> Result<Self, PathError> { Ok(Self(value)) }
    /// # }
    /// let tags = SynthValue::new(Tags(["rust".into()].into()));
    /// assert_eq!(tags.get().0.get(0).map(String::as_str), Some("rust"));
    /// ```
    pub fn new(value: T) -> Self {
        Self(value)
    }

    /// Borrow the typed value for server use.
    ///
    /// ```
    /// # use oxwire_core::{PhpArray, Synth, SynthValue, PathError};
    /// # struct Tags(PhpArray<String>);
    /// # impl Synth for Tags {
    /// #     type Repr = PhpArray<String>;
    /// #     fn to_wire(&self) -> Result<Self::Repr, PathError> { Ok(self.0.clone()) }
    /// #     fn from_wire(value: Self::Repr) -> Result<Self, PathError> { Ok(Self(value)) }
    /// # }
    /// let tags = SynthValue::new(Tags(["rust".into()].into()));
    /// assert_eq!(tags.get().0.get(0).map(String::as_str), Some("rust"));
    /// ```
    pub fn get(&self) -> &T {
        &self.0
    }

    /// Extract the typed value.
    ///
    /// ```
    /// # use oxwire_core::{PhpArray, Synth, SynthValue, PathError};
    /// # struct Tags(PhpArray<String>);
    /// # impl Synth for Tags {
    /// #     type Repr = PhpArray<String>;
    /// #     fn to_wire(&self) -> Result<Self::Repr, PathError> { Ok(self.0.clone()) }
    /// #     fn from_wire(value: Self::Repr) -> Result<Self, PathError> { Ok(Self(value)) }
    /// # }
    /// let tags = SynthValue::new(Tags(["rust".into()].into())).into_inner();
    /// assert_eq!(tags.0.get(0).map(String::as_str), Some("rust"));
    /// ```
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T: Synth + Default> Default for SynthValue<T> {
    fn default() -> Self {
        Self(T::default())
    }
}

impl<T: Synth + Clone> Clone for SynthValue<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Synth> Serialize for SynthValue<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.to_wire().map_err(S::Error::custom)?.serialize(serializer)
    }
}

impl<'de, T: Synth> Deserialize<'de> for SynthValue<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let repr = T::Repr::deserialize(deserializer)?;
        T::from_wire(repr).map(Self).map_err(D::Error::custom)
    }
}

impl<T: Synth> Wire for SynthValue<T> {
    const __STATIC_SHAPE: crate::wire::StaticShape = crate::wire::StaticShape::tagged::<T::Repr>();

    fn shape() -> Shape {
        Shape::Tagged {
            key: T::KEY,
            form: false,
            class: T::PHP_CLASS.unwrap_or_else(default_label::<T>),
            inner: T::Repr::shape,
        }
    }

    fn snapshot_value(&self) -> Result<Value, Error> {
        self.0.to_wire().map_err(|_| Error::Dehydrate)?.snapshot_value()
    }

    fn validate_input(path: &[&str], value: Option<&Value>) -> Result<(), PathError> {
        T::Repr::validate_input(path, value)
    }

    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        self.0.to_wire()?.read(path)
    }

    fn read_column(&self, path: &[&str], field: &str) -> Result<serde_json::Map<String, Value>, PathError> {
        self.0.to_wire()?.read_column(path, field)
    }

    fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        Shape::invoke(Self::shape).check_path(path)?;
        if path.len() == 1 && value.is_none() && !T::supports_unset() {
            return Err(PathError::UnsupportedUnset);
        }
        let mut repr = self.0.to_wire()?;
        repr.edit(path, value)?(&mut repr);
        let next = T::from_wire(repr)?;
        Ok(Box::new(move |state| state.0 = next))
    }
}

pub(crate) fn default_label<T>() -> &'static str {
    let name = std::any::type_name::<T>();
    let (name, _) = name.split_once('<').unwrap_or((name, ""));
    name.rsplit("::").next().unwrap_or(name)
}

/// Construct a new typed representation from a plain browser value.
///
/// ```
/// # use oxwire_core::{PhpArray, Synth, SynthValue, PathError};
/// # struct Tags(PhpArray<String>);
/// # impl Synth for Tags {
/// #     type Repr = PhpArray<String>;
/// #     fn to_wire(&self) -> Result<Self::Repr, PathError> { Ok(self.0.clone()) }
/// #     fn from_wire(value: Self::Repr) -> Result<Self, PathError> { Ok(Self(value)) }
/// # }
/// let digest = oxwire_core::synth_from_plain::<Tags>(serde_json::json!(["rust"]))?;
/// assert_eq!(digest.get().0.get(0).map(String::as_str), Some("rust"));
/// # Ok::<(), PathError>(())
/// ```
pub fn synth_from_plain<T: Synth>(value: Value) -> Result<SynthValue<T>, PathError> {
    let repr = decode_new(Shape::invoke(T::Repr::shape), value)?;
    T::from_wire(repr).map(SynthValue)
}

pub(crate) fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 40
        && tag
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_')
        && !matches!(
            tag,
            "arr"
                | "str"
                | "enm"
                | "cbn"
                | "clctn"
                | "std"
                | "mdl"
                | "elcln"
                | "elmdl"
                | "elcl"
                | "fil"
                | "form"
                | "int"
                | "float"
                | "ox-upload"
        )
}

/// Metadata for a statically declared model codec. Connection and relation
/// labels are output metadata, not client-selected loaders.
#[derive(Clone, Copy)]
pub struct ModelCodec {
    /// PHP class or morph label for the row.
    pub model: &'static str,
    /// A legacy row alias distinct from the legacy collection model class.
    pub row_alias: Option<&'static str>,
    /// PHP collection class, if this field is a collection.
    pub collection: Option<&'static str>,
    /// Accept a keyless state.
    pub keyless: bool,
    /// Expose legacy rule-filtered properties.
    pub legacy: bool,
    /// A legacy connection override, including an explicit null.
    pub connection: Option<Option<&'static str>>,
    /// Declared loaded legacy relations, in output order.
    pub relations: &'static [&'static str],
    /// Typed tuples for included loaded relation projections.
    pub relation_codecs: &'static [LegacyRelation],
}

impl ModelCodec {
    /// Identity-only model descriptor.
    pub const fn identity(model: &'static str) -> Self {
        Self {
            model,
            row_alias: None,
            collection: None,
            keyless: false,
            legacy: false,
            connection: None,
            relations: &[],
            relation_codecs: &[],
        }
    }
}

/// Explicit PHP metadata for a direct, loaded legacy model relation.
///
/// ```
/// let comments = oxwire_core::LegacyRelation::many(
///     "comments", "id", "Comment", "Comment", "Illuminate\\Database\\Eloquent\\Collection",
/// );
/// assert_eq!(comments.name, "comments");
/// assert_eq!(comments.key, "id");
/// assert!(comments.codec.collection.is_some());
/// ```
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct LegacyRelation {
    /// Relation member in the serialized row supplied by the app.
    pub name: &'static str,
    /// Primary-key field in that serialized relation.
    pub key: &'static str,
    /// Relation tuple codec.
    pub codec: ModelCodec,
}

impl LegacyRelation {
    /// Describe a single relation with a static PHP class or morph label.
    ///
    /// ```
    /// let author = oxwire_core::LegacyRelation::one("author", "id", "App\\Models\\User");
    /// ```
    pub const fn one(name: &'static str, key: &'static str, alias: &'static str) -> Self {
        Self {
            name,
            key,
            codec: ModelCodec {
                legacy: true,
                keyless: true,
                ..ModelCodec::identity(alias)
            },
        }
    }

    /// Describe an ordered relation collection.
    ///
    /// ```
    /// let comments = oxwire_core::LegacyRelation::many(
    ///     "comments", "id", "Comment", "Comment", "Illuminate\\Database\\Eloquent\\Collection",
    /// );
    /// ```
    pub const fn many(
        name: &'static str,
        key: &'static str,
        class: &'static str,
        alias: &'static str,
        collection: &'static str,
    ) -> Self {
        Self {
            name,
            key,
            codec: ModelCodec {
                row_alias: Some(alias),
                collection: Some(collection),
                legacy: true,
                keyless: true,
                ..ModelCodec::identity(class)
            },
        }
    }

    /// Set the same optional connection marker the PHP synth emits.
    ///
    /// ```
    /// let comments = oxwire_core::LegacyRelation::one("author", "id", "User").with_connection(Some("archive"));
    /// ```
    pub const fn with_connection(mut self, connection: Option<&'static str>) -> Self {
        self.codec.connection = Some(connection);
        self
    }
}
