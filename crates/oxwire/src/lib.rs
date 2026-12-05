//! Typed state and the Livewire update protocol. The Laravel adapter will use
//! these same protocol and write-policy types.
//!
//! ```
//! use oxwire::{Path, Wire};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, Wire)]
//! struct State {
//!     #[locked]
//!     owner: u32,
//!     title: String,
//!     #[wire(skip)]
//!     #[serde(skip)]
//!     server_cache: String,
//! }
//!
//! let mut state = State { owner: 42, title: String::new(), server_cache: String::new() };
//! assert!(state.set(&Path::parse("owner")?, serde_json::json!(1)).is_err());
//! state.set(&Path::parse("title")?, serde_json::json!("Draft"))?;
//! # Ok::<(), oxwire::PathError>(())
//! ```
//!
//! The standalone derive never modifies serde attributes. The component macro
//! can apply `#[serde(skip)]` to its input before invoking the derives.
//!
//! ```compile_fail
//! use oxwire::Wire;
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, Wire)]
//! struct MissingSerdeSkip {
//!     #[wire(skip)]
//!     cache: String,
//! }
//! ```
//!
//! Enum variants are opaque values. Field policies require a named struct.
//!
//! ```compile_fail
//! use oxwire::Wire;
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, Wire)]
//! enum EnumFieldsAreNotWirePaths {
//!     Active { #[locked] owner: u32 },
//! }
//! ```

extern crate self as oxwire;

pub use oxwire_core::*;
pub use oxwire_macros::Wire;
