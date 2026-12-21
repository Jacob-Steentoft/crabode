//! What an entity's state looks like: [`RawState`] as Home Assistant sends it, [`Reading`]
//! for whether there is a value at all, and one typed view per domain.
//!
//! # Availability comes first
//!
//! Reading an entity gives a [`Reading<T>`], the same for every domain:
//!
//! | Reading | Meaning |
//! |---|---|
//! | [`Missing`](Reading::Missing) | The cache has no such entity. |
//! | [`NotLoaded`](Reading::NotLoaded) | Home Assistant only restored the entity from its registry; the integration has not loaded yet (state `unavailable`, attribute `restored: true`). |
//! | [`Unavailable`](Reading::Unavailable) | The state is `unavailable`: the device or service cannot be reached. |
//! | [`Unknown`](Reading::Unknown) | The state is `unknown`: the entity is there and has no value (yet). |
//! | [`Malformed`](Reading::Malformed) | There is a state, and it cannot be read as `T`: a `Sensor<f64>` that says `n/a`, a light that is neither `on` nor `off`. |
//! | [`Value`](Reading::Value) | A value. |
//!
//! Only `Value` carries anything, so a condition on an entity that is missing, not loaded,
//! unavailable, unknown or malformed is false, whichever way it is asked.
//!
//! # Typed views are modest
//!
//! A typed view ([`LightState`], [`ClimateState`], …) reads the state and the attributes
//! that matter most, on demand, from the [`RawState`] it wraps. Everything else is still
//! there: [`raw`](LightState::raw) gives the whole state and [`attr`](LightState::attr) reads
//! any attribute as any type. Reading never panics: an attribute that is absent, `null` or of
//! another type than expected is `None`.

use std::fmt;
use std::sync::Arc;

use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::entity::{EntityId, Zone};
use crate::features::{
    AlarmControlPanelFeatures, CalendarFeatures, ClimateFeatures, CoverFeatures, FanFeatures,
    Features, HumidifierFeatures, LawnMowerFeatures, LightFeatures, LockFeatures,
    MediaPlayerFeatures, TodoFeatures, VacuumFeatures, WaterHeaterFeatures,
};

/// The state string of an entity that cannot be reached.
const UNAVAILABLE: &str = "unavailable";
/// The state string of an entity without a value.
const UNKNOWN: &str = "unknown";
/// The attribute Home Assistant sets on an entity it has only restored from its registry.
const RESTORED: &str = "restored";

pub use crabode_client::command::Context;

/// The state of one entity as Home Assistant reports it: what the cache stores.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RawState {
    /// The state string: `on`, `21.5`, `unavailable`, …
    pub state: String,
    /// The attributes.
    pub attributes: Map<String, Value>,
    /// When the state string last changed.
    pub last_changed: Timestamp,
    /// When the state string or an attribute last changed.
    pub last_updated: Timestamp,
    /// Who or what caused this state.
    pub context: Context,
}

impl RawState {
    /// A state with this state string, no attributes, an empty context, and both times at
    /// the Unix epoch. For tests and examples; the cache builds the real ones.
    #[must_use]
    pub fn new(state: impl Into<String>) -> Self {
        Self {
            state: state.into(),
            attributes: Map::new(),
            last_changed: Timestamp::UNIX_EPOCH,
            last_updated: Timestamp::UNIX_EPOCH,
            context: Context::default(),
        }
    }

    /// Adds or replaces one attribute.
    #[must_use]
    pub fn with_attribute(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.attributes.insert(key.into(), value.into());
        self
    }

    /// Reads an attribute as a `T`. `None` if it is absent, `null`, or not a `T`.
    #[must_use]
    pub fn attr<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        match self.attributes.get(key)? {
            Value::Null => None,
            value => T::deserialize(value).ok(),
        }
    }

    /// Reads a text attribute without copying it. `None` if it is absent or not a string.
    #[must_use]
    pub fn attr_str(&self, key: &str) -> Option<&str> {
        self.attributes.get(key)?.as_str()
    }

    /// The name shown in Home Assistant (the `friendly_name` attribute).
    #[must_use]
    pub fn friendly_name(&self) -> Option<&str> {
        self.attr_str("friendly_name")
    }

    /// The `supported_features` attribute: the bits of what the entity can do. `None` if it is
    /// absent or not a whole number from 0 up. See [`features`](crate::features) for the
    /// flags of each domain.
    #[must_use]
    pub fn supported_features(&self) -> Option<u64> {
        self.attributes.get("supported_features")?.as_u64()
    }

    /// The `supported_features` attribute as the flags of a domain. Empty if it is absent.
    #[must_use]
    pub fn features<F: Features>(&self) -> F {
        F::from_bits(self.supported_features().unwrap_or(0))
    }

    /// Whether the entity is only restored from the registry and its integration has not
    /// loaded: state `unavailable` with the attribute `restored: true`.
    #[must_use]
    pub fn is_not_loaded(&self) -> bool {
        self.state == UNAVAILABLE && self.attributes.get(RESTORED) == Some(&Value::Bool(true))
    }

    /// Whether the state is `unavailable` and the entity is loaded. An entity that
    /// [is not loaded](Self::is_not_loaded) is not unavailable.
    #[must_use]
    pub fn is_unavailable(&self) -> bool {
        self.state == UNAVAILABLE && !self.is_not_loaded()
    }

    /// Whether the state is `unknown`.
    #[must_use]
    pub fn is_unknown(&self) -> bool {
        self.state == UNKNOWN
    }

    /// A number attribute: an integer or a float, finite.
    fn attr_f64(&self, key: &str) -> Option<f64> {
        self.attributes
            .get(key)?
            .as_f64()
            .filter(|number| number.is_finite())
    }

    /// A whole-number attribute from 0 to `max`. See [`whole_u8`].
    fn attr_u8(&self, key: &str, max: u8) -> Option<u8> {
        whole_u8(self.attributes.get(key)?, max)
    }

    /// A whole-number attribute from 0 to `max`. See [`whole_u32`].
    fn attr_u32(&self, key: &str, max: u32) -> Option<u32> {
        whole_u32(self.attributes.get(key)?, max)
    }

    /// A list-of-text attribute, borrowed. Empty unless every element is a string.
    fn attr_strs(&self, key: &str) -> Vec<&str> {
        self.attributes
            .get(key)
            .and_then(Value::as_array)
            .and_then(|list| list.iter().map(Value::as_str).collect())
            .unwrap_or_default()
    }

    /// A point-in-time attribute (RFC 3339 text).
    fn attr_time(&self, key: &str) -> Option<Timestamp> {
        self.attr_str(key)?.parse().ok()
    }
}

/// The result of reading one entity: a value, or the reason there is none.
///
/// See the [module documentation](self) for what each case means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[must_use]
pub enum Reading<T> {
    /// The cache has no entity with this id.
    Missing,
    /// The entity is only restored from the registry; its integration has not loaded.
    /// Never reported as [`Unavailable`](Self::Unavailable).
    NotLoaded,
    /// The state is `unavailable`.
    Unavailable,
    /// The state is `unknown`.
    Unknown,
    /// There is a state, and it cannot be read as a `T`. The raw state is still in the
    /// cache ([`StateCache::get_raw`](crate::cache::StateCache::get_raw)).
    Malformed,
    /// The value.
    Value(T),
}

impl<T> Reading<T> {
    /// Reads a raw state (`None`: the entity is not in the cache) as a `T`.
    pub fn from_raw(raw: Option<&Arc<RawState>>) -> Self
    where
        T: TypedState,
    {
        let Some(raw) = raw else {
            return Self::Missing;
        };
        if raw.is_not_loaded() {
            Self::NotLoaded
        } else if raw.state == UNAVAILABLE {
            Self::Unavailable
        } else if raw.state == UNKNOWN {
            Self::Unknown
        } else {
            T::decode(raw).map_or(Self::Malformed, Self::Value)
        }
    }

