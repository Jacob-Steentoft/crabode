//! The state cache against hand-written `subscribe_entities` events. Every entity and value
//! is made up.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value
)]

use std::sync::Arc;

use crabode_runtime::StateView;
use crabode_runtime::cache::{Applied, CacheError, Change, EntryProblem, StateCache};
use crabode_runtime::entity::{BinarySensor, EntityId, InvalidEntityId, Light, Sensor, Switch};
use crabode_runtime::state::{Context, LightState, RawState, Reading, TextState};
use jiff::Timestamp;
use serde_json::{Value, json};

const PORCH: EntityId = EntityId::new("light.porch");
const GARAGE: EntityId = EntityId::new("light.garage");
const ATTIC_TEMPERATURE: EntityId = EntityId::new("sensor.attic_temperature");
const CELLAR_PUMP: EntityId = EntityId::new("switch.cellar_pump");

/// A point in time from seconds and microseconds since the epoch.
fn at(seconds: i64, microseconds: i64) -> Timestamp {
    Timestamp::from_microsecond(seconds * 1_000_000 + microseconds).expect("a point in time")
}

fn snapshot() -> Value {
    json!({"a": {
        "light.porch": {
            "s": "on",
            "a": {"brightness": 200, "color_mode": "brightness", "friendly_name": "Porch"},
            "c": "01JFAAAAAAAAAAAAAAAAAAAAAA",
            "lc": 1_797_500_000.25,
        },
        "light.garage": {
            "s": "off",
            "a": {"friendly_name": "Garage"},
            "c": {"id": "01JFBBBBBBBBBBBBBBBBBBBBBB", "parent_id": null, "user_id": "user-of-the-garage"},
            "lc": 1_797_400_000.0,
            "lu": 1_797_500_100.5,
        },
        "sensor.attic_temperature": {
            "s": "17.5",
            "a": {"unit_of_measurement": "°C"},
            "c": "01JFCCCCCCCCCCCCCCCCCCCCCC",
            "lc": 1_797_500_050,
        },
    }})
}

fn cache() -> StateCache {
    let mut cache = StateCache::new();
    cache.apply(&snapshot()).expect("the snapshot");
    cache
}

fn raw(cache: &StateCache, entity: EntityId) -> &RawState {
    cache.get_raw(entity).expect("the entity is in the cache")
}

/// The one change of an event.
fn only(applied: Applied) -> Change {
    assert_eq!(applied.changes.len(), 1, "{applied:?}");
    assert_eq!(applied.skipped, [] as [EntityId; 0]);
    applied.changes.into_iter().next().expect("one change")
}

#[test]
fn the_snapshot_adds_every_entity() {
    let mut cache = StateCache::new();
    assert!(cache.is_empty());
    let applied = cache.apply(&snapshot()).expect("the snapshot");
    assert_eq!(applied.skipped, [] as [EntityId; 0]);
    let changes = applied.changes;

    assert_eq!(cache.len(), 3);
    assert!(!cache.is_empty());
    assert_eq!(changes.len(), 3);
    for change in &changes {
        assert!(change.is_addition());
        assert!(!change.is_removal());
        assert!(!change.state_changed());
        assert!(!change.attributes_changed());
        assert!(!change.only_attributes_changed());
        assert_eq!(change.old, None);
        assert_eq!(change.new.as_ref(), cache.get_raw(change.entity));
    }

    let porch = raw(&cache, PORCH);
    assert_eq!(porch.state, "on");
    assert_eq!(porch.attributes["brightness"], json!(200));
    assert_eq!(porch.friendly_name(), Some("Porch"));
    assert!(cache.contains(PORCH));
    assert!(!cache.contains(CELLAR_PUMP));
    assert!(cache.get_raw(CELLAR_PUMP).is_none());
}

#[test]
fn times_are_seconds_since_the_epoch_and_lu_defaults_to_lc() {
    let cache = cache();
    // No `lu`: last updated is last changed.
    let porch = raw(&cache, PORCH);
    assert_eq!(porch.last_changed, at(1_797_500_000, 250_000));
    assert_eq!(porch.last_updated, porch.last_changed);
    // Both given.
    let garage = raw(&cache, GARAGE);
    assert_eq!(garage.last_changed, at(1_797_400_000, 0));
    assert_eq!(garage.last_updated, at(1_797_500_100, 500_000));
    // A whole number of seconds is a number too.
    let attic = raw(&cache, ATTIC_TEMPERATURE);
    assert_eq!(attic.last_changed, at(1_797_500_050, 0));
}

