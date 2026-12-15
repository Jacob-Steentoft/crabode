//! Raw responses → [`Snapshot`].
//!
//! The rule for everything in here: copy what is listed, ignore the rest. Nothing is passed through
//! wholesale except the parts of service descriptions that are schema by nature (targets, selectors,
//! filters, defaults, examples).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::{
    Area, CAPABILITY_ATTRIBUTES, CapabilityShape, Device, Entity, Field, Floor, JsonType, Label,
    ResponseKind, SCHEMA_VERSION, Selector, Service, Snapshot, StateKind,
};
use crate::error::{Error, Warning, WarningKind};
use crate::raw::RawDump;

type Object = Map<String, Value>;

pub(super) fn snapshot_from_raw(raw: &RawDump) -> Result<(Snapshot, Vec<Warning>), Error> {
    let mut warnings = Vec::new();
    let w = &mut warnings;

    let config = object(&raw.config, "the configuration (get_config)")?;
    let ha_version = match config.get("version") {
        Some(Value::String(version)) => version.clone(),
        other => {
            return Err(Error::UnexpectedShape {
                what: "`version` in the configuration (get_config)",
                expected: "string",
                found: other.map_or("nothing", |value| JsonType::of(value).name()),
            });
        }
    };
    let unit_system = unit_system(config, w);

    let floors = floors(array(&raw.floor_registry, "the floor registry")?, w);
    let areas = areas(array(&raw.area_registry, "the area registry")?, &floors, w);
    let labels = labels(array(&raw.label_registry, "the label registry")?, w);
    let devices = devices(
        array(&raw.device_registry, "the device registry")?,
        &areas,
        w,
    );
    let entities = entities(
        array(&raw.entity_registry, "the entity registry")?,
        array(&raw.states, "the states (get_states)")?,
        &Registries {
            areas: &areas,
            devices: &devices,
            labels: &labels,
        },
        w,
    );
    let services = services(object(&raw.services, "the services (get_services)")?, w);

    warnings.sort();
    let snapshot = Snapshot {
        schema_version: SCHEMA_VERSION,
        ha_version,
        unit_system,
        floors,
        areas,
        labels,
        devices,
        entities,
        services,
    };
    Ok((snapshot, warnings))
}

// ---------------------------------------------------------------------------------------------------
// Small helpers

fn object<'a>(value: &'a Value, what: &'static str) -> Result<&'a Object, Error> {
    value.as_object().ok_or(Error::UnexpectedShape {
        what,
        expected: "object",
        found: JsonType::of(value).name(),
    })
}

fn array<'a>(value: &'a Value, what: &'static str) -> Result<&'a [Value], Error> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or(Error::UnexpectedShape {
            what,
            expected: "array",
            found: JsonType::of(value).name(),
        })
}

/// A string that is present and not empty.
fn string<'a>(object: &'a Object, key: &str) -> Option<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn owned_string(object: &Object, key: &str) -> Option<String> {
    string(object, key).map(str::to_owned)
}

/// Inserts under an id; a second entry with the same id is reported and dropped.
fn insert_unique<T>(
    map: &mut BTreeMap<String, T>,
    id: &str,
    value: T,
    what: &str,
    w: &mut Vec<Warning>,
) {
    match map.entry(id.to_owned()) {
        Entry::Vacant(slot) => {
            slot.insert(value);
        }
        Entry::Occupied(_) => w.push(Warning::new(
            WarningKind::DuplicateId,
            format!("{what} {id}"),
        )),
    }
}

/// Keeps a reference only if it points at something; reports it otherwise.
fn resolve<T>(
    id: Option<&str>,
    known: &BTreeMap<String, T>,
    subject: impl FnOnce() -> String,
    w: &mut Vec<Warning>,
) -> Option<String> {
    let id = id?;
    if known.contains_key(id) {
        Some(id.to_owned())
    } else {
        w.push(Warning::new(WarningKind::DanglingReference, subject()));
        None
    }
}

/// The same value with the keys of every object sorted, so the output does not depend on the order
/// Home Assistant happened to send them in. Arrays keep their order.
fn normalise(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key.clone(), normalise(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(normalise).collect()),
        other => other.clone(),
    }
}

/// A normalised copy, or `None` for a missing value or `null`.
fn optional_value(object: &Object, key: &str) -> Option<Value> {
    object
        .get(key)
        .filter(|value| !value.is_null())
        .map(normalise)
}

// ---------------------------------------------------------------------------------------------------
// Configuration and registries

