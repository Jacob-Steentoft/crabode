//! Code generator: turns one Home Assistant instance into typed Rust.
//!
//! It works in two steps. `fetch` asks Home Assistant for its states, registries and services (a
//! [`raw::RawDump`]) and writes a [`schema::Snapshot`]: a file with the schema and no live values, meant to
//! be committed. `generate` turns a snapshot into Rust without needing Home Assistant.
//!
//! Both steps are here: the fetch, the snapshot and the conversion from raw responses, and
//! [`generate`], which so far writes the entities, areas, floors and labels. Typed service calls are not
//! generated yet.
//!
//! # Usage
//!
//! Write a snapshot of a running Home Assistant. This only reads; nothing in Home Assistant changes:
//!
//! ```text
//! ha-codegen fetch --url http://homeassistant.local:8123 --token-file ha-token.txt --out snapshot.json
//! ```
//!
//! - **The address** is `--url`, or else the `HA_URL` environment variable. `https://` needs the
//!   `rustls` cargo feature. An address with a user name or a password in it is refused.
//! - **The access token** is a long-lived access token (made in Home Assistant on your profile page,
//!   under Security). It is read from the file named with `--token-file`, which holds the token and
//!   nothing else, or else from the `HA_TOKEN` environment variable. There is deliberately no `--token`
//!   argument: arguments show up in process lists and in the shell history. The token is never printed.
//! - **What gets written** is `--out`: the snapshot, as JSON with sorted keys. It holds entity ids,
//!   names, areas, units, attribute *keys* and service descriptions, and no states or attribute values,
//!   so it can be committed. It is written in one step (a temporary file next to it, then a rename):
//!   a run that fails leaves the file as it was.
//! - **Merging**: if `--out` already exists, the new snapshot is merged with it, so the file does not
//!   change with what happens to be off or unavailable at the moment. `--previous FILE` merges with
//!   another file, `--fresh` with none.
//! - `--timeout SECONDS` (default 30) bounds connecting and fetching together.
//! - A summary (counts per domain, and warnings about what was skipped) goes to standard error.
//! - Errors say what to check and never quote what the server sent. A server that sends the token
//!   back in an answer gets nothing written at all.
//!
//! `--save-raw DIR` also keeps the nine raw responses, one JSON file each. **That directory contains
//! live values** (states, locations, serial numbers): never commit it. On Unix the files can be read
//! by their owner only. It is there for looking into a problem, and for building the snapshot again
//! later without a connection:
//!
//! ```text
//! ha-codegen snapshot --raw-dir DIR --out snapshot.json
//! ```
//!
//! From Rust the same steps are `fetch::fetch_raw`, [`Snapshot::from_raw`],
//! [`Snapshot::merge_previous`] and [`Snapshot::to_json_string`].
//!
//! Turn the snapshot into Rust. This needs no Home Assistant and always writes the same bytes for the
//! same snapshot:
//!
//! ```text
//! ha-codegen generate --snapshot snapshot.json --out-dir src/generated
//! ```
//!
//! - **The folder** belongs to the generator: `mod.rs`, `entities.rs`, `areas.rs` and, when the home
//!   has any, `floors.rs` and `labels.rs`. Mount it with `mod generated;`. A file whose content did not
//!   change is not written, so nothing is rebuilt because of it; a generated file that is no longer
//!   produced is removed; a folder that holds anything the generator did not write is refused.
//! - `--check` writes nothing, lists the files that would change and fails if there are any: for CI.
//! - `--runtime-crate PATH` (default `::ha_runtime`) is the path the generated code names the runtime
//!   by, such as `crate::ha` for a crate that re-exports it.
//! - A summary goes to standard error: entities per domain, and a note for every name that could not
//!   be the plain id (a leading digit, a Rust keyword, two ids with the same name).
//!
//! From Rust that is [`generate::generate`]; what the output looks like is described in [`generate`].
//!
//! # Cargo features
//!
//! - `cli` (default): the `ha-codegen` program.
//! - `fetch` (default): the network step, `fetch::fetch_raw` and the `fetch` subcommand. Without it
//!   the crate is the snapshot model and the generator, and needs neither tokio nor the WebSocket
//!   client.
//! - `rustls`: `https://` and `wss://` addresses for `fetch`.
//!
//! See `docs/design.md` in the repository root.

pub mod error;
#[cfg(feature = "fetch")]
pub mod fetch;
pub mod generate;
pub mod raw;
pub mod schema;

pub use error::{Error, Warning, WarningKind};
pub use raw::RawDump;
pub use schema::Snapshot;
