//! The kinds of entity: a builder and a handle for each.

use std::fmt::{self, Display};

use serde_json::{Map, Value, json};

use super::base::{
    Commands, Common, Core, Declared, Spec, accept, command_topic_setting, common_settings, number,
    number_payload, state_topic_setting, text,
};
use super::{DeclareError, Entities};
use crate::PublishError;

/// The topics a builder resolved: the state topic and the attributes topic.
pub(crate) fn state_topic(entities: &Entities, common: &Common) -> String {
    common
        .state_topic
        .clone()
        .unwrap_or_else(|| entities.default_topic(&common.object_id, "state"))
}

pub(crate) fn command_topic(entities: &Entities, common: &Common) -> String {
    common
        .command_topic
        .clone()
        .unwrap_or_else(|| entities.default_topic(&common.object_id, "set"))
}

pub(crate) fn attributes_topic(entities: &Entities, common: &Common) -> Option<String> {
    match &common.attributes {
        None => None,
        Some(None) => Some(entities.default_topic(&common.object_id, "attributes")),
        Some(Some(topic)) => Some(topic.clone()),
    }
}

impl Entities {
    /// Declares an entity of the usual shape: the kind's `config` with its state and command
    /// topics, and the attributes topic that `common` asks for.
    pub(crate) async fn declare_kind(
        &self,
        component: &str,
        common: Common,
        config: Map<String, Value>,
        state_topics: Vec<String>,
        commands: Vec<String>,
    ) -> Result<Declared, DeclareError> {
        self.declare_spec(Spec {
            component: component.into(),
            attributes_topic: attributes_topic(self, &common),
            common,
            config,
            state_topics,
            commands,
        })
        .await
    }
}

/// A plain value as a payload; not a NaN or an infinity, which Home Assistant cannot read.
pub(crate) fn display_payload(value: impl Display) -> Result<Vec<u8>, PublishError> {
    let text = value.to_string();
    if matches!(text.as_str(), "NaN" | "inf" | "-inf") {
        return Err(PublishError::Invalid(
            "a number must not be NaN or infinite",
        ));
    }
    Ok(text.into_bytes())
}

pub(crate) fn lossy(payload: &[u8]) -> String {
    String::from_utf8_lossy(payload).into_owned()
}

pub(crate) fn insert(map: &mut Map<String, Value>, key: &str, value: impl Into<Value>) {
    map.insert(key.to_string(), value.into());
}

/// An enum of the texts Home Assistant uses, with `as_str`, `parse` and `Display`.
macro_rules! text_enum {
    (
        $(#[$meta:meta])*
        $name:ident { $( $(#[$vmeta:meta])* $variant:ident = $text:literal, )+ }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )+
        }

        impl $name {
            /// The text Home Assistant uses.
            #[must_use]
            pub fn as_str(self) -> &'static str {
                match self {
                    $( Self::$variant => $text, )+
                }
            }

            #[allow(dead_code)]
            pub(crate) fn parse(text: &str) -> Option<Self> {
                [$( Self::$variant, )+]
                    .into_iter()
                    .find(|value| value.as_str() == text)
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}
pub(crate) use text_enum;

/// A whole number from 0 to 100 in a payload (a position, a percentage).
pub(crate) fn percent(text: &str) -> Result<u8, String> {
    match text.trim().parse::<f64>() {
        Ok(value) if (0.0..=100.0).contains(&value) =>
        {
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Ok(value.round() as u8)
        }
        _ => Err(format!("{text:?} is not a number from 0 to 100")),
    }
}

/// A percentage as a payload; more than 100 is refused.
pub(crate) fn percent_payload(value: u8) -> Result<Vec<u8>, PublishError> {
    if value > 100 {
        return Err(PublishError::Invalid("a percentage is at most 100"));
    }
    Ok(value.to_string().into_bytes())
}

/// Methods every handle has.
macro_rules! handle_common {
    () => {
        /// The object id of the discovery topic.
        #[must_use]
        pub fn object_id(&self) -> &str {
            &self.core.object_id
        }

        /// The unique id Home Assistant knows the entity by.
        #[must_use]
        pub fn unique_id(&self) -> &str {
            &self.core.unique_id
        }

        /// The topic the discovery config is published to.
        #[must_use]
        pub fn discovery_topic(&self) -> &str {
            &self.core.key
        }

        /// Publishes the attributes (a JSON value, usually an object) to the attributes
        /// topic, retained. Unchanged attributes are not sent again.
        ///
        /// # Errors
        ///
        /// [`PublishError::Invalid`] when the entity was declared without
        /// [`attributes`](#method.attributes); otherwise as `set`.
        ///
        /// # Cancel safety
        ///
        /// Cancel safe, with one catch. The value is remembered and handed to the connection when
        /// the future first runs, so dropping it while it waits for the broker loses only the
        /// result: the message is still sent. If it then fails to go out (the client closes, say),
        /// nobody takes the value back, so the program keeps a value that the broker never got, and
        /// a later call with the same value sends nothing. The forced variant sends it anyway.
        pub async fn set_attributes(
            &self,
            attributes: &serde_json::Value,
        ) -> Result<(), PublishError> {
            self.core.set_attributes(attributes).await
        }

        /// Publishes the last state of every topic again, whatever it was. For the rare time
        /// the broker is known to have lost something.
        ///
        /// # Errors
        ///
        /// See [`PublishError`].
        ///
        /// # Cancel safety
        ///
        /// Cancel safe. The states are handed over one after the other; dropped midway, the rest
        /// are not sent: call it again.
        pub async fn resend(&self) -> Result<(), PublishError> {
            self.core.resend().await
        }

        /// Removes the entity: publishes the empty retained config, and Home Assistant
        /// deletes the entity. After that the handle cannot set a state. (The retained
        /// state topics keep their last message.) Dropping a handle does not do this.
        ///
        /// # Errors
        ///
        /// [`PublishError::Closed`] when the client is closed.
        ///
        /// # Cancel safety
        ///
        /// Not fully cancel safe. The config is cleared first and the retained states after it;
        /// dropped in between, the states stay on the broker, and calling it again does not clear
        /// them (the entity is already gone).
        pub async fn remove(&self) -> Result<(), PublishError> {
            self.core.remove().await
        }
    };
}
pub(crate) use handle_common;

// ---------------------------------------------------------------------------------------
// Sensor

/// What a sensor's value is a measurement of over time (`state_class`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum StateClass {
    /// A current value (a temperature).
    Measurement,
    /// An amount that can go up and down (a balance).
    Total,
    /// An amount that only goes up (an energy meter).
    TotalIncreasing,
}

/// Builder of a [`Sensor`]. From [`Entities::sensor`].
#[derive(Debug, Clone)]
pub struct SensorBuilder {
    entities: Entities,
    common: Common,
    device_class: Option<String>,
    unit: Option<String>,
    state_class: Option<StateClass>,
    expire_after: Option<u64>,
}

impl SensorBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            device_class: None,
            unit: None,
            state_class: None,
            expire_after: None,
        }
    }

    common_settings!();
    state_topic_setting!();

    /// The device class (`temperature`, `duration`, `timestamp`, ...).
    #[must_use]
    pub fn device_class(mut self, device_class: impl Into<String>) -> Self {
        self.device_class = Some(device_class.into());
        self
    }

    /// The unit of measurement (`°C`).
    #[must_use]
    pub fn unit_of_measurement(mut self, unit: impl Into<String>) -> Self {
        self.unit = Some(unit.into());
        self
    }

    /// The state class.
    #[must_use]
    pub fn state_class(mut self, state_class: StateClass) -> Self {
        self.state_class = Some(state_class);
        self
    }

    /// Seconds after which Home Assistant shows the sensor as unavailable if no new state
    /// arrived (`expire_after`).
    #[must_use]
    pub fn expire_after(mut self, seconds: u64) -> Self {
        self.expire_after = Some(seconds);
        self
    }

    /// Announces the sensor to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Sensor, DeclareError> {
        let state_topic = state_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state_topic.clone());
        if let Some(value) = &self.device_class {
            insert(&mut config, "device_class", value.clone());
        }
        if let Some(value) = &self.unit {
            insert(&mut config, "unit_of_measurement", value.clone());
        }
        if let Some(value) = self.state_class {
            insert(
                &mut config,
                "state_class",
                match value {
                    StateClass::Measurement => "measurement",
                    StateClass::Total => "total",
                    StateClass::TotalIncreasing => "total_increasing",
                },
            );
        }
        if let Some(value) = self.expire_after {
            insert(&mut config, "expire_after", value);
        }
        let declared = self
            .entities
            .declare_kind(
                "sensor",
                self.common,
                config,
                vec![state_topic.clone()],
                vec![],
            )
            .await?;
        Ok(Sensor {
            core: declared.core,
            state_topic,
        })
    }
}

