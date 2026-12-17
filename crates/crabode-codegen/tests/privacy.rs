//! The privacy test: nothing gets from a raw dump into a snapshot unless it is listed here.
//!
//! Every string and every number in the fixture dump is replaced by a marker that is found nowhere
//! else (`zq17zq`, 900000017), and the test remembers where each marker was planted. Markers are also
//! planted where values tend to hide: in attribute keys, in attributes that are capabilities on some
//! other domain, in unknown keys, in entries that are broken. Then the dump is converted, and every
//! marker that shows up in the snapshot must be in a place that [`allowed`] lists for the place it came
//! from. No marker may show up in a warning at all.
//!
//! So the test fails by default: something new that comes through, whether a new field of the snapshot
//! or a new source for an old one, is a failure until it is added to the list on purpose.
//!
//! What is left as it is, because the converter needs it to make sense of the dump: entity ids, the ids
//! that tie the registries together (device, area, floor and label ids), `"state": "RUNNING"` in the
//! configuration, and the keys of objects other than attributes (domains, service names, field keys,
//! selector kinds).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::Path;

use crabode_codegen::{RawDump, Snapshot};
use serde_json::{Map, Value, json};

// ---------------------------------------------------------------------------------------------------
// The list

/// Where the value of an attribute may be stored, by domain. Written out here on purpose and not taken
/// from the crate: adding a capability to the crate's table must fail this test until it is added here.
const CAPABILITIES: &[(&str, &[(&str, Shape)])] = &[
    (
        "light",
        &[
            ("supported_color_modes", Shape::List),
            ("min_color_temp_kelvin", Shape::Number),
            ("max_color_temp_kelvin", Shape::Number),
            ("effect_list", Shape::List),
        ],
    ),
    ("select", &[("options", Shape::List)]),
    ("input_select", &[("options", Shape::List)]),
    ("sensor", &[("options", Shape::List)]),
    (
        "number",
        &[
            ("min", Shape::Number),
            ("max", Shape::Number),
            ("step", Shape::Number),
            ("mode", Shape::Text),
        ],
    ),
    (
        "input_number",
        &[
            ("min", Shape::Number),
            ("max", Shape::Number),
            ("step", Shape::Number),
            ("mode", Shape::Text),
        ],
    ),
    (
        "text",
        &[
            ("min", Shape::Number),
            ("max", Shape::Number),
            ("mode", Shape::Text),
            ("pattern", Shape::Text),
        ],
    ),
    (
        "input_text",
        &[
            ("min", Shape::Number),
            ("max", Shape::Number),
            ("mode", Shape::Text),
            ("pattern", Shape::Text),
        ],
    ),
    (
        "climate",
        &[
            ("hvac_modes", Shape::List),
            ("preset_modes", Shape::List),
            ("fan_modes", Shape::List),
            ("swing_modes", Shape::List),
            ("swing_horizontal_modes", Shape::List),
            ("min_temp", Shape::Number),
            ("max_temp", Shape::Number),
            ("target_temp_step", Shape::Number),
            ("min_humidity", Shape::Number),
            ("max_humidity", Shape::Number),
        ],
    ),
    (
        "fan",
        &[
            ("preset_modes", Shape::List),
            ("percentage_step", Shape::Number),
        ],
    ),
    (
        "humidifier",
        &[
            ("available_modes", Shape::List),
            ("min_humidity", Shape::Number),
            ("max_humidity", Shape::Number),
        ],
    ),
    (
        "media_player",
        &[
            ("source_list", Shape::List),
            ("sound_mode_list", Shape::List),
        ],
    ),
    ("vacuum", &[("fan_speed_list", Shape::List)]),
    (
        "water_heater",
        &[
            ("operation_list", Shape::List),
            ("min_temp", Shape::Number),
            ("max_temp", Shape::Number),
        ],
    ),
    ("event", &[("event_types", Shape::List)]),
    ("siren", &[("available_tones", Shape::List)]),
    ("remote", &[("activity_list", Shape::List)]),
];

#[derive(Clone, Copy)]
enum Shape {
    List,
    Number,
    Text,
}

