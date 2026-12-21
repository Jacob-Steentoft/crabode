#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(test(attr(deny(warnings), allow(dead_code, unused_variables))))]
#![doc = include_str!("../README.md")]

mod answers;
mod devices;
pub mod expect;
mod format;
pub mod home;
pub mod log;
#[cfg(feature = "mqtt")]
pub mod mqtt;
pub mod run;
pub mod scenario;
pub mod show;
pub mod time;

pub use crabode_runtime::entity::Toggles;
#[cfg(feature = "mqtt")]
pub use crabode_runtime::runtime::MqttPolicy;
pub use expect::call;
pub use home::Changes;
pub use log::{Line, LogCapture, Words, capture_log};
#[cfg(feature = "mqtt")]
pub use mqtt::{Mqtt, Owned, Retained};
pub use run::Run;
pub use scenario::Scenario;
pub use show::{
    AtMoment, Boiler, Media, Moment, Power, Raw, Reading, Show, Thermostat, Unavailable, Unknown,
    buffering, idle, off, on, paused, playing, raw_state, reading, standby, thermostat, timestamp,
    unavailable, unknown, water_heater,
};
pub use time::Step;
pub use tracing::Level;
