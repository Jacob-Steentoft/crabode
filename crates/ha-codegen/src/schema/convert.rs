//! Raw responses → [`Snapshot`].
//!
//! The rule for everything in here: copy what is listed, ignore the rest. Nothing is passed through
//! wholesale except the parts of service descriptions that are schema by nature (targets, selectors,
//! filters, defaults).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::{
    Area, Capability, CapabilityShape, Entity, EntityId, Field, Floor, JsonType, Label,
    ResponseKind, SCHEMA_VERSION, Selector, Service, Snapshot, StateKind,
};
use crate::error::{Error, Warning, WarningKind};
use crate::raw::RawDump;

type Object = Map<String, Value>;

pub(super) fn snapshot_from_raw(raw: &RawDump) -> Result<(Snapshot, Vec<Warning>), Error> {
    let mut warnings = Vec::new();
    let w = &mut warnings;

    let config = object(&raw.config, "the configuration (get_config)")?;
    // `state` is RUNNING once every integration has had its chance to load. Before that, entities
    // have no states yet and the snapshot would quietly describe a much poorer home.
    if config
        .get("state")
        .is_some_and(|state| !state.is_null() && *state != "RUNNING")
    {
        return Err(Error::NotRunning);
    }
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
    let device_areas = device_areas(
        array(&raw.device_registry, "the device registry")?,
        &areas,
        w,
    );
    let entities = entities(
        array(&raw.entity_registry, "the entity registry")?,
        array(&raw.states, "the states (get_states)")?,
        &Lookups {
            areas: &areas,
            device_areas: &device_areas,
            labels: &labels,
        },
        w,
    );
    let translations = translations(raw.service_translations.as_ref(), w);
    let services = services(
        object(&raw.services, "the services (get_services)")?,
        translations,
        w,
    );

    warnings.sort();
    let snapshot = Snapshot {
        schema_version: SCHEMA_VERSION,
        ha_version,
        unit_system,
        floors,
        areas,
        labels,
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
    object.get(key).and_then(non_empty)
}

fn non_empty(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

fn owned_string(object: &Object, key: &str) -> Option<String> {
    string(object, key).map(str::to_owned)
}

/// Whether a key can be nothing but a name: `[a-z][a-z0-9_]*`. Attribute keys that are not are left out,
/// because some integrations use values (dates, people, addresses) as keys.
fn is_plain_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// A key of a service or of a field, for use in a warning: quoted when it is a plain word, since those
/// are stored in the snapshot anyway, and replaced by a placeholder when it could be anything.
fn shown(key: &str) -> &str {
    let plain = !key.is_empty()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    if plain { key } else { "(unusual key)" }
}

/// `3 entities`, `1 attribute`.
fn count(number: usize, singular: &str, plural: &str) -> String {
    let noun = if number == 1 { singular } else { plural };
    format!("{number} {noun}")
}

/// The same value with the keys of every object sorted, so the output does not depend on the order
/// Home Assistant happened to send them in (which `serde_json` keeps when its `preserve_order` feature
/// is switched on by another crate in the build). Arrays keep their order.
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
                        WarningKind::UnexpectedValue,
                        "a unit in the configuration",
                    )),
                }
            }
        }
        _ => w.push(Warning::new(
            WarningKind::UnexpectedValue,
            "the unit system in the configuration",
        )),
    }
    units
}

/// One usable entry of a list: its position, its id and the entry itself.
struct Item<'a> {
    /// `area registry entry 3`: how warnings refer to it.
    place: String,
    id: &'a str,
    entry: &'a Object,
}

/// The entries of a list that are objects with an id. The others are reported by their position: an id
/// that is not one could be anything. A second entry with the same id is reported and left out too
/// (Home Assistant does not send such lists; if it did, which entry wins would depend on their order).
fn items<'a>(list: &'a [Value], id_key: &str, what: &str, w: &mut Vec<Warning>) -> Vec<Item<'a>> {
    let mut seen = BTreeSet::new();
    let mut found = Vec::with_capacity(list.len());
    for (index, entry) in list.iter().enumerate() {
        let place = format!("{what} entry {index}");
        let Some((id, entry)) = entry
            .as_object()
            .and_then(|entry| Some((string(entry, id_key)?, entry)))
        else {
            w.push(Warning::new(WarningKind::MalformedEntry, place));
            continue;
        };
        if seen.insert(id) {
            found.push(Item { place, id, entry });
        } else {
            w.push(Warning::new(WarningKind::DuplicateId, place));
        }
    }
    found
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

