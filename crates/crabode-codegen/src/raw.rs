//! The raw responses of Home Assistant, exactly as received.
//!
//! A [`RawDump`] is what `fetch` gets from the WebSocket API before anything is filtered. It contains live
//! values (states, locations, serial numbers), so it is never meant to be committed. The
//! [`Snapshot`](crate::schema::Snapshot) built from it is.

use std::fs;
use std::io::{self, ErrorKind, Write as _};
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
    ///
    /// # Errors
    ///
    /// [`Error::Io`] if a file cannot be read (a missing `service_translations.json` is not an
    /// error), and [`Error::Json`] if a file is not JSON.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_codegen::{Error, RawDump};
    ///
    /// // A folder that is not there is an error that names it.
    /// let error = RawDump::from_dir("no-such-folder").unwrap_err();
    /// assert!(matches!(error, Error::Io { .. }));
    /// ```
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

    /// The nine responses with the names of their files in a dump directory. The service translations
    /// are `None` when the dump has none.
    pub fn files(&self) -> [(&'static str, Option<&Value>); 9] {
        [
            ("config.json", Some(&self.config)),
            ("states.json", Some(&self.states)),
            ("services.json", Some(&self.services)),
            ("entity_registry.json", Some(&self.entity_registry)),
            ("device_registry.json", Some(&self.device_registry)),
            ("area_registry.json", Some(&self.area_registry)),
            ("floor_registry.json", Some(&self.floor_registry)),
            ("label_registry.json", Some(&self.label_registry)),
            (
                "service_translations.json",
                self.service_translations.as_ref(),
            ),
        ]
    }

    /// Writes the dump as the files [`RawDump::from_dir`] reads, and creates the directory if it is
    /// not there. Without service translations, a `service_translations.json` left by an earlier dump
    /// is removed, so that the directory always describes one moment.
    ///
    /// These files contain live values (states, locations, serial numbers): never commit them. On
    /// Unix they are readable and writable by their owner only (mode 0600).
    ///
    /// # Errors
    ///
    /// [`Error::Io`] if the directory cannot be created or a file cannot be written or removed.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_codegen::RawDump;
    /// use serde_json::json;
    ///
    /// let dump = RawDump {
    ///     config: json!({"version": "2026.1.0", "state": "RUNNING"}),
    ///     states: json!([]),
    ///     services: json!({}),
    ///     entity_registry: json!([]),
    ///     device_registry: json!([]),
    ///     area_registry: json!([]),
    ///     floor_registry: json!([]),
    ///     label_registry: json!([]),
    ///     service_translations: None,
    /// };
    /// // In a program: "raw", a folder that is never committed.
    /// let dir = std::env::temp_dir().join(format!("crabode-codegen-doc-raw-{}", std::process::id()));
    ///
    /// dump.write_dir(&dir)?;
    /// assert_eq!(RawDump::from_dir(&dir)?, dump);
    /// # std::fs::remove_dir_all(&dir)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn write_dir(&self, dir: impl AsRef<Path>) -> Result<(), Error> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir).map_err(|source| Error::Io {
            path: dir.to_owned(),
            source,
        })?;
        for (name, value) in self.files() {
            let path = dir.join(name);
            let written = match value {
                // `{:#}` is pretty-printed JSON.
                Some(value) => write_private(&path, &format!("{value:#}\n")),
                None => match fs::remove_file(&path) {
                    Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
                    _ => Ok(()),
                },
            };
            written.map_err(|source| Error::Io { path, source })?;
        }
        Ok(())
    }
}

/// Writes a file that only its owner can read, where the operating system has such a thing.
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // For a file that is created here. One that was already there keeps its mode until below.
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(text.as_bytes())
}
