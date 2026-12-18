//! The entity registry as the frontend shows it, and which entities voice assistants see.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use super::{Command, EntityFilter, ReadOnly, null_is_default};

// ---- config/entity_registry/list_for_display ----

/// `config/entity_registry/list_for_display`: the enabled entities of the registry, in the short
/// form the frontend uses. Read with [`DisplayEntities`].
///
/// # Examples
///
/// ```
/// use crabode_client::command::{EntityFilter, ListEntitiesForDisplay};
/// let lights = ListEntitiesForDisplay::all().filtered(EntityFilter::new().include_domain("light"));
/// assert_eq!(
///     serde_json::to_value(&lights)?,
///     serde_json::json!({"include": {"domains": ["light"]}}),
/// );
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ListEntitiesForDisplay {
    #[serde(skip_serializing_if = "Option::is_none")]
    entity_ids: Option<Vec<String>>,
    #[serde(flatten)]
    filter: EntityFilter,
}

impl ListEntitiesForDisplay {
    /// Every enabled entity.
    #[must_use]
    pub fn all() -> Self {
        Self::default()
    }

    /// Only these entities. From Home Assistant **2026.12** ([supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)); an older one refuses the field.
    pub fn only(entity_ids: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            entity_ids: Some(entity_ids.into_iter().map(Into::into).collect()),
            filter: EntityFilter::default(),
        }
    }

    /// Only the entities that `filter` lets through. From Home Assistant **2026.12** ([supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)); an older one
    /// refuses the fields.
    #[must_use]
    pub fn filtered(mut self, filter: EntityFilter) -> Self {
        self.filter = filter;
        self
    }
}

command!(
    ListEntitiesForDisplay,
    "config/entity_registry/list_for_display",
    DisplayEntities,
    ReadOnly
);

/// The result of [`ListEntitiesForDisplay`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct DisplayEntities {
    /// The entity categories by the number the entities use for them (`"0"`: `config`, `"1"`:
    /// `diagnostic`). See [`category`](Self::category).
    #[serde(default, deserialize_with = "null_is_default")]
    pub entity_categories: BTreeMap<String, String>,
    /// The entities.
    #[serde(default, deserialize_with = "null_is_default")]
    pub entities: Vec<DisplayEntity>,
}

impl DisplayEntities {
    /// The entity category of `entity`, such as `config`; `None` for an entity without one.
    #[must_use]
    pub fn category(&self, entity: &DisplayEntity) -> Option<&str> {
        let index = entity.entity_category?;
        self.entity_categories
            .get(&index.to_string())
            .map(String::as_str)
    }
}

/// One entity of [`DisplayEntities`]. Home Assistant sends a field only when it has a value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct DisplayEntity {
    /// `ei`: the entity id.
    #[serde(rename = "ei")]
    pub entity_id: String,
    /// `pl`: the integration that made it.
    #[serde(rename = "pl", default)]
    pub platform: Option<String>,
    /// `ai`: its area.
    #[serde(rename = "ai", default)]
    pub area_id: Option<String>,
    /// `di`: its device.
    #[serde(rename = "di", default)]
    pub device_id: Option<String>,
    /// `lb`: its labels.
    #[serde(rename = "lb", default, deserialize_with = "null_is_default")]
    pub labels: Vec<String>,
    /// `ic`: the icon a user set.
    #[serde(rename = "ic", default)]
    pub icon: Option<String>,
    /// `tk`: the translation key of its name.
    #[serde(rename = "tk", default)]
    pub translation_key: Option<String>,
    /// `ec`: its entity category, as the number [`DisplayEntities::category`] reads.
    #[serde(rename = "ec", default)]
    pub entity_category: Option<u32>,
    /// `hb`: whether it is hidden.
    #[serde(rename = "hb", default)]
    pub hidden: bool,
    /// `np`: what comes before its own name when it is shown, `area` or `device`; `None` for
    /// neither. From Home Assistant 2026.11 ([supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)), which no longer sends `hn`.
    #[serde(rename = "np", default)]
    pub next_name_part: Option<String>,
    /// `en`: its name, the user's or the integration's.
    #[serde(rename = "en", default)]
    pub name: Option<String>,
    /// `dp`: the display precision of a sensor.
    #[serde(rename = "dp", default)]
    pub display_precision: Option<u32>,
    /// The fields this type does not name, such as `hn` from releases before 2026.11.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

// ---- homeassistant/expose_entity/list, homeassistant/expose_entity ----

