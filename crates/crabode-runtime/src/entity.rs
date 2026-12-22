//! Entity ids and the typed handles that name one entity each.
//!
//! An [`EntityId`] is a checked `domain.object_id` string. A handle ([`Light`], [`Switch`],
//! [`Sensor`], …) is an entity id whose domain is known to the compiler, which is what decides
//! the type its state is read as (see [`Entity::State`]). Handles are meant to be constants,
//! usually generated ones:
//!
//! ```
//! use crabode::entity::{Light, Sensor};
//!
//! pub const PORCH: Light = Light::new("light.porch");
//! pub const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");
//! ```
//!
//! A malformed id, or an id of the wrong domain, in a constant does not compile. These
//! four compile:
//!
//! ```
//! use crabode::entity::{EntityId, Light, Sensor};
//! const A: EntityId = EntityId::new("light.porch");
//! const B: EntityId = EntityId::new("light.porch_lamp");
//! const C: Light = Light::new("light.porch");
//! const D: Sensor<f64> = Sensor::new("sensor.porch_motion");
//! # let _ = (A, B, C, D);
//! ```
//!
//! and each of the following is one of them with only the text changed. The compiler
//! stops with error E0080, "evaluation panicked", and the message says what is wrong with
//! the id (the same messages are checked at run time in `tests/entity.rs`):
//!
//! ```compile_fail,E0080
//! use crabode::entity::{EntityId, Light, Sensor};
//! const A: EntityId = EntityId::new("porch"); // no domain
//! # let _ = A;
//! ```
//!
//! ```compile_fail,E0080
//! use crabode::entity::{EntityId, Light, Sensor};
//! const B: EntityId = EntityId::new("light.Porch Lamp"); // not lower case, a space
//! # let _ = B;
//! ```
//!
//! ```compile_fail,E0080
//! use crabode::entity::{EntityId, Light, Sensor};
//! const C: Light = Light::new("switch.porch"); // a switch is not a light
//! # let _ = C;
//! ```
//!
//! ```compile_fail,E0080
//! use crabode::entity::{EntityId, Light, Sensor};
//! const D: Sensor<f64> = Sensor::new("binary_sensor.porch_motion"); // nor a sensor
//! # let _ = D;
//! ```
//!
//! A handle type is one domain, and a function that wants a light does not take a switch
//! (E0308). The way between them is the id, which any handle can give:
//!
//! ```
//! use crabode::entity::{EntityId, Light, Switch};
//!
//! fn dim(_light: Light) {}
//! fn name(_entity: EntityId) {}
//!
//! dim(Light::new("light.porch"));
//! name(Switch::new("switch.heater").id());
//! ```
//!
//! ```compile_fail,E0308
//! use crabode::entity::{Light, Switch};
//!
//! fn dim(_light: Light) {}
//!
//! dim(Switch::new("switch.heater")); // does not compile
//! ```
//!
//! ```compile_fail,E0308
//! use crabode::entity::Sensor;
//!
//! // What a sensor is read as is part of its type.
//! let _: Sensor<i64> = Sensor::<f64>::new("sensor.attic_temperature"); // does not compile
//! ```

use std::borrow::Borrow;
use std::collections::BTreeSet;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use serde::{Serialize, Serializer};

use crate::state::{
    AlarmControlPanelState, ButtonState, CalendarState, ClimateState, CounterState, CoverState,
    DateState, DatetimeState, EventState, FanState, HumidifierState, InputDatetimeState,
    LawnMowerState, LightState, LockState, MediaPlayerState, NumberState, OnOffState,
    PresenceState, SceneState, ScheduleState, SelectState, SensorState, SensorValue, SunState,
    TextState, TimeState, TimerState, TodoState, TypedState, VacuumState, WaterHeaterState,
    ZoneState,
};

