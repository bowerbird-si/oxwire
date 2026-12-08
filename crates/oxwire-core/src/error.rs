use std::fmt;

/// A rejected wire path or value.
///
/// ```
/// let error = oxwire_core::Path::parse_with_limit("form.title", 1).unwrap_err();
/// assert!(matches!(error, oxwire_core::PathError::Depth));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PathError {
    /// An empty segment or other invalid path syntax.
    Syntax,
    /// The path exceeds the configured number of segments.
    Depth,
    /// A segment does not name a declared field or descends into a leaf.
    Unknown,
    /// A protected value would be written, moved unsafely or removed.
    Protected,
    /// A legacy model path has no explicit validation rule.
    LegacyRule,
    /// An index is malformed or out of bounds.
    Index,
    /// A required scalar was cleared.
    RequiredScalar,
    /// Date input did not match the accepted grammar.
    Date,
    /// A synthesizer does not implement unsetting this child.
    UnsupportedUnset,
    /// The JSON value cannot be decoded into the declared type.
    Value,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Syntax => "invalid update path syntax",
            Self::Depth => "update path is too deep",
            Self::Unknown => "unknown update path",
            Self::Protected => "update would write or remove protected state",
            Self::LegacyRule => "legacy model update has no matching validation rule",
            Self::Index => "invalid update index",
            Self::RequiredScalar => "required scalar cannot be cleared",
            Self::Date => "invalid date or time value",
            Self::UnsupportedUnset => "this value does not support unsetting members",
            Self::Value => "value does not match the declared field type",
        })
    }
}

impl std::error::Error for PathError {}

/// Protocol failure, with the HTTP status an adapter should return.
///
/// ```
/// let result = oxwire_core::UpdateRequest::parse(b"not JSON", &Default::default());
/// assert!(matches!(result, Err(oxwire_core::Error::Malformed)));
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Bad request structure or JSON.
    Malformed,
    /// A configured decoding budget was exceeded.
    Limit,
    /// The batch has more components than configured.
    ComponentLimit,
    /// A component has more calls than configured.
    CallLimit,
    /// A method call has an invalid shape.
    Call,
    /// A snapshot failed the byte framing or MAC check.
    Checksum,
    /// A verified snapshot is malformed or no longer matches the component.
    Snapshot,
    /// Two bundled components disagree on their identity or relationship.
    Child,
    /// An update path or its value was rejected.
    Path(PathError),
    /// The snapshot failure quota is exhausted.
    RateLimited,
    /// A component guard denied the request.
    Forbidden,
    /// State could not be serialized as snapshot data.
    Dehydrate,
    /// The given data path contains an integer outside the safe JavaScript range.
    UnsafeInteger(String),
    /// Rendered HTML does not have exactly one root element.
    RootElement,
    /// Invalid root structure at a tag or other markup boundary.
    ///
    /// ```
    /// let html = "<div><span></div>";
    /// let Err(oxwire_core::Error::RootMarkup { tag, offset }) = oxwire_core::root_tag(html) else {
    ///     panic!("expected mismatched closing tag");
    /// };
    /// assert_eq!(tag, "div");
    /// assert_eq!(&html[offset..], "</div>");
    /// ```
    RootMarkup {
        /// Tag name, or a marker for text, comment or declaration.
        tag: String,
        /// Byte offset of the markup boundary.
        offset: usize,
    },
    /// An inserted attribute name is invalid or already present.
    Attribute,
}

impl Error {
    /// Return the HTTP status without exposing individual payload values.
    ///
    /// ```
    /// assert_eq!(oxwire_core::Error::Checksum.status(), 419);
    /// ```
    pub const fn status(&self) -> u16 {
        match self {
            Self::Malformed | Self::Call | Self::Path(PathError::Syntax) => 404,
            Self::Limit => 413,
            Self::ComponentLimit | Self::CallLimit | Self::Path(PathError::Depth) => 500,
            Self::RateLimited => 429,
            Self::Forbidden => 403,
            Self::Path(PathError::LegacyRule | PathError::RequiredScalar | PathError::UnsupportedUnset) => {
                500
            }
            Self::Path(PathError::Date) => 422,
            Self::Checksum | Self::Snapshot | Self::Child | Self::Path(_) => 419,
            Self::Dehydrate
            | Self::UnsafeInteger(_)
            | Self::RootElement
            | Self::RootMarkup { .. }
            | Self::Attribute => 500,
        }
    }
}

impl From<PathError> for Error {
    fn from(error: PathError) -> Self {
        Self::Path(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed => f.write_str("malformed update envelope"),
            Self::Limit => f.write_str("wire payload limit exceeded"),
            Self::ComponentLimit => f.write_str("batch component count exceeded"),
            Self::CallLimit => f.write_str("component call count exceeded"),
            Self::Call => f.write_str("malformed call"),
            Self::Checksum => f.write_str("snapshot checksum is invalid"),
            Self::Snapshot => f.write_str("verified snapshot does not match the protocol or state"),
            Self::Child => f.write_str("inconsistent component or child identity"),
            Self::Path(error) => error.fmt(f),
            Self::RateLimited => f.write_str("snapshot failure quota exceeded"),
            Self::Forbidden => f.write_str("component access denied"),
            Self::Dehydrate => f.write_str("cannot serialize component state"),
            Self::UnsafeInteger(path) => {
                write!(f, "integer is outside the safe JavaScript range at {path}")
            }
            Self::RootElement => f.write_str("rendered component must have exactly one root element"),
            Self::RootMarkup { tag, offset } => {
                write!(f, "invalid component root markup at {tag:?} (byte {offset})")
            }
            Self::Attribute => f.write_str("invalid or duplicate root attribute"),
        }
    }
}

impl std::error::Error for Error {}
