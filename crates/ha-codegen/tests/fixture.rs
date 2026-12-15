//! The fictional fixture home (`tests/fixtures/raw`) → snapshot.
//!
//! The fixture is full of planted strings and numbers that stand for private data (see `NEEDLES`). They
//! sit in every place the snapshot must not copy from.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ha_codegen::schema::{Field, JsonType, ResponseKind, Service, StateKind};
use ha_codegen::{Error, RawDump, Snapshot, Warning, WarningKind};
use serde_json::{Map, Value, json};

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

fn field<'a>(service: &'a Service, key: &str) -> &'a Field {
    service
        .fields
        .iter()
        .find(|field| field.key == key)
        .unwrap_or_else(|| panic!("no field {key}"))
}

/// (key, section) of every field, in order.
fn layout(service: &Service) -> Vec<(&str, Option<&str>)> {
    service
        .fields
        .iter()
        .map(|field| (field.key.as_str(), field.section.as_deref()))
        .collect()
}

fn warning_lines(warnings: &[Warning]) -> String {
    warnings
        .iter()
        .map(|warning| format!("{:?}: {warning}\n", warning.kind))
        .collect()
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

    assert_eq!(
        snapshot.devices["dev_studio_speaker"].name.as_deref(),
        Some("Studio speaker"),
        "the name the user gave wins"
    );
    assert_eq!(snapshot.areas["garden"].floor_id, None);
    assert_eq!(
        snapshot.areas["cellar"].floor_id.as_deref(),
        Some("basement")
    );
    assert_eq!(snapshot.floors["basement"].level, Some(-1));
}

#[test]
fn disabled_entities_are_skipped_and_hidden_ones_kept() {
    let (snapshot, warnings) = fixture();

    assert!(
        !snapshot
            .entities
            .contains_key("sensor.attic_signal_strength")
    );
    assert!(warnings.contains(&Warning {
        kind: WarningKind::DisabledEntity,
        subject: "sensor.attic_signal_strength".to_owned(),
    }));

    let hidden = &snapshot.entities["sensor.garage_plug_voltage"];
    assert!(hidden.hidden);
    assert_eq!(hidden.entity_category.as_deref(), Some("diagnostic"));
    assert!(!snapshot.entities["sensor.garage_plug_energy"].hidden);
}

#[test]
fn entities_are_the_union_of_registry_and_states() {
    let (snapshot, _) = fixture();
    assert_eq!(snapshot.entities.len(), 39);

    // In the registry, enabled, but without a state: included with nothing from the state.
    let fan = &snapshot.entities["switch.attic_fan"];
    assert_eq!(fan.name.as_deref(), Some("Attic fan"));
    assert_eq!(fan.platform.as_deref(), Some("acme_plug"));
    assert_eq!(fan.area_id.as_deref(), Some("attic"));
    assert_eq!(fan.state_kind, None);
    assert!(fan.capabilities.is_empty() && fan.attributes.is_empty());

    // A state without a registry entry.
    let sun = &snapshot.entities["sun.sun"];
    assert_eq!(
        (sun.domain.as_str(), sun.object_id.as_str()),
        ("sun", "sun")
    );
    assert_eq!(sun.platform, None);
    assert_eq!(sun.name.as_deref(), Some("Sun"));
    assert_eq!(sun.attributes["next_dawn"], JsonType::String);
    assert_eq!(sun.attributes["rising"], JsonType::Boolean);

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
    assert_eq!(
        snapshot.entities["sensor.cellar__humidity"].object_id,
        "cellar__humidity"
    );
}