/// A sensor that the program reports. From [`SensorBuilder::declare`]. Cloning is cheap; a
/// clone is the same entity.
#[derive(Debug, Clone)]
pub struct Sensor {
    core: Core,
    state_topic: String,
}

impl Sensor {
    handle_common!();

    /// Publishes the value (text or a number: anything that can be shown) unless it is what
    /// was published last. A NaN or an infinity is refused.
    ///
    /// Waits for the broker's acknowledgement; while there is no connection, for the
    /// connection (the newest value wins, see the crate documentation). The message is sent
    /// even if the future is dropped.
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
    pub async fn set(&self, value: impl Display) -> Result<(), PublishError> {
        self.core
            .set(&self.state_topic, display_payload(value)?, false)
            .await
    }

    /// Like [`set`](Self::set), and sends the value even if it is the one sent last.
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
    /// the same value sends nothing, unless it is forced too.
    pub async fn set_forced(&self, value: impl Display) -> Result<(), PublishError> {
        self.core
            .set(&self.state_topic, display_payload(value)?, true)
            .await
    }

    /// The state that was retained before this declaration, as text, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<String> {
        self.core.restored(&self.state_topic).map(lossy)
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}

// ---------------------------------------------------------------------------------------
// Binary sensor and switch share how they write on and off.

fn on_off(payload: &[u8], on: &str, off: &str) -> Option<bool> {
    let text = std::str::from_utf8(payload).ok()?.trim();
    if text.eq_ignore_ascii_case(on) {
        Some(true)
    } else if text.eq_ignore_ascii_case(off) {
        Some(false)
    } else {
        None
    }
}

/// Builder of a [`BinarySensor`]. From [`Entities::binary_sensor`].
#[derive(Debug, Clone)]
pub struct BinarySensorBuilder {
    entities: Entities,
    common: Common,
    device_class: Option<String>,
    payload_on: String,
    payload_off: String,
}

impl BinarySensorBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            device_class: None,
            payload_on: "ON".into(),
            payload_off: "OFF".into(),
        }
    }

    common_settings!();
    state_topic_setting!();

    /// The device class (`motion`, `door`, ...).
    #[must_use]
    pub fn device_class(mut self, device_class: impl Into<String>) -> Self {
        self.device_class = Some(device_class.into());
        self
    }

    /// The payloads for on and off. Default: `ON` and `OFF`.
    #[must_use]
    pub fn payloads(mut self, on: impl Into<String>, off: impl Into<String>) -> Self {
        self.payload_on = on.into();
        self.payload_off = off.into();
        self
    }

    /// Announces the binary sensor to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<BinarySensor, DeclareError> {
        let state_topic = state_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state_topic.clone());
        if let Some(value) = &self.device_class {
            insert(&mut config, "device_class", value.clone());
        }
        if self.payload_on != "ON" {
            insert(&mut config, "payload_on", self.payload_on.clone());
        }
        if self.payload_off != "OFF" {
            insert(&mut config, "payload_off", self.payload_off.clone());
        }
        let declared = self
            .entities
            .declare_kind(
                "binary_sensor",
                self.common,
                config,
                vec![state_topic.clone()],
                vec![],
            )
            .await?;
        Ok(BinarySensor {
            core: declared.core,
            state_topic,
            payload_on: self.payload_on,
            payload_off: self.payload_off,
        })
    }
}

