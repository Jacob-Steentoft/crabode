# Getting started

From an empty project to an automation that is tested and runs in dry-run mode. You need Rust 1.89 or
newer, a Home Assistant that you can reach from this machine, and an MQTT broker only if you later want
entities of the program's own (feature `mqtt`).

The home in this page is made up: a porch with a light and a motion sensor. Your generated code has your
own entities.

## 1. A project, and the dependency

```sh
cargo new porch-automations
cd porch-automations
```

Add `crabode` to the project, and again as a dev-dependency with the feature `testing` for the tests.
While the version is 0.x, a minor release (0.1 to 0.2) may break the API, so the requirement `"0.1"`
stays on 0.1.x until you change it; the [CHANGELOG](../CHANGELOG.md) lists what changed.

```toml
[dependencies]
crabode = "0.1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
tracing-subscriber = "0.3"

[dev-dependencies]
crabode = { version = "0.1", features = ["testing"] }
```

`crabode` is the only crate of the framework that the project names; `testing` adds the test kit,
`crabode::testkit`, to the tests only. `tokio` is the async runtime, and `tracing-subscriber` prints
the log, which is how a dry run tells you what it would have done. The test kit turns on the
`test-util` feature of tokio (the paused clock) and `macros`, so the tests need no `tokio` feature line
of their own.

## 2. Generate the typed code

The generator is a command line tool, not a dependency of the project:

```sh
cargo install crabode-codegen
```

Or take a ready-built program for Linux, macOS or Windows from the
[releases](https://github.com/Jacob-Steentoft/crabode/releases), also through `cargo binstall crabode-codegen`.

Make a long-lived access token in Home Assistant (your profile page, Security) and keep it out of the
project: in an environment variable, or in a file in your home folder. Then take a snapshot of your Home Assistant's entities, areas and services, and generate Rust from
it. `fetch` only reads, and the snapshot holds names and ids, no states:

```sh
export HA_URL=http://homeassistant.local:8123
export HA_TOKEN=...            # or: crabode-codegen fetch --token-file ~/.ha-token --out snapshot.json
crabode-codegen fetch --out snapshot.json
crabode-codegen generate --snapshot snapshot.json --out-dir src/generated
```

Commit `snapshot.json` and `src/generated/`. The generated code is the same for the same snapshot, so a diff
shows what changed in your home, and `crabode-codegen generate ... --check` in CI fails when the two are out
of step. To get the same bytes on Windows too, add `src/generated/*.rs text eol=lf` to `.gitattributes`.

`src/generated/` has a constant per entity (`entities::light::PORCH`), the same grouped by area
(`areas::porch::light::PORCH`), and a type per service. Run `fetch` again when you add a device, and
`generate` again after it.

## 3. A first automation

An automation is an async function that is given an `Ha`. This one turns the porch light on with motion, and
off after two minutes without it. Put it in `src/main.rs`:

<!-- The code of this block is `crates/crabode/tests/getting_started.rs`, compiled and run there. -->
```rust
mod generated;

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

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    if let Err(error) = run().await {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), BoxError> {
    let live = std::env::var("LIVE_AUTOMATIONS").unwrap_or_default();
    Runtime::builder()
        .connect_from_env()?
        .automation("porch_light", porch_light)
        .dry_run_except(live.split(',').filter(|name| !name.is_empty()))
        .build()?
        .run()
        .await?;
    Ok(())
}
```

`use generated::prelude::*;` is what makes `PORCH.turn_on()` a method. The builder is typed: a field the
service does not have, or an entity of another domain, does not compile. `wait_until` waits for a
condition on the live states and `for_at_least` asks it to stay true. `connect_from_env` reads where
Home Assistant is from the environment (step 5), and `dry_run_except` makes every automation dry-run
but those that `LIVE_AUTOMATIONS` names, so a new program starts out harmless.

The code here is for the home of the examples. With your own home, use your own entities from
`generated::entities`.

## 4. A first test

A test of an automation needs no Home Assistant and takes no real time: the test kit runs it against a
fake one on a paused clock. Add this to the end of `src/main.rs`:

<!-- The code of this block is `crates/crabode/tests/getting_started.rs`, compiled and run there. -->
```rust
#[cfg(test)]
mod tests {
    use crabode::testkit::{Scenario, off, on};

    use super::*;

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
}
```

The test says what the starting states are, what happens, and exactly which calls must follow. `advance` is
the only way time moves, and `finish` fails the test for any call nobody expected. The call to expect is
built with the same generated builder as the one in the automation. More in the
[test kit README](../crates/crabode-testkit/README.md).

## 5. Run it

```sh
cargo test
```

Then run the program. It reads where Home Assistant is from the environment: `HASS_SERVER` and a
long-lived access token in `HASS_TOKEN` (or in the file named by `HASS_TOKEN_FILE`), the names that Home
Assistant's own tools use; as an app of the Supervisor, nothing: it finds the Supervisor by itself ([Running as an app](running-as-an-app.md)). (The generator of step 2
has its own `HA_URL` and `HA_TOKEN`.) It starts in dry-run mode: it connects, reads the states and acts on
them, but a service call is only logged, as `dry run: service call not sent`, with the service, the target and
the data:

```sh
export HASS_SERVER=http://homeassistant.local:8123
export HASS_TOKEN=...
cargo run
```

Walk past the sensor, and look for that line. When it is what you want, name the automation that may act for real:

```sh
LIVE_AUTOMATIONS=porch_light cargo run
```

The program stops cleanly on Ctrl-C or SIGTERM, and starts the automations again by itself if Home
Assistant restarts or the connection breaks.

## Where next

- The examples in [crates/crabode/examples](../crates/crabode/examples): a motion light, a morning routine
  on the wall clock, a select that the program owns over MQTT, and the connection setup with the address and
  the token from the environment. Each has a test in [crates/crabode/tests](../crates/crabode/tests).
- The generated `areas::`, `floors::` and `labels::` modules, for an automation that acts on "the lights in
  this area" instead of on a list of entities.
- [docs/design.md](design.md) for how the parts work, and the module documentation of `crabode` for what is
  in each of them.