fn unit_system(config: &Object, w: &mut Vec<Warning>) -> BTreeMap<String, String> {
    let mut units = BTreeMap::new();
    match config.get("unit_system") {
        Some(Value::Object(raw)) => {
            for (quantity, unit) in raw {
                match unit {
                    Value::String(unit) => {
                        units.insert(quantity.clone(), unit.clone());
                    }
                    _ => w.push(Warning::new(
                        WarningKind::UnexpectedConfigValue,
                        format!("unit_system.{quantity} in the configuration"),
                    )),
                }
            }
        }
        _ => w.push(Warning::new(
            WarningKind::UnexpectedConfigValue,
            "unit_system in the configuration",
        )),
    }
    units
}

/// The entries of a list that are objects with a usable id. The others are reported by their position:
/// an id that is not one could be anything.
fn entries<'a>(
    list: &'a [Value],
    id_key: &str,
    what: &str,
    w: &mut Vec<Warning>,
) -> Vec<(&'a str, &'a Object)> {
    let mut found = Vec::with_capacity(list.len());
    for (index, entry) in list.iter().enumerate() {
        let usable = entry.as_object().and_then(|object| {
            let id = string(object, id_key)?;
            if id_key == "entity_id" {
                split_entity_id(id)?;
            }
            Some((id, object))
        });
        match usable {
            Some(entry) => found.push(entry),
            None => w.push(Warning::new(
                WarningKind::MalformedEntry,
                format!("{what} entry {index}"),
            )),
        }
    }
    found
}

fn floors(list: &[Value], w: &mut Vec<Warning>) -> BTreeMap<String, Floor> {
    let mut floors = BTreeMap::new();
    for (id, entry) in entries(list, "floor_id", "floor registry", w) {
        let floor = Floor {
            name: owned_string(entry, "name").unwrap_or_else(|| id.to_owned()),
            level: entry.get("level").and_then(Value::as_i64),
        };
        insert_unique(&mut floors, id, floor, "floor", w);
    }
    floors
}

fn areas(
    list: &[Value],
    floors: &BTreeMap<String, Floor>,
    w: &mut Vec<Warning>,
) -> BTreeMap<String, Area> {
    let mut areas = BTreeMap::new();
    for (id, entry) in entries(list, "area_id", "area registry", w) {
        let area = Area {
            name: owned_string(entry, "name").unwrap_or_else(|| id.to_owned()),
            floor_id: resolve(
                string(entry, "floor_id"),
                floors,
                || format!("the floor of area {id}"),
                w,
            ),
        };
        insert_unique(&mut areas, id, area, "area", w);
    }
    areas
}

fn labels(list: &[Value], w: &mut Vec<Warning>) -> BTreeMap<String, Label> {
    let mut labels = BTreeMap::new();
    for (id, entry) in entries(list, "label_id", "label registry", w) {
        let label = Label {
            name: owned_string(entry, "name").unwrap_or_else(|| id.to_owned()),
        };
        insert_unique(&mut labels, id, label, "label", w);
    }
    labels
}

fn devices(
    list: &[Value],
    areas: &BTreeMap<String, Area>,
    w: &mut Vec<Warning>,
) -> BTreeMap<String, Device> {
    let mut devices = BTreeMap::new();
    for (id, entry) in entries(list, "id", "device registry", w) {
        // Only these three things are read from a device. Identifiers, connections, serial numbers,
        // URLs and the manufacturer's data stay behind.
        let device = Device {
            name: owned_string(entry, "name_by_user").or_else(|| owned_string(entry, "name")),
            area_id: resolve(
                string(entry, "area_id"),
                areas,
                || format!("the area of device {id}"),
                w,
            ),
        };
        insert_unique(&mut devices, id, device, "device", w);
    }
    devices
}

// ---------------------------------------------------------------------------------------------------
// Entities

struct Registries<'a> {
    areas: &'a BTreeMap<String, Area>,
    devices: &'a BTreeMap<String, Device>,
    labels: &'a BTreeMap<String, Label>,
}

/// `light.porch` → (`light`, `porch`).
fn split_entity_id(entity_id: &str) -> Option<(&str, &str)> {
    entity_id
        .split_once('.')
        .filter(|(domain, object_id)| !domain.is_empty() && !object_id.is_empty())
}