#[test]
fn what_an_entity_accepts_is_kept_and_the_rest_is_only_typed() {
    let (snapshot, _) = fixture();

    let porch = &snapshot.entities["light.porch"];
    assert_eq!(porch.supported_features, 44);
    assert_eq!(
        porch.capabilities["effect_list"],
        json!(["None", "Candle", "Fire"])
    );
    assert_eq!(porch.capabilities["min_color_temp_kelvin"], json!(2000));
    // A set in Home Assistant, so it is stored sorted.
    assert_eq!(
        porch.capabilities["supported_color_modes"],
        json!(["color_temp", "xy"])
    );
    assert_eq!(porch.attributes["brightness"], JsonType::Number);
    assert_eq!(porch.attributes["rgb_color"], JsonType::Array);
    assert_eq!(porch.attributes["color_temp_kelvin"], JsonType::Null);
    assert!(!porch.attributes.contains_key("friendly_name"));
    assert!(!porch.attributes.contains_key("effect_list"));

    // Option lists keep Home Assistant's order.
    assert_eq!(
        snapshot.entities["input_select.house_mode"].capabilities["options"],
        json!(["Home", "Away", "Night"])
    );
    assert_eq!(
        snapshot.entities["select.cellar_robot_cleaning_mode"].capabilities["options"],
        json!(["sweeping", "mopping", "sweeping_and_mopping"])
    );
    let climate = &snapshot.entities["climate.studio"];
    assert_eq!(
        climate.capabilities["hvac_modes"],
        json!(["off", "heat", "auto"])
    );
    assert_eq!(climate.capabilities["target_temp_step"], json!(0.5));
    assert_eq!(
        snapshot.entities["media_player.studio_speaker"].capabilities["source_list"],
        json!(["Radio", "Line in", "Bluetooth"])
    );
    let bass = &snapshot.entities["number.studio_speaker_bass"];
    assert_eq!(bass.capabilities["min"], json!(-10));
    assert_eq!(bass.capabilities["mode"], json!("auto"));

    let temperature = &snapshot.entities["sensor.attic_temperature"];
    assert_eq!(temperature.device_class.as_deref(), Some("temperature"));
    assert_eq!(temperature.unit_of_measurement.as_deref(), Some("°C"));
    assert_eq!(temperature.state_class.as_deref(), Some("measurement"));

    // A capability that is `null` right now (the light is off) is only noted.
    let ceiling = &snapshot.entities["light.studio_ceiling"];
    assert!(!ceiling.capabilities.contains_key("effect_list"));
    assert_eq!(ceiling.attributes["effect_list"], JsonType::Null);
}

#[test]
fn an_attribute_that_only_looks_like_a_capability_is_not_copied() {
    let (snapshot, warnings) = fixture();

    // A custom integration uses `options` and `min` for something else entirely.
    let mode = &snapshot.entities["sensor.attic_heater_mode"];
    assert_eq!(mode.platform.as_deref(), Some("acme_heater"));
    assert!(mode.capabilities.is_empty());
    assert_eq!(mode.attributes["options"], JsonType::Object);
    assert_eq!(mode.attributes["min"], JsonType::String);
    assert_eq!(mode.attributes["schedule"], JsonType::Object);

    let subjects: Vec<&str> = warnings
        .iter()
        .filter(|warning| warning.kind == WarningKind::UnexpectedAttributeShape)
        .map(|warning| warning.subject.as_str())
        .collect();
    assert_eq!(
        subjects,
        [
            "attribute `min` of sensor.attic_heater_mode",
            "attribute `options` of sensor.attic_heater_mode"
        ]
    );
}

#[test]
fn the_state_is_reduced_to_a_kind() {
    let (snapshot, _) = fixture();
    let kind = |entity_id: &str| snapshot.entities[entity_id].state_kind;

    assert_eq!(kind("sensor.porch_last_motion"), Some(StateKind::Timestamp));
    assert_eq!(kind("button.hub_restart"), Some(StateKind::Timestamp));
    assert_eq!(kind("sensor.attic_temperature"), Some(StateKind::Numeric));
    // Unavailable and unknown right now, but they have a unit.
    assert_eq!(kind("sensor.3d_printer_power"), Some(StateKind::Numeric));
    assert_eq!(kind("sensor.studio_co_2"), Some(StateKind::Numeric));
    assert_eq!(kind("number.studio_speaker_bass"), Some(StateKind::Numeric));
    assert_eq!(kind("zone.home"), Some(StateKind::Numeric));
    assert_eq!(kind("light.porch"), Some(StateKind::Text));
    assert_eq!(kind("sensor.hub_status"), Some(StateKind::Text));
    assert_eq!(kind("conversation.home_assistant"), None);
}

// ---------------------------------------------------------------------------------------------------
// Services

