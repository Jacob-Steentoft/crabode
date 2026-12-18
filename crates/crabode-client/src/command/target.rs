//! Targets, and the commands that say what a target means.

use serde::{Deserialize, Serialize};

use super::{Command, ReadOnly, null_is_default, one_or_many};

/// What a service call, or one of the target commands, is aimed at: entities, devices, areas,
/// floors and labels, and from Home Assistant 2026.11 what to leave out of them.
///
/// The lists are written only when they have something in them. An empty target is allowed.
///
/// ```
/// use crabode_client::command::{Exclusion, TargetSelector};
///
/// let target = TargetSelector::new()
///     .area("porch")
///     .entity("light.hall")
///     .excluding(Exclusion::new().entity("light.porch_spot"));
/// assert_eq!(
///     serde_json::to_value(&target).unwrap(),
///     serde_json::json!({
///         "entity_id": ["light.hall"],
///         "area_id": ["porch"],
///         "exclude": {"entity_id": ["light.porch_spot"]},
///     })
/// );
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TargetSelector {
    /// Entity ids, such as `light.porch`.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub entity_id: Vec<String>,
    /// Device ids.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub device_id: Vec<String>,
    /// Area ids, such as `porch`.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub area_id: Vec<String>,
    /// Floor ids.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub floor_id: Vec<String>,
    /// Label ids.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub label_id: Vec<String>,
    /// What to leave out of the rest (Home Assistant 2026.11 and later, see the [supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases); an older one refuses a
    /// target with it). Home Assistant refuses an exclusion without anything to exclude from where
    /// a target is required.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude: Option<Exclusion>,
}

impl TargetSelector {
    /// An empty target.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A target of these entities.
    pub fn entities(entities: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            entity_id: entities.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    /// One more entity.
    #[must_use]
    pub fn entity(mut self, entity_id: impl Into<String>) -> Self {
        self.entity_id.push(entity_id.into());
        self
    }

    /// One more device.
    #[must_use]
    pub fn device(mut self, device_id: impl Into<String>) -> Self {
        self.device_id.push(device_id.into());
        self
    }

    /// One more area.
    #[must_use]
    pub fn area(mut self, area_id: impl Into<String>) -> Self {
        self.area_id.push(area_id.into());
        self
    }

    /// One more floor.
    #[must_use]
    pub fn floor(mut self, floor_id: impl Into<String>) -> Self {
        self.floor_id.push(floor_id.into());
        self
    }

    /// One more label.
    #[must_use]
    pub fn label(mut self, label_id: impl Into<String>) -> Self {
        self.label_id.push(label_id.into());
        self
    }

    /// Leaves these out (Home Assistant 2026.11 and later, see the [supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)).
    #[must_use]
    pub fn excluding(mut self, exclusion: Exclusion) -> Self {
        self.exclude = Some(exclusion);
        self
    }

    /// Whether nothing is named.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entity_id.is_empty()
            && self.device_id.is_empty()
            && self.area_id.is_empty()
            && self.floor_id.is_empty()
            && self.label_id.is_empty()
    }
}

/// What a [`TargetSelector`] leaves out: the same kinds of ids, without an exclusion of its own.
///
/// From Home Assistant 2026.11 (see the [supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Exclusion {
    /// Entity ids.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub entity_id: Vec<String>,
    /// Device ids.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub device_id: Vec<String>,
    /// Area ids.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub area_id: Vec<String>,
    /// Floor ids.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub floor_id: Vec<String>,
    /// Label ids.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub label_id: Vec<String>,
}

impl Exclusion {
    /// Nothing left out yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Leaves out an entity.
    #[must_use]
    pub fn entity(mut self, entity_id: impl Into<String>) -> Self {
        self.entity_id.push(entity_id.into());
        self
    }

    /// Leaves out a device.
    #[must_use]
    pub fn device(mut self, device_id: impl Into<String>) -> Self {
        self.device_id.push(device_id.into());
        self
    }

