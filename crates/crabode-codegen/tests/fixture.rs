//! The fictional fixture home (`tests/fixtures/raw`) → snapshot.
//!
//! Besides what is tested here, the fixture is full of planted strings and numbers that stand for private
//! data (see `NEEDLES`). `tests/privacy.rs` is the thorough check; the one here is the plain one.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crabode_codegen::schema::{Capability, EntityId, JsonType, ResponseKind, Service, StateKind};
use crabode_codegen::{Error, RawDump, Snapshot, Warning, WarningKind};
use serde_json::{Value, json};

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw")
}

fn fixture_raw() -> RawDump {
    RawDump::from_dir(fixture_dir()).expect("the fixture loads")
}

fn fixture() -> (Snapshot, Vec<Warning>) {
    Snapshot::from_raw(&fixture_raw()).expect("the fixture converts")
}

fn service<'a>(snapshot: &'a Snapshot, domain: &str, name: &str) -> &'a Service {
    &snapshot.services[domain][name]
}

/// Field key → section, for every field.
fn layout(service: &Service) -> BTreeMap<&str, Option<&str>> {
    service
        .fields
        .iter()
        .map(|(key, field)| (key.as_str(), field.section.as_deref()))
        .collect()
}

fn list(items: &[&str]) -> Capability {
    Capability::List(items.iter().map(|&item| item.to_owned()).collect())
}

fn subjects(warnings: &[Warning], kind: WarningKind) -> Vec<&str> {
    warnings
        .iter()
        .filter(|warning| warning.kind == kind)
        .map(|warning| warning.subject.as_str())
        .collect()
}

fn warning_lines(warnings: &[Warning]) -> String {
    let mut text = String::new();
    for warning in warnings {
        let _ = writeln!(text, "{:?}: {warning}", warning.kind);
    }
    text
}

// ---------------------------------------------------------------------------------------------------
// The whole thing

#[test]
fn fixture_snapshot() {
    let (snapshot, warnings) = fixture();
    insta::assert_snapshot!("fixture_snapshot", snapshot.to_json_string());
    insta::assert_snapshot!("fixture_warnings", warning_lines(&warnings));
}

// ---------------------------------------------------------------------------------------------------
// Entities

#[test]
fn an_entity_takes_its_area_from_its_device_unless_it_has_its_own() {
    let (snapshot, _) = fixture();

    // No area of its own in the registry: the lamp it belongs to is on the porch.
    let porch = &snapshot.entities["light.porch"];
    assert_eq!(porch.device_id.as_deref(), Some("dev_porch_lamp"));
    assert_eq!(porch.area_id.as_deref(), Some("porch"));
    assert_eq!(porch.labels, ["night_mode"]);

    // Its own area and no device.
    let ceiling = &snapshot.entities["light.studio_ceiling"];
    assert_eq!(ceiling.device_id, None);
    assert_eq!(ceiling.area_id.as_deref(), Some("studio"));

    // A device that is in no area.
    let hub = &snapshot.entities["sensor.hub_status"];
    assert_eq!(hub.device_id.as_deref(), Some("dev_hub"));
    assert_eq!(hub.area_id, None);

    assert_eq!(snapshot.areas["garden"].floor_id, None);
    assert_eq!(
        snapshot.areas["cellar"].floor_id.as_deref(),
        Some("basement")
    );
    assert_eq!(snapshot.floors["basement"].level, Some(-1));
}

#[test]
fn nothing_about_devices_is_stored_but_their_id() {
    let (snapshot, _) = fixture();
    let text = snapshot.to_json_string();
    assert!(!text.contains("\"devices\""));
    for name in ["Porch lamp", "ACME Sound One", "ACME Hub\"", "3D printer\""] {
        assert!(!text.contains(name), "{name}");
    }
    assert!(text.contains("\"device_id\": \"dev_porch_lamp\""));
}

#[test]
fn disabled_entities_are_skipped_and_hidden_ones_kept() {
    let (snapshot, warnings) = fixture();

    assert!(
        !snapshot
            .entities
            .contains_key("sensor.attic_signal_strength")
    );
    // One warning for all of them, with a count.
    assert_eq!(
        subjects(&warnings, WarningKind::DisabledEntities),
        ["1 entity"]
    );

    let hidden = &snapshot.entities["sensor.garage_plug_voltage"];
    assert!(hidden.hidden);
    assert_eq!(hidden.entity_category.as_deref(), Some("diagnostic"));
    assert!(!snapshot.entities["sensor.garage_plug_energy"].hidden);
}

