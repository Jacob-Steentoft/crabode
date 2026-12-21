# crabode

Write your Home Assistant automations as a Rust program: checked by the compiler against your own home,
and run next to Home Assistant as a service, a container or a Home Assistant app.

Home Assistant's own automations are written in YAML or built in its editor. crabode is for writing them as
code instead, as AppDaemon does in Python and NetDaemon in C#, with Rust's compiler and tests on top:

- **Typed from your home.** `crabode-codegen` reads the entities, areas and services of your Home Assistant
  and writes Rust for them. A misspelled entity, a service the device does not have or a field of the wrong
  type does not compile, and an entity that is renamed in Home Assistant breaks the build instead of an
  automation.
- **Automations are async functions.** They wait for conditions ("no motion for two minutes"), read states,
  call services and keep what must survive a restart. The runtime keeps a local copy of every state and
  starts the automations again when Home Assistant restarts or the connection drops.
- **Tests against a fake Home Assistant.** The test kit (`crabode::testkit`, feature `testing`) runs an
  automation on a paused clock against a fake Home Assistant, so no real one is needed: "off after two
  minutes" is tested in milliseconds, and the test says exactly which calls must happen.
- **Dry run first.** An automation in dry-run mode logs the service calls it would make instead of sending
  them, so it can run next to the one it replaces until you switch it on.
- **Entities of its own.** With the `mqtt` feature, a program adds its own selects, switches, sensors and
  thermostats to Home Assistant through MQTT discovery.

## What it looks like

A porch light that turns on with motion, and off after two minutes without it:

```rust
use crabode::prelude::*;
use generated::entities::{binary_sensor, light};
use generated::prelude::*;

const PORCH: Light = light::PORCH;
const MOTION: BinarySensor = binary_sensor::PORCH_MOTION;

async fn porch_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(MOTION.on()).await;
        ha.call(&PORCH.turn_on().brightness_pct(80)).await?;
        ha.wait_until(MOTION.off())
            .for_at_least(Duration::from_secs(120))
            .await;
        ha.call(&PORCH.turn_off()).await?;
    }
}
```

`generated` is the module that `crabode-codegen` writes: `light::PORCH` exists because the Home Assistant
has a `light.porch`, and `brightness_pct` is a method because its `light.turn_on` service has that field.

The test of it runs on a paused clock, so the two minutes take no time:

```rust
#[tokio::test(start_paused = true)]
async fn the_porch_light_follows_motion() {
    let run = Scenario::new()
        .state(MOTION, off())
        .state(PORCH, off())
        .automation("porch_light", porch_light)
        .start()
        .await;

    run.set(MOTION, on()).await;
    run.expect_call(&PORCH.turn_on().brightness_pct(80));

    run.set(MOTION, off()).await;
    run.expect_nothing_for(Duration::from_secs(119)).await;
    run.advance(Duration::from_secs(2)).await;
    run.expect_call(&PORCH.turn_off());

    run.finish().await;
}
```

