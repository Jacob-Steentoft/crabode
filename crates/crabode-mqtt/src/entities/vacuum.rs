//! A robot vacuum.

use serde_json::{Map, Value, json};

use super::base::{
    Commands, Common, Core, Declared, command_topic_setting, common_settings, state_topic_setting,
    text,
};
use super::kinds::{command_topic, handle_common, insert, state_topic, text_enum};
use super::{DeclareError, Entities};
use crate::PublishError;

text_enum! {
    /// What a vacuum is doing.
    VacuumActivity {
        /// Cleaning.
        Cleaning = "cleaning",
        /// In its dock.
        Docked = "docked",
        /// Standing still, not docked.
        Idle = "idle",
        /// Paused.
        Paused = "paused",
        /// On its way back to the dock.
        Returning = "returning",
        /// Stuck or failing.
        Error = "error",
    }
}

text_enum! {
    /// A command of a vacuum without arguments, sent to its command topic.
    VacuumAction {
        /// Start or resume cleaning.
        Start = "start",
        /// Pause.
        Pause = "pause",
        /// Stop.
        Stop = "stop",
        /// Go back to the dock.
        ReturnToBase = "return_to_base",
        /// Clean the spot it is on.
        CleanSpot = "clean_spot",
        /// Make a sound to be found.
        Locate = "locate",
    }
}

const ACTIONS: [VacuumAction; 6] = [
    VacuumAction::Start,
    VacuumAction::Pause,
    VacuumAction::Stop,
    VacuumAction::ReturnToBase,
    VacuumAction::CleanSpot,
    VacuumAction::Locate,
];

impl VacuumAction {
    /// Its name in `supported_features`.
    fn feature(self) -> &'static str {
        match self {
            Self::ReturnToBase => "return_home",
            other => other.as_str(),
        }
    }
}

/// What Home Assistant asked a vacuum to do. From [`Vacuum::commands`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum VacuumCommand {
    /// One of the commands without arguments.
    Action(VacuumAction),
    /// Set the fan speed (one of the vacuum's fan speeds).
    SetFanSpeed(String),
    /// `vacuum.send_command`: the command, and its parameters when they were given as an
    /// object (Home Assistant drops parameters given as a list).
    SendCommand {
        /// The command.
        command: String,
        /// The parameters.
        params: Map<String, Value>,
    },
    /// `vacuum.clean_area`: the segments Home Assistant mapped the areas to, in order.
    CleanSegments(Vec<String>),
}

/// The state of a vacuum, as the program publishes it.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct VacuumState {
    /// What it is doing, `None` for unknown.
    pub activity: Option<VacuumActivity>,
    /// The fan speed.
    pub fan_speed: Option<String>,
    /// The segments it can clean (rooms of its map), as id and name. Left `None`, Home
    /// Assistant keeps the ones it had.
    pub segments: Option<Vec<(String, String)>>,
}

impl VacuumState {
    /// A vacuum doing this.
    #[must_use]
    pub fn new(activity: VacuumActivity) -> Self {
        Self {
            activity: Some(activity),
            ..Self::default()
        }
    }

    /// With this fan speed.
    #[must_use]
    pub fn fan_speed(mut self, speed: impl Into<String>) -> Self {
        self.fan_speed = Some(speed.into());
        self
    }

    /// With these segments, as id and name.
    #[must_use]
    pub fn segments<I, A, B>(mut self, segments: I) -> Self
    where
        I: IntoIterator<Item = (A, B)>,
        A: Into<String>,
        B: Into<String>,
    {
        self.segments = Some(
            segments
                .into_iter()
                .map(|(id, name)| (id.into(), name.into()))
                .collect(),
        );
        self
    }
}

const COMMAND: usize = 0;
const FAN_SPEED: usize = 1;
const SEND: usize = 2;
const SEGMENTS: usize = 3;

/// Builder of a [`Vacuum`]. From [`Entities::vacuum`].
///
/// A vacuum publishes its state as JSON on its state topic (default
/// `<base>/<object_id>/state`) and takes [`VacuumAction`]s on its command topic (default
/// `<base>/<object_id>/set`). [`fan_speeds`](Self::fan_speeds) adds `.../fan_speed/set`,
/// [`send_command`](Self::send_command) adds `.../send_command`, and
/// [`segments`](Self::segments) adds `.../clean_segments`.
#[derive(Debug, Clone)]
pub struct VacuumBuilder {
    entities: Entities,
    common: Common,
    actions: Vec<VacuumAction>,
    fan_speeds: Vec<String>,
    send_command: bool,
    segments: bool,
}

