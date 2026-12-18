//! The schema snapshot: everything the generator knows about one Home Assistant instance.
//!
//! A [`Snapshot`] is built from a [`RawDump`] by [`Snapshot::from_raw`] and is the only input of the
//! generation step. It is meant to be committed, so it holds **schema, never live values**:
//!
//! - No state of any entity. The state is not even looked at: [`StateKind`] comes from the entity's
//!   domain, device class, unit and state class.
//! - Of the attributes, only the values that say what an entity accepts, and only on the domains where
//!   they mean that ([`CAPABILITY_ATTRIBUTES`]), plus the name, device class, unit, state class and
//!   supported features. Of every other attribute only the key and the JSON type of its value, and only
//!   when the key is a plain identifier: some integrations use dates, names or addresses as keys.
//! - Of the configuration, only the version and the unit system.
//! - Of the devices, nothing but the id an entity refers to. The device's area is resolved onto its
//!   entities.
//!
//! What is kept on purpose: the ids and names of entities, areas, floors and labels, and the
//! descriptions of services: names, descriptions, defaults, selectors, targets and filters. That includes
//! the texts a user wrote for their own scripts, which Home Assistant lists as services. Examples of
//! service fields are not kept.
//!
//! Everything is sorted by key, so the same Home Assistant always gives the same bytes, whatever order
//! it answers in. And because what an entity reports depends on the moment (a light that is off has no
//! brightness, an unavailable device has almost nothing), a new snapshot is merged with the previous
//! one: see [`Snapshot::merge_previous`].

use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use crate::error::{Error, Warning, noun};
use crate::raw::RawDump;

mod convert;
mod merge;

/// The version of the snapshot format this crate reads and writes.
pub const SCHEMA_VERSION: u32 = 1;

/// The attributes whose **values** are stored, by domain.
///
/// There they describe what the entity accepts and not what it currently is. Each has an expected
/// shape; a value of another shape, or `null`, is left out.
///
/// The same attribute name on another domain is an ordinary attribute: `mode` on a `number` is how it is
/// entered, `mode` on a `humidifier` is what it is doing right now.
pub const CAPABILITY_ATTRIBUTES: &[(&str, &[(&str, CapabilityShape)])] = {
    use CapabilityShape::{Number, Text, TextList, TextSet};
    &[
        (
            "light",
            &[
                ("supported_color_modes", TextSet),
                ("min_color_temp_kelvin", Number),
                ("max_color_temp_kelvin", Number),
                ("effect_list", TextList),
            ],
        ),
        ("select", &[("options", TextList)]),
        ("input_select", &[("options", TextList)]),
        ("sensor", &[("options", TextList)]),
        (
            "number",
            &[
                ("min", Number),
                ("max", Number),
                ("step", Number),
                ("mode", Text),
            ],
        ),
        (
            "input_number",
            &[
                ("min", Number),
                ("max", Number),
                ("step", Number),
                ("mode", Text),
            ],
        ),
        (
            "text",
            &[
                ("min", Number),
                ("max", Number),
                ("mode", Text),
                ("pattern", Text),
            ],
        ),
        (
            "input_text",
            &[
                ("min", Number),
                ("max", Number),
                ("mode", Text),
                ("pattern", Text),
            ],
        ),
        (
            "climate",
            &[
                ("hvac_modes", TextList),
                ("preset_modes", TextList),
                ("fan_modes", TextList),
                ("swing_modes", TextList),
                ("swing_horizontal_modes", TextList),
                ("min_temp", Number),
                ("max_temp", Number),
                ("target_temp_step", Number),
                ("min_humidity", Number),
                ("max_humidity", Number),
            ],
        ),
        (
            "fan",
            &[("preset_modes", TextList), ("percentage_step", Number)],
        ),
        (
            "humidifier",
            &[
                ("available_modes", TextList),
                ("min_humidity", Number),
                ("max_humidity", Number),
            ],
        ),
        (
            "media_player",
            &[("source_list", TextList), ("sound_mode_list", TextList)],
        ),
        ("vacuum", &[("fan_speed_list", TextList)]),
        (
            "water_heater",
            &[
                ("operation_list", TextList),
                ("min_temp", Number),
                ("max_temp", Number),
            ],
        ),
        ("event", &[("event_types", TextList)]),
        ("siren", &[("available_tones", TextList)]),
        ("remote", &[("activity_list", TextList)]),
    ]
};

