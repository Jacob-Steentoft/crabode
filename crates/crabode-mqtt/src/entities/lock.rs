//! A lock.

use serde_json::{Map, Value};

use super::base::{
    Commands, Common, Core, Declared, accept, command_topic_setting, common_settings,
    state_topic_setting, text,
};
use super::kinds::{command_topic, handle_common, insert, lossy, state_topic, text_enum};
use super::{DeclareError, Entities};
use crate::{Message, PublishError};

text_enum! {
    /// The state of a lock (the payloads of its state topic).
    LockState {
        /// Locked.
        Locked = "LOCKED",
        /// Locking.
        Locking = "LOCKING",
        /// Unlocked.
        Unlocked = "UNLOCKED",
        /// Unlocking.
        Unlocking = "UNLOCKING",
        /// Open (the latch is open).
        Open = "OPEN",
        /// Opening.
        Opening = "OPENING",
        /// Jammed.
        Jammed = "JAMMED",
    }
}

text_enum! {
    /// What Home Assistant asks a lock to do.
    LockAction {
        /// Lock (`lock.lock`).
        Lock = "LOCK",
        /// Unlock (`lock.unlock`).
        Unlock = "UNLOCK",
        /// Open the latch (`lock.open`), for a lock declared with [`open`](LockBuilder::open).
        Open = "OPEN",
    }
}

/// What Home Assistant asked a lock to do. From [`Lock::commands`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LockCommand {
    /// What to do.
    pub action: LockAction,
    /// The code that was given, for a lock declared with a
    /// [`code_format`](LockBuilder::code_format); Home Assistant has checked it against the
    /// format, the program checks whether it is right.
    pub code: Option<String>,
}

/// Builder of a [`Lock`]. From [`Entities::lock`].
///
/// A lock takes `LOCK`, `UNLOCK` (and `OPEN` with [`open`](Self::open)) on its command topic and
/// publishes a [`LockState`]. With a [`code_format`](Self::code_format), Home Assistant asks for a
/// code, and a command is the JSON object `{"action": "LOCK", "code": "1234"}` (written by a
/// `command_template` that the builder adds).
#[derive(Debug, Clone)]
pub struct LockBuilder {
    entities: Entities,
    common: Common,
    open: bool,
    code_format: Option<String>,
}

const CODE_TEMPLATE: &str = r#"{"action": "{{ value }}", "code": {{ code | tojson }}}"#;

impl LockBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            open: false,
            code_format: None,
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// Whether the lock can open its latch (`payload_open`). Default: no.
    #[must_use]
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// A regular expression the code must match (`code_format`, `^\d{4}$` for four digits).
    /// Home Assistant then asks for a code, refuses one that does not match, and sends it
    /// with the command. Default: no code.
    #[must_use]
    pub fn code_format(mut self, pattern: impl Into<String>) -> Self {
        self.code_format = Some(pattern.into());
        self
    }

    /// Announces the lock to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Lock, DeclareError> {
        let state_topic = state_topic(&self.entities, &self.common);
        let command_topic = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state_topic.clone());
        insert(&mut config, "command_topic", command_topic.clone());
        if self.open {
            insert(&mut config, "payload_open", "OPEN");
        }
        if let Some(pattern) = &self.code_format {
            insert(&mut config, "code_format", pattern.clone());
            insert(&mut config, "command_template", CODE_TEMPLATE);
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind(
                "lock",
                self.common,
                config,
                vec![state_topic.clone()],
                vec![command_topic],
            )
            .await?;
        let (open, with_code) = (self.open, self.code_format.is_some());
        let commands = Commands::new(&core, commands, move |_, message| {
            let (action, code) = coded(message, with_code)?;
            match LockAction::parse(&action) {
                Some(LockAction::Open) if !open => Err("the lock was declared without open".into()),
                Some(action) => Ok(LockCommand { action, code }),
                None => Err(format!("{action:?} is not LOCK, UNLOCK or OPEN")),
            }
        });
        Ok(Lock {
            core,
            state_topic,
            commands,
        })
    }
}

/// The action and the code of a command: plain text, or the JSON of the code template.
pub(crate) fn coded(
    message: &Message,
    with_code: bool,
) -> Result<(String, Option<String>), String> {
    let text = text(message)?;
    if !with_code {
        return Ok((text.to_owned(), None));
    }
    let value: Value =
        serde_json::from_str(text).map_err(|_| "the command is not JSON".to_string())?;
    let action = value
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| "the command has no action".to_string())?;
    let code = match value.get("code") {
        None | Some(Value::Null) => None,
        Some(Value::String(code)) => Some(code.clone()),
        Some(other) => Some(other.to_string()),
    };
    Ok((action.to_owned(), code))
}

/// A lock. From [`LockBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Lock {
    core: Core,
    state_topic: String,
    commands: Commands<LockCommand>,
}

impl Lock {
    handle_common!();

    /// What Home Assistant asks for. Anything else is logged and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<LockCommand> {
        self.commands.clone()
    }

    /// Takes every command as the new state (locked, unlocked, open), whatever the code,
    /// until the client is closed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |command| async move {
            self.set(match command.action {
                LockAction::Lock => LockState::Locked,
                LockAction::Unlock => LockState::Unlocked,
                LockAction::Open => LockState::Open,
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
    pub async fn set(&self, state: LockState) -> Result<(), PublishError> {
        self.core
            .set(&self.state_topic, state.as_str().as_bytes().to_vec(), false)
            .await
    }

    /// The state that was retained before this declaration, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<LockState> {
        LockState::parse(lossy(self.core.restored(&self.state_topic)?).trim())
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}
