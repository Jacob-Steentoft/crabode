//! Infrared: an emitter that sends what Home Assistant asks, and a receiver that reports
//! what it hears.

use serde_json::{Map, Value, json};

use super::base::{Commands, Common, Core, Declared, common_settings};
use super::kinds::{command_topic, handle_common, insert, state_topic};
use super::{DeclareError, Entities};
use crate::PublishError;

/// An infrared command Home Assistant asks an emitter to send. From
/// [`InfraredEmitter::commands`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InfraredCommand {
    /// The raw timings in microseconds, as the protocol library of Home Assistant makes them
    /// (pulses positive, spaces negative).
    pub timings: Vec<i64>,
    /// The carrier frequency in hertz, if the command has one.
    pub modulation: Option<u32>,
    /// How many times to repeat it.
    pub repeat_count: u32,
}

impl InfraredCommand {
    fn from_json(text: &str) -> Result<Self, String> {
        let value: Value =
            serde_json::from_str(text).map_err(|error| format!("not JSON: {error}"))?;
        let timings = value
            .get("timings")
            .and_then(Value::as_array)
            .and_then(|list| list.iter().map(Value::as_i64).collect::<Option<Vec<_>>>())
            .filter(|timings| !timings.is_empty())
            .ok_or("no list of timings")?;
        let number = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
        };
        Ok(Self {
            timings,
            modulation: number("modulation"),
            repeat_count: number("repeat_count").unwrap_or_default(),
        })
    }
}

/// An infrared signal a receiver heard. See [`InfraredReceiver::received`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InfraredSignal {
    /// The raw timings in microseconds (pulses positive, spaces negative).
    pub timings: Vec<i64>,
    /// The carrier frequency in hertz, if known.
    pub modulation: Option<u32>,
}

impl InfraredSignal {
    /// A signal of these timings, without a known carrier frequency.
    #[must_use]
    pub fn new(timings: impl Into<Vec<i64>>) -> Self {
        Self {
            timings: timings.into(),
            modulation: None,
        }
    }

    /// With this carrier frequency, in hertz.
    #[must_use]
    pub fn modulation(mut self, hertz: u32) -> Self {
        self.modulation = Some(hertz);
        self
    }
}

/// Builder of an [`InfraredEmitter`]. From [`Entities::infrared_emitter`].
///
/// Home Assistant has no action of its own for an emitter: integrations that use one (a
/// remote for a TV, a fan, a light) send their commands through it, as JSON on the command
/// topic (default `<base>/<object_id>/set`).
#[derive(Debug, Clone)]
pub struct InfraredEmitterBuilder {
    entities: Entities,
    common: Common,
}

impl InfraredEmitterBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
        }
    }

    common_settings!();

    /// The topic Home Assistant sends the commands to. Default: `<base>/<object_id>/set`.
    #[must_use]
    pub fn command_topic(mut self, topic: impl Into<String>) -> Self {
        self.common.command_topic = Some(topic.into());
        self
    }

    /// Announces the emitter to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<InfraredEmitter, DeclareError> {
        let topic = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "schema", "emitter");
        insert(&mut config, "command_topic", topic.clone());
        let Declared { core, commands } = self
            .entities
            .declare_kind("infrared", self.common, config, vec![], vec![topic])
            .await?;
        let commands = Commands::new(&core, commands, |_, message| {
            let text = super::base::text(message)?;
            InfraredCommand::from_json(text)
        });
        Ok(InfraredEmitter { core, commands })
    }
}

/// An infrared emitter. From [`InfraredEmitterBuilder::declare`]. Home Assistant keeps the
/// time of the last command as its state itself.
#[derive(Debug, Clone)]
pub struct InfraredEmitter {
    core: Core,
    commands: Commands<InfraredCommand>,
}

impl InfraredEmitter {
    handle_common!();

    /// The commands to send. A payload without a list of timings is logged and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<InfraredCommand> {
        self.commands.clone()
    }
}

/// Builder of an [`InfraredReceiver`]. From [`Entities::infrared_receiver`].
///
/// The program publishes each signal it hears, once and not retained (Home Assistant ignores
/// retained signals), as JSON on the state topic (default `<base>/<object_id>/state`). Home
/// Assistant keeps the time of the last signal as its state and hands the signal to the
/// integrations that listen to the receiver.
#[derive(Debug, Clone)]
pub struct InfraredReceiverBuilder {
    entities: Entities,
    common: Common,
}

impl InfraredReceiverBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
        }
    }

    common_settings!();

    /// The topic the signals are published to. Default: `<base>/<object_id>/state`.
    #[must_use]
    pub fn state_topic(mut self, topic: impl Into<String>) -> Self {
        self.common.state_topic = Some(topic.into());
        self
    }

    /// Announces the receiver to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<InfraredReceiver, DeclareError> {
        let topic = state_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "schema", "receiver");
        insert(&mut config, "state_topic", topic.clone());
        let declared = self
            .entities
            .declare_kind("infrared", self.common, config, vec![], vec![])
            .await?;
        Ok(InfraredReceiver {
            core: declared.core,
            topic,
        })
    }
}

/// An infrared receiver. From [`InfraredReceiverBuilder::declare`].
#[derive(Debug, Clone)]
pub struct InfraredReceiver {
    core: Core,
    topic: String,
}

impl InfraredReceiver {
    handle_common!();

    /// Publishes a signal that was heard. Every call is sent.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a signal without timings (Home Assistant refuses it);
    /// otherwise see [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The message is handed to the connection when the future first runs, so dropping
    /// it while it waits for the broker loses only the result: the message is still sent. It is not
    /// retained and not repeated after a reconnect.
    pub async fn received(&self, signal: &InfraredSignal) -> Result<(), PublishError> {
        if signal.timings.is_empty() {
            return Err(PublishError::Invalid("a signal needs timings"));
        }
        let mut payload = json!({ "timings": signal.timings });
        if let Some(hertz) = signal.modulation {
            payload["modulation"] = json!(hertz);
        }
        let bytes = serde_json::to_vec(&payload)
            .map_err(|_| PublishError::Invalid("the signal is not JSON"))?;
        self.core.fire(&self.topic, bytes).await
    }

    /// The topic of the signals.
    #[must_use]
    pub fn topic(&self) -> &str {
        &self.topic
    }
}
