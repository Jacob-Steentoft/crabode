//! The raw responses of Home Assistant, exactly as received.
//!
//! A [`RawDump`] is what `fetch` gets from the WebSocket API before anything is filtered. It contains live
//! values (states, locations, serial numbers), so it is never meant to be committed. The
//! [`Snapshot`](crate::schema::Snapshot) built from it is.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde_json::Value;

use crate::error::Error;

/// The unmodified `result` of each WebSocket command the generator needs.
///
/// Nothing depends on the order of the keys in any object or of the entries in any list of entities,
/// devices, areas and so on.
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
    /// `frontend/get_translations` with `{"language": "en", "category": "services"}`
    /// (`service_translations.json`): `{"resources": {"component.light.services.turn_on.name": "…"}}`.
    ///
    /// Home Assistant sends the names and descriptions of most services this way and not with
    /// `get_services`. Optional: without it those services have no name or description.
    pub service_translations: Option<Value>,
}

impl RawDump {
    /// Loads a dump from a directory with one JSON file per command: `config.json`, `states.json`,
    /// `services.json`, `entity_registry.json`, `device_registry.json`, `area_registry.json`,
    /// `floor_registry.json`, `label_registry.json` and, if it is there, `service_translations.json`.
    pub fn from_dir(dir: impl AsRef<Path>) -> Result<Self, Error> {
        let dir = dir.as_ref();
        let load_optional = |name: &str| -> Result<Option<Value>, Error> {
            let path = dir.join(name);
            let text = match fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
                Err(source) => return Err(Error::Io { path, source }),
            };
            // Files written by Windows tools may start with a byte order mark.
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            serde_json::from_str(text)
                .map(Some)
                .map_err(|source| Error::Json { path, source })
        };
        let load = |name: &str| -> Result<Value, Error> {
            load_optional(name)?.ok_or_else(|| Error::Io {
                path: dir.join(name),
                source: ErrorKind::NotFound.into(),
            })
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
            service_translations: load_optional("service_translations.json")?,
        })
    }
}
