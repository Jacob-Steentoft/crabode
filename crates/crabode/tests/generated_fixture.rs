//! The generator's committed output, compiled with this crate as the only crate of the
//! framework this test can name: code that is generated for a program that depends on
//! `crabode` alone compiles and works.

#![allow(clippy::unwrap_used)]

#[path = "../../crabode-codegen/tests/fixtures/generated/mod.rs"]
#[deny(clippy::pedantic)]
mod generated;

use crabode::entity::{EntityId, Light, Sensor};
use crabode::service::ServiceCall;
use crabode::{AreaId, Reading, StateCache};
use generated::prelude::*;
use generated::{areas, entities, services};
use serde_json::json;

const _: Light = entities::light::PORCH;
const _: Sensor<f64> = entities::sensor::ATTIC_TEMPERATURE;
const _: &[EntityId] = areas::attic::sensor::ALL;
const _: AreaId = areas::porch::AREA;

#[test]
fn generated_services_build_the_call_of_the_runtime() {
    let call = ServiceCall::of(&entities::light::PORCH.turn_on().brightness_pct(50));
    assert_eq!(call.domain(), "light");
    assert_eq!(call.service(), "turn_on");
    assert_eq!(call.service_data(), &json!({"brightness_pct": 50}));
    assert_eq!(
        call.target_ref().unwrap().entity_ids(),
        [EntityId::new("light.porch")]
    );
    let _: services::light::TurnOn = entities::light::PORCH.turn_on();
}

#[test]
fn a_generated_handle_of_a_domain_the_runtime_has_none_for_reads_text() {
    let mut cache = StateCache::new();
    cache
        .apply(&json!({"a": {"camera.porch": {
            "s": "idle",
            "a": {},
            "c": "01JF0000000000000000000000",
            "lc": 1_797_500_000.25,
        }}}))
        .unwrap();
    assert_eq!(entities::camera::PORCH.id(), EntityId::new("camera.porch"));
    let Reading::Value(state) = cache.get(entities::camera::PORCH) else {
        panic!("the camera has no value");
    };
    assert_eq!(state.state(), "idle");
}