/// The shape a capability attribute must have for its value to be stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityShape {
    /// A JSON number.
    Number,
    /// A JSON string.
    Text,
    /// An array of strings, kept in Home Assistant's order.
    TextList,
    /// An array of strings that Home Assistant builds from an unordered set; stored sorted.
    TextSet,
}

impl CapabilityShape {
    /// The shape of `attribute` on entities of `domain`, if its value is stored there.
    pub fn of(domain: &str, attribute: &str) -> Option<Self> {
        let (_, attributes) = CAPABILITY_ATTRIBUTES
            .iter()
            .find(|(name, _)| *name == domain)?;
        let (_, shape) = attributes.iter().find(|(name, _)| *name == attribute)?;
        Some(*shape)
    }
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
    /// Entities by entity id (`light.porch`). Disabled entities are not included.
    pub entities: BTreeMap<EntityId, Entity>,
    /// Services by domain, then by service name (`light` → `turn_on`).
    pub services: BTreeMap<String, BTreeMap<String, Service>>,
}

/// An entity id: a domain and an object id, both made of `a`–`z`, `0`–`9` and `_`, with a dot between.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EntityId(String);

impl EntityId {
    /// Checks and wraps an entity id. `None` when it is not shaped like one.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_codegen::schema::EntityId;
    ///
    /// let id = EntityId::new("light.porch").unwrap();
    /// assert_eq!((id.domain(), id.object_id()), ("light", "porch"));
    /// assert!(EntityId::new("Light.Porch").is_none());
    /// ```
    #[must_use]
    pub fn new(entity_id: &str) -> Option<Self> {
        let is_part = |part: &str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        };
        let (domain, object_id) = entity_id.split_once('.')?;
        (is_part(domain) && is_part(object_id)).then(|| Self(entity_id.to_owned()))
    }

    /// The whole id: `light.porch`.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The part before the dot: `light`.
    pub fn domain(&self) -> &str {
        self.0.split_once('.').map_or("", |(domain, _)| domain)
    }

    /// The part after the dot: `porch`.
    pub fn object_id(&self) -> &str {
        self.0
            .split_once('.')
            .map_or("", |(_, object_id)| object_id)
    }
}

impl fmt::Display for EntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

// Lets a map keyed by `EntityId` be asked with a plain `&str`. The derived ordering and hash are those
// of the string inside, as `Borrow` requires.
impl Borrow<str> for EntityId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for EntityId {
    type Error = &'static str;

    fn try_from(entity_id: String) -> Result<Self, Self::Error> {
        Self::new(&entity_id).ok_or("not an entity id (expected `domain.object_id`)")
    }
}

impl From<EntityId> for String {
    fn from(entity_id: EntityId) -> Self {
        entity_id.0
    }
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

/// An entity. Its id, and with it its domain, is the key it is stored under.
///
/// `name`, `device_class`, `unit_of_measurement`, `state_class`, `supported_features`, `state_kind`,
/// `capabilities` and `attributes` come from the entity's state object. An entity that had none when the
/// snapshot was taken gets them from the previous snapshot, if there is one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Entity {
    /// The friendly name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The entity's own area, else the area of its device. Always a key of [`Snapshot::areas`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_id: Option<String>,
    /// The id of the device the entity belongs to. Nothing else about devices is stored.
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
    /// What the state looks like. `None` only for an entity that has never been seen with a state
    /// object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_kind: Option<StateKind>,
    /// What the entity accepts: the attributes that [`CAPABILITY_ATTRIBUTES`] lists for its domain and
    /// that had the expected shape.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub capabilities: BTreeMap<String, Capability>,
    /// Every other attribute with a plain key: the key and the JSON type its value had, never the value.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, JsonType>,
}