/// (where in the snapshot, where in the dump): the only ways a value may get through.
///
/// Paths are `/`-separated; `*` stands for one step and a final `**` for any number of steps. Lists add
/// no step. In the snapshot an entity is named by its domain; in the dump a state is.
fn allowed() -> Vec<(String, String)> {
    let mut rules: Vec<(String, String)> = [
        ("ha_version", "config/version"),
        ("unit_system/*", "config/unit_system/*"),
        ("unit_system/{key}", "config/unit_system/{key}"),
        ("floors/*/name", "floor_registry/name"),
        ("floors/*/level", "floor_registry/level"),
        ("areas/*/name", "area_registry/name"),
        ("labels/*/name", "label_registry/name"),
        // Entities: what describes them, and of all other attributes the key, if it is a plain name.
        ("entities/*/name", "states/*/attributes/friendly_name"),
        ("entities/*/name", "entity_registry/name"),
        ("entities/*/name", "entity_registry/original_name"),
        ("entities/*/platform", "entity_registry/platform"),
        (
            "entities/*/entity_category",
            "entity_registry/entity_category",
        ),
        (
            "entities/*/device_class",
            "states/*/attributes/device_class",
        ),
        (
            "entities/*/unit_of_measurement",
            "states/*/attributes/unit_of_measurement",
        ),
        ("entities/*/state_class", "states/*/attributes/state_class"),
        (
            "entities/*/supported_features",
            "states/*/attributes/supported_features",
        ),
        (
            "entities/*/attributes/{key}",
            "states/*/attributes/{plain key}",
        ),
        // Services: their description, from `get_services` or from the translations. Fields are found
        // directly in a service or one level down, in a section.
        ("services/*/*/name", "services/*/*/name"),
        ("services/*/*/name", "service_translations/service name"),
        ("services/*/*/description", "services/*/*/description"),
        (
            "services/*/*/description",
            "service_translations/service description",
        ),
        ("services/*/*/target/**", "services/*/*/target/**"),
        ("services/*/*/fields/*/name", "services/*/*/fields/*/name"),
        (
            "services/*/*/fields/*/name",
            "services/*/*/fields/*/fields/*/name",
        ),
        (
            "services/*/*/fields/*/name",
            "service_translations/field name",
        ),
        (
            "services/*/*/fields/*/description",
            "services/*/*/fields/*/description",
        ),
        (
            "services/*/*/fields/*/description",
            "services/*/*/fields/*/fields/*/description",
        ),
        (
            "services/*/*/fields/*/description",
            "service_translations/field description",
        ),
        (
            "services/*/*/fields/*/default/**",
            "services/*/*/fields/*/default/**",
        ),
        (
            "services/*/*/fields/*/default/**",
            "services/*/*/fields/*/fields/*/default/**",
        ),
        (
            "services/*/*/fields/*/filter/**",
            "services/*/*/fields/*/filter/**",
        ),
        (
            "services/*/*/fields/*/filter/**",
            "services/*/*/fields/*/fields/*/filter/**",
        ),
        (
            "services/*/*/fields/*/selector/config/**",
            "services/*/*/fields/*/selector/*/**",
        ),
        (
            "services/*/*/fields/*/selector/config/**",
            "services/*/*/fields/*/fields/*/selector/*/**",
        ),
    ]
    .into_iter()
    .map(|(output, origin)| (output.to_owned(), origin.to_owned()))
    .collect();
    for (domain, attributes) in CAPABILITIES {
        for (attribute, _) in *attributes {
            rules.push((
                format!("entities/{domain}/capabilities/{attribute}"),
                format!("states/{domain}/attributes/{attribute}"),
            ));
        }
    }
    rules
}

fn matches(pattern: &str, path: &[String]) -> bool {
    // A step in braces (`{key}`, `{value as key}`) says what kind of thing was found or planted, and
    // has to be named: a wildcard does not cover it.
    let named = |step: &String| step.starts_with('{');
    let parts: Vec<&str> = pattern.split('/').collect();
    for (index, part) in parts.iter().enumerate() {
        if *part == "**" {
            return !path.iter().skip(index).any(named);
        }
        match path.get(index) {
            Some(step) if part == step || (*part == "*" && !named(step)) => {}
            _ => return false,
        }
    }
    parts.len() == path.len()
}