#[test]
fn a_context_is_a_bare_id_or_an_object() {
    let cache = cache();
    let mut bare = Context::default();
    bare.id = Some("01JFAAAAAAAAAAAAAAAAAAAAAA".to_owned());
    assert_eq!(raw(&cache, PORCH).context, bare);

    let garage = &raw(&cache, GARAGE).context;
    assert_eq!(garage.id.as_deref(), Some("01JFBBBBBBBBBBBBBBBBBBBBBB"));
    assert_eq!(garage.parent_id, None);
    assert_eq!(garage.user_id.as_deref(), Some("user-of-the-garage"));
}

#[test]
fn a_later_addition_adds_or_replaces() {
    let mut cache = cache();
    let change = only(
        cache
            .apply(&json!({"a": {"switch.cellar_pump": {
                "s": "off", "a": {}, "c": "01JFDDDDDDDDDDDDDDDDDDDDDD", "lc": 1_797_500_200.0,
            }}}))
            .expect("an addition"),
    );
    assert_eq!(change.entity, CELLAR_PUMP);
    assert!(change.is_addition());
    assert_eq!(cache.len(), 4);
    assert_eq!(raw(&cache, CELLAR_PUMP).state, "off");

    // An addition for an entity that is there replaces it whole: no attribute is kept.
    let change = only(
        cache
            .apply(&json!({"a": {"light.porch": {
                "s": "off", "a": {"friendly_name": "Porch"}, "c": "01JFEEEEEEEEEEEEEEEEEEEEEE", "lc": 1_797_500_300.0,
            }}}))
            .expect("a replacement"),
    );
    assert!(!change.is_addition());
    assert!(change.state_changed());
    assert_eq!(change.old.expect("the old state").state, "on");
    assert_eq!(cache.len(), 4);
    assert!(!raw(&cache, PORCH).attributes.contains_key("brightness"));
}

#[test]
fn a_state_change_sets_both_times_and_keeps_the_attributes() {
    let mut cache = cache();
    let before = Arc::clone(cache.get_raw(GARAGE).expect("the garage light"));
    let change = only(
        cache
            .apply(&json!({"c": {"light.garage": {"+": {
                "s": "on", "lc": 1_797_500_400.125, "c": "01JFFFFFFFFFFFFFFFFFFFFFFF",
            }}}}))
            .expect("a change"),
    );

    assert_eq!(change.entity, GARAGE);
    assert!(change.state_changed());
    assert!(!change.attributes_changed());
    assert!(!change.only_attributes_changed());
    assert!(!change.is_addition());
    assert!(!change.is_removal());
    assert_eq!(change.old.as_ref(), Some(&before));

    let garage = raw(&cache, GARAGE);
    assert_eq!(change.new.as_deref(), Some(garage));
    assert_eq!(garage.state, "on");
    assert_eq!(garage.last_changed, at(1_797_500_400, 125_000));
    assert_eq!(garage.last_updated, garage.last_changed);
    assert_eq!(garage.friendly_name(), Some("Garage"));
    // A bare id replaces the id and keeps who it was.
    assert_eq!(
        garage.context.id.as_deref(),
        Some("01JFFFFFFFFFFFFFFFFFFFFFFF")
    );
    assert_eq!(
        garage.context.user_id.as_deref(),
        Some("user-of-the-garage")
    );
    // The typed views of a change.
    assert!(change.old_as::<LightState>().is_and(LightState::is_off));
    assert!(change.new_as::<LightState>().is_and(LightState::is_on));
}

#[test]
fn an_attribute_change_merges_and_only_moves_last_updated() {
    let mut cache = cache();
    let change = only(
        cache
            .apply(&json!({"c": {"light.porch": {"+": {
                "lu": 1_797_500_500.75,
                "c": {"id": "01JFGGGGGGGGGGGGGGGGGGGGGG", "user_id": "user-on-the-porch"},
                "a": {"brightness": 64, "effect": "candle"},
            }}}}))
            .expect("a change"),
    );

    assert!(!change.state_changed());
    assert!(change.attributes_changed());
    assert!(change.only_attributes_changed());

    let porch = raw(&cache, PORCH);
    assert_eq!(porch.state, "on");
    assert_eq!(porch.last_changed, at(1_797_500_000, 250_000));
    assert_eq!(porch.last_updated, at(1_797_500_500, 750_000));
    // Changed, added, and untouched attributes.
    assert_eq!(porch.attributes["brightness"], json!(64));
    assert_eq!(porch.attributes["effect"], json!("candle"));
    assert_eq!(porch.attributes["color_mode"], json!("brightness"));
    assert_eq!(porch.attributes.len(), 4);
    // An object sets the keys it has.
    assert_eq!(
        porch.context.id.as_deref(),
        Some("01JFGGGGGGGGGGGGGGGGGGGGGG")
    );
    assert_eq!(porch.context.user_id.as_deref(), Some("user-on-the-porch"));
    assert_eq!(porch.context.parent_id, None);
}