    /// The value, if there is one.
    #[must_use]
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Value(value) => Some(value),
            _ => None,
        }
    }

    /// The value, if there is one, by value.
    #[must_use]
    pub fn into_value(self) -> Option<T> {
        match self {
            Self::Value(value) => Some(value),
            _ => None,
        }
    }

    /// Whether there is a value.
    #[must_use]
    pub fn has_value(&self) -> bool {
        matches!(self, Self::Value(_))
    }

    /// Whether there is a value and `test` holds for it. This is how a condition reads an
    /// entity: without a value, every condition is false.
    #[must_use]
    pub fn is_and(&self, test: impl FnOnce(&T) -> bool) -> bool {
        self.value().is_some_and(test)
    }

    /// Whether the cache has no such entity.
    #[must_use]
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }

    /// Whether the entity's integration has not loaded yet.
    #[must_use]
    pub fn is_not_loaded(&self) -> bool {
        matches!(self, Self::NotLoaded)
    }

    /// Whether the state is `unavailable` (and the entity is loaded).
    #[must_use]
    pub fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable)
    }

    /// Whether the state is `unknown`.
    #[must_use]
    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown)
    }

    /// Whether there is a state that cannot be read as a `T`.
    #[must_use]
    pub fn is_malformed(&self) -> bool {
        matches!(self, Self::Malformed)
    }

    /// Applies `f` to the value and keeps every other case as it is.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Reading<U> {
        match self {
            Self::Missing => Reading::Missing,
            Self::NotLoaded => Reading::NotLoaded,
            Self::Unavailable => Reading::Unavailable,
            Self::Unknown => Reading::Unknown,
            Self::Malformed => Reading::Malformed,
            Self::Value(value) => Reading::Value(f(value)),
        }
    }
}

/// A typed view of a [`RawState`]: the [`Entity::State`](crate::entity::Entity::State) of
/// some handle type.
pub trait TypedState: Sized + Send + Sync + 'static {
    /// Reads `raw`, whose state is neither `unavailable` nor `unknown`
    /// ([`Reading::from_raw`] deals with those). `None` if the state string cannot be read
    /// as this type. Must not panic, whatever `raw` holds.
    fn decode(raw: &Arc<RawState>) -> Option<Self>;

    /// The state this view was read from.
    fn raw(&self) -> &Arc<RawState>;
}

/// The access to the raw state that every typed view has, and its [`TypedState`].
macro_rules! typed_state {
    ($name:ident, $raw:ident => $decode:expr) => {
        impl $name {
            /// The whole state as Home Assistant reported it: every attribute, the times
            /// and the context.
            #[must_use]
            pub fn raw(&self) -> &Arc<RawState> {
                &self.raw
            }

            /// Reads any attribute as an `A`. `None` if it is absent, `null`, or not an `A`.
            #[must_use]
            pub fn attr<A: DeserializeOwned>(&self, key: &str) -> Option<A> {
                self.raw.attr(key)
            }
        }

        impl TypedState for $name {
            fn decode($raw: &Arc<RawState>) -> Option<Self> {
                $decode
            }

            fn raw(&self) -> &Arc<RawState> {
                &self.raw
            }
        }
    };
}

