//! A cover (a blind, a garage door) and a valve.

use serde_json::{Map, Value, json};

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
    /// What a cover is doing or where it is (the payloads of its state topic).
    CoverState {
        /// Open.
        Open = "open",
        /// Opening.
        Opening = "opening",
        /// Closed.
        Closed = "closed",
        /// Closing.
        Closing = "closing",
        /// Stopped between open and closed. Home Assistant shows it as closed when the position
        /// is 0 (or, without a position, when it was closing), else as open.
        Stopped = "stopped",
    }
}

/// What Home Assistant asked a cover to do. From [`Cover::commands`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CoverCommand {
    /// Open (`open_cover`).
    Open,
    /// Close (`close_cover`).
    Close,
    /// Stop (`stop_cover`).
    Stop,
    /// Move to a position, 0 (closed) to 100 (open) (`set_cover_position`).
    SetPosition(u8),
    /// Tilt to a position, 0 to 100 (`set_cover_tilt_position`, and `open_cover_tilt` as 100,
    /// `close_cover_tilt` as 0).
    SetTilt(u8),
    /// Stop tilting (`stop_cover_tilt`).
    StopTilt,
}

/// The state of a cover that was retained before its declaration. See [`Cover::restored`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct CoverRestored {
    /// The state.
    pub state: Option<CoverState>,
    /// The position, 0 to 100.
    pub position: Option<u8>,
    /// The tilt, 0 to 100.
    pub tilt: Option<u8>,
}

const STATE: usize = 0;
const SET: usize = 1;
const POSITION: usize = 2;
const POSITION_SET: usize = 3;
const TILT: usize = 4;
const TILT_SET: usize = 5;

/// Builder of a [`Cover`]. From [`Entities::cover`].
///
/// The cover takes `OPEN`, `CLOSE` and `STOP` on its command topic and publishes its
/// [`CoverState`] on its state topic. With [`position`](Self::position) it also has a position
/// (`<base>/<object_id>/position` and `.../position/set`), with [`tilt`](Self::tilt) a tilt
/// (`.../tilt` and `.../tilt/set`); both from 0 to 100, Home Assistant's own range.
#[derive(Debug, Clone)]
pub struct CoverBuilder {
    entities: Entities,
    common: Common,
    device_class: Option<String>,
    position: bool,
    tilt: bool,
    stop: bool,
    topics: [Option<String>; 6],
}