#[test]
fn entities_are_the_union_of_registry_and_states() {
    let (snapshot, _) = fixture();
    assert_eq!(snapshot.entities.len(), 45);

    // In the registry, enabled, but without a state: included with nothing from the state.
    let fan = &snapshot.entities["switch.attic_fan"];
    assert_eq!(fan.name.as_deref(), Some("Attic fan"));
    assert_eq!(fan.platform.as_deref(), Some("acme_plug"));
    assert_eq!(fan.area_id.as_deref(), Some("attic"));
    assert_eq!(fan.state_kind, None);
    assert!(fan.capabilities.is_empty() && fan.attributes.is_empty());

    // A state without a registry entry.
    let sun = &snapshot.entities["sun.sun"];
    assert_eq!(sun.platform, None);
    assert_eq!(sun.name.as_deref(), Some("Sun"));
    assert_eq!(sun.attributes["next_dawn"], JsonType::String);
    assert_eq!(sun.attributes["rising"], JsonType::Boolean);

    // The domain and the object id are not stored twice: the key has them.
    let (sun_id, _) = snapshot.entities.get_key_value("sun.sun").unwrap();
    assert_eq!((sun_id.domain(), sun_id.object_id()), ("sun", "sun"));
    let text = snapshot.to_json_string();
    assert!(!text.contains("\"domain\": \"sun\"") && !text.contains("\"object_id\""));

    // Ids that will need care when they become Rust names are kept exactly.
    for awkward in [
        "sensor.3d_printer_power",
        "sensor.cellar_humidity",
        "sensor.cellar__humidity",
        "sensor.studio_co2",
        "sensor.studio_co_2",
    ] {
        assert!(snapshot.entities.contains_key(awkward), "{awkward}");
    }
    let id = EntityId::new("sensor.cellar__humidity").unwrap();
    assert_eq!(
        (id.domain(), id.object_id()),
        ("sensor", "cellar__humidity")
    );
    assert_eq!(id.to_string(), "sensor.cellar__humidity");
}

#[test]
fn an_entity_id_is_a_domain_a_dot_and_an_object_id() {
    for bad in [
        "",
        "light",
        "light.",
        ".porch",
        "Light.porch",
        "light.por ch",
        "light.a.b",
        "light.é",
    ] {
        assert!(EntityId::new(bad).is_none(), "{bad}");
    }
    assert!(EntityId::new("light.porch").is_some());
    assert!(EntityId::new("sensor.3d_printer_power").is_some());
}

#[test]
fn an_empty_friendly_name_falls_back_to_the_registry() {
    let (snapshot, warnings) = fixture();
    assert_eq!(
        snapshot.entities["binary_sensor.garage_door_contact"]
            .name
            .as_deref(),
        Some("Garage door contact")
    );
    // The friendly name wins when there is one, also over a name the user set in the registry.
    assert_eq!(
        snapshot.entities["sensor.3d_printer_power"].name.as_deref(),
        Some("3D printer Power")
    );
    assert!(
        subjects(&warnings, WarningKind::UnexpectedAttributeShape)
            .iter()
            .all(|subject| !subject.contains("friendly_name"))
    );
}

#[test]
fn what_an_entity_accepts_is_kept_and_the_rest_is_only_typed() {
    let (snapshot, _) = fixture();

    let porch = &snapshot.entities["light.porch"];
    assert_eq!(porch.supported_features, 44);
    assert_eq!(
        porch.capabilities["effect_list"],
        list(&["None", "Candle", "Fire"])
    );
    assert_eq!(
        porch.capabilities["min_color_temp_kelvin"].as_f64(),
        Some(2000.0)
    );
    // A set in Home Assistant, so it is stored sorted.
    assert_eq!(
        porch.capabilities["supported_color_modes"],
        list(&["color_temp", "xy"])
    );
    assert_eq!(porch.attributes["brightness"], JsonType::Number);
    assert_eq!(porch.attributes["rgb_color"], JsonType::Array);
    assert_eq!(porch.attributes["color_temp_kelvin"], JsonType::Null);
    assert!(!porch.attributes.contains_key("friendly_name"));
    assert!(!porch.attributes.contains_key("effect_list"));

    // Option lists keep Home Assistant's order.
    assert_eq!(
        snapshot.entities["input_select.house_mode"].capabilities["options"],
        list(&["Home", "Away", "Night"])
    );
    assert_eq!(
        snapshot.entities["select.cellar_robot_cleaning_mode"].capabilities["options"],
        list(&["sweeping", "mopping", "sweeping_and_mopping"])
    );
    assert_eq!(
        snapshot.entities["sensor.hub_status"].capabilities["options"],
        list(&["online", "offline", "updating"])
    );
    let climate = &snapshot.entities["climate.studio"];
    assert_eq!(
        climate.capabilities["hvac_modes"],
        list(&["off", "heat", "auto"])
    );
    assert_eq!(climate.capabilities["target_temp_step"].as_f64(), Some(0.5));
    assert_eq!(climate.capabilities["max_humidity"].as_f64(), Some(70.0));
    assert_eq!(
        snapshot.entities["media_player.studio_speaker"].capabilities["source_list"],
        list(&["Radio", "Line in", "Bluetooth"])
    );
    let bass = &snapshot.entities["number.studio_speaker_bass"];
    assert_eq!(bass.capabilities["min"].as_f64(), Some(-10.0));
    assert_eq!(bass.capabilities["mode"].as_text(), Some("auto"));
    let code = &snapshot.entities["input_text.gate_code"];
    assert_eq!(code.capabilities["pattern"].as_text(), Some("[0-9]+"));
    assert_eq!(code.capabilities["mode"].as_text(), Some("password"));
    assert_eq!(
        snapshot.entities["fan.studio"].capabilities["percentage_step"].as_f64(),
        Some(25.0)
    );

    let temperature = &snapshot.entities["sensor.attic_temperature"];
    assert_eq!(temperature.device_class.as_deref(), Some("temperature"));
    assert_eq!(temperature.unit_of_measurement.as_deref(), Some("°C"));
    assert_eq!(temperature.state_class.as_deref(), Some("measurement"));

    // A capability that is `null` right now (the light is off) is left out altogether.
    let ceiling = &snapshot.entities["light.studio_ceiling"];
    assert!(!ceiling.capabilities.contains_key("effect_list"));
    assert!(!ceiling.attributes.contains_key("effect_list"));
}