/// A binary sensor that the program reports. From [`BinarySensorBuilder::declare`].
#[derive(Debug, Clone)]
pub struct BinarySensor {
    core: Core,
    state_topic: String,
    payload_on: String,
    payload_off: String,
}

impl BinarySensor {
    handle_common!();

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
    pub async fn set(&self, on: bool) -> Result<(), PublishError> {
        self.send(on, false).await
    }

    /// Like [`set`](Self::set), and sends it even if it is the state sent last.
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
    /// the same value sends nothing, unless it is forced too.
    pub async fn set_forced(&self, on: bool) -> Result<(), PublishError> {
        self.send(on, true).await
    }

    async fn send(&self, on: bool, force: bool) -> Result<(), PublishError> {
        let payload = if on {
            &self.payload_on
        } else {
            &self.payload_off
        };
        self.core
            .set(&self.state_topic, payload.clone().into_bytes(), force)
            .await
    }

    /// The state that was retained before this declaration, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<bool> {
        on_off(
            self.core.restored(&self.state_topic)?,
            &self.payload_on,
            &self.payload_off,
        )
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}

// ---------------------------------------------------------------------------------------
// Switch

/// Builder of a [`Switch`]. From [`Entities::switch`].
#[derive(Debug, Clone)]
pub struct SwitchBuilder {
    entities: Entities,
    common: Common,
    device_class: Option<String>,
    payload_on: String,
    payload_off: String,
}

impl SwitchBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            device_class: None,
            payload_on: "ON".into(),
            payload_off: "OFF".into(),
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// The device class (`switch` or `outlet`).
    #[must_use]
    pub fn device_class(mut self, device_class: impl Into<String>) -> Self {
        self.device_class = Some(device_class.into());
        self
    }

    /// The payloads for on and off, in commands and in the state. Default: `ON` and `OFF`.
    #[must_use]
    pub fn payloads(mut self, on: impl Into<String>, off: impl Into<String>) -> Self {
        self.payload_on = on.into();
        self.payload_off = off.into();
        self
    }

    /// Announces the switch to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Switch, DeclareError> {
        let state_topic = state_topic(&self.entities, &self.common);
        let command_topic = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state_topic.clone());
        insert(&mut config, "command_topic", command_topic.clone());
        if let Some(value) = &self.device_class {
            insert(&mut config, "device_class", value.clone());
        }
        if self.payload_on != "ON" {
            insert(&mut config, "payload_on", self.payload_on.clone());
        }
        if self.payload_off != "OFF" {
            insert(&mut config, "payload_off", self.payload_off.clone());
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind(
                "switch",
                self.common,
                config,
                vec![state_topic.clone()],
                vec![command_topic],
            )
            .await?;
        let (on, off) = (self.payload_on.clone(), self.payload_off.clone());
        let commands = Commands::new(&core, commands, move |_, message| {
            let text = text(message)?;
            on_off(text.as_bytes(), &on, &off)
                .ok_or_else(|| format!("{text:?} is neither {on:?} nor {off:?}"))
        });
        Ok(Switch {
            core,
            state_topic,
            payload_on: self.payload_on,
            payload_off: self.payload_off,
            commands,
        })
    }
}

/// A switch that Home Assistant can turn on and off. From [`SwitchBuilder::declare`].
///
/// Commands are `bool`: `true` for on.
///
/// The state is a `bool` too, so a text is a compile error:
///
/// ```compile_fail
/// # use crabode_mqtt::entities::Switch;
/// async fn turn_on(switch: &Switch) {
///     switch.set("ON").await.ok();
/// }
/// ```
///
/// ```
/// # use crabode_mqtt::entities::Switch;
/// async fn turn_on(switch: &Switch) {
///     switch.set(true).await.ok();
/// }
/// ```
#[derive(Debug, Clone)]
pub struct Switch {
    core: Core,
    state_topic: String,
    payload_on: String,
    payload_off: String,
    commands: Commands<bool>,
}

impl Switch {
    handle_common!();

    /// The commands from Home Assistant: `true` for on, `false` for off. A payload that is
    /// neither is logged and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<bool> {
        self.commands.clone()
    }

    /// Takes every command as the new state, until the client is closed: the one-line
    /// "do what Home Assistant says" for a switch that has no other meaning.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |on| self.set(on)).await;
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
    pub async fn set(&self, on: bool) -> Result<(), PublishError> {
        self.send(on, false).await
    }

    /// Like [`set`](Self::set), and sends it even if it is the state sent last.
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
    /// the same value sends nothing, unless it is forced too.
    pub async fn set_forced(&self, on: bool) -> Result<(), PublishError> {
        self.send(on, true).await
    }

    async fn send(&self, on: bool, force: bool) -> Result<(), PublishError> {
        let payload = if on {
            &self.payload_on
        } else {
            &self.payload_off
        };
        self.core
            .set(&self.state_topic, payload.clone().into_bytes(), force)
            .await
    }

    /// The state that was retained before this declaration, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<bool> {
        on_off(
            self.core.restored(&self.state_topic)?,
            &self.payload_on,
            &self.payload_off,
        )
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}

// ---------------------------------------------------------------------------------------
// Select

/// Builder of a [`Select`]. From [`Entities::select`].
#[derive(Debug, Clone)]
pub struct SelectBuilder {
    entities: Entities,
    common: Common,
    options: Vec<String>,
}