#[test]
fn a_context_object_in_a_change_can_clear_a_part() {
    let mut cache = cache();
    cache
        .apply(&json!({"c": {"light.garage": {"+": {
            "lu": 1_797_500_600.0,
            "c": {"id": "01JFHHHHHHHHHHHHHHHHHHHHHH", "parent_id": "01JFPARENTPARENTPARENTPARE", "user_id": null},
        }}}}))
        .expect("a change");
    let context = &raw(&cache, GARAGE).context;
    assert_eq!(context.id.as_deref(), Some("01JFHHHHHHHHHHHHHHHHHHHHHH"));
    assert_eq!(
        context.parent_id.as_deref(),
        Some("01JFPARENTPARENTPARENTPARE")
    );
    assert_eq!(context.user_id, None);
}

#[test]
fn removed_attributes_are_removed() {
    let mut cache = cache();
    let change = only(
        cache
            .apply(&json!({"c": {"light.porch": {
                "+": {"s": "off", "lc": 1_797_500_700.0, "c": "01JFJJJJJJJJJJJJJJJJJJJJJJ", "a": {"color_mode": null}},
                "-": {"a": ["brightness", "never_was_there"]},
            }}}))
            .expect("a change"),
    );
    assert!(change.state_changed());
    assert!(change.attributes_changed());
    assert!(!change.only_attributes_changed());

    let porch = raw(&cache, PORCH);
    assert!(!porch.attributes.contains_key("brightness"));
    assert_eq!(porch.attributes["color_mode"], Value::Null);
    assert_eq!(porch.friendly_name(), Some("Porch"));
    assert_eq!(porch.attributes.len(), 2);

    // Only removals: the `+` part may be absent.
    let change = only(
        cache
            .apply(&json!({"c": {"light.porch": {"-": {"a": ["color_mode"]}}}}))
            .expect("a change"),
    );
    assert!(change.only_attributes_changed());
    assert_eq!(raw(&cache, PORCH).attributes.len(), 1);
}

#[test]
fn a_change_without_a_difference_is_still_reported() {
    let mut cache = cache();
    let change = only(
        cache
            .apply(&json!({"c": {"sensor.attic_temperature": {"+": {"lu": 1_797_500_800.0}}}}))
            .expect("a change"),
    );
    assert!(!change.state_changed());
    assert!(!change.attributes_changed());
    assert!(!change.is_addition());
    assert!(!change.is_removal());
    assert_eq!(
        raw(&cache, ATTIC_TEMPERATURE).last_updated,
        at(1_797_500_800, 0)
    );
}

#[test]
fn removed_entities_are_removed() {
    let mut cache = cache();
    let changes = cache
        .apply(&json!({"r": ["light.garage", "switch.cellar_pump"]}))
        .expect("a removal");
    // The pump was never there: nothing to report for it.
    let change = only(changes);
    assert_eq!(change.entity, GARAGE);
    assert!(change.is_removal());
    assert!(!change.is_addition());
    assert!(!change.state_changed());
    assert_eq!(change.old.as_ref().expect("the old state").state, "off");
    assert_eq!(change.new, None);
    assert!(change.new_as::<TextState>().is_missing());

    assert_eq!(cache.len(), 2);
    assert!(cache.get_raw(GARAGE).is_none());
    assert!(cache.get(Light::new("light.garage")).is_missing());
}

