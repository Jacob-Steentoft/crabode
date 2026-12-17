#![no_main]

use std::sync::Arc;

use crabode_fuzz::read_everywhere;
use crabode_runtime::{RawState, StateCache};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

fn contents(cache: &StateCache) -> Vec<(String, Arc<RawState>)> {
    cache
        .iter()
        .map(|(id, raw)| (id.to_string(), Arc::clone(raw)))
        .collect()
}

fuzz_target!(|input: &[u8]| {
    let mut cache = StateCache::new();
    for line in input.split(|byte| *byte == b'\n') {
        let Ok(event) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let before = contents(&cache);
        let skipped = cache.skipped_changes();
        match cache.apply(&event) {
            Ok(applied) => {
                for change in &applied.changes {
                    drop((
                        change.is_addition(),
                        change.is_removal(),
                        change.state_changed(),
                    ));
                    drop((
                        change.attributes_changed(),
                        change.only_attributes_changed(),
                    ));
                }
            }
            Err(error) => {
                drop(error.to_string());
                assert_eq!(contents(&cache), before);
                assert_eq!(cache.skipped_changes(), skipped);
            }
        }
        assert_eq!(cache.len(), cache.iter().count());
    }
    for (_, raw) in cache.iter() {
        read_everywhere(raw);
    }
});