impl SelectBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String, options: Vec<String>) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            options,
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// Announces the select to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for a list of options that is empty; otherwise see
    /// [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Select, DeclareError> {
        if self.options.is_empty() {
            return Err(DeclareError::Invalid(
                "a select needs at least one option".into(),
            ));
        }
        let state_topic = state_topic(&self.entities, &self.common);
        let command_topic = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state_topic.clone());
        insert(&mut config, "command_topic", command_topic.clone());
        insert(&mut config, "options", json!(self.options));
        let Declared { core, commands } = self
            .entities
            .declare_kind(
                "select",
                self.common,
                config,
                vec![state_topic.clone()],
                vec![command_topic],
            )
            .await?;
        let options = self.options.clone();
        let commands = Commands::new(&core, commands, move |_, message| {
            let text = text(message)?;
            if options.iter().any(|option| option == text) {
                Ok(text.to_string())
            } else {
                Err(format!("{text:?} is not one of the options"))
            }
        });
        Ok(Select {
            core,
            state_topic,
            options: self.options,
            commands,
        })
    }
}

/// A select that Home Assistant can set. From [`SelectBuilder::declare`].
///
/// Commands are the chosen option, as text; an option that is not in the list is logged
/// and skipped.
#[derive(Debug, Clone)]
pub struct Select {
    core: Core,
    state_topic: String,
    options: Vec<String>,
    commands: Commands<String>,
}

impl Select {
    handle_common!();

    /// The commands from Home Assistant: the chosen option.
    #[must_use]
    pub fn commands(&self) -> Commands<String> {
        self.commands.clone()
    }

    /// Takes every command as the new state, until the client is closed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(
            &self.commands,
            |option| async move { self.set(&option).await },
        )
        .await;
    }

    /// Publishes the option, unless it is what was published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for text that is not one of the options; otherwise see
    /// [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set(&self, option: &str) -> Result<(), PublishError> {
        self.send(option, false).await
    }

    /// Like [`set`](Self::set), and sends it even if it is the state sent last.
    ///
    /// # Errors
    ///
    /// See [`set`](Self::set).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing, unless it is forced too.
    pub async fn set_forced(&self, option: &str) -> Result<(), PublishError> {
        self.send(option, true).await
    }

    async fn send(&self, option: &str, force: bool) -> Result<(), PublishError> {
        if !self.options.iter().any(|known| known == option) {
            return Err(PublishError::Invalid(
                "not one of the options of the select",
            ));
        }
        self.core
            .set(&self.state_topic, option.as_bytes().to_vec(), force)
            .await
    }

    /// The option that was retained before this declaration, if the broker had one and it
    /// is still one of the options.
    #[must_use]
    pub fn restored(&self) -> Option<String> {
        let option = lossy(self.core.restored(&self.state_topic)?);
        self.options.contains(&option).then_some(option)
    }

    /// The options.
    #[must_use]
    pub fn options(&self) -> &[String] {
        &self.options
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}

// ---------------------------------------------------------------------------------------
// Number

/// How Home Assistant shows a [`Number`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberMode {
    /// Home Assistant chooses.
    Auto,
    /// A box to type in.
    Box,
    /// A slider.
    Slider,
}

/// Builder of a [`Number`]. From [`Entities::number`].
#[derive(Debug, Clone)]
pub struct NumberBuilder {
    entities: Entities,
    common: Common,
    min: Option<f64>,
    max: Option<f64>,
    step: Option<f64>,
    unit: Option<String>,
    mode: Option<NumberMode>,
    device_class: Option<String>,
}

impl NumberBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            min: None,
            max: None,
            step: None,
            unit: None,
            mode: None,
            device_class: None,
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// The smallest value. Home Assistant's default is 1.
    #[must_use]
    pub fn min(mut self, min: f64) -> Self {
        self.min = Some(min);
        self
    }

    /// The largest value. Home Assistant's default is 100.
    #[must_use]
    pub fn max(mut self, max: f64) -> Self {
        self.max = Some(max);
        self
    }

    /// The step (at least 0.001). Home Assistant's default is 1.
    #[must_use]
    pub fn step(mut self, step: f64) -> Self {
        self.step = Some(step);
        self
    }

    /// The unit of measurement.
    #[must_use]
    pub fn unit_of_measurement(mut self, unit: impl Into<String>) -> Self {
        self.unit = Some(unit.into());
        self
    }

    /// How the number is shown.
    #[must_use]
    pub fn mode(mut self, mode: NumberMode) -> Self {
        self.mode = Some(mode);
        self
    }

    /// The device class.
    #[must_use]
    pub fn device_class(mut self, device_class: impl Into<String>) -> Self {
        self.device_class = Some(device_class.into());
        self
    }

    /// Announces the number to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for a minimum above the maximum, or a value that is not
    /// finite; otherwise see [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Number, DeclareError> {
        for value in [self.min, self.max, self.step].into_iter().flatten() {
            if !value.is_finite() {
                return Err(DeclareError::Invalid(
                    "min, max and step must be finite numbers".into(),
                ));
            }
        }
        if let (Some(min), Some(max)) = (self.min, self.max)
            && min > max
        {
            return Err(DeclareError::Invalid("min is above max".into()));
        }
        let state_topic = state_topic(&self.entities, &self.common);
        let command_topic = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state_topic.clone());
        insert(&mut config, "command_topic", command_topic.clone());
        if let Some(value) = self.min {
            insert(&mut config, "min", value);
        }
        if let Some(value) = self.max {
            insert(&mut config, "max", value);
        }
        if let Some(value) = self.step {
            insert(&mut config, "step", value);
        }
        if let Some(value) = &self.unit {
            insert(&mut config, "unit_of_measurement", value.clone());
        }
        if let Some(value) = self.mode {
            insert(
                &mut config,
                "mode",
                match value {
                    NumberMode::Auto => "auto",
                    NumberMode::Box => "box",
                    NumberMode::Slider => "slider",
                },
            );
        }
        if let Some(value) = &self.device_class {
            insert(&mut config, "device_class", value.clone());
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind(
                "number",
                self.common,
                config,
                vec![state_topic.clone()],
                vec![command_topic],
            )
            .await?;
        let commands = Commands::new(&core, commands, |_, message| number(text(message)?));
        Ok(Number {
            core,
            state_topic,
            commands,
        })
    }
}