#[test]
fn one_event_can_add_remove_and_change() {
    let mut cache = cache();
    let changes = cache
        .apply(&json!({
            "c": {
                "light.porch": {"+": {"s": "off", "lc": 1_797_500_900.0, "c": "01JFKKKKKKKKKKKKKKKKKKKKKK"}},
                // Added by this same event.
                "switch.cellar_pump": {"+": {"lu": 1_797_500_901.0, "a": {"icon": "mdi:pump"}}},
            },
            "r": ["light.garage"],
            "a": {"switch.cellar_pump": {"s": "on", "a": {}, "c": "01JFLLLLLLLLLLLLLLLLLLLLLL", "lc": 1_797_500_900.5}},
            "some_future_key": {"ignored": true},
        }))
        .expect("a mixed event")
        .changes;

    // Additions, then removals, then changes.
    let summary: Vec<(EntityId, bool, bool)> = changes
        .iter()
        .map(|change| (change.entity, change.old.is_some(), change.new.is_some()))
        .collect();
    assert_eq!(
        summary,
        [
            (CELLAR_PUMP, false, true),
            (GARAGE, true, false),
            (PORCH, true, true),
            (CELLAR_PUMP, true, true),
        ]
    );
    assert_eq!(cache.len(), 3);
    assert_eq!(raw(&cache, PORCH).state, "off");
    let pump = raw(&cache, CELLAR_PUMP);
    assert_eq!(pump.state, "on");
    assert_eq!(pump.attributes["icon"], json!("mdi:pump"));
    assert_eq!(pump.last_changed, at(1_797_500_900, 500_000));
    assert_eq!(pump.last_updated, at(1_797_500_901, 0));
    // The second step for the pump starts from the first.
    assert_eq!(changes[3].old, changes[0].new);
}

#[test]
fn unknown_keys_are_ignored_everywhere() {
    let mut cache = StateCache::new();
    cache
        .apply(&json!({
            "x": 1,
            "a": {"light.porch": {"s": "on", "a": {}, "c": {"id": "01JFMMMMMMMMMMMMMMMMMMMMMM", "origin": "LOCAL"}, "lc": 1.5, "lr": 2.5, "zz": []}},
        }))
        .expect("unknown keys in an addition");
    cache
        .apply(&json!({"c": {"light.porch": {"+": {"lu": 3.5, "zz": 1}, "-": {"a": [], "zz": 1}, "zz": 1}}}))
        .expect("unknown keys in a change");
    assert_eq!(raw(&cache, PORCH).last_updated, at(3, 500_000));
    // An empty event is fine too.
    assert_eq!(cache.apply(&json!({})), Ok(Applied::default()));
}

#[test]
fn optional_parts_of_an_addition_may_be_absent() {
    let mut cache = StateCache::new();
    cache
        .apply(&json!({"a": {"light.porch": {"s": "on", "lc": 10.0}}}))
        .expect("an addition with only a state and a time");
    let porch = raw(&cache, PORCH);
    assert!(porch.attributes.is_empty());
    assert_eq!(porch.context, Context::default());
}

#[test]
fn a_change_for_an_entity_the_cache_does_not_have_is_skipped() {
    let mut cache = cache();
    assert_eq!(cache.skipped_changes(), 0);

    // Home Assistant left the pump out of the snapshot and sends its changes all the same.
    let applied = cache
        .apply(&json!({"c": {
            "light.porch": {"+": {"s": "off", "lc": 1_797_501_000.0}},
            "switch.cellar_pump": {"+": {"s": "on", "lc": 1_797_501_000.0}},
        }}))
        .expect("an event with a change that cannot be applied");
    // The rest of the event is applied.
    assert_eq!(applied.changes.len(), 1);
    assert_eq!(applied.changes[0].entity, PORCH);
    assert_eq!(raw(&cache, PORCH).state, "off");
    // The pump is named, counted, and still missing.
    assert_eq!(applied.skipped, [CELLAR_PUMP]);
    assert_eq!(cache.skipped_changes(), 1);
    assert!(!cache.contains(CELLAR_PUMP));
    assert!(cache.get(Switch::new("switch.cellar_pump")).is_missing());
    assert_eq!(cache.len(), 3);

    // Again, and with content that makes no sense: it is not looked at.
    let applied = cache
        .apply(&json!({"c": {"switch.cellar_pump": "PRIVATE-VALUE", "valve.garden_sprinkler": 7}}))
        .expect("only changes that cannot be applied");
    assert_eq!(applied.changes, []);
    assert_eq!(applied.skipped.len(), 2);
    assert_eq!(cache.skipped_changes(), 3);

    // A removed entity is one the cache does not have.
    let applied = cache
        .apply(&json!({
            "r": ["light.garage"],
            "c": {"light.garage": {"+": {"s": "on", "lc": 1_797_501_001.0}}},
        }))
        .expect("a removal and a change of the same entity");
    assert_eq!(applied.changes.len(), 1);
    assert!(applied.changes[0].is_removal());
    assert_eq!(applied.skipped, [GARAGE]);
    assert_eq!(cache.skipped_changes(), 4);

    // Once the entity is added, its changes apply like any other.
    cache
        .apply(&json!({"a": {"switch.cellar_pump": {"s": "off", "lc": 1_797_501_002.0}}}))
        .expect("the addition");
    let change = only(
        cache
            .apply(&json!({"c": {"switch.cellar_pump": {"+": {"s": "on", "lc": 1_797_501_003.0}}}}))
            .expect("a change"),
    );
    assert!(change.state_changed());
    assert_eq!(cache.skipped_changes(), 4);
}

