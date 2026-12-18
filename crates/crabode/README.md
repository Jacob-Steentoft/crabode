# crabode

Write Home Assistant automations in Rust. This is the crate most programs depend on: one
dependency and one import give you the runtime, and the generated code, the examples and the
tests all name this crate.

- **Typed**: `crabode-codegen` reads your Home Assistant's entities, areas and services and writes
  Rust for them, so a misspelled entity or a wrong service field is a compile error.
- **Live**: the runtime keeps a local copy of all states, waits for conditions ("off for at least
  two minutes"), calls services, and starts the automations again when Home Assistant reconnects.
- **Testable**: `crabode-testkit` runs an automation on a paused clock against a fake Home
  Assistant, so a test of "off after two minutes" takes no time and needs no server.

```rust,no_run
use crabode::prelude::*;

// Written by hand here; a real project generates one constant per entity.
const PORCH: Light = Light::new("light.porch");
const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");

async fn porch_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(PORCH_MOTION.on()).await;
        ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await?;
        ha.wait_until(PORCH_MOTION.off())
            .for_at_least(Duration::from_secs(120))
            .await;
        ha.call(&ServiceCall::new("light", "turn_off").target(PORCH)).await?;
    }
}

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    Runtime::builder()
        .connect_to("http://homeassistant.local:8123", "a long-lived access token")
        .automation("porch_light", porch_light)
        .dry_run(true)
        .build()?
        .run()
        .await?;
    Ok(())
}
```

Start with [Getting started](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/getting-started.md):
it goes from an empty project to a tested automation that runs in dry-run mode.

crabode follows Home Assistant's official APIs and supports a year of its monthly releases, tested in CI
against the oldest and the newest: see [Goals](https://github.com/Jacob-Steentoft/crabode#goals).

## What is in it

`crabode` re-exports `crabode-runtime`, so its modules are here under the same names
(`crabode::entity`, `crabode::service`, `crabode::condition`, `crabode::runtime`, …), and adds:

- `crabode::prelude`: what nearly every automation needs. `use crabode::prelude::*;`
- `crabode::client`: `crabode-client`, the WebSocket client the runtime is built on.
- `crabode::mqtt` (feature `mqtt`): `crabode-mqtt`, for entities that the program owns.
- `crabode::AutomationResult`: `Result<(), BoxError>`, what an automation returns (defined in `crabode-runtime`, re-exported here).
- `crabode::env`: where Home Assistant is, from `SUPERVISOR_TOKEN` or `HASS_SERVER` and `HASS_TOKEN` (see `RuntimeBuilder::connect_from_env`).

## Cargo features

None is on by default.

- `mqtt`: `Ha::mqtt`, `RuntimeBuilder::mqtt` and `crabode::mqtt`: entities of the program's own
  (selects, sensors, switches, thermostats, …) over MQTT discovery.
- `testing`: `crabode::testing::FakeHa`, a fake Home Assistant. Tests of automations use
  `crabode-testkit`, which builds on it.
- `rustls`: `https://` and `wss://` addresses, and MQTT over TLS (`crabode::mqtt::Tls`).

## The other crates

| Crate | Use it for |
|---|---|
| `crabode-codegen` | The `crabode-codegen` command: `fetch` a snapshot of your Home Assistant, `generate` Rust from it. Install it, do not depend on it. |
| `crabode-testkit` | A dev-dependency: scenarios, time that moves only when the test says so, exact expectations on service calls. |
| `crabode-runtime`, `crabode-client`, `crabode-mqtt` | The parts of this crate. Depend on one of them only if you need just that part. |

Design notes: [docs/design.md](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/design.md).
Licensed under either of MIT or Apache-2.0, at your option.
