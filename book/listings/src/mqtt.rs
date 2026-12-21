//! The listings of "Entities of your own (MQTT)" (chapter 5).

#![cfg(test)]

use crabode::mqtt::entities::{ClimateCommand, HvacMode};
use crabode::prelude::*;
use crabode::testkit::{Scenario, off, on, thermostat};

use crate::generated::entities::{climate, light};
use crate::generated::prelude::*;

const KITCHEN: Light = light::KITCHEN;
const HALL: Light = light::HALL;
const LIVING_ROOM: Climate = climate::LIVING_ROOM;

// ANCHOR: night_switch
async fn night_switch(ha: Ha) -> AutomationResult {
    let night = ha
        .mqtt()?
        .switch("night_mode")
        .name("Night mode")
        .declare()
        .await?;
    night.set(night.restored().unwrap_or(false)).await?;

    let mut commands = night.commands().skip_lagged("night mode commands");
    while let Some(on) = commands.next().await {
        if on {
            ha.call(&[KITCHEN, HALL].turn_off()).await?;
        }
        night.set(on).await?;
    }
    Err("MQTT closed".into())
}
// ANCHOR_END: night_switch

// ANCHOR: night_switch_test
#[tokio::test(start_paused = true)]
async fn the_night_switch_turns_the_lights_off_and_shows_itself() {
    let run = Scenario::new()
        .state(KITCHEN, on())
        .state(HALL, on())
        .devices_obey()
        .with_mqtt("hall-automations")
        .automation("night_switch", night_switch)
        .start()
        .await;
    assert_eq!(
        run.mqtt().state_by_id("switch", "night_mode").as_deref(),
        Some("OFF")
    );

    run.mqtt().command_by_id("switch", "night_mode", "ON").await;
    run.expect_call(&[KITCHEN, HALL].turn_off());
    assert_eq!(run.state(KITCHEN), "off");
    assert_eq!(
        run.mqtt().state_by_id("switch", "night_mode").as_deref(),
        Some("ON")
    );
    run.finish().await;
}
// ANCHOR_END: night_switch_test

// ANCHOR: setpoint
async fn living_room_setpoint(ha: Ha) -> AutomationResult {
    let setpoint = ha
        .mqtt()?
        .climate("living_room_setpoint")
        .name("Living room setpoint")
        .modes([HvacMode::Heat])
        .min_temp(10.0)
        .max_temp(25.0)
        .temp_step(0.5)
        .declare()
        .await?;
    if let Some(target) = ha
        .get(LIVING_ROOM)
        .into_value()
        .and_then(|state| state.target_temperature())
    {
        setpoint.set_target_temperature(target).await?;
    }

    let mut commands = setpoint.commands().skip_lagged("setpoint commands");
    while let Some(command) = commands.next().await {
        if let ClimateCommand::SetTemperature(celsius) = command {
            ha.call(&LIVING_ROOM.set_temperature().temperature(celsius))
                .await?;
            setpoint.set_target_temperature(celsius).await?;
        }
    }
    Err("MQTT closed".into())
}
// ANCHOR_END: setpoint

// ANCHOR: setpoint_test
#[tokio::test(start_paused = true)]
async fn the_setpoint_writes_to_the_real_thermostat() {
    let run = Scenario::new()
        .state(LIVING_ROOM, thermostat("heat").current(20.6).target(21.0))
        .devices_obey()
        .with_mqtt("hall-automations")
        .automation("living_room_setpoint", living_room_setpoint)
        .start()
        .await;
    let target = "hall-automations/living_room_setpoint/target_temperature";
    assert_eq!(run.mqtt().retained(target).as_deref(), Some("21"));

    // The target temperature has a topic of its own.
    run.mqtt().publish(&format!("{target}/set"), "22.5").await;
    run.expect_call(&LIVING_ROOM.set_temperature().temperature(22.5));
    assert_eq!(run.attribute::<f64>(LIVING_ROOM, "temperature"), Some(22.5));
    assert_eq!(run.mqtt().retained(target).as_deref(), Some("22.5"));
    run.finish().await;
}
// ANCHOR_END: setpoint_test

// ANCHOR: restart_of_home_assistant
#[tokio::test(start_paused = true)]
async fn home_assistant_restarts_and_the_program_announces_itself_again() {
    let run = Scenario::new()
        .state(KITCHEN, off())
        .state(HALL, off())
        .with_mqtt("hall-automations")
        .automation("night_switch", night_switch)
        .start()
        .await;
    run.mqtt().discard_published();

    run.mqtt().restart_home_assistant().await;

    let config = run
        .mqtt()
        .take_published_json("homeassistant/switch/night_mode/config");
    assert_eq!(config["name"], "Night mode");
    run.mqtt()
        .expect_published("hall-automations/night_mode/state", "OFF");
    run.finish().await;
}
// ANCHOR_END: restart_of_home_assistant