/// An enum over the state strings (or attribute values) of a domain, with an escape for
/// the ones this crate does not know.
macro_rules! text_enum {
    ($(#[$doc:meta])* $name:ident { $($variant:ident = $text:literal,)+ }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $(
                #[doc = concat!("`", $text, "`")]
                $variant,
            )+
            /// Anything else, as Home Assistant spelled it.
            Other(String),
        }

        impl $name {
            /// From the text Home Assistant uses.
            #[must_use]
            pub fn from_text(text: &str) -> Self {
                match text {
                    $($text => Self::$variant,)+
                    other => Self::Other(other.to_owned()),
                }
            }

            /// The text Home Assistant uses.
            #[must_use]
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $text,)+
                    Self::Other(other) => other,
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

/// A JSON number as a whole number from `min` to `max`. Integrations are not strict about
/// integer or float (`128` or `128.0`, now and then `127.6`), so a float is taken as well
/// and rounded to the nearest whole number. The result converts to an integer type that
/// holds `min..=max` without loss.
fn whole(value: &Value, min: f64, max: f64) -> Option<f64> {
    let number = value.as_f64()?.round();
    // False for not-a-number too.
    (min..=max).contains(&number).then_some(number)
}

/// [`whole`] from 0 to `max`, as a `u8`.
fn whole_u8(value: &Value, max: u8) -> Option<u8> {
    let number = whole(value, 0.0, f64::from(max))?;
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = number as u8;
    Some(byte)
}

/// [`whole`] from 0 to `max`, as a `u32`.
fn whole_u32(value: &Value, max: u32) -> Option<u32> {
    let number = whole(value, 0.0, f64::from(max))?;
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let integer = number as u32;
    Some(integer)
}

/// `on` → `true`, `off` → `false`, anything else → `None`.
fn on_off(state: &str) -> Option<bool> {
    match state {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------
// Text: the state string as it is
// ---------------------------------------------------------------------------------------

/// The state as text: for [`GenericEntity`](crate::entity::GenericEntity), a bare
/// [`EntityId`], and the domains without a richer view (`input_text`, `weather`, …).
#[derive(Debug, Clone)]
pub struct TextState {
    raw: Arc<RawState>,
}

impl TextState {
    /// The state string.
    #[must_use]
    pub fn state(&self) -> &str {
        &self.raw.state
    }
}

typed_state!(TextState, raw => Some(Self { raw: Arc::clone(raw) }));

// ---------------------------------------------------------------------------------------
// Button, scene, event: the state is the time something last happened
// ---------------------------------------------------------------------------------------

/// The state of a `button` or an `input_button`: when it was last pressed.
///
/// A button that has never been pressed has the state `unknown`, and so reads as
/// [`Reading::Unknown`] like every entity without a value. With `reading` from the cache,
/// `reading.value().and_then(|button| button.last_pressed())` is the time of the last
/// press if there was one.
#[derive(Debug, Clone)]
pub struct ButtonState {
    at: Option<Timestamp>,
    raw: Arc<RawState>,
}

impl ButtonState {
    /// When the button was last pressed. `None` if the state is not a point in time.
    #[must_use]
    pub fn last_pressed(&self) -> Option<Timestamp> {
        self.at
    }
}

typed_state!(ButtonState, raw => Some(Self { at: raw.state.parse().ok(), raw: Arc::clone(raw) }));

/// The state of a scene: when it was last activated.
///
/// A scene that has never been activated has the state `unknown`, and so reads as
/// [`Reading::Unknown`].
#[derive(Debug, Clone)]
pub struct SceneState {
    at: Option<Timestamp>,
    raw: Arc<RawState>,
}

impl SceneState {
    /// When the scene was last activated. `None` if the state is not a point in time.
    #[must_use]
    pub fn last_activated(&self) -> Option<Timestamp> {
        self.at
    }
}

typed_state!(SceneState, raw => Some(Self { at: raw.state.parse().ok(), raw: Arc::clone(raw) }));

/// The state of an `event` entity (a button on a remote, a doorbell): when it last fired,
/// and with which type.
///
/// An event entity that has never fired has the state `unknown`, and so reads as
/// [`Reading::Unknown`].
///
/// The state only says when the *last* event was. To act on every event, follow the entity
/// and look at each change: two presses of the same kind differ in the time.
#[derive(Debug, Clone)]
pub struct EventState {
    at: Option<Timestamp>,
    raw: Arc<RawState>,
}

impl EventState {
    /// When the entity last fired. `None` if the state is not a point in time.
    #[must_use]
    pub fn last_event(&self) -> Option<Timestamp> {
        self.at
    }

    /// The type of the last event, such as `initial_press` (the `event_type` attribute).
    #[must_use]
    pub fn event_type(&self) -> Option<&str> {
        self.raw.attr_str("event_type")
    }

    /// The event types the entity can fire. Empty if the attribute is absent or not a list
    /// of strings.
    #[must_use]
    pub fn event_types(&self) -> Vec<&str> {
        self.raw.attr_strs("event_types")
    }
}

typed_state!(EventState, raw => Some(Self { at: raw.state.parse().ok(), raw: Arc::clone(raw) }));

// ---------------------------------------------------------------------------------------
// On/off
// ---------------------------------------------------------------------------------------

/// The state of an on/off entity: `switch`, `input_boolean`, `binary_sensor`, `remote`,
/// `automation` (on: enabled), `script` (on: running), `update` (on: an update is
/// available).
///
/// A state other than `on` and `off` reads as [`Reading::Malformed`].
#[derive(Debug, Clone)]
pub struct OnOffState {
    on: bool,
    raw: Arc<RawState>,
}

impl OnOffState {
    /// Whether the state is `on`.
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Whether the state is `off`.
    #[must_use]
    pub fn is_off(&self) -> bool {
        !self.on
    }

    /// The device class, which says what "on" means for a binary sensor (`motion`, `door`,
    /// `moisture`, …) and what kind of switch or update this is.
    #[must_use]
    pub fn device_class(&self) -> Option<&str> {
        self.raw.attr_str("device_class")
    }
}

typed_state!(OnOffState, raw => Some(Self { on: on_off(&raw.state)?, raw: Arc::clone(raw) }));

/// The state of a fan. A state other than `on` and `off` reads as [`Reading::Malformed`].
#[derive(Debug, Clone)]
pub struct FanState {
    on: bool,
    raw: Arc<RawState>,
}

impl FanState {
    /// Whether the fan is on.
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Whether the fan is off.
    #[must_use]
    pub fn is_off(&self) -> bool {
        !self.on
    }

    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> FanFeatures {
        self.raw.features()
    }

    /// The speed in percent, 0–100.
    #[must_use]
    pub fn percentage(&self) -> Option<u8> {
        self.raw.attr_u8("percentage", 100)
    }

    /// The preset mode, if one is active.
    #[must_use]
    pub fn preset_mode(&self) -> Option<&str> {
        self.raw.attr_str("preset_mode")
    }
}

typed_state!(FanState, raw => Some(Self { on: on_off(&raw.state)?, raw: Arc::clone(raw) }));

// ---------------------------------------------------------------------------------------
// Light
// ---------------------------------------------------------------------------------------

text_enum! {
    /// How a light produces its colour: Home Assistant's colour modes.
    ColorMode {
        OnOff = "onoff",
        Brightness = "brightness",
        ColorTemp = "color_temp",
        Hs = "hs",
        Xy = "xy",
        Rgb = "rgb",
        Rgbw = "rgbw",
        Rgbww = "rgbww",
        White = "white",
        Unknown = "unknown",
    }
}

/// The state of a light. A state other than `on` and `off` reads as
/// [`Reading::Malformed`].
///
/// Home Assistant reports brightness and colour only while the light is on.
#[derive(Debug, Clone)]
pub struct LightState {
    on: bool,
    raw: Arc<RawState>,
}

impl LightState {
    /// Whether the light is on.
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Whether the light is off.
    #[must_use]
    pub fn is_off(&self) -> bool {
        !self.on
    }

    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> LightFeatures {
        self.raw.features()
    }

    /// The brightness, 0–255.
    #[must_use]
    pub fn brightness(&self) -> Option<u8> {
        self.raw.attr_u8("brightness", 255)
    }

    /// The brightness in percent, rounded to a whole number. A brightness above zero is
    /// never rounded down to 0 %.
    #[must_use]
    pub fn brightness_percent(&self) -> Option<u8> {
        let brightness = u32::from(self.brightness()?);
        let percent = (brightness * 100 + 127) / 255;
        u8::try_from(if brightness > 0 { percent.max(1) } else { 0 }).ok()
    }

    /// The colour temperature in kelvin.
    #[must_use]
    pub fn color_temp_kelvin(&self) -> Option<u32> {
        self.raw.attr_u32("color_temp_kelvin", u32::MAX)
    }

    /// The colour mode the light is in.
    #[must_use]
    pub fn color_mode(&self) -> Option<ColorMode> {
        self.raw.attr_str("color_mode").map(ColorMode::from_text)
    }

    /// The colour modes the light supports. Empty if the attribute is absent or not a list
    /// of strings.
    #[must_use]
    pub fn supported_color_modes(&self) -> Vec<ColorMode> {
        let modes = self.raw.attr_strs("supported_color_modes");
        modes.into_iter().map(ColorMode::from_text).collect()
    }

    /// Whether `mode` is one of the [supported colour modes](Self::supported_color_modes).
    #[must_use]
    pub fn supports_color_mode(&self, mode: &ColorMode) -> bool {
        let modes = self.raw.attr_strs("supported_color_modes");
        modes.contains(&mode.as_str())
    }

    /// Whether the brightness can be set: a supported colour mode other than `onoff` and
    /// `unknown` (Home Assistant's `brightness_supported`).
    #[must_use]
    pub fn supports_brightness(&self) -> bool {
        self.supported_color_modes().iter().any(|mode| {
            !matches!(
                mode,
                ColorMode::OnOff | ColorMode::Unknown | ColorMode::Other(_)
            )
        })
    }

    /// Whether a colour can be set: `hs`, `xy`, `rgb`, `rgbw` or `rgbww` is supported (Home
    /// Assistant's `color_supported`).
    #[must_use]
    pub fn supports_color(&self) -> bool {
        self.supported_color_modes().iter().any(|mode| {
            matches!(
                mode,
                ColorMode::Hs | ColorMode::Xy | ColorMode::Rgb | ColorMode::Rgbw | ColorMode::Rgbww
            )
        })
    }

    /// Whether the colour temperature is a mode of its own: `color_temp` is supported (Home
    /// Assistant's `color_temp_supported`). A light with a colour mode takes a colour
    /// temperature as well, and Home Assistant turns it into a colour.
    #[must_use]
    pub fn supports_color_temp(&self) -> bool {
        self.supports_color_mode(&ColorMode::ColorTemp)
    }

    /// The colour as red, green and blue, each 0–255.
    #[must_use]
    pub fn rgb(&self) -> Option<(u8, u8, u8)> {
        let channels = self.raw.attributes.get("rgb_color")?.as_array()?;
        let [red, green, blue] = channels.as_slice() else {
            return None;
        };
        let channel = |value| whole_u8(value, 255);
        Some((channel(red)?, channel(green)?, channel(blue)?))
    }

    /// The colour as hue (0–360 degrees) and saturation (0–100 %).
    #[must_use]
    pub fn hs(&self) -> Option<(f64, f64)> {
        self.raw.attr("hs_color")
    }

    /// The colour as CIE 1931 x and y.
    #[must_use]
    pub fn xy(&self) -> Option<(f64, f64)> {
        self.raw.attr("xy_color")
    }

    /// The active effect.
    #[must_use]
    pub fn effect(&self) -> Option<&str> {
        self.raw.attr_str("effect")
    }

    /// The members of a light group, from its `entity_id` attribute. `None` for a light
    /// that is not a group, and if any element of the list is not an entity id.
    ///
    /// Home Assistant drops the attribute while the group itself is unavailable (the group
    /// then has no value to ask at all), and brings it back with the group. Code that needs
    /// the members whatever the group's state should take them while the group is available
    /// and keep them.
    ///
    /// It is also `None` when a member is an id that [`EntityId::parse`] refuses (see
    /// [`InvalidEntityId::TooMany`](crate::entity::InvalidEntityId::TooMany)).
    #[must_use]
    pub fn members(&self) -> Option<Vec<EntityId>> {
        let members = self.raw.attributes.get("entity_id")?.as_array()?;
        members
            .iter()
            .map(|member| EntityId::parse(member.as_str()?).ok())
            .collect()
    }
}

typed_state!(LightState, raw => Some(Self { on: on_off(&raw.state)?, raw: Arc::clone(raw) }));

// ---------------------------------------------------------------------------------------
// Sensor
// ---------------------------------------------------------------------------------------

/// A type a sensor's state string can be read as: the `T` of
/// [`Sensor<T>`](crate::entity::Sensor).
pub trait SensorValue: Sized + Send + Sync + 'static {
    /// Reads the state string. `None` if it is not a value of this type.
    fn parse_state(state: &str) -> Option<Self>;
}

impl SensorValue for String {
    /// Every state is text.
    fn parse_state(state: &str) -> Option<Self> {
        Some(state.to_owned())
    }
}

impl SensorValue for f64 {
    /// A finite decimal number.
    fn parse_state(state: &str) -> Option<Self> {
        state.parse().ok().filter(|number: &f64| number.is_finite())
    }
}

impl SensorValue for i64 {
    /// A whole number. `21.0` is not one.
    fn parse_state(state: &str) -> Option<Self> {
        state.parse().ok()
    }
}

impl SensorValue for bool {
    /// `on` or `true` (in any letter case), `off` or `false`.
    fn parse_state(state: &str) -> Option<Self> {
        if state.eq_ignore_ascii_case("on") || state.eq_ignore_ascii_case("true") {
            Some(true)
        } else if state.eq_ignore_ascii_case("off") || state.eq_ignore_ascii_case("false") {
            Some(false)
        } else {
            None
        }
    }
}

impl SensorValue for Timestamp {
    /// A point in time as Home Assistant writes it (RFC 3339 with an offset), which is what
    /// a sensor of device class `timestamp` has.
    fn parse_state(state: &str) -> Option<Self> {
        state.parse().ok()
    }
}

/// The state of a sensor, read as a `T`.
///
/// A state that is not a `T` (a `Sensor<f64>` that says `n/a`) reads as
/// [`Reading::Malformed`]: like `unknown` there is no value, and it can be told apart.
#[derive(Debug, Clone)]
pub struct SensorState<T> {
    value: T,
    raw: Arc<RawState>,
}

impl<T> SensorState<T> {
    /// The value.
    #[must_use]
    pub fn value(&self) -> &T {
        &self.value
    }

    /// The value, by value.
    #[must_use]
    pub fn into_value(self) -> T {
        self.value
    }

    /// The unit of measurement, such as `°C`.
    #[must_use]
    pub fn unit(&self) -> Option<&str> {
        self.raw.attr_str("unit_of_measurement")
    }

    /// The device class, such as `temperature`.
    #[must_use]
    pub fn device_class(&self) -> Option<&str> {
        self.raw.attr_str("device_class")
    }

    /// The state class, such as `measurement`.
    #[must_use]
    pub fn state_class(&self) -> Option<&str> {
        self.raw.attr_str("state_class")
    }

    /// The whole state as Home Assistant reported it: every attribute, the times and the
    /// context.
    #[must_use]
    pub fn raw(&self) -> &Arc<RawState> {
        &self.raw
    }

    /// Reads any attribute as an `A`. `None` if it is absent, `null`, or not an `A`.
    #[must_use]
    pub fn attr<A: DeserializeOwned>(&self, key: &str) -> Option<A> {
        self.raw.attr(key)
    }
}

impl<T: SensorValue> TypedState for SensorState<T> {
    fn decode(raw: &Arc<RawState>) -> Option<Self> {
        Some(Self {
            value: T::parse_state(&raw.state)?,
            raw: Arc::clone(raw),
        })
    }

    fn raw(&self) -> &Arc<RawState> {
        &self.raw
    }
}

// ---------------------------------------------------------------------------------------
// Climate
// ---------------------------------------------------------------------------------------

text_enum! {
    /// What a climate entity is set to do: its state.
    HvacMode {
        Off = "off",
        Heat = "heat",
        Cool = "cool",
        HeatCool = "heat_cool",
        Auto = "auto",
        Dry = "dry",
        FanOnly = "fan_only",
    }
}

text_enum! {
    /// What a climate entity is doing right now: its `hvac_action` attribute.
    HvacAction {
        Off = "off",
        Preheating = "preheating",
        Heating = "heating",
        Cooling = "cooling",
        Drying = "drying",
        Idle = "idle",
        Fan = "fan",
        Defrosting = "defrosting",
    }
}

/// The state of a thermostat or air conditioner.
#[derive(Debug, Clone)]
pub struct ClimateState {
    hvac_mode: HvacMode,
    raw: Arc<RawState>,
}

impl ClimateState {
    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> ClimateFeatures {
        self.raw.features()
    }

    /// The mode it is set to.
    #[must_use]
    pub fn hvac_mode(&self) -> &HvacMode {
        &self.hvac_mode
    }

    /// What it is doing right now, if it says.
    #[must_use]
    pub fn hvac_action(&self) -> Option<HvacAction> {
        self.raw.attr_str("hvac_action").map(HvacAction::from_text)
    }

    /// The measured temperature.
    #[must_use]
    pub fn current_temperature(&self) -> Option<f64> {
        self.raw.attr_f64("current_temperature")
    }

    /// The temperature it is set to (the `temperature` attribute).
    #[must_use]
    pub fn target_temperature(&self) -> Option<f64> {
        self.raw.attr_f64("temperature")
    }

    /// The preset mode, if one is active.
    #[must_use]
    pub fn preset_mode(&self) -> Option<&str> {
        self.raw.attr_str("preset_mode")
    }
}

typed_state!(ClimateState, raw => Some(Self {
    hvac_mode: HvacMode::from_text(&raw.state),
    raw: Arc::clone(raw),
}));

// ---------------------------------------------------------------------------------------
// Media player
// ---------------------------------------------------------------------------------------

text_enum! {
    /// What a media player is doing: its state.
    MediaStatus {
        Off = "off",
        On = "on",
        Idle = "idle",
        Playing = "playing",
        Paused = "paused",
        Standby = "standby",
        Buffering = "buffering",
    }
}

/// The state of a media player.
#[derive(Debug, Clone)]
pub struct MediaPlayerState {
    status: MediaStatus,
    raw: Arc<RawState>,
}

impl MediaPlayerState {
    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> MediaPlayerFeatures {
        self.raw.features()
    }

    /// What the player is doing.
    #[must_use]
    pub fn status(&self) -> &MediaStatus {
        &self.status
    }

    /// Whether the player is playing.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.status == MediaStatus::Playing
    }

    /// Whether the player is off.
    #[must_use]
    pub fn is_off(&self) -> bool {
        self.status == MediaStatus::Off
    }

    /// The selected source (input).
    #[must_use]
    pub fn source(&self) -> Option<&str> {
        self.raw.attr_str("source")
    }

    /// The volume, 0.0–1.0 (the `volume_level` attribute).
    #[must_use]
    pub fn volume(&self) -> Option<f64> {
        self.raw.attr_f64("volume_level")
    }

    /// Whether the player is muted (the `is_volume_muted` attribute).
    #[must_use]
    pub fn is_muted(&self) -> Option<bool> {
        self.raw.attr("is_volume_muted")
    }

    /// The title of what is playing.
    #[must_use]
    pub fn media_title(&self) -> Option<&str> {
        self.raw.attr_str("media_title")
    }
}

typed_state!(MediaPlayerState, raw => Some(Self {
    status: MediaStatus::from_text(&raw.state),
    raw: Arc::clone(raw),
}));

// ---------------------------------------------------------------------------------------
// Select, number
// ---------------------------------------------------------------------------------------

/// The state of a `select` or an `input_select`: the chosen option.
#[derive(Debug, Clone)]
pub struct SelectState {
    raw: Arc<RawState>,
}

impl SelectState {
    /// The chosen option.
    #[must_use]
    pub fn option(&self) -> &str {
        &self.raw.state
    }

    /// The options there are. Empty if the attribute is absent or not a list of strings.
    #[must_use]
    pub fn options(&self) -> Vec<&str> {
        self.raw.attr_strs("options")
    }
}

typed_state!(SelectState, raw => Some(Self { raw: Arc::clone(raw) }));

/// The state of a `number` or an `input_number`.
///
/// A state that is not a finite number reads as [`Reading::Malformed`].
#[derive(Debug, Clone)]
pub struct NumberState {
    value: f64,
    raw: Arc<RawState>,
}

impl NumberState {
    /// The value.
    #[must_use]
    pub fn value(&self) -> f64 {
        self.value
    }

    /// The smallest value it accepts.
    #[must_use]
    pub fn min(&self) -> Option<f64> {
        self.raw.attr_f64("min")
    }

    /// The largest value it accepts.
    #[must_use]
    pub fn max(&self) -> Option<f64> {
        self.raw.attr_f64("max")
    }

    /// The step between the values it accepts.
    #[must_use]
    pub fn step(&self) -> Option<f64> {
        self.raw.attr_f64("step")
    }

    /// The unit of measurement.
    #[must_use]
    pub fn unit(&self) -> Option<&str> {
        self.raw.attr_str("unit_of_measurement")
    }
}

typed_state!(NumberState, raw => Some(Self {
    value: f64::parse_state(&raw.state)?,
    raw: Arc::clone(raw),
}));

// ---------------------------------------------------------------------------------------
// Presence
// ---------------------------------------------------------------------------------------

/// The state of a `person` or a `device_tracker`: where they are.
#[derive(Debug, Clone)]
pub struct PresenceState {
    raw: Arc<RawState>,
}

impl PresenceState {
    /// `home`, `not_home`, or the name of the zone they are in.
    #[must_use]
    pub fn location(&self) -> &str {
        &self.raw.state
    }

    /// Whether they are home.
    #[must_use]
    pub fn is_home(&self) -> bool {
        self.raw.state == "home"
    }

    /// Whether they are away and in no zone (`not_home`).
    #[must_use]
    pub fn is_not_home(&self) -> bool {
        self.raw.state == "not_home"
    }

    /// The zones they are in (the attribute `in_zones`), such as `zone.home`: all of them
    /// when zones overlap, passive ones included. From Home Assistant 2026.5; empty before.
    #[must_use]
    pub fn in_zones(&self) -> Vec<&str> {
        self.raw.attr_strs("in_zones")
    }

    /// Whether they are in `zone`, by [`in_zones`](Self::in_zones). Always false before
    /// Home Assistant 2026.5.
    #[must_use]
    pub fn is_in_zone(&self, zone: Zone) -> bool {
        self.in_zones().contains(&zone.id().as_str())
    }
}

typed_state!(PresenceState, raw => Some(Self { raw: Arc::clone(raw) }));

// ---------------------------------------------------------------------------------------
// Cover, lock, vacuum
// ---------------------------------------------------------------------------------------

text_enum! {
    /// What a cover is doing: its state.
    CoverStatus {
        Open = "open",
        Closed = "closed",
        Opening = "opening",
        Closing = "closing",
    }
}

/// The state of a cover.
#[derive(Debug, Clone)]
pub struct CoverState {
    status: CoverStatus,
    raw: Arc<RawState>,
}

impl CoverState {
    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> CoverFeatures {
        self.raw.features()
    }

    /// What the cover is doing.
    #[must_use]
    pub fn status(&self) -> &CoverStatus {
        &self.status
    }

    /// Whether the cover is open (not: opening).
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.status == CoverStatus::Open
    }

    /// Whether the cover is closed (not: closing).
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.status == CoverStatus::Closed
    }

    /// How far open it is, 0 (closed) to 100 (open): the `current_position` attribute.
    #[must_use]
    pub fn position(&self) -> Option<u8> {
        self.raw.attr_u8("current_position", 100)
    }
}

