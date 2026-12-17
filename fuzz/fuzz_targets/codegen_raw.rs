#![no_main]

use crabode_codegen::generate::{Options, generate};
use crabode_codegen::{RawDump, Snapshot};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

fuzz_target!(|input: &[u8]| {
    let mut values = input
        .split(|byte| *byte == b'\n')
        .map(|line| serde_json::from_slice::<Value>(line).unwrap_or(Value::Null));
    let mut next = || values.next().unwrap_or(Value::Null);
    let raw = RawDump {
        config: next(),
        states: next(),
        services: next(),
        entity_registry: next(),
        device_registry: next(),
        area_registry: next(),
        floor_registry: next(),
        label_registry: next(),
        service_translations: Some(next()).filter(|value| !value.is_null()),
    };
    let Ok((snapshot, warnings)) = Snapshot::from_raw(&raw) else {
        return;
    };
    for warning in &warnings {
        drop(warning.to_string());
    }
    let text = snapshot.to_json_string();
    let again = Snapshot::from_json_str(&text).expect("a snapshot reads what it wrote");
    assert_eq!(again, snapshot);
    assert_eq!(again.to_json_string(), text);
    drop(generate(&snapshot, &Options::default()));
});