fn floors(list: &[Value], w: &mut Vec<Warning>) -> BTreeMap<String, Floor> {
    let mut floors = BTreeMap::new();
    for Item { place, id, entry } in items(list, "floor_id", "floor registry", w) {
        let level = match entry.get("level") {
            None | Some(Value::Null) => None,
            Some(level) => {
                let level = level.as_i64();
                if level.is_none() {
                    w.push(Warning::new(
                        WarningKind::UnexpectedValue,
                        format!("the level of {place}"),
                    ));
                }
                level
            }
        };
        let name = owned_string(entry, "name").unwrap_or_else(|| id.to_owned());
        floors.insert(id.to_owned(), Floor { name, level });
    }
    floors
}

fn areas(
    list: &[Value],
    floors: &BTreeMap<String, Floor>,
    w: &mut Vec<Warning>,
) -> BTreeMap<String, Area> {
    let mut areas = BTreeMap::new();
    for Item { place, id, entry } in items(list, "area_id", "area registry", w) {
        let area = Area {
            name: owned_string(entry, "name").unwrap_or_else(|| id.to_owned()),
            floor_id: resolve(
                string(entry, "floor_id"),
                floors,
                || format!("the floor of {place}"),
                w,
            ),
        };
        areas.insert(id.to_owned(), area);
    }
    areas
}

fn labels(list: &[Value], w: &mut Vec<Warning>) -> BTreeMap<String, Label> {
    let mut labels = BTreeMap::new();
    for Item { id, entry, .. } in items(list, "label_id", "label registry", w) {
        let name = owned_string(entry, "name").unwrap_or_else(|| id.to_owned());
        labels.insert(id.to_owned(), Label { name });
    }
    labels
}

/// Device id → the area the device is in. This is all that is read from a device: its name,
/// identifiers, connections, serial number, URLs and the manufacturer's data stay behind.
fn device_areas(
    list: &[Value],
    areas: &BTreeMap<String, Area>,
    w: &mut Vec<Warning>,
) -> BTreeMap<String, Option<String>> {
    let mut devices = BTreeMap::new();
    for Item { place, id, entry } in items(list, "id", "device registry", w) {
        let area_id = resolve(
            string(entry, "area_id"),
            areas,
            || format!("the area of {place}"),
            w,
        );
        devices.insert(id.to_owned(), area_id);
    }
    devices
}

// ---------------------------------------------------------------------------------------------------
// Entities

struct Lookups<'a> {
    areas: &'a BTreeMap<String, Area>,
    device_areas: &'a BTreeMap<String, Option<String>>,
    labels: &'a BTreeMap<String, Label>,
}

/// The entries of a list that are objects with a well-formed `entity_id`, by entity id. The others are
/// reported by position, and so is a second entry for the same entity.
fn by_entity_id<'a>(
    list: &'a [Value],
    what: &str,
    w: &mut Vec<Warning>,
) -> BTreeMap<EntityId, &'a Object> {
    let mut found = BTreeMap::new();
    for (index, entry) in list.iter().enumerate() {
        let usable = entry.as_object().and_then(|entry| {
            let entity_id = EntityId::new(entry.get("entity_id")?.as_str()?)?;
            Some((entity_id, entry))
        });
        let Some((entity_id, entry)) = usable else {
            w.push(Warning::new(
                WarningKind::MalformedEntry,
                format!("{what} entry {index}"),
            ));
            continue;
        };
        match found.entry(entity_id) {
            Entry::Vacant(slot) => {
                slot.insert(entry);
            }
            Entry::Occupied(slot) => w.push(Warning::new(
                WarningKind::DuplicateId,
                format!("{} in the {what}", slot.key()),
            )),
        }
    }
    found
}

