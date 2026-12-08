//! Compile the user guides in this unpublished workspace member.
//! The published library does not depend on these Markdown files.

#![cfg(doctest)]

#[doc = include_str!("../../docs/configuration.md")]
mod configuration {}
#[doc = include_str!("../../docs/embedding.md")]
mod embedding {}
#[doc = include_str!("../../docs/getting-started.md")]
mod getting_started {}
#[doc = include_str!("../../docs/islands.md")]
mod islands {}
#[doc = include_str!("../../docs/migrating-from-livewire.md")]
mod migrating {}
#[doc = include_str!("../../docs/pages.md")]
mod pages {}
#[doc = include_str!("../../docs/testing.md")]
mod testing {}
#[doc = include_str!("../../docs/uploads.md")]
mod uploads {}
#[doc = include_str!("../../docs/validation.md")]
mod validation {}
