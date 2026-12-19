//! The `tested_automation` example: its automation, tested with the kit as a project would.

#[allow(dead_code)]
#[path = "../examples/tested_automation.rs"]
mod tested_automation;

use std::time::Duration;

use crabode::testkit::{Level, reading};
use tested_automation::{STUDIO_FAN, STUDIO_TEMPERATURE, studio, turn_off, turn_on};

#[tokio::test(start_paused = true)]
async fn the_fan_follows_the_heat_and_waits_five_minutes_of_cool() {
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
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_dip_below_the_limit_that_does_not_last_leaves_the_fan_on() {
    let run = studio().start().await;
    run.set(STUDIO_TEMPERATURE, reading(27.5)).await;
    run.expect_call(&turn_on());
    run.expect_log(Level::INFO, "fan on");

    run.set(STUDIO_TEMPERATURE, reading(25.0)).await;
    run.advance(Duration::from_secs(200)).await;
    run.set(STUDIO_TEMPERATURE, reading(27.0)).await;
    run.expect_nothing_for(Duration::from_secs(3600)).await;
    run.finish().await;
}