fn entities(
    registry_list: &[Value],
    state_list: &[Value],
    lookups: &Lookups<'_>,
    w: &mut Vec<Warning>,
) -> BTreeMap<EntityId, Entity> {
    let mut registry = by_entity_id(registry_list, "entity registry", w);
    let mut states = by_entity_id(state_list, "states", w);

    // Disabled entities are left out, with their state if something still reports one.
    let before = registry.len();
    registry.retain(|entity_id, entry| {
        let disabled = entry.get("disabled_by").is_some_and(|by| !by.is_null());
        if disabled {
            states.remove(entity_id);
        }
        !disabled
    });
    let disabled = before - registry.len();
    if disabled > 0 {
        w.push(Warning::new(
            WarningKind::DisabledEntities,
            count(disabled, "entity", "entities"),
        ));
    }

    let ids: BTreeSet<&EntityId> = registry.keys().chain(states.keys()).collect();
    ids.into_iter()
        .map(|entity_id| {
            let entity = entity(
                entity_id,
                registry.get(entity_id).copied(),
                states.get(entity_id).copied(),
                lookups,
                w,
            );
            (entity_id.clone(), entity)
        })
        .collect()
}

fn entity(
    entity_id: &EntityId,
    registry: Option<&Object>,
    state: Option<&Object>,
    lookups: &Lookups<'_>,
    w: &mut Vec<Warning>,
) -> Entity {
    let mut entity = Entity::default();

    if let Some(registry) = registry {
        entity.platform = owned_string(registry, "platform");
        entity.entity_category = owned_string(registry, "entity_category");
        entity.hidden = registry.get("hidden_by").is_some_and(|by| !by.is_null());

        let device_area = match string(registry, "device_id") {
            None => None,
            Some(device_id) => match lookups.device_areas.get(device_id) {
                Some(area_id) => {
                    entity.device_id = Some(device_id.to_owned());
                    area_id.clone()
                }
                None => {
                    w.push(Warning::new(
                        WarningKind::DanglingReference,
                        format!("the device of {entity_id}"),
                    ));
                    None
                }
            },
        };
        let own_area = resolve(
            string(registry, "area_id"),
            lookups.areas,
            || format!("the area of {entity_id}"),
            w,
        );
        entity.area_id = own_area.or(device_area);

        let labels = registry.get("labels").and_then(Value::as_array);
        let labels: BTreeSet<&str> = labels
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for label in labels {
            if lookups.labels.contains_key(label) {
                entity.labels.push(label.to_owned());
            } else {
                w.push(Warning::new(
                    WarningKind::DanglingReference,
                    format!("a label of {entity_id}"),
                ));
            }
        }
    }

    if let Some(state) = state {
        // The `state` value itself is not read, here or anywhere else.
        if let Some(attributes) = state.get("attributes").and_then(Value::as_object) {
            read_attributes(&mut entity, entity_id, attributes, w);
        }
        entity.state_kind = Some(state_kind(entity_id.domain(), &entity));
    }

    // The name in the registry is only a fallback: the state's friendly name already includes it, and
    // the device name where Home Assistant adds that.
    if entity.name.is_none() {
        entity.name = registry.and_then(|registry| {
            owned_string(registry, "name").or_else(|| owned_string(registry, "original_name"))
        });
    }
    entity
}

/// Sorts the attributes of a state object into the few whose value is kept, those of which the key and
/// type are recorded, and those that are left out.
fn read_attributes(
    entity: &mut Entity,
    entity_id: &EntityId,
    attributes: &Object,
    w: &mut Vec<Warning>,
) {
    let mut unusual_keys = 0;
    for (key, value) in attributes {
        if !is_plain_key(key) {
            unusual_keys += 1;
            continue;
        }
        // Whether the value was one of those that are stored and had the shape for it; `None` for an
        // ordinary attribute.
        let stored = match key.as_str() {
            "friendly_name" => Some(store_text(&mut entity.name, value)),
            "device_class" => Some(store_text(&mut entity.device_class, value)),
            "unit_of_measurement" => Some(store_text(&mut entity.unit_of_measurement, value)),
            "state_class" => Some(store_text(&mut entity.state_class, value)),
            "supported_features" => Some(match value.as_u64() {
                Some(features) => {
                    entity.supported_features = features;
                    true
                }
                None => false,
            }),
            _ => CapabilityShape::of(entity_id.domain(), key).map(|shape| {
                match capability(shape, value) {
                    Some(capability) => {
                        entity.capabilities.insert(key.clone(), capability);
                        true
                    }
                    None => false,
                }
            }),
        };
        match stored {
            None => {
                entity.attributes.insert(key.clone(), JsonType::of(value));
            }
            Some(true) => {}
            // `null` and an empty string are ordinary ways of saying "nothing right now".
            Some(false) if value.is_null() || *value == "" => {}
            // The key is one of the known names matched above, so it is safe to quote.
            Some(false) => w.push(Warning::new(
                WarningKind::UnexpectedAttributeShape,
                format!("attribute `{key}` of {entity_id}"),
            )),
        }
    }
    if unusual_keys > 0 {
        w.push(Warning::new(
            WarningKind::AttributeKeysSkipped,
            format!(
                "{} of {entity_id}",
                count(unusual_keys, "attribute", "attributes")
            ),
        ));
    }
}

