#![no_main]

use std::sync::Arc;

use crabode_fuzz::read_everywhere;
use crabode_runtime::RawState;
use libfuzzer_sys::fuzz_target;
use serde_json::{Map, Value};

fuzz_target!(|input: &[u8]| {
    let Some(newline) = input.iter().position(|byte| *byte == b'\n') else {
        return;
    };
    let (state, attributes) = input.split_at(newline);
    let Ok(Value::Object(attributes)) = serde_json::from_slice::<Value>(&attributes[1..]) else {
        return;
    };
    let mut raw = RawState::new(String::from_utf8_lossy(state));
    raw.attributes = Map::from_iter(attributes);
    read_everywhere(&Arc::new(raw));
});
