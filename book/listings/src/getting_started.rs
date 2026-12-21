//! The listings of "Getting started" (chapter 1).

#![cfg(test)]

use crate::generated;

// ANCHOR: names
use crabode::prelude::*;
use crabode::{AreaId, FloorId, LabelId};
use generated::entities::{binary_sensor, light, sensor};
use generated::{areas, floors, labels};

const PORCH: Light = light::PORCH;
const PORCH_MOTION: BinarySensor = binary_sensor::PORCH_MOTION;
const OUTDOOR_TEMPERATURE: Sensor<f64> = sensor::OUTDOOR_TEMPERATURE;

const PORCH_AREA: AreaId = areas::porch::AREA;
const PORCH_LIGHTS: &[Light] = areas::porch::light::ALL;
const GROUND_FLOOR: FloorId = floors::GROUND_FLOOR;
const OUTDOOR: LabelId = labels::OUTDOOR;
// ANCHOR_END: names

// ANCHOR: services
use generated::prelude::*;
use generated::services;

fn porch_on() -> services::light::TurnOn {
    PORCH.turn_on().brightness_pct(80)
}

fn every_light_of_the_porch_off() -> services::light::TurnOff {
    PORCH_LIGHTS.turn_off()
}

fn the_whole_porch_off() -> services::light::TurnOff {
    services::light::TurnOff::new(PORCH_AREA)
}
// ANCHOR_END: services

use crabode::call::ToServiceCall;

#[test]
fn the_names_are_the_ids_of_home_assistant() {
    assert_eq!(PORCH.id().to_string(), "light.porch");
    assert_eq!(PORCH_MOTION.id().to_string(), "binary_sensor.porch_motion");
    assert_eq!(
        OUTDOOR_TEMPERATURE.id().to_string(),
        "sensor.outdoor_temperature"
    );
    assert_eq!(PORCH_AREA, AreaId::new("porch"));
    assert_eq!(GROUND_FLOOR, FloorId::new("ground_floor"));
    assert_eq!(OUTDOOR, LabelId::new("outdoor"));
    assert_eq!(PORCH_LIGHTS, [PORCH]);
    assert_eq!(areas::porch::light::PORCH, PORCH);
}

#[test]
fn the_services_are_typed_calls() {
    let on = porch_on().to_service_call();
    assert_eq!((on.domain(), on.service()), ("light", "turn_on"));
    assert_eq!(on.service_data()["brightness_pct"], 80);

    let off = every_light_of_the_porch_off().to_service_call();
    assert_eq!((off.domain(), off.service()), ("light", "turn_off"));

    let area = the_whole_porch_off().to_service_call();
    assert_eq!((area.domain(), area.service()), ("light", "turn_off"));
    let target = crabode::serde_json::to_value(area.target_ref().unwrap()).unwrap();
    assert_eq!(target, crabode::serde_json::json!({"area_id": ["porch"]}));
}
