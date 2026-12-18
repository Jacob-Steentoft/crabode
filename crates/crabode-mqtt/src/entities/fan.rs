//! A fan.

use serde_json::{Map, json};

use super::base::{
    Commands, Common, Core, Declared, accept, command_topic_setting, common_settings,
    state_topic_setting, text,
};
use super::kinds::{
    command_topic, handle_common, insert, lossy, percent, percent_payload, state_topic, text_enum,
};
use super::{DeclareError, Entities};
use crate::PublishError;

text_enum! {
    /// The direction a fan turns.
    FanDirection {
        /// Forward.
        Forward = "forward",
        /// Reverse.
        Reverse = "reverse",
    }
}

/// What Home Assistant asked a fan to do. From [`Fan::commands`].
///
/// `turn_on` with a percentage or a preset arrives as [`TurnOn`](Self::TurnOn) followed by
/// [`SetPercentage`](Self::SetPercentage) or [`SetPreset`](Self::SetPreset): Home Assistant
/// sends them to their own topics.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FanCommand {
    /// Turn on.
    TurnOn,
    /// Turn off.
    TurnOff,
    /// Set the speed, 0 to 100 (`set_percentage` with 0 arrives as 0, not as a turn off).
    SetPercentage(u8),
    /// Set the preset (one of the presets of the fan).
    SetPreset(String),
    /// Oscillate or not.
    Oscillate(bool),
    /// Turn the other way.
    SetDirection(FanDirection),
}

/// The state of a fan that was retained before its declaration. See [`Fan::restored`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct FanRestored {
    /// On or off.
    pub on: Option<bool>,
    /// The speed, 0 to 100.
    pub percentage: Option<u8>,
    /// The preset.
    pub preset: Option<String>,
    /// Whether it oscillates.
    pub oscillating: Option<bool>,
    /// The direction.
    pub direction: Option<FanDirection>,
}

const STATE: usize = 0;
const SET: usize = 1;
const PERCENTAGE: usize = 2;
const PERCENTAGE_SET: usize = 3;
const PRESET: usize = 4;
const PRESET_SET: usize = 5;
const OSCILLATION: usize = 6;
const OSCILLATION_SET: usize = 7;
const DIRECTION: usize = 8;
const DIRECTION_SET: usize = 9;

const SUFFIXES: [&str; 10] = [
    "state",
    "set",
    "percentage",
    "percentage/set",
    "preset",
    "preset/set",
    "oscillation",
    "oscillation/set",
    "direction",
    "direction/set",
];

const KEYS: [&str; 10] = [
    "state_topic",
    "command_topic",
    "percentage_state_topic",
    "percentage_command_topic",
    "preset_mode_state_topic",
    "preset_mode_command_topic",
    "oscillation_state_topic",
    "oscillation_command_topic",
    "direction_state_topic",
    "direction_command_topic",
];

/// Builder of a [`Fan`]. From [`Entities::fan`].
///
/// A fan takes `ON` and `OFF` on its command topic and publishes them on its state topic. Each
/// part it is declared with has a topic pair of its own: [`percentage`](Self::percentage)
/// (`<base>/<object_id>/percentage` and `.../percentage/set`), [`preset_modes`](Self::preset_modes)
/// (`preset`), [`oscillation`](Self::oscillation) (`oscillation`, with `oscillate_on` and
/// `oscillate_off`), [`direction`](Self::direction) (`direction`, with `forward` and `reverse`).
#[derive(Debug, Clone)]
pub struct FanBuilder {
    entities: Entities,
    common: Common,
    percentage: bool,
    presets: Vec<String>,
    oscillation: bool,
    direction: bool,
    topics: [Option<String>; 10],
}

