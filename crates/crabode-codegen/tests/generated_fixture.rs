//! The committed output for the fixture home, mounted as a module and used with the runtime: the
//! generated code compiles (under the lints of this workspace and `clippy::pedantic`, with
//! warnings as errors in the clippy run), reads states through the typed API and describes service
//! calls. The files are the ones
//! `tests/generate.rs` holds the generator to.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value
)]

#[path = "fixtures/generated/mod.rs"]
#[deny(clippy::pedantic)]
mod generated;

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use crabode::entity::{EntityId, GenericEntity, Light, Sensor, Switch, TypedEntity};
use crabode::service::{ResponseKind, Rgb, Service, ServiceCall, Target};
use crabode::state::WaterHeaterMode;
use crabode::{AreaId, FloorId, LabelId, Reading, StateCache, Timestamp};
use crabode_codegen::{RawDump, Snapshot};
use generated::prelude::*;
use generated::{areas, entities, floors, labels, services};
use serde_json::{Value, json};

// The types are part of the output: these lines do not compile if one changes.
const _: Light = entities::light::PORCH;
const _: Light = entities::light::ALL_;
const _: Sensor<f64> = entities::sensor::ATTIC_TEMPERATURE;
const _: Sensor<f64> = entities::sensor::_3D_PRINTER_POWER;
const _: Sensor<String> = entities::sensor::ATTIC_HEATER_MODE;
const _: Sensor<Timestamp> = entities::sensor::PORCH_LAST_MOTION;
const _: entities::camera::Camera = entities::camera::PORCH;
const _: &[Light] = entities::light::ALL;
const _: &[EntityId] = entities::sensor::ALL;
const _: &[entities::water_heater::WaterHeater] = entities::water_heater::ALL;
const _: AreaId = areas::porch::AREA;
const _: &str = areas::porch::NAME;
const _: &[Switch] = areas::r#box::switch::ALL;
const _: &[EntityId] = areas::attic::sensor::ALL;
const _: FloorId = floors::STREET_LEVEL;
const _: LabelId = labels::NIGHT_MODE;

fn entry(state: &str, attributes: Value) -> Value {
    json!({"s": state, "a": attributes, "c": "01JF0000000000000000000000", "lc": 1_797_500_000.25})
}

/// A cache after the first event of `subscribe_entities`, with a few of the fixture's entities.
fn cache() -> StateCache {
    let mut cache = StateCache::new();
    cache
        .apply(&json!({"a": {
            "light.porch": entry("on", json!({"brightness": 128, "color_mode": "brightness"})),
            "light.studio_ceiling": entry("off", json!({})),
            "light.all": entry("on", json!({})),
            "sensor.attic_temperature": entry("17.5", json!({"unit_of_measurement": "°C"})),
            "sensor.attic_heater_mode": entry("eco", json!({})),
            "sensor.porch_last_motion": entry("2026-01-05T06:30:00+00:00", json!({})),
            "sensor.3d_printer_power": entry("unavailable", json!({})),
            "switch.box_heater": entry("off", json!({})),
            "camera.porch": entry("idle", json!({})),
        }}))
        .expect("a well-formed first event");
    cache
}

