//! Server-driven, reactive components for Laravel for Rust, rendered with oxblade and driven by Livewire's own JavaScript, and not affiliated with Livewire. Community package, not affiliated with Laravel.
//!
//! ```
//! assert_eq!(oxwire::version(), env!("CARGO_PKG_VERSION"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The version of this crate.
///
/// ```
/// assert!(!oxwire::version().is_empty());
/// ```
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