/// Stores a non-empty string. Returns whether the value was one.
fn store_text(slot: &mut Option<String>, value: &Value) -> bool {
    match non_empty(value) {
        Some(text) => {
            *slot = Some(text.to_owned());
            true
        }
        None => false,
    }
}

/// The value to store for a capability attribute, if it has the expected shape.
fn capability(shape: CapabilityShape, value: &Value) -> Option<Capability> {
    let strings = || -> Option<Vec<String>> {
        let items = value.as_array()?.iter();
        items.map(|item| item.as_str().map(str::to_owned)).collect()
    };
    match shape {
        CapabilityShape::Number => match value {
            Value::Number(number) => Some(Capability::Number(number.clone())),
            _ => None,
        },
        CapabilityShape::Text => value.as_str().map(|text| Capability::Text(text.to_owned())),
        CapabilityShape::TextList => strings().map(Capability::List),
        CapabilityShape::TextSet => {
            let sorted: BTreeSet<String> = strings()?.into_iter().collect();
            Some(Capability::List(sorted.into_iter().collect()))
        }
    }
}

/// See [`StateKind`]. Only facts that do not change from one moment to the next are used.
fn state_kind(domain: &str, entity: &Entity) -> StateKind {
    let device_class = entity.device_class.as_deref();
    if entity.unit_of_measurement.is_some()
        || entity.state_class.is_some()
        || matches!(domain, "number" | "input_number" | "counter")
    {
        StateKind::Numeric
    } else if matches!(device_class, Some("timestamp" | "date"))
        || matches!(domain, "input_datetime" | "date" | "datetime" | "time")
    {
        StateKind::Timestamp
    } else {
        StateKind::Text
    }
}

// ---------------------------------------------------------------------------------------------------
// Services

/// The texts of `frontend/get_translations`, by key.
fn translations<'a>(raw: Option<&'a Value>, w: &mut Vec<Warning>) -> Option<&'a Object> {
    let Some(raw) = raw else {
        w.push(Warning::new(
            WarningKind::NoTranslations,
            "service translations",
        ));
        return None;
    };
    let resources = raw.get("resources").and_then(Value::as_object);
    if resources.is_none() {
        w.push(Warning::new(
            WarningKind::MalformedEntry,
            "service translations",
        ));
    }
    resources
}

/// Looks up `component.<domain>.services.<service>.<rest>`.
struct Texts<'a> {
    resources: Option<&'a Object>,
    prefix: String,
}

impl Texts<'_> {
    fn get(&self, rest: &str) -> Option<String> {
        let key = format!("{}.{rest}", self.prefix);
        self.resources?
            .get(&key)
            .and_then(non_empty)
            .map(str::to_owned)
    }
}

fn services(
    raw: &Object,
    translations: Option<&Object>,
    w: &mut Vec<Warning>,
) -> BTreeMap<String, BTreeMap<String, Service>> {
    let mut domains = BTreeMap::new();
    for (domain, raw_services) in raw {
        let Some(raw_services) = raw_services.as_object() else {
            w.push(Warning::new(
                WarningKind::MalformedEntry,
                format!("the services of {}", shown(domain)),
            ));
            continue;
        };
        let mut services = BTreeMap::new();
        for (name, raw_service) in raw_services {
            let id = format!("{}.{}", shown(domain), shown(name));
            let Some(raw_service) = raw_service.as_object() else {
                w.push(Warning::new(WarningKind::MalformedEntry, id));
                continue;
            };
            let texts = Texts {
                resources: translations,
                prefix: format!("component.{domain}.services.{name}"),
            };
            services.insert(name.clone(), service(&id, raw_service, &texts, w));
        }
        domains.insert(domain.clone(), services);
    }
    domains
}

