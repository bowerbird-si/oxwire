//! Framework-free Oxwire protocol, snapshot signing and state updates.

mod date;
mod error;
mod html;
mod json;
mod persisted;
mod php_json;
mod protocol;
mod snapshot;
mod synth;
mod transport;
mod value;
mod wire;

pub use date::{
    CarbonDate, CarbonImmutableDate, Date, DateKind, IlluminateDate, NativeDate, NativeImmutableDate,
    WireTime, with_date_timezone,
};
pub use error::{Error, PathError};
pub use html::{escape_attribute, mount_html, root_tag, splice_root, update_html};
pub use persisted::{PERSISTED_FORMAT, PersistedKeys};
pub use protocol::*;
pub use snapshot::{DerivedKeys, KeyPurpose, SnapshotKeys, VerifiedSnapshot, encode_child_key};
pub use synth::{LegacyRelation, Synth, SynthValue, synth_from_plain};
pub use transport::{MAX_SAFE_INTEGER, dehydrate};
pub use value::{
    ArrayKey, Collection, CollectionClass, IlluminateCollection, PhpArray, PhpValue, StdObject, WireString,
};
pub use wire::{ModelKey, Path, UploadHandle, Wire};

/// Implementation surface for the lockstep derive crate, not an application API.
#[doc(hidden)]
pub mod __private {
    pub use crate::php_json::wire_echo_eq;
    pub use crate::synth::ModelCodec;
    pub use crate::value::{OrderedKind, ScalarCodec, decode_argument, scalar_edit};
    pub use crate::wire::{
        Edit, Field, GuardModel, Leaf, SerdeIntegerShape, SerdeLeaf, SerdeLeafShape, Shape, StaticShape,
        as_string_shape, check_edit_depth, decode_new, leaf_edit, leaf_get, protected_echo, read_as_string,
        snapshot_serde, snapshot_synth_at,
    };
    pub use serde;
    pub use serde_json::{Map, Value};
}
