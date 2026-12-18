//! A siren.

use serde_json::{Map, Value, json};

use super::base::{
    Commands, Common, Core, Declared, accept, command_topic_setting, common_settings,
    state_topic_setting,
};
use super::kinds::{command_topic, handle_common, insert, state_topic};
use super::{DeclareError, Entities};
use crate::{Message, PublishError};

/// What Home Assistant asked a siren to do. From [`Siren::commands`].
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct SirenCommand {
    /// On (`turn_on`) or off (`turn_off`).
    pub on: bool,
    /// The tone, one of the siren's tones.
    pub tone: Option<String>,
    /// How long to sound, in seconds.
    pub duration: Option<u32>,
    /// The volume, 0 to 1.
    pub volume: Option<f64>,
}

/// The state of a siren, as the program publishes it.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct SirenState {
    /// Whether it sounds.
    pub on: bool,
    /// The tone.
    pub tone: Option<String>,
    /// The duration, in seconds.
    pub duration: Option<u32>,
    /// The volume, 0 to 1.
    pub volume: Option<f64>,
}

impl SirenState {
    /// A siren that sounds, with nothing else said.
    #[must_use]
    pub fn on() -> Self {
        Self {
            on: true,
            ..Self::default()
        }
    }

    /// A siren that is quiet.
    #[must_use]
    pub fn off() -> Self {
        Self::default()
    }

    /// With this tone.
    #[must_use]
    pub fn tone(mut self, tone: impl Into<String>) -> Self {
        self.tone = Some(tone.into());
        self
    }

    /// With this duration, in seconds.
    #[must_use]
    pub fn duration(mut self, seconds: u32) -> Self {
        self.duration = Some(seconds);
        self
    }

    /// With this volume, 0 to 1.
    #[must_use]
    pub fn volume(mut self, volume: f64) -> Self {
        self.volume = Some(volume);
        self
    }

    /// The state after a command: on or off, and what the command says replaces what was.
    #[must_use]
    pub fn with_command(mut self, command: &SirenCommand) -> Self {
        self.on = command.on;
        if let Some(tone) = &command.tone {
            self.tone = Some(tone.clone());
        }
        if let Some(duration) = command.duration {
            self.duration = Some(duration);
        }
        if let Some(volume) = command.volume {
            self.volume = Some(volume);
        }
        self
    }

    fn from_json(payload: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(payload).ok()?;
        Some(Self {
            on: match value.get("state")?.as_str()? {
                "ON" => true,
                "OFF" => false,
                _ => return None,
            },
            tone: value.get("tone").and_then(Value::as_str).map(str::to_owned),
            duration: value
                .get("duration")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok()),
            volume: value.get("volume_level").and_then(Value::as_f64),
        })
    }
}

/// Builder of a [`Siren`]. From [`Entities::siren`].
///
/// Commands arrive as JSON objects, `{"state": "ON", "tone": "fire", "duration": 10,
/// "volume_level": 0.5}` and `{"state": "OFF"}`, and the program publishes the state the same
/// way. A siren takes a duration and a volume unless told otherwise, as in Home Assistant.
#[derive(Debug, Clone)]
pub struct SirenBuilder {
    entities: Entities,
    common: Common,
    tones: Vec<String>,
    duration: bool,
    volume: bool,
}