typed_state!(CoverState, raw => Some(Self {
    status: CoverStatus::from_text(&raw.state),
    raw: Arc::clone(raw),
}));

text_enum! {
    /// What a lock is doing: its state.
    LockStatus {
        Locked = "locked",
        Unlocked = "unlocked",
        Locking = "locking",
        Unlocking = "unlocking",
        Jammed = "jammed",
        Open = "open",
        Opening = "opening",
    }
}

/// The state of a lock.
#[derive(Debug, Clone)]
pub struct LockState {
    status: LockStatus,
    raw: Arc<RawState>,
}

impl LockState {
    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> LockFeatures {
        self.raw.features()
    }

    /// What the lock is doing.
    #[must_use]
    pub fn status(&self) -> &LockStatus {
        &self.status
    }

    /// Whether the lock is locked. Everything else, `jammed` included, is not.
    #[must_use]
    pub fn is_locked(&self) -> bool {
        self.status == LockStatus::Locked
    }

    /// Whether the lock is unlocked (not: unlocking, open or jammed).
    #[must_use]
    pub fn is_unlocked(&self) -> bool {
        self.status == LockStatus::Unlocked
    }
}

typed_state!(LockState, raw => Some(Self {
    status: LockStatus::from_text(&raw.state),
    raw: Arc::clone(raw),
}));

