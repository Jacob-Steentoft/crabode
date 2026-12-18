//! A humidifier or dehumidifier.

use serde_json::{Map, json};

use super::base::{
    Commands, Common, Core, Declared, accept, command_topic_setting, common_settings, number,
    number_payload, state_topic_setting, text,
};
use super::kinds::{
    command_topic, handle_common, insert, lossy, percent, percent_payload, state_topic, text_enum,
};
use super::{DeclareError, Entities};
use crate::PublishError;

text_enum! {
    /// Whether it adds or removes moisture.
    HumidifierClass {
        /// A humidifier (Home Assistant's default).
        Humidifier = "humidifier",
        /// A dehumidifier.
        Dehumidifier = "dehumidifier",
    }
}

text_enum! {
    /// What a humidifier is doing.
    HumidifierAction {
        /// Off.
        Off = "off",
        /// Adding moisture.
        Humidifying = "humidifying",
        /// Removing moisture.
        Drying = "drying",
        /// On, waiting.
        Idle = "idle",
    }
}

/// What Home Assistant asked a humidifier to do. From [`Humidifier::commands`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HumidifierCommand {
    /// Turn on.
    TurnOn,
    /// Turn off.
    TurnOff,
    /// Set the target humidity, in percent.
    SetHumidity(u8),
    /// Set the mode (one of the modes of the humidifier).
    SetMode(String),
}

/// The state of a humidifier that was retained before its declaration. See
/// [`Humidifier::restored`].
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct HumidifierRestored {
    /// On or off.
    pub on: Option<bool>,
    /// The target humidity.
    pub target_humidity: Option<u8>,
    /// The measured humidity.
    pub current_humidity: Option<f64>,
    /// The mode.
    pub mode: Option<String>,
    /// What it was doing.
    pub action: Option<HumidifierAction>,
}

const STATE: usize = 0;
const SET: usize = 1;
const TARGET: usize = 2;
const TARGET_SET: usize = 3;
const MODE: usize = 4;
const MODE_SET: usize = 5;
const CURRENT: usize = 6;
const ACTION: usize = 7;

const SUFFIXES: [&str; 8] = [
    "state",
    "set",
    "target_humidity",
    "target_humidity/set",
    "mode",
    "mode/set",
    "current_humidity",
    "action",
];

/// Builder of a [`Humidifier`]. From [`Entities::humidifier`].
///
/// A humidifier takes `ON` and `OFF` on its command topic and publishes them on its state
/// topic. The target humidity has `<base>/<object_id>/target_humidity` and
/// `.../target_humidity/set`; [`modes`](Self::modes) adds `mode` and `mode/set`,
/// [`current_humidity`](Self::current_humidity) adds `current_humidity`, and
/// [`action`](Self::action) adds `action`.
#[derive(Debug, Clone)]
pub struct HumidifierBuilder {
    entities: Entities,
    common: Common,
    class: Option<HumidifierClass>,
    modes: Vec<String>,
    current: bool,
    action: bool,
    min: Option<u8>,
    max: Option<u8>,
    topics: [Option<String>; 8],
}