#[test]
fn a_malformed_event_counts_no_skipped_change() {
    let mut cache = cache();
    // An id that is not one is malformed, not skipped; so is a bad entry next to a
    // skipped one.
    for event in [
        json!({"c": {"switch.cellar_pump": {"+": {"s": "on"}}, "zzz Not An Id": {"+": {"s": "on"}}}}),
        json!({"c": {"binary_sensor.never_seen": {"+": {"s": "on"}}, "light.porch": {"+": {"s": 5}}}}),
    ] {
        cache.apply(&event).expect_err("a malformed event");
        assert_eq!(cache.skipped_changes(), 0);
        assert_eq!(raw(&cache, PORCH).state, "on");
    }
}

#[test]
fn a_new_last_changed_without_a_new_state_moves_both_times() {
    // Home Assistant sends `lc` without `s` when the state was written again with the same
    // value and a new time.
    let mut cache = cache();
    let change = only(
        cache
            .apply(&json!({"c": {"light.garage": {"+": {"lc": 1_797_501_100.5}}}}))
            .expect("a change"),
    );
    assert!(!change.state_changed());
    assert!(!change.attributes_changed());
    let garage = raw(&cache, GARAGE);
    assert_eq!(garage.state, "off");
    assert_eq!(garage.last_changed, at(1_797_501_100, 500_000));
    assert_eq!(garage.last_updated, garage.last_changed);
    assert_eq!(garage.friendly_name(), Some("Garage"));

    // With both, `lc` wins: last updated is never before last changed.
    cache
        .apply(
            &json!({"c": {"light.garage": {"+": {"lc": 1_797_501_200.0, "lu": 1_797_501_150.0}}}}),
        )
        .expect("a change");
    let garage = raw(&cache, GARAGE);
    assert_eq!(garage.last_changed, at(1_797_501_200, 0));
    assert_eq!(garage.last_updated, garage.last_changed);
}

#[test]
fn a_change_reads_as_a_typed_transition() {
    const PORCH_LIGHT: Light = Light::new("light.porch");
    const GARAGE_LIGHT: Light = Light::new("light.garage");
    let mut cache = cache();

    let gone = only(
        cache
            .apply(
                &json!({"c": {"light.porch": {"+": {"s": "unavailable", "lc": 1_797_501_300.0}}}}),
            )
            .expect("a change"),
    );
    let (before, now) = gone.transition(PORCH_LIGHT).expect("it is the porch light");
    assert!(before.is_and(LightState::is_on));
    assert!(now.is_unavailable());
    assert!(gone.transition(GARAGE_LIGHT).is_none());

    let back = only(
        cache
            .apply(&json!({"c": {"light.porch": {"+": {"s": "on", "lc": 1_797_501_301.0}}}}))
            .expect("a change"),
    );
    // "Came back, and is on", in one expression.
    assert!(
        back.transition(PORCH_LIGHT)
            .is_some_and(|(before, now)| before.is_unavailable() && now.is_and(LightState::is_on))
    );
    // The handle decides the type: the same change through another handle of that entity.
    let as_text = back.transition(PORCH).expect("the same entity");
    assert_eq!(as_text.1.value().map(TextState::state), Some("on"));

    // An addition comes from missing, a removal goes to it.
    let added = only(
        cache
            .apply(&json!({"a": {"switch.cellar_pump": {"s": "on", "lc": 1_797_501_302.0}}}))
            .expect("an addition"),
    );
    let (before, now) = added
        .transition(Switch::new("switch.cellar_pump"))
        .expect("the pump");
    assert!(before.is_missing() && now.is_and(crabode_runtime::state::OnOffState::is_on));
    let removed = only(
        cache
            .apply(&json!({"r": ["switch.cellar_pump"]}))
            .expect("a removal"),
    );
    let (before, now) = removed
        .transition(Switch::new("switch.cellar_pump"))
        .expect("the pump");
    assert!(before.has_value() && now.is_missing());
}

