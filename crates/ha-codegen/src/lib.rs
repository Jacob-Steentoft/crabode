//! Code generator: turns one Home Assistant instance into typed Rust.
//!
//! It works in two steps. `fetch` asks Home Assistant for its states, registries and services (a
//! [`raw::RawDump`]) and writes a [`schema::Snapshot`]: a file with the schema and no live values, meant to
//! be committed. `generate` turns a snapshot into Rust without needing Home Assistant.
//!
//! This crate currently holds the middle part: the snapshot and the conversion from raw responses.
//!
//! See `docs/design.md` in the repository root.

pub mod error;
pub mod raw;
pub mod schema;

pub use error::{Error, Warning, WarningKind};
pub use raw::RawDump;
pub use schema::Snapshot;