#[test]
fn the_same_attribute_name_on_another_domain_is_not_a_capability() {
    let (snapshot, warnings) = fixture();

    // `mode` describes how a number is entered, but on a light or a humidifier it is a live value.
    let porch = &snapshot.entities["light.porch"];
    assert!(!porch.capabilities.contains_key("mode"));
    assert_eq!(porch.attributes["mode"], JsonType::String);
    let humidifier = &snapshot.entities["humidifier.cellar"];
    assert!(!humidifier.capabilities.contains_key("mode"));
    assert_eq!(humidifier.attributes["mode"], JsonType::String);
    assert_eq!(
        humidifier.capabilities["available_modes"],
        list(&["normal", "laundry"])
    );
    assert_eq!(
        snapshot.entities["automation.porch_light_at_dusk"].attributes["mode"],
        JsonType::String
    );

    // `min` and `max` of a sensor are measurements.
    let smoothed = &snapshot.entities["sensor.cellar__humidity"];
    assert!(smoothed.capabilities.is_empty());
    assert_eq!(smoothed.attributes["min"], JsonType::Number);
    assert_eq!(smoothed.attributes["max"], JsonType::Number);

    // `options` of a sensor is a capability, but only as a list of strings.
    let mode = &snapshot.entities["sensor.attic_heater_mode"];
    assert_eq!(mode.platform.as_deref(), Some("acme_heater"));
    assert!(mode.capabilities.is_empty());
    assert!(!mode.attributes.contains_key("options"));
    assert_eq!(mode.attributes["min"], JsonType::String);
    assert_eq!(mode.attributes["schedule"], JsonType::Object);
    assert_eq!(
        subjects(&warnings, WarningKind::UnexpectedAttributeShape),
        ["attribute `options` of sensor.attic_heater_mode"]
    );
}

#[test]
fn attribute_keys_that_are_not_plain_names_are_left_out() {
    let (snapshot, warnings) = fixture();

    // The heater keeps a value per date, per person and per address.
    let mode = &snapshot.entities["sensor.attic_heater_mode"];
    let keys: Vec<&str> = mode.attributes.keys().map(String::as_str).collect();
    assert_eq!(keys, ["max", "min", "restored", "schedule", "zones"]);
    assert_eq!(
        subjects(&warnings, WarningKind::AttributeKeysSkipped),
        ["6 attributes of sensor.attic_heater_mode"]
    );
}

#[test]
fn the_state_kind_comes_from_stable_facts() {
    let (snapshot, _) = fixture();
    let kind = |entity_id: &str| snapshot.entities[entity_id].state_kind;

    assert_eq!(kind("sensor.porch_last_motion"), Some(StateKind::Timestamp));
    assert_eq!(kind("input_datetime.wake_up"), Some(StateKind::Timestamp));
    assert_eq!(kind("sensor.attic_temperature"), Some(StateKind::Numeric));
    assert_eq!(kind("sensor.3d_printer_power"), Some(StateKind::Numeric));
    assert_eq!(kind("number.studio_speaker_bass"), Some(StateKind::Numeric));
    assert_eq!(
        kind("input_number.target_humidity"),
        Some(StateKind::Numeric)
    );
    assert_eq!(kind("light.porch"), Some(StateKind::Text));
    assert_eq!(kind("sensor.hub_status"), Some(StateKind::Text));
    // Their states are a time and a number at the moment, which is not looked at.
    assert_eq!(kind("button.hub_restart"), Some(StateKind::Text));
    assert_eq!(kind("zone.home"), Some(StateKind::Text));
    assert_eq!(kind("conversation.home_assistant"), Some(StateKind::Text));
    // No state object at all.
    assert_eq!(kind("switch.attic_fan"), None);
}

#[test]
fn the_state_itself_changes_nothing() {
    let (snapshot, warnings) = fixture();
    let mut raw = fixture_raw();
    for (index, state) in raw.states.as_array_mut().unwrap().iter_mut().enumerate() {
        state["state"] = match index % 4 {
            0 => json!("unavailable"),
            1 => json!("12.5"),
            2 => json!("2031-04-01T10:00:00+00:00"),
            _ => json!(null),
        };
    }
    let (again, warnings_again) = Snapshot::from_raw(&raw).unwrap();
    assert_eq!(again.to_json_string(), snapshot.to_json_string());
    assert_eq!(warnings_again, warnings);
}

// ---------------------------------------------------------------------------------------------------
// Services

#[test]
fn fields_are_stored_by_key_and_remember_their_section() {
    let (snapshot, _) = fixture();
    let extra = Some("additional_fields");

    let turn_on = service(&snapshot, "light", "turn_on");
    let keys: Vec<&str> = turn_on.fields.keys().map(String::as_str).collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(keys, sorted);
    assert_eq!(keys.len(), 16);
    let sections = layout(turn_on);
    for plain in [
        "transition",
        "rgb_color",
        "color_temp_kelvin",
        "brightness_pct",
        "brightness_step_pct",
        "effect",
    ] {
        assert_eq!(sections[plain], None, "{plain}");
    }
    for in_section in [
        "rgbw_color",
        "color_name",
        "brightness",
        "white",
        "profile",
        "flash",
    ] {
        assert_eq!(sections[in_section], extra, "{in_section}");
    }

    assert_eq!(
        layout(service(&snapshot, "climate", "set_temperature")),
        BTreeMap::from([
            ("hvac_mode", None),
            ("target_temp_high", Some("temperature_range")),
            ("target_temp_low", Some("temperature_range")),
            ("temperature", None),
        ])
    );
    assert_eq!(
        layout(service(&snapshot, "light", "turn_off")),
        BTreeMap::from([("flash", extra), ("transition", None)])
    );
}