#[test]
fn sections_are_flattened_in_declaration_order() {
    let (snapshot, _) = fixture();
    let extra = Some("additional_fields");

    assert_eq!(
        layout(service(&snapshot, "light", "turn_on")),
        [
            ("transition", None),
            ("rgb_color", None),
            ("color_temp_kelvin", None),
            ("brightness_pct", None),
            ("brightness_step_pct", None),
            ("effect", None),
            ("rgbw_color", extra),
            ("rgbww_color", extra),
            ("color_name", extra),
            ("hs_color", extra),
            ("xy_color", extra),
            ("brightness", extra),
            ("brightness_step", extra),
            ("white", extra),
            ("profile", extra),
            ("flash", extra),
        ]
    );
    // A section between two plain fields stays between them.
    assert_eq!(
        layout(service(&snapshot, "climate", "set_temperature")),
        [
            ("temperature", None),
            ("target_temp_high", Some("temperature_range")),
            ("target_temp_low", Some("temperature_range")),
            ("hvac_mode", None),
        ]
    );
    assert_eq!(
        layout(service(&snapshot, "light", "turn_off")),
        [("transition", None), ("flash", extra)]
    );
}

#[test]
fn the_order_of_fields_is_the_order_of_their_declaration() {
    // The one place where the order of keys in the input is information.
    let mut raw = fixture_raw();
    let fields = raw.services["climate"]["set_temperature"]["fields"]
        .as_object_mut()
        .unwrap();
    let reversed: Map<String, Value> = std::mem::take(fields).into_iter().rev().collect();
    *fields = reversed;

    let (snapshot, _) = Snapshot::from_raw(&raw).unwrap();
    assert_eq!(
        layout(service(&snapshot, "climate", "set_temperature")),
        [
            ("hvac_mode", None),
            ("target_temp_high", Some("temperature_range")),
            ("target_temp_low", Some("temperature_range")),
            ("temperature", None),
        ]
    );
}

#[test]
fn filters_targets_and_responses_are_kept() {
    let (snapshot, _) = fixture();

    let turn_on = service(&snapshot, "light", "turn_on");
    assert_eq!(
        turn_on.name, None,
        "Home Assistant sends no names for its own services"
    );
    assert_eq!(turn_on.response, ResponseKind::None);
    assert_eq!(
        turn_on.target,
        Some(json!({"entity": [{"domain": ["light"]}]}))
    );
    assert_eq!(
        field(turn_on, "transition").filter,
        Some(json!({"supported_features": [32]}))
    );
    assert_eq!(
        field(turn_on, "white").filter,
        Some(json!({"attribute": {"supported_color_modes": ["white"]}}))
    );
    assert_eq!(field(turn_on, "profile").filter, None);
    assert_eq!(
        field(turn_on, "rgb_color").example,
        Some(json!("[255, 100, 100]"))
    );

    let forecasts = service(&snapshot, "weather", "get_forecasts");
    assert_eq!(forecasts.response, ResponseKind::Required);
    assert!(field(forecasts, "type").required);
    assert_eq!(
        forecasts.target,
        Some(json!({"entity": [{"domain": ["weather"], "supported_features": [1, 2, 4]}]}))
    );

    let boost = service(&snapshot, "acme_heater", "boost");
    assert_eq!(boost.response, ResponseKind::Optional);
    assert_eq!(boost.name.as_deref(), Some("Boost"));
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
fn selectors_keep_their_kind_and_settings() {
    let (snapshot, warnings) = fixture();
    let boost = service(&snapshot, "acme_heater", "boost");
    let selector = |key: &str| field(boost, key).selector.as_ref().unwrap();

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
        field(boost, "duration").default,
        Some(json!({"hours": 0, "minutes": 30}))
    );
    assert!(field(boost, "duration").required);
    assert!(!field(boost, "mode").required);

    // A field without a selector is kept, and said so.
    let raw_payload = field(boost, "raw_payload");
    assert!(raw_payload.selector.is_none() && raw_payload.advanced);
    assert_eq!(raw_payload.section.as_deref(), Some("expert"));
    let about = |kind| -> Vec<&str> {
        warnings
            .iter()
            .filter(|warning| warning.kind == kind)
            .map(|warning| warning.subject.as_str())
            .collect()
    };
    assert_eq!(
        about(WarningKind::FieldWithoutSelector),
        ["acme_heater.boost.expert.raw_payload"]
    );
    assert_eq!(
        about(WarningKind::NestedSection),
        ["acme_heater.boost.expert.deeper"]
    );
    assert_eq!(
        about(WarningKind::UnexpectedProperty),
        ["`x_vendor_hint` in acme_heater.boost.expert.outdoor_sensor"]
    );
    assert!(boost.fields.iter().all(|field| field.key != "too_deep"));

    let core_select = field(service(&snapshot, "light", "turn_off"), "flash");
    assert_eq!(
        core_select.selector.as_ref().unwrap().config["options"],
        json!(["long", "short"])
    );
}

