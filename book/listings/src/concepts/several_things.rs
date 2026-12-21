//! The listings of "Doing several things" (3.9).

#![allow(dead_code)]

use std::time::Duration;

use crabode::entity::{BinarySensor, Cover, Light};
use crabode::prelude::*;

use crate::generated::entities::{binary_sensor, cover, light};
use crate::generated::prelude::*;
use crate::generated::services::notify;
use crate::generated::{floors, services};

const FRONT_DOOR: BinarySensor = binary_sensor::FRONT_DOOR;
const HALL_MOTION: BinarySensor = binary_sensor::HALL_MOTION;
const PORCH_MOTION: BinarySensor = binary_sensor::PORCH_MOTION;
const GARAGE_DOOR: Cover = cover::GARAGE_DOOR;
const HALL: Light = light::HALL;
const PORCH: Light = light::PORCH;

// ANCHOR: motion_lights
async fn light_when_motion(ha: Ha, motion: BinarySensor, lamp: Light) -> AutomationResult {
    loop {
        ha.wait_until_next(motion.on()).await;
        ha.call(&lamp.turn_on()).await?;
        ha.wait_until(motion.off())
            .for_at_least(Duration::from_secs(120))
            .await;
        ha.call(&lamp.turn_off()).await?;
    }
}

async fn motion_lights(ha: Ha) -> AutomationResult {
    let rooms = [(PORCH_MOTION, PORCH), (HALL_MOTION, HALL)];
    ha.spawn_each(rooms, |ha, (motion, lamp)| {
        light_when_motion(ha, motion, lamp)
    })
    .await
}
// ANCHOR_END: motion_lights

// ANCHOR: garage_nagging
async fn garage_nagging(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(GARAGE_DOOR.open()).await;
        let nag = ha.spawn({
            let ha = ha.clone();
            async move {
                loop {
                    ha.sleep(Duration::from_secs(600)).await;
                    let message = notify::MobileAppAlexPhone::new("The garage door is open");
                    if let Err(error) = ha.call(&message).await {
                        tracing::warn!(%error, "could not nag about the garage door");
                    }
                }
            }
        });
        ha.wait_until(GARAGE_DOOR.closed()).await;
        nag.abort();
    }
}
// ANCHOR_END: garage_nagging

#[allow(clippy::unused_async)]
// ANCHOR: heartbeat
async fn with_heartbeat(ha: Ha) -> AutomationResult {
    ha.spawn({
        let ha = ha.clone();
        async move {
            loop {
                ha.sleep(Duration::from_secs(3600)).await;
                tracing::info!("still here");
            }
        }
    })
    .detach();
    Ok(())
}
// ANCHOR_END: heartbeat

// ANCHOR: both_floors
async fn lights_out(ha: Ha) -> AutomationResult {
    let downstairs = ha.spawn({
        let ha = ha.clone();
        async move {
            let call = services::light::TurnOff::new(floors::GROUND_FLOOR);
            ha.call(&call).await
        }
    });
    let upstairs = ha.spawn({
        let ha = ha.clone();
        async move {
            let call = services::light::TurnOff::new(floors::UPSTAIRS);
            ha.call(&call).await
        }
    });
    for finished in [downstairs.join().await, upstairs.join().await] {
        match finished {
            Some(Ok(_)) => {}
            Some(Err(error)) => tracing::warn!(%error, "lights did not go out"),
            None => tracing::warn!("a task of lights_out was lost"),
        }
    }
    Ok(())
}
// ANCHOR_END: both_floors

// ANCHOR: door_left_open
async fn door_left_open(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(FRONT_DOOR.on()).await;
        tokio::select! {
            () = ha.wait_until(FRONT_DOOR.off()) => {}
            () = ha.sleep(Duration::from_secs(300)) => {
                let message = notify::MobileAppAlexPhone::new("The front door is open");
                ha.call(&message).await?;
                ha.wait_until(FRONT_DOOR.off()).await;
            }
        }
    }
}
// ANCHOR_END: door_left_open

// ANCHOR: door_counter
async fn door_counter(ha: Ha) -> AutomationResult {
    let mut opened = ha.wait_until_next(FRONT_DOOR.on());
    loop {
        tokio::select! {
            () = &mut opened => {
                tracing::info!("the front door opened");
                opened = ha.wait_until_next(FRONT_DOOR.on());
            }
            () = ha.sleep(Duration::from_secs(600)) => {
                let message = notify::MobileAppAlexPhone::new("Nobody has used the front door for ten minutes");
                ha.call(&message).await?;
                ha.sleep(Duration::from_secs(30)).await;
            }
        }
    }
}
// ANCHOR_END: door_counter

#[cfg(test)]
mod tests {
    use crabode::testkit::{Level, Scenario, off, on, raw_state};