#[test]
fn filters_targets_and_responses_are_kept_and_examples_are_not() {
    let (snapshot, _) = fixture();

    let turn_on = service(&snapshot, "light", "turn_on");
    assert_eq!(turn_on.response, ResponseKind::None);
    assert_eq!(
        turn_on.target,
        Some(json!({"entity": [{"domain": ["light"]}]}))
    );
    assert_eq!(
        turn_on.fields["transition"].filter,
        Some(json!({"supported_features": [32]}))
    );
    assert_eq!(
        turn_on.fields["white"].filter,
        Some(json!({"attribute": {"supported_color_modes": ["white"]}}))
    );
    assert_eq!(turn_on.fields["profile"].filter, None);

    // The fixture has examples on many fields (`"[255, 100, 100]"`, `relax`, `weekend`, 55).
    let raw = fs::read_to_string(fixture_dir().join("services.json")).unwrap();
    assert!(
        raw.contains("\"example\": \"[255, 100, 100]\"") && raw.contains("\"example\": \"relax\"")
    );
    let text = snapshot.to_json_string();
    assert!(!text.contains("\"example\""));
    assert!(!text.contains("[255, 100, 100]") && !text.contains("relax"));

    let forecasts = service(&snapshot, "weather", "get_forecasts");
    assert_eq!(forecasts.response, ResponseKind::Required);
    assert!(forecasts.fields["type"].required);
    assert_eq!(
        forecasts.target,
        Some(json!({"entity": [{"domain": ["weather"], "supported_features": [1, 2, 4]}]}))
    );

    let boost = service(&snapshot, "acme_heater", "boost");
    assert_eq!(boost.response, ResponseKind::Optional);
    assert_eq!(
        service(&snapshot, "acme_heater", "get_schedule").response,
        ResponseKind::Required
    );

    // No fields, no target.
    let restart = service(&snapshot, "homeassistant", "restart");
    assert!(restart.fields.is_empty());
    assert_eq!(restart.target, None);
    // "Any entity" is an empty target, which is not the same as no target.
    assert_eq!(
        service(&snapshot, "homeassistant", "turn_off").target,
        Some(json!({}))
    );
}

#[test]
fn names_and_descriptions_come_with_the_service_or_from_the_translations() {
    let (snapshot, warnings) = fixture();

    // Home Assistant's own services have their texts in the translations only.
    let turn_on = service(&snapshot, "light", "turn_on");
    assert_eq!(turn_on.name.as_deref(), Some("Turn on light"));
    assert!(
        turn_on
            .description
            .as_deref()
            .unwrap()
            .starts_with("Turns on one or more lights")
    );
    assert_eq!(
        turn_on.fields["transition"].name.as_deref(),
        Some("Transition")
    );
    assert_eq!(
        turn_on.fields["transition"].description.as_deref(),
        Some("Duration it takes to get to next state.")
    );
    // A field inside a section is translated like any other.
    assert_eq!(turn_on.fields["flash"].name.as_deref(), Some("Flash"));
    assert_eq!(
        service(&snapshot, "homeassistant", "restart")
            .name
            .as_deref(),
        Some("Restart Home Assistant")
    );

    // What comes with the service wins; the translation fills the gaps (also an empty text).
    let boost = service(&snapshot, "acme_heater", "boost");
    assert_eq!(boost.name.as_deref(), Some("Boost"));
    assert_eq!(boost.fields["duration"].name.as_deref(), Some("Duration"));
    assert_eq!(boost.fields["profile"].name.as_deref(), Some("Profile"));
    assert_eq!(
        boost.fields["profile"].description.as_deref(),
        Some("A stored heating profile, or any name.")
    );
    assert_eq!(
        boost.fields["outdoor_sensor"].name.as_deref(),
        Some("Outdoor sensor")
    );
    assert_eq!(boost.fields["schedule"].name, None);
    assert_eq!(
        service(&snapshot, "acme_heater", "get_schedule")
            .description
            .as_deref(),
        Some("Returns the weekly heating schedule.")
    );
    assert_eq!(
        subjects(&warnings, WarningKind::NoTranslations),
        [] as [&str; 0]
    );
}

#[test]
fn without_translations_there_is_one_warning_and_fewer_names() {
    let mut raw = fixture_raw();
    raw.service_translations = None;
    let (snapshot, warnings) = Snapshot::from_raw(&raw).unwrap();

    assert_eq!(
        subjects(&warnings, WarningKind::NoTranslations),
        ["service translations"]
    );
    assert_eq!(service(&snapshot, "light", "turn_on").name, None);
    assert_eq!(
        service(&snapshot, "acme_heater", "boost").name.as_deref(),
        Some("Boost")
    );

    // Something else in the file's place is reported and treated the same way.
    raw.service_translations = Some(json!(["not", "translations"]));
    let (snapshot, warnings) = Snapshot::from_raw(&raw).unwrap();
    assert!(subjects(&warnings, WarningKind::MalformedEntry).contains(&"service translations"));
    assert_eq!(service(&snapshot, "light", "turn_on").name, None);
}

