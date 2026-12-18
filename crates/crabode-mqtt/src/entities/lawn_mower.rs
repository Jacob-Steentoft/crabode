//! A lawn mower.

use serde_json::Map;

use super::base::{Commands, Common, Core, Declared, accept, common_settings, text};
use super::kinds::{handle_common, insert, lossy, text_enum};
use super::{DeclareError, Entities};
use crate::PublishError;

text_enum! {
    /// What a lawn mower is doing.
    LawnMowerActivity {
        /// Mowing.
        Mowing = "mowing",
        /// Paused.
        Paused = "paused",
        /// In its dock.
        Docked = "docked",
        /// On its way back to the dock.
        Returning = "returning",
        /// Standing still, not docked.
        Idle = "idle",
        /// Stuck or failing.
        Error = "error",
    }
}

text_enum! {
    /// What Home Assistant can ask a lawn mower to do. From [`LawnMower::commands`].
    LawnMowerCommand {
        /// Start or resume mowing.
        StartMowing = "start_mowing",
        /// Pause.
        Pause = "pause",
        /// Go back to the dock.
        Dock = "dock",
        /// Stop. Needs Home Assistant 2026.10 or later; an older one does not offer it.
        Stop = "stop",
    }
}

const ALL: [LawnMowerCommand; 4] = [
    LawnMowerCommand::StartMowing,
    LawnMowerCommand::Pause,
    LawnMowerCommand::Dock,
    LawnMowerCommand::Stop,
];

impl LawnMowerCommand {
    /// The activity Home Assistant assumes after this command.
    #[must_use]
    pub fn activity(self) -> LawnMowerActivity {
        match self {
            Self::StartMowing => LawnMowerActivity::Mowing,
            Self::Pause => LawnMowerActivity::Paused,
            Self::Dock => LawnMowerActivity::Docked,
            Self::Stop => LawnMowerActivity::Idle,
        }
    }
}

/// Builder of a [`LawnMower`]. From [`Entities::lawn_mower`].
///
/// A lawn mower publishes its activity on `<base>/<object_id>/activity`; each command it takes
/// has a topic of its own, `<base>/<object_id>/<command>` (`start_mowing`, `pause`, `dock`,
/// `stop`), with the command's name as the payload.
#[derive(Debug, Clone)]
pub struct LawnMowerBuilder {
    entities: Entities,
    common: Common,
    commands: Vec<LawnMowerCommand>,
    activity_topic: Option<String>,
}

impl LawnMowerBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            commands: ALL.to_vec(),
            activity_topic: None,
        }
    }

    common_settings!();

    /// The commands it takes (its features). Default: all four; `Stop` needs Home Assistant 2026.10
    /// or later.
    #[must_use]
    pub fn commands(mut self, commands: impl IntoIterator<Item = LawnMowerCommand>) -> Self {
        self.commands = commands.into_iter().collect();
        self
    }

    /// The topic of the activity. Default: `<base>/<object_id>/activity`.
    #[must_use]
    pub fn activity_topic(mut self, topic: impl Into<String>) -> Self {
        self.activity_topic = Some(topic.into());
        self
    }

    /// Announces the lawn mower to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<LawnMower, DeclareError> {
        let id = self.common.object_id.clone();
        let activity = self
            .activity_topic
            .clone()
            .unwrap_or_else(|| self.entities.default_topic(&id, "activity"));
        let mut config = Map::new();
        insert(&mut config, "activity_state_topic", activity.clone());
        let mut topics = Vec::new();
        let mut kinds = Vec::new();
        for command in ALL {
            if self.commands.contains(&command) {
                let topic = self.entities.default_topic(&id, command.as_str());
                insert(
                    &mut config,
                    &format!("{}_command_topic", command.as_str()),
                    topic.clone(),
                );
                topics.push(topic);
                kinds.push(command);
            }
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind(
                "lawn_mower",
                self.common,
                config,
                vec![activity.clone()],
                topics,
            )
            .await?;
        let commands = Commands::new(&core, commands, move |slot, message| {
            let text = text(message)?;
            let expected = kinds.get(slot).copied().ok_or("an unknown topic")?;
            if text == expected.as_str() {
                Ok(expected)
            } else {
                Err(format!("{text:?} is not {}", expected.as_str()))
            }
        });
        Ok(LawnMower {
            core,
            activity_topic: activity,
            commands,
        })
    }
}

/// A lawn mower. From [`LawnMowerBuilder::declare`].
#[derive(Debug, Clone)]
pub struct LawnMower {
    core: Core,
    activity_topic: String,
    commands: Commands<LawnMowerCommand>,
}

impl LawnMower {
    handle_common!();

    /// What Home Assistant asks for.
    #[must_use]
    pub fn commands(&self) -> Commands<LawnMowerCommand> {
        self.commands.clone()
    }

    /// Takes every command as done: publishes the activity Home Assistant assumes after it,
    /// until the client is closed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |command| async move {
            self.set_activity(Some(command.activity())).await
        })
        .await;
    }

    /// Publishes the activity, or `None` for unknown, unless it is what was published last.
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
    pub async fn set_activity(
        &self,
        activity: Option<LawnMowerActivity>,
    ) -> Result<(), PublishError> {
        let payload = activity.map_or("None", LawnMowerActivity::as_str);
        self.core
            .set(&self.activity_topic, payload.as_bytes().to_vec(), false)
            .await
    }

    /// The activity that was retained before this declaration, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<LawnMowerActivity> {
        LawnMowerActivity::parse(lossy(self.core.restored(&self.activity_topic)?).trim())
    }

    /// The topic of the activity.
    #[must_use]
    pub fn activity_topic(&self) -> &str {
        &self.activity_topic
    }
}
