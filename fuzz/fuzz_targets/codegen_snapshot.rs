#![no_main]

use crabode_codegen::Snapshot;
use crabode_codegen::generate::{Options, generate};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    let Ok(snapshot) = Snapshot::from_json_str(text) else {
        return;
    };
    let written = snapshot.to_json_string();
    let again = Snapshot::from_json_str(&written).expect("a snapshot reads what it wrote");
    assert_eq!(again, snapshot);
    let mut merged = snapshot.clone();
    merged.merge_previous(&snapshot);
    drop(generate(&snapshot, &Options::default()));
});
