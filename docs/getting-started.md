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

`crabode` is not on crates.io yet, so take it from the repository, which is private for now: `git` needs
access to it (an SSH key or a token of your GitHub account). When it is published, replace the `git` lines
with a version.

```toml
[dependencies]
crabode = { git = "https://github.com/Jacob-Steentoft/crabode" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
tracing-subscriber = "0.3"

[dev-dependencies]
crabode-testkit = { git = "https://github.com/Jacob-Steentoft/crabode" }
tokio = { version = "1", features = ["test-util"] }
```

`crabode` is the only crate of the framework that the program names. `tokio` is the async runtime, and
`tracing-subscriber` prints the log, which is how a dry run tells you what it would have done. The
feature `test-util` of tokio, for tests only, is what gives a test a clock that it can pause.

## 2. Generate the typed code

The generator is a command line tool, not a dependency of the project. The same access as above is needed until
it is published:

```sh
cargo install --git https://github.com/Jacob-Steentoft/crabode crabode-codegen
```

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

```rust,ignore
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

fn setting(name: &str) -> Result<String, BoxError> {
    std::env::var(name)
        .map_err(|_| BoxError::from(format!("{name} is not set: see step 2 of the guide")))
}

async fn run() -> Result<(), BoxError> {
    Runtime::builder()
        .connect_to(setting("HA_URL")?, setting("HA_TOKEN")?)
        .automation("porch_light", porch_light)
        .dry_run(std::env::var("DRY_RUN").as_deref() != Ok("false"))
        .build()?
        .run()
        .await?;
    Ok(())
}
```

`use generated::prelude::*;` is what makes `PORCH.turn_on()` a method. The builder is typed: a field the
service does not have, or an entity of another domain, does not compile. `wait_until` waits for a
condition on the live states and `for_at_least` asks it to stay true. The program is in dry-run mode
unless `DRY_RUN=false` is set.

The code here is for the home of the examples. With your own home, use your own entities from
`generated::entities`.

## 4. A first test

A test of an automation needs no Home Assistant and takes no real time: `crabode-testkit` runs it against a
fake one on a paused clock. Add this to the end of `src/main.rs`:

```rust,ignore
#[cfg(test)]
mod tests {
    use crabode_testkit::{Scenario, off, on};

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
[testkit README](../crates/crabode-testkit/README.md).

## 5. Run it

```sh
cargo test
```

Then run the program. It starts in dry-run mode: it connects, reads the states and acts on them, but a
service call is only logged, as `dry run: service call not sent`, with the service, the target and the data:

```sh
cargo run
```

Walk past the sensor, and look for that line. When it is what you want, switch to live:

```sh
DRY_RUN=false cargo run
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
