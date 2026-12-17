# crabode-runtime

The runtime for Home Assistant automations written as async tasks: a local copy of all states, typed
entity handles, conditions and waits ("off for at least two minutes"), service calls with a dry-run mode
and a rate limit, the wall clock in Home Assistant's time zone, a small persistent store, and a
supervisor that restarts an automation that fails and starts them all again when Home Assistant
reconnects.

Most programs want [`crabode`](https://github.com/Jacob-Steentoft/crabode) instead: it re-exports this crate under
the same module names, adds a `prelude`, and is the crate that the generated code names. Depend on this
crate directly only to keep the dependency to the runtime alone, and then generate with
`--runtime-crate ::crabode_runtime`.

```rust
use crabode_runtime::StateCache;
use crabode_runtime::entity::Light;
use serde_json::json;

const PORCH: Light = Light::new("light.porch");

// The first event of `subscribe_entities` is the full snapshot; a running program gets it from Home Assistant.
let mut cache = StateCache::new();
cache.apply(&json!({"a": {"light.porch": {
    "s": "on",
    "a": {"brightness": 128},
    "c": "01JF0000000000000000000000",
    "lc": 1797500000.25,
}}}))?;

// A condition is a question about the states, and what a wait is given.
assert!(PORCH.on().holds(&cache));
assert!(!PORCH.off().holds(&cache));
# Ok::<(), crabode_runtime::cache::CacheError>(())
```

Cargo features, none on by default: `mqtt` (`Ha::mqtt`, the program's own entities) and `testing`
(`FakeHa`, a fake Home Assistant for tests on Tokio's paused clock).