/// What is wrong with a string that should be an entity id.
///
/// The message never repeats the string: the caller has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidEntityId {
    /// There is no `.` between a domain and an object id.
    #[error("an entity id needs a `.` between the domain and the object id")]
    NoDot,
    /// There is more than one `.`.
    #[error("an entity id has exactly one `.`")]
    SeveralDots,
    /// Nothing before the `.`.
    #[error("the domain of an entity id (before the `.`) is empty")]
    EmptyDomain,
    /// Nothing after the `.`.
    #[error("the object id of an entity id (after the `.`) is empty")]
    EmptyObjectId,
    /// A character other than `a`–`z`, `0`–`9` and `_`.
    #[error("an entity id has only lower-case letters, digits and `_` around its `.`")]
    InvalidCharacter,
    /// Longer than the 255 characters that Home Assistant allows. Only [`EntityId::parse`] checks it.
    #[error("an entity id has at most 255 characters")]
    TooLong,
    /// [`EntityId::parse`] has already kept the most ids it keeps.
    #[error("too many distinct entity ids")]
    TooMany,
}

impl InvalidEntityId {
    /// The message as a constant, for the compile-time panic of [`EntityId::new`].
    const fn message(self) -> &'static str {
        match self {
            Self::NoDot => "invalid entity id: it needs a `.` between the domain and the object id",
            Self::SeveralDots => "invalid entity id: more than one `.`",
            Self::EmptyDomain => "invalid entity id: the domain (before the `.`) is empty",
            Self::EmptyObjectId => "invalid entity id: the object id (after the `.`) is empty",
            Self::InvalidCharacter => {
                "invalid entity id: only lower-case letters, digits and `_` are allowed"
            }
            Self::TooLong => "invalid entity id: more than 255 characters",
            Self::TooMany => "invalid entity id: too many distinct ids",
        }
    }
}

/// Checks the `domain.object_id` shape and returns the position of the `.`.
const fn check(id: &str) -> Result<usize, InvalidEntityId> {
    let bytes = id.as_bytes();
    let mut dot = None;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'.' => {
                if dot.is_some() {
                    return Err(InvalidEntityId::SeveralDots);
                }
                dot = Some(i);
            }
            b'a'..=b'z' | b'0'..=b'9' | b'_' => {}
            _ => return Err(InvalidEntityId::InvalidCharacter),
        }
        i += 1;
    }
    match dot {
        None => Err(InvalidEntityId::NoDot),
        Some(0) => Err(InvalidEntityId::EmptyDomain),
        Some(dot) if dot + 1 == bytes.len() => Err(InvalidEntityId::EmptyObjectId),
        Some(dot) => Ok(dot),
    }
}

/// The position of the `.` in an id that has passed [`check`].
const fn dot_of(id: &str) -> usize {
    let bytes = id.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i] != b'.' {
        i += 1;
    }
    i
}

/// `a == b`, usable in a `const fn`.
const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether `id` is in `domain`: the check of [`define_handle!`](crate::define_handle), which
/// has to be made in a `const fn` of another crate.
#[doc(hidden)]
#[must_use]
pub const fn __same(a: &str, b: &str) -> bool {
    same(a, b)
}

#[doc(hidden)]
#[must_use]
pub const fn __in_domain(id: EntityId, domain: &str) -> bool {
    same(id.domain(), domain)
}

/// The longest entity id Home Assistant allows, in characters.
const MAX_ID_LEN: usize = 255;

/// The most distinct ids [`EntityId::parse`] keeps.
const MAX_INTERNED: usize = 1 << 17;

/// Every id that [`EntityId::parse`] has seen, so that each is leaked only once.
static LIMIT_LOGGED: AtomicBool = AtomicBool::new(false);

static INTERNED: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());

/// The id of one Home Assistant entity: `domain.object_id`, such as `light.porch`.
///
/// It is a checked `&'static str`, so it is `Copy` and can be a constant. The check is on
/// the shape only (one `.`, a domain and an object id of lower-case letters, digits and
/// `_`); whether such an entity exists is a question for the state cache.
///
/// Two ids are equal when their text is equal, and they order like their text.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct EntityId(&'static str);

impl EntityId {
    /// An entity id from a literal.
    ///
    /// # Panics
    ///
    /// If `id` is not of the form `domain.object_id`. In a `const` that is a compile error,
    /// which is the intended use:
    ///
    /// ```
    /// use crabode::entity::EntityId;
    ///
    /// const PORCH: EntityId = EntityId::new("light.porch");
    /// assert_eq!(PORCH.domain(), "light");
    /// assert_eq!(PORCH.object_id(), "porch");
    /// ```
    ///
    /// For an id that is only known at run time, use [`parse`](Self::parse).
    #[must_use]
    #[expect(clippy::panic)]
    pub const fn new(id: &'static str) -> Self {
        match check(id) {
            Ok(_) => Self(id),
            Err(problem) => panic!("{}", problem.message()),
        }
    }