// ---------------------------------------------------------------------------------------------------
// Planting markers

const NUMBER_BASE: u64 = 900_000_000;

/// The markers planted so far; a marker's number is its position in the list of origins.
#[derive(Default)]
struct Planted {
    origins: Vec<Vec<String>>,
}

impl Planted {
    fn next(&mut self, origin: &[String]) -> usize {
        self.origins.push(origin.to_vec());
        self.origins.len() - 1
    }

    fn text(&mut self, origin: &[String]) -> String {
        format!("zq{}zq", self.next(origin))
    }

    fn number(&mut self, origin: &[String]) -> u64 {
        NUMBER_BASE + self.next(origin) as u64
    }

    /// Replaces every string and number below `value` with a marker. `origin` says where `value` is;
    /// `keep` names the keys whose values stay as they are.
    fn plant(&mut self, value: &mut Value, origin: &mut Vec<String>, keep: &[&str]) {
        match value {
            Value::String(text) => *text = self.text(origin),
            Value::Number(_) => *value = json!(self.number(origin)),
            Value::Array(items) => {
                for item in items {
                    self.plant(item, origin, keep);
                }
            }
            Value::Object(map) => {
                for (key, value) in map {
                    if keep.contains(&key.as_str()) {
                        continue;
                    }
                    origin.push(key.clone());
                    self.plant(value, origin, keep);
                    origin.pop();
                }
            }
            Value::Null | Value::Bool(_) => {}
        }
    }

    /// The markers in a piece of text, whether planted as text or as a number.
    fn find(&self, text: &str) -> Vec<usize> {
        let bytes = text.as_bytes();
        let digits_from = |start: usize| {
            let length = bytes[start..]
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            &text[start..start + length]
        };
        let mut found = Vec::new();
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index..].starts_with(b"zq") {
                let digits = digits_from(index + 2);
                let end = index + 2 + digits.len();
                if !digits.is_empty() && bytes[end..].starts_with(b"zq") {
                    found.push(digits.parse().unwrap());
                    index = end + 2;
                    continue;
                }
            }
            if bytes[index].is_ascii_digit() {
                let digits = digits_from(index);
                if let Ok(number) = digits.parse::<u64>()
                    && (NUMBER_BASE..NUMBER_BASE + self.origins.len() as u64).contains(&number)
                {
                    found.push(usize::try_from(number - NUMBER_BASE).unwrap());
                }
                index += digits.len();
                continue;
            }
            index += 1;
        }
        found
    }
}

fn path(steps: &[&str]) -> Vec<String> {
    steps.iter().map(|&step| step.to_owned()).collect()
}

fn domain_of(entry: &Value) -> String {
    let entity_id = entry["entity_id"].as_str().unwrap_or("?.?");
    entity_id.split('.').next().unwrap().to_owned()
}

/// A value of the shape a capability attribute has; the strings and numbers in it become markers later.
fn example(shape: Shape) -> Value {
    match shape {
        Shape::List => json!(["first", "second"]),
        Shape::Number => json!(1),
        Shape::Text => json!("text"),
    }
}

