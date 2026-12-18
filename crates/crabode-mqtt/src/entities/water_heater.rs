//! A water heater.

use serde_json::{Map, json};

use super::base::{
    Commands, Common, Core, Declared, accept, common_settings, number, number_payload, text,
};
use super::kinds::{handle_common, insert, lossy, text_enum};
use super::{DeclareError, Entities};
use crate::PublishError;

text_enum! {
    /// The mode of a water heater (Home Assistant's operation modes).
    WaterHeaterMode {
        /// Eco.
        Eco = "eco",
        /// Electric.
        Electric = "electric",
        /// Gas.
        Gas = "gas",
        /// Heat pump.
        HeatPump = "heat_pump",
        /// High demand.
        HighDemand = "high_demand",
        /// Performance.
        Performance = "performance",
        /// Off.
        Off = "off",
    }
}

const ALL_MODES: [WaterHeaterMode; 7] = [
    WaterHeaterMode::Eco,
    WaterHeaterMode::Electric,
    WaterHeaterMode::Gas,
    WaterHeaterMode::HeatPump,
    WaterHeaterMode::HighDemand,
    WaterHeaterMode::Performance,
    WaterHeaterMode::Off,
];

/// What Home Assistant asked a water heater to do. From [`WaterHeater::commands`].
///
/// `set_temperature` with an operation mode arrives as [`SetMode`](Self::SetMode) followed by
/// [`SetTemperature`](Self::SetTemperature).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum WaterHeaterCommand {
    /// Set the target temperature.
    SetTemperature(f64),
    /// Set the mode (one of the modes of the water heater).
    SetMode(WaterHeaterMode),
    /// Turn on (only with [`power`](WaterHeaterBuilder::power)).
    TurnOn,
    /// Turn off (only with [`power`](WaterHeaterBuilder::power)).
    TurnOff,
}

/// The state of a water heater that was retained before its declaration. See
/// [`WaterHeater::restored`].
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct WaterHeaterRestored {
    /// The measured temperature.
    pub current_temperature: Option<f64>,
    /// The target temperature.
    pub target_temperature: Option<f64>,
    /// The mode.
    pub mode: Option<WaterHeaterMode>,
}

const CURRENT: usize = 0;
const TARGET: usize = 1;
const TARGET_SET: usize = 2;
const MODE: usize = 3;
const MODE_SET: usize = 4;
const POWER_SET: usize = 5;

const SUFFIXES: [&str; 6] = [
    "current_temperature",
    "target_temperature",
    "target_temperature/set",
    "mode",
    "mode/set",
    "power/set",
];

const KEYS: [&str; 6] = [
    "current_temperature_topic",
    "temperature_state_topic",
    "temperature_command_topic",
    "mode_state_topic",
    "mode_command_topic",
    "power_command_topic",
];

/// Builder of a [`WaterHeater`]. From [`Entities::water_heater`].
///
/// A water heater has `<base>/<object_id>/current_temperature`, `target_temperature` and
/// `target_temperature/set`, `mode` and `mode/set`; [`power`](Self::power) adds `power/set`
/// for `ON` and `OFF`. Its state in Home Assistant is its mode.
#[derive(Debug, Clone)]
pub struct WaterHeaterBuilder {
    entities: Entities,
    common: Common,
    modes: Vec<WaterHeaterMode>,
    power: bool,
    min_temp: Option<f64>,
    max_temp: Option<f64>,
    precision: Option<f64>,
    unit: Option<&'static str>,
    topics: [Option<String>; 6],
}