    /// An entity id from a string that is only known at run time, such as the members listed
    /// in a group's `entity_id` attribute.
    ///
    /// The text is kept for the rest of the program's life (that is what makes the result
    /// `Copy` and `'static`). Each distinct id is kept once, however often it is parsed, so
    /// the memory is bounded: an id longer than 255 characters is refused ([`InvalidEntityId::TooLong`]),
    /// and so is a new one when 131 072 distinct ids are already kept ([`InvalidEntityId::TooMany`]).
    /// The first refusal for that reason is logged at error level; a restart clears the ids.
    ///
    /// # Errors
    ///
    /// [`InvalidEntityId`] if `id` is not a well-formed entity id: [`NoDot`](InvalidEntityId::NoDot),
    /// [`SeveralDots`](InvalidEntityId::SeveralDots), [`EmptyDomain`](InvalidEntityId::EmptyDomain),
    /// [`EmptyObjectId`](InvalidEntityId::EmptyObjectId) or
    /// [`InvalidCharacter`](InvalidEntityId::InvalidCharacter); [`TooLong`](InvalidEntityId::TooLong)
    /// above 255 characters; [`TooMany`](InvalidEntityId::TooMany) for a new id when 131 072 are
    /// already kept.
    pub fn parse(id: &str) -> Result<Self, InvalidEntityId> {
        if id.len() > MAX_ID_LEN {
            return Err(InvalidEntityId::TooLong);
        }
        check(id)?;
        let mut interned = INTERNED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = interned.get(id) {
            return Ok(Self(known));
        }
        if interned.len() >= MAX_INTERNED {
            if !LIMIT_LOGGED.swap(true, Ordering::Relaxed) {
                tracing::error!(
                    limit = MAX_INTERNED,
                    "the program keeps the most distinct entity ids it keeps; new ids are ignored until it is restarted"
                );
            }
            return Err(InvalidEntityId::TooMany);
        }
        let leaked: &'static str = Box::leak(id.to_owned().into_boxed_str());
        interned.insert(leaked);
        Ok(Self(leaked))
    }

    /// The whole id, such as `light.porch`.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        self.0
    }

    /// The part before the `.`, such as `light`.
    #[must_use]
    pub const fn domain(&self) -> &'static str {
        self.0.split_at(dot_of(self.0)).0
    }

    /// The part after the `.`, such as `porch`.
    #[must_use]
    pub const fn object_id(&self) -> &'static str {
        self.0.split_at(dot_of(self.0) + 1).1
    }
}

impl Hash for EntityId {
    /// Hashes like the text, as [`Borrow<str>`] requires.
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl Borrow<str> for EntityId {
    fn borrow(&self) -> &str {
        self.0
    }
}

impl AsRef<str> for EntityId {
    fn as_ref(&self) -> &str {
        self.0
    }
}

impl fmt::Display for EntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl fmt::Debug for EntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EntityId({})", self.0)
    }
}

impl Serialize for EntityId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0)
    }
}

impl PartialEq<str> for EntityId {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for EntityId {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

/// An entity id was given to a handle type of another domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("`{id}` is not in the `{expected}` domain")]
pub struct WrongDomain {
    /// The domain the handle type stands for.
    pub expected: &'static str,
    /// The id that was given.
    pub id: EntityId,
}

/// Something that names one entity and knows the type its state is read as.
///
/// Implemented by [`EntityId`] itself (the state is its text), by the handle of each typed
/// domain and by [`GenericEntity`].
pub trait Entity: Copy + Send + Sync + 'static {
    /// The typed view of this entity's state. See [`crate::state`].
    type State: TypedState;