#[test]
fn selectors_keep_their_kind_and_settings() {
    let (snapshot, warnings) = fixture();
    let boost = service(&snapshot, "acme_heater", "boost");
    let selector = |key: &str| boost.fields[key].selector.as_ref().unwrap();

    // Options as objects, and as plain strings with custom values allowed.
    assert_eq!(selector("mode").kind, "select");
    assert_eq!(
        selector("mode").config["options"],
        json!([{"label": "Eco", "value": "eco"}, {"label": "Full power", "value": "full"}])
    );
    assert_eq!(selector("profile").config["custom_value"], json!(true));
    assert_eq!(
        selector("profile").config["options"],
        json!(["weekday", "weekend"])
    );
    // A kind nobody knows is kept as it is.
    assert_eq!(selector("schedule").kind, "acme_schedule");
    assert_eq!(
        selector("schedule").config,
        json!({"allow_overlap": false, "slots": 4})
    );
    // No settings at all (`null`) is an empty object.
    assert_eq!(selector("announce").config, json!({}));
    assert_eq!(selector("temperature").config["step"], json!("any"));
    assert_eq!(selector("outdoor_sensor").config["domain"], json!("sensor"));

    assert_eq!(
        boost.fields["duration"].default,
        Some(json!({"hours": 0, "minutes": 30}))
    );
    assert!(boost.fields["duration"].required);
    assert!(!boost.fields["mode"].required);
    assert_eq!(boost.fields["power_limit"].default, Some(json!(80)));

    // A field without a selector is kept, and said so.
    let raw_payload = &boost.fields["raw_payload"];
    assert!(raw_payload.selector.is_none() && raw_payload.advanced);
    assert_eq!(raw_payload.section.as_deref(), Some("expert"));
    assert_eq!(
        subjects(&warnings, WarningKind::FieldWithoutSelector),
        ["acme_heater.boost.expert.raw_payload"]
    );
    assert_eq!(
        subjects(&warnings, WarningKind::NestedSection),
        ["acme_heater.boost.expert.deeper"]
    );
    // The unknown key itself is not repeated.
    assert_eq!(
        subjects(&warnings, WarningKind::UnexpectedProperty),
        ["1 unknown key in acme_heater.boost.expert.outdoor_sensor"]
    );
    assert!(!boost.fields.contains_key("too_deep"));

    let core_select = &service(&snapshot, "light", "turn_off").fields["flash"];
    assert_eq!(
        core_select.selector.as_ref().unwrap().config["options"],
        json!(["long", "short"])
    );
}

// ---------------------------------------------------------------------------------------------------
// Privacy, the plain way

/// What stands for private data in the fixture files: strings containing `SENTINEL`, the coordinates
/// 51.987654 / -3.456789, the elevation and radius 424242, numeric states 7777.7777, numeric attribute
/// values built on 31337, every date and time (1999-12-31, also as the epoch 946684799).
const NEEDLES: [&str; 8] = [
    "SENTINEL",
    "987654",
    "456789",
    "424242",
    "7777",
    "31337",
    "1999-12-31",
    "946684799",
];

fn assert_clean(what: &str, text: &str) {
    for needle in NEEDLES {
        assert!(
            !text.contains(needle),
            "{what} contains planted private data ({needle})"
        );
    }
    assert!(
        !text.to_lowercase().contains("sentinel"),
        "{what} contains planted private data in another case"
    );
}

#[test]
fn nothing_planted_in_the_fixture_reaches_the_snapshot_or_the_warnings() {
    // First make sure the fixture really has the planted data where it matters, or this test would
    // pass by checking nothing.
    let read = |name: &str| fs::read_to_string(fixture_dir().join(name)).unwrap();
    for (file, planted) in [
        ("config.json", "SENTINEL_LOCATION_NAME"),
        ("config.json", "51.987654"),
        ("config.json", "SENTINEL_INTERNAL_URL"),
        ("device_registry.json", "SENTINEL_IDENTIFIER_dev_porch_lamp"),
        ("device_registry.json", "SENTINEL_MAC_dev_porch_lamp"),
        ("device_registry.json", "SENTINEL_SERIAL_dev_porch_lamp"),
        ("entity_registry.json", "SENTINEL_UNIQUE_ID_0"),
        ("area_registry.json", "SENTINEL_AREA_ALIAS_porch"),
        ("states.json", "\"state\": \"SENTINEL_STATE_hub_status\""),
        ("states.json", "\"state\": \"7777.7777\""),
        ("states.json", "SENTINEL_ATTR_access_token"),
        ("states.json", "\"mode\": \"SENTINEL_ATTR_light_mode\""),
        (
            "states.json",
            "\"mode\": \"SENTINEL_ATTR_humidifier_current_mode\"",
        ),
        ("states.json", "\"1999-12-31\": 31337.11"),
        ("states.json", "\"SENTINEL_KEY Alex Example\""),
        (
            "states.json",
            "\"12 Example Road\": \"SENTINEL_ATTR_address\"",
        ),
        ("states.json", "\"brightness\": 31337"),
        ("states.json", "SENTINEL_CONTEXT_0"),
    ] {
        assert!(
            read(file).contains(planted),
            "{file} should contain {planted}"
        );
    }

    let (snapshot, warnings) = fixture();
    assert_ne!(warnings, [] as [Warning; 0]);
    assert_clean("the snapshot", &snapshot.to_json_string());
    assert_clean("the snapshot (debug)", &format!("{snapshot:?}"));
    for warning in &warnings {
        assert_clean("a warning", &warning.to_string());
        assert_clean("a warning (debug)", &format!("{warning:?}"));
    }
}

// ---------------------------------------------------------------------------------------------------
// Determinism and round trip

