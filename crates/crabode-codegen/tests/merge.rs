//! Merging a new snapshot with the previous one: the file must not change with what happens to be on,
//! off or unavailable while it is taken.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use crabode_codegen::schema::{Capability, JsonType, StateKind};
use crabode_codegen::{RawDump, Snapshot};
use serde_json::{Value, json};

fn fixture_raw() -> RawDump {
    RawDump::from_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw"))
        .expect("the fixture loads")
}

fn snapshot(raw: &RawDump) -> Snapshot {
    Snapshot::from_raw(raw).expect("the dump converts").0
}

/// The snapshot of `raw` merged with `previous`.
fn merged(raw: &RawDump, previous: &Snapshot) -> Snapshot {
    let mut now = snapshot(raw);
    now.merge_previous(previous);
    now
}

/// The state object of an entity, to change it.
fn state<'a>(raw: &'a mut RawDump, entity_id: &str) -> &'a mut Value {
    raw.states
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|state| state["entity_id"] == entity_id)
        .unwrap_or_else(|| panic!("no state for {entity_id}"))
}

fn remove_state(raw: &mut RawDump, entity_id: &str) {
    let states = raw.states.as_array_mut().unwrap();
    let before = states.len();
    states.retain(|state| state["entity_id"] != entity_id);
    assert_eq!(states.len(), before - 1, "no state for {entity_id}");
}

fn registry_entry<'a>(raw: &'a mut RawDump, entity_id: &str) -> &'a mut Value {
    raw.entity_registry
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["entity_id"] == entity_id)
        .unwrap_or_else(|| panic!("no registry entry for {entity_id}"))
}

fn list(items: &[&str]) -> Capability {
    Capability::List(items.iter().map(|&item| item.to_owned()).collect())
}

/// The fixture with the porch light switched off: Home Assistant then reports `null` for everything
/// that only a light that is on has.
fn with_porch_light_off() -> RawDump {
    let mut raw = fixture_raw();
    let light = state(&mut raw, "light.porch");
    light["state"] = json!("off");
    for attribute in [
        "brightness",
        "color_mode",
        "hs_color",
        "rgb_color",
        "xy_color",
        "effect",
    ] {
        assert!(!light["attributes"][attribute].is_null());
        light["attributes"][attribute] = json!(null);
    }
    raw
}

#[test]
fn merging_a_snapshot_with_itself_changes_nothing() {
    let first = snapshot(&fixture_raw());
    let again = merged(&fixture_raw(), &first);
    assert_eq!(again, first);
    assert_eq!(again.to_json_string(), first.to_json_string());
}

#[test]
fn a_light_gives_the_same_snapshot_on_and_off() {
    let on = snapshot(&fixture_raw());
    let off = snapshot(&with_porch_light_off());

    // Taken alone, the two moments look different.
    assert_ne!(off.to_json_string(), on.to_json_string());
    assert_eq!(
        off.entities["light.porch"].attributes["brightness"],
        JsonType::Null
    );
    assert_eq!(
        on.entities["light.porch"].attributes["brightness"],
        JsonType::Number
    );

    // Off after on: what was known stays known.
    let off_after_on = merged(&with_porch_light_off(), &on);
    assert_eq!(
        off_after_on.to_json_string().as_bytes(),
        on.to_json_string().as_bytes()
    );
    // On after off: now it is known.
    let on_after_off = merged(&fixture_raw(), &off);
    assert_eq!(
        on_after_off.to_json_string().as_bytes(),
        on.to_json_string().as_bytes()
    );
    // And it stays that way however often the light is switched.
    let off_again = merged(&with_porch_light_off(), &on_after_off);
    assert_eq!(
        off_again.to_json_string().as_bytes(),
        on.to_json_string().as_bytes()
    );
}