fn entities(
    registry_list: &[Value],
    state_list: &[Value],
    registries: &Registries<'_>,
    w: &mut Vec<Warning>,
) -> BTreeMap<String, Entity> {
    let mut registry: BTreeMap<&str, &Object> = BTreeMap::new();
    let mut disabled: BTreeSet<&str> = BTreeSet::new();
    for (entity_id, entry) in entries(registry_list, "entity_id", "entity registry", w) {
        if registry.contains_key(entity_id) || disabled.contains(entity_id) {
            w.push(Warning::new(
                WarningKind::DuplicateId,
                format!("{entity_id} in the entity registry"),
            ));
        } else if entry.get("disabled_by").is_some_and(|by| !by.is_null()) {
            w.push(Warning::new(WarningKind::DisabledEntity, entity_id));
            disabled.insert(entity_id);
        } else {
            registry.insert(entity_id, entry);
        }
    }

    let mut states: BTreeMap<&str, &Object> = BTreeMap::new();
    for (entity_id, entry) in entries(state_list, "entity_id", "states", w) {
        if disabled.contains(entity_id) {
            continue;
        }
        if states.contains_key(entity_id) {
            w.push(Warning::new(
                WarningKind::DuplicateId,
                format!("{entity_id} in the states"),
            ));
        } else {
            states.insert(entity_id, entry);
        }
    }

    let ids: BTreeSet<&str> = registry.keys().chain(states.keys()).copied().collect();
    ids.into_iter()
        .map(|entity_id| {
            let entity = entity(
                entity_id,
                registry.get(entity_id).copied(),
                states.get(entity_id).copied(),
                registries,
                w,
            );
            (entity_id.to_owned(), entity)
        })
        .collect()
}

fn entity(
    entity_id: &str,
    registry: Option<&Object>,
    state: Option<&Object>,
    registries: &Registries<'_>,
    w: &mut Vec<Warning>,
) -> Entity {
    let (domain, object_id) =
        split_entity_id(entity_id).expect("only well-formed entity ids are collected");
    let mut entity = Entity {
        domain: domain.to_owned(),
        object_id: object_id.to_owned(),
        ..Entity::default()
    };

    if let Some(registry) = registry {
        entity.platform = owned_string(registry, "platform");
        entity.entity_category = owned_string(registry, "entity_category");
        entity.hidden = registry.get("hidden_by").is_some_and(|by| !by.is_null());
        entity.device_id = resolve(
            string(registry, "device_id"),
            registries.devices,
            || format!("the device of {entity_id}"),
            w,
        );
        let own_area = resolve(
            string(registry, "area_id"),
            registries.areas,
            || format!("the area of {entity_id}"),
            w,
        );
        let device_area = || {
            let device = registries.devices.get(entity.device_id.as_deref()?)?;
            device.area_id.clone()
        };
        entity.area_id = own_area.or_else(device_area);

        let labels = registry.get("labels").and_then(Value::as_array);
        let labels: BTreeSet<&str> = labels
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for label in labels {
            if registries.labels.contains_key(label) {
                entity.labels.push(label.to_owned());
            } else {
                w.push(Warning::new(
                    WarningKind::DanglingReference,
                    format!("a label of {entity_id}"),
                ));
            }
        }
    }

    let attributes = state
        .and_then(|state| state.get("attributes"))
        .and_then(Value::as_object);
    if let Some(attributes) = attributes {
        for (key, value) in attributes {
            if !store_attribute(&mut entity, key, value) {
                // Not a value we keep, or not shaped like one: the key and the type are all that is
                // recorded.
                if !value.is_null() && is_described_attribute(key) {
                    w.push(Warning::new(
                        WarningKind::UnexpectedAttributeShape,
                        format!("attribute `{key}` of {entity_id}"),
                    ));
                }
                entity.attributes.insert(key.clone(), JsonType::of(value));
            }
        }
    }

    // The name set in the registry is only a fallback: the state's friendly name already includes it,
    // and the device name where Home Assistant adds that.
    if entity.name.is_none() {
        entity.name = registry.and_then(|registry| {
            owned_string(registry, "name").or_else(|| owned_string(registry, "original_name"))
        });
    }

    let state_value = state
        .and_then(|state| state.get("state"))
        .and_then(Value::as_str);
    entity.state_kind = state_kind(&entity, state_value);
    entity
}

/// The attributes that are stored by value when they have the right shape, outside the capability list.
const DESCRIPTIVE_ATTRIBUTES: [&str; 5] = [
    "friendly_name",
    "device_class",
    "unit_of_measurement",
    "state_class",
    "supported_features",
];

fn is_described_attribute(key: &str) -> bool {
    DESCRIPTIVE_ATTRIBUTES.contains(&key)
        || CAPABILITY_ATTRIBUTES.iter().any(|(name, _)| *name == key)
}