impl SirenBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            tones: Vec::new(),
            duration: true,
            volume: true,
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// The tones of the siren (`available_tones`). Default: none.
    #[must_use]
    pub fn tones<I, S>(mut self, tones: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tones = tones.into_iter().map(Into::into).collect();
        self
    }

    /// Whether the siren takes a duration (`support_duration`). Default: yes.
    #[must_use]
    pub fn duration(mut self, duration: bool) -> Self {
        self.duration = duration;
        self
    }

    /// Whether the siren takes a volume (`support_volume_set`). Default: yes.
    #[must_use]
    pub fn volume(mut self, volume: bool) -> Self {
        self.volume = volume;
        self
    }

    /// Announces the siren to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Siren, DeclareError> {
        let state_topic = state_topic(&self.entities, &self.common);
        let command_topic = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state_topic.clone());
        insert(&mut config, "command_topic", command_topic.clone());
        if !self.tones.is_empty() {
            insert(&mut config, "available_tones", json!(self.tones));
        }
        if !self.duration {
            insert(&mut config, "support_duration", false);
        }
        if !self.volume {
            insert(&mut config, "support_volume_set", false);
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind(
                "siren",
                self.common,
                config,
                vec![state_topic.clone()],
                vec![command_topic],
            )
            .await?;
        let tones = self.tones.clone();
        let commands = Commands::new(&core, commands, move |_, message| {
            parse_command(message, &tones)
        });
        Ok(Siren {
            core,
            state_topic,
            tones: self.tones,
            commands,
        })
    }
}

fn parse_command(message: &Message, tones: &[String]) -> Result<SirenCommand, String> {
    let value: Value = serde_json::from_slice(&message.payload)
        .map_err(|_| "the payload is not JSON".to_string())?;
    let on = match value.get("state").and_then(Value::as_str) {
        Some("ON") => true,
        Some("OFF") => false,
        _ => return Err("the state is neither ON nor OFF".into()),
    };
    let tone = match value.get("tone") {
        None | Some(Value::Null) => None,
        Some(Value::String(tone)) if tones.contains(tone) => Some(tone.clone()),
        Some(other) => return Err(format!("{other} is not one of the tones")),
    };
    let duration = match value.get("duration") {
        None | Some(Value::Null) => None,
        Some(duration) => Some(
            duration
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| format!("the duration {duration} is not whole seconds"))?,
        ),
    };
    let volume = match value.get("volume_level") {
        None | Some(Value::Null) => None,
        Some(volume) => Some(
            volume
                .as_f64()
                .filter(|value| (0.0..=1.0).contains(value))
                .ok_or_else(|| format!("the volume {volume} is not from 0 to 1"))?,
        ),
    };
    Ok(SirenCommand {
        on,
        tone,
        duration,
        volume,
    })
}

/// A siren. From [`SirenBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Siren {
    core: Core,
    state_topic: String,
    tones: Vec<String>,
    commands: Commands<SirenCommand>,
}

impl Siren {
    handle_common!();

    /// What Home Assistant asks for. Anything else is logged and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<SirenCommand> {
        self.commands.clone()
    }

    /// Takes every command as the new state ([`SirenState::with_command`] on the state
    /// published last), until the client is closed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |command| async move {
            let state = self.current().unwrap_or_default().with_command(&command);
            self.set(&state).await
        })
        .await;
    }

    /// The state published last (or restored), if any.
    #[must_use]
    pub fn current(&self) -> Option<SirenState> {
        SirenState::from_json(&self.core.last(&self.state_topic)?)
    }

    /// Publishes the state, unless it is what was published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a tone the siren was not declared with or a volume that is
    /// not from 0 to 1; otherwise see [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set(&self, state: &SirenState) -> Result<(), PublishError> {
        let mut map = Map::new();
        insert(&mut map, "state", if state.on { "ON" } else { "OFF" });
        if let Some(tone) = &state.tone {
            if !self.tones.contains(tone) {
                return Err(PublishError::Invalid("not one of the tones of the siren"));
            }
            insert(&mut map, "tone", tone.clone());
        }
        if let Some(duration) = state.duration {
            insert(&mut map, "duration", duration);
        }
        if let Some(volume) = state.volume {
            if !(0.0..=1.0).contains(&volume) {
                return Err(PublishError::Invalid("a volume is from 0 to 1"));
            }
            insert(&mut map, "volume_level", volume);
        }
        let payload = serde_json::to_vec(&Value::Object(map))
            .map_err(|_| PublishError::Invalid("the state is not JSON"))?;
        self.core.set(&self.state_topic, payload, false).await
    }

    /// The state that was retained before this declaration, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<SirenState> {
        SirenState::from_json(self.core.restored(&self.state_topic)?)
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}