impl CoverBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            device_class: None,
            position: false,
            tilt: false,
            stop: true,
            topics: Default::default(),
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// The device class (`blind`, `garage`, `shutter`, ...).
    #[must_use]
    pub fn device_class(mut self, device_class: impl Into<String>) -> Self {
        self.device_class = Some(device_class.into());
        self
    }

    /// Whether the cover has a position that Home Assistant can set. Default: no.
    #[must_use]
    pub fn position(mut self, position: bool) -> Self {
        self.position = position;
        self
    }

    /// Whether the cover can tilt. Default: no.
    #[must_use]
    pub fn tilt(mut self, tilt: bool) -> Self {
        self.tilt = tilt;
        self
    }

    /// Whether the cover can be stopped (`payload_stop`). Default: yes.
    #[must_use]
    pub fn stop(mut self, stop: bool) -> Self {
        self.stop = stop;
        self
    }

    /// The topic of the position (`position_topic`).
    #[must_use]
    pub fn position_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[POSITION] = Some(topic.into());
        self
    }

    /// The topic Home Assistant sends a position to (`set_position_topic`).
    #[must_use]
    pub fn set_position_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[POSITION_SET] = Some(topic.into());
        self
    }

    /// The topic of the tilt (`tilt_status_topic`).
    #[must_use]
    pub fn tilt_status_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[TILT] = Some(topic.into());
        self
    }

    /// The topic Home Assistant sends a tilt to (`tilt_command_topic`).
    #[must_use]
    pub fn tilt_command_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[TILT_SET] = Some(topic.into());
        self
    }

    /// Announces the cover to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Cover, DeclareError> {
        let id = self.common.object_id.clone();
        let topic = |slot: usize, suffix: &str| {
            self.topics[slot]
                .clone()
                .unwrap_or_else(|| self.entities.default_topic(&id, suffix))
        };
        let mut topics = [
            state_topic(&self.entities, &self.common),
            command_topic(&self.entities, &self.common),
            topic(POSITION, "position"),
            topic(POSITION_SET, "position/set"),
            topic(TILT, "tilt"),
            topic(TILT_SET, "tilt/set"),
        ];
        let mut config = Map::new();
        insert(&mut config, "state_topic", topics[STATE].clone());
        insert(&mut config, "command_topic", topics[SET].clone());
        if !self.stop {
            insert(&mut config, "payload_stop", Value::Null);
        }
        if let Some(value) = &self.device_class {
            insert(&mut config, "device_class", value.clone());
        }
        let mut state_topics = vec![topics[STATE].clone()];
        let mut commands = vec![topics[SET].clone()];
        let mut slots = vec![SET];
        if self.position {
            insert(&mut config, "position_topic", topics[POSITION].clone());
            insert(
                &mut config,
                "set_position_topic",
                topics[POSITION_SET].clone(),
            );
            state_topics.push(topics[POSITION].clone());
            commands.push(topics[POSITION_SET].clone());
            slots.push(POSITION_SET);
        } else {
            topics[POSITION].clear();
        }
        if self.tilt {
            insert(&mut config, "tilt_status_topic", topics[TILT].clone());
            insert(&mut config, "tilt_command_topic", topics[TILT_SET].clone());
            state_topics.push(topics[TILT].clone());
            commands.push(topics[TILT_SET].clone());
            slots.push(TILT_SET);
        } else {
            topics[TILT].clear();
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind("cover", self.common, config, state_topics, commands)
            .await?;
        let stop = self.stop;
        let commands = Commands::new(&core, commands, move |slot, message| {
            let text = text(message)?;
            match slots.get(slot) {
                Some(&SET) => match text {
                    "OPEN" => Ok(CoverCommand::Open),
                    "CLOSE" => Ok(CoverCommand::Close),
                    "STOP" if stop => Ok(CoverCommand::Stop),
                    _ => Err(format!("{text:?} is not OPEN, CLOSE or STOP")),
                },
                Some(&POSITION_SET) => percent(text).map(CoverCommand::SetPosition),
                _ if text == "STOP" => Ok(CoverCommand::StopTilt),
                _ => percent(text).map(CoverCommand::SetTilt),
            }
        });
        Ok(Cover {
            core,
            topics,
            commands,
        })
    }
}

/// A cover that Home Assistant can open, close and stop, with a position and a tilt if it was
/// declared with them. From [`CoverBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Cover {
    core: Core,
    /// The topics; those the cover does not have are empty.
    topics: [String; 6],
    commands: Commands<CoverCommand>,
}

impl Cover {
    handle_common!();

    /// What Home Assistant asks for. A payload that is not a command, or a position outside 0
    /// to 100, is logged and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<CoverCommand> {
        self.commands.clone()
    }

    /// Takes every command as the new state until the client is closed: open and close are
    /// done at once (with the position 100 or 0 when the cover has one), stop is `stopped`, a
    /// position or a tilt is taken as it is.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |command| async move {
            let has_position = !self.topics[POSITION].is_empty();
            match command {
                CoverCommand::Open => {
                    if has_position {
                        self.set_position(100).await?;
                    }
                    self.set_state(CoverState::Open).await
                }
                CoverCommand::Close => {
                    if has_position {
                        self.set_position(0).await?;
                    }
                    self.set_state(CoverState::Closed).await
                }
                CoverCommand::Stop => self.set_state(CoverState::Stopped).await,
                CoverCommand::SetPosition(position) => {
                    self.set_position(position).await?;
                    self.set_state(if position == 0 {
                        CoverState::Closed
                    } else {
                        CoverState::Open
                    })
                    .await
                }
                CoverCommand::SetTilt(tilt) => self.set_tilt(tilt).await,
                CoverCommand::StopTilt => Ok(()),
            }
        })
        .await;
    }

    /// Publishes the state, unless it is the one published last.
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
    pub async fn set_state(&self, state: CoverState) -> Result<(), PublishError> {
        self.core
            .set(
                &self.topics[STATE],
                state.as_str().as_bytes().to_vec(),
                false,
            )
            .await
    }

    /// Publishes the position, 0 (closed) to 100 (open), unless it is the one published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] above 100 or for a cover declared without a position.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_position(&self, position: u8) -> Result<(), PublishError> {
        self.publish_part(
            POSITION,
            position,
            "the cover was declared without a position",
        )
        .await
    }

    /// Publishes the tilt, 0 to 100, unless it is the one published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] above 100 or for a cover declared without a tilt.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_tilt(&self, tilt: u8) -> Result<(), PublishError> {
        self.publish_part(TILT, tilt, "the cover was declared without a tilt")
            .await
    }

    async fn publish_part(
        &self,
        slot: usize,
        value: u8,
        missing: &'static str,
    ) -> Result<(), PublishError> {
        if self.topics[slot].is_empty() {
            return Err(PublishError::Invalid(missing));
        }
        self.core
            .set(&self.topics[slot], percent_payload(value)?, false)
            .await
    }

    /// What was retained before this declaration; each part the broker had nothing for is
    /// `None`.
    #[must_use]
    pub fn restored(&self) -> CoverRestored {
        let text = |slot: usize| {
            let topic = &self.topics[slot];
            (!topic.is_empty())
                .then(|| self.core.restored(topic).map(lossy))
                .flatten()
        };
        CoverRestored {
            state: text(STATE).and_then(|value| CoverState::parse(value.trim())),
            position: text(POSITION).and_then(|value| percent(&value).ok()),
            tilt: text(TILT).and_then(|value| percent(&value).ok()),
        }
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.topics[STATE]
    }
}

