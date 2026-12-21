//! The listings of "Waiting" (3.3).
#![allow(dead_code, clippy::unused_async)]

// ANCHOR: level_and_edge
use crabode::prelude::*;

use crate::generated::entities::{binary_sensor, light, sensor};
use crate::generated::prelude::*;

async fn door_is_open(ha: Ha) -> AutomationResult {
    ha.wait_until(binary_sensor::FRONT_DOOR.on()).await;
    tracing::info!("the front door is open");
    Ok(())
}

async fn door_was_opened(ha: Ha) -> AutomationResult {
    ha.wait_until_next(binary_sensor::FRONT_DOOR.on()).await;
    tracing::info!("the front door was opened");
    Ok(())
}
// ANCHOR_END: level_and_edge

// ANCHOR: hold
async fn porch_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(binary_sensor::PORCH_MOTION.on()).await;
        ha.call(&light::PORCH.turn_on()).await?;
        ha.wait_until(binary_sensor::PORCH_MOTION.off())
            .for_at_least(Duration::from_secs(120))
            .await;
        ha.call(&light::PORCH.turn_off()).await?;
    }
}
// ANCHOR_END: hold

// ANCHOR: missed
async fn announce_openings(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(binary_sensor::FRONT_DOOR.on()).await;
        tracing::info!("the front door opened");
        ha.sleep(Duration::from_secs(30)).await;
    }
}
// ANCHOR_END: missed

// ANCHOR: queued
use crabode::state::OnOffState;

async fn announce_every_opening(ha: Ha) -> AutomationResult {
    let mut door = ha
        .watch([binary_sensor::FRONT_DOOR.id()])
        .skip_lagged("door changes");
    while let Some(change) = door.next().await {
        if change.new_as::<OnOffState>().is_and(OnOffState::is_on) {
            tracing::info!("the front door opened");
            ha.sleep(Duration::from_secs(30)).await;
        }
    }
    Ok(())
}
// ANCHOR_END: queued

// ANCHOR: all_changes
async fn lost_devices(ha: Ha) -> AutomationResult {
    let mut changes = ha.changes().skip_lagged("state changes");
    while let Some(change) = changes.next().await {
        let was_there = change.old.as_ref().is_some_and(|old| !old.is_unavailable());
        let is_gone = change.new.as_ref().is_some_and(|new| new.is_unavailable());
        if was_there && is_gone {
            tracing::warn!(entity = %change.entity, "has become unavailable");
        }
    }
    Ok(())
}
// ANCHOR_END: all_changes

// ANCHOR: cooldown
use crabode::Cooldown;

async fn low_battery(ha: Ha, reminded: Cooldown) -> AutomationResult {
    loop {
        ha.wait_until(sensor::FRONT_DOOR_BATTERY.below(15.0)).await;
        if reminded.ready() {
            tracing::warn!("the battery of the front door sensor is low");
        }
        ha.wait_until(sensor::FRONT_DOOR_BATTERY.above(20.0)).await;
    }
}
// ANCHOR_END: cooldown

#[cfg(test)]
mod tests {
    use crabode::testkit::{Level, Scenario, off, on, raw_state, reading};

    use super::*;

    // ANCHOR: level_and_edge_test
    #[tokio::test(start_paused = true)]
    async fn a_level_is_met_at_once_and_an_edge_is_not() {
        let run = Scenario::new()
            .state(binary_sensor::FRONT_DOOR, on())
            .automation("door_is_open", door_is_open)
            .automation("door_was_opened", door_was_opened)
            .start()
            .await;
        run.expect_log(Level::INFO, "the front door is open");
        assert_eq!(run.log_count(Level::INFO, "was opened"), 0);

        run.set(binary_sensor::FRONT_DOOR, off()).await;
        run.set(binary_sensor::FRONT_DOOR, on()).await;
        run.expect_log(Level::INFO, "the front door was opened");
        run.finish().await;
    }
    // ANCHOR_END: level_and_edge_test

