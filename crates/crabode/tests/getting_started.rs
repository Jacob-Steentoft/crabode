//! The code of `docs/getting-started.md`, compiled and run against the generator's fixture home,
//! and a check that the document shows exactly this code.

#![allow(dead_code, clippy::print_stderr, clippy::unwrap_used, clippy::panic)]

#[path = "../../crabode-codegen/tests/fixtures/generated/mod.rs"]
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

/// The lines of the `rust,ignore` blocks of the document are lines of this file, in the same order,
/// so what the document shows is what compiled above.
#[test]
fn the_document_shows_the_code_that_is_tested() {
    let document = include_str!("../../../docs/getting-started.md");
    let this_file: Vec<&str> = include_str!("getting_started.rs")
        .lines()
        .map(str::trim_end)
        .collect();

    let mut blocks = 0;
    let mut inside = false;
    let mut next = 0;
    for line in document.lines() {
        if line == "```rust,ignore" {
            inside = true;
            blocks += 1;
        } else if line == "```" {
            inside = false;
        } else if inside && !line.is_empty() {
            let found = this_file[next..]
                .iter()
                .position(|candidate| *candidate == line.trim_end());
            let Some(found) = found else {
                panic!("the document shows a line that is not tested, or out of order: {line:?}");
            };
            next += found + 1;
        }
    }
    assert_eq!(blocks, 2);
}

/// The dependencies of step 1 are the ones this crate's tests are built with: `tokio` with
/// `macros` and `rt-multi-thread` (`#[tokio::main]`) and `test-util` (`start_paused`),
/// `tracing-subscriber` and `crabode-testkit`.
#[test]
fn the_dependencies_of_the_document_are_the_ones_used_here() {
    let document = include_str!("../../../docs/getting-started.md");
    let block: Vec<&str> = document
        .split("```toml\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .unwrap()
        .lines()
        .filter(|line| !line.is_empty())
        .collect();
    let git = "{ git = \"https://github.com/Jacob-Steentoft/crabode\" }";
    assert_eq!(
        block,
        [
            "[dependencies]".to_owned(),
            format!("crabode = {git}"),
            "tokio = { version = \"1\", features = [\"macros\", \"rt-multi-thread\"] }".to_owned(),
            "tracing-subscriber = \"0.3\"".to_owned(),
            "[dev-dependencies]".to_owned(),
            format!("crabode-testkit = {git}"),
            "tokio = { version = \"1\", features = [\"test-util\"] }".to_owned(),
        ]
    );
}