    /// The id of the entity.
    fn id(&self) -> EntityId;
}

/// Marks the handle types whose state is `on` or `off`.
///
/// They are lights, switches, binary sensors, and any handle made with `define_handle!(.., toggles)`.
/// Test tools use it to accept `on()` and `off()` only for entities that can show them.
pub trait Toggles: Entity {}

/// A handle type that stands for exactly one domain.
///
/// Every handle but [`GenericEntity`] is one: the ones of this module, and the ones made with
/// [`define_handle!`](crate::define_handle).
///
/// This is what lets the cache list "every light" with the right type.
pub trait TypedEntity: Entity {
    /// The domain, such as `light`.
    const DOMAIN: &'static str;

    /// The handle for `id`.
    ///
    /// # Errors
    ///
    /// [`WrongDomain`] if `id` is in another domain than [`DOMAIN`](Self::DOMAIN).
    fn from_id(id: EntityId) -> Result<Self, WrongDomain>;
}

impl Entity for EntityId {
    type State = TextState;

    fn id(&self) -> EntityId {
        *self
    }
}

/// The parts every handle type shares, whatever its generics.
macro_rules! handle_common {
    ([$($generics:tt)*] $name:ty) => {
        impl<$($generics)*> From<$name> for EntityId {
            fn from(handle: $name) -> EntityId {
                handle.id
            }
        }

        impl<$($generics)*> fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.id, f)
            }
        }

        impl<$($generics)*> Serialize for $name {
            /// Serializes as the entity id, a string.
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.id.serialize(serializer)
            }
        }
    };
}

