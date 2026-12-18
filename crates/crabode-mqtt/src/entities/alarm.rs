//! An alarm control panel.

use serde_json::{Map, json};

use super::base::{
    Commands, Common, Core, Declared, accept, command_topic_setting, common_settings,
    state_topic_setting,
};
use super::kinds::{command_topic, handle_common, insert, lossy, state_topic, text_enum};
use super::lock::coded;
use super::{DeclareError, Entities};
use crate::PublishError;

text_enum! {
    /// The state of an alarm control panel.
    #[non_exhaustive]
    AlarmState {
        /// Disarmed.
        Disarmed = "disarmed",
        /// Armed, someone is home.
        ArmedHome = "armed_home",
        /// Armed, nobody is home.
        ArmedAway = "armed_away",
        /// Armed for the night.
        ArmedNight = "armed_night",
        /// Armed for a holiday.
        ArmedVacation = "armed_vacation",
        /// Armed with some zones left out.
        ArmedCustomBypass = "armed_custom_bypass",
        /// Waiting before it triggers.
        Pending = "pending",
        /// Arming.
        Arming = "arming",
        /// Disarming.
        Disarming = "disarming",
        /// Triggered.
        Triggered = "triggered",
    }
}

text_enum! {
    /// What Home Assistant asks an alarm control panel to do, and the features that allow it
    /// (`supported_features`); [`Disarm`](Self::Disarm) is always allowed.
    #[non_exhaustive]
    AlarmAction {
        /// Disarm.
        Disarm = "DISARM",
        /// Arm, someone is home.
        ArmHome = "ARM_HOME",
        /// Arm, nobody is home.
        ArmAway = "ARM_AWAY",
        /// Arm for the night.
        ArmNight = "ARM_NIGHT",
        /// Arm for a holiday.
        ArmVacation = "ARM_VACATION",
        /// Arm with some zones left out.
        ArmCustomBypass = "ARM_CUSTOM_BYPASS",
        /// Trigger the alarm.
        Trigger = "TRIGGER",
    }
}

impl AlarmAction {
    fn feature(self) -> Option<&'static str> {
        Some(match self {
            Self::Disarm => return None,
            Self::ArmHome => "arm_home",
            Self::ArmAway => "arm_away",
            Self::ArmNight => "arm_night",
            Self::ArmVacation => "arm_vacation",
            Self::ArmCustomBypass => "arm_custom_bypass",
            Self::Trigger => "trigger",
        })
    }
}

/// What Home Assistant asked an alarm control panel to do. From [`AlarmControlPanel::commands`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AlarmCommand {
    /// What to do.
    pub action: AlarmAction,
    /// The code that was entered, for a panel declared with a
    /// [`code`](AlarmControlPanelBuilder::code); the program checks whether it is right.
    pub code: Option<String>,
}

/// Which code an alarm control panel asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlarmCode {
    /// Digits (`REMOTE_CODE`): Home Assistant shows a keypad.
    Number,
    /// Any text (`REMOTE_CODE_TEXT`).
    Text,
}

/// Builder of an [`AlarmControlPanel`]. From [`Entities::alarm_control_panel`].
///
/// The panel takes `DISARM`, `ARM_HOME`, `ARM_AWAY`, ... on its command topic and publishes an
/// [`AlarmState`]. With a [`code`](Self::code), Home Assistant asks for a code and passes it on
/// (the program checks it), and a command is the JSON object `{"action": "ARM_AWAY", "code":
/// "1234"}`. A code that is known only to Home Assistant is not offered: it would be in the
/// retained config for anyone on the broker to read.
#[derive(Debug, Clone)]
pub struct AlarmControlPanelBuilder {
    entities: Entities,
    common: Common,
    actions: Vec<AlarmAction>,
    code: Option<AlarmCode>,
    code_required: [bool; 3],
}

const CODE_TEMPLATE: &str = r#"{"action": "{{ action }}", "code": {{ code | tojson }}}"#;

