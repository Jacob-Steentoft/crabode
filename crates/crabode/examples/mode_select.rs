//! A select that the program owns: "Porch mode" appears in Home Assistant with the options
//! `auto`, `on` and `off`. The program decides what a choice means (`on` and `off` act on the
//! porch light, `auto` leaves it alone), says what the select shows, and shows the same choice
//! again after a restart. Needs the cargo feature `mqtt`.
//!
//! The entities are written by hand, in a made-up home. A real project generates them with
//! `crabode-codegen`.
//!
//! This program only logs what it would do. Run it with
//! `HA_URL=... HA_TOKEN=... MQTT_BROKER=localhost:1883 cargo run -p crabode --features mqtt --example mode_select`.

use crabode::mqtt::entities::Entities;
use crabode::mqtt::{Options, Tcp};
use crabode::prelude::*;

pub(crate) const PORCH: Light = Light::new("light.porch");

pub(crate) fn turn_on() -> ServiceCall {
    ServiceCall::new("light", "turn_on").target(PORCH)
}

pub(crate) fn turn_off() -> ServiceCall {
    ServiceCall::new("light", "turn_off").target(PORCH)
}

pub(crate) async fn porch_mode(ha: Ha) -> AutomationResult {
    let mode = ha
        .mqtt()?
        .select("porch_mode", ["auto", "on", "off"])
        .name("Porch mode")
        .declare()
        .await?;
    mode.set(&mode.restored().unwrap_or_else(|| "auto".into()))
        .await?;
    let commands = mode.commands();
    loop {
        let chosen = match commands.next().await.ok_or("MQTT closed")? {
            Ok(chosen) => chosen,
            // Commands were dropped while this was busy: the next one is what counts.
            Err(_lagged) => continue,
        };
        match chosen.as_str() {
            "on" => {
                ha.call(&turn_on()).await?;
            }
            "off" => {
                ha.call(&turn_off()).await?;
            }
            _ => {}
        }
        mode.set(&chosen).await?;
    }
}

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    let broker = std::env::var("MQTT_BROKER")?;
    let entities = Entities::builder("porch-automations")
        .start(Tcp::new(broker), Options::new("porch-automations"))?;
    Runtime::builder()
        .connect_to(std::env::var("HA_URL")?, std::env::var("HA_TOKEN")?)
        .mqtt(entities)
        .automation("porch_mode", porch_mode)
        .dry_run(true)
        .build()?
        .run()
        .await?;
    Ok(())
}