// ---------------------------------------------------------------------------------------------------
// Privacy

/// What stands for private data in the fixture. Everything planted is one of these:
/// strings containing `SENTINEL`, the coordinates 51.987654 / -3.456789, the elevation and radius 424242,
/// numeric states 7777.7777, numeric attribute values built on 31337, every date and time (1999-12-31,
/// also as the epoch 946684799).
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
fn nothing_private_reaches_the_snapshot_or_the_warnings() {
    // First make sure the fixture really has the planted data where it matters, or this test would
    // pass by checking nothing.
    let read = |name: &str| fs::read_to_string(fixture_dir().join(name)).unwrap();
    for (file, planted) in [
        ("config.json", "SENTINEL_LOCATION_NAME"),
        ("config.json", "51.987654"),
        ("config.json", "-3.456789"),
        ("config.json", "424242"),
        ("config.json", "SENTINEL_INTERNAL_URL"),
        ("config.json", "SENTINEL_Time/Zone"),
        ("device_registry.json", "SENTINEL_IDENTIFIER_dev_porch_lamp"),
        ("device_registry.json", "SENTINEL_MAC_dev_porch_lamp"),
        ("device_registry.json", "SENTINEL_SERIAL_dev_porch_lamp"),
        ("device_registry.json", "SENTINEL_DEVICE_URL_dev_hub"),
        ("device_registry.json", "SENTINEL_MANUFACTURER_dev_hub"),
        ("entity_registry.json", "SENTINEL_UNIQUE_ID_0"),
        ("entity_registry.json", "SENTINEL_REGISTRY_ID_0"),
        ("area_registry.json", "SENTINEL_AREA_ALIAS_porch"),
        ("label_registry.json", "SENTINEL_LABEL_DESCRIPTION_energy"),
        ("states.json", "\"state\": \"SENTINEL_STATE_hub_status\""),
        ("states.json", "\"state\": \"7777.7777\""),
        ("states.json", "\"state\": \"1999-12-31T23:59:59+00:00\""),
        ("states.json", "SENTINEL_ATTR_access_token"),
        ("states.json", "SENTINEL_ATTR_options_as_object"),
        ("states.json", "SENTINEL_ATTR_nested_from"),
        ("states.json", "SENTINEL_ATTR_ip_address"),
        ("states.json", "\"brightness\": 31337"),
        ("states.json", "\"latitude\": 51.987654"),
        ("states.json", "SENTINEL_CONTEXT_0"),
    ] {
        assert!(
            read(file).contains(planted),
            "{file} should contain {planted}"
        );
    }

    let (snapshot, warnings) = fixture();
    assert!(!warnings.is_empty());
    assert_clean("the snapshot", &snapshot.to_json_string());
    assert_clean("the snapshot (debug)", &format!("{snapshot:?}"));
    for warning in &warnings {
        assert_clean("a warning", &warning.to_string());
        assert_clean("a warning (debug)", &format!("{warning:?}"));
    }
}

#[test]
fn warnings_about_broken_entries_do_not_quote_them() {
    // Entries that are not understood are reported by position, never by content.
    let mut raw = fixture_raw();
    for list in [
        &mut raw.states,
        &mut raw.entity_registry,
        &mut raw.device_registry,
        &mut raw.area_registry,
        &mut raw.floor_registry,
        &mut raw.label_registry,
    ] {
        let list = list.as_array_mut().unwrap();
        list.push(json!("SENTINEL_NOT_AN_OBJECT"));
        list.push(
            json!({"entity_id": "SENTINEL_NOT_AN_ENTITY_ID", "id": 31337, "state": "SENTINEL"}),
        );
    }
    raw.config["unit_system"]["temperature"] = json!({"SENTINEL_KEY": "SENTINEL_VALUE"});

    let (snapshot, warnings) = Snapshot::from_raw(&raw).unwrap();
    let malformed = warnings
        .iter()
        .filter(|warning| warning.kind == WarningKind::MalformedEntry)
        .count();
    assert_eq!(malformed, 12);
    assert!(
        warnings
            .iter()
            .any(|warning| warning.kind == WarningKind::UnexpectedConfigValue)
    );
    assert!(!snapshot.unit_system.contains_key("temperature"));
    assert_clean("the snapshot", &snapshot.to_json_string());
    for warning in &warnings {
        assert_clean("a warning", &warning.to_string());
    }
}