#[test]
fn an_unavailable_entity_gives_the_same_snapshot_as_an_available_one() {
    let available = snapshot(&fixture_raw());

    // Unavailable: Home Assistant keeps what the entity can do and drops what it currently does.
    let mut raw = fixture_raw();
    let climate = state(&mut raw, "climate.studio");
    climate["state"] = json!("unavailable");
    let attributes = climate["attributes"].as_object_mut().unwrap();
    for attribute in [
        "current_temperature",
        "temperature",
        "humidity",
        "hvac_action",
        "preset_mode",
    ] {
        assert!(attributes.remove(attribute).is_some(), "{attribute}");
    }
    let unavailable = snapshot(&raw);
    assert_ne!(unavailable.to_json_string(), available.to_json_string());
    assert_eq!(
        merged(&raw, &available).to_json_string().as_bytes(),
        available.to_json_string().as_bytes()
    );
    assert_eq!(
        merged(&fixture_raw(), &unavailable)
            .to_json_string()
            .as_bytes(),
        available.to_json_string().as_bytes()
    );

    // Not loaded yet after a restart: only a few restored attributes, none of the capabilities.
    let mut raw = fixture_raw();
    state(&mut raw, "climate.studio")["attributes"] = json!({
        "friendly_name": "Studio thermostat", "supported_features": 441, "restored": true,
    });
    let restored = merged(&raw, &available);
    let (now, before) = (
        &restored.entities["climate.studio"],
        &available.entities["climate.studio"],
    );
    assert_eq!(now.capabilities, before.capabilities);
    assert_eq!(now.attributes["hvac_action"], JsonType::String);
    assert_eq!(now.attributes["restored"], JsonType::Boolean);
    assert_eq!(
        snapshot(&raw).entities["climate.studio"].capabilities.len(),
        0
    );
}

#[test]
fn an_entity_without_a_state_gives_the_same_snapshot_as_with_one() {
    let with_state = snapshot(&fixture_raw());

    let mut raw = fixture_raw();
    remove_state(&mut raw, "sensor.attic_temperature");
    remove_state(&mut raw, "input_select.house_mode");
    let without_state = snapshot(&raw);
    let bare = &without_state.entities["sensor.attic_temperature"];
    assert_eq!(
        (bare.state_kind, bare.unit_of_measurement.as_deref()),
        (None, None)
    );
    assert!(
        without_state.entities["input_select.house_mode"]
            .capabilities
            .is_empty()
    );

    let after = merged(&raw, &with_state);
    assert_eq!(
        after.to_json_string().as_bytes(),
        with_state.to_json_string().as_bytes()
    );
    let sensor = &after.entities["sensor.attic_temperature"];
    assert_eq!(sensor.state_kind, Some(StateKind::Numeric));
    assert_eq!(sensor.unit_of_measurement.as_deref(), Some("°C"));
    assert_eq!(sensor.device_class.as_deref(), Some("temperature"));

    // The other way round: first seen without a state, then with one.
    assert_eq!(
        merged(&fixture_raw(), &without_state)
            .to_json_string()
            .as_bytes(),
        with_state.to_json_string().as_bytes()
    );
}

#[test]
fn a_reordered_option_list_keeps_its_order_and_a_new_option_shows_up() {
    let before = snapshot(&fixture_raw());
    let options = |snapshot: &Snapshot| {
        snapshot.entities["input_select.house_mode"].capabilities["options"].clone()
    };
    assert_eq!(options(&before), list(&["Home", "Away", "Night"]));

    // The same options in another order: nothing changes.
    let mut raw = fixture_raw();
    state(&mut raw, "input_select.house_mode")["attributes"]["options"] =
        json!(["Night", "Home", "Away"]);
    assert_eq!(options(&snapshot(&raw)), list(&["Night", "Home", "Away"]));
    let after = merged(&raw, &before);
    assert_eq!(
        after.to_json_string().as_bytes(),
        before.to_json_string().as_bytes()
    );

    // A new option: the list is the one Home Assistant has now.
    state(&mut raw, "input_select.house_mode")["attributes"]["options"] =
        json!(["Night", "Vacation", "Home", "Away"]);
    assert_eq!(
        options(&merged(&raw, &before)),
        list(&["Night", "Vacation", "Home", "Away"])
    );

    // An option that is gone is gone.
    state(&mut raw, "input_select.house_mode")["attributes"]["options"] = json!(["Away", "Home"]);
    assert_eq!(options(&merged(&raw, &before)), list(&["Away", "Home"]));

    // A limit that changed is the new one.
    state(&mut raw, "number.studio_speaker_bass")["attributes"]["max"] = json!(12);
    let bass = &merged(&raw, &before).entities["number.studio_speaker_bass"];
    assert_eq!(bass.capabilities["max"].as_f64(), Some(12.0));
    assert_eq!(bass.capabilities["min"].as_f64(), Some(-10.0));
}

