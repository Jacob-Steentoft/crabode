//! A program with entities of its own: a select "Hall mode" and a sensor that counts the changes,
//! over MQTT. It runs in dry run until `LIVE_AUTOMATIONS` names `hall_mode`.
//!
//! `HASS_SERVER=http://homeassistant.local:8123 HASS_TOKEN=... MQTT_HOST=localhost cargo run -p crabode-book-listings --example hall_mode`

#[path = "../src/generated/mod.rs"]
mod generated;

// ANCHOR: hall_mode
use crabode::mqtt::entities::Entities;
use crabode::prelude::*;
use generated::entities::light;
use generated::prelude::*;

const HALL: Light = light::HALL;

async fn hall_mode(ha: Ha) -> AutomationResult {
    let entities = ha.mqtt()?;
    let mode = entities
        .select("hall_mode", ["Auto", "On", "Off"])
        .name("Hall mode")
        .declare()
        .await?;
    let changes = entities
        .sensor("hall_mode_changes")
        .name("Hall mode changes")
        .declare()
        .await?;

    // Show what was chosen before the program stopped, or "Auto" the first time.
    let mut shown = mode.restored().unwrap_or_else(|| "Auto".to_owned());
    mode.set(&shown).await?;
    let mut count: u32 = changes
        .restored()
        .and_then(|text| text.parse().ok())
        .unwrap_or(0);
    changes.set(count).await?;

    let mut commands = mode.commands().skip_lagged("hall mode commands");
    while let Some(chosen) = commands.next().await {
        match chosen.as_str() {
            "On" => {
                ha.call(&HALL.turn_on()).await?;
            }
            "Off" => {
                ha.call(&HALL.turn_off()).await?;
            }
            _ => {}
        }
        mode.set(&chosen).await?;
        if chosen != shown {
            count += 1;
            changes.set(count).await?;
            shown = chosen;
        }
    }
    Err("MQTT closed".into())
}
// ANCHOR_END: hall_mode

// ANCHOR: main
/// The names in `LIVE_AUTOMATIONS`, comma-separated; empty when it is not set.
fn live_automations() -> Vec<String> {
    std::env::var("LIVE_AUTOMATIONS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    tracing_subscriber::fmt::init();
    Runtime::builder()
        .connect_from_env()?
        .mqtt_from_env(Entities::builder("hall-automations"), "hall-automations")
        .automation("hall_mode", hall_mode)
        .dry_run_except(live_automations())
        .build()?
        .run()
        .await?;
    Ok(())
}
// ANCHOR_END: main

#[cfg(test)]
mod tests {
    use crabode::testkit::{Scenario, call, off};

    use super::*;

    fn scenario() -> Scenario {
        Scenario::new()
            .state(HALL, off())
            .devices_obey()
            .with_mqtt("hall-automations")
            .automation("hall_mode", hall_mode)
    }

    // ANCHOR: mode_test
    #[tokio::test(start_paused = true)]
    async fn a_choice_acts_and_is_shown() {
        let run = scenario().start().await;
        // The entities are announced, and show their first state.
        assert!(run.mqtt().discovered("select", "hall_mode").is_some());
        assert_eq!(
            run.mqtt().state_by_id("select", "hall_mode").as_deref(),
            Some("Auto")
        );
        run.expect_no_calls();

        // Somebody chooses "On" in Home Assistant.
        run.mqtt().command_by_id("select", "hall_mode", "On").await;
        run.expect_call(&HALL.turn_on());
        assert_eq!(
            run.mqtt().state_by_id("select", "hall_mode").as_deref(),
            Some("On")
        );
        assert_eq!(
            run.mqtt()
                .state_by_id("sensor", "hall_mode_changes")
                .as_deref(),
            Some("1")
        );
        run.finish().await;
    }
    // ANCHOR_END: mode_test

    // ANCHOR: restore_test
    #[tokio::test(start_paused = true)]
    async fn a_restart_shows_the_choice_again_and_acts_on_nothing() {
        let run = scenario().start().await;
        run.mqtt().command_by_id("select", "hall_mode", "Off").await;
        run.expect_call(&HALL.turn_off());

        run.restart_program().await;

        assert_eq!(
            run.mqtt().state_by_id("select", "hall_mode").as_deref(),
            Some("Off")
        );
        assert_eq!(
            run.mqtt()
                .state_by_id("sensor", "hall_mode_changes")
                .as_deref(),
            Some("1")
        );
        run.expect_no_calls();
        run.finish().await;
    }
    // ANCHOR_END: restore_test

    // ANCHOR: dry_run_test
    #[tokio::test(start_paused = true)]
    async fn a_dry_run_sends_nothing_but_still_listens() {
        let run = scenario().dry_run().start().await;
        // Nothing is announced and no state is published.
        assert!(run.mqtt().discovered("select", "hall_mode").is_none());
        run.mqtt()
            .expect_no_publish_under("hall-automations/hall_mode");

        // A command still arrives, and the call is only logged.
        run.mqtt()
            .publish("hall-automations/hall_mode/set", "On")
            .await;
        run.expect_only_dry_calls([call(&HALL.turn_on())]);
        run.finish().await;
    }
    // ANCHOR_END: dry_run_test
}