/// Declares the handle type of each typed domain, and [`TYPED_DOMAINS`] from the same list.
macro_rules! typed_handles {
    ($( $(#[$doc:meta])* $name:ident, $domain:literal, $state:ty; )+) => {
        $(
            $(#[$doc])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
            pub struct $name {
                id: EntityId,
            }

            impl $name {
                /// The domain of this handle type.
                pub const DOMAIN: &'static str = $domain;

                /// A handle from a literal.
                ///
                /// # Panics
                ///
                /// If `id` is not a well-formed entity id of this domain. In a `const` that
                /// is a compile error.
                #[must_use]
                pub const fn new(id: &'static str) -> Self {
                    let id = EntityId::new(id);
                    assert!(
                        same(id.domain(), $domain),
                        concat!("this entity id is not in the `", $domain, "` domain")
                    );
                    Self { id }
                }

                /// A handle from an id that is only known at run time.
                ///
                /// # Errors
                ///
                /// [`WrongDomain`] if `id` is in another domain.
                pub fn from_id(id: EntityId) -> Result<Self, WrongDomain> {
                    if id.domain() == $domain {
                        Ok(Self { id })
                    } else {
                        Err(WrongDomain { expected: $domain, id })
                    }
                }

                /// The id of the entity.
                #[must_use]
                pub const fn id(&self) -> EntityId {
                    self.id
                }
            }

            // The conditions every handle has: `is`, `unavailable`, …
            impl $name {
                crate::__handle_conditions!();
            }

            impl Entity for $name {
                type State = $state;

                fn id(&self) -> EntityId {
                    self.id
                }
            }

            impl TypedEntity for $name {
                const DOMAIN: &'static str = $domain;

                fn from_id(id: EntityId) -> Result<Self, WrongDomain> {
                    Self::from_id(id)
                }
            }

            handle_common!([] $name);
        )+

        /// `(domain, handle type name)` for every domain that has a typed handle in this
        /// module. An entity of any other domain is a [`GenericEntity`].
        ///
        /// The code generator reads this table to decide which type a constant gets:
        /// `("light", "Light")` becomes `pub const PORCH: Light = Light::new("light.porch");`.
        /// `Sensor` is the one generic type: the generator picks `Sensor<f64>`,
        /// `Sensor<String>` or `Sensor<Timestamp>` (any [`SensorValue`]).
        pub const TYPED_DOMAINS: &[(&str, &str)] = &[
            $( ($domain, stringify!($name)), )+
            (SENSOR_DOMAIN, "Sensor"),
        ];
    };
}

typed_handles! {
    /// A light: on or off, brightness, colour. State: [`LightState`].
    Light, "light", LightState;
    /// A switch. State: [`OnOffState`].
    Switch, "switch", OnOffState;
    /// A binary sensor: on or off, with a device class that says what "on" means.
    /// State: [`OnOffState`].
    BinarySensor, "binary_sensor", OnOffState;
    /// A thermostat or air conditioner. State: [`ClimateState`].
    Climate, "climate", ClimateState;
    /// A media player. State: [`MediaPlayerState`].
    MediaPlayer, "media_player", MediaPlayerState;
    /// A choice from a list, owned by an integration. State: [`SelectState`].
    Select, "select", SelectState;
    /// A choice from a list, a helper. State: [`SelectState`].
    InputSelect, "input_select", SelectState;
    /// An on/off helper. State: [`OnOffState`].
    InputBoolean, "input_boolean", OnOffState;
    /// A number helper. State: [`NumberState`].
    InputNumber, "input_number", NumberState;
    /// A number owned by an integration. State: [`NumberState`].
    Number, "number", NumberState;
    /// A text helper. State: [`TextState`].
    InputText, "input_text", TextState;
    /// A button of an integration. Its state is the time of the last press.
    /// State: [`ButtonState`].
    Button, "button", ButtonState;
    /// A button helper. Its state is the time of the last press. State: [`ButtonState`].
    InputButton, "input_button", ButtonState;
    /// Something that fires events, such as a button on a remote or a doorbell. Its state
    /// is the time of the last event. State: [`EventState`].
    Event, "event", EventState;
    /// A person: `home`, `not_home` or the name of a zone. State: [`PresenceState`].
    Person, "person", PresenceState;
    /// A tracked device: `home`, `not_home` or the name of a zone. State: [`PresenceState`].
    DeviceTracker, "device_tracker", PresenceState;
    /// A robot vacuum. State: [`VacuumState`].
    Vacuum, "vacuum", VacuumState;
    /// A cover: blind, garage door, awning. State: [`CoverState`].
    Cover, "cover", CoverState;
    /// A fan. State: [`FanState`].
    Fan, "fan", FanState;
    /// A lock. State: [`LockState`].
    Lock, "lock", LockState;
    /// A scene. Its state is the time it was last activated. State: [`SceneState`].
    Scene, "scene", SceneState;
    /// A script: on while it runs. State: [`OnOffState`].
    Script, "script", OnOffState;
    /// A Home Assistant automation: on while it is enabled. State: [`OnOffState`].
    Automation, "automation", OnOffState;
    /// The sun (`sun.sun`). State: [`SunState`].
    Sun, "sun", SunState;
    /// A weather forecast. Its state is the condition, such as `cloudy`.
    /// State: [`TextState`].
    Weather, "weather", TextState;
    /// A timer helper. State: [`TimerState`].
    Timer, "timer", TimerState;
    /// A remote control: on or off. State: [`OnOffState`].
    Remote, "remote", OnOffState;
    /// An update: on when one is available. State: [`OnOffState`].
    Update, "update", OnOffState;
    /// An alarm control panel. State: [`AlarmControlPanelState`].
    AlarmControlPanel, "alarm_control_panel", AlarmControlPanelState;
    /// A water heater: its operation mode, or off. State: [`WaterHeaterState`].
    WaterHeater, "water_heater", WaterHeaterState;
    /// A humidifier or dehumidifier: on or off. State: [`HumidifierState`].
    Humidifier, "humidifier", HumidifierState;
    /// A robot lawn mower. State: [`LawnMowerState`].
    LawnMower, "lawn_mower", LawnMowerState;
    /// A date of an integration. State: [`DateState`].
    Date, "date", DateState;
    /// A time of day of an integration. State: [`TimeState`].
    Time, "time", TimeState;
    /// A point in time of an integration. State: [`DatetimeState`].
    Datetime, "datetime", DatetimeState;
    /// Text of an integration. State: [`TextState`].
    Text, "text", TextState;
    /// A date and time helper: a date, a time of day, or both. State: [`InputDatetimeState`].
    InputDatetime, "input_datetime", InputDatetimeState;
    /// A counter helper. State: [`CounterState`].
    Counter, "counter", CounterState;
    /// A schedule helper: on inside one of its time blocks. State: [`ScheduleState`].
    Schedule, "schedule", ScheduleState;
    /// A zone: an area on the map, with the number of people in it. State: [`ZoneState`].
    Zone, "zone", ZoneState;
    /// A calendar: on while one of its events is going on. State: [`CalendarState`].
    Calendar, "calendar", CalendarState;
    /// A to-do list: its state is how many items need doing. State: [`TodoState`].
    Todo, "todo", TodoState;
}

impl Toggles for Light {}
impl Toggles for Fan {}
impl Toggles for Switch {}
impl Toggles for BinarySensor {}
impl Toggles for InputBoolean {}
impl Toggles for Script {}
impl Toggles for Humidifier {}
impl Toggles for Schedule {}
impl Toggles for Calendar {}
impl Toggles for Automation {}
impl Toggles for Remote {}
impl Toggles for Update {}

const SENSOR_DOMAIN: &str = "sensor";

/// A sensor whose state is read as a `T`: `Sensor<f64>` for a measurement, `Sensor<Timestamp>`
/// for a point in time, `Sensor` (that is `Sensor<String>`) for text. State:
/// [`SensorState<T>`].
///
/// `T` is any [`SensorValue`]. It only decides how the state is read, so one sensor can be
/// read in several ways: see [`cast`](Self::cast).
///
/// ```
/// use crabode::entity::Sensor;
///
/// const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");
/// const WASHER_PROGRAMME: Sensor = Sensor::new("sensor.washer_programme");
/// ```
pub struct Sensor<T = String> {
    id: EntityId,
    value: PhantomData<fn() -> T>,
}

impl<T> Sensor<T> {
    /// The domain of this handle type.
    pub const DOMAIN: &'static str = SENSOR_DOMAIN;

    /// A handle from a literal.
    ///
    /// # Panics
    ///
    /// If `id` is not a well-formed entity id of the `sensor` domain. In a `const` that is
    /// a compile error.
    #[must_use]
    pub const fn new(id: &'static str) -> Self {
        let id = EntityId::new(id);
        assert!(
            same(id.domain(), SENSOR_DOMAIN),
            "this entity id is not in the `sensor` domain"
        );
        Self {
            id,
            value: PhantomData,
        }
    }

    /// A handle from an id that is only known at run time.
    ///
    /// # Errors
    ///
    /// [`WrongDomain`] if `id` is not in the `sensor` domain.
    pub fn from_id(id: EntityId) -> Result<Self, WrongDomain> {
        if id.domain() == SENSOR_DOMAIN {
            Ok(Self {
                id,
                value: PhantomData,
            })
        } else {
            Err(WrongDomain {
                expected: SENSOR_DOMAIN,
                id,
            })
        }
    }

    /// The id of the entity.
    #[must_use]
    pub const fn id(&self) -> EntityId {
        self.id
    }

    /// The same sensor, with its state read as a `U`.
    #[must_use]
    pub const fn cast<U>(self) -> Sensor<U> {
        Sensor {
            id: self.id,
            value: PhantomData,
        }
    }
}

impl<T> Clone for Sensor<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Sensor<T> {}

impl<T> PartialEq for Sensor<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl<T> Eq for Sensor<T> {}

impl<T> PartialOrd for Sensor<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for Sensor<T> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.id.cmp(&other.id)
    }
}

impl<T> Hash for Sensor<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl<T> fmt::Debug for Sensor<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sensor").field("id", &self.id).finish()
    }
}

