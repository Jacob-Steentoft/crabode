//! Merging a new snapshot with the one before it. See [`Snapshot::merge_previous`].

use std::collections::btree_map::Entry;

use super::{Capability, Entity, JsonType, Snapshot};

pub(super) fn merge_previous(snapshot: &mut Snapshot, previous: &Snapshot) {
    for (entity_id, entity) in &mut snapshot.entities {
        // Another platform under the same id is another thing: what the old one could do says nothing
        // about the new one.
        if let Some(before) = previous.entities.get(entity_id)
            && before.platform == entity.platform
        {
            merge_entity(entity, before);
        }
    }
}

fn merge_entity(entity: &mut Entity, before: &Entity) {
    for (key, &type_before) in &before.attributes {
        match entity.attributes.entry(key.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(type_before);
            }
            Entry::Occupied(mut slot) => {
                let merged = merge_types(type_before, *slot.get());
                slot.insert(merged);
            }
        }
    }

    for (key, capability_before) in &before.capabilities {
        match entity.capabilities.entry(key.clone()) {
            // Missing or `null` at this moment (a light that is off, a device that is unavailable).
            Entry::Vacant(slot) => {
                slot.insert(capability_before.clone());
            }
            Entry::Occupied(mut slot) => {
                if same_choices(capability_before, slot.get()) {
                    slot.insert(capability_before.clone());
                }
            }
        }
    }

    // `state_kind` is `None` exactly when the entity had no state object. Then nothing above came from
    // a state either, and what the state said last time is the best there is.
    if entity.state_kind.is_none() && before.state_kind.is_some() {
        entity.state_kind = before.state_kind;
        if before.name.is_some() {
            entity.name.clone_from(&before.name);
        }
        entity.device_class.clone_from(&before.device_class);
        entity
            .unit_of_measurement
            .clone_from(&before.unit_of_measurement);
        entity.state_class.clone_from(&before.state_class);
        entity.supported_features = before.supported_features;
    }
}

fn merge_types(before: JsonType, now: JsonType) -> JsonType {
    match (before, now) {
        (before, now) if before == now => now,
        (known, JsonType::Null) | (JsonType::Null, known) => known,
        _ => JsonType::Mixed,
    }
}

/// Whether two capabilities are lists of the same values, in whatever order.
fn same_choices(before: &Capability, now: &Capability) -> bool {
    let (Capability::List(before), Capability::List(now)) = (before, now) else {
        return false;
    };
    sorted(before) == sorted(now)
}

fn sorted(list: &[String]) -> Vec<&String> {
    let mut sorted: Vec<&String> = list.iter().collect();
    sorted.sort();
    sorted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_type_beats_null_and_two_known_types_are_mixed() {
        use JsonType::{Array, Mixed, Null, Number, String};
        assert_eq!(merge_types(Number, Number), Number);
        assert_eq!(merge_types(Number, Null), Number);
        assert_eq!(merge_types(Null, Number), Number);
        assert_eq!(merge_types(Null, Null), Null);
        assert_eq!(merge_types(Number, String), Mixed);
        assert_eq!(merge_types(Mixed, Null), Mixed);
        assert_eq!(merge_types(Mixed, Array), Mixed);
        assert_eq!(merge_types(Array, Mixed), Mixed);
    }
}