/// A condition written once, for any view of the states.
fn porch_lit_for_nobody(states: &impl StateView) -> bool {
    states
        .get(Light::new("light.porch"))
        .is_and(LightState::is_on)
        && !states
            .get(BinarySensor::new("binary_sensor.porch_motion"))
            .is_and(crabode_runtime::state::OnOffState::is_on)
}

#[test]
fn the_cache_is_a_state_view() {
    let mut cache = cache();
    assert!(porch_lit_for_nobody(&cache));
    cache
        .apply(&json!({"a": {"binary_sensor.porch_motion": {"s": "on", "lc": 1_797_501_400.0}}}))
        .expect("an addition");
    assert!(!porch_lit_for_nobody(&cache));

    // Through the trait, and as a trait object for the raw state.
    let view: &dyn StateView = &cache;
    assert_eq!(
        view.get_raw(PORCH).map(|porch| porch.state.as_str()),
        Some("on")
    );
    assert!(view.get_raw(CELLAR_PUMP).is_none());
    let reading: Reading<LightState> = StateView::get(&cache, Light::new("light.garage"));
    assert!(reading.is_and(LightState::is_off));
}

/// Text that must never show up in an error: every state, attribute and context value of
/// the malformed events below.
const SECRET: &str = "PRIVATE-VALUE";

fn assert_refused(event: Value, expected: CacheError) {
    let mut cache = cache();
    let before: Vec<(EntityId, Arc<RawState>)> = cache
        .iter()
        .map(|(entity, state)| (entity, Arc::clone(state)))
        .collect();

    let error = cache.apply(&event).expect_err("a malformed event");
    assert_eq!(error, expected, "{event}");
    let shown = format!("{error} / {error:?}");
    assert!(!shown.contains(SECRET), "the error quotes a value: {shown}");

    // Nothing of the event was applied, not even its well-formed parts.
    let after: Vec<(EntityId, Arc<RawState>)> = cache
        .iter()
        .map(|(entity, state)| (entity, Arc::clone(state)))
        .collect();
    assert_eq!(before, after, "{event}");
}

fn in_entity(entity: EntityId, problem: EntryProblem) -> CacheError {
    CacheError::Entity { entity, problem }
}

fn wrong(field: &'static str, expected: &'static str) -> EntryProblem {
    EntryProblem::WrongType { field, expected }
}