/// The value of a capability attribute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Capability {
    /// A list of choices: options, modes, sources.
    List(Vec<String>),
    /// A limit or a step.
    Number(Number),
    /// A single word, such as the `mode` of a number (`slider`, `box`).
    Text(String),
}

impl Capability {
    /// The choices, if this is a list.
    pub fn as_list(&self) -> Option<&[String]> {
        match self {
            Self::List(list) => Some(list),
            _ => None,
        }
    }

    /// The number, if this is one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(number) => number.as_f64(),
            _ => None,
        }
    }

    /// The text, if this is one.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }
}

/// A coarse description of an entity's state, derived from stable facts only and never from the state:
///
/// - numeric when the entity has a unit of measurement or a state class, or its domain is `number`,
///   `input_number` or `counter`;
/// - a timestamp when its device class is `timestamp` or `date`, or its domain is `input_datetime`,
///   `date`, `datetime` or `time`;
/// - text otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StateKind {
    /// A number.
    Numeric,
    /// A date, a time or both.
    Timestamp,
    /// Anything else: `on`, `home`, `heat`, free text.
    Text,
}

/// The JSON type of a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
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
    /// `null`: the attribute exists, but has not been seen with a value yet.
    Null,
    /// Seen with different types in different snapshots (see [`Snapshot::merge_previous`]).
    Mixed,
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

    /// The name used in the snapshot: `string`, `number`, `boolean`, `array`, `object`, `null` or
    /// `mixed`.
    pub fn name(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Array => "array",
            Self::Object => "object",
            Self::Null => "null",
            Self::Mixed => "mixed",
        }
    }
}

/// A service (an action), as Home Assistant describes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Service {
    /// The display name: the one sent with the service, else the English translation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The description, from the same two places.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// What the service can be aimed at, as Home Assistant describes it (`{"entity": [{"domain":
    /// ["light"]}]}`). `None` for a service that takes no target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Value>,
    /// Whether the service returns data.
    #[serde(default, skip_serializing_if = "ResponseKind::is_none")]
    pub response: ResponseKind,
    /// The fields by key. Fields that Home Assistant groups in a section are stored like the others,
    /// with [`Field::section`] set: the service data is flat.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Field>,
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
    #[expect(clippy::trivially_copy_pass_by_ref)]
    fn is_none(&self) -> bool {
        *self == Self::None
    }
}

/// One field of a service. Its key (`brightness_pct`) is the key it is stored under.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// The key of the section the field is shown in (`advanced_fields`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// The display name: the one sent with the service, else the English translation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The description, from the same two places.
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
    /// What kind of value the field takes. `None` when Home Assistant declares no selector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<Selector>,
    /// When the field applies: `{"supported_features": [..]}` and/or `{"attribute": {..}}`, as Home
    /// Assistant describes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Value>,
}

/// A selector: the kind of value a field takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Selector {
    /// The selector's name: `number`, `select`, `entity`, … Unknown kinds are kept as they are.
    pub kind: String,
    /// The selector's settings. An empty object when there are none.
    pub config: Value,
}

