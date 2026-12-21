//! Entity ids and handles. Every entity is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::any::type_name;
use std::collections::{BTreeSet, HashSet};

use crabode_runtime::entity::{
    AlarmControlPanel, Automation, BinarySensor, Button, Calendar, Climate, Counter, Cover, Date,
    Datetime, DeviceTracker, EntityId, Event, Fan, GenericEntity, Humidifier, InputBoolean,
    InputButton, InputDatetime, InputNumber, InputSelect, InputText, InvalidEntityId, LawnMower,
    Light, Lock, MediaPlayer, Number, Person, Remote, Scene, Schedule, Script, Select, Sensor, Sun,
    Switch, TYPED_DOMAINS, Text, Time, Timer, Todo, TypedEntity, Update, Vacuum, WaterHeater,
    Weather, WrongDomain, Zone,
};
use jiff::Timestamp;
use serde_json::json;

const PORCH: EntityId = EntityId::new("light.porch");
const PORCH_LIGHT: Light = Light::new("light.porch");
const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");
const WASHER_PROGRAMME: Sensor = Sensor::new("sensor.washer_programme");
const CELLAR_PUMP_LAST_RUN: Sensor<Timestamp> = Sensor::new("sensor.cellar_pump_last_run");
const SPRINKLER: GenericEntity = GenericEntity::new("valve.garden_sprinkler");

#[test]
fn an_entity_id_has_a_domain_and_an_object_id() {
    assert_eq!(PORCH.as_str(), "light.porch");
    assert_eq!(PORCH.domain(), "light");
    assert_eq!(PORCH.object_id(), "porch");
    assert_eq!(PORCH.to_string(), "light.porch");
    assert_eq!(format!("{PORCH:?}"), "EntityId(light.porch)");
    assert_eq!(PORCH, "light.porch");

    let odd = EntityId::new("input_boolean.guest_mode_2");
    assert_eq!(odd.domain(), "input_boolean");
    assert_eq!(odd.object_id(), "guest_mode_2");
}

#[test]
fn entity_ids_compare_hash_and_order_like_their_text() {
    let garage = EntityId::new("light.garage");
    let parsed = EntityId::parse("light.porch").expect("a valid id");
    assert_eq!(parsed, PORCH);
    assert_ne!(garage, PORCH);
    assert!(garage < PORCH);

    let set: HashSet<EntityId> = [PORCH, parsed, garage].into();
    assert_eq!(set.len(), 2);
    // `Borrow<str>`: a set of ids can be asked with plain text.
    assert!(set.contains("light.garage"));
    let ordered: BTreeSet<EntityId> = [PORCH, garage].into();
    assert_eq!(ordered.into_iter().collect::<Vec<_>>(), [garage, PORCH]);
}

#[test]
fn parse_refuses_what_is_not_an_entity_id() {
    let cases = [
        ("", InvalidEntityId::NoDot),
        ("porch", InvalidEntityId::NoDot),
        ("light.porch.lamp", InvalidEntityId::SeveralDots),
        (".porch", InvalidEntityId::EmptyDomain),
        ("light.", InvalidEntityId::EmptyObjectId),
        ("Light.porch", InvalidEntityId::InvalidCharacter),
        ("light.porch lamp", InvalidEntityId::InvalidCharacter),
        ("light.porch-lamp", InvalidEntityId::InvalidCharacter),
        ("light.verandaé", InvalidEntityId::InvalidCharacter),
    ];
    for (text, problem) in cases {
        assert_eq!(EntityId::parse(text), Err(problem), "{text:?}");
        // The message says what is wrong without repeating the input.
        if !text.is_empty() {
            assert!(!problem.to_string().contains(text), "{text:?}");
        }
    }
}