#[test]
fn attribute_types_are_joined() {
    let before = snapshot(&fixture_raw());

    let mut raw = fixture_raw();
    let attributes = state(&mut raw, "vacuum.cellar_robot")["attributes"]
        .as_object_mut()
        .unwrap();
    attributes.insert("battery_level".to_owned(), json!("full"));
    attributes.remove("fan_speed");
    attributes.insert("error".to_owned(), json!(null));
    let after = merged(&raw, &before);
    let robot = &after.entities["vacuum.cellar_robot"];

    // A number before and a string now.
    assert_eq!(robot.attributes["battery_level"], JsonType::Mixed);
    // Not there now, but it was.
    assert_eq!(robot.attributes["fan_speed"], JsonType::String);
    // New, and nothing known about it yet.
    assert_eq!(robot.attributes["error"], JsonType::Null);

    // `mixed` stays, and survives the file.
    let later = merged(&fixture_raw(), &after);
    assert_eq!(
        later.entities["vacuum.cellar_robot"].attributes["battery_level"],
        JsonType::Mixed
    );
    let text = after.to_json_string();
    assert!(text.contains("\"battery_level\": \"mixed\""));
    assert_eq!(Snapshot::from_json_str(&text).unwrap(), after);
}

#[test]
fn what_is_gone_from_home_assistant_is_gone_from_the_snapshot() {
    let before = snapshot(&fixture_raw());

    let mut raw = fixture_raw();
    remove_state(&mut raw, "vacuum.cellar_robot");
    raw.entity_registry
        .as_array_mut()
        .unwrap()
        .retain(|entry| entry["entity_id"] != "vacuum.cellar_robot");
    raw.services.as_object_mut().unwrap().remove("acme_heater");
    raw.area_registry
        .as_array_mut()
        .unwrap()
        .retain(|area| area["area_id"] != "garden");
    let after = merged(&raw, &before);

    assert!(before.entities.contains_key("vacuum.cellar_robot"));
    assert!(!after.entities.contains_key("vacuum.cellar_robot"));
    assert!(!after.services.contains_key("acme_heater"));
    assert!(!after.areas.contains_key("garden"));
    assert_eq!(after.entities.len(), before.entities.len() - 1);
}

#[test]
fn another_integration_under_the_same_id_starts_from_nothing() {
    let before = snapshot(&fixture_raw());

    // The thermostat was replaced: same entity id, another integration, not loaded yet.
    let mut raw = fixture_raw();
    registry_entry(&mut raw, "climate.studio")["platform"] = json!("other_climate");
    remove_state(&mut raw, "climate.studio");
    let after = merged(&raw, &before);
    let climate = &after.entities["climate.studio"];
    assert_eq!(climate.platform.as_deref(), Some("other_climate"));
    assert!(climate.capabilities.is_empty() && climate.attributes.is_empty());
    assert_eq!(climate.state_kind, None);

    // What comes from the registry is always as it is now.
    let mut raw = fixture_raw();
    remove_state(&mut raw, "sensor.attic_temperature");
    registry_entry(&mut raw, "sensor.attic_temperature")["area_id"] = json!("cellar");
    registry_entry(&mut raw, "sensor.attic_temperature")["hidden_by"] = json!("user");
    let sensor = &merged(&raw, &before).entities["sensor.attic_temperature"];
    assert_eq!(sensor.area_id.as_deref(), Some("cellar"));
    assert!(sensor.hidden);
    assert_eq!(sensor.unit_of_measurement.as_deref(), Some("°C"));
}
