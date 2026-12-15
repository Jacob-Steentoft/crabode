//! The raw responses of Home Assistant, exactly as received.
//!
//! A [`RawDump`] is what `fetch` gets from the WebSocket API before anything is filtered. It contains live
//! values (states, locations, serial numbers), so it is never meant to be committed. The
//! [`Snapshot`](crate::schema::Snapshot) built from it is.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::error::Error;

/// The unmodified `result` of each WebSocket command the generator needs.
///
/// Object keys keep the order Home Assistant sent them in. That matters in one place: the fields of a
/// service are listed in the order of their declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct RawDump {
    /// `get_config` (`config.json`).
    pub config: Value,
    /// `get_states` (`states.json`).
    pub states: Value,
    /// `get_services` (`services.json`).
    pub services: Value,
    /// `config/entity_registry/list` (`entity_registry.json`).
    pub entity_registry: Value,
    /// `config/device_registry/list` (`device_registry.json`).
    pub device_registry: Value,
    /// `config/area_registry/list` (`area_registry.json`).
    pub area_registry: Value,
    /// `config/floor_registry/list` (`floor_registry.json`).
    pub floor_registry: Value,
    /// `config/label_registry/list` (`label_registry.json`).
    pub label_registry: Value,
}

impl RawDump {
    /// Loads a dump from a directory with one JSON file per command: `config.json`, `states.json`,
    /// `services.json`, `entity_registry.json`, `device_registry.json`, `area_registry.json`,
    /// `floor_registry.json` and `label_registry.json`.
    pub fn from_dir(dir: impl AsRef<Path>) -> Result<Self, Error> {
        let dir = dir.as_ref();
        let load = |name: &str| -> Result<Value, Error> {
            let path = dir.join(name);
            let text = fs::read_to_string(&path).map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?;
            // Files written by Windows tools may start with a byte order mark.
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            serde_json::from_str(text).map_err(|source| Error::Json { path, source })
        };
        Ok(Self {
            config: load("config.json")?,
            states: load("states.json")?,
            services: load("services.json")?,
            entity_registry: load("entity_registry.json")?,
            device_registry: load("device_registry.json")?,
            area_registry: load("area_registry.json")?,
            floor_registry: load("floor_registry.json")?,
            label_registry: load("label_registry.json")?,
        })
    }
}