text_enum! {
    /// What a vacuum is doing: its state.
    VacuumStatus {
        Cleaning = "cleaning",
        Docked = "docked",
        Idle = "idle",
        Paused = "paused",
        Returning = "returning",
        Error = "error",
    }
}

/// The state of a robot vacuum.
#[derive(Debug, Clone)]
pub struct VacuumState {
    status: VacuumStatus,
    raw: Arc<RawState>,
}

impl VacuumState {
    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> VacuumFeatures {
        self.raw.features()
    }

    /// What the vacuum is doing.
    #[must_use]
    pub fn status(&self) -> &VacuumStatus {
        &self.status
    }

    /// Whether the vacuum is cleaning.
    #[must_use]
    pub fn is_cleaning(&self) -> bool {
        self.status == VacuumStatus::Cleaning
    }

    /// Whether the vacuum is in its dock.
    #[must_use]
    pub fn is_docked(&self) -> bool {
        self.status == VacuumStatus::Docked
    }

    /// The fan speed setting.
    #[must_use]
    pub fn fan_speed(&self) -> Option<&str> {
        self.raw.attr_str("fan_speed")
    }
}

typed_state!(VacuumState, raw => Some(Self {
    status: VacuumStatus::from_text(&raw.state),
    raw: Arc::clone(raw),
}));

// ---------------------------------------------------------------------------------------
// Alarm control panel, water heater, humidifier, lawn mower
// ---------------------------------------------------------------------------------------

text_enum! {
    /// What an alarm control panel is doing: its state.
    AlarmControlPanelStatus {
        Disarmed = "disarmed",
        ArmedHome = "armed_home",
        ArmedAway = "armed_away",
        ArmedNight = "armed_night",
        ArmedVacation = "armed_vacation",
        ArmedCustomBypass = "armed_custom_bypass",
        Pending = "pending",
        Arming = "arming",
        Disarming = "disarming",
        Triggered = "triggered",
    }
}

text_enum! {
    /// The code an alarm control panel asks for: its `code_format` attribute.
    AlarmCodeFormat {
        Number = "number",
        Text = "text",
    }
}

/// The state of an alarm control panel.
#[derive(Debug, Clone)]
pub struct AlarmControlPanelState {
    status: AlarmControlPanelStatus,
    raw: Arc<RawState>,
}

impl AlarmControlPanelState {
    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> AlarmControlPanelFeatures {
        self.raw.features()
    }

    /// What the panel is doing.
    #[must_use]
    pub fn status(&self) -> &AlarmControlPanelStatus {
        &self.status
    }

    /// Whether it is armed in any of the five ways (not: arming or pending).
    #[must_use]
    pub fn is_armed(&self) -> bool {
        matches!(
            self.status,
            AlarmControlPanelStatus::ArmedHome
                | AlarmControlPanelStatus::ArmedAway
                | AlarmControlPanelStatus::ArmedNight
                | AlarmControlPanelStatus::ArmedVacation
                | AlarmControlPanelStatus::ArmedCustomBypass
        )
    }

    /// Whether it is armed with someone home.
    #[must_use]
    pub fn is_armed_home(&self) -> bool {
        self.status == AlarmControlPanelStatus::ArmedHome
    }

    /// Whether it is armed with nobody home.
    #[must_use]
    pub fn is_armed_away(&self) -> bool {
        self.status == AlarmControlPanelStatus::ArmedAway
    }

