# Design

Status: agreed starting design, December 2026. Nothing here is implemented until the README says so.

## Goal

Write Home Assistant automations as ordinary async Rust, with the compiler catching a renamed entity or a wrong
service field. Two parts: a **code generator** that turns one Home Assistant instance into typed Rust, and a
**runtime** that the automations run on.

```rust
async fn porch_light(ha: Ha) -> Result<()> {
    loop {
        ha.wait_until(binary_sensor::PORCH_MOTION.on()).await;
        ha.turn_on(light::PORCH).await?;
        ha.wait_until(binary_sensor::PORCH_MOTION.off())
            .for_at_least(Duration::from_secs(120))
            .await;
        ha.turn_off(light::PORCH).await?;
    }
}
```

## Crates

| Crate | Contents |
|---|---|
| `ha-client` | The WebSocket protocol and nothing else: connect, authenticate, `call(type, json) -> Value`, `subscribe(type, json) -> stream`, coalesced frames, ping, typed errors. No reconnect policy. |
| `ha-runtime` | Generations and supervisor, state cache, entity handles and per-domain state types, conditions and waits, timers, typed service calls, dry-run mode, a small persistent store. Feature `testing`: a fake Home Assistant with virtual time. |
| `ha-codegen` | Library and CLI. `fetch` writes a schema snapshot (JSON); `generate` turns a snapshot into Rust. |
| `ha-mqtt` (later) | Entities owned by the Rust program through MQTT discovery: declare, set state, receive commands as a stream. |

## Client

- One task owns the socket. Commands get increasing ids; replies are matched by id.
- `call` returns the `result` as `serde_json::Value`, or an error. Errors say whether the command was **not sent**,
  was sent with the **outcome unknown** (the connection died before the reply), or was **refused** by Home
  Assistant (code and message). Nothing is retried.
- `subscribe` returns a stream of event payloads; dropping it unsubscribes. When the connection ends, every stream
  ends and every pending call fails.
- The client asks for `coalesce_messages` and accepts both a single message and an array of messages per frame.
- The client never reconnects. Reconnecting is the runtime's job, because it changes what automations may assume.

## Runtime

**Generations.** A generation is the lifetime of one connection: connect, authenticate, wait until Home
Assistant reports `RUNNING`, `subscribe_entities` (full snapshot, then diffs with no gap), then start every
registered automation from its factory function. On any connection loss (a short drop or a Home Assistant
restart) every automation task, wait and timer is cancelled; the runtime reconnects with backoff and starts a new
generation. There is one rule for every case. Automations are therefore registered as functions that can be
called again, not as futures.

**Conditions are levels.** `wait_until(cond)` returns at once if the condition already holds. Automations are
written against the current state, so a new generation re-evaluates the world instead of replaying events.
Actions should be safe to repeat (turning off a light that is off). Actions that are not (a notification) need a
persisted marker or a cooldown. This is the guarantee behind "no double-firing after a reconnect".

**Changes are edges, and only live ones.** `ha.changes(entities)` is a stream of `Change { entity, from, to }`
for changes observed during this generation. The first snapshot never produces a change.

**Not loaded is not unavailable.** At startup Home Assistant shows entities it has only restored from its
registry as `unavailable` with the attribute `restored: true`, until their integration loads. The cache keeps
these as *not loaded*: neither on, off nor unavailable, and every condition on them is false. Together with
waiting for `RUNNING`, a restart of Home Assistant does not look like devices dropping off.

**Waits are futures.** `.for_at_least(duration)`, `any(..)` / `all(..)`, attribute and numeric conditions,
`sleep`, time-of-day waits in Home Assistant's time zone, sun times from `sun.sun`. Dropping a wait cancels it.
A hold in progress does not survive a reconnect: it starts over in the next generation.

**Run modes** come from ordinary async code: a loop handles one thing at a time; "restart on a new trigger" is a
`select!` over the next change; "in parallel" is a scoped `ha.spawn`, cancelled with the generation. A
`cooldown(duration)` helper ignores repeats.

**Service calls.** Typed builders generated from Home Assistant's own descriptions; targets by entity, area,
device or label; errors are returned to the automation and never retried silently; response data when the
service has any. The context id of each call is remembered, so an automation can tell its own changes from
someone else's.