// ---------------------------------------------------------------------------------------
// Valve

text_enum! {
    /// What a valve is doing or where it is.
    ValveState {
        /// Open.
        Open = "open",
        /// Opening.
        Opening = "opening",
        /// Closed.
        Closed = "closed",
        /// Closing.
        Closing = "closing",
    }
}

/// What Home Assistant asked a valve to do. From [`Valve::commands`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValveCommand {
    /// Open (`open_valve`). A valve that reports its position gets
    /// [`SetPosition(100)`](Self::SetPosition) instead.
    Open,
    /// Close (`close_valve`). A valve that reports its position gets
    /// [`SetPosition(0)`](Self::SetPosition) instead.
    Close,
    /// Stop (`stop_valve`), for a valve declared with [`stop`](ValveBuilder::stop).
    Stop,
    /// Move to a position, 0 (closed) to 100 (open) (`set_valve_position`), for a valve that
    /// reports its position.
    SetPosition(u8),
}

/// The state of a valve that was retained before its declaration. See [`Valve::restored`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ValveRestored {
    /// The state (`opening` or `closing` only, for a valve that reports its position).
    pub state: Option<ValveState>,
    /// The position, 0 to 100.
    pub position: Option<u8>,
}

/// Builder of a [`Valve`]. From [`Entities::valve`].
///
/// A valve takes `OPEN` and `CLOSE` (and `STOP` with [`stop`](Self::stop)) on its command
/// topic. One that [`reports_position`](Self::reports_position) also takes a position from 0 to
/// 100 there, and publishes its position (with `opening` or `closing` while it moves) instead
/// of `open` and `closed`.
#[derive(Debug, Clone)]
pub struct ValveBuilder {
    entities: Entities,
    common: Common,
    device_class: Option<String>,
    reports_position: bool,
    stop: bool,
}