/// A number that Home Assistant can set. From [`NumberBuilder::declare`].
///
/// Commands are an `f64`; any finite number is passed on. (Home Assistant itself refuses a
/// value outside `min` and `max` in the service call, so the program normally never hears
/// one; checked against 2026.12. A program that publishes to the command topic by hand can
/// send anything, and the program decides what that means.)
#[derive(Debug, Clone)]
pub struct Number {
    core: Core,
    state_topic: String,
    commands: Commands<f64>,
}

impl Number {
    handle_common!();

    /// The commands from Home Assistant.
    #[must_use]
    pub fn commands(&self) -> Commands<f64> {
        self.commands.clone()
    }

    /// Takes every command as the new state, until the client is closed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |value| self.set(value)).await;
    }

    /// Publishes the value, unless it is what was published last.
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
    pub async fn set(&self, value: f64) -> Result<(), PublishError> {
        self.core
            .set(&self.state_topic, number_payload(value)?, false)
            .await
    }

    /// Like [`set`](Self::set), and sends it even if it is the state sent last.
    ///
    /// # Errors
    ///
    /// See [`set`](Self::set).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing, unless it is forced too.
    pub async fn set_forced(&self, value: f64) -> Result<(), PublishError> {
        self.core
            .set(&self.state_topic, number_payload(value)?, true)
            .await
    }

    /// The value that was retained before this declaration, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<f64> {
        number(lossy(self.core.restored(&self.state_topic)?).trim()).ok()
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}

// ---------------------------------------------------------------------------------------
// Button

/// Builder of a [`Button`]. From [`Entities::button`].
#[derive(Debug, Clone)]
pub struct ButtonBuilder {
    entities: Entities,
    common: Common,
    device_class: Option<String>,
}

impl ButtonBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            device_class: None,
        }
    }

    common_settings!();

    /// The topic Home Assistant sends the press to. Default: `<base>/<object_id>/press`.
    #[must_use]
    pub fn command_topic(mut self, topic: impl Into<String>) -> Self {
        self.common.command_topic = Some(topic.into());
        self
    }

    /// The device class (`restart`, `update`, `identify`).
    #[must_use]
    pub fn device_class(mut self, device_class: impl Into<String>) -> Self {
        self.device_class = Some(device_class.into());
        self
    }

    /// Announces the button to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Button, DeclareError> {
        let command_topic = self
            .common
            .command_topic
            .clone()
            .unwrap_or_else(|| self.entities.default_topic(&self.common.object_id, "press"));
        let mut config = Map::new();
        insert(&mut config, "command_topic", command_topic.clone());
        if let Some(value) = &self.device_class {
            insert(&mut config, "device_class", value.clone());
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind("button", self.common, config, vec![], vec![command_topic])
            .await?;
        let commands = Commands::new(&core, commands, |_, message| {
            let text = text(message)?;
            if text == "PRESS" {
                Ok(())
            } else {
                Err(format!("{text:?} is not PRESS"))
            }
        });
        Ok(Button { core, commands })
    }
}

/// A button that Home Assistant can press. From [`ButtonBuilder::declare`]. A button has no
/// state; each press is one `()` on [`commands`](Self::commands).
#[derive(Debug, Clone)]
pub struct Button {
    core: Core,
    commands: Commands<()>,
}

impl Button {
    handle_common!();

    /// The presses.
    #[must_use]
    pub fn commands(&self) -> Commands<()> {
        self.commands.clone()
    }
}

// ---------------------------------------------------------------------------------------
// Text

/// How Home Assistant shows a [`Text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextMode {
    /// Plain text.
    Text,
    /// Hidden, as a password.
    Password,
}

/// Builder of a [`Text`]. From [`Entities::text`].
#[derive(Debug, Clone)]
pub struct TextBuilder {
    entities: Entities,
    common: Common,
    min: Option<u32>,
    max: Option<u32>,
    mode: Option<TextMode>,
    pattern: Option<String>,
}

impl TextBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            min: None,
            max: None,
            mode: None,
            pattern: None,
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// The shortest text. Home Assistant's default is 0.
    #[must_use]
    pub fn min(mut self, min: u32) -> Self {
        self.min = Some(min);
        self
    }

    /// The longest text (at most 255). Home Assistant's default is 255.
    #[must_use]
    pub fn max(mut self, max: u32) -> Self {
        self.max = Some(max);
        self
    }

    /// How the text is shown.
    #[must_use]
    pub fn mode(mut self, mode: TextMode) -> Self {
        self.mode = Some(mode);
        self
    }

    /// A regular expression the text must match.
    #[must_use]
    pub fn pattern(mut self, pattern: impl Into<String>) -> Self {
        self.pattern = Some(pattern.into());
        self
    }

    /// Announces the text to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Text, DeclareError> {
        let state_topic = state_topic(&self.entities, &self.common);
        let command_topic = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state_topic.clone());
        insert(&mut config, "command_topic", command_topic.clone());
        if let Some(value) = self.min {
            insert(&mut config, "min", value);
        }
        if let Some(value) = self.max {
            insert(&mut config, "max", value);
        }
        if let Some(value) = self.mode {
            insert(
                &mut config,
                "mode",
                match value {
                    TextMode::Text => "text",
                    TextMode::Password => "password",
                },
            );
        }
        if let Some(value) = &self.pattern {
            insert(&mut config, "pattern", value.clone());
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind(
                "text",
                self.common,
                config,
                vec![state_topic.clone()],
                vec![command_topic],
            )
            .await?;
        // The text is taken as it is, not trimmed.
        let commands = Commands::new(&core, commands, |_, message| {
            message
                .payload_str()
                .map(str::to_string)
                .ok_or_else(|| "the payload is not text".to_string())
        });
        Ok(Text {
            core,
            state_topic,
            commands,
        })
    }
}