#[test]
fn a_generated_constant_reads_the_typed_state_of_its_domain() {
    let cache = cache();

    match cache.get(entities::light::PORCH) {
        Reading::Value(porch) => {
            assert!(porch.is_on());
            assert_eq!(porch.brightness_percent(), Some(50));
        }
        other => panic!("the porch light has no value: {other:?}"),
    }
    assert!(
        cache
            .get(entities::light::STUDIO_CEILING)
            .is_and(crabode::state::LightState::is_off)
    );
    // The entity called `all` got another name; `ALL` is the list.
    assert!(
        cache
            .get(entities::light::ALL_)
            .is_and(crabode::state::LightState::is_on)
    );

    // A number, a text and a point in time, each read as its type.
    assert!(
        cache
            .get(entities::sensor::ATTIC_TEMPERATURE)
            .is_and(|attic| *attic.value() < 18.0)
    );
    assert!(
        cache
            .get(entities::sensor::ATTIC_HEATER_MODE)
            .is_and(|mode| mode.value() == "eco")
    );
    let motion: Timestamp = "2026-01-05T06:30:00Z".parse().expect("a point in time");
    assert!(
        cache
            .get(entities::sensor::PORCH_LAST_MOTION)
            .is_and(|last| *last.value() == motion)
    );
    assert!(
        cache
            .get(entities::sensor::_3D_PRINTER_POWER)
            .is_unavailable()
    );
    // In the snapshot, not in this cache.
    assert!(cache.get(entities::sensor::STUDIO_CO2).is_missing());

    // A domain without a typed handle is read as text.
    assert!(
        cache
            .get(entities::camera::PORCH)
            .is_and(|camera| camera.state() == "idle")
    );
}

#[test]
fn all_lists_the_entities_of_a_module() {
    let cache = cache();

    let on: Vec<Light> = entities::light::ALL
        .iter()
        .copied()
        .filter(|light| cache.get(*light).is_and(crabode::state::LightState::is_on))
        .collect();
    assert_eq!(on, [entities::light::ALL_, entities::light::PORCH]);

    // Sensors are of several types, so their list is of entity ids.
    assert_eq!(entities::sensor::ALL.len(), 11);
    let known: Vec<&str> = entities::sensor::ALL
        .iter()
        .filter(|id| cache.contains(**id))
        .map(EntityId::as_str)
        .collect();
    assert_eq!(
        known,
        [
            "sensor.3d_printer_power",
            "sensor.attic_heater_mode",
            "sensor.attic_temperature",
            "sensor.porch_last_motion"
        ]
    );

    // Every list is in the domain it says, with the handle type the runtime has for that domain.
    fn domain_of<E: TypedEntity>(_: &[E]) -> &'static str {
        E::DOMAIN
    }
    assert_eq!(domain_of(entities::light::ALL), "light");
    assert_eq!(domain_of(entities::switch::ALL), "switch");
    assert_eq!(domain_of(entities::binary_sensor::ALL), "binary_sensor");
    assert!(
        entities::switch::ALL
            .iter()
            .all(|switch| switch.id().domain() == "switch")
    );
    assert!(
        entities::camera::ALL
            .iter()
            .all(|camera| camera.id().domain() == "camera")
    );
}