    /// Whether it is armed for the night.
    #[must_use]
    pub fn is_armed_night(&self) -> bool {
        self.status == AlarmControlPanelStatus::ArmedNight
    }

    /// Whether it is armed for a holiday.
    #[must_use]
    pub fn is_armed_vacation(&self) -> bool {
        self.status == AlarmControlPanelStatus::ArmedVacation
    }

    /// Whether it is armed with some zones left out.
    #[must_use]
    pub fn is_armed_custom_bypass(&self) -> bool {
        self.status == AlarmControlPanelStatus::ArmedCustomBypass
    }

    /// Whether it is disarmed (not: disarming).
    #[must_use]
    pub fn is_disarmed(&self) -> bool {
        self.status == AlarmControlPanelStatus::Disarmed
    }

    /// Whether the alarm has gone off.
    #[must_use]
    pub fn is_triggered(&self) -> bool {
        self.status == AlarmControlPanelStatus::Triggered
    }

    /// The code it asks for, if any: the `code_format` attribute.
    #[must_use]
    pub fn code_format(&self) -> Option<AlarmCodeFormat> {
        self.raw
            .attr_str("code_format")
            .map(AlarmCodeFormat::from_text)
    }

    /// Whether arming needs the code: the `code_arm_required` attribute.
    #[must_use]
    pub fn code_arm_required(&self) -> Option<bool> {
        self.raw.attr("code_arm_required")
    }

    /// Who or what changed it last, as the integration says: the `changed_by` attribute.
    #[must_use]
    pub fn changed_by(&self) -> Option<&str> {
        self.raw.attr_str("changed_by")
    }
}

typed_state!(AlarmControlPanelState, raw => Some(Self {
    status: AlarmControlPanelStatus::from_text(&raw.state),
    raw: Arc::clone(raw),
}));

text_enum! {
    /// The operation mode of a water heater, which is its state; `off` when it is off.
    WaterHeaterMode {
        Eco = "eco",
        Electric = "electric",
        Performance = "performance",
        HighDemand = "high_demand",
        HeatPump = "heat_pump",
        Gas = "gas",
        Off = "off",
    }
}

/// The state of a water heater.
#[derive(Debug, Clone)]
pub struct WaterHeaterState {
    mode: WaterHeaterMode,
    raw: Arc<RawState>,
}

impl WaterHeaterState {
    /// What it can be set to: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> WaterHeaterFeatures {
        self.raw.features()
    }

    /// The operation mode: the state.
    #[must_use]
    pub fn mode(&self) -> &WaterHeaterMode {
        &self.mode
    }

    /// Whether it is on: any state but `off`.
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.mode != WaterHeaterMode::Off
    }

    /// Whether it is off.
    #[must_use]
    pub fn is_off(&self) -> bool {
        self.mode == WaterHeaterMode::Off
    }

    /// The measured temperature of the water.
    #[must_use]
    pub fn current_temperature(&self) -> Option<f64> {
        self.raw.attr_f64("current_temperature")
    }

    /// The temperature it is set to (the `temperature` attribute).
    #[must_use]
    pub fn target_temperature(&self) -> Option<f64> {
        self.raw.attr_f64("temperature")
    }

    /// The upper end of the range it is set to, for one that keeps a range.
    #[must_use]
    pub fn target_temperature_high(&self) -> Option<f64> {
        self.raw.attr_f64("target_temp_high")
    }

    /// The lower end of the range it is set to, for one that keeps a range.
    #[must_use]
    pub fn target_temperature_low(&self) -> Option<f64> {
        self.raw.attr_f64("target_temp_low")
    }

    /// The lowest temperature it can be set to.
    #[must_use]
    pub fn min_temperature(&self) -> Option<f64> {
        self.raw.attr_f64("min_temp")
    }

    /// The highest temperature it can be set to.
    #[must_use]
    pub fn max_temperature(&self) -> Option<f64> {
        self.raw.attr_f64("max_temp")
    }

    /// The modes it can be set to: the `operation_list` attribute. Empty if it has none.
    #[must_use]
    pub fn modes(&self) -> Vec<WaterHeaterMode> {
        self.raw
            .attr_strs("operation_list")
            .into_iter()
            .map(WaterHeaterMode::from_text)
            .collect()
    }

    /// Whether away mode is on: the `away_mode` attribute, `on` or `off`.
    #[must_use]
    pub fn away_mode(&self) -> Option<bool> {
        on_off(self.raw.attr_str("away_mode")?)
    }
}

typed_state!(WaterHeaterState, raw => Some(Self {
    mode: WaterHeaterMode::from_text(&raw.state),
    raw: Arc::clone(raw),
}));

text_enum! {
    /// What a humidifier is doing right now: its `action` attribute.
    HumidifierAction {
        Humidifying = "humidifying",
        Drying = "drying",
        Idle = "idle",
        Off = "off",
    }
}

/// The state of a humidifier or dehumidifier: on or off. A state other than `on` and `off`
/// reads as [`Reading::Malformed`].
#[derive(Debug, Clone)]
pub struct HumidifierState {
    on: bool,
    raw: Arc<RawState>,
}

impl HumidifierState {
    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> HumidifierFeatures {
        self.raw.features()
    }

    /// Whether it is on.
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Whether it is off.
    #[must_use]
    pub fn is_off(&self) -> bool {
        !self.on
    }

    /// What it is doing right now, if it says.
    #[must_use]
    pub fn action(&self) -> Option<HumidifierAction> {
        self.raw.attr_str("action").map(HumidifierAction::from_text)
    }

    /// Whether it is adding moisture right now.
    #[must_use]
    pub fn is_humidifying(&self) -> bool {
        self.action() == Some(HumidifierAction::Humidifying)
    }

    /// Whether it is removing moisture right now.
    #[must_use]
    pub fn is_drying(&self) -> bool {
        self.action() == Some(HumidifierAction::Drying)
    }

    /// The humidity it is set to, in percent (the `humidity` attribute).
    #[must_use]
    pub fn target_humidity(&self) -> Option<f64> {
        self.raw.attr_f64("humidity")
    }

    /// The measured humidity, in percent.
    #[must_use]
    pub fn current_humidity(&self) -> Option<f64> {
        self.raw.attr_f64("current_humidity")
    }

    /// The lowest humidity it can be set to, in percent.
    #[must_use]
    pub fn min_humidity(&self) -> Option<f64> {
        self.raw.attr_f64("min_humidity")
    }

    /// The highest humidity it can be set to, in percent.
    #[must_use]
    pub fn max_humidity(&self) -> Option<f64> {
        self.raw.attr_f64("max_humidity")
    }

    /// The mode, for one that has modes.
    #[must_use]
    pub fn mode(&self) -> Option<&str> {
        self.raw.attr_str("mode")
    }

    /// The modes it can be set to: the `available_modes` attribute. Empty if it has none.
    #[must_use]
    pub fn available_modes(&self) -> Vec<&str> {
        self.raw.attr_strs("available_modes")
    }

    /// Whether it removes moisture: the device class `dehumidifier`. A humidifier is
    /// Home Assistant's default.
    #[must_use]
    pub fn is_dehumidifier(&self) -> bool {
        self.raw.attr_str("device_class") == Some("dehumidifier")
    }
}

typed_state!(HumidifierState, raw => Some(Self {
    on: on_off(&raw.state)?,
    raw: Arc::clone(raw),
}));

text_enum! {
    /// What a lawn mower is doing: its state.
    LawnMowerActivity {
        Mowing = "mowing",
        Paused = "paused",
        Docked = "docked",
        Returning = "returning",
        Idle = "idle",
        Error = "error",
    }
}

/// The state of a lawn mower.
#[derive(Debug, Clone)]
pub struct LawnMowerState {
    activity: LawnMowerActivity,
    raw: Arc<RawState>,
}

impl LawnMowerState {
    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> LawnMowerFeatures {
        self.raw.features()
    }

