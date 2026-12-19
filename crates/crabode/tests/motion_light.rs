//! The `motion_light` example, tested with the kit.

#[allow(dead_code)]
#[path = "../examples/motion_light.rs"]
mod motion_light;

use std::time::Duration;

use crabode::testkit::{Scenario, off, on};
use motion_light::{PORCH, PORCH_MOTION, motion_light, turn_off, turn_on};

#[tokio::test(start_paused = true)]
async fn the_light_follows_the_motion_and_holds_for_two_minutes() {
    let run = Scenario::new()
        .state(PORCH_MOTION, off())
        .state(PORCH, off())
        .automation("motion_light", motion_light)
        .start()
        .await;
    run.expect_nothing_for(Duration::from_secs(600)).await;

    run.set(PORCH_MOTION, on()).await;
    run.expect_call(&turn_on());

    run.set(PORCH_MOTION, off()).await;
    run.expect_nothing_for(Duration::from_secs(119)).await;
    run.advance(Duration::from_secs(2)).await;
    run.expect_call(&turn_off());

    run.expect_nothing_for(Duration::from_secs(3600)).await;
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn motion_that_comes_back_restarts_the_hold() {
    let run = Scenario::new()
        .state(PORCH_MOTION, off())
        .state(PORCH, off())
        .automation("motion_light", motion_light)
        .start()
        .await;
    run.set(PORCH_MOTION, on()).await;
    run.expect_call(&turn_on());

    run.set(PORCH_MOTION, off()).await;
    run.advance(Duration::from_secs(100)).await;
    run.set(PORCH_MOTION, on()).await;
    run.set(PORCH_MOTION, off()).await;
    run.expect_nothing_for(Duration::from_secs(100)).await;
    run.advance(Duration::from_secs(21)).await;
    run.expect_call(&turn_off());
    run.finish().await;
}