impl FanBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            percentage: false,
            presets: Vec::new(),
            oscillation: false,
            direction: false,
            topics: Default::default(),
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// Whether the fan has a speed, 0 to 100. Default: no.
    #[must_use]
    pub fn percentage(mut self, percentage: bool) -> Self {
        self.percentage = percentage;
        self
    }

    /// The presets of the fan (`preset_modes`). Default: none.
    #[must_use]
    pub fn preset_modes<I, S>(mut self, presets: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.presets = presets.into_iter().map(Into::into).collect();
        self
    }

    /// Whether the fan can oscillate. Default: no.
    #[must_use]
    pub fn oscillation(mut self, oscillation: bool) -> Self {
        self.oscillation = oscillation;
        self
    }

    /// Whether the fan can turn both ways. Default: no.
    #[must_use]
    pub fn direction(mut self, direction: bool) -> Self {
        self.direction = direction;
        self
    }

    /// The topics of the speed (`percentage_state_topic`, `percentage_command_topic`).
    #[must_use]
    pub fn percentage_topics(
        mut self,
        state: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        self.topics[PERCENTAGE] = Some(state.into());
        self.topics[PERCENTAGE_SET] = Some(command.into());
        self
    }

    /// The topics of the preset (`preset_mode_state_topic`, `preset_mode_command_topic`).
    #[must_use]
    pub fn preset_mode_topics(
        mut self,
        state: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        self.topics[PRESET] = Some(state.into());
        self.topics[PRESET_SET] = Some(command.into());
        self
    }

    /// The topics of the oscillation (`oscillation_state_topic`, `oscillation_command_topic`).
    #[must_use]
    pub fn oscillation_topics(
        mut self,
        state: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        self.topics[OSCILLATION] = Some(state.into());
        self.topics[OSCILLATION_SET] = Some(command.into());
        self
    }

    /// The topics of the direction (`direction_state_topic`, `direction_command_topic`).
    #[must_use]
    pub fn direction_topics(
        mut self,
        state: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        self.topics[DIRECTION] = Some(state.into());
        self.topics[DIRECTION_SET] = Some(command.into());
        self
    }

    /// Announces the fan to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for a preset called `None` (Home Assistant's payload for "no
    /// preset"); otherwise see [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Fan, DeclareError> {
        if self.presets.iter().any(|preset| preset == "None") {
            return Err(DeclareError::Invalid(
                "a preset may not be called None".into(),
            ));
        }
        let id = self.common.object_id.clone();
        let mut topics: [String; 10] = std::array::from_fn(|slot| {
            self.topics[slot]
                .clone()
                .unwrap_or_else(|| self.entities.default_topic(&id, SUFFIXES[slot]))
        });
        topics[STATE] = state_topic(&self.entities, &self.common);
        topics[SET] = command_topic(&self.entities, &self.common);
        let has = [
            true,
            self.percentage,
            !self.presets.is_empty(),
            self.oscillation,
            self.direction,
        ];
        let mut config = Map::new();
        let mut state_topics = Vec::new();
        let mut commands = Vec::new();
        let mut slots = Vec::new();
        for (part, present) in has.into_iter().enumerate() {
            let (state, set) = (part * 2, part * 2 + 1);
            if present {
                insert(&mut config, KEYS[state], topics[state].clone());
                insert(&mut config, KEYS[set], topics[set].clone());
                state_topics.push(topics[state].clone());
                commands.push(topics[set].clone());
                slots.push(set);
            } else {
                topics[state].clear();
            }
        }
        if !self.presets.is_empty() {
            insert(&mut config, "preset_modes", json!(self.presets));
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind("fan", self.common, config, state_topics, commands)
            .await?;
        let presets = self.presets.clone();
        let commands = Commands::new(&core, commands, move |slot, message| {
            let text = text(message)?;
            match slots.get(slot).copied().unwrap_or_default() {
                SET => match text {
                    "ON" => Ok(FanCommand::TurnOn),
                    "OFF" => Ok(FanCommand::TurnOff),
                    _ => Err(format!("{text:?} is neither ON nor OFF")),
                },
                PERCENTAGE_SET => percent(text).map(FanCommand::SetPercentage),
                PRESET_SET => presets
                    .iter()
                    .any(|preset| preset == text)
                    .then(|| FanCommand::SetPreset(text.to_owned()))
                    .ok_or_else(|| format!("{text:?} is not one of the presets")),
                OSCILLATION_SET => match text {
                    "oscillate_on" => Ok(FanCommand::Oscillate(true)),
                    "oscillate_off" => Ok(FanCommand::Oscillate(false)),
                    _ => Err(format!(
                        "{text:?} is neither oscillate_on nor oscillate_off"
                    )),
                },
                _ => FanDirection::parse(text)
                    .map(FanCommand::SetDirection)
                    .ok_or_else(|| format!("{text:?} is neither forward nor reverse")),
            }
        });
        Ok(Fan {
            core,
            topics,
            presets: self.presets,
            commands,
        })
    }
}

