//! A test of an automation with the test kit, `crabode::testkit`, as a program that runs it and
//! prints what happened: the studio fan comes on when the room is hotter than 26 degrees, goes off
//! when it has been cooler for five minutes, and the program says so in its log.
//!
//! In a project the same steps are a `#[tokio::test(start_paused = true)] async fn`, as in
//! `tests/tested_automation.rs`. The kit moves time only when the test says so, so the run takes
//! no real time. The entities are written by hand, in a made-up home.
//!
//! `cargo run -p crabode --features testing --example tested_automation`

use crabode::entity::{Sensor, Switch};
use crabode::prelude::*;
use crabode::testkit::{Level, Scenario, off, reading};

pub(crate) const STUDIO_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.studio_temperature");
pub(crate) const STUDIO_FAN: Switch = Switch::new("switch.studio_fan");

pub(crate) const HOT: f64 = 26.0;
pub(crate) const COOL_FOR: Duration = Duration::from_secs(300);

pub(crate) fn turn_on() -> ServiceCall {
    ServiceCall::new("switch", "turn_on").target(STUDIO_FAN)
}

pub(crate) fn turn_off() -> ServiceCall {
    ServiceCall::new("switch", "turn_off").target(STUDIO_FAN)
}

pub(crate) async fn studio_fan(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(STUDIO_TEMPERATURE.above(HOT)).await;
        ha.call(&turn_on()).await?;
        tracing::info!("the studio is hot: fan on");
        ha.wait_until(STUDIO_TEMPERATURE.below(HOT))
            .for_at_least(COOL_FOR)
            .await;
        ha.call(&turn_off()).await?;
        tracing::info!("the studio has cooled: fan off");
    }
}

/// The scenario: a cool studio with the fan off, and the fan following what it is told.
pub(crate) fn studio() -> Scenario {
    Scenario::new()
        .state(STUDIO_TEMPERATURE, reading(22.0).unit("°C"))
        .state(STUDIO_FAN, off())
        .devices_obey()
        .automation("studio_fan", studio_fan)
}

#[tokio::main(flavor = "current_thread", start_paused = true)]
#[allow(clippy::print_stdout)]
async fn main() {
    let run = studio().start().await;

    run.set(STUDIO_TEMPERATURE, reading(27.5)).await;
    run.expect_call(&turn_on());
    run.expect_log(Level::INFO, "fan on");
    assert_eq!(run.state(STUDIO_FAN), "on");

    run.set(STUDIO_TEMPERATURE, reading(24.0)).await;
    run.expect_nothing_for(Duration::from_secs(299)).await;
    run.advance(Duration::from_secs(2)).await;
    run.expect_call(&turn_off());
    run.expect_log(Level::INFO, ["fan off", "cooled"]);
    assert_eq!(run.state(STUDIO_FAN), "off");

    print!("{}", run.timeline_text());
    run.finish().await;
}
