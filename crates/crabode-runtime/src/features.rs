//! What an entity can do: its `supported_features`, as a typed set of flags per domain.
//!
//! Home Assistant writes the attribute `supported_features` as a number whose bits are the
//! `*EntityFeature` flags of the entity's domain (`LightEntityFeature`, `CoverEntityFeature`,
//! …). Each domain has a type here ([`LightFeatures`], [`CoverFeatures`], …) with a constant per
//! flag, taken from Home Assistant Core 2026.12.2 (`homeassistant/components/<domain>/const.py`).
//! A flag that an older release does not have yet is never set by it (see the
//! [supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)).
//!
//! A set keeps every bit it was given, also the ones this crate has no name for: a newer Home
//! Assistant can add flags, and they survive reading and writing. They are shown as numbers.
//!
//! ```
//! use crabode::features::{Features, LightFeatures};
//!
//! let features = LightFeatures::from_bits(4 | 32 | 1024);
//! assert!(features.contains(LightFeatures::TRANSITION));
//! assert!(!features.contains(LightFeatures::FLASH));
//! assert_eq!(features.unknown_bits(), 1024);
//! assert_eq!(features.to_string(), "EFFECT | TRANSITION | 1024");
//! assert_eq!(features.bits(), 1060);
//! assert_eq!(LightFeatures::DOMAIN, "light");
//! ```
//!
//! The features of an entity are read from its typed state
//! ([`LightState::supported_features`](crate::state::LightState::supported_features)), or for
//! any handle that [has features](HasFeatures) from the states
//! ([`Ha::supported_features`](crate::Ha::supported_features)). Calls of generated services are
//! checked against them before they are sent: see [`Requirement`](crate::service::Requirement).
//!
//! The flags of one domain are a type of their own, and a handle has the flags of its domain
//! only: a cover's flags are not a light's (E0308), and a sensor has no features to ask for
//! (E0277: `Sensor<f64>` does not implement `HasFeatures`). The twin asks a light:
//!
//! ```
//! use crabode::Ha;
//! use crabode::entity::Light;
//! use crabode::features::LightFeatures;
//!
//! # fn example(ha: &Ha) {
//! let flags: Option<LightFeatures> = ha.supported_features(Light::new("light.porch"));
//! # let _ = flags;
//! # }
//! ```
//!
//! ```compile_fail,E0308
//! use crabode::features::{CoverFeatures, LightFeatures};
//!
//! let _ = LightFeatures::EFFECT.contains(CoverFeatures::OPEN); // does not compile
//! ```
//!
//! ```compile_fail,E0277
//! # use crabode::Ha;
//! # use crabode::entity::Sensor;
//! # fn example(ha: &Ha) {
//! let _ = ha.supported_features(Sensor::<f64>::new("sensor.attic_temperature")); // does not compile
//! # }
//! ```

use std::fmt;
use std::hash::Hash;
use std::ops::{BitAnd, BitOr, BitOrAssign};

use crate::entity::{
    AlarmControlPanel, Calendar, Climate, Cover, Entity, Fan, Humidifier, LawnMower, Light, Lock,
    MediaPlayer, Remote, Todo, Update, Vacuum, WaterHeater, Weather,
};

/// The flags of one domain's `supported_features`. Implemented by the types of this module.
pub trait Features:
    Copy + Eq + Hash + Default + fmt::Debug + fmt::Display + Send + Sync + 'static
{
    /// The domain whose entities report these flags.
    const DOMAIN: &'static str;
    /// Every flag this crate has a name for, as its bit and its name in Home Assistant.
    const NAMES: &'static [(u64, &'static str)];

    /// The set with exactly these bits, the unknown ones included.
    fn from_bits(bits: u64) -> Self;

    /// The bits, as Home Assistant writes them.
    fn bits(self) -> u64;
}