/// A voice assistant that entities are exposed to. Two are equal when their names are:
/// `Other("conversation")` is [`Conversation`](Self::Conversation).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Assistant {
    /// `conversation`: Assist.
    Conversation,
    /// `cloud.alexa`: Alexa through Home Assistant Cloud.
    CloudAlexa,
    /// `cloud.google_assistant`: Google Assistant through Home Assistant Cloud.
    CloudGoogleAssistant,
    /// Another one, as Home Assistant names it. Home Assistant 2026.12 knows only the three
    /// above and refuses any other with `invalid_format`.
    Other(String),
}

impl Assistant {
    /// The name Home Assistant uses.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Conversation => "conversation",
            Self::CloudAlexa => "cloud.alexa",
            Self::CloudGoogleAssistant => "cloud.google_assistant",
            Self::Other(name) => name,
        }
    }
}

impl PartialEq for Assistant {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Assistant {}

impl std::hash::Hash for Assistant {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialOrd for Assistant {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Assistant {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl From<&str> for Assistant {
    fn from(name: &str) -> Self {
        match name {
            "conversation" => Self::Conversation,
            "cloud.alexa" => Self::CloudAlexa,
            "cloud.google_assistant" => Self::CloudGoogleAssistant,
            other => Self::Other(other.to_owned()),
        }
    }
}

impl fmt::Display for Assistant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Assistant {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Assistant {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from(String::deserialize(deserializer)?.as_str()))
    }
}

/// `homeassistant/expose_entity/list`: the entities that are exposed to a voice assistant. Read
/// with [`ExposedEntities`].
///
/// Needs an **admin** token.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ListExposedEntities;

command!(
    ListExposedEntities,
    "homeassistant/expose_entity/list",
    ExposedEntities,
    ReadOnly
);

/// The result of [`ListExposedEntities`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct ExposedEntities {
    /// By entity, the assistants it is exposed to. The documentation shows `false` for an
    /// assistant it is not exposed to; Home Assistant (2026.12) lists only the ones it is, and
    /// leaves out an entity that is exposed to none.
    #[serde(default, deserialize_with = "null_is_default")]
    pub exposed_entities: BTreeMap<String, BTreeMap<Assistant, bool>>,
}

impl ExposedEntities {
    /// Whether `entity_id` is exposed to `assistant`, as far as the list says.
    #[must_use]
    pub fn is_exposed(&self, entity_id: &str, assistant: &Assistant) -> bool {
        self.exposed_entities
            .get(entity_id)
            .and_then(|assistants| assistants.get(assistant))
            .copied()
            .unwrap_or(false)
    }
}

/// `homeassistant/expose_entity`: exposes entities to voice assistants, or stops exposing them.
/// Read with [`ExposureChange`].
///
/// Needs an **admin** token. It changes the configuration of the assistants, not the home; the
/// runtime does not offer it to automations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExposeEntities {
    assistants: Vec<Assistant>,
    entity_ids: Vec<String>,
    should_expose: bool,
}

impl ExposeEntities {
    /// Exposes `entity_ids` to `assistants`.
    pub fn expose(
        entity_ids: impl IntoIterator<Item = impl Into<String>>,
        assistants: impl IntoIterator<Item = Assistant>,
    ) -> Self {
        Self::new(entity_ids, assistants, true)
    }

    /// Stops exposing `entity_ids` to `assistants`.
    pub fn unexpose(
        entity_ids: impl IntoIterator<Item = impl Into<String>>,
        assistants: impl IntoIterator<Item = Assistant>,
    ) -> Self {
        Self::new(entity_ids, assistants, false)
    }

    fn new(
        entity_ids: impl IntoIterator<Item = impl Into<String>>,
        assistants: impl IntoIterator<Item = Assistant>,
        should_expose: bool,
    ) -> Self {
        Self {
            assistants: assistants.into_iter().collect(),
            entity_ids: entity_ids.into_iter().map(Into::into).collect(),
            should_expose,
        }
    }
}

command!(
    ExposeEntities,
    "homeassistant/expose_entity",
    Option<ExposureChange>
);

/// The result of [`ExposeEntities`]. The documentation says the result is `null`; Home Assistant
/// 2026.11 and later send this, an older one `null` (which reads as `None`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct ExposureChange {
    /// The entities whose exposure changed for at least one of the assistants.
    #[serde(default, deserialize_with = "null_is_default")]
    pub changed_entity_ids: Vec<String>,
}