    use super::*;

    // ANCHOR: test_motion_lights
    #[tokio::test(start_paused = true)]
    async fn each_room_has_its_own_light_and_its_own_timer() {
        let run = Scenario::new()
            .state(PORCH_MOTION, off())
            .state(HALL_MOTION, off())
            .automation("motion_lights", motion_lights)
            .start()
            .await;

        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on());
        run.set(PORCH_MOTION, off()).await;

        run.advance(Duration::from_secs(60)).await;
        run.set(HALL_MOTION, on()).await;
        run.expect_call(&HALL.turn_on());
        run.set(HALL_MOTION, off()).await;

        run.advance(Duration::from_secs(60)).await;
        run.expect_call(&PORCH.turn_off());
        run.advance(Duration::from_secs(60)).await;
        run.expect_call(&HALL.turn_off());

        run.finish().await;
    }
    // ANCHOR_END: test_motion_lights

    // ANCHOR: test_one_failing
    #[tokio::test(start_paused = true)]
    async fn one_failing_room_ends_the_whole_automation() {
        let run = Scenario::new()
            .state(PORCH_MOTION, off())
            .state(HALL_MOTION, off())
            .automation("motion_lights", motion_lights)
            .start()
            .await;

        run.refuse_next_call();
        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on());
        run.expect_log(Level::ERROR, "automation failed");

        run.finish().await;
    }
    // ANCHOR_END: test_one_failing

    // ANCHOR: test_garage_nagging
    #[tokio::test(start_paused = true)]
    async fn the_nagging_stops_when_the_door_closes() {
        let run = Scenario::new()
            .state(GARAGE_DOOR, raw_state("closed"))
            .automation("garage_nagging", garage_nagging)
            .start()
            .await;
        let nag = || call_of("The garage door is open");

        run.set(GARAGE_DOOR, raw_state("open")).await;
        run.advance(Duration::from_secs(1200)).await;
        run.expect_calls([nag(), nag()]);

        run.set(GARAGE_DOOR, raw_state("closed")).await;
        run.advance(Duration::from_secs(1200)).await;
        run.expect_no_calls();

        run.finish().await;
    }
    // ANCHOR_END: test_garage_nagging

    fn call_of(message: &str) -> ServiceCall {
        crabode::testkit::call(&notify::MobileAppAlexPhone::new(message))
    }

    #[tokio::test(start_paused = true)]
    async fn a_detached_task_runs_after_the_automation_returned() {
        let run = Scenario::new()
            .automation("with_heartbeat", with_heartbeat)
            .start()
            .await;

        run.advance(Duration::from_secs(2 * 3600)).await;
        assert_eq!(run.log_count(Level::INFO, "still here"), 2);

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn both_floors_go_dark_together() {
        let run = Scenario::new()
            .automation("lights_out", lights_out)
            .start()
            .await;

        run.expect_calls_in_any_order([
            crabode::testkit::call(&services::light::TurnOff::new(floors::GROUND_FLOOR)),
            crabode::testkit::call(&services::light::TurnOff::new(floors::UPSTAIRS)),
        ]);

        run.finish().await;
    }

    // ANCHOR: test_door_left_open
    #[tokio::test(start_paused = true)]
    async fn a_door_left_open_is_told_but_a_door_closed_in_time_is_not() {
        let run = Scenario::new()
            .state(FRONT_DOOR, off())
            .automation("door_left_open", door_left_open)
            .start()
            .await;

        run.set(FRONT_DOOR, on()).await;
        run.advance(Duration::from_secs(200)).await;
        run.set(FRONT_DOOR, off()).await;
        run.advance(Duration::from_secs(400)).await;
        run.expect_no_calls();

        run.set(FRONT_DOOR, on()).await;
        run.advance(Duration::from_secs(300)).await;
        run.expect_call(&notify::MobileAppAlexPhone::new("The front door is open"));

        run.finish().await;
    }
    // ANCHOR_END: test_door_left_open

    // ANCHOR: test_door_counter
    #[tokio::test(start_paused = true)]
    async fn an_opening_while_the_other_branch_is_busy_is_counted() {
        let run = Scenario::new()
            .state(FRONT_DOOR, off())
            .automation("door_counter", door_counter)
            .start()
            .await;

        run.advance(Duration::from_secs(600)).await;
        run.expect_call(&notify::MobileAppAlexPhone::new(
            "Nobody has used the front door for ten minutes",
        ));

        run.advance(Duration::from_secs(10)).await;
        run.set(FRONT_DOOR, on()).await;
        run.set(FRONT_DOOR, off()).await;
        run.advance(Duration::from_secs(30)).await;
        assert_eq!(run.log_count(Level::INFO, "the front door opened"), 1);

        run.finish().await;
    }
    // ANCHOR_END: test_door_counter
}
