//! "Tutorial: the porch light": the first version of the program that the tutorial builds. It
//! turns the porch light on with motion and off after two minutes without it, and runs every
//! automation in dry run unless `LIVE_AUTOMATIONS` names it.
//!
//! `HASS_SERVER=http://homeassistant.local:8123 HASS_TOKEN=... cargo run -p crabode-book-listings --example porch_light`

#[path = "../src/generated/mod.rs"]
mod generated;

// ANCHOR: porch_light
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
// ANCHOR_END: porch_light

// ANCHOR: main
#[tokio::main]
async fn main() -> Result<(), BoxError> {
    tracing_subscriber::fmt::init();
    let live = std::env::var("LIVE_AUTOMATIONS").unwrap_or_default();
    Runtime::builder()
        .connect_from_env()?
        .automation("porch_light", porch_light)
        .dry_run_except(
            live.split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty()),
        )
        .build()?
        .run()
        .await?;
    Ok(())
}
// ANCHOR_END: main

// ANCHOR: porch_light_test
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
// ANCHOR_END: porch_light_test

// ANCHOR: porch_light_dry_run_test
#[cfg(test)]
mod dry_run {
    use crabode::testkit::{Level, Scenario, off, on};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_dry_run_only_logs_the_call() {
        let run = Scenario::new()
            .dry_run()
            .state(MOTION, off())
            .state(PORCH, off())
            .automation("porch_light", porch_light)
            .start()
            .await;

        run.set(MOTION, on()).await;
        run.expect_no_calls();
        run.expect_log(
            Level::INFO,
            [
                "dry run: service call not sent",
                "light",
                "turn_on",
                "light.porch",
                "brightness_pct",
            ],
        );

        run.finish().await;
    }
}
// ANCHOR_END: porch_light_dry_run_test