    // ANCHOR: hold_test
    #[tokio::test(start_paused = true)]
    async fn the_light_goes_off_after_two_quiet_minutes() {
        let run = Scenario::new()
            .state(binary_sensor::PORCH_MOTION, off())
            .state(light::PORCH, off())
            .automation("porch_light", porch_light)
            .start()
            .await;

        run.set(binary_sensor::PORCH_MOTION, on()).await;
        run.expect_call(&light::PORCH.turn_on());

        run.set(binary_sensor::PORCH_MOTION, off()).await;
        run.advance(Duration::from_secs(100)).await;
        run.set(binary_sensor::PORCH_MOTION, on()).await;
        run.set(binary_sensor::PORCH_MOTION, off()).await;
        run.expect_nothing_for(Duration::from_secs(119)).await;
        run.advance(Duration::from_secs(2)).await;
        run.expect_call(&light::PORCH.turn_off());
        run.finish().await;
    }
    // ANCHOR_END: hold_test

    // ANCHOR: missed_test
    #[tokio::test(start_paused = true)]
    async fn a_ring_during_the_announcement_is_missed_by_a_new_wait() {
        let run = Scenario::new()
            .state(binary_sensor::FRONT_DOOR, off())
            .automation("announce_openings", announce_openings)
            .start()
            .await;
        run.set(binary_sensor::FRONT_DOOR, on()).await;
        run.set(binary_sensor::FRONT_DOOR, off()).await;
        run.advance(Duration::from_secs(5)).await;
        run.set(binary_sensor::FRONT_DOOR, on()).await;
        run.advance(Duration::from_secs(60)).await;
        assert_eq!(run.log_count(Level::INFO, "the front door opened"), 1);
        run.finish().await;
    }
    // ANCHOR_END: missed_test

    // ANCHOR: queued_test
    #[tokio::test(start_paused = true)]
    async fn a_watch_keeps_the_ring_for_later() {
        let run = Scenario::new()
            .state(binary_sensor::FRONT_DOOR, off())
            .automation("announce_every_opening", announce_every_opening)
            .start()
            .await;
        run.set(binary_sensor::FRONT_DOOR, on()).await;
        run.set(binary_sensor::FRONT_DOOR, off()).await;
        run.advance(Duration::from_secs(5)).await;
        run.set(binary_sensor::FRONT_DOOR, on()).await;
        run.advance(Duration::from_secs(60)).await;
        assert_eq!(run.log_count(Level::INFO, "the front door opened"), 2);
        run.finish().await;
    }
    // ANCHOR_END: queued_test

    // ANCHOR: all_changes_test
    #[tokio::test(start_paused = true)]
    async fn a_device_that_drops_off_is_reported() {
        let run = Scenario::new()
            .state(sensor::OUTDOOR_TEMPERATURE, reading(4.5))
            .state(light::PORCH, on())
            .automation("lost_devices", lost_devices)
            .start()
            .await;
        run.set(sensor::OUTDOOR_TEMPERATURE, raw_state("unavailable"))
            .await;
        run.expect_warning(["sensor.outdoor_temperature", "has become unavailable"]);
        run.set(light::PORCH, off()).await;
        run.finish().await;
    }
    // ANCHOR_END: all_changes_test

    // ANCHOR: cooldown_test
    #[tokio::test(start_paused = true)]
    async fn one_reminder_per_hour() {
        let reminded = Cooldown::new(Duration::from_secs(3600));
        let run = Scenario::new()
            .state(sensor::FRONT_DOOR_BATTERY, reading(40.0))
            .automation("low_battery", move |ha| low_battery(ha, reminded.clone()))
            .start()
            .await;

        run.set(sensor::FRONT_DOOR_BATTERY, reading(12.0)).await;
        run.expect_warning("the battery of the front door sensor is low");

        run.set(sensor::FRONT_DOOR_BATTERY, reading(40.0)).await;
        run.advance(Duration::from_secs(60)).await;
        run.set(sensor::FRONT_DOOR_BATTERY, reading(12.0)).await;
        assert_eq!(run.log_count(Level::WARN, "is low"), 1);

        run.set(sensor::FRONT_DOOR_BATTERY, reading(40.0)).await;
        run.advance(Duration::from_secs(3600)).await;
        run.set(sensor::FRONT_DOOR_BATTERY, reading(12.0)).await;
        run.expect_warning("the battery of the front door sensor is low");
        run.finish().await;
    }
    // ANCHOR_END: cooldown_test
}