#[test]
fn malformed_events_are_refused_whole_and_quote_nothing() {
    let event = |part, expected| CacheError::Event { part, expected };

    // The event and its parts.
    assert_refused(json!(SECRET), event("event", "an object"));
    assert_refused(json!([{"a": {}}]), event("event", "an object"));
    assert_refused(json!({"a": [SECRET]}), event("a", "an object"));
    assert_refused(json!({"c": SECRET}), event("c", "an object"));
    assert_refused(
        json!({"r": {"light.porch": SECRET}}),
        event("r", "an array"),
    );
    assert_refused(
        json!({"r": ["light.porch", 7]}),
        event("r", "an array of strings"),
    );

    // Entity ids.
    assert_refused(
        json!({"a": {"PRIVATE-VALUE": {"s": "on", "lc": 1.0}}}),
        CacheError::EntityId {
            part: "a",
            problem: InvalidEntityId::InvalidCharacter,
        },
    );
    assert_refused(
        json!({"c": {"porch": {"+": {"s": SECRET}}}}),
        CacheError::EntityId {
            part: "c",
            problem: InvalidEntityId::NoDot,
        },
    );
    assert_refused(
        json!({"r": ["light.porch", "light."]}),
        CacheError::EntityId {
            part: "r",
            problem: InvalidEntityId::EmptyObjectId,
        },
    );
    assert_refused(
        json!({"a": {format!("sensor.{}", "x".repeat(300)): {"s": "on", "lc": 1.0}}}),
        CacheError::EntityId {
            part: "a",
            problem: InvalidEntityId::TooLong,
        },
    );

    // Additions. A well-formed entry before the bad one must not be applied either.
    let added = |bad: Value| json!({"a": {"light.aaa_first": {"s": SECRET, "lc": 1.0}, "switch.cellar_pump": bad}});
    assert_refused(
        added(json!(SECRET)),
        in_entity(CELLAR_PUMP, wrong("the entry", "an object")),
    );
    assert_refused(
        added(json!({"a": {"k": SECRET}, "lc": 1.0})),
        in_entity(CELLAR_PUMP, EntryProblem::Missing { field: "s" }),
    );
    assert_refused(
        added(json!({"s": SECRET})),
        in_entity(CELLAR_PUMP, EntryProblem::Missing { field: "lc" }),
    );
    assert_refused(
        added(json!({"s": 5, "lc": 1.0})),
        in_entity(CELLAR_PUMP, wrong("s", "a string")),
    );
    assert_refused(
        added(json!({"s": SECRET, "lc": SECRET})),
        in_entity(CELLAR_PUMP, wrong("lc", "a number")),
    );
    assert_refused(
        added(json!({"s": SECRET, "lc": 1.0, "lu": [SECRET]})),
        in_entity(CELLAR_PUMP, wrong("lu", "a number")),
    );
    assert_refused(
        added(json!({"s": SECRET, "lc": 1e300})),
        in_entity(CELLAR_PUMP, EntryProblem::InvalidTime { field: "lc" }),
    );
    assert_refused(
        added(json!({"s": SECRET, "lc": 1.0, "a": [SECRET]})),
        in_entity(CELLAR_PUMP, wrong("a", "an object")),
    );
    assert_refused(
        added(json!({"s": SECRET, "lc": 1.0, "c": 12})),
        in_entity(CELLAR_PUMP, wrong("c", "a string or an object of strings")),
    );
    assert_refused(
        added(json!({"s": SECRET, "lc": 1.0, "c": {"id": SECRET, "user_id": 12}})),
        in_entity(CELLAR_PUMP, wrong("c", "a string or an object of strings")),
    );

    // Changes. The garage light comes first and is well-formed.
    let changed = |bad: Value| json!({"c": {"light.garage": {"+": {"s": SECRET, "lc": 2.0}}, "light.porch": bad}});
    assert_refused(
        changed(json!([SECRET])),
        in_entity(PORCH, wrong("the entry", "an object")),
    );
    assert_refused(
        changed(json!({"+": SECRET})),
        in_entity(PORCH, wrong("+", "an object")),
    );
    assert_refused(
        changed(json!({"+": {"s": [SECRET]}})),
        in_entity(PORCH, wrong("+.s", "a string")),
    );
    assert_refused(
        changed(json!({"+": {"s": SECRET, "lc": SECRET}})),
        in_entity(PORCH, wrong("lc", "a number")),
    );
    assert_refused(
        changed(json!({"+": {"lu": -1e300}})),
        in_entity(PORCH, EntryProblem::InvalidTime { field: "lu" }),
    );
    assert_refused(
        changed(json!({"+": {"a": SECRET}})),
        in_entity(PORCH, wrong("+.a", "an object")),
    );
    assert_refused(
        changed(json!({"+": {"c": [SECRET]}})),
        in_entity(PORCH, wrong("+.c", "a string or an object of strings")),
    );
    assert_refused(
        changed(json!({"-": [SECRET]})),
        in_entity(PORCH, wrong("-", "an object")),
    );
    assert_refused(
        changed(json!({"-": {"a": SECRET}})),
        in_entity(PORCH, wrong("-.a", "an array")),
    );
    assert_refused(
        changed(json!({"-": {"a": ["brightness", 3]}})),
        in_entity(PORCH, wrong("-.a", "an array of strings")),
    );

    // A good addition and removal next to a bad change.
    assert_refused(
        json!({
            "a": {"switch.cellar_pump": {"s": SECRET, "lc": 1.0}},
            "r": ["light.garage"],
            "c": {"light.porch": {"+": {"lc": SECRET}}},
        }),
        in_entity(PORCH, wrong("lc", "a number")),
    );
}

#[test]
fn an_error_names_the_entity_and_the_problem() {
    let mut cache = cache();
    let error = cache
        .apply(&json!({"c": {"light.porch": {"+": {"a": 5}}}}))
        .expect_err("a malformed change");
    assert_eq!(
        error.to_string(),
        "subscribe_entities event, light.porch: `+.a` is not an object"
    );
    let error = cache
        .apply(&json!({"a": {"lightporch": {"s": "on", "lc": 1.0}}}))
        .expect_err("a malformed id");
    assert_eq!(
        error.to_string(),
        "an entity id in the `a` of a subscribe_entities event is malformed: \
         an entity id needs a `.` between the domain and the object id"
    );
}

