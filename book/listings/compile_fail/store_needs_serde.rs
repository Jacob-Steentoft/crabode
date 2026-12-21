use crabode::Store;

let store = Store::in_memory();

// ANCHOR: store_needs_serde
struct Visit {
    count: u32,
}

let saved = store.set("visit", &Visit { count: 1 });
// ANCHOR_END: store_needs_serde