#[test]
fn parse_keeps_each_id_once() {
    // Built at run time, so that neither is a literal.
    let text = format!("sensor.studio_{}", "humidity");
    let first = EntityId::parse(&text).expect("a valid id");
    let second = EntityId::parse(&text.clone()).expect("a valid id");
    assert_eq!(first, second);
    assert!(std::ptr::eq(first.as_str(), second.as_str()));
    assert_eq!(first.domain(), "sensor");
    assert_eq!(first.object_id(), "studio_humidity");
    drop(text);
    assert_eq!(second.as_str(), "sensor.studio_humidity");
}

#[test]
#[should_panic(expected = "invalid entity id")]
fn new_panics_on_a_malformed_id_outside_a_const() {
    let _ = EntityId::new("porch");
}

#[test]
#[should_panic(expected = "not in the `light` domain")]
fn a_handle_panics_on_another_domain_outside_a_const() {
    let _ = Light::new("switch.porch");
}

#[test]
#[should_panic(expected = "not in the `sensor` domain")]
fn a_sensor_panics_on_another_domain_outside_a_const() {
    let _ = Sensor::<f64>::new("binary_sensor.porch_motion");
}

#[test]
fn from_id_checks_the_domain() {
    assert_eq!(Light::from_id(PORCH), Ok(PORCH_LIGHT));
    assert_eq!(PORCH_LIGHT.id(), PORCH);
    assert_eq!(EntityId::from(PORCH_LIGHT), PORCH);

    let pump = EntityId::new("switch.cellar_pump");
    let error = Light::from_id(pump).expect_err("a switch is not a light");
    assert_eq!(
        error,
        WrongDomain {
            expected: "light",
            id: pump
        }
    );
    assert_eq!(
        error.to_string(),
        "`switch.cellar_pump` is not in the `light` domain"
    );
    assert_eq!(Switch::from_id(pump).map(|switch| switch.id()), Ok(pump));

    // A longer domain with the same start is another domain.
    let motion = EntityId::new("binary_sensor.porch_motion");
    assert!(Sensor::<f64>::from_id(motion).is_err());
    assert!(BinarySensor::from_id(motion).is_ok());
    assert!(Sensor::<String>::from_id(ATTIC_TEMPERATURE.id()).is_ok());
}

#[test]
fn a_generic_entity_takes_any_domain() {
    assert_eq!(SPRINKLER.id().domain(), "valve");
    assert_eq!(GenericEntity::from_id(PORCH).id(), PORCH);
    assert_eq!(
        GenericEntity::from(PORCH),
        GenericEntity::new("light.porch")
    );
}

#[test]
fn handles_are_copy_whatever_they_read() {
    // `String` and `Timestamp` readers are as `Copy` as the rest.
    let (a, b) = (WASHER_PROGRAMME, WASHER_PROGRAMME);
    assert_eq!(a, b);
    let as_number: Sensor<f64> = CELLAR_PUMP_LAST_RUN.cast();
    assert_eq!(as_number.id(), CELLAR_PUMP_LAST_RUN.id());
    assert_eq!(
        format!("{ATTIC_TEMPERATURE:?}"),
        "Sensor { id: EntityId(sensor.attic_temperature) }"
    );
}

#[test]
fn ids_and_handles_serialize_as_text() {
    assert_eq!(serde_json::to_value(PORCH).unwrap(), json!("light.porch"));
    assert_eq!(
        serde_json::to_value([PORCH_LIGHT]).unwrap(),
        json!(["light.porch"])
    );
    assert_eq!(
        serde_json::to_value(ATTIC_TEMPERATURE).unwrap(),
        json!("sensor.attic_temperature")
    );
    assert_eq!(
        serde_json::to_value(SPRINKLER).unwrap(),
        json!("valve.garden_sprinkler")
    );
    assert_eq!(PORCH_LIGHT.to_string(), "light.porch");
}