// ---------------------------------------------------------------------------------------------------
// Determinism and round trip

/// The same value with the keys of every object in reverse order. With `keep_fields`, the entries of
/// objects under a `fields` key stay in order: that is where service fields are declared.
fn reverse_keys(value: &Value, keep_fields: bool) -> Value {
    fn object(map: &Map<String, Value>, reverse: bool, keep_fields: bool) -> Value {
        let mut entries: Vec<(String, Value)> = map
            .iter()
            .map(|(key, value)| {
                let value = match value {
                    Value::Object(inner) if keep_fields && key == "fields" => {
                        object(inner, false, keep_fields)
                    }
                    other => reverse_keys(other, keep_fields),
                };
                (key.clone(), value)
            })
            .collect();
        if reverse {
            entries.reverse();
        }
        Value::Object(entries.into_iter().collect())
    }
    match value {
        Value::Object(map) => object(map, true, keep_fields),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| reverse_keys(item, keep_fields))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// A list of entries in another order: reversed, then rotated so nothing stays in the middle either.
fn reorder_list(value: &Value) -> Value {
    let mut items: Vec<Value> = value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| reverse_keys(item, false))
        .collect();
    items.reverse();
    let shift = items.len().min(3);
    items.rotate_left(shift);
    Value::Array(items)
}

fn reordered(raw: &RawDump) -> RawDump {
    RawDump {
        config: reverse_keys(&raw.config, false),
        states: reorder_list(&raw.states),
        services: reverse_keys(&raw.services, true),
        entity_registry: reorder_list(&raw.entity_registry),
        device_registry: reorder_list(&raw.device_registry),
        area_registry: reorder_list(&raw.area_registry),
        floor_registry: reorder_list(&raw.floor_registry),
        label_registry: reorder_list(&raw.label_registry),
    }
}

#[test]
fn the_order_of_the_input_does_not_change_the_output() {
    let raw = fixture_raw();
    let shuffled = reordered(&raw);

    // The input really is in another order.
    let first_id = |raw: &RawDump| raw.states[0]["entity_id"].clone();
    assert_ne!(first_id(&raw), first_id(&shuffled));
    let first_key = |value: &Value| value.as_object().unwrap().keys().next().unwrap().clone();
    assert_ne!(first_key(&raw.config), first_key(&shuffled.config));
    assert_ne!(first_key(&raw.services), first_key(&shuffled.services));
    assert_ne!(
        first_key(&raw.services["light"]["turn_on"]["fields"]["transition"]),
        first_key(&shuffled.services["light"]["turn_on"]["fields"]["transition"])
    );
    assert_ne!(first_key(&raw.states[0]["attributes"]), {
        let same_entity = shuffled
            .states
            .as_array()
            .unwrap()
            .iter()
            .find(|state| state["entity_id"] == raw.states[0]["entity_id"])
            .unwrap();
        first_key(&same_entity["attributes"])
    });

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
}

// ---------------------------------------------------------------------------------------------------
// Input that is slightly off