/// JSON text of a value with the keys of every object in reverse order.
fn write_reversed(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            out.push('{');
            for (index, (key, value)) in map.iter().rev().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Value::from(key.as_str()).to_string());
                out.push(':');
                write_reversed(value, out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_reversed(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

#[test]
fn the_order_of_the_input_does_not_change_the_output() {
    // The same dump written again as files, with every list of entries in another order and the keys
    // of every object reversed, service fields included.
    let raw = fixture_raw();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("reordered-raw");
    fs::create_dir_all(&dir).unwrap();
    let reorder_list = |value: &Value| {
        let mut items = value.as_array().unwrap().clone();
        items.reverse();
        let shift = items.len().min(3);
        items.rotate_left(shift);
        Value::Array(items)
    };
    let files = [
        ("config.json", raw.config.clone()),
        ("states.json", reorder_list(&raw.states)),
        ("services.json", raw.services.clone()),
        ("entity_registry.json", reorder_list(&raw.entity_registry)),
        ("device_registry.json", reorder_list(&raw.device_registry)),
        ("area_registry.json", reorder_list(&raw.area_registry)),
        ("floor_registry.json", reorder_list(&raw.floor_registry)),
        ("label_registry.json", reorder_list(&raw.label_registry)),
        (
            "service_translations.json",
            raw.service_translations.clone().unwrap(),
        ),
    ];
    for (name, value) in &files {
        let mut text = String::new();
        write_reversed(value, &mut text);
        fs::write(dir.join(name), text).unwrap();
    }

    // The files really are in another order.
    let services = fs::read_to_string(dir.join("services.json")).unwrap();
    let original = fs::read_to_string(fixture_dir().join("services.json")).unwrap();
    let position =
        |text: &str, needle: &str| text.find(needle).unwrap_or_else(|| panic!("{needle}"));
    assert!(position(&original, "\"brightness_pct\"") < position(&original, "\"effect\""));
    assert!(position(&services, "\"brightness_pct\"") > position(&services, "\"effect\""));
    let states = fs::read_to_string(dir.join("states.json")).unwrap();
    let original = fs::read_to_string(fixture_dir().join("states.json")).unwrap();
    let (late, early) = ("\"automation.porch_light_at_dusk\"", "\"light.porch\"");
    assert!(position(&original, early) < position(&original, late));
    assert!(position(&states, early) > position(&states, late));
    assert!(position(&original, "\"state\"") > position(&original, "\"entity_id\""));
    assert!(position(&states, "\"state\"") < position(&states, "\"entity_id\""));

    let shuffled = RawDump::from_dir(&dir).unwrap();
    let (snapshot, warnings) = Snapshot::from_raw(&raw).unwrap();
    let (snapshot_again, warnings_again) = Snapshot::from_raw(&shuffled).unwrap();
    assert_eq!(
        snapshot.to_json_string().as_bytes(),
        snapshot_again.to_json_string().as_bytes()
    );
    assert_eq!(warnings, warnings_again);
}

#[test]
fn a_snapshot_survives_being_written_and_read() {
    let (snapshot, _) = fixture();
    let text = snapshot.to_json_string();
    assert!(text.ends_with("}\n") && !text.ends_with("\n\n"));
    assert!(!text.contains('\r'));
    assert!(text.starts_with("{\n  \"schema_version\": 1,\n"));

    let read = Snapshot::from_json_str(&text).unwrap();
    assert_eq!(read, snapshot);
    assert_eq!(read.to_json_string(), text);
}

#[test]
fn awkward_numbers_are_written_back_exactly() {
    // Numbers whose shortest decimal form is easy to get wrong by one digit when read back.
    let numbers = "[0.1, 0.30000000000000004, 1e-7, 0.3333333333333333, 5e-324, 1.7976931348623157e308, \
                   2.2250738585072014e-308, 123456789.12345678, 4.35, 0.000001, 9007199254740993, \
                   100000000000000000000000, 6535.0, 0.1e1, -0.0, 2.675, 1.005, 8.41e21, 5.0e-5, \
                   0.7000000000000001, 1234567.8901234567]";
    let numbers: Vec<Value> = serde_json::from_str(numbers).unwrap();
    let states: Vec<Value> = numbers
        .iter()
        .enumerate()
        .map(|(index, number)| {
            json!({"entity_id": format!("number.n{index}"), "state": "0", "attributes": {
                "min": number, "max": number, "step": number,
            }})
        })
        .collect();
    let raw = RawDump {
        config: json!({"version": "2026.1.0", "unit_system": {}, "state": "RUNNING"}),
        states: Value::Array(states),
        services: json!({"acme": {"set": {
            "target": {"entity": [{"supported_features": numbers}]},
            "fields": {"value": {
                "default": numbers,
                "filter": {"attribute": {"level": numbers}},
                "selector": {"number": {"min": numbers[1], "max": numbers[5], "step": numbers[2]}},
            }},
        }}}),
        entity_registry: json!([]),
        device_registry: json!([]),
        area_registry: json!([]),
        floor_registry: json!([]),
        label_registry: json!([]),
        service_translations: None,
    };
    let (snapshot, _) = Snapshot::from_raw(&raw).unwrap();
    assert_eq!(snapshot.entities.len(), numbers.len());
    assert_eq!(
        snapshot.entities["number.n1"].capabilities["min"].as_f64(),
        Some(0.300_000_000_000_000_04)
    );

    let written = snapshot.to_json_string();
    assert!(written.contains("0.30000000000000004") && written.contains("5e-324"));
    let read = Snapshot::from_json_str(&written).unwrap();
    assert_eq!(read, snapshot);
    let written_again = read.to_json_string();
    assert_eq!(written_again.as_bytes(), written.as_bytes());
    // And once more, to be sure it has settled.
    let third = Snapshot::from_json_str(&written_again)
        .unwrap()
        .to_json_string();
    assert_eq!(third, written);
}

#[test]
fn a_snapshot_of_another_version_is_refused() {
    let (snapshot, _) = fixture();
    let text =
        snapshot
            .to_json_string()
            .replacen("\"schema_version\": 1", "\"schema_version\": 2", 1);
    assert!(matches!(
        Snapshot::from_json_str(&text),
        Err(Error::UnsupportedSchemaVersion {
            found: 2,
            expected: 1
        })
    ));
    // Even when nothing else in it is recognisable.
    assert!(matches!(
        Snapshot::from_json_str(r#"{"schema_version": 7, "something": "else"}"#),
        Err(Error::UnsupportedSchemaVersion { found: 7, .. })
    ));
    assert!(matches!(
        Snapshot::from_json_str("[]"),
        Err(Error::Snapshot(_))
    ));
    // An entity id that is not one is not accepted from a file either.
    let text = snapshot
        .to_json_string()
        .replacen("\"light.porch\"", "\"Light Porch\"", 1);
    assert!(matches!(
        Snapshot::from_json_str(&text),
        Err(Error::Snapshot(_))
    ));
}

// ---------------------------------------------------------------------------------------------------
// Input that is slightly off

fn empty_raw() -> RawDump {
    RawDump {
        config: json!({"version": "2026.1.0", "unit_system": {"temperature": "°C"}, "state": "RUNNING"}),
        states: json!([]),
        services: json!({}),
        entity_registry: json!([]),
        device_registry: json!([]),
        area_registry: json!([]),
        floor_registry: json!([]),
        label_registry: json!([]),
        service_translations: Some(json!({"resources": {}})),
    }
}

#[test]
fn a_dump_taken_while_home_assistant_starts_is_refused() {
    for state in [
        "NOT_RUNNING",
        "STARTING",
        "STOPPING",
        "FINAL_WRITE",
        "anything else",
    ] {
        let mut raw = fixture_raw();
        raw.config["state"] = json!(state);
        let error = Snapshot::from_raw(&raw).unwrap_err();
        assert!(matches!(error, Error::NotRunning), "{state}");
        assert!(error.to_string().contains("had not finished starting"));
        assert!(!error.to_string().contains("anything else"));
    }
    // Older dumps without the field are accepted.
    let mut raw = fixture_raw();
    raw.config.as_object_mut().unwrap().remove("state");
    assert!(Snapshot::from_raw(&raw).is_ok());
}

#[test]
fn a_response_of_the_wrong_overall_shape_is_an_error() {
    let raw = RawDump {
        states: json!({"not": "a list"}),
        ..empty_raw()
    };
    assert_eq!(
        Snapshot::from_raw(&raw).unwrap_err().to_string(),
        "the states (get_states): expected array, found object"
    );
    let raw = RawDump {
        config: json!({"unit_system": {}}),
        ..empty_raw()
    };
    assert!(matches!(
        Snapshot::from_raw(&raw),
        Err(Error::UnexpectedShape {
            found: "nothing",
            ..
        })
    ));
}

#[test]
fn odd_entries_are_reported_and_the_rest_still_converts() {
    let raw = RawDump {
        config: json!({"version": "2026.1.0", "state": "RUNNING",
                       "unit_system": {"temperature": "°C", "length": 12, "mass": null}}),
        floor_registry: json!([
            {"floor_id": "street_level", "name": "Street level", "level": 0},
            {"floor_id": "mezzanine", "name": "Mezzanine", "level": 0.5},
            {"floor_id": "roof", "name": "Roof", "level": "3"},
        ]),
        area_registry: json!([
            {"area_id": "porch", "name": "Porch", "floor_id": "street_level"},
            {"area_id": "porch", "name": "Second porch", "floor_id": null},
            {"area_id": "attic", "name": "Attic", "floor_id": "cloud"},
        ]),
        device_registry: json!([
            {"id": "dev_lamp", "name": "Lamp", "name_by_user": null, "area_id": "shed"},
        ]),
        entity_registry: json!([
            {"entity_id": "light.lamp", "platform": "acme_light", "device_id": "dev_gone",
             "area_id": "nowhere", "labels": ["unknown_label"], "disabled_by": null},
            {"entity_id": "light.lamp", "platform": "other", "disabled_by": null},
            {"entity_id": "switch.off", "platform": "acme_plug", "disabled_by": "user"},
            {"entity_id": "switch.also_off", "platform": "acme_plug", "disabled_by": "integration"},
            {"entity_id": "Light.Not An Id", "platform": "acme_light", "disabled_by": null},
        ]),
        states: json!([
            {"entity_id": "light.lamp", "state": "on",
             "attributes": {"friendly_name": 12, "supported_features": "many", "effect_list": "Fire"}},
            {"entity_id": "light.lamp", "state": "off", "attributes": {"friendly_name": "Later"}},
            // Disabled in the registry, so skipped even though something reports a state.
            {"entity_id": "switch.off", "state": "on", "attributes": {}},
            {"entity_id": "nodot", "state": "on", "attributes": {}},
        ]),
        services: json!({
            "acme": {
                "odd": {
                    "response": "yes",
                    "fields": {
                        "twice": {"selector": {"boolean": {}}},
                        "both": {"selector": {"text": {}, "number": {}}},
                        "more": {"fields": {"twice": {"selector": {"text": {}}}}},
                        "flag": {"required": "sometimes", "selector": {"boolean": {}}},
                        "broken": 5,
                        "Not A Plain Key!": {"selector": {"boolean": {}}, "secret hint": 1, "another": 2},
                    },
                },
                "open": {"response": {}, "fields": {}, "icon": "mdi:alert"},
                "not_a_service": [],
            },
            "not_a_domain": 3,
        }),
        ..empty_raw()
    };
    let (snapshot, warnings) = Snapshot::from_raw(&raw).unwrap();

    // References to things that do not exist are dropped.
    let lamp = &snapshot.entities["light.lamp"];
    assert_eq!(
        (lamp.device_id.as_ref(), lamp.area_id.as_ref()),
        (None, None)
    );
    assert_eq!(lamp.labels, [] as [String; 0]);
    assert_eq!(
        lamp.platform.as_deref(),
        Some("acme_light"),
        "the first entry wins"
    );
    assert_eq!(lamp.name, None);
    assert_eq!(lamp.supported_features, 0);
    assert!(lamp.attributes.is_empty() && lamp.capabilities.is_empty());
    assert_eq!(snapshot.areas["attic"].floor_id, None);
    assert_eq!(snapshot.areas["porch"].name, "Porch");
    assert_eq!(snapshot.floors["mezzanine"].level, None);
    assert_eq!(snapshot.floors["roof"].level, None);
    assert_eq!(snapshot.entities.len(), 1);
    assert_eq!(
        snapshot.unit_system.keys().collect::<Vec<_>>(),
        ["temperature"]
    );

    let odd = service(&snapshot, "acme", "odd");
    assert_eq!(odd.response, ResponseKind::None);
    assert_eq!(
        layout(odd),
        BTreeMap::from([
            ("Not A Plain Key!", None),
            ("both", None),
            ("flag", None),
            ("twice", None),
        ])
    );
    assert!(odd.fields["both"].selector.is_none());
    // The field outside the section is the one that is kept.
    assert_eq!(
        odd.fields["twice"].selector.as_ref().unwrap().kind,
        "boolean"
    );
    assert!(!odd.fields["flag"].required);
    assert_eq!(
        service(&snapshot, "acme", "open").response,
        ResponseKind::Required
    );
    assert_eq!(snapshot.services.keys().collect::<Vec<_>>(), ["acme"]);

    let lines: BTreeSet<String> = warnings
        .iter()
        .map(|warning| format!("{:?} | {}", warning.kind, warning.subject))
        .collect();
    let expected = [
        "DisabledEntities | 2 entities",
        "MalformedEntry | entity registry entry 4",
        "MalformedEntry | states entry 3",
        "MalformedEntry | acme.odd.broken",
        "MalformedEntry | acme.not_a_service",
        "MalformedEntry | the services of not_a_domain",
        "DuplicateId | area registry entry 1",
        "DuplicateId | light.lamp in the entity registry",
        "DuplicateId | light.lamp in the states",
        "DanglingReference | the floor of area registry entry 2",
        "DanglingReference | the area of device registry entry 0",
        "DanglingReference | the device of light.lamp",
        "DanglingReference | the area of light.lamp",
        "DanglingReference | a label of light.lamp",
        "UnexpectedAttributeShape | attribute `friendly_name` of light.lamp",
        "UnexpectedAttributeShape | attribute `supported_features` of light.lamp",
        "UnexpectedAttributeShape | attribute `effect_list` of light.lamp",
        "UnexpectedValue | a unit in the configuration",
        "UnexpectedValue | the level of floor registry entry 1",
        "UnexpectedValue | the level of floor registry entry 2",
        "MalformedSelector | acme.odd.both",
        "DuplicateField | acme.odd.more.twice",
        "UnknownResponseShape | acme.odd",
        "UnknownResponseShape | acme.open",
        "UnexpectedProperty | `required` in acme.odd.flag",
        "UnexpectedProperty | 1 unknown key in acme.open",
        // Neither the unusual field key nor the unknown keys inside it are repeated.
        "UnexpectedProperty | 2 unknown keys in acme.odd.(unusual key)",
    ];
    assert_eq!(
        lines,
        expected.iter().map(|line| (*line).to_owned()).collect()
    );
    // Two units were wrong; identical warnings are both there.
    assert_eq!(subjects(&warnings, WarningKind::UnexpectedValue).len(), 4);
}

#[test]
fn a_missing_file_is_named_and_the_translations_are_optional() {
    let error = RawDump::from_dir(fixture_dir().join("no-such-directory")).unwrap_err();
    assert!(matches!(error, Error::Io { .. }));
    assert!(error.to_string().contains("config.json"));

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("raw-without-translations");
    fs::create_dir_all(&dir).unwrap();
    for entry in fs::read_dir(fixture_dir()).unwrap() {
        let path = entry.unwrap().path();
        let target = dir.join(path.file_name().unwrap());
        if path.file_name().unwrap() == "service_translations.json" {
            let _ = fs::remove_file(target);
        } else {
            fs::copy(&path, target).unwrap();
        }
    }
    let raw = RawDump::from_dir(&dir).unwrap();
    assert_eq!(raw.service_translations, None);
    assert!(fixture_raw().service_translations.is_some());
}
