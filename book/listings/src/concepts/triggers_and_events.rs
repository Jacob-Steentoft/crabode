//! The listings of "Triggers and events" (3.7).

#![allow(dead_code)]

use std::time::Duration;

use crabode::entity::Cover;
use crabode::live::Watch;
use crabode::prelude::*;
use crabode::serde_json::json;
use crabode::trigger::{EventTrigger, StateTrigger, Trigger, WebhookMethod, WebhookTrigger};

use crate::generated::entities::{binary_sensor, cover, light};
use crate::generated::prelude::*;

const FRONT_DOOR: BinarySensor = binary_sensor::FRONT_DOOR;
const PORCH_MOTION: BinarySensor = binary_sensor::PORCH_MOTION;
const GARAGE_DOOR: Cover = cover::GARAGE_DOOR;
const HALL: Light = light::HALL;
const PORCH: Light = light::PORCH;

// ANCHOR: garage_webhook
async fn garage_webhook(ha: Ha) -> AutomationResult {
    let mut requests = ha
        .triggers(WebhookTrigger::new("garage-door-7c1e").methods([WebhookMethod::Post]))
        .await?
        .skip_lagged("garage webhook");
    while let Some(firing) = requests.next().await {
        let open = firing
            .webhook()
            .and_then(|request| request.json())
            .and_then(|body| body["open"].as_bool());
        match open {
            Some(true) => {
                ha.call(&GARAGE_DOOR.open_cover()).await?;
            }
            Some(false) => {
                ha.call(&GARAGE_DOOR.close_cover()).await?;
            }
            None => tracing::warn!("a request to the garage webhook did not say `open`"),
        }
    }
    Ok(())
}
// ANCHOR_END: garage_webhook

// ANCHOR: front_door
async fn front_door(ha: Ha) -> AutomationResult {
    let mut fired = ha
        .triggers([
            Trigger::from(
                EventTrigger::of("doorbell_pressed")
                    .data("button", "front")
                    .id("doorbell"),
            ),
            Trigger::from(
                StateTrigger::of(FRONT_DOOR)
                    .to("on")
                    .for_at_least(Duration::from_secs(60))
                    .id("left_open"),
            ),
        ])
        .await?
        .skip_lagged("front door triggers");
    while let Some(firing) = fired.next().await {
        match firing.id() {
            Some("doorbell") => {
                ha.call(&HALL.turn_on()).await?;
            }
            Some("left_open") => {
                let held = firing.state_change().and_then(|change| change.held_for());
                tracing::info!(?held, "the front door was left open");
                ha.fire_event("front_door_left_open", json!({"minutes": 1}))
                    .await?;
            }
            _ => {}
        }
    }
    Ok(())
}
// ANCHOR_END: front_door

// ANCHOR: porch_light
async fn switched_by_hand(ha: &Ha, lamp: &mut Watch) {
    while let Some(next) = lamp.next().await {
        if let Ok(change) = next
            && change.state_changed()
            && !ha.caller().is_own_settled(&change).await
        {
            return;
        }
    }
    std::future::pending::<()>().await;
}

async fn porch_light(ha: Ha) -> AutomationResult {
    const QUIET: Duration = Duration::from_secs(120);
    loop {
        ha.wait_until_next(PORCH_MOTION.on()).await;
        ha.call(&PORCH.turn_on().brightness_pct(30)).await?;
        let mut lamp = ha.watch([PORCH.id()]);
        tokio::select! {
            () = ha.wait_until(PORCH_MOTION.off()).for_at_least(QUIET) => {
                ha.call(&PORCH.turn_off()).await?;
            }
            () = switched_by_hand(&ha, &mut lamp) => {
                tracing::info!("the porch light was switched by hand, leaving it alone");
                ha.wait_until(PORCH_MOTION.off()).for_at_least(QUIET).await;
            }
        }
    }
}
// ANCHOR_END: porch_light

#[cfg(test)]
mod tests {
    use crabode::testkit::{Level, Scenario, off, on};

    use super::*;

    // ANCHOR: test_webhook
    #[tokio::test(start_paused = true)]
    async fn a_request_to_the_webhook_opens_the_garage_door() {
        let run = Scenario::new()
            .automation("garage_webhook", garage_webhook)
            .waiting_for_triggers(1)
            .start()
            .await;

        run.webhook("garage-door-7c1e", json!({"open": true})).await;
        run.expect_call(&GARAGE_DOOR.open_cover());

        run.webhook("garage-door-7c1e", json!({"open": false}))
            .await;
        run.expect_call(&GARAGE_DOOR.close_cover());

        run.finish().await;
    }
    // ANCHOR_END: test_webhook

    // ANCHOR: test_front_door
    #[tokio::test(start_paused = true)]
    async fn the_front_door_lights_the_hall_and_tells_home_assistant() {
        let run = Scenario::new()
            .state(FRONT_DOOR, off())
            .automation("front_door", front_door)
            .waiting_for_triggers(1)
            .start()
            .await;

        run.fire_event("doorbell_pressed", json!({"button": "front"}))
            .await;
        run.expect_call(&HALL.turn_on());

        run.set(FRONT_DOOR, on()).await;
        run.advance(Duration::from_secs(60)).await;
        run.expect_log(Level::INFO, "the front door was left open");
        run.expect_fired_event("front_door_left_open", json!({"minutes": 1}));

        run.finish().await;
    }
    // ANCHOR_END: test_front_door

    // ANCHOR: test_not_admin
    #[tokio::test(start_paused = true)]
    async fn without_an_admin_token_the_automation_fails_and_says_why() {
        let run = Scenario::new()
            .not_admin()
            .automation("front_door", front_door)
            .start()
            .await;

        run.expect_log(Level::ERROR, ["automation failed", "not an administrator"]);

        run.finish().await;
    }
    // ANCHOR_END: test_not_admin

    // ANCHOR: test_override
    #[tokio::test(start_paused = true)]
    async fn the_programs_own_later_change_is_not_taken_for_a_hand() {
        let run = Scenario::new()
            .devices_obey()
            .state(PORCH_MOTION, off())
            .state(PORCH, off())
            .automation("porch_light", porch_light)
            .automation("porch_timer", |ha: Ha| async move {
                ha.sleep(Duration::from_secs(10)).await;
                ha.call(&PORCH.turn_off()).await?;
                Ok::<(), BoxError>(())
            })
            .start()
            .await;

        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on().brightness_pct(30));

        run.advance(Duration::from_secs(10)).await;
        run.expect_call(&PORCH.turn_off());

        run.set(PORCH_MOTION, off()).await;
        run.advance(Duration::from_secs(120)).await;
        run.expect_call(&PORCH.turn_off());

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_light_switched_by_hand_is_left_alone() {
        let run = Scenario::new()
            .devices_obey()
            .state(PORCH_MOTION, off())
            .state(PORCH, off())
            .automation("porch_light", porch_light)
            .start()
            .await;

        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on().brightness_pct(30));

        run.set(PORCH, off()).await;
        run.expect_log(Level::INFO, "switched by hand");

        run.set(PORCH_MOTION, off()).await;
        run.advance(Duration::from_secs(300)).await;
        run.expect_no_calls();

        run.finish().await;
    }
    // ANCHOR_END: test_override

    #[test]
    fn the_triggers_are_written_as_home_assistant_reads_them() {
        let webhook = WebhookTrigger::new("garage-door-7c1e").methods([WebhookMethod::Post]);
        assert_eq!(
            webhook.to_json(),
            json!({
                "trigger": "webhook",
                "webhook_id": "garage-door-7c1e",
                "allowed_methods": ["POST"],
            })
        );
    }
}