    /// Leaves out an area.
    #[must_use]
    pub fn area(mut self, area_id: impl Into<String>) -> Self {
        self.area_id.push(area_id.into());
        self
    }

    /// Leaves out a floor.
    #[must_use]
    pub fn floor(mut self, floor_id: impl Into<String>) -> Self {
        self.floor_id.push(floor_id.into());
        self
    }

    /// Leaves out a label.
    #[must_use]
    pub fn label(mut self, label_id: impl Into<String>) -> Self {
        self.label_id.push(label_id.into());
        self
    }
}

// ---- extract_from_target ----

/// `extract_from_target`: the entities, devices and areas a target comes to, and the ids in it
/// that do not exist. Read with [`ExtractedTarget`].
///
/// # Examples
///
/// ```
/// use crabode_client::command::{ExtractFromTarget, TargetSelector};
/// let porch = ExtractFromTarget::new(TargetSelector::new().area("porch")).expand_groups();
/// assert_eq!(
///     serde_json::to_value(&porch)?,
///     serde_json::json!({"target": {"area_id": ["porch"]}, "expand_group": true}),
/// );
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExtractFromTarget {
    target: TargetSelector,
    #[serde(skip_serializing_if = "Option::is_none")]
    expand_group: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    primary_entities_only: Option<bool>,
}

impl ExtractFromTarget {
    /// What `target` comes to. Groups are not expanded.
    #[must_use]
    pub fn new(target: TargetSelector) -> Self {
        Self {
            target,
            expand_group: None,
            primary_entities_only: None,
        }
    }

    /// Replaces group entities with their members (`expand_group`; Home Assistant's default is
    /// not to).
    #[must_use]
    pub fn expand_groups(mut self) -> Self {
        self.expand_group = Some(true);
        self
    }

    /// Includes the configuration and diagnostic entities of devices and areas too
    /// (`primary_entities_only: false`; by default they are left out). From Home Assistant
    /// **2026.5** (see the [supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases));
    /// an older one refuses the field.
    #[must_use]
    pub fn with_secondary_entities(mut self) -> Self {
        self.primary_entities_only = Some(false);
        self
    }
}

command!(
    ExtractFromTarget,
    "extract_from_target",
    ExtractedTarget,
    ReadOnly
);

/// The result of [`ExtractFromTarget`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct ExtractedTarget {
    /// Every entity the target comes to, directly or through a device, area, floor or label.
    #[serde(default, deserialize_with = "null_is_default")]
    pub referenced_entities: Vec<String>,
    /// The devices it names or comes to.
    #[serde(default, deserialize_with = "null_is_default")]
    pub referenced_devices: Vec<String>,
    /// The areas it names or comes to.
    #[serde(default, deserialize_with = "null_is_default")]
    pub referenced_areas: Vec<String>,
    /// Device ids that do not exist.
    #[serde(default, deserialize_with = "null_is_default")]
    pub missing_devices: Vec<String>,
    /// Area ids that do not exist.
    #[serde(default, deserialize_with = "null_is_default")]
    pub missing_areas: Vec<String>,
    /// Floor ids that do not exist.
    #[serde(default, deserialize_with = "null_is_default")]
    pub missing_floors: Vec<String>,
    /// Label ids that do not exist.
    #[serde(default, deserialize_with = "null_is_default")]
    pub missing_labels: Vec<String>,
}

// ---- explain_target ----

/// `explain_target`: what each part of a target comes to, and what its exclusion removes. Read
/// with [`TargetExplanation`].
///
/// From Home Assistant **2026.11** ([supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExplainTarget {
    target: TargetSelector,
    #[serde(skip_serializing_if = "Option::is_none")]
    expand_group: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    primary_entities_only: Option<bool>,
}