/// A text that Home Assistant can set. From [`TextBuilder::declare`]. Commands are the text.
#[derive(Debug, Clone)]
pub struct Text {
    core: Core,
    state_topic: String,
    commands: Commands<String>,
}

impl Text {
    handle_common!();

    /// The commands from Home Assistant.
    #[must_use]
    pub fn commands(&self) -> Commands<String> {
        self.commands.clone()
    }

    /// Takes every command as the new state, until the client is closed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(
            &self.commands,
            |value| async move { self.set(&value).await },
        )
        .await;
    }

    /// Publishes the text, unless it is what was published last.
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
    pub async fn set(&self, value: &str) -> Result<(), PublishError> {
        self.core
            .set(&self.state_topic, value.as_bytes().to_vec(), false)
            .await
    }

    /// Like [`set`](Self::set), and sends it even if it is the state sent last.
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
    /// the same value sends nothing, unless it is forced too.
    pub async fn set_forced(&self, value: &str) -> Result<(), PublishError> {
        self.core
            .set(&self.state_topic, value.as_bytes().to_vec(), true)
            .await
    }

    /// The text that was retained before this declaration, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<String> {
        self.core.restored(&self.state_topic).map(lossy)
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}

// ---------------------------------------------------------------------------------------
// Climate

/// A mode of a thermostat (`hvac_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HvacMode {
    /// Off.
    Off,
    /// Chooses between heating and cooling by itself.
    Auto,
    /// Heating.
    Heat,
    /// Cooling.
    Cool,
    /// Heating or cooling to keep a range.
    HeatCool,
    /// Drying.
    Dry,
    /// Only the fan.
    FanOnly,
}

impl HvacMode {
    /// The text Home Assistant uses (`heat`, `fan_only`, ...).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Auto => "auto",
            Self::Heat => "heat",
            Self::Cool => "cool",
            Self::HeatCool => "heat_cool",
            Self::Dry => "dry",
            Self::FanOnly => "fan_only",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Self::Off,
            Self::Auto,
            Self::Heat,
            Self::Cool,
            Self::HeatCool,
            Self::Dry,
            Self::FanOnly,
        ]
        .into_iter()
        .find(|mode| mode.as_str() == text)
    }
}

impl Display for HvacMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a thermostat is doing now (`hvac_action`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HvacAction {
    /// Off.
    Off,
    /// Heating.
    Heating,
    /// Cooling.
    Cooling,
    /// Drying.
    Drying,
    /// On, but not heating or cooling at the moment.
    Idle,
    /// Running the fan.
    Fan,
    /// Getting ready to heat.
    Preheating,
    /// Defrosting.
    Defrosting,
}

impl HvacAction {
    /// The text Home Assistant uses (`heating`, `idle`, ...).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Heating => "heating",
            Self::Cooling => "cooling",
            Self::Drying => "drying",
            Self::Idle => "idle",
            Self::Fan => "fan",
            Self::Preheating => "preheating",
            Self::Defrosting => "defrosting",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Self::Off,
            Self::Heating,
            Self::Cooling,
            Self::Drying,
            Self::Idle,
            Self::Fan,
            Self::Preheating,
            Self::Defrosting,
        ]
        .into_iter()
        .find(|action| action.as_str() == text)
    }
}

impl Display for HvacAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What Home Assistant asked a thermostat to do. From [`Climate::commands`].
///
/// The enum may grow, so a `match` outside this crate needs a catch-all arm:
///
/// ```compile_fail
/// # use crabode_mqtt::entities::ClimateCommand;
/// fn describe(command: ClimateCommand) -> &'static str {
///     match command {
///         ClimateCommand::SetTemperature(_) => "temperature",
///         ClimateCommand::SetMode(_) => "mode",
///         ClimateCommand::SetPreset(_) => "preset",
///     }
/// }
/// ```
///
/// ```
/// # use crabode_mqtt::entities::ClimateCommand;
/// fn describe(command: ClimateCommand) -> &'static str {
///     match command {
///         ClimateCommand::SetTemperature(_) => "temperature",
///         ClimateCommand::SetMode(_) => "mode",
///         ClimateCommand::SetPreset(_) => "preset",
///         _ => "something else",
///     }
/// }
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ClimateCommand {
    /// Set the target temperature.
    SetTemperature(f64),
    /// Set the mode (one of the modes of the thermostat).
    SetMode(HvacMode),
    /// Set the preset (one of the preset modes of the thermostat).
    SetPreset(String),
}

/// The state of a thermostat that was retained before its declaration. See
/// [`Climate::restored`].
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct ClimateRestored {
    /// The temperature that was measured.
    pub current_temperature: Option<f64>,
    /// The target temperature.
    pub target_temperature: Option<f64>,
    /// The mode. `None` for a thermostat with one mode and no `mode_state_topic` of its own:
    /// nothing is published there.
    pub mode: Option<HvacMode>,
    /// What it was doing.
    pub action: Option<HvacAction>,
    /// The preset.
    pub preset: Option<String>,
}

/// Builder of a [`Climate`]. From [`Entities::climate`].
///
/// A thermostat has a topic for each part. The defaults are `<base>/<object_id>/` followed by
/// `current_temperature`, `target_temperature` (state) and `target_temperature/set`
/// (command), `mode` and `mode/set`, `action`, `preset` and `preset/set`; each can be set.
///
/// A thermostat with a single mode ([`modes`](Self::modes) with one entry, a heating-only
/// thermostat) has no default mode topics: Home Assistant's `mode_state_topic` and
/// `mode_command_topic` are optional, and without a state topic it takes the mode to be the
/// first of `modes` (`off` if that is one of them). A mode topic that was set with
/// [`mode_state_topic`](Self::mode_state_topic) or
/// [`mode_command_topic`](Self::mode_command_topic) is kept. [`Climate::set_mode`] with the
/// only mode sends nothing without a mode state topic.
#[derive(Debug, Clone)]
pub struct ClimateBuilder {
    entities: Entities,
    common: Common,
    modes: Vec<HvacMode>,
    preset_modes: Vec<String>,
    min_temp: Option<f64>,
    max_temp: Option<f64>,
    temp_step: Option<f64>,
    precision: Option<f64>,
    unit: Option<&'static str>,
    topics: [Option<String>; 8],
}