impl<T: SensorValue> Entity for Sensor<T> {
    type State = SensorState<T>;

    fn id(&self) -> EntityId {
        self.id
    }
}

impl<T: SensorValue> TypedEntity for Sensor<T> {
    const DOMAIN: &'static str = SENSOR_DOMAIN;

    fn from_id(id: EntityId) -> Result<Self, WrongDomain> {
        Self::from_id(id)
    }
}

handle_common!([T] Sensor<T>);

/// Defines the handle type of a domain that this crate has none for.
///
/// `define_handle!(pub Camera, "camera");` makes `Camera`, a handle like [`Switch`] or
/// [`Scene`]: `Copy`, a constant from a literal that is checked when the constant is
/// evaluated, [`from_id`](TypedEntity::from_id) for an id that is only known at run time,
/// `id()`, and the traits [`Entity`], [`TypedEntity`], `Display`, `Serialize` and
/// `From<Camera> for EntityId`. Its state is read as text ([`TextState`]), with every
/// attribute available through the raw state.
///
/// The code generator writes one for every domain of a home that is not in
/// [`TYPED_DOMAINS`], so that an entity of every domain has a type of its own and a service
/// for cameras is not given a humidifier.
///
/// `toggles` marks a domain whose state is `on` or `off` ([`Toggles`]), and
/// `features = ValveFeatures` names the type in [`features`](crate::features) of the domain's
/// `supported_features` ([`HasFeatures`](crate::features::HasFeatures)):
/// `define_handle!(pub Siren, "siren", toggles, features = SirenFeatures);`. Flags of another
/// domain do not compile.
///
/// ```
/// use crabode::features::{Features, HasFeatures};
///
/// crabode::define_handle!(pub Valve, "valve", features = ValveFeatures);
///
/// fn domain_of_flags<E: HasFeatures>(_: E) -> &'static str {
///     <E::Features as Features>::DOMAIN
/// }
/// assert_eq!(domain_of_flags(Valve::new("valve.main")), "valve");
/// ```
///
/// ```compile_fail,E0080
/// crabode::define_handle!(pub Valve, "valve", features = CoverFeatures);
/// ```
///
/// ```
/// use crabode::entity::{Entity, EntityId, TypedEntity};
///
/// crabode::define_handle!(pub Camera, "camera");
///
/// pub const PORCH: Camera = Camera::new("camera.porch");
/// assert_eq!(PORCH.id(), EntityId::new("camera.porch"));
/// assert_eq!(PORCH.to_string(), "camera.porch");
/// assert_eq!(Camera::DOMAIN, "camera");
/// assert_eq!(Camera::from_id(EntityId::new("camera.porch")), Ok(PORCH));
/// assert!(Camera::from_id(EntityId::new("light.porch")).is_err());
///
/// fn domain_of<E: TypedEntity>(_: E) -> &'static str {
///     E::DOMAIN
/// }
/// assert_eq!(domain_of(PORCH), "camera");
/// assert_eq!(Entity::id(&PORCH).domain(), "camera");
/// ```
///
/// An id of another domain in a constant does not compile (E0080, "evaluation panicked":
/// this entity id is not in the `camera` domain):
///
/// ```compile_fail,E0080
/// crabode::define_handle!(pub Camera, "camera");
/// const PORCH: Camera = Camera::new("light.porch");
/// # let _ = PORCH;
/// ```
#[macro_export]
macro_rules! define_handle {
    // A domain whose entities report `supported_features`: the type of their flags.
    ($visibility:vis $name:ident, $domain:literal, toggles, features = $features:ident) => {
        $crate::define_handle!($visibility $name, $domain, toggles);
        $crate::define_handle!(@features $name, $domain, $features);
    };
    ($visibility:vis $name:ident, $domain:literal, features = $features:ident) => {
        $crate::define_handle!($visibility $name, $domain);
        $crate::define_handle!(@features $name, $domain, $features);
    };
    (@features $name:ident, $domain:literal, $features:ident) => {
        impl $crate::features::HasFeatures for $name {
            type Features = $crate::features::$features;
        }

        const _: () = ::core::assert!(
            $crate::entity::__same(
                <$crate::features::$features as $crate::features::Features>::DOMAIN,
                $domain,
            ),
            ::core::concat!("the features are not those of the `", $domain, "` domain"),
        );
    };
    // A domain whose state is `on` or `off`: the same type, marked as `Toggles`.
    ($visibility:vis $name:ident, $domain:literal, toggles) => {
        $crate::define_handle!($visibility $name, $domain);

        impl $crate::entity::Toggles for $name {}
    };
    ($visibility:vis $name:ident, $domain:literal) => {
        #[doc = ::core::concat!(
            "An entity of the `", $domain, "` domain. Its state is read as text, with every \
             attribute available through the raw state."
        )]
        ///
        /// The runtime has no handle type for this domain, so this one was made for it. It
        /// stands for this domain alone, like the handle types of the runtime.
        // Every path is written out: this expands in a module whose names are Home
        // Assistant's, and the type itself may be called `Result` or `Option`.
        #[derive(
            ::core::fmt::Debug,
            ::core::clone::Clone,
            ::core::marker::Copy,
            ::core::cmp::PartialEq,
            ::core::cmp::Eq,
            ::core::cmp::PartialOrd,
            ::core::cmp::Ord,
            ::core::hash::Hash,
        )]
        $visibility struct $name {
            id: $crate::entity::EntityId,
        }

        impl $name {
            /// The domain of this handle type.
            pub const DOMAIN: &'static str = $domain;

            /// A handle from a literal.
            ///
            /// # Panics
            ///
            /// If `id` is not a well-formed entity id of this domain. In a `const` that
            /// is a compile error.
            #[must_use]
            pub const fn new(id: &'static str) -> Self {
                let id = $crate::entity::EntityId::new(id);
                ::core::assert!(
                    $crate::entity::__in_domain(id, $domain),
                    ::core::concat!("this entity id is not in the `", $domain, "` domain")
                );
                Self { id }
            }

            /// A handle from an id that is only known at run time.
            ///
            /// # Errors
            ///
            /// `WrongDomain` if `id` is in another domain than `DOMAIN`.
            pub fn from_id(
                id: $crate::entity::EntityId,
            ) -> ::core::result::Result<Self, $crate::entity::WrongDomain> {
                if $crate::entity::__in_domain(id, $domain) {
                    ::core::result::Result::Ok(Self { id })
                } else {
                    ::core::result::Result::Err($crate::entity::WrongDomain {
                        expected: $domain,
                        id,
                    })
                }
            }

            /// The id of the entity.
            #[must_use]
            pub const fn id(&self) -> $crate::entity::EntityId {
                self.id
            }

            // The conditions every handle has: `is`, `unavailable`, …
            $crate::__handle_conditions!();
        }

        impl $crate::entity::Entity for $name {
            type State = $crate::state::TextState;

            fn id(&self) -> $crate::entity::EntityId {
                self.id
            }
        }

        impl $crate::entity::TypedEntity for $name {
            const DOMAIN: &'static str = $domain;

            fn from_id(
                id: $crate::entity::EntityId,
            ) -> ::core::result::Result<Self, $crate::entity::WrongDomain> {
                Self::from_id(id)
            }
        }

        impl ::core::convert::From<$name> for $crate::entity::EntityId {
            fn from(handle: $name) -> Self {
                handle.id
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                ::core::fmt::Display::fmt(&self.id, f)
            }
        }

        impl $crate::__serde::Serialize for $name {
            /// Serializes as the entity id, a string.
            fn serialize<__S: $crate::__serde::Serializer>(
                &self,
                serializer: __S,
            ) -> ::core::result::Result<__S::Ok, __S::Error> {
                $crate::__serde::Serialize::serialize(&self.id, serializer)
            }
        }
    };
}