**Dry-run mode.** Service calls are logged instead of sent, so an automation can run next to the one it replaces.

**Persistent store.** A small file-backed, typed key-value store for the little state that must survive a
restart of the program.

**Supervisor.** An automation that returns an error or panics is logged and restarted with backoff; the others
keep running. Structured logs through `tracing`. Clean shutdown on SIGTERM / Ctrl-C.

**Escape hatches.** Raw `call` and `subscribe`, `subscribe_trigger` (any Home Assistant trigger; needs an admin
token), `render_template`.

## Generator

**Two steps.** `fetch` reads the states, the entity, device, area, floor and label registries, `get_services`
and the English service translations (`frontend/get_translations`, category `services`: Home Assistant sends
the names and descriptions of most services there and not with `get_services`), and writes a snapshot file.
`generate` reads only that file: it is offline and deterministic (sorted, stable formatting), so a diff of the
generated file shows exactly what changed in Home Assistant. Both files are meant to be committed next to the
automations; builds need neither Home Assistant nor a token. A fetch while Home Assistant is still starting is
refused: entities whose integration has not loaded yet have no states.

**The snapshot holds schema, never live values.** Entity ids, names, areas, device classes, units, supported
features and the *keys* of attributes with the JSON type of their value. State values and attribute values
(which can contain locations, network names and the like) are never written, with one exception: attributes
that describe what an entity accepts, such as option lists, min/max/step and supported modes. These are a
fixed table **by domain** (`CAPABILITY_ATTRIBUTES` in `ha-codegen`), because the same name means different
things elsewhere: `mode` is how a `number` is entered and what a `humidifier` is doing right now. Further:

- The state is not looked at. Whether an entity's state is a number, a time or text is derived from its
  domain, device class, unit and state class.
- Attribute keys are kept only when they are plain identifiers (`[a-z][a-z0-9_]*`). Some integrations use
  dates, names or addresses as keys.
- Devices are not stored. An entity keeps the id of its device, and the area of the device is resolved onto
  the entity.
- Service descriptions are kept: names, descriptions, defaults, selectors, targets and filters, including the
  texts a user wrote for their own scripts. Examples of field values are not.
- Everything is sorted by key, the fields of a service too.

**A snapshot is merged with the one before it.** What an entity reports depends on the moment: a light that is
off has no brightness, an unavailable device has almost nothing, an integration that failed to load has no
state at all. So that the committed file does not flap, a new snapshot is merged with the previous one
(`--previous`, by default the file that is about to be overwritten; `--fresh` starts over). For an entity that
is in both with the same integration: attribute keys are the union; a known type is not replaced by `null`, and
two different types become `mixed`; a capability that is missing now is kept; an option list with the same
values keeps its order; an entity without a state keeps what its state said last time. An entity that no longer
exists is gone. The merge depends only on the two snapshots.

**Output.** A folder of modules that belongs to the generator, mounted with `mod generated;` anywhere in a
crate (paths inside it are relative, and the runtime is named `::ha_runtime` unless `--runtime-crate` says
otherwise). Entities, areas, floors and labels are implemented; services are the next step.

```rust
// entities.rs
pub mod light {
    use ::ha_runtime::entity::Light;

    /// Porch · `light.porch` · area: Porch
    pub const PORCH: Light = Light::new("light.porch");

    /// Every entity of the `light` domain, in the order of this file.
    pub const ALL: &[Light] = &[PORCH];
}
pub mod sensor {
    /// Attic temperature · `sensor.attic_temperature` · area: Attic · temperature, °C
    pub const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");
    pub const ALL: &[EntityId] = &[ATTIC_TEMPERATURE.id()];
}

// areas.rs
/// Porch · area `porch` · floor: Street level
pub mod porch {
    pub const AREA: AreaId = AreaId::new("porch");
    pub const NAME: &str = "Porch";
    pub mod light {
        pub use super::super::super::entities::light::PORCH;
        pub const ALL: &[Light] = &[PORCH];
    }
}

// floors.rs, labels.rs (when the home has any)
pub const STREET_LEVEL: FloorId = FloorId::new("street_level");

// services.rs (not implemented yet)
pub mod light {
    /// color_temp_kelvin: 2000–6500 K · transition: 0–300 s
    pub struct TurnOn { /* one Option<T> per field */ }
    pub enum Flash { Long, Short }
}
```