/// Stores the value of an attribute if it is one of the few that are kept and has the expected shape.
/// Returns whether it did.
fn store_attribute(entity: &mut Entity, key: &str, value: &Value) -> bool {
    let text = || value.as_str().map(str::to_owned);
    match key {
        "friendly_name" => store(&mut entity.name, text()),
        "device_class" => store(&mut entity.device_class, text()),
        "unit_of_measurement" => store(&mut entity.unit_of_measurement, text()),
        "state_class" => store(&mut entity.state_class, text()),
        "supported_features" => match value.as_u64() {
            Some(features) => {
                entity.supported_features = features;
                true
            }
            None => false,
        },
        _ => {
            let shape = CAPABILITY_ATTRIBUTES
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, shape)| *shape);
            match shape.and_then(|shape| capability(shape, value)) {
                Some(value) => {
                    entity.capabilities.insert(key.to_owned(), value);
                    true
                }
                None => false,
            }
        }
    }
}

fn store(slot: &mut Option<String>, value: Option<String>) -> bool {
    let stored = value.is_some();
    if stored {
        *slot = value;
    }
    stored
}

/// The value to store for a capability attribute, if it has the expected shape.
fn capability(shape: CapabilityShape, value: &Value) -> Option<Value> {
    let strings = || -> Option<Vec<&str>> { value.as_array()?.iter().map(Value::as_str).collect() };
    match shape {
        CapabilityShape::Number => value.is_number().then(|| value.clone()),
        CapabilityShape::String => value.is_string().then(|| value.clone()),
        CapabilityShape::StringList => strings().map(|_| value.clone()),
        CapabilityShape::StringSet => {
            let sorted: BTreeSet<&str> = strings()?.into_iter().collect();
            Some(sorted.into_iter().map(Value::from).collect())
        }
    }
}

fn state_kind(entity: &Entity, state: Option<&str>) -> Option<StateKind> {
    // What the entity says about itself comes first: it does not change with the moment of the snapshot.
    if entity.device_class.as_deref() == Some("timestamp") {
        return Some(StateKind::Timestamp);
    }
    if entity.unit_of_measurement.is_some() || entity.state_class.is_some() {
        return Some(StateKind::Numeric);
    }
    match state? {
        "unavailable" | "unknown" => None,
        state if state.parse::<f64>().is_ok_and(f64::is_finite) => Some(StateKind::Numeric),
        state if looks_like_timestamp(state) => Some(StateKind::Timestamp),
        _ => Some(StateKind::Text),
    }
}

/// Whether a state starts like `2026-01-31T08:15:00`.
fn looks_like_timestamp(state: &str) -> bool {
    const PATTERN: &[u8] = b"dddd-dd-ddTdd:dd:dd";
    let bytes = state.as_bytes();
    bytes.len() >= PATTERN.len()
        && PATTERN
            .iter()
            .zip(bytes)
            .all(|(pattern, byte)| match pattern {
                b'd' => byte.is_ascii_digit(),
                b'T' => matches!(byte, b'T' | b' '),
                other => byte == other,
            })
}

// ---------------------------------------------------------------------------------------------------
// Services

fn services(raw: &Object, w: &mut Vec<Warning>) -> BTreeMap<String, BTreeMap<String, Service>> {
    let mut domains = BTreeMap::new();
    for (domain, raw_services) in raw {
        let Some(raw_services) = raw_services.as_object() else {
            w.push(Warning::new(
                WarningKind::MalformedEntry,
                format!("services of {domain}"),
            ));
            continue;
        };
        let mut services = BTreeMap::new();
        for (name, raw_service) in raw_services {
            let id = format!("{domain}.{name}");
            match raw_service.as_object() {
                Some(raw_service) => {
                    services.insert(name.clone(), service(&id, raw_service, w));
                }
                None => w.push(Warning::new(WarningKind::MalformedEntry, id)),
            }
        }
        domains.insert(domain.clone(), services);
    }
    domains
}

/// Reports the keys of a description that are not in the list of known ones.
fn report_unknown_keys(raw: &Object, known: &[&str], subject: &str, w: &mut Vec<Warning>) {
    for key in raw.keys().filter(|key| !known.contains(&key.as_str())) {
        w.push(Warning::new(
            WarningKind::UnexpectedProperty,
            format!("`{key}` in {subject}"),
        ));
    }
}