impl WaterHeaterBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            modes: ALL_MODES.to_vec(),
            power: false,
            min_temp: None,
            max_temp: None,
            precision: None,
            unit: None,
            topics: Default::default(),
        }
    }

    common_settings!();

    /// The modes the water heater has. Default: all of them, like Home Assistant.
    #[must_use]
    pub fn modes(mut self, modes: impl IntoIterator<Item = WaterHeaterMode>) -> Self {
        self.modes = modes.into_iter().collect();
        self
    }

    /// Whether it can be turned on and off apart from its mode. Default: no.
    #[must_use]
    pub fn power(mut self, power: bool) -> Self {
        self.power = power;
        self
    }

    /// The lowest target temperature. Home Assistant's default is 110 °F (43.3 °C).
    #[must_use]
    pub fn min_temp(mut self, min: f64) -> Self {
        self.min_temp = Some(min);
        self
    }

    /// The highest target temperature. Home Assistant's default is 140 °F (60 °C).
    #[must_use]
    pub fn max_temp(mut self, max: f64) -> Self {
        self.max_temp = Some(max);
        self
    }

    /// The precision of the temperatures: 0.1, 0.5 or 1.
    #[must_use]
    pub fn precision(mut self, precision: f64) -> Self {
        self.precision = Some(precision);
        self
    }

    /// The unit of the temperatures: `"C"` or `"F"`. Default: Home Assistant's own.
    #[must_use]
    pub fn temperature_unit(mut self, unit: &'static str) -> Self {
        self.unit = Some(unit);
        self
    }

    /// The topic of the measured temperature.
    #[must_use]
    pub fn current_temperature_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[CURRENT] = Some(topic.into());
        self
    }

    /// The topics of the target temperature (`temperature_state_topic`,
    /// `temperature_command_topic`).
    #[must_use]
    pub fn temperature_topics(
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

    /// The topic Home Assistant sends `ON` and `OFF` to.
    #[must_use]
    pub fn power_command_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[POWER_SET] = Some(topic.into());
        self
    }

    /// Announces the water heater to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for no modes, a temperature that is not finite or a
    /// precision other than 0.1, 0.5 and 1; otherwise see [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<WaterHeater, DeclareError> {
        if self.modes.is_empty() {
            return Err(DeclareError::Invalid("a water heater needs a mode".into()));
        }
        if [self.min_temp, self.max_temp]
            .into_iter()
            .flatten()
            .any(|value| !value.is_finite())
        {
            return Err(DeclareError::Invalid(
                "temperatures must be finite numbers".into(),
            ));
        }
        if let Some(precision) = self.precision
            && ![0.1, 0.5, 1.0].contains(&precision)
        {
            return Err(DeclareError::Invalid(
                "the precision is 0.1, 0.5 or 1".into(),
            ));
        }
        let id = self.common.object_id.clone();
        let mut topics: [String; 6] = std::array::from_fn(|slot| {
            self.topics[slot]
                .clone()
                .unwrap_or_else(|| self.entities.default_topic(&id, SUFFIXES[slot]))
        });
        if !self.power {
            topics[POWER_SET].clear();
        }
        let mut config = Map::new();
        for (slot, topic) in topics.iter().enumerate() {
            if !topic.is_empty() {
                insert(&mut config, KEYS[slot], topic.clone());
            }
        }
        insert(
            &mut config,
            "modes",
            json!(
                self.modes
                    .iter()
                    .map(|mode| mode.as_str())
                    .collect::<Vec<_>>()
            ),
        );
        for (key, value) in [
            ("min_temp", self.min_temp),
            ("max_temp", self.max_temp),
            ("precision", self.precision),
        ] {
            if let Some(value) = value {
                insert(&mut config, key, value);
            }
        }
        if let Some(unit) = self.unit {
            insert(&mut config, "temperature_unit", unit);
        }
        let state_topics = vec![
            topics[CURRENT].clone(),
            topics[TARGET].clone(),
            topics[MODE].clone(),
        ];
        let mut commands = vec![topics[TARGET_SET].clone(), topics[MODE_SET].clone()];
        if self.power {
            commands.push(topics[POWER_SET].clone());
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind("water_heater", self.common, config, state_topics, commands)
            .await?;
        let modes = self.modes.clone();
        let commands = Commands::new(&core, commands, move |slot, message| {
            let text = text(message)?;
            match slot {
                0 => number(text).map(WaterHeaterCommand::SetTemperature),
                1 => WaterHeaterMode::parse(text)
                    .filter(|mode| modes.contains(mode))
                    .map(WaterHeaterCommand::SetMode)
                    .ok_or_else(|| format!("{text:?} is not one of the modes")),
                _ => match text {
                    "ON" => Ok(WaterHeaterCommand::TurnOn),
                    "OFF" => Ok(WaterHeaterCommand::TurnOff),
                    _ => Err(format!("{text:?} is neither ON nor OFF")),
                },
            }
        });
        Ok(WaterHeater {
            core,
            topics,
            modes: self.modes,
            commands,
        })
    }
}

/// A water heater. From [`WaterHeaterBuilder::declare`].
#[derive(Debug, Clone)]
pub struct WaterHeater {
    core: Core,
    topics: [String; 6],
    modes: Vec<WaterHeaterMode>,
    commands: Commands<WaterHeaterCommand>,
}

impl WaterHeater {
    handle_common!();

    /// What Home Assistant asks for. A temperature that is not a number and a mode that the
    /// water heater does not have are logged and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<WaterHeaterCommand> {
        self.commands.clone()
    }

    /// Takes every target temperature and mode as the new state, until the client is closed.
    /// [`TurnOn`](WaterHeaterCommand::TurnOn) and [`TurnOff`](WaterHeaterCommand::TurnOff)
    /// have no state in Home Assistant and are left alone.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |command| async move {
            match command {
                WaterHeaterCommand::SetTemperature(value) => {
                    self.set_target_temperature(value).await
                }
                WaterHeaterCommand::SetMode(mode) => self.set_mode(mode).await,
                WaterHeaterCommand::TurnOn | WaterHeaterCommand::TurnOff => Ok(()),
            }
        })
        .await;
    }

    /// Publishes the measured temperature, unless it is the one published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for NaN or an infinity; otherwise see [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_current_temperature(&self, value: f64) -> Result<(), PublishError> {
        self.core
            .set(&self.topics[CURRENT], number_payload(value)?, false)
            .await
    }

    /// Publishes the target temperature, unless it is the one published last.
    ///
    /// # Errors
    ///
    /// See [`set_current_temperature`](Self::set_current_temperature).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_target_temperature(&self, value: f64) -> Result<(), PublishError> {
        self.core
            .set(&self.topics[TARGET], number_payload(value)?, false)
            .await
    }

    /// Publishes the mode, unless it is the one published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a mode the water heater was not declared with.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_mode(&self, mode: WaterHeaterMode) -> Result<(), PublishError> {
        if !self.modes.contains(&mode) {
            return Err(PublishError::Invalid(
                "not one of the modes of the water heater",
            ));
        }
        self.core
            .set(&self.topics[MODE], mode.as_str().as_bytes().to_vec(), false)
            .await
    }

    /// What was retained before this declaration. Each part that the broker had nothing for
    /// (or that is no longer valid) is `None`.
    #[must_use]
    pub fn restored(&self) -> WaterHeaterRestored {
        let text = |slot: usize| self.core.restored(&self.topics[slot]).map(lossy);
        WaterHeaterRestored {
            current_temperature: text(CURRENT).and_then(|value| number(value.trim()).ok()),
            target_temperature: text(TARGET).and_then(|value| number(value.trim()).ok()),
            mode: text(MODE)
                .and_then(|value| WaterHeaterMode::parse(value.trim()))
                .filter(|mode| self.modes.contains(mode)),
        }
    }
}