- `mod.rs` declares the modules, marks them `#[rustfmt::skip]` and excuses generated code from the lints of
  the crate it is mounted in. Only `mod.rs` names the Home Assistant version, so an update of Home Assistant
  alone changes one small file. No file has a time or a path in it.
- `generate` writes a file only when its content changed (a file that differs only by `\r\n` line ends counts
  as unchanged; `text eol=lf` in `.gitattributes` keeps the bytes the same everywhere), removes generated files
  it no longer produces, and refuses a folder that holds anything it did not write. A generated file is a
  `.rs` file that starts with the generator's header, whatever its name. `--check` writes nothing and fails
  when a file would change.
- The lints `mod.rs` allows are the ones generated code can set off: `dead_code`, `unreachable_pub`,
  `non_snake_case`, `clippy::module_inception`, `clippy::used_underscore_items`, `clippy::doc_markdown` and
  `rustdoc::bare_urls`. An `allow` cannot override a `forbid` in the user's crate.
- The layout comes from one exact version of `prettyplease`: a new version of the generator may reflow the
  files.
- Handle types (`Light`, `Switch`, `Climate`, `MediaPlayer`, `Sensor`, `BinarySensor`, `Select`, …) with typed
  state and attributes are hand-written in the runtime for the common domains. Every other domain gets the
  generic `GenericEntity` handle. Entities and services are generated.
- A sensor is a `Sensor<f64>` when the snapshot says its state is a number, a `Sensor<Timestamp>` with the
  device class `timestamp`, and a `Sensor<String>` otherwise. Because sensors are of several types, the `ALL`
  of a `sensor` module is a list of entity ids, always, so that its type does not change when a sensor is
  added.
- An entity belongs to an area module through its own area or its device's. Entities without an area are only
  under `entities`.
- Selectors to Rust: `number` → `f64` or an integer, range in the doc comment; `boolean` → `bool`; `select` → a
  generated enum (`String` when custom values are allowed); `text`, `template` → `String`; `entity`, `target` →
  typed handles; `duration`, `time`, `date` → time types; `color_rgb`, `color_temp` → small value types;
  `object` and selectors the generator does not know → `serde_json::Value`. Services of custom integrations go
  through the same path.
- Names: a constant is the object id in upper case (`sensor.cellar__humidity` is `CELLAR__HUMIDITY`, so two
  ids are never one name). A leading digit gets `_` in front; an entity called `all` becomes `ALL_`, because
  `ALL` is the list of its module; a module named like a Rust keyword is a raw identifier (`areas::r#box`);
  characters that cannot be in a name become `_`; a name longer than 80 characters is cut off; names that are
  then the same get `_2`, `_3`, …, and an id that needed no change always keeps its plain name. Every such change is reported. Disabled entities are
  skipped, hidden ones are kept (and say so in their doc comment).
- Friendly names are free text. In a doc comment they are put on one line with Markdown escaped; the code is
  built as tokens, so a name cannot end a comment or a string.
- An entity that disappears from Home Assistant disappears from the next `generate`; the build then fails at
  every place that used it.

## Testing

- `ha-client` is tested against a real WebSocket server running inside the test.
- `ha-runtime`'s `testing` feature provides `FakeHa`, which speaks the same protocol over an in-memory
  connection, so an automation under test runs through the real code path: `set_state`, `expect_call`,
  `drop_connection`, `restart`, on tokio's paused clock so "for two minutes" takes no time.
- The generator is tested with a fictional fixture home and snapshot tests; the generated fixture code must
  compile.

## Rules for this repository

- Nothing about any real home: no real entity ids, addresses, names or tokens, in code, tests, fixtures, docs or
  commit messages. Fixtures describe a fictional home.
- Few, well-known dependencies. `cargo deny check` and `cargo audit` must pass.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test --workspace` must pass on
  every commit.

## Credits

The generation model (cancel everything on connection loss, start fresh) and the split between "not sent" and
"outcome unknown" follow ideas described by the `hauto` project (MIT). No code is copied from it.
