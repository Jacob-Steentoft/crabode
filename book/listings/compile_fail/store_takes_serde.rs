use crabode::Store;
use serde::Serialize;

let store = Store::in_memory();

// ANCHOR: store_takes_serde
#[derive(Serialize)]
struct Visit {
    count: u32,
}

let saved = store.set("visit", &Visit { count: 1 });
// ANCHOR_END: store_takes_serde
