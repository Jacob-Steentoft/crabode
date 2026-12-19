# crabode

Write your Home Assistant automations as a Rust program: checked by the compiler against your own
home, and run next to Home Assistant as a service, a container or a Home Assistant app. This is the
crate a program depends on: the runtime, a prelude, and the other parts behind features.

- **Typed**: [`crabode-codegen`] reads your Home Assistant's entities, areas and services and writes
  Rust for them, so a misspelled entity or a wrong service field is a compile error.
- **Live**: the runtime keeps a local copy of all states, waits for conditions ("off for at least
  two minutes"), calls services, and starts the automations again when Home Assistant reconnects.
- **Testable**: the test kit, [`crabode::testkit`] (feature `testing`), runs an automation on a
  paused clock against a fake Home Assistant, so a test of "off after two minutes" takes no time
  and needs no real Home Assistant.

```rust
use crabode::prelude::*;
use crabode::testkit::{Scenario, off, on};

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

// In a program: `Runtime::builder().connect_from_env()?.automation("porch_light", porch_light).build()?.run().await?`
#[tokio::main(flavor = "current_thread", start_paused = true)]
async fn main() {
    let run = Scenario::new()
        .state(PORCH_MOTION, off())
        .automation("porch_light", porch_light)
        .start()
        .await;
    run.set(PORCH_MOTION, on()).await;
    run.expect_call(&ServiceCall::new("light", "turn_on").target(PORCH));
    run.set(PORCH_MOTION, off()).await;
    run.expect_nothing_for(Duration::from_secs(119)).await;
    run.advance(Duration::from_secs(2)).await;
    run.expect_call(&ServiceCall::new("light", "turn_off").target(PORCH));
    run.finish().await;
}
```

Start with [Getting started]: it goes from an empty project to a tested automation that runs in
dry-run mode.

crabode needs Home Assistant 2025.12 or newer. It follows Home Assistant's official APIs and supports a year
of its monthly releases, tested in CI against the oldest and the newest: see [Goals].

## What is in it

`crabode` re-exports [`crabode-runtime`], so its modules are here under the same names, and adds a
prelude and the other parts of the framework.

| Where | What |
|---|---|
| [`crabode::prelude`] | What nearly every automation needs: `use crabode::prelude::*;` |
| [`Ha`] | What an automation is given: states, waits, service calls, a store, tasks. Start reading there. |
| [`Runtime`] | Connects, runs the automations, starts them again after a reconnect. [`connect_from_env`] reads where Home Assistant is from the environment (`HASS_SERVER` and `HASS_TOKEN`, or the Supervisor's `SUPERVISOR_SOCKET` or `SUPERVISOR_TOKEN` as an app). |
| [`entity`], [`condition`], [`state`] | Handle types per domain, conditions on them, and typed states. |
| [`service`], [`call`] | Service calls as data, and sending them (dry-run mode included). |
| [`wait`], [`clock`], [`sun`], [`cooldown`], [`trigger`] | Waits on conditions, the wall clock, sunrise and sunset, a cooldown, Home Assistant's own triggers. |
| [`store`] | A small file store for what must survive a restart. |
| [`crabode::client`] | [`crabode-client`], the WebSocket client the runtime is built on. |
| [`crabode::serde_json`] | JSON as attributes, service data and events carry it (`Value`, `Map`, `json!`), so a program needs no `serde_json` line of its own. |
| [`crabode::mqtt`] | [`crabode-mqtt`] (feature `mqtt`), for entities that the program owns, and [`Tls`] (feature `rustls`) for a broker with TLS. |
| [`crabode::testkit`] | The test kit (feature `testing`): scenarios, time that moves only when the test says so, exact expectations on service calls. |
| [`crabode::testing`] | [`FakeHa`] (feature `testing`), the fake Home Assistant on Tokio's paused clock that the test kit runs on. |

## Cargo features

None is on by default. Features are additive.

| Feature | What it adds |
|---|---|
| `mqtt` | [`Ha::mqtt`], [`RuntimeBuilder::mqtt`] and [`crabode::mqtt`]: entities of the program's own (selects, sensors, switches, thermostats, ...) over MQTT discovery. |
| `testing` | The test kit [`crabode::testkit`], and the fake Home Assistant under it, [`crabode::testing::FakeHa`][`FakeHa`]. For `[dev-dependencies]`: `crabode = { version = "0.1", features = ["testing"] }`. With `mqtt` on too, the kit's MQTT side is on. |
| `rustls` | `https://` and `wss://` addresses, and MQTT over TLS ([`crabode::mqtt::Tls`][`Tls`]). |

## Examples

Each starts with what it shows and how to run it, and has a test in [`tests/`].

| Example | Shows | Needs |
|---|---|---|
| [`motion_light`] | wait for motion, turn the light on, off after two minutes without it | |
| [`morning_routine`] | a time of day on the wall clock, with daylight saving right | |
| [`connect`] | where Home Assistant is (`connect_from_env`, the Supervisor), and which automations are live | |
| [`mode_select`] | a select that the program owns over MQTT, restored after a restart | feature `mqtt` |
| [`tested_automation`] | a test of an automation with the test kit | feature `testing` |

## The other crates

| Crate | Use it for |
|---|---|
| [`crabode-codegen`] | The `crabode-codegen` command: `fetch` a snapshot of your Home Assistant, `generate` Rust from it. Install it, do not depend on it. |
| [`crabode-runtime`], [`crabode-client`], [`crabode-mqtt`], [`crabode-testkit`] | The parts of this crate. Depend on one of them only if you need just that part. |

More: the [design notes], the [CHANGELOG]. Licensed under the [MIT licence].

[Getting started]: https://github.com/Jacob-Steentoft/crabode/blob/main/docs/getting-started.md
[Goals]: https://github.com/Jacob-Steentoft/crabode#goals
[design notes]: https://github.com/Jacob-Steentoft/crabode/blob/main/docs/design.md
[CHANGELOG]: https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md
[MIT licence]: https://github.com/Jacob-Steentoft/crabode/blob/main/LICENSE
[`tests/`]: https://github.com/Jacob-Steentoft/crabode/tree/main/crates/crabode/tests
[`motion_light`]: https://github.com/Jacob-Steentoft/crabode/blob/main/crates/crabode/examples/motion_light.rs
[`morning_routine`]: https://github.com/Jacob-Steentoft/crabode/blob/main/crates/crabode/examples/morning_routine.rs
[`connect`]: https://github.com/Jacob-Steentoft/crabode/blob/main/crates/crabode/examples/connect.rs
[`mode_select`]: https://github.com/Jacob-Steentoft/crabode/blob/main/crates/crabode/examples/mode_select.rs
[`tested_automation`]: https://github.com/Jacob-Steentoft/crabode/blob/main/crates/crabode/examples/tested_automation.rs
[`crabode-codegen`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/
[`crabode-testkit`]: https://docs.rs/crabode-testkit/latest/crabode_testkit/
[`crabode-runtime`]: https://docs.rs/crabode-runtime/latest/crabode_runtime/
[`crabode-client`]: https://docs.rs/crabode-client/latest/crabode_client/
[`crabode-mqtt`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/
[`crabode::prelude`]: https://docs.rs/crabode/latest/crabode/prelude/index.html
[`crabode::client`]: https://docs.rs/crabode/latest/crabode/client/index.html
[`crabode::serde_json`]: https://docs.rs/serde_json/latest/serde_json/
[`crabode::mqtt`]: https://docs.rs/crabode/latest/crabode/mqtt/index.html
[`crabode::testing`]: https://docs.rs/crabode/latest/crabode/testing/index.html
[`crabode::testkit`]: https://docs.rs/crabode/latest/crabode/testkit/index.html
[`Ha`]: https://docs.rs/crabode/latest/crabode/struct.Ha.html
[`Ha::mqtt`]: https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.mqtt
[`Runtime`]: https://docs.rs/crabode/latest/crabode/struct.Runtime.html
[`RuntimeBuilder::mqtt`]: https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.mqtt
[`connect_from_env`]: https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.connect_from_env
[`FakeHa`]: https://docs.rs/crabode/latest/crabode/testing/struct.FakeHa.html
[`Tls`]: https://docs.rs/crabode/latest/crabode/mqtt/struct.Tls.html
[`entity`]: https://docs.rs/crabode/latest/crabode/entity/index.html
[`condition`]: https://docs.rs/crabode/latest/crabode/condition/index.html
[`state`]: https://docs.rs/crabode/latest/crabode/state/index.html
[`service`]: https://docs.rs/crabode/latest/crabode/service/index.html
[`call`]: https://docs.rs/crabode/latest/crabode/call/index.html
[`wait`]: https://docs.rs/crabode/latest/crabode/wait/index.html
[`clock`]: https://docs.rs/crabode/latest/crabode/clock/index.html
[`sun`]: https://docs.rs/crabode/latest/crabode/sun/index.html
[`cooldown`]: https://docs.rs/crabode/latest/crabode/cooldown/index.html
[`trigger`]: https://docs.rs/crabode/latest/crabode/trigger/index.html
[`store`]: https://docs.rs/crabode/latest/crabode/store/index.html