impl HumidifierBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            class: None,
            modes: Vec::new(),
            current: false,
            action: false,
            min: None,
            max: None,
            topics: Default::default(),
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// Humidifier or dehumidifier. Default: Home Assistant's, a humidifier.
    #[must_use]
    pub fn device_class(mut self, class: HumidifierClass) -> Self {
        self.class = Some(class);
        self
    }

    /// The modes of the humidifier (`normal`, `eco`, `boost`, ...). Default: none, and then it
    /// has no mode topics.
    #[must_use]
    pub fn modes<I, S>(mut self, modes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.modes = modes.into_iter().map(Into::into).collect();
        self
    }

    /// Whether it reports the measured humidity. Default: no.
    #[must_use]
    pub fn current_humidity(mut self, current: bool) -> Self {
        self.current = current;
        self
    }

    /// Whether it reports what it is doing. Default: no.
    #[must_use]
    pub fn action(mut self, action: bool) -> Self {
        self.action = action;
        self
    }

    /// The lowest target humidity. Home Assistant's default is 0.
    #[must_use]
    pub fn min_humidity(mut self, min: u8) -> Self {
        self.min = Some(min);
        self
    }

    /// The highest target humidity, at most 100 (Home Assistant's default).
    #[must_use]
    pub fn max_humidity(mut self, max: u8) -> Self {
        self.max = Some(max);
        self
    }

    /// The topics of the target humidity (`target_humidity_state_topic`,
    /// `target_humidity_command_topic`).
    #[must_use]
    pub fn target_humidity_topics(
        mut self,
        state: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        self.topics[TARGET] = Some(state.into());
        self.topics[TARGET_SET] = Some(command.into());
        self
    }

    /// The topics of the mode (`mode_state_topic`, `mode_command_topic`).
    #[must_use]
    pub fn mode_topics(mut self, state: impl Into<String>, command: impl Into<String>) -> Self {
        self.topics[MODE] = Some(state.into());
        self.topics[MODE_SET] = Some(command.into());
        self
    }

    /// The topic of the measured humidity.
    #[must_use]
    pub fn current_humidity_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[CURRENT] = Some(topic.into());
        self
    }

    /// The topic of the action.
    #[must_use]
    pub fn action_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[ACTION] = Some(topic.into());
        self
    }

    /// Announces the humidifier to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for a mode called `None` (Home Assistant's payload for "no
    /// mode"), a highest humidity above 100 or a lowest that is not below the highest;
    /// otherwise see [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Humidifier, DeclareError> {
        if self.modes.iter().any(|mode| mode == "None") {
            return Err(DeclareError::Invalid(
                "a mode may not be called None".into(),
            ));
        }
        let (min, max) = (self.min.unwrap_or(0), self.max.unwrap_or(100));
        if max > 100 || min >= max {
            return Err(DeclareError::Invalid(
                "the humidity range must be 0 to 100, lowest below highest".into(),
            ));
        }
        let id = self.common.object_id.clone();
        let mut topics: [String; 8] = std::array::from_fn(|slot| {
            self.topics[slot]
                .clone()
                .unwrap_or_else(|| self.entities.default_topic(&id, SUFFIXES[slot]))
        });
        topics[STATE] = state_topic(&self.entities, &self.common);
        topics[SET] = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", topics[STATE].clone());
        insert(&mut config, "command_topic", topics[SET].clone());
        insert(
            &mut config,
            "target_humidity_state_topic",
            topics[TARGET].clone(),
        );
        insert(
            &mut config,
            "target_humidity_command_topic",
            topics[TARGET_SET].clone(),
        );
        let mut state_topics = vec![topics[STATE].clone(), topics[TARGET].clone()];
        let mut commands = vec![topics[SET].clone(), topics[TARGET_SET].clone()];
        if self.modes.is_empty() {
            topics[MODE].clear();
        } else {
            insert(&mut config, "mode_state_topic", topics[MODE].clone());
            insert(&mut config, "mode_command_topic", topics[MODE_SET].clone());
            insert(&mut config, "modes", json!(self.modes));
            state_topics.push(topics[MODE].clone());
            commands.push(topics[MODE_SET].clone());
        }
        for (slot, present, key) in [
            (CURRENT, self.current, "current_humidity_topic"),
            (ACTION, self.action, "action_topic"),
        ] {
            if present {
                insert(&mut config, key, topics[slot].clone());
                state_topics.push(topics[slot].clone());
            } else {
                topics[slot].clear();
            }
        }
        if let Some(class) = self.class {
            insert(&mut config, "device_class", class.as_str());
        }
        if let Some(min) = self.min {
            insert(&mut config, "min_humidity", min);
        }
        if let Some(max) = self.max {
            insert(&mut config, "max_humidity", max);
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind("humidifier", self.common, config, state_topics, commands)
            .await?;
        let modes = self.modes.clone();
        let commands = Commands::new(&core, commands, move |slot, message| {
            let text = text(message)?;
            match slot {
                0 => match text {
                    "ON" => Ok(HumidifierCommand::TurnOn),
                    "OFF" => Ok(HumidifierCommand::TurnOff),
                    _ => Err(format!("{text:?} is neither ON nor OFF")),
                },
                1 => percent(text).map(HumidifierCommand::SetHumidity),
                _ => modes
                    .iter()
                    .any(|mode| mode == text)
                    .then(|| HumidifierCommand::SetMode(text.to_owned()))
                    .ok_or_else(|| format!("{text:?} is not one of the modes")),
            }
        });
        Ok(Humidifier {
            core,
            topics,
            modes: self.modes,
            range: (min, max),
            commands,
        })
    }
}

