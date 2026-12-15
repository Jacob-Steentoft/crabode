//! The committed output for the fixture home, mounted as a module and used with the runtime: the
//! generated code compiles (under the lints of this workspace, with warnings as errors in the clippy
//! run) and reads states through the typed API. The files are the ones `tests/generate.rs` holds the
//! generator to.

#[path = "fixtures/generated/mod.rs"]
mod generated;

use generated::{areas, entities, floors, labels};
use ha_runtime::entity::{EntityId, GenericEntity, Light, Sensor, Switch, TypedEntity};
use ha_runtime::{AreaId, FloorId, LabelId, Reading, StateCache, Timestamp};
use serde_json::{Value, json};

// The types are part of the output: these lines do not compile if one changes.
const _: Light = entities::light::PORCH;
const _: Light = entities::light::ALL_;
const _: Sensor<f64> = entities::sensor::ATTIC_TEMPERATURE;
const _: Sensor<f64> = entities::sensor::_3D_PRINTER_POWER;
const _: Sensor<String> = entities::sensor::ATTIC_HEATER_MODE;
const _: Sensor<Timestamp> = entities::sensor::PORCH_LAST_MOTION;
const _: GenericEntity = entities::camera::PORCH;
const _: &[Light] = entities::light::ALL;
const _: &[EntityId] = entities::sensor::ALL;
const _: &[GenericEntity] = entities::water_heater::ALL;
const _: AreaId = areas::porch::AREA;
const _: &str = areas::porch::NAME;
const _: &[Switch] = areas::r#box::switch::ALL;
const _: &[EntityId] = areas::attic::sensor::ALL;
const _: FloorId = floors::STREET_LEVEL;
const _: LabelId = labels::NIGHT_MODE;

fn entry(state: &str, attributes: Value) -> Value {
    json!({"s": state, "a": attributes, "c": "01JF0000000000000000000000", "lc": 1797500000.25})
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
            .is_and(|light| light.is_off())
    );
    // The entity called `all` got another name; `ALL` is the list.
    assert!(
        cache
            .get(entities::light::ALL_)
            .is_and(|light| light.is_on())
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
        .filter(|light| cache.get(*light).is_and(|state| state.is_on()))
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
            .all(|light| cache.get(*light).is_and(|state| state.is_on()))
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
            .is_and(|heater| heater.is_off())
    );
    assert_eq!(areas::garden::AREA.to_string(), "garden");

    assert_eq!(floors::STREET_LEVEL.as_str(), "street_level");
    assert_eq!(floors::BASEMENT.as_str(), "basement");
    assert_eq!(labels::NIGHT_MODE.as_str(), "night_mode");
    assert_eq!(labels::ENERGY.as_str(), "energy");
}