/// An entity of whatever domain its id has.
///
/// It is the handle for an id that is only known at run time, or whose domain does not matter.
/// Its state is read as text ([`TextState`]), with every attribute available through the raw
/// state.
///
/// It accepts an id of any domain, the typed ones included. Because the compiler knows
/// nothing about its domain, a service that is restricted to some domains does not take
/// it: pass its [`id`](Self::id) for that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GenericEntity {
    id: EntityId,
}

impl GenericEntity {
    /// A handle from a literal.
    ///
    /// # Panics
    ///
    /// If `id` is not a well-formed entity id. In a `const` that is a compile error.
    #[must_use]
    pub const fn new(id: &'static str) -> Self {
        Self {
            id: EntityId::new(id),
        }
    }

    /// A handle from an id that is only known at run time. Every domain is accepted.
    #[must_use]
    pub const fn from_id(id: EntityId) -> Self {
        Self { id }
    }

    /// The id of the entity.
    #[must_use]
    pub const fn id(&self) -> EntityId {
        self.id
    }
}

impl Entity for GenericEntity {
    type State = TextState;

    fn id(&self) -> EntityId {
        self.id
    }
}

impl From<EntityId> for GenericEntity {
    fn from(id: EntityId) -> Self {
        Self { id }
    }
}

handle_common!([] GenericEntity);
