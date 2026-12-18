//! What an entity has to support for a call: [`Requirement`], and [`Unsupported`] when it does
//! not.

use std::fmt;

use serde_json::Value;

use crate::entity::EntityId;
use crate::features::{Features, describe_bits};
use crate::state::RawState;

/// What an entity has to support for a service, or for one field of it: the `filter` of the
/// service's target or of the field in Home Assistant's service descriptions.
///
/// Generated services list theirs ([`Service::requirements`](super::Service::requirements)),
/// and a [`Caller`](crate::call::Caller) that knows the states refuses a call before sending it
/// when an entity named in its target does not meet one: see
/// [`ServiceCall::check_support`](super::ServiceCall::check_support).
///
/// Two kinds, after the two places Home Assistant describes them:
///
/// - **[The service](Self::service)**: an entity must report every bit of at least one of the
///   sets. This is the rule Home Assistant Core itself applies to the entities a call names
///   (`required_features` in `helpers/service.py`), refusing the call with
///   `service_not_supported` otherwise.
/// - **[A field](Self::field)**: an entity must report at least one of the
///   [bits](Self::features), or an [attribute](Self::attribute) with one of the values (for a
///   list, one of its elements). This is how Home Assistant's frontend decides whether to offer
///   the field (`ha-service-control.ts`). Core does not check it, and many integrations drop
///   a field the entity does not support without a word.
///
/// A requirement is about entities of [its domain](Self::domain) only. What cannot be known is
/// not refused: an entity that is not in the states, or that reports neither the features nor
/// any of the attributes asked about, meets every requirement.
///
/// ```
/// use crabode_runtime::entity::EntityId;
/// use crabode_runtime::features::LightFeatures;
/// use crabode_runtime::service::Requirement;
/// use crabode_runtime::RawState;
///
/// let transition = Requirement::field_features("transition", LightFeatures::TRANSITION);
/// let lamp = EntityId::new("light.lamp");
/// let plain = RawState::new("on").with_attribute("supported_features", 4);
/// let error = transition.check(lamp, &plain).unwrap_err();
/// assert_eq!(
///     error.to_string(),
///     "`light.lamp` does not support the field `transition`: it needs TRANSITION and reports EFFECT"
/// );
/// let able = RawState::new("on").with_attribute("supported_features", 36);
/// assert!(transition.check(lamp, &able).is_ok());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    field: Option<&'static str>,
    domain: &'static str,
    rule: Rule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Rule {
    Service(Vec<u64>),
    Field {
        features: u64,
        attributes: Vec<(&'static str, &'static [&'static str])>,
    },
}

impl Requirement {
    /// The service itself: an entity of `domain` must report every bit of at least one of
    /// `sets`. With no set it is always met.
    #[must_use]
    pub fn service(domain: &'static str, sets: &[u64]) -> Self {
        Self {
            field: None,
            domain,
            rule: Rule::Service(sets.to_vec()),
        }
    }

    /// [`service`](Self::service) with the flags of a domain: `&[CoverFeatures::SET_POSITION]`.
    #[must_use]
    pub fn service_features<F: Features>(sets: &[F]) -> Self {
        let sets: Vec<u64> = sets.iter().map(|set| set.bits()).collect();
        Self::service(F::DOMAIN, &sets)
    }

    /// The field `field`, for entities of `domain`. It is met until
    /// [`features`](Self::features) or [`attribute`](Self::attribute) say what it needs.
    #[must_use]
    pub fn field(field: &'static str, domain: &'static str) -> Self {
        Self {
            field: Some(field),
            domain,
            rule: Rule::Field {
                features: 0,
                attributes: Vec::new(),
            },
        }
    }

    /// [`field`](Self::field) with the flags of a domain, any one of which will do.
    #[must_use]
    pub fn field_features<F: Features>(field: &'static str, features: F) -> Self {
        Self::field(field, F::DOMAIN).features(features.bits())
    }

    /// For a field: any of these bits will do. For the service: one more set, all of whose
    /// bits will do.
    #[must_use]
    pub fn features(mut self, bits: u64) -> Self {
        match &mut self.rule {
            Rule::Service(sets) => sets.push(bits),
            Rule::Field { features, .. } => *features |= bits,
        }
        self
    }

    /// For a field: the attribute `attribute` with one of `values` will do, such as
    /// `("supported_color_modes", &["hs", "xy"])`. Nothing for the service.
    #[must_use]
    pub fn attribute(mut self, attribute: &'static str, values: &'static [&'static str]) -> Self {
        if let Rule::Field { attributes, .. } = &mut self.rule {
            attributes.push((attribute, values));
        }
        self
    }

    /// The field this is about. `None`: the service itself.
    #[must_use]
    pub fn field_name(&self) -> Option<&'static str> {
        self.field
    }

    /// The domain whose entities this is about.
    #[must_use]
    pub fn domain(&self) -> &'static str {
        self.domain
    }

    /// Whether `entity`, in the state `state`, meets this. Always for an entity of another
    /// domain, and for one that reports nothing this asks about.
    ///
    /// # Errors
    ///
    /// [`Unsupported`] when the entity reports what it can do and that is not enough.
    pub fn check(&self, entity: EntityId, state: &RawState) -> Result<(), Unsupported> {
        if entity.domain() != self.domain {
            return Ok(());
        }
        let reported = state.supported_features();
        let met = match &self.rule {
            Rule::Service(sets) => match reported {
                Some(bits) => sets.is_empty() || sets.iter().any(|set| bits & set == *set),
                None => true,
            },
            Rule::Field {
                features,
                attributes,
            } => {
                let mut known = false;
                let mut met = false;
                if *features != 0
                    && let Some(bits) = reported
                {
                    known = true;
                    met |= bits & features != 0;
                }
                for (attribute, values) in attributes {
                    if let Some(value) = state.attributes.get(*attribute) {
                        known = true;
                        met |= matches_values(value, values);
                    }
                }
                met || !known
            }
        };
        if met {
            Ok(())
        } else {
            Err(Unsupported {
                entity,
                requirement: Box::new(self.clone()),
                reported,
                reported_attributes: self.reported_attributes(state),
            })
        }
    }

    /// The attributes this asks about as the entity has them: `supported_color_modes: color_temp`.
    fn reported_attributes(&self, state: &RawState) -> Vec<String> {
        let Rule::Field { attributes, .. } = &self.rule else {
            return Vec::new();
        };
        attributes
            .iter()
            .filter_map(|(attribute, _)| {
                let value = state.attributes.get(*attribute)?;
                Some(format!("{attribute} {}", shown(value)))
            })
            .collect()
    }

    /// `TRANSITION`, `TURN_ON | TURN_OFF or VOLUME_SET`, `supported_color_modes hs, xy or rgb`.
    fn needs(&self) -> String {
        match &self.rule {
            Rule::Service(sets) => {
                let sets: Vec<String> = sets
                    .iter()
                    .map(|set| describe_bits(self.domain, *set).replace(" | ", " and "))
                    .collect();
                sets.join(", or ")
            }
            Rule::Field {
                features,
                attributes,
            } => {
                let mut needs = Vec::new();
                if *features != 0 {
                    needs.push(describe_bits(self.domain, *features).replace(" | ", " or "));
                }
                for (attribute, values) in attributes {
                    needs.push(format!("{attribute} {}", one_of(values)));
                }
                needs.join(", or ")
            }
        }
    }
}

/// Whether an attribute (a value, or a list of them) has one of `values`.
fn matches_values(value: &Value, values: &[&str]) -> bool {
    match value {
        Value::Array(items) => items
            .iter()
            .any(|item| item.as_str().is_some_and(|item| values.contains(&item))),
        Value::String(text) => values.contains(&text.as_str()),
        _ => false,
    }
}

/// `hs, xy or rgb`.
fn one_of(values: &[&str]) -> String {
    match values {
        [] => "(none)".to_owned(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

/// An attribute's value, short: `color_temp, hs`, `none`.
fn shown(value: &Value) -> String {
    match value {
        Value::Array(items) if items.is_empty() => "none".to_owned(),
        Value::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map_or_else(|| item.to_string(), str::to_owned)
            })
            .collect::<Vec<_>>()
            .join(", "),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// A call that needs what an entity it names does not support: from
/// [`Requirement::check`], and in
/// [`ServiceErrorKind::Unsupported`](crate::call::ServiceErrorKind::Unsupported).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported {
    entity: EntityId,
    requirement: Box<Requirement>,
    reported: Option<u64>,
    reported_attributes: Vec<String>,
}

impl Unsupported {
    /// The entity.
    #[must_use]
    pub fn entity(&self) -> EntityId {
        self.entity
    }

    /// What it does not meet.
    #[must_use]
    pub fn requirement(&self) -> &Requirement {
        &self.requirement
    }

    /// The field that needs what the entity lacks. `None`: the service itself.
    #[must_use]
    pub fn field(&self) -> Option<&'static str> {
        self.requirement.field
    }

    /// The entity's `supported_features`. `None` if it reports none.
    #[must_use]
    pub fn reported_features(&self) -> Option<u64> {
        self.reported
    }
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.requirement.field {
            Some(field) => write!(
                f,
                "`{}` does not support the field `{field}`: it needs {}",
                self.entity,
                self.requirement.needs()
            )?,
            None => write!(
                f,
                "`{}` does not support this service: it needs {}",
                self.entity,
                self.requirement.needs()
            )?,
        }
        let mut reports: Vec<String> = Vec::new();
        let asks_features = match &self.requirement.rule {
            Rule::Service(_) => true,
            Rule::Field { features, .. } => *features != 0,
        };
        if asks_features && let Some(reported) = self.reported {
            reports.push(describe_bits(self.requirement.domain, reported));
        }
        reports.extend(self.reported_attributes.iter().cloned());
        if !reports.is_empty() {
            write!(f, " and reports {}", reports.join(", "))?;
        }
        Ok(())
    }
}

impl std::error::Error for Unsupported {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::{CoverFeatures, MediaPlayerFeatures};

    const GATE: EntityId = EntityId::new("cover.gate");

    fn cover(features: u64) -> RawState {
        RawState::new("closed").with_attribute("supported_features", features)
    }

    #[test]
    fn the_service_needs_every_bit_of_one_set() {
        let toggle = Requirement::service_features(&[
            MediaPlayerFeatures::TURN_ON | MediaPlayerFeatures::TURN_OFF
        ]);
        let tv = EntityId::new("media_player.tv");
        let only_on = RawState::new("off").with_attribute("supported_features", 128);
        let error = toggle.check(tv, &only_on).unwrap_err();
        assert_eq!(
            error.to_string(),
            "`media_player.tv` does not support this service: it needs TURN_ON and TURN_OFF and reports TURN_ON"
        );
        let both = RawState::new("off").with_attribute("supported_features", 384);
        assert!(toggle.check(tv, &both).is_ok());

        let volume = Requirement::service("media_player", &[4, 1024]);
        let step = RawState::new("on").with_attribute("supported_features", 1024);
        assert!(volume.check(tv, &step).is_ok());
        let error = volume.check(tv, &only_on).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("it needs VOLUME_SET, or VOLUME_STEP")
        );
    }

    #[test]
    fn what_cannot_be_known_is_not_refused() {
        let position = Requirement::service_features(&[CoverFeatures::SET_POSITION]);
        assert!(position.check(GATE, &RawState::new("closed")).is_ok());
        let colour = Requirement::field("rgb_color", "light")
            .attribute("supported_color_modes", &["hs", "rgb"]);
        let lamp = EntityId::new("light.lamp");
        assert!(colour.check(lamp, &RawState::new("on")).is_ok());
        // Another domain: not about it.
        assert!(
            position
                .check(EntityId::new("valve.main"), &cover(0))
                .is_ok()
        );
    }

    #[test]
    fn a_field_takes_any_bit_or_any_attribute_value() {
        let speed = Requirement::field("speed", "cover").features(256);
        assert!(speed.check(GATE, &cover(256 | 1)).is_ok());
        let error = speed.check(GATE, &cover(3)).unwrap_err();
        assert_eq!(
            error.to_string(),
            "`cover.gate` does not support the field `speed`: it needs SPEED and reports OPEN | CLOSE"
        );

        let colour = Requirement::field("rgb_color", "light")
            .attribute("supported_color_modes", &["hs", "xy", "rgb"]);
        let lamp = EntityId::new("light.lamp");
        let warm = RawState::new("on")
            .with_attribute("supported_color_modes", serde_json::json!(["color_temp"]));
        let error = colour.check(lamp, &warm).unwrap_err();
        assert_eq!(
            error.to_string(),
            "`light.lamp` does not support the field `rgb_color`: it needs supported_color_modes hs, xy or rgb and reports supported_color_modes color_temp"
        );
        let coloured = RawState::new("on").with_attribute(
            "supported_color_modes",
            serde_json::json!(["color_temp", "xy"]),
        );
        assert!(colour.check(lamp, &coloured).is_ok());
        let scalar = RawState::new("on").with_attribute("supported_color_modes", "hs");
        assert!(colour.check(lamp, &scalar).is_ok());
    }
}