    /// What the mower is doing.
    #[must_use]
    pub fn activity(&self) -> &LawnMowerActivity {
        &self.activity
    }

    /// Whether it is mowing.
    #[must_use]
    pub fn is_mowing(&self) -> bool {
        self.activity == LawnMowerActivity::Mowing
    }

    /// Whether it is paused.
    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.activity == LawnMowerActivity::Paused
    }

    /// Whether it is in its dock.
    #[must_use]
    pub fn is_docked(&self) -> bool {
        self.activity == LawnMowerActivity::Docked
    }

    /// Whether it is on its way back to the dock.
    #[must_use]
    pub fn is_returning(&self) -> bool {
        self.activity == LawnMowerActivity::Returning
    }

    /// Whether it stands still, not docked.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.activity == LawnMowerActivity::Idle
    }

    /// Whether it is stuck or failing (Home Assistant's condition `is_encountering_an_error`).
    #[must_use]
    pub fn is_error(&self) -> bool {
        self.activity == LawnMowerActivity::Error
    }
}

typed_state!(LawnMowerState, raw => Some(Self {
    activity: LawnMowerActivity::from_text(&raw.state),
    raw: Arc::clone(raw),
}));

// ---------------------------------------------------------------------------------------
// Sun, timer
// ---------------------------------------------------------------------------------------

/// The state of the sun. A state other than `above_horizon` and `below_horizon` reads as
/// [`Reading::Malformed`].
#[derive(Debug, Clone)]
pub struct SunState {
    above_horizon: bool,
    raw: Arc<RawState>,
}

impl SunState {
    /// Whether the sun is up.
    #[must_use]
    pub fn is_above_horizon(&self) -> bool {
        self.above_horizon
    }

    /// Whether the sun is down.
    #[must_use]
    pub fn is_below_horizon(&self) -> bool {
        !self.above_horizon
    }

    /// The height of the sun above the horizon in degrees; negative when it is down.
    #[must_use]
    pub fn elevation(&self) -> Option<f64> {
        self.raw.attr_f64("elevation")
    }

    /// The compass direction of the sun in degrees.
    #[must_use]
    pub fn azimuth(&self) -> Option<f64> {
        self.raw.attr_f64("azimuth")
    }

    /// Whether the sun is rising (between its lowest and its highest point).
    #[must_use]
    pub fn is_rising(&self) -> Option<bool> {
        self.raw.attr("rising")
    }

    /// The next sunrise.
    #[must_use]
    pub fn next_rising(&self) -> Option<Timestamp> {
        self.raw.attr_time("next_rising")
    }

    /// The next sunset.
    #[must_use]
    pub fn next_setting(&self) -> Option<Timestamp> {
        self.raw.attr_time("next_setting")
    }

    /// The next dawn.
    #[must_use]
    pub fn next_dawn(&self) -> Option<Timestamp> {
        self.raw.attr_time("next_dawn")
    }

    /// The next dusk.
    #[must_use]
    pub fn next_dusk(&self) -> Option<Timestamp> {
        self.raw.attr_time("next_dusk")
    }
}

typed_state!(SunState, raw => {
    let above_horizon = match raw.state.as_str() {
        "above_horizon" => true,
        "below_horizon" => false,
        _ => return None,
    };
    Some(Self { above_horizon, raw: Arc::clone(raw) })
});

text_enum! {
    /// What a timer is doing: its state.
    TimerStatus {
        Idle = "idle",
        Active = "active",
        Paused = "paused",
    }
}

/// The state of a timer helper.
#[derive(Debug, Clone)]
pub struct TimerState {
    status: TimerStatus,
    raw: Arc<RawState>,
}

impl TimerState {
    /// What the timer is doing.
    #[must_use]
    pub fn status(&self) -> &TimerStatus {
        &self.status
    }

    /// Whether the timer is running.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.status == TimerStatus::Active
    }

    /// Whether the timer is neither running nor paused.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.status == TimerStatus::Idle
    }

    /// When a running timer finishes. `None` while it is idle or paused.
    #[must_use]
    pub fn finishes_at(&self) -> Option<Timestamp> {
        self.raw.attr_time("finishes_at")
    }
}

typed_state!(TimerState, raw => Some(Self {
    status: TimerStatus::from_text(&raw.state),
    raw: Arc::clone(raw),
}));

// ---------------------------------------------------------------------------------------
// Values: date, time, datetime, input_datetime, counter
// ---------------------------------------------------------------------------------------

/// A date as Python's `isoformat` writes it: `2026-12-24`.
fn iso_date(text: &str) -> Option<Date> {
    Date::strptime("%Y-%m-%d", text).ok()
}

/// A time of day as Python's `isoformat` writes it: `07:30:00`, or `07:30:00.250000`.
fn iso_time(text: &str) -> Option<Time> {
    Time::strptime("%H:%M:%S%.f", text).ok()
}

/// The state of a `date` entity: a calendar day.
///
/// A state that is not a date (`2026-12-24`) reads as [`Reading::Malformed`].
#[derive(Debug, Clone)]
pub struct DateState {
    date: Date,
    raw: Arc<RawState>,
}

impl DateState {
    /// The date.
    #[must_use]
    pub fn date(&self) -> Date {
        self.date
    }
}

typed_state!(DateState, raw => Some(Self {
    date: iso_date(&raw.state)?,
    raw: Arc::clone(raw),
}));

/// The state of a `time` entity: a time of day, without a date or a time zone.
///
/// A state that is not a time of day (`07:30:00`) reads as [`Reading::Malformed`].
#[derive(Debug, Clone)]
pub struct TimeState {
    time: Time,
    raw: Arc<RawState>,
}

impl TimeState {
    /// The time of day.
    #[must_use]
    pub fn time(&self) -> Time {
        self.time
    }
}

typed_state!(TimeState, raw => Some(Self {
    time: iso_time(&raw.state)?,
    raw: Arc::clone(raw),
}));

/// The state of a `datetime` entity: a point in time. Home Assistant writes it in UTC
/// (`2026-12-24T18:00:00+00:00`).
///
/// A state that is not a point in time with an offset reads as [`Reading::Malformed`].
#[derive(Debug, Clone)]
pub struct DatetimeState {
    at: Timestamp,
    raw: Arc<RawState>,
}

impl DatetimeState {
    /// The point in time.
    #[must_use]
    pub fn timestamp(&self) -> Timestamp {
        self.at
    }
}

typed_state!(DatetimeState, raw => Some(Self {
    at: raw.state.parse().ok()?,
    raw: Arc::clone(raw),
}));

/// The state of an `input_datetime` helper: a date, a time of day, or both.
///
/// Which of them is how the helper is set up. Home Assistant writes `2026-12-24`, `07:30:00` or `2026-12-24 07:30:00`, in its own
/// time zone and without an offset.
///
/// A state in none of these forms reads as [`Reading::Malformed`].
#[derive(Debug, Clone)]
pub struct InputDatetimeState {
    date: Option<Date>,
    time: Option<Time>,
    raw: Arc<RawState>,
}

impl InputDatetimeState {
    /// Whether the helper has a date.
    #[must_use]
    pub fn has_date(&self) -> bool {
        self.date.is_some()
    }

    /// Whether the helper has a time of day.
    #[must_use]
    pub fn has_time(&self) -> bool {
        self.time.is_some()
    }

    /// The date. `None` for a helper with only a time.
    #[must_use]
    pub fn date(&self) -> Option<Date> {
        self.date
    }

    /// The time of day. `None` for a helper with only a date; a helper with only a date
    /// means midnight.
    #[must_use]
    pub fn time(&self) -> Option<Time> {
        self.time
    }

    /// The date and the time of day, in Home Assistant's time zone. `None` unless the helper
    /// has both.
    #[must_use]
    pub fn datetime(&self) -> Option<DateTime> {
        Some(self.date?.to_datetime(self.time?))
    }