#[test]
fn an_area_module_has_the_id_the_name_and_the_same_constants() {
    let cache = cache();

    assert_eq!(areas::porch::AREA.as_str(), "porch");
    assert_eq!(areas::porch::NAME, "Porch");
    assert_eq!(areas::porch::light::PORCH, entities::light::PORCH);
    assert_eq!(areas::porch::light::ALL, [entities::light::PORCH]);
    assert!(
        areas::porch::light::ALL
            .iter()
            .all(|light| { cache.get(*light).is_and(crabode::state::LightState::is_on) })
    );
    assert_eq!(areas::porch::camera::PORCH, entities::camera::PORCH);
    assert_eq!(
        areas::attic::sensor::ALL,
        [
            entities::sensor::ATTIC_HEATER_MODE.id(),
            entities::sensor::ATTIC_TEMPERATURE.id()
        ]
    );
    assert!(
        cache
            .get(areas::attic::sensor::ATTIC_TEMPERATURE)
            .has_value()
    );

    // An area whose id is a Rust keyword, and an area with nothing in it.
    assert_eq!(areas::r#box::AREA.as_str(), "box");
    assert_eq!(areas::r#box::NAME, "Box");
    assert!(
        cache
            .get(areas::r#box::switch::BOX_HEATER)
            .is_and(crabode::state::OnOffState::is_off)
    );
    assert_eq!(areas::garden::AREA.to_string(), "garden");

    assert_eq!(floors::STREET_LEVEL.as_str(), "street_level");
    assert_eq!(floors::BASEMENT.as_str(), "basement");
    assert_eq!(labels::NIGHT_MODE.as_str(), "night_mode");
    assert_eq!(labels::ENERGY.as_str(), "energy");
}

// ---------------------------------------------------------------------------------------------
// Service calls
// ---------------------------------------------------------------------------------------------

/// The `call_service` command a typed call becomes.
fn command(call: &impl Service) -> Value {
    ServiceCall::of(call).to_command()
}

#[test]
fn a_service_is_a_method_of_its_handle_and_becomes_the_exact_command() {
    assert_eq!(
        command(&entities::light::PORCH.turn_on().brightness_pct(50)),
        json!({
            "domain": "light",
            "service": "turn_on",
            "service_data": {"brightness_pct": 50},
            "target": {"entity_id": ["light.porch"]},
        })
    );
    // The same call, written out.
    assert_eq!(
        entities::light::PORCH.turn_on().brightness_pct(50),
        services::light::TurnOn::new(entities::light::PORCH).brightness_pct(50)
    );
    // Lists of handles of one type: an array, a slice, a vector.
    let both = json!({
        "domain": "light",
        "service": "turn_off",
        "service_data": {"transition": 2},
        "target": {"entity_id": ["light.porch", "light.studio_ceiling"]},
    });
    let (porch, studio) = (entities::light::PORCH, entities::light::STUDIO_CEILING);
    assert_eq!(command(&[porch, studio].turn_off().transition(2)), both);
    let list: Vec<Light> = Vec::from([porch, studio]);
    assert_eq!(command(&list.turn_off().transition(2)), both);
    assert_eq!(
        command(&areas::porch::light::ALL.turn_off()),
        json!({
            "domain": "light",
            "service": "turn_off",
            "target": {"entity_id": ["light.porch"]},
        })
    );
    assert_eq!(
        command(&entities::switch::BOX_HEATER.toggle()),
        json!({
            "domain": "switch",
            "service": "toggle",
            "target": {"entity_id": ["switch.box_heater"]},
        })
    );
}

#[test]
fn a_service_is_aimed_at_areas_floors_labels_and_entity_ids_too() {
    type TurnOn = services::light::TurnOn;
    let target = |call: TurnOn| command(&call)["target"].clone();
    assert_eq!(
        target(TurnOn::new(areas::porch::AREA)),
        json!({"area_id": ["porch"]})
    );
    assert_eq!(
        target(TurnOn::new([floors::STREET_LEVEL, floors::BASEMENT])),
        json!({"floor_id": ["street_level", "basement"]})
    );
    assert_eq!(
        target(TurnOn::new(labels::NIGHT_MODE)),
        json!({"label_id": ["night_mode"]})
    );
    assert_eq!(
        target(TurnOn::new(
            Target::new()
                .entity(entities::light::PORCH)
                .area(areas::attic::AREA)
        )),
        json!({"entity_id": ["light.porch"], "area_id": ["attic"]})
    );
    // An entity id is the way around the check of the domain, for a mixed list too.
    assert_eq!(
        target(TurnOn::new([
            entities::light::PORCH.id(),
            entities::switch::BOX_HEATER.id()
        ])),
        json!({"entity_id": ["light.porch", "switch.box_heater"]})
    );

    // A service without a restriction takes any handle.
    assert_eq!(
        command(&services::homeassistant::TurnOff::new(
            entities::switch::BOX_HEATER
        )),
        json!({
            "domain": "homeassistant",
            "service": "turn_off",
            "target": {"entity_id": ["switch.box_heater"]},
        })
    );
    let _ = services::homeassistant::TurnOff::new(entities::camera::PORCH);
    let _ = services::homeassistant::TurnOff::new(entities::sensor::ATTIC_TEMPERATURE);
    let _ = services::homeassistant::TurnOff::new(areas::porch::AREA);
}

#[test]
fn a_service_without_a_target_has_none() {
    let restart = services::homeassistant::Restart::new();
    assert_eq!(restart, services::homeassistant::Restart::default());
    assert_eq!(restart.target(), None);
    assert_eq!(
        command(&restart),
        json!({"domain": "homeassistant", "service": "restart"})
    );
}

#[test]
fn required_fields_are_arguments_and_the_others_follow() {
    // A required field as the argument of the method of the handle.
    assert_eq!(
        command(&entities::select::CELLAR_ROBOT_CLEANING_MODE.select_option("cotton")),
        json!({
            "domain": "select",
            "service": "select_option",
            "service_data": {"option": "cotton"},
            "target": {"entity_id": ["select.cellar_robot_cleaning_mode"]},
        })
    );
    // A required duration, an enum, an entity and plain values; the target is a water heater, a
    // handle type that the generated code has made for the domain.
    let boost = services::acme_heater::Boost::new(
        entities::water_heater::ATTIC_HEATER,
        Duration::from_secs(90 * 60),
    )
    .mode(services::acme_heater::BoostMode::Eco)
    .outdoor_sensor(entities::sensor::ATTIC_TEMPERATURE)
    .temperature(60.5)
    .announce(true)
    .schedule(json!({"slots": [1, 2]}));
    assert_eq!(
        command(&boost),
        json!({
            "domain": "acme_heater",
            "service": "boost",
            "service_data": {
                "duration": {"hours": 1, "minutes": 30, "seconds": 0, "milliseconds": 0},
                "mode": "eco",
                "outdoor_sensor": "sensor.attic_temperature",
                "temperature": 60.5,
                "announce": true,
                "schedule": {"slots": [1, 2]},
            },
            "target": {"entity_id": ["water_heater.attic_heater"]},
        })
    );
    assert_eq!(services::acme_heater::BoostMode::Eco.as_str(), "eco");
}

#[test]
fn a_light_takes_colours_enums_and_a_constant() {
    let call = entities::light::PORCH
        .turn_on()
        .rgb_color([255, 100, 0])
        .color_temp_kelvin(2700)
        .flash(services::light::TurnOnFlash::Short)
        .color_name(services::light::TurnOnColorName::Cornflowerblue)
        .effect("colorloop")
        .white()
        .xy_color(json!([0.52, 0.43]));
    assert_eq!(
        Value::Object(call.data()),
        json!({
            "rgb_color": [255, 100, 0],
            "color_temp_kelvin": 2700,
            "flash": "short",
            "color_name": "cornflowerblue",
            "effect": "colorloop",
            "white": true,
            "xy_color": [0.52, 0.43],
        })
    );
    assert_eq!(
        entities::light::PORCH
            .turn_on()
            .rgb_color(Rgb::new(1, 2, 3)),
        entities::light::PORCH.turn_on().rgb_color((1, 2, 3))
    );
    // Nothing set: no data at all.
    assert!(entities::light::PORCH.turn_on().data().is_empty());
}

#[test]
fn a_service_says_whether_it_answers() {
    assert_eq!(services::light::TurnOn::RESPONSE, ResponseKind::None);
    assert_eq!(
        services::acme_heater::Boost::RESPONSE,
        ResponseKind::Optional
    );
    assert_eq!(
        services::weather::GetForecasts::RESPONSE,
        ResponseKind::Required
    );
    // One that only works with its answer asks for it; a field called `type` is `r#type`.
    let forecast =
        entities::weather::FORECAST.get_forecasts(services::weather::GetForecastsType::Daily);
    assert_eq!(
        command(&forecast),
        json!({
            "domain": "weather",
            "service": "get_forecasts",
            "service_data": {"type": "daily"},
            "target": {"entity_id": ["weather.forecast"]},
            "return_response": true,
        })
    );
    assert_eq!(
        command(&services::acme_heater::GetSchedule::new()),
        json!({"domain": "acme_heater", "service": "get_schedule", "return_response": true})
    );
    // One that can answer does when it is asked to.
    let boost =
        services::acme_heater::Boost::new(entities::water_heater::ATTIC_HEATER, Duration::ZERO);
    assert_eq!(command(&boost).get("return_response"), None);
    assert_eq!(
        ServiceCall::of(&boost).return_response(true).to_command()["return_response"],
        json!(true)
    );
}

/// An automation that keeps its lights in a list.
struct Hallway {
    lights: Vec<Light>,
}

impl Hallway {
    /// Behind `&self`: the list is looked at, not given away.
    fn off(&self) -> services::light::TurnOff {
        self.lights.turn_off()
    }
}

#[test]
fn a_list_that_is_only_borrowed_is_aimed_at_too() {
    let hallway = Hallway {
        lights: vec![entities::light::PORCH, entities::light::STUDIO_CEILING],
    };
    let both = json!({"entity_id": ["light.porch", "light.studio_ceiling"]});
    assert_eq!(command(&hallway.off())["target"], both);
    assert_eq!(command(&hallway.lights.turn_on())["target"], both);
    assert_eq!(
        command(&services::light::TurnOn::new(&hallway.lights))["target"],
        both
    );
    let slice: &[Light] = &hallway.lights;
    assert_eq!(command(&slice.turn_on())["target"], both);
    assert_eq!(hallway.lights.len(), 2);
    // An entity that is named twice is aimed at once.
    assert_eq!(
        command(&[entities::light::PORCH, entities::light::PORCH].turn_off())["target"],
        json!({"entity_id": ["light.porch"]})
    );
}

#[test]
fn a_number_is_whole_or_a_fraction_and_whole_numbers_are_sent_as_integers() {
    let porch = entities::light::PORCH;
    for (call, text) in [
        (porch.turn_on().transition(2), r#"{"transition":2}"#),
        (porch.turn_on().transition(0.5), r#"{"transition":0.5}"#),
        (porch.turn_on().transition(2.0), r#"{"transition":2}"#),
        (
            porch.turn_on().brightness_pct(50),
            r#"{"brightness_pct":50}"#,
        ),
        (
            porch.turn_on().brightness_step_pct(-10),
            r#"{"brightness_step_pct":-10}"#,
        ),
    ] {
        assert_eq!(Value::Object(call.data()).to_string(), text);
    }
    // A number that is none is `null`, and the call says which field it is.
    let call = ServiceCall::of(&porch.turn_on().transition(f64::NAN).brightness_pct(50));
    assert_eq!(call.null_fields(), ["transition"]);
    assert_eq!(
        ServiceCall::of(&porch.turn_on().transition(1)).null_fields(),
        [] as [&str; 0]
    );
}

#[test]
fn a_call_aimed_at_an_empty_list_says_so() {
    let nothing_on: Vec<Light> = Vec::new();
    let call = ServiceCall::of(&nothing_on.turn_off());
    assert!(call.has_empty_target());
    assert_eq!(
        call.to_command(),
        json!({"domain": "light", "service": "turn_off"})
    );
    assert!(!ServiceCall::of(&entities::light::PORCH.turn_off()).has_empty_target());
    assert!(!ServiceCall::of(&services::homeassistant::Restart::new()).has_empty_target());
}

fn runtime_water_heater(_: crabode::entity::WaterHeater) {}

#[test]
fn a_handle_type_keeps_its_path_when_the_runtime_takes_its_domain_over() {
    use entities::water_heater::WaterHeater;

    let attic: WaterHeater = entities::water_heater::ATTIC_HEATER;
    runtime_water_heater(attic);
    assert_eq!(WaterHeater::DOMAIN, "water_heater");
    assert_eq!(attic.id().as_str(), "water_heater.attic_heater");
    assert_eq!(attic.to_string(), "water_heater.attic_heater");
    assert_eq!(WaterHeater::from_id(attic.id()), Ok(attic));
    assert!(WaterHeater::from_id(entities::light::PORCH.id()).is_err());
    assert_eq!(
        WaterHeater::new("water_heater.cellar").id().object_id(),
        "cellar"
    );
    assert_eq!(
        serde_json::to_value(attic).unwrap(),
        json!("water_heater.attic_heater")
    );
    assert_eq!(EntityId::from(attic), attic.id());
    // Its state is the runtime's typed state.
    let mut cache = StateCache::new();
    cache
        .apply(&json!({"a": {"water_heater.attic_heater": entry("eco", json!({}))}}))
        .unwrap();
    assert!(
        cache
            .get(attic)
            .is_and(|heater| *heater.mode() == WaterHeaterMode::Eco)
    );

    // The services of its domain are its methods, like those of a light.
    let household = entities::notify::Notify::new("notify.household");
    assert_eq!(
        command(&household.send_message("Hello").title("Laundry")),
        json!({
            "domain": "notify",
            "service": "send_message",
            "service_data": {"message": "Hello", "title": "Laundry"},
            "target": {"entity_id": ["notify.household"]},
        })
    );
    // A service that is restricted to water heaters takes those, an entity id as the way around,
    // and nothing of another domain: `Boost::new(entities::camera::PORCH, ..)` does not compile,
    // and neither does a `GenericEntity`.
    let boost = services::acme_heater::Boost::new(attic, Duration::from_secs(60));
    assert_eq!(
        command(&boost)["target"],
        json!({"entity_id": ["water_heater.attic_heater"]})
    );
    let _ = services::acme_heater::Boost::new(entities::camera::PORCH.id(), Duration::ZERO);
    let _ =
        services::acme_heater::Boost::new(GenericEntity::new("camera.porch").id(), Duration::ZERO);
    // Without a restriction a generic handle is taken as it is.
    let _ = services::homeassistant::TurnOff::new(GenericEntity::new("camera.porch"));
}

/// The keys a call sends, with the service it is for.
fn sent<S: Service>(call: &S) -> (String, BTreeSet<String>) {
    (
        format!("{}.{}", S::DOMAIN, S::SERVICE),
        call.data().keys().cloned().collect(),
    )
}

/// Every service of the fixture, built with nothing but what it requires: what it sends are keys
/// that Home Assistant has for that service, and exactly the required ones. A key that the
/// generator had changed on the way would be refused by Home Assistant.
#[test]
fn every_service_of_the_fixture_sends_only_keys_the_service_has() {
    let raw = RawDump::from_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw"))
        .unwrap();
    let snapshot = Snapshot::from_raw(&raw).unwrap().0;

    let attic = entities::water_heater::ATTIC_HEATER;
    let porch = entities::light::PORCH;
    let calls = [
        sent(&services::acme_heater::Boost::new(
            attic,
            Duration::from_secs(1),
        )),
        sent(&services::acme_heater::GetSchedule::new()),
        sent(&services::climate::SetHvacMode::new(
            entities::climate::STUDIO,
            "heat",
        )),
        sent(&services::climate::SetTemperature::new(
            entities::climate::STUDIO,
        )),
        sent(&services::homeassistant::Restart::new()),
        sent(&services::homeassistant::TurnOff::new(porch)),
        sent(&services::light::TurnOff::new(porch)),
        sent(&services::light::TurnOn::new(porch)),
        sent(&services::media_player::SelectSource::new(
            entities::media_player::STUDIO_SPEAKER,
            "Radio",
        )),
        sent(&services::notify::SendMessage::new(
            entities::notify::Notify::new("notify.household"),
            "Hello",
        )),
        sent(&services::select::SelectOption::new(
            entities::select::CELLAR_ROBOT_CLEANING_MODE,
            "cotton",
        )),
        sent(&services::switch::Toggle::new(entities::switch::BOX_HEATER)),
        sent(&services::weather::GetForecasts::new(
            entities::weather::FORECAST,
            services::weather::GetForecastsType::Hourly,
        )),
    ];

    let mut expected = Vec::new();
    for (domain, services) in &snapshot.services {
        for (id, service) in services {
            let required: BTreeSet<String> = service
                .fields
                .iter()
                .filter(|(_, field)| field.required)
                .map(|(key, _)| key.clone())
                .collect();
            expected.push((format!("{domain}.{id}"), required));
        }
    }
    assert_eq!(calls.to_vec(), expected);
    assert_eq!(calls.len(), 13);
}