/// The row of `TYPED_DOMAINS` that the handle type `E` should have, checked against what
/// the type really accepts.
fn row<E: TypedEntity + std::fmt::Debug>() -> (&'static str, String) {
    let name = type_name::<E>();
    let name = name.split('<').next().expect("a type name");
    let name = name.rsplit("::").next().expect("a type name");

    let id = EntityId::parse(&format!("{}.studio_thing", E::DOMAIN)).expect("a valid id");
    let handle = E::from_id(id).expect("the handle accepts its own domain");
    assert_eq!(handle.id(), id);
    assert_eq!(id.domain(), E::DOMAIN);
    let other = EntityId::new("not_a_domain.studio_thing");
    assert!(E::from_id(other).is_err(), "{name} accepts any domain");

    (E::DOMAIN, name.to_owned())
}

#[test]
fn typed_domains_lists_exactly_the_handle_types() {
    let expected = [
        row::<Light>(),
        row::<Switch>(),
        row::<BinarySensor>(),
        row::<Sensor<f64>>(),
        row::<Climate>(),
        row::<MediaPlayer>(),
        row::<Select>(),
        row::<InputSelect>(),
        row::<InputBoolean>(),
        row::<InputNumber>(),
        row::<Number>(),
        row::<InputText>(),
        row::<Button>(),
        row::<InputButton>(),
        row::<Event>(),
        row::<Person>(),
        row::<DeviceTracker>(),
        row::<Vacuum>(),
        row::<Cover>(),
        row::<Fan>(),
        row::<Lock>(),
        row::<Scene>(),
        row::<Script>(),
        row::<Automation>(),
        row::<Sun>(),
        row::<Weather>(),
        row::<Timer>(),
        row::<Remote>(),
        row::<Update>(),
        row::<AlarmControlPanel>(),
        row::<WaterHeater>(),
        row::<Humidifier>(),
        row::<LawnMower>(),
        row::<Date>(),
        row::<Time>(),
        row::<Datetime>(),
        row::<Text>(),
        row::<InputDatetime>(),
        row::<Counter>(),
        row::<Schedule>(),
        row::<Zone>(),
        row::<Calendar>(),
        row::<Todo>(),
    ];
    assert_eq!(expected.len(), 43);
    assert_eq!(TYPED_DOMAINS.len(), expected.len());

    let table: BTreeSet<(&str, &str)> = TYPED_DOMAINS.iter().copied().collect();
    assert_eq!(table.len(), TYPED_DOMAINS.len(), "a row is listed twice");
    let domains: BTreeSet<&str> = TYPED_DOMAINS.iter().map(|(domain, _)| *domain).collect();
    assert_eq!(
        domains.len(),
        TYPED_DOMAINS.len(),
        "a domain is listed twice"
    );
    for (domain, name) in &expected {
        assert!(
            table.contains(&(*domain, name.as_str())),
            "TYPED_DOMAINS has no row ({domain}, {name})"
        );
    }
    // Every domain in the table is a well-formed domain.
    for (domain, _) in TYPED_DOMAINS {
        assert!(EntityId::parse(&format!("{domain}.x")).is_ok(), "{domain}");
    }
}

/// `define_handle!(.., toggles)` makes a handle that is on or off; the plain form does not.
mod toggles {
    use crabode_runtime::entity::Toggles;

    crabode_runtime::define_handle!(pub Siren, "siren", toggles);
    crabode_runtime::define_handle!(pub Camera, "camera");

    fn takes_toggles<E: Toggles>(entity: E) -> String {
        entity.id().to_string()
    }

    #[test]
    fn a_toggles_handle_is_marked_and_the_built_in_on_off_handles_are() {
        assert_eq!(takes_toggles(Siren::new("siren.hall")), "siren.hall");
        assert_eq!(
            takes_toggles(crabode_runtime::entity::Light::new("light.hall")),
            "light.hall"
        );
        assert_eq!(
            takes_toggles(crabode_runtime::entity::Switch::new("switch.hall")),
            "switch.hall"
        );
        // `Camera` is a handle too, and not marked: `takes_toggles(Camera::new(..))` does not compile.
        assert_eq!(Camera::new("camera.hall").id().to_string(), "camera.hall");
    }
}