impl ExplainTarget {
    /// Explains `target`. Groups are expanded (Home Assistant's default for this command).
    #[must_use]
    pub fn new(target: TargetSelector) -> Self {
        Self {
            target,
            expand_group: None,
            primary_entities_only: None,
        }
    }

    /// Keeps group entities as they are (`expand_group: false`).
    #[must_use]
    pub fn without_expanding_groups(mut self) -> Self {
        self.expand_group = Some(false);
        self
    }

    /// Includes the configuration and diagnostic entities of devices and areas too
    /// (`primary_entities_only: false`).
    #[must_use]
    pub fn with_secondary_entities(mut self) -> Self {
        self.primary_entities_only = Some(false);
        self
    }
}

command!(ExplainTarget, "explain_target", TargetExplanation, ReadOnly);

/// The result of [`ExplainTarget`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct TargetExplanation {
    /// Each id of the target, with what it comes to.
    #[serde(default, deserialize_with = "null_is_default")]
    pub includes: Vec<IncludedItem>,
    /// Each id of the exclusion, with what it removes.
    #[serde(default, deserialize_with = "null_is_default")]
    pub excludes: Vec<RemovedItem>,
}

/// One id of a target and the entities it comes to (that the user may read).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct TargetItem {
    /// What the id is: `entity`, `device`, `area`, `floor` or `label`.
    #[serde(rename = "type", default)]
    pub kind: String,
    /// The id.
    #[serde(default)]
    pub id: String,
    /// The entities, sorted.
    #[serde(default, deserialize_with = "null_is_default")]
    pub entities: Vec<String>,
}

/// One id of the target of an [`ExplainTarget`], with what it comes to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct IncludedItem {
    /// The id, its kind and its entities.
    #[serde(flatten)]
    pub item: TargetItem,
    /// The areas it comes to.
    #[serde(default, deserialize_with = "null_is_default")]
    pub referenced_areas: Vec<String>,
    /// The devices it comes to.
    #[serde(default, deserialize_with = "null_is_default")]
    pub referenced_devices: Vec<String>,
}

/// One id of the exclusion of an [`ExplainTarget`], with what it removes from which included
/// item.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct RemovedItem {
    /// What the id is: `entity`, `device`, `area`, `floor` or `label`.
    #[serde(rename = "type", default)]
    pub kind: String,
    /// The id.
    #[serde(default)]
    pub id: String,
    /// The included items it takes entities from, with those entities.
    #[serde(default, deserialize_with = "null_is_default")]
    pub removed: Vec<TargetItem>,
}

// ---- get_triggers_for_target, get_conditions_for_target, get_services_for_target ----

macro_rules! for_target {
    ($(#[$doc:meta])* $name:ident, $type:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
        pub struct $name {
            target: TargetSelector,
            #[serde(skip_serializing_if = "Option::is_none")]
            expand_group: Option<bool>,
        }

        impl $name {
            /// For the entities of `target`. Groups are expanded (Home Assistant's default for
            /// this command).
            #[must_use]
            pub fn new(target: TargetSelector) -> Self {
                Self {
                    target,
                    expand_group: None,
                }
            }

            /// Only for the group entities themselves, not for their members
            /// (`expand_group: false`).
            #[must_use]
            pub fn without_expanding_groups(mut self) -> Self {
                self.expand_group = Some(false);
                self
            }
        }

        command!($name, $type, Vec<String>, ReadOnly);
    };
}

for_target!(
    /// `get_triggers_for_target`: the triggers that fit any entity of a target, as
    /// `domain.trigger` (`light.turned_on`).
    GetTriggersForTarget,
    "get_triggers_for_target"
);
for_target!(
    /// `get_conditions_for_target`: the conditions that fit any entity of a target, as
    /// `domain.condition`.
    GetConditionsForTarget,
    "get_conditions_for_target"
);
for_target!(
    /// `get_services_for_target`: the services that can be called on any entity of a target, as
    /// `domain.service` (`light.turn_on`).
    GetServicesForTarget,
    "get_services_for_target"
);