/// A handle type whose entities report `supported_features`, and the type of their flags.
///
/// Implemented for the runtime's handles of those domains, and by
/// [`define_handle!`](crate::define_handle) with `features = …` for a generated one.
pub trait HasFeatures: Entity {
    /// The flags of the domain.
    type Features: Features;
}

/// `EFFECT | TRANSITION | 1024`, or `none`.
fn describe(names: &[(u64, &str)], bits: u64, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    if bits == 0 {
        return f.write_str("none");
    }
    let mut first = true;
    let mut left = bits;
    for &(bit, name) in names {
        if bits & bit == bit && bit != 0 {
            if !first {
                f.write_str(" | ")?;
            }
            f.write_str(name)?;
            first = false;
            left &= !bit;
        }
    }
    let mut bit = 1u64;
    while left != 0 {
        if left & bit != 0 {
            if !first {
                f.write_str(" | ")?;
            }
            write!(f, "{bit}")?;
            first = false;
            left &= !bit;
        }
        bit = bit.wrapping_shl(1);
    }
    Ok(())
}

/// The names of `bits` in `domain`, as in the `Display` of a set: `SET_POSITION`,
/// `TURN_ON | TURN_OFF`. A domain this crate does not know shows numbers only.
#[must_use]
pub fn describe_bits(domain: &str, bits: u64) -> String {
    struct Shown<'a>(&'a [(u64, &'static str)], u64);
    impl fmt::Display for Shown<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            describe(self.0, self.1, f)
        }
    }
    let names = DOMAINS
        .iter()
        .find(|(known, _, _)| *known == domain)
        .map_or(&[][..], |(_, _, names)| names);
    Shown(names, bits).to_string()
}

macro_rules! features {
    ($(
        $(#[$doc:meta])*
        $name:ident, $domain:literal, $enum:literal {
            $($flag:ident = $bit:literal,)+
        }
    )+) => {
        $(
            $(#[$doc])*
            #[doc = ""]
            #[doc = ::core::concat!(
                "Home Assistant's `", $enum, "`, for the domain `", $domain,
                "`. Bits without a name are kept."
            )]
            #[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
            pub struct $name(u64);

            impl $name {
                $(
                    #[doc = ::core::concat!("`", $enum, ".", ::core::stringify!($flag), "` (", ::core::stringify!($bit), ")")]
                    pub const $flag: Self = Self($bit);
                )+

                /// No flag.
                #[must_use]
                pub const fn empty() -> Self {
                    Self(0)
                }

                /// Every flag this crate has a name for.
                #[must_use]
                pub const fn all_known() -> Self {
                    Self(0 $(| $bit)+)
                }

                /// The set with exactly these bits, the unknown ones included.
                #[must_use]
                pub const fn from_bits(bits: u64) -> Self {
                    Self(bits)
                }

                /// The bits, as Home Assistant writes them.
                #[must_use]
                pub const fn bits(self) -> u64 {
                    self.0
                }

                /// Whether no bit is set.
                #[must_use]
                pub const fn is_empty(self) -> bool {
                    self.0 == 0
                }

                /// Whether every flag of `other` is set.
                #[must_use]
                pub const fn contains(self, other: Self) -> bool {
                    self.0 & other.0 == other.0
                }

                /// Whether at least one flag of `other` is set.
                #[must_use]
                pub const fn intersects(self, other: Self) -> bool {
                    self.0 & other.0 != 0
                }

                /// The flags of both.
                #[must_use]
                pub const fn union(self, other: Self) -> Self {
                    Self(self.0 | other.0)
                }

                /// The bits this crate has no name for.
                #[must_use]
                pub const fn unknown_bits(self) -> u64 {
                    self.0 & !Self::all_known().0
                }

                /// The names of the flags that are set, in the order of their bits. Unknown
                /// bits are left out (see [`unknown_bits`](Self::unknown_bits)).
                #[must_use]
                pub fn names(self) -> Vec<&'static str> {
                    <Self as Features>::NAMES
                        .iter()
                        .filter(|(bit, _)| self.0 & bit == *bit)
                        .map(|(_, name)| *name)
                        .collect()
                }
            }

            impl Features for $name {
                const DOMAIN: &'static str = $domain;
                const NAMES: &'static [(u64, &'static str)] =
                    &[$(($bit, ::core::stringify!($flag)),)+];

                fn from_bits(bits: u64) -> Self {
                    Self(bits)
                }

                fn bits(self) -> u64 {
                    self.0
                }
            }

            impl BitOr for $name {
                type Output = Self;

                fn bitor(self, other: Self) -> Self {
                    Self(self.0 | other.0)
                }
            }

            impl BitOrAssign for $name {
                fn bitor_assign(&mut self, other: Self) {
                    self.0 |= other.0;
                }
            }

            impl BitAnd for $name {
                type Output = Self;

                fn bitand(self, other: Self) -> Self {
                    Self(self.0 & other.0)
                }
            }

            impl fmt::Display for $name {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    describe(<Self as Features>::NAMES, self.0, f)
                }
            }

            impl fmt::Debug for $name {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    write!(f, "{}({self})", ::core::stringify!($name))
                }
            }
        )+

        /// Every domain this crate has flags for: its id, the name of its type in this module,
        /// and the flags. The code generator holds a copy and a test keeps the two the same.
        #[doc(hidden)]
        pub const DOMAINS: &[(&str, &str, &[(u64, &str)])] = &[
            $(($domain, ::core::stringify!($name), <$name as Features>::NAMES),)+
        ];
    };
}