/// A string property; anything else that is not `null` is reported.
fn text_property(raw: &Object, key: &str, subject: &str, w: &mut Vec<Warning>) -> Option<String> {
    match raw.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            w.push(Warning::new(
                WarningKind::UnexpectedProperty,
                format!("`{key}` in {subject}"),
            ));
            None
        }
    }
}

/// A boolean property that defaults to `false`; anything else that is not `null` is reported.
fn flag_property(raw: &Object, key: &str, subject: &str, w: &mut Vec<Warning>) -> bool {
    match raw.get(key) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            w.push(Warning::new(
                WarningKind::UnexpectedProperty,
                format!("`{key}` in {subject}"),
            ));
            false
        }
    }
}

fn service(id: &str, raw: &Object, w: &mut Vec<Warning>) -> Service {
    report_unknown_keys(
        raw,
        &["name", "description", "target", "response", "fields"],
        id,
        w,
    );

    let response = match raw.get("response") {
        None | Some(Value::Null) => ResponseKind::None,
        Some(Value::Object(response)) => match response.get("optional") {
            Some(Value::Bool(true)) => ResponseKind::Optional,
            Some(Value::Bool(false)) => ResponseKind::Required,
            _ => {
                // It does return something. Without knowing more, asking for it is the safe reading.
                w.push(Warning::new(WarningKind::UnknownResponseShape, id));
                ResponseKind::Required
            }
        },
        Some(_) => {
            w.push(Warning::new(WarningKind::UnknownResponseShape, id));
            ResponseKind::None
        }
    };

    let mut fields: Vec<Field> = Vec::new();
    let mut add = |field: Field, w: &mut Vec<Warning>| {
        if fields.iter().any(|existing| existing.key == field.key) {
            w.push(Warning::new(
                WarningKind::DuplicateField,
                format!("{id}.{}", field.key),
            ));
        } else {
            fields.push(field);
        }
    };
    match raw.get("fields") {
        None | Some(Value::Null) => {}
        Some(Value::Object(raw_fields)) => {
            for (key, raw_field) in raw_fields {
                let subject = format!("{id}.{key}");
                let Some(raw_field) = raw_field.as_object() else {
                    w.push(Warning::new(WarningKind::MalformedEntry, subject));
                    continue;
                };
                let Some(inner_fields) = section_fields(raw_field) else {
                    add(field(key, None, raw_field, &subject, w), w);
                    continue;
                };
                // A section: its fields are part of the same flat service data.
                report_unknown_keys(
                    raw_field,
                    &["fields", "collapsed", "name", "description"],
                    &subject,
                    w,
                );
                for (inner_key, inner) in inner_fields {
                    let subject = format!("{id}.{key}.{inner_key}");
                    match inner.as_object() {
                        None => w.push(Warning::new(WarningKind::MalformedEntry, subject)),
                        Some(inner) if section_fields(inner).is_some() => {
                            w.push(Warning::new(WarningKind::NestedSection, subject));
                        }
                        Some(inner) => add(field(inner_key, Some(key), inner, &subject, w), w),
                    }
                }
            }
        }
        Some(_) => w.push(Warning::new(
            WarningKind::UnexpectedProperty,
            format!("`fields` in {id}"),
        )),
    }

    Service {
        name: text_property(raw, "name", id, w),
        description: text_property(raw, "description", id, w),
        target: optional_value(raw, "target"),
        response,
        fields,
    }
}

/// The fields of a section, if the description is one: it has `fields` and no selector of its own.
fn section_fields(raw: &Object) -> Option<&Object> {
    if raw.contains_key("selector") {
        return None;
    }
    raw.get("fields").and_then(Value::as_object)
}