/// Reports, as one count, the keys of a description that are not in the list of known ones. They are
/// not quoted: an unknown key can hold anything.
fn report_unknown_keys(raw: &Object, known: &[&str], subject: &str, w: &mut Vec<Warning>) {
    let unknown = raw
        .keys()
        .filter(|key| !known.contains(&key.as_str()))
        .count();
    if unknown > 0 {
        w.push(Warning::new(
            WarningKind::UnexpectedProperty,
            format!(
                "{} in {subject}",
                count(unknown, "unknown key", "unknown keys")
            ),
        ));
    }
}

/// A string property; anything else that is not `null` is reported.
fn text_property(
    raw: &Object,
    key: &'static str,
    subject: &str,
    w: &mut Vec<Warning>,
) -> Option<String> {
    match raw.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()).filter(|text| !text.is_empty()),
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
fn flag_property(raw: &Object, key: &'static str, subject: &str, w: &mut Vec<Warning>) -> bool {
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

fn service(id: &str, raw: &Object, texts: &Texts<'_>, w: &mut Vec<Warning>) -> Service {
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

    let fields = match raw.get("fields") {
        None | Some(Value::Null) => BTreeMap::new(),
        Some(Value::Object(raw_fields)) => fields(id, raw_fields, texts, w),
        Some(_) => {
            w.push(Warning::new(
                WarningKind::UnexpectedProperty,
                format!("`fields` in {id}"),
            ));
            BTreeMap::new()
        }
    };

    Service {
        name: text_property(raw, "name", id, w).or_else(|| texts.get("name")),
        description: text_property(raw, "description", id, w).or_else(|| texts.get("description")),
        target: optional_value(raw, "target"),
        response,
        fields,
    }
}

/// The fields of a service, with those inside sections brought up to the same level.
fn fields(
    id: &str,
    raw_fields: &Object,
    texts: &Texts<'_>,
    w: &mut Vec<Warning>,
) -> BTreeMap<String, Field> {
    let mut fields = BTreeMap::new();
    let mut sections: Vec<(&String, &Object, &Object)> = Vec::new();
    for (key, raw_field) in raw_fields {
        let subject = format!("{id}.{}", shown(key));
        let Some(raw_field) = raw_field.as_object() else {
            w.push(Warning::new(WarningKind::MalformedEntry, subject));
            continue;
        };
        match section_fields(raw_field) {
            Some(inner) => sections.push((key, raw_field, inner)),
            None => {
                fields.insert(key.clone(), field(key, None, raw_field, &subject, texts, w));
            }
        }
    }

    // A section only groups fields in the user interface: they are part of the same flat service data.
    // Sections go second and in the order of their keys, so that which of two fields with the same key
    // is kept does not depend on the order of the input.
    sections.sort_by_key(|(key, _, _)| *key);
    for (section, raw_section, inner_fields) in sections {
        let subject = format!("{id}.{}", shown(section));
        report_unknown_keys(
            raw_section,
            &["fields", "collapsed", "name", "description"],
            &subject,
            w,
        );
        for (key, raw_field) in inner_fields {
            let subject = format!("{subject}.{}", shown(key));
            match raw_field.as_object() {
                None => w.push(Warning::new(WarningKind::MalformedEntry, subject)),
                Some(raw_field) if section_fields(raw_field).is_some() => {
                    w.push(Warning::new(WarningKind::NestedSection, subject));
                }
                Some(_) if fields.contains_key(key) => {
                    w.push(Warning::new(WarningKind::DuplicateField, subject));
                }
                Some(raw_field) => {
                    let field = field(key, Some(section), raw_field, &subject, texts, w);
                    fields.insert(key.clone(), field);
                }
            }
        }
    }
    fields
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
    section: Option<&String>,
    raw: &Object,
    subject: &str,
    texts: &Texts<'_>,
    w: &mut Vec<Warning>,
) -> Field {
    // `example` is known and deliberately not kept: an example is a value, not schema.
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
        section: section.cloned(),
        name: text_property(raw, "name", subject, w)
            .or_else(|| texts.get(&format!("fields.{key}.name"))),
        description: text_property(raw, "description", subject, w)
            .or_else(|| texts.get(&format!("fields.{key}.description"))),
        required: flag_property(raw, "required", subject, w),
        advanced: flag_property(raw, "advanced", subject, w),
        default: optional_value(raw, "default"),
        selector,
        filter: optional_value(raw, "filter"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn normalise_sorts_keys_at_every_depth_and_keeps_arrays() {
        let value = json!({"b": [{"z": 1, "a": 2}, 3], "a": null});
        assert_eq!(
            serde_json::to_string(&normalise(&value)).unwrap(),
            r#"{"a":null,"b":[{"a":2,"z":1},3]}"#
        );
    }

    #[test]
    fn only_plain_identifiers_pass_as_attribute_keys() {
        for key in ["brightness", "next_dawn", "a", "pm2_5", "x1"] {
            assert!(is_plain_key(key), "{key}");
        }
        for key in [
            "",
            "2031-04-01",
            "2031",
            "_private",
            "Alex",
            "alex example",
            "12 example road",
            "aa:bb:cc",
            "next-dawn",
            "größe",
            "a.b",
        ] {
            assert!(!is_plain_key(key), "{key}");
        }
    }

    #[test]
    fn capabilities_are_only_stored_in_their_expected_shape() {
        use CapabilityShape::{Number, Text, TextList, TextSet};
        let list =
            |items: &[&str]| Capability::List(items.iter().map(|&item| item.to_owned()).collect());

        assert_eq!(capability(Number, &json!(0.5)).unwrap().as_f64(), Some(0.5));
        assert_eq!(capability(Number, &json!("0.5")), None);
        assert_eq!(capability(Number, &json!(null)), None);
        assert_eq!(
            capability(Text, &json!("auto")),
            Some(Capability::Text("auto".to_owned()))
        );
        assert_eq!(capability(Text, &json!(["auto"])), None);
        assert_eq!(
            capability(TextList, &json!(["b", "a"])),
            Some(list(&["b", "a"]))
        );
        assert_eq!(capability(TextList, &json!([])), Some(list(&[])));
        assert_eq!(capability(TextList, &json!(["a", 1])), None);
        assert_eq!(capability(TextList, &json!({"a": "b"})), None);
        assert_eq!(
            capability(TextSet, &json!(["xy", "color_temp", "xy"])),
            Some(list(&["color_temp", "xy"]))
        );
    }

    #[test]
    fn the_capability_table_is_by_domain() {
        assert_eq!(
            CapabilityShape::of("number", "mode"),
            Some(CapabilityShape::Text)
        );
        assert_eq!(CapabilityShape::of("light", "mode"), None);
        assert_eq!(CapabilityShape::of("humidifier", "mode"), None);
        assert_eq!(CapabilityShape::of("sensor", "min"), None);
        assert_eq!(
            CapabilityShape::of("sensor", "options"),
            Some(CapabilityShape::TextList)
        );
        assert_eq!(CapabilityShape::of("zone", "options"), None);
    }

    #[test]
    fn state_kind_comes_from_the_domain_and_what_the_entity_declares() {
        let plain = Entity::default();
        assert_eq!(state_kind("light", &plain), StateKind::Text);
        assert_eq!(state_kind("sensor", &plain), StateKind::Text);
        for domain in ["number", "input_number", "counter"] {
            assert_eq!(state_kind(domain, &plain), StateKind::Numeric);
        }
        for domain in ["input_datetime", "date", "datetime", "time"] {
            assert_eq!(state_kind(domain, &plain), StateKind::Timestamp);
        }

        let with = |change: fn(&mut Entity)| {
            let mut entity = Entity::default();
            change(&mut entity);
            entity
        };
        let unit = with(|entity| entity.unit_of_measurement = Some("W".to_owned()));
        assert_eq!(state_kind("sensor", &unit), StateKind::Numeric);
        let class = with(|entity| entity.state_class = Some("measurement".to_owned()));
        assert_eq!(state_kind("sensor", &class), StateKind::Numeric);
        let timestamp = with(|entity| entity.device_class = Some("timestamp".to_owned()));
        assert_eq!(state_kind("sensor", &timestamp), StateKind::Timestamp);
        let date = with(|entity| entity.device_class = Some("date".to_owned()));
        assert_eq!(state_kind("sensor", &date), StateKind::Timestamp);
        let other = with(|entity| entity.device_class = Some("motion".to_owned()));
        assert_eq!(state_kind("binary_sensor", &other), StateKind::Text);
    }
}