impl AlarmControlPanelBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            actions: Vec::new(),
            code: None,
            code_required: [true; 3],
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// What the panel can do besides disarm (`supported_features`). Default: everything, as in
    /// Home Assistant.
    #[must_use]
    pub fn actions(mut self, actions: impl IntoIterator<Item = AlarmAction>) -> Self {
        self.actions = actions
            .into_iter()
            .filter(|action| *action != AlarmAction::Disarm)
            .collect();
        if self.actions.is_empty() {
            self.actions.push(AlarmAction::Disarm);
        }
        self
    }

    /// Home Assistant asks for a code, and sends it with the command. Default: no code.
    #[must_use]
    pub fn code(mut self, code: AlarmCode) -> Self {
        self.code = Some(code);
        self
    }

    /// Whether the code is needed to arm, to disarm and to trigger (`code_arm_required`,
    /// `code_disarm_required`, `code_trigger_required`), for a panel with a [`code`](Self::code).
    /// Default: all three. A panel without a code writes all three as `false`: Home Assistant
    /// refuses to arm one that requires a code it has no way to ask for.
    #[must_use]
    pub fn code_required(mut self, arm: bool, disarm: bool, trigger: bool) -> Self {
        self.code_required = [arm, disarm, trigger];
        self
    }

    /// Announces the panel to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<AlarmControlPanel, DeclareError> {
        let state_topic = state_topic(&self.entities, &self.common);
        let command_topic = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state_topic.clone());
        insert(&mut config, "command_topic", command_topic.clone());
        if !self.actions.is_empty() {
            let features: Vec<&str> = self
                .actions
                .iter()
                .filter_map(|action| action.feature())
                .collect();
            insert(&mut config, "supported_features", json!(features));
        }
        if let Some(code) = self.code {
            insert(
                &mut config,
                "code",
                match code {
                    AlarmCode::Number => "REMOTE_CODE",
                    AlarmCode::Text => "REMOTE_CODE_TEXT",
                },
            );
            insert(&mut config, "command_template", CODE_TEMPLATE);
        }
        for (key, required) in [
            "code_arm_required",
            "code_disarm_required",
            "code_trigger_required",
        ]
        .into_iter()
        .zip(self.code_required)
        {
            if !required || self.code.is_none() {
                insert(&mut config, key, false);
            }
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind(
                "alarm_control_panel",
                self.common,
                config,
                vec![state_topic.clone()],
                vec![command_topic],
            )
            .await?;
        let allowed = self.actions.clone();
        let with_code = self.code.is_some();
        let commands = Commands::new(&core, commands, move |_, message| {
            let (action, code) = coded(message, with_code)?;
            match AlarmAction::parse(&action) {
                Some(action)
                    if action == AlarmAction::Disarm
                        || allowed.is_empty()
                        || allowed.contains(&action) =>
                {
                    Ok(AlarmCommand { action, code })
                }
                _ => Err(format!("{action:?} is not an action of the panel")),
            }
        });
        Ok(AlarmControlPanel {
            core,
            state_topic,
            commands,
        })
    }
}

/// An alarm control panel. From [`AlarmControlPanelBuilder::declare`].
#[derive(Debug, Clone)]
pub struct AlarmControlPanel {
    core: Core,
    state_topic: String,
    commands: Commands<AlarmCommand>,
}

impl AlarmControlPanel {
    handle_common!();

    /// What Home Assistant asks for. Anything else is logged and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<AlarmCommand> {
        self.commands.clone()
    }

    /// Takes every command as the new state at once (armed, disarmed, triggered), whatever the
    /// code, until the client is closed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |command| async move {
            self.set(match command.action {
                AlarmAction::Disarm => AlarmState::Disarmed,
                AlarmAction::ArmHome => AlarmState::ArmedHome,
                AlarmAction::ArmAway => AlarmState::ArmedAway,
                AlarmAction::ArmNight => AlarmState::ArmedNight,
                AlarmAction::ArmVacation => AlarmState::ArmedVacation,
                AlarmAction::ArmCustomBypass => AlarmState::ArmedCustomBypass,
                AlarmAction::Trigger => AlarmState::Triggered,
            })
            .await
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
    pub async fn set(&self, state: AlarmState) -> Result<(), PublishError> {
        self.core
            .set(&self.state_topic, state.as_str().as_bytes().to_vec(), false)
            .await
    }

    /// The state that was retained before this declaration, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<AlarmState> {
        AlarmState::parse(lossy(self.core.restored(&self.state_topic)?).trim())
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}
