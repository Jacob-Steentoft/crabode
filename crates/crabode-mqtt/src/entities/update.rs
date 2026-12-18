//! An update: the installed and the latest version of a piece of software.

use serde_json::{Map, Value};

use super::base::{Commands, Common, Core, Declared, common_settings, state_topic_setting, text};
use super::kinds::{handle_common, insert, state_topic};
use super::{DeclareError, Entities};
use crate::PublishError;

const INSTALL: &str = "install";

/// The state of an update, as the program publishes it. A text left `None` keeps what Home
/// Assistant had.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct UpdateState {
    /// The version that is installed.
    pub installed_version: Option<String>,
    /// The newest version there is.
    pub latest_version: Option<String>,
    /// The name of the software.
    pub title: Option<String>,
    /// A summary of the release (up to 255 characters are shown).
    pub release_summary: Option<String>,
    /// A link to the release notes.
    pub release_url: Option<String>,
    /// A link to a picture.
    pub entity_picture: Option<String>,
    /// Whether it is being installed.
    pub in_progress: bool,
    /// How far the installation is, 0 to 100, while it is in progress.
    pub update_percentage: Option<f64>,
}

impl UpdateState {
    /// This version is installed and the newest.
    #[must_use]
    pub fn current(version: impl Into<String>) -> Self {
        let version = version.into();
        Self {
            installed_version: Some(version.clone()),
            latest_version: Some(version),
            ..Self::default()
        }
    }

    /// This version is installed, and that one is the newest.
    #[must_use]
    pub fn available(installed: impl Into<String>, latest: impl Into<String>) -> Self {
        Self {
            installed_version: Some(installed.into()),
            latest_version: Some(latest.into()),
            ..Self::default()
        }
    }

    /// With this title.
    #[must_use]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// With this summary of the release.
    #[must_use]
    pub fn release_summary(mut self, summary: impl Into<String>) -> Self {
        self.release_summary = Some(summary.into());
        self
    }

    /// With this link to the release notes.
    #[must_use]
    pub fn release_url(mut self, url: impl Into<String>) -> Self {
        self.release_url = Some(url.into());
        self
    }

    /// With this link to a picture.
    #[must_use]
    pub fn entity_picture(mut self, url: impl Into<String>) -> Self {
        self.entity_picture = Some(url.into());
        self
    }

    /// Being installed, this far (0 to 100) or `None` when it is not known.
    #[must_use]
    pub fn installing(mut self, percentage: Option<f64>) -> Self {
        self.in_progress = true;
        self.update_percentage = percentage;
        self
    }

    fn to_json(&self) -> Result<Vec<u8>, PublishError> {
        if let Some(value) = self.update_percentage
            && !(0.0..=100.0).contains(&value)
        {
            return Err(PublishError::Invalid("the percentage is 0 to 100"));
        }
        let mut map = Map::new();
        for (key, value) in [
            ("installed_version", &self.installed_version),
            ("latest_version", &self.latest_version),
            ("title", &self.title),
            ("release_summary", &self.release_summary),
            ("release_url", &self.release_url),
            ("entity_picture", &self.entity_picture),
        ] {
            if let Some(value) = value {
                insert(&mut map, key, value.clone());
            }
        }
        let percentage = self.update_percentage.filter(|_| self.in_progress);
        insert(&mut map, "update_percentage", percentage);
        insert(&mut map, "in_progress", self.in_progress);
        serde_json::to_vec(&Value::Object(map))
            .map_err(|_| PublishError::Invalid("the state is not JSON"))
    }

    fn from_json(payload: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(payload).ok()?;
        let value = value.as_object()?;
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            installed_version: text("installed_version"),
            latest_version: text("latest_version"),
            title: text("title"),
            release_summary: text("release_summary"),
            release_url: text("release_url"),
            entity_picture: text("entity_picture"),
            in_progress: value
                .get("in_progress")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            update_percentage: value.get("update_percentage").and_then(Value::as_f64),
        })
    }
}

/// Builder of an [`Update`]. From [`Entities::update`].
///
/// An update publishes its state as JSON on `<base>/<object_id>/state`. With
/// [`install`](Self::install) Home Assistant can start the installation: it sends `install`
/// to `<base>/<object_id>/install`.
#[derive(Debug, Clone)]
pub struct UpdateBuilder {
    entities: Entities,
    common: Common,
    firmware: bool,
    install: bool,
    display_precision: Option<u8>,
}

impl UpdateBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            firmware: false,
            install: false,
            display_precision: None,
        }
    }

    common_settings!();
    state_topic_setting!();

    /// Whether it is the firmware of the device (the `firmware` device class). Default: no.
    #[must_use]
    pub fn firmware(mut self, firmware: bool) -> Self {
        self.firmware = firmware;
        self
    }

    /// Whether Home Assistant can start the installation. Default: no.
    #[must_use]
    pub fn install(mut self, install: bool) -> Self {
        self.install = install;
        self
    }

    /// The topic Home Assistant sends `install` to. Default: `<base>/<object_id>/install`.
    #[must_use]
    pub fn command_topic(mut self, topic: impl Into<String>) -> Self {
        self.common.command_topic = Some(topic.into());
        self
    }

    /// The number of decimals of the shown progress. Home Assistant's default is 0.
    #[must_use]
    pub fn display_precision(mut self, decimals: u8) -> Self {
        self.display_precision = Some(decimals);
        self
    }

    /// Announces the update to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Update, DeclareError> {
        let state = state_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state.clone());
        let mut commands = Vec::new();
        if self.install {
            let topic =
                self.common.command_topic.clone().unwrap_or_else(|| {
                    self.entities.default_topic(&self.common.object_id, INSTALL)
                });
            insert(&mut config, "command_topic", topic.clone());
            insert(&mut config, "payload_install", INSTALL);
            commands.push(topic);
        }
        if self.firmware {
            insert(&mut config, "device_class", "firmware");
        }
        if let Some(decimals) = self.display_precision {
            insert(&mut config, "display_precision", decimals);
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind("update", self.common, config, vec![state.clone()], commands)
            .await?;
        let commands = Commands::new(&core, commands, |_, message| {
            let text = text(message)?;
            if text == INSTALL {
                Ok(())
            } else {
                Err(format!("{text:?} is not {INSTALL}"))
            }
        });
        Ok(Update {
            core,
            state_topic: state,
            commands,
        })
    }
}

/// An update. From [`UpdateBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Update {
    core: Core,
    state_topic: String,
    commands: Commands<()>,
}

impl Update {
    handle_common!();

    /// Each time Home Assistant asks to install (`update.install`; the version and backup it
    /// may name are not sent), one `()`. Nothing arrives without
    /// [`install`](UpdateBuilder::install).
    #[must_use]
    pub fn commands(&self) -> Commands<()> {
        self.commands.clone()
    }

    /// Publishes the state, unless it is what was published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a percentage that is not 0 to 100; otherwise see
    /// [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set(&self, state: &UpdateState) -> Result<(), PublishError> {
        self.core
            .set(&self.state_topic, state.to_json()?, false)
            .await
    }

    /// The state that was retained before this declaration, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<UpdateState> {
        UpdateState::from_json(self.core.restored(&self.state_topic)?)
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}