const CURRENT: usize = 0;
const TARGET: usize = 1;
const TARGET_SET: usize = 2;
const MODE: usize = 3;
const MODE_SET: usize = 4;
const ACTION: usize = 5;
const PRESET: usize = 6;
const PRESET_SET: usize = 7;

impl ClimateBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            modes: vec![HvacMode::Off, HvacMode::Heat],
            preset_modes: Vec::new(),
            min_temp: None,
            max_temp: None,
            temp_step: None,
            precision: None,
            unit: None,
            topics: Default::default(),
        }
    }

    common_settings!();

    /// The modes the thermostat has. Default: off and heat.
    #[must_use]
    pub fn modes(mut self, modes: impl IntoIterator<Item = HvacMode>) -> Self {
        self.modes = modes.into_iter().collect();
        self
    }

    /// The presets the thermostat has (`eco`, `away`, ...). Default: none, and then it has no
    /// preset topics. Home Assistant adds "no preset" itself and calls it `none`; the
    /// program reads and sets `none` too, without listing it.
    #[must_use]
    pub fn preset_modes<I, S>(mut self, presets: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.preset_modes = presets.into_iter().map(Into::into).collect();
        self
    }

    /// The lowest target temperature. Home Assistant's default is 7 °C.
    #[must_use]
    pub fn min_temp(mut self, min: f64) -> Self {
        self.min_temp = Some(min);
        self
    }

    /// The highest target temperature. Home Assistant's default is 35 °C.
    #[must_use]
    pub fn max_temp(mut self, max: f64) -> Self {
        self.max_temp = Some(max);
        self
    }

    /// The step of the target temperature. Home Assistant's default is 1.
    #[must_use]
    pub fn temp_step(mut self, step: f64) -> Self {
        self.temp_step = Some(step);
        self
    }

    /// The precision of the shown temperatures (0.1 for Celsius by default).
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

    /// The topic of the target temperature (state).
    #[must_use]
    pub fn temperature_state_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[TARGET] = Some(topic.into());
        self
    }

    /// The topic Home Assistant sends the target temperature to.
    #[must_use]
    pub fn temperature_command_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[TARGET_SET] = Some(topic.into());
        self
    }

    /// The topic of the mode (state).
    #[must_use]
    pub fn mode_state_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[MODE] = Some(topic.into());
        self
    }

    /// The topic Home Assistant sends the mode to.
    #[must_use]
    pub fn mode_command_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[MODE_SET] = Some(topic.into());
        self
    }

    /// The topic of the action.
    #[must_use]
    pub fn action_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[ACTION] = Some(topic.into());
        self
    }

    /// The topic of the preset (state).
    #[must_use]
    pub fn preset_state_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[PRESET] = Some(topic.into());
        self
    }

    /// The topic Home Assistant sends the preset to.
    #[must_use]
    pub fn preset_command_topic(mut self, topic: impl Into<String>) -> Self {
        self.topics[PRESET_SET] = Some(topic.into());
        self
    }

    /// Announces the thermostat to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for no modes, or a temperature that is not finite;
    /// otherwise see [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Climate, DeclareError> {
        if self.modes.is_empty() {
            return Err(DeclareError::Invalid("a thermostat needs a mode".into()));
        }
        for value in [self.min_temp, self.max_temp, self.temp_step, self.precision]
            .into_iter()
            .flatten()
        {
            if !value.is_finite() {
                return Err(DeclareError::Invalid(
                    "temperatures and steps must be finite numbers".into(),
                ));
            }
        }
        let id = self.common.object_id.clone();
        let default = |slot: usize, suffix: &str| {
            self.topics[slot]
                .clone()
                .unwrap_or_else(|| self.entities.default_topic(&id, suffix))
        };
        let has_presets = !self.preset_modes.is_empty();
        // With one mode only the mode topics that were set are kept: the defaults are left out.
        let several = self.modes.len() > 1;
        let mode_state = (several || self.topics[MODE].is_some()).then(|| default(MODE, "mode"));
        let mode_command =
            (several || self.topics[MODE_SET].is_some()).then(|| default(MODE_SET, "mode/set"));
        let topics = ClimateTopics {
            current: default(CURRENT, "current_temperature"),
            target: default(TARGET, "target_temperature"),
            mode: mode_state.clone(),
            action: default(ACTION, "action"),
            preset: default(PRESET, "preset"),
        };
        let target_set = default(TARGET_SET, "target_temperature/set");
        let preset_set = default(PRESET_SET, "preset/set");

        let mut config = Map::new();
        insert(
            &mut config,
            "current_temperature_topic",
            topics.current.clone(),
        );
        insert(
            &mut config,
            "temperature_state_topic",
            topics.target.clone(),
        );
        insert(&mut config, "temperature_command_topic", target_set.clone());
        insert(&mut config, "action_topic", topics.action.clone());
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
        let mut state_topics = vec![
            topics.current.clone(),
            topics.target.clone(),
            topics.action.clone(),
        ];
        let mut commands = vec![target_set];
        let mut slots = vec![Slot::Temperature];
        if let Some(topic) = mode_state {
            insert(&mut config, "mode_state_topic", topic.clone());
            state_topics.push(topic);
        }
        if let Some(topic) = mode_command {
            insert(&mut config, "mode_command_topic", topic.clone());
            commands.push(topic);
            slots.push(Slot::Mode);
        }
        if has_presets {
            slots.push(Slot::Preset);
            insert(
                &mut config,
                "preset_mode_state_topic",
                topics.preset.clone(),
            );
            insert(&mut config, "preset_mode_command_topic", preset_set.clone());
            insert(&mut config, "preset_modes", json!(self.preset_modes));
            state_topics.push(topics.preset.clone());
            commands.push(preset_set);
        }
        for (key, value) in [
            ("min_temp", self.min_temp),
            ("max_temp", self.max_temp),
            ("temp_step", self.temp_step),
            ("precision", self.precision),
        ] {
            if let Some(value) = value {
                insert(&mut config, key, value);
            }
        }
        if let Some(unit) = self.unit {
            insert(&mut config, "temperature_unit", unit);
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind("climate", self.common, config, state_topics, commands)
            .await?;
        let (modes, presets) = (self.modes.clone(), self.preset_modes.clone());
        let commands = Commands::new(&core, commands, move |slot, message| {
            let text = text(message)?;
            match slots.get(slot) {
                Some(Slot::Temperature) => number(text).map(ClimateCommand::SetTemperature),
                Some(Slot::Mode) => HvacMode::parse(text)
                    .filter(|mode| modes.contains(mode))
                    .map(ClimateCommand::SetMode)
                    .ok_or_else(|| format!("{text:?} is not one of the modes")),
                _ => is_preset(&presets, text)
                    .then(|| ClimateCommand::SetPreset(text.to_string()))
                    .ok_or_else(|| format!("{text:?} is not one of the presets")),
            }
        });
        Ok(Climate {
            core,
            topics,
            modes: self.modes,
            presets: self.preset_modes,
            commands,
        })
    }
}