features! {
    /// What an AI task entity can do.
    AiTaskFeatures, "ai_task", "AITaskEntityFeature" {
        GENERATE_DATA = 1,
        SUPPORT_ATTACHMENTS = 2,
        GENERATE_IMAGE = 4,
        EVALUATE = 8,
    }

    /// What an alarm control panel can be armed as or told to do.
    AlarmControlPanelFeatures, "alarm_control_panel", "AlarmControlPanelEntityFeature" {
        ARM_HOME = 1,
        ARM_AWAY = 2,
        ARM_NIGHT = 4,
        TRIGGER = 8,
        ARM_CUSTOM_BYPASS = 16,
        ARM_VACATION = 32,
    }

    /// What an assist satellite can do.
    AssistSatelliteFeatures, "assist_satellite", "AssistSatelliteEntityFeature" {
        ANNOUNCE = 1,
        START_CONVERSATION = 2,
    }

    /// What can be done with the events of a calendar.
    CalendarFeatures, "calendar", "CalendarEntityFeature" {
        CREATE_EVENT = 1,
        DELETE_EVENT = 2,
        UPDATE_EVENT = 4,
    }

    /// What a camera can do.
    CameraFeatures, "camera", "CameraEntityFeature" {
        ON_OFF = 1,
        STREAM = 2,
    }

    /// What a climate entity can be set to.
    ClimateFeatures, "climate", "ClimateEntityFeature" {
        TARGET_TEMPERATURE = 1,
        TARGET_TEMPERATURE_RANGE = 2,
        TARGET_HUMIDITY = 4,
        FAN_MODE = 8,
        PRESET_MODE = 16,
        SWING_MODE = 32,
        TURN_OFF = 128,
        TURN_ON = 256,
        SWING_HORIZONTAL_MODE = 512,
    }

    /// What a conversation agent can do.
    ConversationFeatures, "conversation", "ConversationEntityFeature" {
        CONTROL = 1,
    }

    /// What a cover can do.
    CoverFeatures, "cover", "CoverEntityFeature" {
        OPEN = 1,
        CLOSE = 2,
        SET_POSITION = 4,
        STOP = 8,
        OPEN_TILT = 16,
        CLOSE_TILT = 32,
        STOP_TILT = 64,
        SET_TILT_POSITION = 128,
        SPEED = 256,
    }

    /// What a fan can do.
    FanFeatures, "fan", "FanEntityFeature" {
        SET_SPEED = 1,
        OSCILLATE = 2,
        DIRECTION = 4,
        PRESET_MODE = 8,
        TURN_OFF = 16,
        TURN_ON = 32,
    }

    /// What a humidifier can do.
    HumidifierFeatures, "humidifier", "HumidifierEntityFeature" {
        MODES = 1,
    }

    /// What a lawn mower can do.
    LawnMowerFeatures, "lawn_mower", "LawnMowerEntityFeature" {
        START_MOWING = 1,
        PAUSE = 2,
        DOCK = 4,
        STOP = 8,
    }

    /// What a light can do besides its colour modes (see
    /// [`ColorMode`](crate::state::ColorMode)).
    LightFeatures, "light", "LightEntityFeature" {
        EFFECT = 4,
        FLASH = 8,
        TRANSITION = 32,
    }

    /// What a lock can do.
    LockFeatures, "lock", "LockEntityFeature" {
        OPEN = 1,
    }

    /// What a media player can do.
    MediaPlayerFeatures, "media_player", "MediaPlayerEntityFeature" {
        PAUSE = 1,
        SEEK = 2,
        VOLUME_SET = 4,
        VOLUME_MUTE = 8,
        PREVIOUS_TRACK = 16,
        NEXT_TRACK = 32,
        TURN_ON = 128,
        TURN_OFF = 256,
        PLAY_MEDIA = 512,
        VOLUME_STEP = 1024,
        SELECT_SOURCE = 2048,
        STOP = 4096,
        CLEAR_PLAYLIST = 8192,
        PLAY = 16384,
        SHUFFLE_SET = 32768,
        SELECT_SOUND_MODE = 65536,
        BROWSE_MEDIA = 131_072,
        REPEAT_SET = 262_144,
        GROUPING = 524_288,
        MEDIA_ANNOUNCE = 1_048_576,
        MEDIA_ENQUEUE = 2_097_152,
        SEARCH_MEDIA = 4_194_304,
    }

    /// What a notify entity can send.
    NotifyFeatures, "notify", "NotifyEntityFeature" {
        TITLE = 1,
    }

    /// What a remote can do.
    RemoteFeatures, "remote", "RemoteEntityFeature" {
        LEARN_COMMAND = 1,
        DELETE_COMMAND = 2,
        ACTIVITY = 4,
    }

    /// What a siren can do.
    SirenFeatures, "siren", "SirenEntityFeature" {
        TURN_ON = 1,
        TURN_OFF = 2,
        TONES = 4,
        VOLUME_SET = 8,
        DURATION = 16,
    }

    /// What a timer list can do.
    TimerListFeatures, "timer_list", "TimerListEntityFeature" {
        CREATE_TIMER = 1,
        PAUSE_TIMER = 2,
        CANCEL_TIMER = 4,
        ADD_TIME = 8,
        REMOVE_TIMER = 16,
        FINISH_TIMER = 32,
    }

    /// What can be done with the items of a to-do list.
    TodoFeatures, "todo", "TodoListEntityFeature" {
        CREATE_TODO_ITEM = 1,
        DELETE_TODO_ITEM = 2,
        UPDATE_TODO_ITEM = 4,
        MOVE_TODO_ITEM = 8,
        SET_DUE_DATE_ON_ITEM = 16,
        SET_DUE_DATETIME_ON_ITEM = 32,
        SET_DESCRIPTION_ON_ITEM = 64,
    }

    /// What an update entity can do.
    UpdateFeatures, "update", "UpdateEntityFeature" {
        INSTALL = 1,
        SPECIFIC_VERSION = 2,
        PROGRESS = 4,
        BACKUP = 8,
        RELEASE_NOTES = 16,
    }

    /// What a vacuum can do. `TURN_ON`, `TURN_OFF` and `STATUS` are deprecated in Home Assistant.
    VacuumFeatures, "vacuum", "VacuumEntityFeature" {
        TURN_ON = 1,
        TURN_OFF = 2,
        PAUSE = 4,
        STOP = 8,
        RETURN_HOME = 16,
        FAN_SPEED = 32,
        STATUS = 128,
        SEND_COMMAND = 256,
        LOCATE = 512,
        CLEAN_SPOT = 1024,
        MAP = 2048,
        STATE = 4096,
        START = 8192,
        CLEAN_AREA = 16384,
    }

    /// What a valve can do.
    ValveFeatures, "valve", "ValveEntityFeature" {
        OPEN = 1,
        CLOSE = 2,
        SET_POSITION = 4,
        STOP = 8,
    }

    /// What a water heater can be set to.
    WaterHeaterFeatures, "water_heater", "WaterHeaterEntityFeature" {
        TARGET_TEMPERATURE = 1,
        OPERATION_MODE = 2,
        AWAY_MODE = 4,
        ON_OFF = 8,
    }

    /// Which forecasts a weather entity has.
    WeatherFeatures, "weather", "WeatherEntityFeature" {
        FORECAST_DAILY = 1,
        FORECAST_HOURLY = 2,
        FORECAST_TWICE_DAILY = 4,
    }
}