Both blocks are compiled and run by this repository's tests: they are lines of
[`book/listings/examples/porch_light.rs`](book/listings/examples/porch_light.rs), the program that
[the tutorial](https://jacob-steentoft.github.io/crabode/tutorial.html) builds.

## How it is used

1. **Generate.** Install the generator with `cargo install crabode-codegen` (or take a ready-built one
   from the [releases](https://github.com/Jacob-Steentoft/crabode/releases), also through `cargo binstall
   crabode-codegen`). `crabode-codegen fetch` reads your Home Assistant's entities, areas and services into
   `snapshot.json` (names and ids, no states), and `crabode-codegen generate` writes `src/generated/` from
   it. Commit both, and run them again when you add a device.
2. **Write** each automation as an async function that is given an `Ha`, like the one above.
3. **Test** it with the test kit, `crabode::testkit`.
4. **Run** the program wherever it can reach Home Assistant: on any machine, in a container, or as a Home
   Assistant app (add-on). It reads the address and a long-lived access token from `HASS_SERVER` and
   `HASS_TOKEN`; as an app it finds the Supervisor by itself. [Running as an app](https://jacob-steentoft.github.io/crabode/running.html#as-a-home-assistant-app)
   and the [app template](https://github.com/Jacob-Steentoft/crabode-app-template) show how.

[The book](https://jacob-steentoft.github.io/crabode/) (published with the next release; until then its source is in
[`book/src`](https://github.com/Jacob-Steentoft/crabode/tree/main/book/src)) goes through the four steps from an empty project
([installation](https://jacob-steentoft.github.io/crabode/getting-started/installation.html),
[generating your home](https://jacob-steentoft.github.io/crabode/getting-started/generating-your-home.html) and a
[tutorial](https://jacob-steentoft.github.io/crabode/tutorial.html) that ends in a tested automation running live),
and the [examples](crates/crabode/examples) show a motion light, a morning routine on the wall clock, a select that the
program owns over MQTT, and the connection setup.

## Install

```toml
[dependencies]
crabode = "0.1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }

[dev-dependencies]
crabode = { version = "0.1", features = ["testing"] }
```

`crabode` has the features `mqtt` (entities of the program's own), `testing` (the test kit and a fake Home
Assistant, for `[dev-dependencies]`) and `rustls` (`https://`, `wss://` and MQTT over TLS). None is on by
default.

## Crates

| Crate | What it is |
|---|---|
| [`crabode`](crates/crabode/README.md) | The crate to depend on: the runtime, a `prelude`, and the features `mqtt`, `testing` and `rustls`. |
| [`crabode-codegen`](crates/crabode-codegen/README.md) | The command that reads your Home Assistant and writes the typed Rust. A tool to install. |
| [`crabode-testkit`](crates/crabode-testkit/README.md) | The test kit, as `crabode::testkit` with the feature `testing`. |
| [`crabode-runtime`](crates/crabode-runtime/README.md) | The runtime: states, conditions and waits, service calls, the supervisor, the clock, the store. |
| [`crabode-client`](crates/crabode-client/README.md) | The WebSocket API client. |
| [`crabode-mqtt`](crates/crabode-mqtt/README.md) | An MQTT connection, and the entities that a program owns. |
| [`crabode-queue`](crates/crabode-queue/README.md) | The queue behind every stream, and its `Lagged`. Used by the others. |

How the parts work: [docs/design.md](docs/design.md).

## Status

Version 0.1. While the version is 0.x, a minor release (0.1 to 0.2) may break the API and says so in the
[CHANGELOG](CHANGELOG.md); a patch release (0.1.0 to 0.1.1) does not.

- **Home Assistant 2025.12 or newer.** crabode supports a year of Home Assistant's monthly releases (the
  newest and the 12 before it), which is Home Assistant's deprecation period for developers. CI runs the
  tests against a real Home Assistant and Mosquitto for the oldest and the newest release in that window,
  and every new release goes through a [checklist](docs/compliance.md#keeping-up). A feature that needs a
  newer release says which one in its documentation.
- **Rust 1.89 or newer.** The minimum may rise in a minor 0.x release, never in a patch release.
- **As a Home Assistant app:** the [app template](https://github.com/Jacob-Steentoft/crabode-app-template) is
  installed under a real Supervisor in its CI, on every pull request and every week.

## Goals

In order of priority; when two conflict, the earlier one wins:

1. **Compliance.** crabode talks to Home Assistant and to an MQTT broker the way their documentation and the
   MQTT specification say, and where the documentation says nothing, the way Home Assistant's source code
   does. Each rule is listed with its source in [docs/compliance.md](docs/compliance.md).
2. **Ease of use.** The compiler catches mistakes, or they are refused before anything is sent, and the
   common case is short.
3. **Performance.** Few resources: memory, CPU, dependencies and binary size.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the checks, the rules and how changes are made.

## Licence

[MIT](LICENSE).