/// The fixture with additions (see the module documentation) and then a marker in every value.
fn planted_dump() -> (RawDump, Planted) {
    let mut raw =
        RawDump::from_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw"))
            .expect("the fixture loads");
    let mut planted = Planted::default();

    let all_capability_names: BTreeSet<(&str, usize)> = CAPABILITIES
        .iter()
        .flat_map(|(_, attributes)| attributes.iter())
        .map(|(name, shape)| (*name, *shape as usize))
        .collect();
    let shape_of = |index: usize| [Shape::List, Shape::Number, Shape::Text][index];

    // --- states --------------------------------------------------------------------------------------
    let states = raw.states.as_array_mut().unwrap();
    // An entity of every domain that has capabilities, so that every rule of the list is exercised…
    for (domain, _) in CAPABILITIES {
        states.push(json!({"entity_id": format!("{domain}.privacy_probe"), "state": "on", "attributes": {}}));
        // …and one whose capability attributes have the wrong shape.
        let odd: Map<String, Value> = all_capability_names
            .iter()
            .map(|(name, _)| {
                (
                    (*name).to_owned(),
                    json!({"inside": "an object", "level": [1, "two"]}),
                )
            })
            .collect();
        states.push(json!({"entity_id": format!("{domain}.privacy_probe_odd"), "state": "on", "attributes": odd}));
    }
    // Every attribute name that is a capability on *some* domain, on every entity. The reviewer's
    // probes are among them: `mode` on a light, `min` and `max` on a sensor.
    for state in states.iter_mut() {
        let attributes = state["attributes"].as_object_mut().unwrap();
        for (name, shape) in &all_capability_names {
            attributes
                .entry((*name).to_owned())
                .or_insert_with(|| example(shape_of(*shape)));
        }
    }
    // Entries that are not entries.
    states.push(json!("not an object"));
    states.push(json!({"entity_id": "Not An Entity Id", "state": "on", "attributes": {"a": "b"}}));
    states.push(json!({"entity_id": 12, "state": 13}));
    for state in states.iter_mut() {
        let domain = domain_of(state);
        planted.plant(state, &mut path(&["states", &domain]), &["entity_id"]);
        // Attribute keys, which the walk above does not touch: one that is a plain name and comes
        // through as a key, and three that are values in disguise (a date, a name, an address).
        let Some(attributes) = state.get_mut("attributes").and_then(Value::as_object_mut) else {
            continue;
        };
        let plain = planted.text(&path(&["states", &domain, "attributes", "{plain key}"]));
        attributes.insert(plain, json!(true));
        let origin = path(&["states", &domain, "attributes", "{value as key}"]);
        let marker = planted.text(&origin);
        attributes.insert(format!("2031-04-01T10:00:00 {marker}"), json!(true));
        let marker = planted.text(&origin);
        attributes.insert(format!("Alex Example {marker}"), json!(1.5));
        let marker = planted.text(&origin);
        attributes.insert(format!("12 Example Road, {marker}"), json!("x"));
        let marker = planted.number(&origin);
        attributes.insert(format!("{marker}"), json!(null));
    }

    // --- registries ----------------------------------------------------------------------------------
    let entity_registry = raw.entity_registry.as_array_mut().unwrap();
    // An entity that only the registry knows, with a name the user gave it.
    entity_registry.push(json!({
        "entity_id": "switch.privacy_named", "name": "given", "original_name": "original",
        "platform": "acme", "disabled_by": null, "hidden_by": null, "unique_id": "unique",
    }));
    for (list, name, keep) in [
        (
            &mut raw.entity_registry,
            "entity_registry",
            &["entity_id", "device_id", "area_id", "labels"][..],
        ),
        (
            &mut raw.device_registry,
            "device_registry",
            &["id", "area_id"][..],
        ),
        (
            &mut raw.area_registry,
            "area_registry",
            &["area_id", "floor_id"][..],
        ),
        (&mut raw.floor_registry, "floor_registry", &["floor_id"][..]),
        (&mut raw.label_registry, "label_registry", &["label_id"][..]),
    ] {
        let list = list.as_array_mut().unwrap();
        list.push(json!("not an object"));
        list.push(
            json!({"entity_id": "Not An Entity Id", "id": 12, "name": "nameless", "level": 1.5}),
        );
        for entry in list {
            planted.plant(entry, &mut path(&[name]), keep);
        }
    }
    // Ids that are in a list twice, or that point at nothing, after the markers are in: these are kept
    // as they are, so they must not show up either.
    let duplicate = raw.area_registry[0].clone();
    raw.area_registry.as_array_mut().unwrap().push(duplicate);
    raw.entity_registry[0]["device_id"] =
        json!(planted.text(&path(&["entity_registry", "device_id"])));
    raw.entity_registry[1]["area_id"] = json!(planted.text(&path(&["entity_registry", "area_id"])));
    raw.entity_registry[2]["labels"] = json!([planted.text(&path(&["entity_registry", "labels"]))]);
    raw.area_registry[1]["floor_id"] = json!(planted.text(&path(&["area_registry", "floor_id"])));
    raw.device_registry[0]["area_id"] = json!(planted.text(&path(&["device_registry", "area_id"])));
    // A level that is not a whole number.
    let level = planted.number(&path(&["floor_registry", "level"]));
    raw.floor_registry[0]["level"] = json!(f64::from(u32::try_from(level).unwrap()) + 0.5);

    // --- configuration -------------------------------------------------------------------------------
    planted.plant(&mut raw.config, &mut path(&["config"]), &["state"]);
    let units = raw.config["unit_system"].as_object_mut().unwrap();
    let key = planted.text(&path(&["config", "unit_system", "{key}"]));
    units.insert(key, json!("a unit"));
    planted.plant(
        &mut raw.config["unit_system"],
        &mut path(&["config", "unit_system"]),
        &[],
    );
    // A unit that is not a string: reported, and neither its key nor its value repeated.
    let units = raw.config["unit_system"].as_object_mut().unwrap();
    let key = planted.text(&path(&["config", "unit_system", "{key of something odd}"]));
    let value = planted.number(&path(&["config", "unit_system", "{something odd}"]));
    units.insert(key, json!([value]));

    // --- services ------------------------------------------------------------------------------------
    planted.plant(&mut raw.services, &mut path(&["services"]), &[]);
    for services in raw.services.as_object_mut().unwrap().values_mut() {
        for service in services.as_object_mut().unwrap().values_mut() {
            // Keys nobody knows, in a service, in a field and in a field inside a section.
            let origin = path(&["services", "{unknown key}"]);
            let unknown =
                |planted: &mut Planted| (planted.text(&origin), json!(planted.text(&origin)));
            let (key, value) = unknown(&mut planted);
            service.as_object_mut().unwrap().insert(key, value);
            for field in service["fields"].as_object_mut().unwrap().values_mut() {
                let (key, value) = unknown(&mut planted);
                field.as_object_mut().unwrap().insert(key, value);
                if let Some(inner) = field.get_mut("fields").and_then(Value::as_object_mut) {
                    for field in inner.values_mut() {
                        let (key, value) = unknown(&mut planted);
                        field.as_object_mut().unwrap().insert(key, value);
                    }
                }
            }
        }
    }

    // --- translations --------------------------------------------------------------------------------
    let resources = raw.service_translations.as_mut().unwrap()["resources"]
        .as_object_mut()
        .unwrap();
    for (key, text) in resources.iter_mut() {
        let parts: Vec<&str> = key.split('.').collect();
        let kind = match parts.as_slice() {
            ["component", _, "services", _, "name"] => "service name",
            ["component", _, "services", _, "description"] => "service description",
            ["component", _, "services", _, "fields", _, "name"] => "field name",
            ["component", _, "services", _, "fields", _, "description"] => "field description",
            ["component", _, "services", _, "sections", _, "name"] => "section name",
            _ => "something else",
        };
        *text = json!(planted.text(&path(&["service_translations", kind])));
    }

    (raw, planted)
}