macro_rules! has_features {
    ($($handle:ty => $features:ty,)+) => {
        $(
            impl HasFeatures for $handle {
                type Features = $features;
            }
        )+
    };
}

has_features! {
    AlarmControlPanel => AlarmControlPanelFeatures,
    Calendar => CalendarFeatures,
    Climate => ClimateFeatures,
    Cover => CoverFeatures,
    Fan => FanFeatures,
    Humidifier => HumidifierFeatures,
    LawnMower => LawnMowerFeatures,
    Light => LightFeatures,
    Lock => LockFeatures,
    MediaPlayer => MediaPlayerFeatures,
    Remote => RemoteFeatures,
    Todo => TodoFeatures,
    Update => UpdateFeatures,
    Vacuum => VacuumFeatures,
    WaterHeater => WaterHeaterFeatures,
    Weather => WeatherFeatures,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_domain_has_distinct_single_bits_in_order() {
        for (domain, _, names) in DOMAINS {
            let mut last = 0;
            for (bit, name) in *names {
                assert!(bit.is_power_of_two(), "{domain} {name}");
                assert!(*bit > last, "{domain} {name}");
                last = *bit;
            }
        }
    }

    #[test]
    fn unknown_bits_survive_and_are_shown_as_numbers() {
        let features = CoverFeatures::from_bits(1 | 2 | (1 << 40));
        assert_eq!(features.bits(), 3 | (1 << 40));
        assert_eq!(features.unknown_bits(), 1 << 40);
        assert_eq!(features.names(), ["OPEN", "CLOSE"]);
        assert_eq!(features.to_string(), "OPEN | CLOSE | 1099511627776");
        assert_eq!(
            format!("{features:?}"),
            "CoverFeatures(OPEN | CLOSE | 1099511627776)"
        );
        assert_eq!(CoverFeatures::empty().to_string(), "none");
        assert_eq!(describe_bits("cover", 4), "SET_POSITION");
        assert_eq!(describe_bits("media_player", 384), "TURN_ON | TURN_OFF");
        assert_eq!(describe_bits("unheard_of", 6), "2 | 4");
    }

    #[test]
    fn the_set_operations() {
        let features = FanFeatures::SET_SPEED | FanFeatures::TURN_ON;
        assert!(features.contains(FanFeatures::SET_SPEED));
        assert!(!features.contains(FanFeatures::SET_SPEED | FanFeatures::TURN_OFF));
        assert!(features.intersects(FanFeatures::SET_SPEED | FanFeatures::TURN_OFF));
        assert_eq!(features & FanFeatures::TURN_ON, FanFeatures::TURN_ON);
        let mut more = features;
        more |= FanFeatures::OSCILLATE;
        assert_eq!(more, features.union(FanFeatures::OSCILLATE));
        assert!(FanFeatures::default().is_empty());
        assert_eq!(FanFeatures::all_known().bits(), 63);
    }
}