/// A fan. From [`FanBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Fan {
    core: Core,
    /// The topics; the state topics of parts the fan does not have are empty.
    topics: [String; 10],
    presets: Vec<String>,
    commands: Commands<FanCommand>,
}

impl Fan {
    handle_common!();

    /// What Home Assistant asks for. Anything that is not a command of the fan is logged and
    /// skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<FanCommand> {
        self.commands.clone()
    }

    /// Takes every command as the new state, until the client is closed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |command| async move {
            match command {
                FanCommand::TurnOn => self.set_on(true).await,
                FanCommand::TurnOff => self.set_on(false).await,
                FanCommand::SetPercentage(value) => self.set_percentage(Some(value)).await,
                FanCommand::SetPreset(preset) => self.set_preset(Some(&preset)).await,
                FanCommand::Oscillate(on) => self.set_oscillating(on).await,
                FanCommand::SetDirection(direction) => self.set_direction(direction).await,
            }
        })
        .await;
    }

    async fn publish(
        &self,
        slot: usize,
        payload: Vec<u8>,
        missing: &'static str,
    ) -> Result<(), PublishError> {
        if self.topics[slot].is_empty() {
            return Err(PublishError::Invalid(missing));
        }
        self.core.set(&self.topics[slot], payload, false).await
    }

    /// Publishes on or off, unless it is what was published last.
    ///
    /// # Errors
    ///
    /// See [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_on(&self, on: bool) -> Result<(), PublishError> {
        let payload = if on { "ON" } else { "OFF" };
        self.publish(STATE, payload.into(), "").await
    }

    /// Publishes the speed, 0 to 100, or `None` for unknown.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] above 100 or for a fan declared without a speed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_percentage(&self, percentage: Option<u8>) -> Result<(), PublishError> {
        let payload = match percentage {
            Some(value) => percent_payload(value)?,
            None => b"None".to_vec(),
        };
        self.publish(PERCENTAGE, payload, "the fan was declared without a speed")
            .await
    }

    /// Publishes the preset, or `None` for no preset.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a preset the fan was not declared with.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_preset(&self, preset: Option<&str>) -> Result<(), PublishError> {
        let payload = match preset {
            Some(preset) if self.presets.iter().any(|known| known == preset) => preset,
            Some(_) => {
                return Err(PublishError::Invalid("not one of the presets of the fan"));
            }
            None => "None",
        };
        self.publish(
            PRESET,
            payload.into(),
            "the fan was declared without presets",
        )
        .await
    }

    /// Publishes whether the fan oscillates.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a fan declared without oscillation.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_oscillating(&self, oscillating: bool) -> Result<(), PublishError> {
        let payload = if oscillating {
            "oscillate_on"
        } else {
            "oscillate_off"
        };
        self.publish(
            OSCILLATION,
            payload.into(),
            "the fan was declared without oscillation",
        )
        .await
    }

    /// Publishes the direction.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a fan declared without a direction.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_direction(&self, direction: FanDirection) -> Result<(), PublishError> {
        self.publish(
            DIRECTION,
            direction.as_str().into(),
            "the fan was declared without a direction",
        )
        .await
    }

    /// What was retained before this declaration; each part the broker had nothing for is
    /// `None`.
    #[must_use]
    pub fn restored(&self) -> FanRestored {
        let text = |slot: usize| {
            let topic = &self.topics[slot];
            (!topic.is_empty())
                .then(|| self.core.restored(topic).map(lossy))
                .flatten()
        };
        FanRestored {
            on: text(STATE).and_then(|value| match value.trim() {
                "ON" => Some(true),
                "OFF" => Some(false),
                _ => None,
            }),
            percentage: text(PERCENTAGE).and_then(|value| percent(&value).ok()),
            preset: text(PRESET).filter(|value| self.presets.contains(value)),
            oscillating: text(OSCILLATION).and_then(|value| match value.trim() {
                "oscillate_on" => Some(true),
                "oscillate_off" => Some(false),
                _ => None,
            }),
            direction: text(DIRECTION).and_then(|value| FanDirection::parse(value.trim())),
        }
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.topics[STATE]
    }
}
