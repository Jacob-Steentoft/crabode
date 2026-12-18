# crabode-codegen

Turns one Home Assistant into typed Rust: a constant per entity (grouped by domain and by area), a type per
service, and the services as methods of the handles, so `light::PORCH.turn_on().brightness_pct(50)` is checked
by the compiler and a misspelled entity or a wrong service field does not build.

This is a tool, not a dependency: install the command, and depend on [`crabode`](https://github.com/Jacob-Steentoft/crabode)
for the code it writes. The generated code names `::crabode`; a program that depends on `crabode-runtime` and
not on `crabode` generates with `--runtime-crate ::crabode_runtime`. The repository is private for now, so
`--git` needs access to it.

```text
# Until it is published; after that: cargo install crabode-codegen
cargo install --git https://github.com/Jacob-Steentoft/crabode crabode-codegen

# Ask a running Home Assistant for its schema (read-only; no states are stored) and commit the file.
HA_URL=http://homeassistant.local:8123 HA_TOKEN=... crabode-codegen fetch --out snapshot.json

# Write the Rust. No Home Assistant is needed, and the same snapshot always gives the same bytes.
crabode-codegen generate --snapshot snapshot.json --out-dir src/generated
```

The library does the same from Rust, in two steps: a `Snapshot` of the schema, and
`generate::generate` from it:

```rust
use std::collections::BTreeMap;

use crabode_codegen::generate::{Options, generate};
use crabode_codegen::schema::{Entity, EntityId, SCHEMA_VERSION, Snapshot};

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
snapshot
    .entities
    .insert(EntityId::new("light.porch").unwrap(), Entity::default());

let generated = generate(&snapshot, &Options::default())?;
let entities = &generated.files["entities.rs"];
assert!(entities.contains("pub const PORCH: Light = Light::new(\"light.porch\");"));
assert!(entities.contains("use ::crabode::entity::Light;"));
# Ok::<(), crabode_codegen::generate::GenerateError>(())
```

## Cargo features

| Feature | On by default | What it adds |
|---|---|---|
| `cli` | yes | The `crabode-codegen` command (needs `clap`). Without it the crate is a library only. |
| `fetch` | yes | `fetch::fetch_raw` and, with `cli`, the `fetch` subcommand. Without it the crate is the snapshot model and the generator, without tokio or the WebSocket client. |
| `rustls` | no | `https://` and `wss://` addresses for `fetch`. |
