//! `EntityId::parse` keeps what it parses for the life of the program, so it has limits.
//! This file is its own test program, with one test: the table of kept ids is global.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crabode_runtime::StateCache;
use crabode_runtime::entity::{EntityId, InvalidEntityId};
use serde_json::json;

#[test]
fn the_ids_kept_are_bounded_and_the_feed_goes_on() {
    let longest = format!("sensor.{}", "a".repeat(255 - "sensor.".len()));
    assert_eq!(longest.len(), 255);
    assert_eq!(EntityId::parse(&longest).unwrap().as_str(), longest);
    let too_long = format!("sensor.{}", "a".repeat(255 - "sensor.".len() + 1));
    assert_eq!(
        EntityId::parse(&too_long).unwrap_err(),
        InvalidEntityId::TooLong
    );
    assert_eq!(
        EntityId::parse(&format!("sensor.{}", "a".repeat(1 << 20))).unwrap_err(),
        InvalidEntityId::TooLong
    );

    let mut cache = StateCache::new();
    cache
        .apply(&json!({"a": {"light.porch": {"s": "on", "lc": 1.0}}}))
        .unwrap();
    let known = EntityId::parse("light.known_before_the_flood").unwrap();

    let mut refused_at = None;
    for n in 0..300_000_u32 {
        match EntityId::parse(&format!("sensor.flood_{n}")) {
            Ok(id) => assert_eq!(id.as_str(), format!("sensor.flood_{n}")),
            Err(error) => {
                assert_eq!(error, InvalidEntityId::TooMany);
                refused_at = Some(n);
                break;
            }
        }
    }
    let refused_at = refused_at.expect("a new id is refused at some point");
    assert!(refused_at > 100_000, "refused after only {refused_at}");
    assert_eq!(
        EntityId::parse("light.known_before_the_flood").unwrap(),
        known
    );
    assert_eq!(
        EntityId::parse("sensor.flood_0").unwrap().as_str(),
        "sensor.flood_0"
    );

    let applied = cache
        .apply(&json!({
            "a": {"sensor.never_seen_before": {"s": "1", "lc": 2.0}},
            "c": {
                "light.porch": {"+": {"s": "off", "lu": 3.0}},
                "sensor.also_never_seen": {"+": {"s": "2"}}
            },
            "r": ["sensor.and_never_seen"]
        }))
        .expect("an id that is not kept does not make the event malformed");
    assert_eq!(applied.changes.len(), 1);
    assert_eq!(cache.skipped_changes(), 3);
    assert_eq!(
        cache
            .get_raw(EntityId::parse("light.porch").unwrap())
            .unwrap()
            .state,
        "off"
    );
    assert_eq!(cache.len(), 1);
}