impl Snapshot {
    /// A snapshot of a Home Assistant of this version with nothing in it: the starting point for a
    /// snapshot that is made by hand, as the tests of a generator are.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_codegen::schema::{Entity, EntityId, Snapshot};
    ///
    /// let mut snapshot = Snapshot::new("2026.1.0");
    /// snapshot.entities.insert(EntityId::new("light.porch").unwrap(), Entity::default());
    /// assert_eq!(snapshot.entities.len(), 1);
    /// ```
    #[must_use]
    pub fn new(ha_version: impl Into<String>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            ha_version: ha_version.into(),
            unit_system: BTreeMap::new(),
            floors: BTreeMap::new(),
            areas: BTreeMap::new(),
            labels: BTreeMap::new(),
            entities: BTreeMap::new(),
            services: BTreeMap::new(),
        }
    }

    /// Builds a snapshot from raw responses.
    ///
    /// Single entries that are skipped or not understood become [`Warning`]s (sorted), which say
    /// where the problem is and never quote a value.
    ///
    /// The result describes one moment. Merge it with the snapshot before it
    /// ([`Snapshot::merge_previous`]) before writing it.
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedShape`] when a whole response is not shaped like Home Assistant sends
    /// it, and [`Error::NotRunning`] when Home Assistant had not finished starting.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_codegen::{Error, RawDump, Snapshot};
    /// use serde_json::json;
    ///
    /// // In a program: RawDump::from_dir("raw"), or the answers of `fetch::fetch_raw`.
    /// let mut dump = RawDump {
    ///     config: json!({"version": "2026.1.0", "state": "RUNNING", "unit_system": {}}),
    ///     states: json!([{"entity_id": "light.porch", "state": "on", "attributes": {}}]),
    ///     services: json!({}),
    ///     entity_registry: json!([]),
    ///     device_registry: json!([]),
    ///     area_registry: json!([]),
    ///     floor_registry: json!([]),
    ///     label_registry: json!([]),
    ///     service_translations: None,
    /// };
    /// let (snapshot, warnings) = Snapshot::from_raw(&dump)?;
    /// assert_eq!(snapshot.ha_version, "2026.1.0");
    /// assert_eq!(snapshot.entities.len(), 1);
    /// assert_eq!(warnings.len(), 1); // no service translations in the dump
    ///
    /// // A Home Assistant that is still starting has not loaded its integrations.
    /// dump.config["state"] = json!("NOT_RUNNING");
    /// assert!(matches!(Snapshot::from_raw(&dump), Err(Error::NotRunning)));
    /// # Ok::<(), Error>(())
    /// ```
    pub fn from_raw(raw: &RawDump) -> Result<(Self, Vec<Warning>), Error> {
        convert::snapshot_from_raw(raw)
    }

    /// Fills in what the previous snapshot knew and this moment does not show, so that the file does not
    /// change with what happens to be on, off or unavailable while it is taken.
    ///
    /// For every entity that is in both snapshots with the same platform:
    ///
    /// - the attributes are the union of both; a type that was known is not replaced by `null`, and two
    ///   different types become [`JsonType::Mixed`];
    /// - a capability that was there before and is missing now is kept;
    /// - a list capability with the same values as before keeps the order it had before;
    /// - if the entity has no state object now, everything that comes from the state (name, device
    ///   class, unit, state class, supported features, state kind, capabilities) is taken from before.
    ///
    /// Everything else is as it is now: an entity that no longer exists is gone, and nothing is merged
    /// for areas, floors, labels and services. The result depends only on the two snapshots.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_codegen::schema::{Entity, EntityId, JsonType, Snapshot};
    ///
    /// let porch = EntityId::new("light.porch").unwrap();
    ///
    /// // When the light was on, it had a brightness.
    /// let mut before = Snapshot::new("2026.1.0");
    /// let mut entity = Entity::default();
    /// entity.platform = Some("hue".to_owned());
    /// entity.attributes.insert("brightness".to_owned(), JsonType::Number);
    /// before.entities.insert(porch.clone(), entity);
    ///
    /// // Now it is off and has none.
    /// let mut now = Snapshot::new("2026.1.0");
    /// let mut entity = Entity::default();
    /// entity.platform = Some("hue".to_owned());
    /// now.entities.insert(porch.clone(), entity);
    ///
    /// now.merge_previous(&before);
    /// assert_eq!(now.entities[&porch].attributes["brightness"], JsonType::Number);
    /// ```
    pub fn merge_previous(&mut self, previous: &Snapshot) {
        merge::merge_previous(self, previous);
    }

    /// Writes the snapshot as pretty-printed JSON with a trailing newline. The same snapshot always gives
    /// the same text.
    ///
    /// # Panics
    ///
    /// Never: the maps of a snapshot have string keys and its values are [`serde_json::Value`]s, and
    /// that is all serialising can fail on (`serde_json` writes a number that is not finite as `null`).
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_codegen::Snapshot;
    ///
    /// let snapshot = Snapshot::new("2026.1.0");
    /// let text = snapshot.to_json_string();
    /// assert!(text.starts_with("{\n  \"schema_version\": 1,"));
    /// assert_eq!(Snapshot::from_json_str(&text)?, snapshot);
    /// # Ok::<(), crabode_codegen::Error>(())
    /// ```
    #[expect(clippy::expect_used)]
    pub fn to_json_string(&self) -> String {
        let mut text = serde_json::to_string_pretty(self)
            .expect("a snapshot has only string keys and JSON values, so it always serialises");
        text.push('\n');
        text
    }

    /// What a person wants to see of a snapshot: the Home Assistant version, the entities per
    /// domain, and how many services, areas, floors and labels there are, as lines of text that end
    /// in `\n`.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_codegen::schema::{Entity, EntityId, Snapshot};
    ///
    /// let mut snapshot = Snapshot::new("2026.1.0");
    /// snapshot.entities.insert(EntityId::new("light.porch").unwrap(), Entity::default());
    ///
    /// let summary = snapshot.summary();
    /// assert!(summary.starts_with("Home Assistant 2026.1.0\n1 entity in 1 domain\n"));
    /// assert!(summary.contains("  light  "));
    /// ```
    #[must_use]
    pub fn summary(&self) -> String {
        let mut per_domain: BTreeMap<&str, usize> = BTreeMap::new();
        for entity_id in self.entities.keys() {
            *per_domain.entry(entity_id.domain()).or_default() += 1;
        }
        let service_count: usize = self.services.values().map(BTreeMap::len).sum();

        let mut out = String::new();
        // Writing to a String cannot fail.
        let _ = writeln!(out, "Home Assistant {}", self.ha_version);
        let _ = writeln!(
            out,
            "{} {} in {} {}",
            self.entities.len(),
            noun(self.entities.len(), "entity", "entities"),
            per_domain.len(),
            noun(per_domain.len(), "domain", "domains")
        );
        let width = per_domain
            .keys()
            .map(|domain| domain.len())
            .max()
            .unwrap_or(0);
        for (domain, count) in &per_domain {
            let _ = writeln!(out, "  {domain:<width$}  {count:>4}");
        }
        let _ = writeln!(
            out,
            "{service_count} {} in {} {}",
            noun(service_count, "service", "services"),
            self.services.len(),
            noun(self.services.len(), "domain", "domains")
        );
        let _ = writeln!(
            out,
            "{} {}, {} {}, {} {}",
            self.areas.len(),
            noun(self.areas.len(), "area", "areas"),
            self.floors.len(),
            noun(self.floors.len(), "floor", "floors"),
            self.labels.len(),
            noun(self.labels.len(), "label", "labels")
        );
        out
    }

    /// Reads a snapshot file written by [`Snapshot::write`].
    ///
    /// # Errors
    ///
    /// [`Error::Io`] if the file cannot be read, [`Error::Snapshot`] if it is not a snapshot, and
    /// [`Error::UnsupportedSchemaVersion`] if it was written by a different version of the generator.
    pub fn read(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let text = fs::read_to_string(path).map_err(|source| Error::Io {
            path: path.to_owned(),
            source,
        })?;
        Self::from_json_str(&text)
    }

    /// Writes the snapshot to a file as [`Snapshot::to_json_string`] gives it. The file is the old one
    /// or the complete new one, also when the write fails halfway: the text goes to a temporary file
    /// next to it, which then takes its place. The folder must exist.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] if the file cannot be written; the error names `path`, never the temporary file.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<(), Error> {
        let path = path.as_ref();
        crate::files::write_atomically(path, &self.to_json_string()).map_err(|source| Error::Io {
            path: path.to_owned(),
            source,
        })
    }

    /// Reads a snapshot written by [`Snapshot::to_json_string`].
    ///
    /// # Errors
    ///
    /// [`Error::Snapshot`] if `text` is not a snapshot, and [`Error::UnsupportedSchemaVersion`]
    /// if it was written by a different version of the generator.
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
#[expect(clippy::trivially_copy_pass_by_ref)]
fn is_false(value: &bool) -> bool {
    !*value
}

#[expect(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &u64) -> bool {
    *value == 0
}