/// Whether `preset` is one of the presets, or `none`: Home Assistant adds "no preset" to the
/// list itself and sends it as `none` when someone picks it.
fn is_preset(presets: &[String], preset: &str) -> bool {
    preset == "none" || presets.iter().any(|known| known == preset)
}

/// What a command topic of a thermostat carries, by position.
#[derive(Debug, Clone, Copy)]
enum Slot {
    Temperature,
    Mode,
    Preset,
}

#[derive(Debug, Clone)]
struct ClimateTopics {
    current: String,
    target: String,
    mode: Option<String>,
    action: String,
    preset: String,
}

/// A thermostat: current and target temperature, mode, action and presets. From
/// [`ClimateBuilder::declare`].
///
/// The mode is an [`HvacMode`], so a mode that Home Assistant does not know is a compile error:
///
/// ```compile_fail
/// # use crabode_mqtt::entities::Climate;
/// async fn heat(climate: &Climate) {
///     climate.set_mode("heating").await.ok();
/// }
/// ```
///
/// ```
/// # use crabode_mqtt::entities::{Climate, HvacMode};
/// async fn heat(climate: &Climate) {
///     climate.set_mode(HvacMode::Heat).await.ok();
/// }
/// ```
#[derive(Debug, Clone)]
pub struct Climate {
    core: Core,
    topics: ClimateTopics,
    modes: Vec<HvacMode>,
    presets: Vec<String>,
    commands: Commands<ClimateCommand>,
}

impl Climate {
    handle_common!();

    /// What Home Assistant asks for. A temperature that is not a number, a mode that the
    /// thermostat does not have and a preset that it does not have are logged and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<ClimateCommand> {
        self.commands.clone()
    }

    /// Takes every command as the new state (the target temperature, the mode, the preset),
    /// until the client is closed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |command| async move {
            match command {
                ClimateCommand::SetTemperature(value) => self.set_target_temperature(value).await,
                ClimateCommand::SetMode(mode) => self.set_mode(mode).await,
                ClimateCommand::SetPreset(preset) => self.set_preset(&preset).await,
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
            .set(&self.topics.current, number_payload(value)?, false)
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
            .set(&self.topics.target, number_payload(value)?, false)
            .await
    }

    /// Publishes the mode, unless it is the one published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a mode the thermostat was not declared with.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_mode(&self, mode: HvacMode) -> Result<(), PublishError> {
        if !self.modes.contains(&mode) {
            return Err(PublishError::Invalid(
                "not one of the modes of the thermostat",
            ));
        }
        let Some(topic) = &self.topics.mode else {
            return Ok(());
        };
        self.core
            .set(topic, mode.as_str().as_bytes().to_vec(), false)
            .await
    }

    /// Publishes what the thermostat is doing, unless it is what was published last.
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
    pub async fn set_action(&self, action: HvacAction) -> Result<(), PublishError> {
        self.core
            .set(
                &self.topics.action,
                action.as_str().as_bytes().to_vec(),
                false,
            )
            .await
    }

    /// Publishes the preset, unless it is the one published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a preset the thermostat was not declared with.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_preset(&self, preset: &str) -> Result<(), PublishError> {
        if !is_preset(&self.presets, preset) {
            return Err(PublishError::Invalid(
                "not one of the presets of the thermostat",
            ));
        }
        self.core
            .set(&self.topics.preset, preset.as_bytes().to_vec(), false)
            .await
    }

    /// What was retained before this declaration. Each part that the broker had nothing for
    /// (or that is no longer valid) is `None`.
    #[must_use]
    pub fn restored(&self) -> ClimateRestored {
        let text = |topic: &str| self.core.restored(topic).map(lossy);
        ClimateRestored {
            current_temperature: text(&self.topics.current)
                .and_then(|value| number(value.trim()).ok()),
            target_temperature: text(&self.topics.target)
                .and_then(|value| number(value.trim()).ok()),
            mode: self
                .topics
                .mode
                .as_deref()
                .and_then(text)
                .and_then(|value| HvacMode::parse(&value))
                .filter(|mode| self.modes.contains(mode)),
            action: text(&self.topics.action).and_then(|value| HvacAction::parse(&value)),
            preset: text(&self.topics.preset).filter(|value| is_preset(&self.presets, value)),
        }
    }
}
