//! How the generator grows with the size of the home. Ignored: it measures time, which a plain
//! `cargo test` must not depend on. Run it with
//! `cargo test -p crabode-codegen --release --test scale -- --ignored --nocapture`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crabode_codegen::generate::{Options, generate};
use crabode_codegen::schema::{
    Entity, EntityId, Field, ResponseKind, SCHEMA_VERSION, Selector, Service, Snapshot, StateKind,
};
use serde_json::json;

const DOMAINS: [&str; 20] = [
    "light",
    "switch",
    "sensor",
    "binary_sensor",
    "climate",
    "cover",
    "fan",
    "lock",
    "media_player",
    "number",
    "select",
    "button",
    "camera",
    "update",
    "vacuum",
    "valve",
    "water_heater",
    "weather",
    "siren",
    "humidifier",
];

/// A home with `entities` entities in `domains` domains and 40 areas, and `services` services in as many
/// domains. With `collide`, every id is cut to the same Rust name and has to be told apart.
fn home(entities: usize, services: usize, domains: usize, collide: bool) -> Snapshot {
    let mut snapshot = Snapshot {
        schema_version: SCHEMA_VERSION,
        ha_version: "2026.1.0".to_owned(),
        unit_system: BTreeMap::new(),
        floors: BTreeMap::new(),
        areas: BTreeMap::new(),
        labels: BTreeMap::new(),
        entities: BTreeMap::new(),
        services: BTreeMap::new(),
    };
    for area in 0..40 {
        snapshot.areas.insert(
            format!("room_{area}"),
            crabode_codegen::schema::Area {
                name: format!("Room {area}"),
                floor_id: None,
            },
        );
    }
    for index in 0..entities {
        let domain = DOMAINS[index % domains];
        let entity = Entity {
            name: Some(format!("Device {index}")),
            area_id: Some(format!("room_{}", index % 40)),
            state_kind: (domain == "sensor").then_some(StateKind::Numeric),
            ..Entity::default()
        };
        // A name is cut at 80 characters: these all start with the same 80.
        let id = if collide {
            format!("{domain}.{}_{index}", "a".repeat(90))
        } else {
            format!("{domain}.device_{index}")
        };
        snapshot
            .entities
            .insert(EntityId::new(&id).unwrap(), entity);
    }
    for index in 0..services {
        let domain = DOMAINS[index % domains];
        let field = |kind: &str, config: serde_json::Value| Field {
            section: None,
            name: None,
            description: Some("A field.".to_owned()),
            required: false,
            advanced: false,
            default: None,
            selector: Some(Selector {
                kind: kind.to_owned(),
                config,
            }),
            filter: None,
        };
        let service = Service {
            name: Some(format!("Service {index}")),
            description: Some("Does something.".to_owned()),
            target: Some(json!({"entity": [{"domain": [domain]}]})),
            response: ResponseKind::None,
            fields: [
                (
                    "level".to_owned(),
                    field("number", json!({"min": 0, "max": 100})),
                ),
                ("label".to_owned(), field("text", json!({}))),
                (
                    "mode".to_owned(),
                    field(
                        "select",
                        json!({"options": ["a", "b", "c", "d"], "multiple": false}),
                    ),
                ),
            ]
            .into(),
        };
        snapshot
            .services
            .entry(domain.to_owned())
            .or_default()
            .insert(format!("action_{index}"), service);
    }
    snapshot
}

fn time<T>(work: impl FnOnce() -> T) -> (T, Duration) {
    let start = Instant::now();
    let result = work();
    (result, start.elapsed())
}

#[test]
#[ignore = "measures time"]
fn the_generator_grows_in_line_with_the_size_of_the_home() {
    for (what, domains, collide) in [
        ("20 domains", 20, false),
        ("one domain", 1, false),
        ("one domain, names that collide", 1, true),
    ] {
        eprintln!("{what}");
        let mut last: Option<Duration> = None;
        for (entities, services) in [(1_000, 100), (2_000, 200), (4_000, 400), (8_000, 800)] {
            let snapshot = home(entities, services, domains, collide);
            let (generated, took) = time(|| generate(&snapshot, &Options::default()).unwrap());
            let bytes: usize = generated.files.values().map(String::len).sum();
            let (json, to_json) = time(|| snapshot.to_json_string());
            let (_, from_json) = time(|| Snapshot::from_json_str(&json).unwrap());
            let (summary, summarised) = time(|| snapshot.summary());
            eprintln!(
                "{entities:>5} entities {services:>4} services: generate {took:>9.2?} ({} KiB of Rust, \
                 {} notes), to_json {to_json:.2?}, from_json {from_json:.2?}, summary \
                 {summarised:.2?} ({} bytes)",
                bytes / 1024,
                generated.notes.len(),
                summary.len()
            );
            if let Some(last) = last {
                let growth = took.as_secs_f64() / last.as_secs_f64();
                eprintln!("    twice the size took {growth:.1}x as long");
            }
            last = Some(took);
        }
    }
}
