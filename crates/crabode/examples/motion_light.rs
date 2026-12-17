//! The porch light follows the motion sensor: wait for motion, turn the light on, and turn it
//! off once there has been no motion for two minutes.
//!
//! The entities are written by hand, in a made-up home. A real project generates them with
//! `crabode-codegen`, and the calls become typed: `PORCH.turn_on().brightness_pct(80)`.
//!
//! This program only logs what it would do (`dry_run(true)`). Run it with
//! `HA_URL=http://homeassistant.local:8123 HA_TOKEN=... cargo run -p crabode --example motion_light`;
//! `connect.rs` shows how to read the settings and switch dry run off.

use crabode::prelude::*;

pub(crate) const PORCH: Light = Light::new("light.porch");
pub(crate) const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");

pub(crate) const HOLD: Duration = Duration::from_secs(120);

pub(crate) fn turn_on() -> ServiceCall {
    ServiceCall::new("light", "turn_on")
        .target(PORCH)
        .field("brightness_pct", 80)
}

pub(crate) fn turn_off() -> ServiceCall {
    ServiceCall::new("light", "turn_off").target(PORCH)
}

pub(crate) async fn motion_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(PORCH_MOTION.on()).await;
        ha.call(&turn_on()).await?;
        ha.wait_until(PORCH_MOTION.off()).for_at_least(HOLD).await;
        ha.call(&turn_off()).await?;
    }
}

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    Runtime::builder()
        .connect_to(std::env::var("HA_URL")?, std::env::var("HA_TOKEN")?)
        .automation("motion_light", motion_light)
        .dry_run(true)
        .build()?
        .run()
        .await?;
    Ok(())
}
