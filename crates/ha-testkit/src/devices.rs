//! What the fake home does when it is told something: the rule that every test used to
//! write again, in one place, with the faults a test switches on.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use ha_runtime::entity::EntityId;
use ha_runtime::testing::{Batch, CallReply, RecordedCall};
use serde_json::{Value, json};

/// The entities that hear nothing: reachable, but they do not do what they are told (a
/// bulb the bridge cannot deliver to).
#[derive(Debug, Clone, Default)]
pub(crate) struct Faults(Arc<Mutex<BTreeSet<EntityId>>>);

impl Faults {
    pub(crate) fn deafen(&self, entity: EntityId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(entity);
    }

    pub(crate) fn hear(&self, entity: EntityId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&entity);
    }

    fn is_deaf(&self, entity: EntityId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&entity)
    }
}

/// The standard behaviour:
///
/// - `turn_on`, `turn_off` and `toggle` of a light, switch, fan or input boolean change its
///   state, unless it is unavailable (no power) or deaf. A light's `brightness_pct` becomes
///   its `brightness` attribute.
/// - `climate.set_temperature` sets the attribute `temperature`.
///
/// Anything else is accepted and changes nothing.
pub(crate) fn obey(faults: &Faults, call: &RecordedCall, home: &mut Batch<'_>) -> CallReply {
    let switchable = matches!(
        call.domain.as_str(),
        "light" | "switch" | "fan" | "input_boolean"
    );
    let moves = matches!(call.service.as_str(), "turn_on" | "turn_off" | "toggle");
    let sets_temperature = call.is("climate", "set_temperature");
    if !(switchable && moves) && !sets_temperature {
        return CallReply::Done;
    }
    for entity in call.entity_ids() {
        let Some(current) = home.state(entity) else {
            continue;
        };
        if current.is_unavailable() || faults.is_deaf(entity) {
            continue;
        }
        if sets_temperature {
            if let Some(temperature) = call.service_data.get("temperature") {
                let mut attributes = current.attributes.clone();
                attributes.insert("temperature".to_owned(), temperature.clone());
                home.set_state(entity, &current.state, Value::Object(attributes));
            }
            continue;
        }
        let on = match call.service.as_str() {
            "turn_on" => true,
            "turn_off" => false,
            _ => current.state != "on",
        };
        let mut attributes = current.attributes.clone();
        if on
            && let Some(percent) = call
                .service_data
                .get("brightness_pct")
                .and_then(Value::as_f64)
        {
            attributes.insert("brightness".to_owned(), json!((percent * 2.55).round()));
        }
        home.set_state(
            entity,
            if on { "on" } else { "off" },
            Value::Object(attributes),
        );
    }
    CallReply::Done
}
