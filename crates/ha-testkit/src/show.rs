//! How a test says what an entity shows: `on()`, `off()`, `unavailable()`, `21.5`, `raw_state("heat")`.
//!
//! The words are typed by entity: `on()` is accepted by lights, switches, binary sensors and
//! the other things that are on or off, and not by a number sensor; a number is accepted by
//! a `Sensor<f64>` and by nothing else. A word that every entity can show (`unavailable()`,
//! `unknown()`) and `raw_state`, the way out for anything else, are accepted everywhere.

use ha_runtime::entity::{Climate, Entity, Sensor, Toggles};
use serde_json::{Map, Value, json};

/// What a test can make an entity of type `E` show.
///
/// `on()` and `off()` fit only the on/off handles ([`Toggles`](ha_runtime::entity::Toggles)): a
/// light, a switch, a binary sensor, and any generated handle of an on/off domain. A number
/// sensor refuses them at compile time:
///
/// ```compile_fail
/// use ha_runtime::entity::Sensor;
/// use ha_testkit::{Scenario, on};
///
/// let _ = Scenario::new().state(Sensor::<f64>::new("sensor.attic_temperature"), on());
/// ```
///
/// and takes a number instead:
///
/// ```
/// use ha_runtime::entity::Sensor;
/// use ha_testkit::{Scenario, reading};
///
/// let _ = Scenario::new().state(Sensor::<f64>::new("sensor.attic_temperature"), reading(21.5).unit("°C"));
/// ```
pub trait Show<E: Entity> {
    /// The state text and the attributes, as Home Assistant has them.
    fn into_state(self) -> (String, Map<String, Value>);
}

/// `on` or `off`, with attributes if wanted. See [`on`] and [`off`].
#[derive(Debug, Clone, PartialEq)]
pub struct Power {
    on: bool,
    attributes: Map<String, Value>,
}

/// An entity that is on.
#[must_use]
pub fn on() -> Power {
    Power {
        on: true,
        attributes: Map::new(),
    }
}

/// An entity that is off.
#[must_use]
pub fn off() -> Power {
    Power {
        on: false,
        attributes: Map::new(),
    }
}

impl Power {
    /// Sets an attribute, such as `.attr("manual_control", json!([]))`.
    #[must_use]
    pub fn attr(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.attributes.insert(key.to_owned(), value.into());
        self
    }

    /// A light's brightness in percent: the attribute `brightness` (0 to 255), rounded as
    /// Home Assistant does.
    #[must_use]
    pub fn brightness_pct(self, percent: u32) -> Self {
        let brightness = (f64::from(percent) * 2.55).round();
        self.attr("brightness", brightness)
    }
}

impl<E: Toggles> Show<E> for Power {
    fn into_state(self) -> (String, Map<String, Value>) {
        let state = if self.on { "on" } else { "off" };
        (state.to_owned(), self.attributes)
    }
}

/// What nothing is when it cannot be reached.
#[derive(Debug, Clone, Copy)]
pub struct Unavailable;

/// An entity that Home Assistant cannot reach.
#[must_use]
pub fn unavailable() -> Unavailable {
    Unavailable
}

impl<E: Entity> Show<E> for Unavailable {
    fn into_state(self) -> (String, Map<String, Value>) {
        ("unavailable".to_owned(), Map::new())
    }
}

/// What an entity is before it has reported.
#[derive(Debug, Clone, Copy)]
pub struct Unknown;

/// An entity that has no value yet.
#[must_use]
pub fn unknown() -> Unknown {
    Unknown
}

impl<E: Entity> Show<E> for Unknown {
    fn into_state(self) -> (String, Map<String, Value>) {
        ("unknown".to_owned(), Map::new())
    }
}

/// A measurement with a unit, for a `Sensor<f64>`: `reading(21.5).unit("°C")`. A bare `f64`
/// does too, without a unit.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    value: f64,
    attributes: Map<String, Value>,
}

/// A number for a `Sensor<f64>`.
#[must_use]
pub fn reading(value: f64) -> Reading {
    Reading {
        value,
        attributes: Map::new(),
    }
}

impl Reading {
    /// The unit of measurement.
    #[must_use]
    pub fn unit(mut self, unit: &str) -> Self {
        self.attributes
            .insert("unit_of_measurement".to_owned(), json!(unit));
        self
    }
}

impl Show<Sensor<f64>> for Reading {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.value.to_string(), self.attributes)
    }
}

impl Show<Sensor<f64>> for f64 {
    fn into_state(self) -> (String, Map<String, Value>) {
        reading(self).into_state()
    }
}

impl Show<Sensor<String>> for &str {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.to_owned(), Map::new())
    }
}

/// A thermostat: `thermostat("heat").current(20.6).target(21.0)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Thermostat {
    mode: String,
    attributes: Map<String, Value>,
}

/// A thermostat in this mode (`heat`, `off`, `auto`, ...).
#[must_use]
pub fn thermostat(mode: &str) -> Thermostat {
    Thermostat {
        mode: mode.to_owned(),
        attributes: Map::new(),
    }
}

impl Thermostat {
    /// The temperature it measures.
    #[must_use]
    pub fn current(mut self, celsius: f64) -> Self {
        self.attributes
            .insert("current_temperature".to_owned(), json!(celsius));
        self
    }

    /// The temperature it is set to.
    #[must_use]
    pub fn target(mut self, celsius: f64) -> Self {
        self.attributes
            .insert("temperature".to_owned(), json!(celsius));
        self
    }
}

impl Show<Climate> for Thermostat {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.mode, self.attributes)
    }
}

/// The way out: any state text and attributes, for any entity. Nothing is checked. See
/// [`raw_state`].
#[derive(Debug, Clone, PartialEq)]
pub struct Raw {
    state: String,
    attributes: Map<String, Value>,
}

/// Any state text, for any entity: `raw_state("heat").attr("preset", "eco")`.
#[must_use]
pub fn raw_state(state: &str) -> Raw {
    Raw {
        state: state.to_owned(),
        attributes: Map::new(),
    }
}

impl Raw {
    /// Sets an attribute.
    #[must_use]
    pub fn attr(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.attributes.insert(key.to_owned(), value.into());
        self
    }
}

impl<E: Entity> Show<E> for Raw {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.state, self.attributes)
    }
}