/// A humidifier or dehumidifier. From [`HumidifierBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Humidifier {
    core: Core,
    /// The topics; the state topics of parts it does not have are empty.
    topics: [String; 8],
    modes: Vec<String>,
    range: (u8, u8),
    commands: Commands<HumidifierCommand>,
}

impl Humidifier {
    handle_common!();

    /// What Home Assistant asks for. Anything that is not a command of the humidifier is
    /// logged and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<HumidifierCommand> {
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
                HumidifierCommand::TurnOn => self.set_on(true).await,
                HumidifierCommand::TurnOff => self.set_on(false).await,
                HumidifierCommand::SetHumidity(value) => {
                    self.set_target_humidity(Some(value)).await
                }
                HumidifierCommand::SetMode(mode) => self.set_mode(Some(&mode)).await,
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

    /// Publishes the target humidity, or `None` for unknown.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] outside the range the humidifier was declared with (Home
    /// Assistant would ignore it).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_target_humidity(&self, humidity: Option<u8>) -> Result<(), PublishError> {
        let payload = match humidity {
            Some(value) if (self.range.0..=self.range.1).contains(&value) => {
                percent_payload(value)?
            }
            Some(_) => {
                return Err(PublishError::Invalid(
                    "outside the humidity range of the humidifier",
                ));
            }
            None => b"None".to_vec(),
        };
        self.publish(TARGET, payload, "").await
    }

    /// Publishes the measured humidity, 0 to 100 (Home Assistant rounds it), or `None` for
    /// unknown.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] outside 0 to 100 or for a humidifier declared without it.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_current_humidity(&self, humidity: Option<f64>) -> Result<(), PublishError> {
        let payload = match humidity {
            Some(value) if (0.0..=100.0).contains(&value) => number_payload(value)?,
            Some(_) => return Err(PublishError::Invalid("a humidity is 0 to 100")),
            None => b"None".to_vec(),
        };
        self.publish(
            CURRENT,
            payload,
            "the humidifier was declared without the measured humidity",
        )
        .await
    }

    /// Publishes the mode, or `None` for no mode.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a mode the humidifier was not declared with.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_mode(&self, mode: Option<&str>) -> Result<(), PublishError> {
        let payload = match mode {
            Some(mode) if self.modes.iter().any(|known| known == mode) => mode,
            Some(_) => {
                return Err(PublishError::Invalid(
                    "not one of the modes of the humidifier",
                ));
            }
            None => "None",
        };
        self.publish(
            MODE,
            payload.into(),
            "the humidifier was declared without modes",
        )
        .await
    }

    /// Publishes what the humidifier is doing.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a humidifier declared without an action.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_action(&self, action: HumidifierAction) -> Result<(), PublishError> {
        self.publish(
            ACTION,
            action.as_str().into(),
            "the humidifier was declared without an action",
        )
        .await
    }

    /// What was retained before this declaration; each part the broker had nothing for is
    /// `None`.
    #[must_use]
    pub fn restored(&self) -> HumidifierRestored {
        let text = |slot: usize| {
            let topic = &self.topics[slot];
            (!topic.is_empty())
                .then(|| self.core.restored(topic).map(lossy))
                .flatten()
        };
        HumidifierRestored {
            on: text(STATE).and_then(|value| match value.trim() {
                "ON" => Some(true),
                "OFF" => Some(false),
                _ => None,
            }),
            target_humidity: text(TARGET).and_then(|value| percent(&value).ok()),
            current_humidity: text(CURRENT)
                .and_then(|value| number(value.trim()).ok())
                .filter(|value| (0.0..=100.0).contains(value)),
            mode: text(MODE).filter(|value| self.modes.contains(value)),
            action: text(ACTION).and_then(|value| HumidifierAction::parse(value.trim())),
        }
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.topics[STATE]
    }
}
