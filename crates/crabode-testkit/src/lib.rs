#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(test(attr(deny(warnings), allow(dead_code, unused_variables))))]
#![doc = include_str!("../README.md")]

mod devices;
mod format;
mod log;
#[cfg(feature = "mqtt")]
mod mqtt;
mod scenario;
mod show;

pub use crabode_runtime::entity::Toggles;
pub use log::Line;
#[cfg(feature = "mqtt")]
pub use mqtt::{Mqtt, Retained};
pub use scenario::{Changes, Run, Scenario, Step, call};
pub use show::{
    AtMoment, Media, Moment, Power, Raw, Reading, Show, Thermostat, Unavailable, Unknown,
    buffering, idle, off, on, paused, playing, raw_state, reading, standby, thermostat, timestamp,
    unavailable, unknown,
};
pub use tracing::Level;
