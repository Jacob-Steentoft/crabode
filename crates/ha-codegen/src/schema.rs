//! The schema snapshot: everything the generator knows about one Home Assistant instance.
//!
//! A [`Snapshot`] is built from a [`RawDump`] by [`Snapshot::from_raw`] and is the only input of the
//! generation step. It is meant to be committed, so it holds **schema, never live values**:
//!
//! - no state of any entity (only a coarse [`StateKind`]),
//! - of the attributes, the values of a fixed list that describes what an entity accepts
//!   ([`CAPABILITY_ATTRIBUTES`]) and of a few descriptive ones (name, device class, unit, state class,
//!   supported features); of every other attribute only the key and its JSON type,
//! - of the configuration, only the version and the unit system,
//! - of a device, only its id, name and area.
//!
//! Everything is sorted (maps by key), so the same Home Assistant always gives the same bytes. The one list
//! whose order comes from Home Assistant is the fields of a service: they stay in declaration order.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Warning};
use crate::raw::RawDump;

mod convert;

/// The version of the snapshot format this crate reads and writes.
pub const SCHEMA_VERSION: u32 = 1;

/// The attributes whose **values** are stored, because they describe what an entity accepts rather than
/// what it currently is. Each has an expected shape; a value of another shape is not stored (see
/// [`Entity::capabilities`]).
///
/// Every attribute that is not listed here (and is not one of the descriptive ones that have their own
/// field in [`Entity`]) is recorded as a key and a [`JsonType`] only.
pub const CAPABILITY_ATTRIBUTES: &[(&str, CapabilityShape)] = &[
    ("options", CapabilityShape::StringList),
    ("min", CapabilityShape::Number),
    ("max", CapabilityShape::Number),
    ("step", CapabilityShape::Number),
    ("mode", CapabilityShape::String),
    ("supported_color_modes", CapabilityShape::StringSet),
    ("min_color_temp_kelvin", CapabilityShape::Number),
    ("max_color_temp_kelvin", CapabilityShape::Number),
    ("effect_list", CapabilityShape::StringList),
    ("hvac_modes", CapabilityShape::StringList),
    ("preset_modes", CapabilityShape::StringList),
    ("fan_modes", CapabilityShape::StringList),
    ("swing_modes", CapabilityShape::StringList),
    ("min_temp", CapabilityShape::Number),
    ("max_temp", CapabilityShape::Number),
    ("target_temp_step", CapabilityShape::Number),
    ("fan_speed_list", CapabilityShape::StringList),
    ("event_types", CapabilityShape::StringList),
    ("source_list", CapabilityShape::StringList),
    ("sound_mode_list", CapabilityShape::StringList),
    ("operation_list", CapabilityShape::StringList),
];

/// The shape a capability attribute must have for its value to be stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityShape {
    /// A JSON number.
    Number,
    /// A JSON string.
    String,
    /// An array of strings, kept in Home Assistant's order.
    StringList,
    /// An array of strings that Home Assistant builds from an unordered set; stored sorted.
    StringSet,
}

/// The schema of one Home Assistant instance. See the [module documentation](self).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The format version, always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The Home Assistant version the snapshot was taken from, such as `2026.12.2`.
    pub ha_version: String,
    /// The configured units by quantity (`temperature` → `°C`, `length` → `km`, …).
    pub unit_system: BTreeMap<String, String>,
    /// Floors by floor id.
    pub floors: BTreeMap<String, Floor>,
    /// Areas by area id.
    pub areas: BTreeMap<String, Area>,
    /// Labels by label id.
    pub labels: BTreeMap<String, Label>,
    /// Devices by device id.
    pub devices: BTreeMap<String, Device>,
    /// Entities by entity id (`light.porch`). Disabled entities are not included.
    pub entities: BTreeMap<String, Entity>,
    /// Services by domain, then by service name (`light` → `turn_on`).
    pub services: BTreeMap<String, BTreeMap<String, Service>>,
}

/// A floor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Floor {
    /// The name shown in Home Assistant.
    pub name: String,
    /// The level number (0 is usually the floor at street level), when one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<i64>,
}

/// An area (a room).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    /// The name shown in Home Assistant.
    pub name: String,
    /// The floor the area is on. Always a key of [`Snapshot::floors`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_id: Option<String>,
}

/// A label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    /// The name shown in Home Assistant.
    pub name: String,
}

/// A device: only what is needed to group entities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    /// The name the user gave the device, else the name from its integration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The area the device is in. Always a key of [`Snapshot::areas`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_id: Option<String>,
}

/// An entity.
///
/// Everything below `hidden` comes from the entity's state object. An entity that had no state when the
/// snapshot was taken has none of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Entity {
    /// The part of the entity id before the dot: `light`.
    pub domain: String,
    /// The part of the entity id after the dot: `porch`.
    pub object_id: String,
    /// The friendly name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The entity's own area, else the area of its device. Always a key of [`Snapshot::areas`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_id: Option<String>,
    /// The device the entity belongs to. Always a key of [`Snapshot::devices`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    /// The integration that provides the entity. `None` for entities that are not in the registry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// The device class: `motion`, `temperature`, `timestamp`, …
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_class: Option<String>,
    /// The unit of measurement: `°C`, `W`, …
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_of_measurement: Option<String>,
    /// The state class of a sensor: `measurement`, `total_increasing`, …
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_class: Option<String>,
    /// `config` or `diagnostic` for entities that are not the main feature of their device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_category: Option<String>,
    /// Whether the entity is hidden in the registry. Hidden entities are kept, unlike disabled ones.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// The entity's labels, sorted. Each is a key of [`Snapshot::labels`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// The `supported_features` bit set; 0 when the entity has none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub supported_features: u64,
    /// What the state looks like, when that could be told. A hint, not a promise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_kind: Option<StateKind>,
    /// The values of the attributes in [`CAPABILITY_ATTRIBUTES`] that the entity has and that have the
    /// expected shape.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub capabilities: BTreeMap<String, Value>,
    /// Every other attribute: its key and the JSON type its value had, never the value.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, JsonType>,
}

