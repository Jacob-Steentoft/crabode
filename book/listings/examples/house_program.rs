//! A whole program: two automations, a store in a file, logging, and everything but the
//! goodnight automation still in dry-run mode.
//!
//! `HASS_SERVER=http://homeassistant.local:8123 HASS_TOKEN=... cargo run -p crabode-book-listings --example house_program`

#[path = "../src/generated/mod.rs"]
mod generated;

// ANCHOR: house_program
use crabode::Store;
use crabode::entity::InputSelect;
use crabode::prelude::*;
use crabode::runtime::{BuildError, RuntimeBuilder};
use generated::entities::{binary_sensor, input_select, light};
use generated::prelude::*;
use generated::{floors, services};

const PORCH_MOTION: BinarySensor = binary_sensor::PORCH_MOTION;
const PORCH: Light = light::PORCH;
const HOUSE_MODE: InputSelect = input_select::HOUSE_MODE;

async fn porch_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(PORCH_MOTION.on()).await;
        ha.call(&PORCH.turn_on().brightness_pct(30)).await?;
        ha.wait_until(PORCH_MOTION.off())
            .for_at_least(Duration::from_secs(120))
            .await;
        ha.call(&PORCH.turn_off()).await?;
    }
}

async fn goodnight(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(HOUSE_MODE.option_is("night")).await;
        ha.call(&services::light::TurnOff::new(floors::GROUND_FLOOR))
            .await?;
    }
}

fn program(builder: RuntimeBuilder) -> Result<Runtime, BuildError> {
    builder
        .automation("porch_light", porch_light)
        .automation("goodnight", goodnight)
        .dry_run_except(["goodnight"])
        .build()
}

// ANCHOR: main
#[tokio::main]
async fn main() -> Result<(), BoxError> {
    tracing_subscriber::fmt::init();
    let store = Store::open("crabode-state.json")?;
    program(Runtime::builder().connect_from_env()?.store(store))?
        .run()
        .await?;
    Ok(())
}
// ANCHOR_END: main
// ANCHOR_END: house_program

#[cfg(test)]
mod tests {
    use crabode::serde_json::json;
    use crabode::testing::FakeHa;
    use crabode::testkit::{Level, capture_log};

    use super::*;

    // ANCHOR: test_program
    #[tokio::test(start_paused = true)]
    async fn only_goodnight_acts_and_porch_light_only_says_what_it_would_do() {
        let log = capture_log();
        let fake = FakeHa::new();
        fake.set_state(PORCH_MOTION, "off", json!({}));
        fake.set_state(HOUSE_MODE, "day", json!({}));
        let runtime = program(Runtime::builder().connector(fake.connector())).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let running = tokio::spawn(runtime.run_until(async {
            stopped.await.ok();
        }));
        fake.wait_until_subscribed().await;
        fake.settle().await;

        fake.set_state(PORCH_MOTION, "on", json!({}));
        fake.set_state(HOUSE_MODE, "night", json!({}));
        fake.settle().await;

        let calls = fake.take_calls();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].is("light", "turn_off"));
        assert_eq!(calls[0].target, json!({"floor_id": ["ground_floor"]}));
        let dry = log.lines_at(Level::INFO, "dry run: service call not sent");
        assert_eq!(dry.len(), 1);
        assert_eq!(dry[0].field("domain"), Some("light"));
        assert_eq!(dry[0].field("service"), Some("turn_on"));

        stop.send(()).unwrap();
        running.await.unwrap().unwrap();
    }
    // ANCHOR_END: test_program
}