#[test]
fn reads_go_through_typed_handles() {
    let cache = cache();
    assert!(
        cache
            .get(Light::new("light.porch"))
            .is_and(LightState::is_on)
    );
    assert!(cache.get(Light::new("light.cellar")).is_missing());
    let attic = cache.get(Sensor::<f64>::new("sensor.attic_temperature"));
    assert_eq!(attic.value().map(|attic| *attic.value()), Some(17.5));
    // A bare id reads as text.
    assert_eq!(
        cache.get(ATTIC_TEMPERATURE).value().map(TextState::state),
        Some("17.5")
    );
    // An id that is only text does not have to be interned to be looked up.
    let (entity, state) = cache
        .get_raw_by_str("light.garage")
        .expect("the garage light");
    assert_eq!(entity, GARAGE);
    assert_eq!(state.state, "off");
    assert!(cache.get_raw_by_str("light.cellar").is_none());
    assert!(cache.get_raw_by_str("not an id").is_none());
}

#[test]
fn iteration_is_ordered_and_can_be_by_domain() {
    let mut cache = cache();
    cache
        .apply(&json!({"a": {
            "light_strip.studio": {"s": "on", "lc": 1.0},
            "ligh.attic": {"s": "on", "lc": 1.0},
            "switch.cellar_pump": {"s": "off", "lc": 1.0},
        }}))
        .expect("additions");

    let all: Vec<&str> = cache.iter().map(|(entity, _)| entity.as_str()).collect();
    assert_eq!(
        all,
        [
            "ligh.attic",
            "light.garage",
            "light.porch",
            "light_strip.studio",
            "sensor.attic_temperature",
            "switch.cellar_pump",
        ]
    );
    assert_eq!(cache.len(), all.len());

    // Only the domain itself: not a domain that starts or ends the same.
    let lights: Vec<EntityId> = cache.domain("light").map(|(entity, _)| entity).collect();
    assert_eq!(lights, [GARAGE, PORCH]);
    assert_eq!(cache.domain("climate").count(), 0);
    assert_eq!(cache.domain("").count(), 0);

    let typed: Vec<(Light, bool)> = cache
        .entities::<Light>()
        .map(|(light, reading)| (light, reading.is_and(LightState::is_on)))
        .collect();
    assert_eq!(
        typed,
        [
            (Light::new("light.garage"), false),
            (Light::new("light.porch"), true)
        ]
    );
    assert_eq!(cache.entities::<Switch>().count(), 1);
    assert_eq!(cache.entities::<Sensor<f64>>().count(), 1);
}

/// `applyDiff` of home-assistant-js-websocket skips the keys of `-.a` also when it copies the
/// added ones: an attribute that is added and removed in one change is gone.
#[test]
fn an_attribute_that_is_added_and_removed_in_one_change_is_gone() {
    let mut cache = cache();
    let _ = cache
        .apply(&json!({"c": {"light.porch": {
            "+": {"a": {"color_mode": "hs", "brightness": 10}},
            "-": {"a": ["brightness"]},
        }}}))
        .expect("a change");
    let porch = raw(&cache, PORCH);
    assert!(!porch.attributes.contains_key("brightness"));
    assert_eq!(porch.attributes["color_mode"], "hs");
}

#[test]
fn a_last_updated_of_zero_in_an_added_state_is_absent_as_in_the_js_client() {
    let mut cache = StateCache::new();
    let _ = cache
        .apply(&json!({"a": {"light.porch": {
            "s": "on", "a": {}, "c": "01JFAAAAAAAAAAAAAAAAAAAAAA",
            "lc": 1_797_500_000.0, "lu": 0,
        }}}))
        .expect("a snapshot");
    let porch = raw(&cache, PORCH);
    assert_eq!(porch.last_changed, at(1_797_500_000, 0));
    assert_eq!(porch.last_updated, porch.last_changed);
}

#[test]
fn a_time_of_zero_in_a_change_does_not_move_the_times_as_in_the_js_client() {
    let mut cache = cache();
    let before = raw(&cache, GARAGE).clone();
    let _ = cache
        .apply(&json!({"c": {"light.garage": {"+": {"lc": 0, "lu": 0}}}}))
        .expect("a change");
    let garage = raw(&cache, GARAGE);
    assert_eq!(garage.last_changed, before.last_changed);
    assert_eq!(garage.last_updated, before.last_updated);
    // `lu` alone, with a `lc` of 0 beside it, is used.
    let _ = cache
        .apply(&json!({"c": {"light.garage": {"+": {"lc": 0, "lu": 1_797_600_000.0}}}}))
        .expect("a change");
    let garage = raw(&cache, GARAGE);
    assert_eq!(garage.last_changed, before.last_changed);
    assert_eq!(garage.last_updated, at(1_797_600_000, 0));
}
