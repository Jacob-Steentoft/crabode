//! A test kit for automations: a [`Scenario`] says what the home looks like, [`Run`] plays
//! it and checks what the automation did.
//!
//! The idea is that a test reads like the story it tells:
//!
//! ```
//! use std::time::Duration;
//!
//! use ha_runtime::Ha;
//! use ha_runtime::entity::{BinarySensor, Light};
//! use ha_runtime::runtime::BoxError;
//! use ha_runtime::service::ServiceCall;
//! use ha_testkit::{Scenario, off, on};
//!
//! const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
//! const HALL: Light = Light::new("light.hall");
//!
//! async fn hall_light(ha: Ha) -> Result<(), BoxError> {
//!     loop {
//!         ha.wait_until(MOTION.on()).await;
//!         ha.call(&ServiceCall::new("light", "turn_on").target(HALL)).await?;
//!         ha.wait_until(MOTION.off()).for_at_least(Duration::from_secs(120)).await;
//!         ha.call(&ServiceCall::new("light", "turn_off").target(HALL)).await?;
//!     }
//! }
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let run = Scenario::new()
//!     .state(MOTION, off())
//!     .state(HALL, off())
//!     .automation("hall_light", hall_light)
//!     .start()
//!     .await;
//!
//! run.set(MOTION, on()).await;
//! run.expect_call(&ServiceCall::new("light", "turn_on").target(HALL));
//!
//! run.set(MOTION, off()).await;
//! run.expect_nothing_for(Duration::from_secs(119)).await;
//! run.advance(Duration::from_secs(2)).await;
//! run.expect_call(&ServiceCall::new("light", "turn_off").target(HALL));
//!
//! run.expect_nothing_for(Duration::from_secs(3600)).await;
//! run.finish().await;
//! # });
//! ```
//!
//! The rules that keep tests deterministic are in the types: the clock is Tokio's paused
//! clock and [`Run::advance`] is the only thing that moves it; every action ends by settling,
//! so a check never races the automation; calls arrive in order and are checked in order;
//! and [`Run::finish`] fails for anything that happened and was not checked.

mod devices;
mod format;
mod log;
#[cfg(feature = "mqtt")]
mod mqtt;
mod scenario;
mod show;

pub use log::Line;
#[cfg(feature = "mqtt")]
pub use mqtt::Mqtt;
pub use scenario::{Changes, Run, Scenario, call};
pub use show::{
    Power, Raw, Reading, Show, Thermostat, Toggles, Unavailable, Unknown, off, on, raw, reading,
    thermostat, unavailable, unknown,
};
pub use tracing::Level;
