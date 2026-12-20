//! The alarm panel, the lawn mower, the water heater and the humidifier in a fake home that
//! obeys: their statuses as state words, the conditions on them, and what their services do.
//! A fictional home.

use std::sync::Arc;

use crabode_runtime::Ha;
use crabode_runtime::entity::{
    AlarmControlPanel, Entity, Humidifier, LawnMower, Person, WaterHeater,
};
use crabode_runtime::runtime::AutomationResult;
use crabode_runtime::service::ServiceCall;
use crabode_runtime::state::{
    AlarmControlPanelStatus, HumidifierState, LawnMowerActivity, TypedState, WaterHeaterMode,
};
use crabode_testkit::{Scenario, off, on, raw_state, water_heater};

const HOUSE: AlarmControlPanel = AlarmControlPanel::new("alarm_control_panel.house");
const RESIDENT: Person = Person::new("person.resident_one");
const MOWER: LawnMower = LawnMower::new("lawn_mower.garden");
const BOILER: WaterHeater = WaterHeater::new("water_heater.boiler");
const DRYER: Humidifier = Humidifier::new("humidifier.cellar_dryer");

fn call(domain: &str, service: &str, target: impl Entity) -> ServiceCall {
    ServiceCall::new(domain, service).target(target)
}

async fn arm_when_away(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(RESIDENT.not_home()).await;
        ha.call(&call("alarm_control_panel", "alarm_arm_away", HOUSE))
            .await?;
        ha.wait_until(HOUSE.armed_away()).await;
        ha.wait_until(RESIDENT.home()).await;
        ha.call(&call("alarm_control_panel", "alarm_disarm", HOUSE))
            .await?;
        ha.wait_until(HOUSE.disarmed()).await;
    }
}

#[tokio::test(start_paused = true)]
async fn the_panel_is_armed_while_nobody_is_home() {
    let run = Scenario::new()
        .state(HOUSE, AlarmControlPanelStatus::Disarmed)
        .state(RESIDENT, raw_state("home"))
        .devices_obey()
        .automation("arm_when_away", arm_when_away)
        .start()
        .await;

    run.set(RESIDENT, raw_state("not_home")).await;
    run.expect_call(&call("alarm_control_panel", "alarm_arm_away", HOUSE));
    assert_eq!(run.state(HOUSE), "armed_away");

    run.set(RESIDENT, raw_state("home")).await;
    run.expect_call(&call("alarm_control_panel", "alarm_disarm", HOUSE));
    assert_eq!(run.state(HOUSE), "disarmed");
    run.finish().await;
}

async fn mow_and_dock(ha: Ha) -> AutomationResult {
    ha.wait_until(MOWER.docked()).await;
    ha.call(&call("lawn_mower", "start_mowing", MOWER)).await?;
    ha.wait_until(MOWER.mowing()).await;
    ha.call(&call("lawn_mower", "pause", MOWER)).await?;
    ha.wait_until(MOWER.paused()).await;
    ha.call(&call("lawn_mower", "dock", MOWER)).await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_mower_does_what_it_is_told() {
    let run = Scenario::new()
        .state(MOWER, LawnMowerActivity::Docked)
        .devices_obey()
        .automation("mow_and_dock", mow_and_dock)
        .start()
        .await;
    run.expect_calls([
        call("lawn_mower", "start_mowing", MOWER),
        call("lawn_mower", "pause", MOWER),
        call("lawn_mower", "dock", MOWER),
    ]);
    assert_eq!(run.state(MOWER), "docked");
    run.finish().await;
}

fn eco_at_50() -> ServiceCall {
    ServiceCall::new("water_heater", "set_temperature")
        .target(BOILER)
        .field("temperature", 50)
        .field("operation_mode", "eco")
}

fn away() -> ServiceCall {
    ServiceCall::new("water_heater", "set_away_mode")
        .target(BOILER)
        .field("away_mode", true)
}

async fn save(ha: Ha) -> AutomationResult {
    ha.wait_until(BOILER.mode_is(WaterHeaterMode::Performance))
        .await;
    ha.call(&eco_at_50()).await?;
    ha.call(&away()).await?;
    ha.wait_until(BOILER.mode_is(WaterHeaterMode::Eco)).await;
    ha.call(&call("water_heater", "turn_off", BOILER)).await?;
    ha.wait_until(BOILER.off()).await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_water_heater_takes_its_mode_temperature_and_off() {
    let run = Scenario::new()
        .state(
            BOILER,
            water_heater(WaterHeaterMode::Performance)
                .current(48.5)
                .target(60.0),
        )
        .devices_obey()
        .automation("save", save)
        .start()
        .await;
    run.expect_calls([
        eco_at_50(),
        away(),
        call("water_heater", "turn_off", BOILER),
    ]);
    assert_eq!(run.state(BOILER), "off");
    assert_eq!(run.attribute::<f64>(BOILER, "temperature"), Some(50.0));
    assert_eq!(
        run.attribute::<f64>(BOILER, "current_temperature"),
        Some(48.5)
    );
    assert_eq!(
        run.attribute::<String>(BOILER, "away_mode").as_deref(),
        Some("on")
    );
    run.finish().await;
}

fn at_45() -> ServiceCall {
    ServiceCall::new("humidifier", "set_humidity")
        .target(DRYER)
        .field("humidity", 45)
}

fn boost() -> ServiceCall {
    ServiceCall::new("humidifier", "set_mode")
        .target(DRYER)
        .field("mode", "boost")
}

async fn dry(ha: Ha) -> AutomationResult {
    ha.wait_until(DRYER.off()).await;
    ha.call(&call("humidifier", "turn_on", DRYER)).await?;
    ha.call(&at_45()).await?;
    ha.call(&boost()).await?;
    ha.wait_until(DRYER.mode_is("boost")).await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_humidifier_turns_on_and_takes_its_humidity_and_mode() {
    let run = Scenario::new()
        .state(DRYER, off().attr("device_class", "dehumidifier"))
        .devices_obey()
        .automation("dry", dry)
        .start()
        .await;
    run.expect_calls([call("humidifier", "turn_on", DRYER), at_45(), boost()]);
    assert_eq!(run.state(DRYER), "on");
    assert_eq!(run.attribute::<f64>(DRYER, "humidity"), Some(45.0));
    assert_eq!(
        run.attribute::<String>(DRYER, "mode").as_deref(),
        Some("boost")
    );
    run.set(
        DRYER,
        on().attr("action", "drying")
            .attr("device_class", "dehumidifier"),
    )
    .await;
    let dryer = HumidifierState::decode(&Arc::new(run.raw_state(DRYER))).expect("on or off");
    assert!(dryer.is_drying() && dryer.is_dehumidifier());
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_status_is_shown_as_its_text() {
    let run = Scenario::new()
        .state(HOUSE, AlarmControlPanelStatus::Triggered)
        .state(MOWER, LawnMowerActivity::Error)
        .start()
        .await;
    assert_eq!(run.state(HOUSE), "triggered");
    assert_eq!(run.state(MOWER), "error");
    assert!(run.raw_state(MOWER).attributes.is_empty());
    run.finish().await;
}