impl ValveBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            device_class: None,
            reports_position: false,
            stop: false,
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// The device class (`water` or `gas`).
    #[must_use]
    pub fn device_class(mut self, device_class: impl Into<String>) -> Self {
        self.device_class = Some(device_class.into());
        self
    }

    /// Whether the valve has a position, 0 to 100 (`reports_position`). Default: no.
    #[must_use]
    pub fn reports_position(mut self, reports_position: bool) -> Self {
        self.reports_position = reports_position;
        self
    }

    /// Whether the valve can be stopped (`payload_stop`). Default: no, as in Home Assistant.
    #[must_use]
    pub fn stop(mut self, stop: bool) -> Self {
        self.stop = stop;
        self
    }

    /// Announces the valve to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Valve, DeclareError> {
        let state_topic = state_topic(&self.entities, &self.common);
        let command_topic = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state_topic.clone());
        insert(&mut config, "command_topic", command_topic.clone());
        if self.reports_position {
            insert(&mut config, "reports_position", true);
        }
        if self.stop {
            insert(&mut config, "payload_stop", "STOP");
        }
        if let Some(value) = &self.device_class {
            insert(&mut config, "device_class", value.clone());
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind(
                "valve",
                self.common,
                config,
                vec![state_topic.clone()],
                vec![command_topic],
            )
            .await?;
        let (stop, position) = (self.stop, self.reports_position);
        let commands = Commands::new(&core, commands, move |_, message| {
            let text = text(message)?;
            match text {
                "OPEN" => Ok(ValveCommand::Open),
                "CLOSE" => Ok(ValveCommand::Close),
                "STOP" if stop => Ok(ValveCommand::Stop),
                _ if position => percent(text).map(ValveCommand::SetPosition),
                _ => Err(format!("{text:?} is not a command of the valve")),
            }
        });
        Ok(Valve {
            core,
            state_topic,
            reports_position: self.reports_position,
            commands,
        })
    }
}

/// A valve that Home Assistant can open and close. From [`ValveBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Valve {
    core: Core,
    state_topic: String,
    reports_position: bool,
    commands: Commands<ValveCommand>,
}

impl Valve {
    handle_common!();

    /// What Home Assistant asks for. Anything else is logged and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<ValveCommand> {
        self.commands.clone()
    }

    /// Takes every command as the new state until the client is closed: open, close and a
    /// position are done at once; stop changes nothing.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |command| async move {
            match (command, self.reports_position) {
                (ValveCommand::Open, false) => self.set_state(ValveState::Open).await,
                (ValveCommand::Close, false) => self.set_state(ValveState::Closed).await,
                (ValveCommand::Open, true) => self.set_position(100, None).await,
                (ValveCommand::Close, true) => self.set_position(0, None).await,
                (ValveCommand::SetPosition(position), _) => self.set_position(position, None).await,
                (ValveCommand::Stop, _) => Ok(()),
            }
        })
        .await;
    }

    /// Publishes the state of a valve without a position, unless it is the one published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a valve that reports its position (use
    /// [`set_position`](Self::set_position)).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_state(&self, state: ValveState) -> Result<(), PublishError> {
        if self.reports_position {
            return Err(PublishError::Invalid(
                "a valve that reports its position publishes a position",
            ));
        }
        self.core
            .set(&self.state_topic, state.as_str().as_bytes().to_vec(), false)
            .await
    }

    /// Publishes the position of a valve that reports it, 0 to 100, and whether it is
    /// `opening` or `closing` (`None` when it stands still), unless it is what was published
    /// last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] above 100, for a moving state other than opening or closing,
    /// or for a valve without a position.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_position(
        &self,
        position: u8,
        moving: Option<ValveState>,
    ) -> Result<(), PublishError> {
        if !self.reports_position {
            return Err(PublishError::Invalid(
                "the valve was declared without a position",
            ));
        }
        percent_payload(position)?;
        let payload = match moving {
            None => json!({ "position": position }),
            Some(state @ (ValveState::Opening | ValveState::Closing)) => {
                json!({ "position": position, "state": state.as_str() })
            }
            Some(_) => {
                return Err(PublishError::Invalid("a valve moves by opening or closing"));
            }
        };
        self.core
            .set(&self.state_topic, payload.to_string().into_bytes(), false)
            .await
    }

    /// What was retained before this declaration.
    #[must_use]
    pub fn restored(&self) -> ValveRestored {
        let Some(text) = self.core.restored(&self.state_topic).map(lossy) else {
            return ValveRestored::default();
        };
        if let Ok(Value::Object(object)) = serde_json::from_str::<Value>(&text) {
            return ValveRestored {
                state: object
                    .get("state")
                    .and_then(Value::as_str)
                    .and_then(ValveState::parse),
                position: object
                    .get("position")
                    .and_then(Value::as_f64)
                    .and_then(|value| percent(&value.to_string()).ok()),
            };
        }
        if self.reports_position {
            ValveRestored {
                state: None,
                position: percent(&text).ok(),
            }
        } else {
            ValveRestored {
                state: ValveState::parse(text.trim()),
                position: None,
            }
        }
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}