fn field(
    key: &str,
    section: Option<&str>,
    raw: &Object,
    subject: &str,
    w: &mut Vec<Warning>,
) -> Field {
    report_unknown_keys(
        raw,
        &[
            "name",
            "description",
            "required",
            "advanced",
            "default",
            "example",
            "selector",
            "filter",
        ],
        subject,
        w,
    );

    let selector = match raw.get("selector") {
        None | Some(Value::Null) => {
            w.push(Warning::new(WarningKind::FieldWithoutSelector, subject));
            None
        }
        Some(Value::Object(selector)) if selector.len() == 1 => {
            selector.iter().next().map(|(kind, config)| Selector {
                kind: kind.clone(),
                config: match config {
                    Value::Null => Value::Object(Map::new()),
                    config => normalise(config),
                },
            })
        }
        Some(_) => {
            w.push(Warning::new(WarningKind::MalformedSelector, subject));
            None
        }
    };

    Field {
        key: key.to_owned(),
        section: section.map(str::to_owned),
        name: text_property(raw, "name", subject, w),
        description: text_property(raw, "description", subject, w),
        required: flag_property(raw, "required", subject, w),
        advanced: flag_property(raw, "advanced", subject, w),
        default: optional_value(raw, "default"),
        example: optional_value(raw, "example"),
        selector,
        filter: optional_value(raw, "filter"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn object_keys_keep_the_order_of_the_input() {
        // Service fields rely on this: it is the `preserve_order` feature of serde_json.
        let value: Value = serde_json::from_str(r#"{"zebra": 1, "apple": 2, "mango": 3}"#).unwrap();
        let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["zebra", "apple", "mango"]);
    }

    #[test]
    fn normalise_sorts_keys_at_every_depth_and_keeps_arrays() {
        let value = json!({"b": [{"z": 1, "a": 2}, 3], "a": null});
        assert_eq!(
            serde_json::to_string(&normalise(&value)).unwrap(),
            r#"{"a":null,"b":[{"a":2,"z":1},3]}"#
        );
    }

    #[test]
    fn capabilities_are_only_stored_in_their_expected_shape() {
        use CapabilityShape::{Number, String, StringList, StringSet};
        assert_eq!(capability(Number, &json!(0.5)), Some(json!(0.5)));
        assert_eq!(capability(Number, &json!("0.5")), None);
        assert_eq!(capability(String, &json!("auto")), Some(json!("auto")));
        assert_eq!(capability(String, &json!(["auto"])), None);
        assert_eq!(
            capability(StringList, &json!(["b", "a"])),
            Some(json!(["b", "a"]))
        );
        assert_eq!(capability(StringList, &json!([])), Some(json!([])));
        assert_eq!(capability(StringList, &json!(["a", 1])), None);
        assert_eq!(capability(StringList, &json!({"a": "b"})), None);
        assert_eq!(
            capability(StringSet, &json!(["xy", "color_temp", "xy"])),
            Some(json!(["color_temp", "xy"]))
        );
    }

    #[test]
    fn state_kind_prefers_what_the_entity_declares() {
        let plain = Entity::default();
        assert_eq!(state_kind(&plain, Some("21.5")), Some(StateKind::Numeric));
        assert_eq!(state_kind(&plain, Some("-3")), Some(StateKind::Numeric));
        assert_eq!(state_kind(&plain, Some("on")), Some(StateKind::Text));
        assert_eq!(state_kind(&plain, Some("")), Some(StateKind::Text));
        assert_eq!(state_kind(&plain, Some("nan")), Some(StateKind::Text));
        assert_eq!(state_kind(&plain, Some("unavailable")), None);
        assert_eq!(state_kind(&plain, Some("unknown")), None);
        assert_eq!(state_kind(&plain, None), None);
        assert_eq!(
            state_kind(&plain, Some("2001-02-03T04:05:06+00:00")),
            Some(StateKind::Timestamp)
        );
        assert_eq!(
            state_kind(&plain, Some("2001-02-03")),
            Some(StateKind::Text)
        );

        let with_unit = Entity {
            unit_of_measurement: Some("W".to_owned()),
            ..Entity::default()
        };
        assert_eq!(
            state_kind(&with_unit, Some("unavailable")),
            Some(StateKind::Numeric)
        );
        let timestamp = Entity {
            device_class: Some("timestamp".to_owned()),
            ..Entity::default()
        };
        assert_eq!(
            state_kind(&timestamp, Some("unknown")),
            Some(StateKind::Timestamp)
        );
        assert_eq!(state_kind(&timestamp, None), Some(StateKind::Timestamp));
    }

    #[test]
    fn a_response_of_the_wrong_overall_shape_is_an_error() {
        let empty_list = || json!([]);
        let raw = RawDump {
            config: json!({"version": "2026.1.0", "unit_system": {}}),
            states: json!({"not": "a list"}),
            services: json!({}),
            entity_registry: empty_list(),
            device_registry: empty_list(),
            area_registry: empty_list(),
            floor_registry: empty_list(),
            label_registry: empty_list(),
        };
        let error = Snapshot::from_raw(&raw).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the states (get_states): expected array, found object"
        );

        let raw = RawDump {
            config: json!({"unit_system": {}}),
            states: empty_list(),
            ..raw
        };
        assert!(matches!(
            Snapshot::from_raw(&raw),
            Err(Error::UnexpectedShape {
                found: "nothing",
                ..
            })
        ));
    }
}