    /// The point in time, from the attribute `timestamp`: for a helper with a date, its
    /// midnight or its time in Home Assistant's time zone. `None` for a helper with only a
    /// time, whose `timestamp` is the seconds since midnight.
    #[must_use]
    pub fn timestamp(&self) -> Option<Timestamp> {
        self.date?;
        let seconds = self.raw.attr_f64("timestamp")?;
        #[expect(clippy::cast_possible_truncation)]
        let micros = (seconds * 1e6).round() as i64;
        Timestamp::from_microsecond(micros).ok()
    }
}

typed_state!(InputDatetimeState, raw => {
    let (date, time) = match raw.state.split_once(' ') {
        Some((date, time)) => (Some(iso_date(date)?), Some(iso_time(time)?)),
        None if raw.state.contains(':') => (None, Some(iso_time(&raw.state)?)),
        None => (Some(iso_date(&raw.state)?), None),
    };
    Some(Self { date, time, raw: Arc::clone(raw) })
});

/// The state of a `counter` helper: a whole number.
///
/// A state that is not a whole number reads as [`Reading::Malformed`].
#[derive(Debug, Clone)]
pub struct CounterState {
    value: i64,
    raw: Arc<RawState>,
}

impl CounterState {
    /// The value.
    #[must_use]
    pub fn value(&self) -> i64 {
        self.value
    }

    /// The value it starts at, and goes back to on `reset`.
    #[must_use]
    pub fn initial(&self) -> Option<i64> {
        self.raw.attr("initial")
    }

    /// How much `increment` and `decrement` change it.
    #[must_use]
    pub fn step(&self) -> Option<i64> {
        self.raw.attr("step")
    }

    /// The smallest value it takes. `None` without a limit.
    #[must_use]
    pub fn minimum(&self) -> Option<i64> {
        self.raw.attr("minimum")
    }

    /// The largest value it takes. `None` without a limit.
    #[must_use]
    pub fn maximum(&self) -> Option<i64> {
        self.raw.attr("maximum")
    }
}

typed_state!(CounterState, raw => Some(Self {
    value: raw.state.parse().ok()?,
    raw: Arc::clone(raw),
}));

// ---------------------------------------------------------------------------------------
// Schedule, zone
// ---------------------------------------------------------------------------------------

/// The state of a `schedule` helper: on inside one of its time blocks.
///
/// A state other than `on` and `off` reads as [`Reading::Malformed`]. The data of the
/// current block, if it has any, are attributes: [`attr`](Self::attr).
#[derive(Debug, Clone)]
pub struct ScheduleState {
    on: bool,
    raw: Arc<RawState>,
}

impl ScheduleState {
    /// Whether a time block of the schedule is on now.
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Whether no time block is on.
    #[must_use]
    pub fn is_off(&self) -> bool {
        !self.on
    }

    /// When the state changes next. `None` for a schedule without blocks.
    #[must_use]
    pub fn next_event(&self) -> Option<Timestamp> {
        self.raw.attr_time("next_event")
    }
}

typed_state!(ScheduleState, raw => Some(Self { on: on_off(&raw.state)?, raw: Arc::clone(raw) }));

/// The state of a zone: how many people (`person` entities) are in it.
///
/// A state that is not a count reads as [`Reading::Malformed`].
#[derive(Debug, Clone)]
pub struct ZoneState {
    occupants: u32,
    raw: Arc<RawState>,
}

impl ZoneState {
    /// How many people are in the zone.
    #[must_use]
    pub fn occupants(&self) -> u32 {
        self.occupants
    }

    /// Whether someone is in the zone.
    #[must_use]
    pub fn is_occupied(&self) -> bool {
        self.occupants > 0
    }

    /// Whether nobody is in the zone.
    #[must_use]
    pub fn is_unoccupied(&self) -> bool {
        self.occupants == 0
    }

    /// The `person` entities in the zone.
    #[must_use]
    pub fn persons(&self) -> Vec<&str> {
        self.raw.attr_strs("persons")
    }

    /// The `device_tracker` entities in the zone. From Home Assistant 2026.10; empty before.
    #[must_use]
    pub fn device_trackers(&self) -> Vec<&str> {
        self.raw.attr_strs("device_trackers")
    }

    /// The latitude of its centre.
    #[must_use]
    pub fn latitude(&self) -> Option<f64> {
        self.raw.attr_f64("latitude")
    }

    /// The longitude of its centre.
    #[must_use]
    pub fn longitude(&self) -> Option<f64> {
        self.raw.attr_f64("longitude")
    }

    /// Its radius in metres.
    #[must_use]
    pub fn radius(&self) -> Option<f64> {
        self.raw.attr_f64("radius")
    }

    /// Whether the zone is passive: used for automations and not as a location.
    #[must_use]
    pub fn is_passive(&self) -> Option<bool> {
        self.raw.attr("passive")
    }
}

typed_state!(ZoneState, raw => Some(Self {
    occupants: raw.state.parse().ok()?,
    raw: Arc::clone(raw),
}));

// ---------------------------------------------------------------------------------------
// Calendar, to-do list
// ---------------------------------------------------------------------------------------

/// The state of a calendar: on while one of its events is going on, with the current or next
/// event as attributes.
///
/// A state other than `on` and `off` reads as [`Reading::Malformed`]. The events of a stretch
/// of time are an answer of Home Assistant's: [`Ha::calendar_events`](crate::Ha::calendar_events).
#[derive(Debug, Clone)]
pub struct CalendarState {
    on: bool,
    raw: Arc<RawState>,
}

impl CalendarState {
    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> CalendarFeatures {
        self.raw.features()
    }

    /// Whether an event is going on now.
    #[must_use]
    pub fn is_event_active(&self) -> bool {
        self.on
    }

    /// What the current or next event is called (the attribute `message`). `None` without an
    /// event.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.raw.attr_str("message")
    }

    /// Whether the current or next event lasts whole days.
    #[must_use]
    pub fn is_all_day(&self) -> Option<bool> {
        self.raw.attr("all_day")
    }

    /// When the current or next event starts, in Home Assistant's time zone; midnight for an
    /// all-day event.
    #[must_use]
    pub fn start_time(&self) -> Option<DateTime> {
        local_time(self.raw.attr_str("start_time")?)
    }

    /// When it ends, in Home Assistant's time zone.
    #[must_use]
    pub fn end_time(&self) -> Option<DateTime> {
        local_time(self.raw.attr_str("end_time")?)
    }

    /// Where it is. `None` when the event has no location (Home Assistant writes an empty
    /// text).
    #[must_use]
    pub fn location(&self) -> Option<&str> {
        self.raw
            .attr_str("location")
            .filter(|text| !text.is_empty())
    }

    /// Its description. `None` when it has none.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.raw
            .attr_str("description")
            .filter(|text| !text.is_empty())
    }
}

/// A date and time as Home Assistant writes the times of a calendar's state:
/// `2026-12-24 18:30:00`.
fn local_time(text: &str) -> Option<DateTime> {
    DateTime::strptime("%Y-%m-%d %H:%M:%S", text).ok()
}

typed_state!(CalendarState, raw => Some(Self { on: on_off(&raw.state)?, raw: Arc::clone(raw) }));

/// The state of a to-do list: how many of its items need doing.
///
/// A state that is not a count reads as [`Reading::Malformed`]. The items themselves are an
/// answer of Home Assistant's: [`Ha::todo_items`](crate::Ha::todo_items).
#[derive(Debug, Clone)]
pub struct TodoState {
    incomplete: u32,
    raw: Arc<RawState>,
}

impl TodoState {
    /// What it can do: the `supported_features` attribute. Empty if it is absent.
    #[must_use]
    pub fn supported_features(&self) -> TodoFeatures {
        self.raw.features()
    }

    /// How many items need doing.
    #[must_use]
    pub fn incomplete(&self) -> u32 {
        self.incomplete
    }

    /// Whether every item is done (or there is none).
    #[must_use]
    pub fn is_all_completed(&self) -> bool {
        self.incomplete == 0
    }
}

typed_state!(TodoState, raw => Some(Self {
    incomplete: raw.state.parse().ok()?,
    raw: Arc::clone(raw),
}));