/// A coarse description of an entity's state, derived without storing the state.
///
/// The device class, unit and state class decide first. Only without those is the state at the time of
/// the snapshot looked at, so the hint can differ between two snapshots of the same entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateKind {
    /// A number.
    Numeric,
    /// A date and time.
    Timestamp,
    /// Anything else: `on`, `home`, `heat`, free text.
    Text,
}

/// The JSON type of a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JsonType {
    /// A string.
    String,
    /// A number.
    Number,
    /// `true` or `false`.
    Boolean,
    /// An array.
    Array,
    /// An object.
    Object,
    /// `null`.
    Null,
}

impl JsonType {
    /// The type of a JSON value.
    pub fn of(value: &Value) -> Self {
        match value {
            Value::String(_) => Self::String,
            Value::Number(_) => Self::Number,
            Value::Bool(_) => Self::Boolean,
            Value::Array(_) => Self::Array,
            Value::Object(_) => Self::Object,
            Value::Null => Self::Null,
        }
    }

    /// The name used in the snapshot: `string`, `number`, `boolean`, `array`, `object` or `null`.
    pub fn name(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Array => "array",
            Self::Object => "object",
            Self::Null => "null",
        }
    }
}

/// A service (an action), as Home Assistant describes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Service {
    /// The display name. Home Assistant sends none for its own services (they are translated in the
    /// frontend), so this is mostly set for custom integrations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The description, with the same caveat as the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// What the service can be aimed at, as Home Assistant describes it (`{"entity": [{"domain":
    /// ["light"]}]}`), with sorted keys. `None` for a service that takes no target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Value>,
    /// Whether the service returns data.
    #[serde(default, skip_serializing_if = "ResponseKind::is_none")]
    pub response: ResponseKind,
    /// The fields in the order Home Assistant declares them. Fields inside a section appear where the
    /// section does, with [`Field::section`] set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Field>,
}

/// Whether a service returns response data.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseKind {
    /// The service never returns data.
    #[default]
    None,
    /// The service returns data when asked to.
    Optional,
    /// The service only works when asked for its data.
    Required,
}

impl ResponseKind {
    fn is_none(&self) -> bool {
        *self == Self::None
    }
}

/// One field of a service.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// The key used in the service data: `brightness_pct`.
    pub key: String,
    /// The key of the section the field was declared in (`advanced_fields`), if any. Sections only group
    /// fields in the user interface: the service data is flat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// The display name, when Home Assistant sends one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The description, when Home Assistant sends one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Whether the service refuses a call without this field.
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
    /// Whether Home Assistant marks the field as advanced.
    #[serde(default, skip_serializing_if = "is_false")]
    pub advanced: bool,
    /// The default value, when one is declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// The example value, when one is declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<Value>,
    /// What kind of value the field takes. `None` when Home Assistant declares no selector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<Selector>,
    /// When the field applies: `{"supported_features": [..]}` and/or `{"attribute": {..}}`, as Home
    /// Assistant describes it, with sorted keys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Value>,
}

/// A selector: the kind of value a field takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Selector {
    /// The selector's name: `number`, `select`, `entity`, … Unknown kinds are kept as they are.
    pub kind: String,
    /// The selector's settings, with sorted keys. An empty object when there are none.
    pub config: Value,
}

impl Snapshot {
    /// Builds a snapshot from raw responses.
    ///
    /// Returns an error only when a whole response is not shaped like Home Assistant sends it. Single
    /// entries that are skipped or not understood become [`Warning`]s (sorted), which name where the
    /// problem is and never contain a state or attribute value.
    pub fn from_raw(raw: &RawDump) -> Result<(Self, Vec<Warning>), Error> {
        convert::snapshot_from_raw(raw)
    }

    /// Writes the snapshot as pretty-printed JSON with a trailing newline. The same snapshot always gives
    /// the same text.
    pub fn to_json_string(&self) -> String {
        let mut text = serde_json::to_string_pretty(self)
            .expect("a snapshot has only string keys and finite numbers, so it always serialises");
        text.push('\n');
        text
    }

    /// Reads a snapshot written by [`Snapshot::to_json_string`].
    pub fn from_json_str(text: &str) -> Result<Self, Error> {
        #[derive(Deserialize)]
        struct Probe {
            schema_version: u64,
        }
        // Check the version on its own first: another version may not even have the same fields.
        let probe: Probe = serde_json::from_str(text).map_err(Error::Snapshot)?;
        if probe.schema_version != u64::from(SCHEMA_VERSION) {
            return Err(Error::UnsupportedSchemaVersion {
                found: probe.schema_version,
                expected: SCHEMA_VERSION,
            });
        }
        serde_json::from_str(text).map_err(Error::Snapshot)
    }
}

// Serde passes the field by reference.
fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}
