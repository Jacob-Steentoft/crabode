//! "Hello, house": a program that only reads. It logs the outdoor temperature each time the
//! front door opens, and calls no service.
//!
//! `HASS_SERVER=http://homeassistant.local:8123 HASS_TOKEN=... cargo run -p crabode-book-listings --example hello_house`

#[path = "../src/generated/mod.rs"]
mod generated;

// ANCHOR: hello_house
use crabode::prelude::*;
use generated::entities::{binary_sensor, sensor};

const FRONT_DOOR: BinarySensor = binary_sensor::FRONT_DOOR;
const OUTDOOR: Sensor<f64> = sensor::OUTDOOR_TEMPERATURE;

async fn hello_house(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(FRONT_DOOR.on()).await;
        if let Some(outdoor) = ha.get(OUTDOOR).value() {
            tracing::info!(celsius = outdoor.value(), "the front door opened");
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    tracing_subscriber::fmt::init();
    Runtime::builder()
        .connect_from_env()?
        .automation("hello_house", hello_house)
        .build()?
        .run()
        .await?;
    Ok(())
}
// ANCHOR_END: hello_house

#[cfg(test)]
mod tests {
    use crabode::testkit::{Level, Scenario, off, on, reading};

    use super::*;

    // ANCHOR: hello_house_test
    #[tokio::test(start_paused = true)]
    async fn hello_house_only_reads() {
        let run = Scenario::new()
            .state(FRONT_DOOR, off())
            .state(OUTDOOR, reading(4.5))
            .automation("hello_house", hello_house)
            .start()
            .await;

        run.set(FRONT_DOOR, on()).await;
        run.expect_log(Level::INFO, ["the front door opened", "celsius=4.5"]);

        run.finish().await;
    }
    // ANCHOR_END: hello_house_test
}