impl VacuumBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            actions: vec![
                VacuumAction::Start,
                VacuumAction::Stop,
                VacuumAction::ReturnToBase,
                VacuumAction::CleanSpot,
            ],
            fan_speeds: Vec::new(),
            send_command: false,
            segments: false,
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// The commands without arguments it takes. Default: Home Assistant's, start, stop,
    /// return to base and clean spot.
    #[must_use]
    pub fn actions(mut self, actions: impl IntoIterator<Item = VacuumAction>) -> Self {
        self.actions = actions.into_iter().collect();
        self
    }

    /// The fan speeds it has. Default: none, and then it has no fan speed.
    #[must_use]
    pub fn fan_speeds<I, S>(mut self, speeds: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.fan_speeds = speeds.into_iter().map(Into::into).collect();
        self
    }

    /// Whether it takes `vacuum.send_command`. Default: no.
    #[must_use]
    pub fn send_command(mut self, send_command: bool) -> Self {
        self.send_command = send_command;
        self
    }

    /// Whether it cleans segments (`vacuum.clean_area`, once someone has mapped the areas of
    /// Home Assistant to the segments the state reports). Default: no.
    ///
    /// Needs Home Assistant 2026.5 or later; an older one does not offer `clean_area`.
    #[must_use]
    pub fn segments(mut self, segments: bool) -> Self {
        self.segments = segments;
        self
    }

    /// Announces the vacuum to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for an empty fan speed; otherwise see [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Vacuum, DeclareError> {
        if self.fan_speeds.iter().any(String::is_empty) {
            return Err(DeclareError::Invalid("a fan speed may not be empty".into()));
        }
        let id = self.common.object_id.clone();
        let state = state_topic(&self.entities, &self.common);
        let mut topics = vec![command_topic(&self.entities, &self.common)];
        let mut slots = vec![COMMAND];
        let mut config = Map::new();
        insert(&mut config, "state_topic", state.clone());
        insert(&mut config, "command_topic", topics[0].clone());
        let mut features: Vec<&str> = ACTIONS
            .iter()
            .filter(|action| self.actions.contains(action))
            .map(|action| action.feature())
            .collect();
        for (slot, present, key, suffix) in [
            (
                FAN_SPEED,
                !self.fan_speeds.is_empty(),
                "set_fan_speed_topic",
                "fan_speed/set",
            ),
            (
                SEND,
                self.send_command,
                "send_command_topic",
                "send_command",
            ),
            (
                SEGMENTS,
                self.segments,
                "clean_segments_command_topic",
                "clean_segments",
            ),
        ] {
            if present {
                let topic = self.entities.default_topic(&id, suffix);
                insert(&mut config, key, topic.clone());
                topics.push(topic);
                slots.push(slot);
            }
        }
        if !self.fan_speeds.is_empty() {
            features.push("fan_speed");
            insert(&mut config, "fan_speed_list", json!(self.fan_speeds));
        }
        if self.send_command {
            features.push("send_command");
        }
        insert(&mut config, "supported_features", json!(features));
        let Declared { core, commands } = self
            .entities
            .declare_kind("vacuum", self.common, config, vec![state.clone()], topics)
            .await?;
        let (actions, speeds) = (self.actions.clone(), self.fan_speeds.clone());
        let commands = Commands::new(&core, commands, move |slot, message| {
            let text = text(message)?;
            match slots.get(slot).copied().unwrap_or_default() {
                COMMAND => VacuumAction::parse(text)
                    .filter(|action| actions.contains(action))
                    .map(VacuumCommand::Action)
                    .ok_or_else(|| format!("{text:?} is not one of the vacuum's commands")),
                FAN_SPEED => speeds
                    .iter()
                    .any(|speed| speed == text)
                    .then(|| VacuumCommand::SetFanSpeed(text.to_owned()))
                    .ok_or_else(|| format!("{text:?} is not one of the fan speeds")),
                SEND => Ok(send_command(text)),
                _ => serde_json::from_str::<Vec<Value>>(text)
                    .ok()
                    .map(|ids| {
                        ids.iter()
                            .map(|id| id.as_str().map_or_else(|| id.to_string(), str::to_owned))
                            .collect()
                    })
                    .map(VacuumCommand::CleanSegments)
                    .ok_or_else(|| format!("{text:?} is not a list of segments")),
            }
        });
        Ok(Vacuum {
            core,
            state_topic: state,
            fan_speeds: self.fan_speeds,
            commands,
        })
    }
}

fn send_command(text: &str) -> VacuumCommand {
    if let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(text)
        && let Some(Value::String(command)) = map.remove("command")
    {
        return VacuumCommand::SendCommand {
            command,
            params: map,
        };
    }
    VacuumCommand::SendCommand {
        command: text.to_owned(),
        params: Map::new(),
    }
}

/// A robot vacuum. From [`VacuumBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Vacuum {
    core: Core,
    state_topic: String,
    fan_speeds: Vec<String>,
    commands: Commands<VacuumCommand>,
}

impl Vacuum {
    handle_common!();

    /// What Home Assistant asks for. Anything that is not a command of the vacuum is logged
    /// and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<VacuumCommand> {
        self.commands.clone()
    }

    /// Publishes the state, unless it is what was published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a fan speed the vacuum was not declared with; otherwise
    /// see [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set(&self, state: &VacuumState) -> Result<(), PublishError> {
        let mut map = Map::new();
        insert(
            &mut map,
            "state",
            state.activity.map(VacuumActivity::as_str),
        );
        if let Some(speed) = &state.fan_speed {
            if !self.fan_speeds.contains(speed) {
                return Err(PublishError::Invalid(
                    "not one of the fan speeds of the vacuum",
                ));
            }
            insert(&mut map, "fan_speed", speed.clone());
        }
        if let Some(segments) = &state.segments {
            let segments: Map<String, Value> = segments
                .iter()
                .map(|(id, name)| (id.clone(), Value::String(name.clone())))
                .collect();
            insert(&mut map, "segments", segments);
        }
        let payload = serde_json::to_vec(&Value::Object(map))
            .map_err(|_| PublishError::Invalid("the state is not JSON"))?;
        self.core.set(&self.state_topic, payload, false).await
    }

    /// The state that was retained before this declaration, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<VacuumState> {
        let value: Value = serde_json::from_slice(self.core.restored(&self.state_topic)?).ok()?;
        let value = value.as_object()?;
        Some(VacuumState {
            activity: value
                .get("state")
                .and_then(Value::as_str)
                .and_then(VacuumActivity::parse),
            fan_speed: value
                .get("fan_speed")
                .and_then(Value::as_str)
                .map(str::to_owned),
            segments: value.get("segments").and_then(Value::as_object).map(|map| {
                map.iter()
                    .map(|(id, name)| {
                        (
                            id.clone(),
                            name.as_str()
                                .map_or_else(|| name.to_string(), str::to_owned),
                        )
                    })
                    .collect()
            }),
        })
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}