#[test]
fn odd_entries_are_reported_and_the_rest_still_converts() {
    let raw = RawDump {
        config: json!({"version": "2026.1.0", "unit_system": {"temperature": "°C"}}),
        floor_registry: json!([{"floor_id": "street_level", "name": "Street level", "level": 0}]),
        area_registry: json!([
            {"area_id": "porch", "name": "Porch", "floor_id": "street_level"},
            {"area_id": "porch", "name": "Second porch", "floor_id": null},
            {"area_id": "attic", "name": "Attic", "floor_id": "roof"},
        ]),
        label_registry: json!([]),
        device_registry: json!([
            {"id": "dev_lamp", "name": "Lamp", "name_by_user": null, "area_id": "shed"},
        ]),
        entity_registry: json!([
            {"entity_id": "light.lamp", "platform": "acme_light", "device_id": "dev_gone",
             "area_id": "nowhere", "labels": ["unknown_label"], "disabled_by": null},
            {"entity_id": "light.lamp", "platform": "other", "disabled_by": null},
            {"entity_id": "switch.off", "platform": "acme_plug", "disabled_by": "user"},
        ]),
        states: json!([
            {"entity_id": "light.lamp", "state": "on", "attributes": {"friendly_name": 12}},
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
                    },
                },
                "open": {"response": {}, "fields": {}, "icon": "mdi:alert"},
                "not_a_service": [],
            },
            "not_a_domain": 3,
        }),
    };
    let (snapshot, warnings) = Snapshot::from_raw(&raw).unwrap();

    // References to things that do not exist are dropped: every id in a snapshot resolves.
    let lamp = &snapshot.entities["light.lamp"];
    assert_eq!(
        (lamp.device_id.as_ref(), lamp.area_id.as_ref()),
        (None, None)
    );
    assert!(lamp.labels.is_empty());
    assert_eq!(
        lamp.platform.as_deref(),
        Some("acme_light"),
        "the first entry wins"
    );
    assert_eq!(lamp.name, None);
    assert_eq!(lamp.attributes["friendly_name"], JsonType::Number);
    assert_eq!(snapshot.devices["dev_lamp"].area_id, None);
    assert_eq!(snapshot.areas["attic"].floor_id, None);
    assert_eq!(snapshot.areas["porch"].name, "Porch");
    assert_eq!(snapshot.entities.len(), 1);

    let odd = service(&snapshot, "acme", "odd");
    assert_eq!(odd.response, ResponseKind::None);
    assert_eq!(
        layout(odd),
        [("twice", None), ("both", None), ("flag", None)]
    );
    assert!(field(odd, "both").selector.is_none());
    assert_eq!(
        field(odd, "twice").selector.as_ref().unwrap().kind,
        "boolean"
    );
    assert!(!field(odd, "flag").required);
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
        "DisabledEntity | switch.off",
        "MalformedEntry | states entry 3",
        "MalformedEntry | acme.odd.broken",
        "MalformedEntry | acme.not_a_service",
        "MalformedEntry | services of not_a_domain",
        "DuplicateId | area porch",
        "DuplicateId | light.lamp in the entity registry",
        "DuplicateId | light.lamp in the states",
        "DanglingReference | the floor of area attic",
        "DanglingReference | the area of device dev_lamp",
        "DanglingReference | the device of light.lamp",
        "DanglingReference | the area of light.lamp",
        "DanglingReference | a label of light.lamp",
        "UnexpectedAttributeShape | attribute `friendly_name` of light.lamp",
        "MalformedSelector | acme.odd.both",
        "DuplicateField | acme.odd.twice",
        "UnknownResponseShape | acme.odd",
        "UnknownResponseShape | acme.open",
        "UnexpectedProperty | `required` in acme.odd.flag",
        "UnexpectedProperty | `icon` in acme.open",
    ];
    assert_eq!(
        lines,
        expected.iter().map(|line| (*line).to_owned()).collect()
    );
}

#[test]
fn a_missing_file_is_named() {
    let error = RawDump::from_dir(fixture_dir().join("no-such-directory")).unwrap_err();
    assert!(matches!(error, Error::Io { .. }));
    assert!(error.to_string().contains("config.json"));
}

// ---------------------------------------------------------------------------------------------------
// The command line

#[test]
fn the_cli_writes_the_same_snapshot_and_a_summary() {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cli-fixture-snapshot.json");
    let output = Command::new(env!("CARGO_BIN_EXE_ha-codegen"))
        .arg("snapshot")
        .arg("--raw-dir")
        .arg(fixture_dir())
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    assert!(output.stdout.is_empty());

    let (snapshot, _) = fixture();
    assert_eq!(fs::read_to_string(&out).unwrap(), snapshot.to_json_string());

    assert!(stderr.contains("Home Assistant 2026.1.0"), "{stderr}");
    assert!(stderr.contains("39 entities in 25 domains"), "{stderr}");
    assert!(stderr.contains("  sensor            11\n"), "{stderr}");
    assert!(stderr.contains("13 services in 9 domains"), "{stderr}");
    assert!(stderr.contains("6 warnings"), "{stderr}");
    assert!(stderr.contains("1  disabled entities skipped"), "{stderr}");
    assert!(
        stderr.contains("warning: acme_heater.boost.expert.raw_payload: has no selector"),
        "{stderr}"
    );
    assert_clean("the summary", &stderr);
}

#[test]
fn the_cli_fails_with_a_message_when_the_input_is_missing() {
    let output = Command::new(env!("CARGO_BIN_EXE_ha-codegen"))
        .args(["snapshot", "--raw-dir"])
        .arg(fixture_dir().join("no-such-directory"))
        .arg("--out")
        .arg(Path::new(env!("CARGO_TARGET_TMPDIR")).join("never-written.json"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .starts_with("error: cannot access ")
    );
}