// ---------------------------------------------------------------------------------------------------
// Looking for them

/// Every marker in the snapshot with the place it is in.
fn markers_in(
    value: &Value,
    place: &mut Vec<String>,
    planted: &Planted,
    found: &mut Vec<(usize, Vec<String>)>,
) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                for marker in planted.find(key) {
                    let mut place = place.clone();
                    place.push("{key}".to_owned());
                    found.push((marker, place));
                }
                // An entity is named by its domain: that is what decides which capabilities it has.
                let step = if place.len() == 1 && place[0] == "entities" {
                    key.split('.').next().unwrap().to_owned()
                } else {
                    key.clone()
                };
                place.push(step);
                markers_in(value, place, planted, found);
                place.pop();
            }
        }
        Value::Array(items) => {
            for item in items {
                markers_in(item, place, planted, found);
            }
        }
        Value::String(text) => {
            for marker in planted.find(text) {
                found.push((marker, place.clone()));
            }
        }
        Value::Number(number) => {
            for marker in planted.find(&number.to_string()) {
                found.push((marker, place.clone()));
            }
        }
        Value::Null | Value::Bool(_) => {}
    }
}

#[test]
fn only_what_is_listed_gets_from_the_dump_into_the_snapshot() {
    let (raw, planted) = planted_dump();
    let (snapshot, warnings) = Snapshot::from_raw(&raw).expect("the planted dump converts");

    let text = snapshot.to_json_string();
    let mut found = Vec::new();
    markers_in(
        &serde_json::from_str(&text).unwrap(),
        &mut Vec::new(),
        &planted,
        &mut found,
    );
    // Looking at the parsed snapshot must not miss anything that is in the text.
    assert_eq!(found.len(), planted.find(&text).len());
    assert!(
        found.len() > 500,
        "only {} markers came through: is the fixture planted?",
        found.len()
    );

    let rules = allowed();
    let mut used = BTreeSet::new();
    let mut leaks = BTreeSet::new();
    for (marker, place) in &found {
        let origin = &planted.origins[*marker];
        let rule = rules
            .iter()
            .position(|(output, source)| matches(output, place) && matches(source, origin));
        match rule {
            Some(rule) => {
                used.insert(rule);
            }
            None => {
                leaks.insert(format!("{}  <-  {}", place.join("/"), origin.join("/")));
            }
        }
    }
    assert!(
        leaks.is_empty(),
        "values got into the snapshot in ways that are not on the list:\n  {}",
        leaks.into_iter().collect::<Vec<_>>().join("\n  ")
    );

    // A rule that nothing used is either out of date or not tested: both are worth knowing.
    let unused: Vec<String> = rules
        .iter()
        .enumerate()
        .filter(|(index, _)| !used.contains(index))
        .map(|(_, (output, origin))| format!("{output}  <-  {origin}"))
        .collect();
    assert!(
        unused.is_empty(),
        "rules that nothing used:\n  {}",
        unused.join("\n  ")
    );

    // Warnings name places, never contents.
    assert!(warnings.len() > 100, "{} warnings", warnings.len());
    let mut quoted = BTreeSet::new();
    for warning in &warnings {
        for text in [warning.to_string(), format!("{warning:?}")] {
            for marker in planted.find(&text) {
                quoted.insert(format!(
                    "{:?}  <-  {}",
                    warning.kind,
                    planted.origins[marker].join("/")
                ));
            }
        }
    }
    assert!(
        quoted.is_empty(),
        "warnings repeat values from the dump:\n  {}",
        quoted.into_iter().collect::<Vec<_>>().join("\n  ")
    );
}

#[test]
fn the_test_itself_notices_markers() {
    // If the search for markers were broken, the test above would pass by finding nothing.
    let mut planted = Planted::default();
    let origin = path(&["somewhere"]);
    let first = planted.text(&origin);
    let second = planted.number(&origin);
    let third = planted.text(&origin);
    assert_eq!(
        (first.as_str(), second, third.as_str()),
        ("zq0zq", 900_000_001, "zq2zq")
    );

    let text = format!("a {first} b {second}.5 c [{third}] 900000003 12 zq zq9 zq{third}");
    assert_eq!(planted.find(&text), [0, 1, 2, 2]);

    assert!(matches("a/*/c", &path(&["a", "b", "c"])));
    assert!(!matches("a/*/c", &path(&["a", "b", "c", "d"])));
    assert!(!matches("a/*/c", &path(&["a", "b"])));
    assert!(matches("a/**", &path(&["a"])));
    assert!(matches("a/**", &path(&["a", "b", "c"])));
    assert!(!matches("a/**", &path(&["b", "a"])));
    assert!(matches("a/{key}", &path(&["a", "{key}"])));
    assert!(!matches("a/*", &path(&["a", "{key}"])));
    assert!(!matches("a/**", &path(&["a", "b", "{key}"])));
}
