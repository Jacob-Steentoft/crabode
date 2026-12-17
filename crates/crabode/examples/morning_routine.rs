//! On weekdays at 07:00 by the clock on the wall, the kitchen light comes on dimmed, and ten
//! minutes later at full brightness. The time is Home Assistant's own time zone, and a change
//! to or from summer time does not move it.
//!
//! The entities are written by hand, in a made-up home. A real project generates them with
//! `crabode-codegen`.
//!
//! This program only logs what it would do. Run it with
//! `HA_URL=http://homeassistant.local:8123 HA_TOKEN=... cargo run -p crabode --example morning_routine`.

use crabode::jiff::civil::{Weekday, time};
use crabode::prelude::*;

pub(crate) const KITCHEN: Light = Light::new("light.kitchen");

pub(crate) const DIMMED: Duration = Duration::from_secs(600);

pub(crate) fn dimmed() -> ServiceCall {
    ServiceCall::new("light", "turn_on")
        .target(KITCHEN)
        .field("brightness_pct", 30)
}

pub(crate) fn full() -> ServiceCall {
    ServiceCall::new("light", "turn_on")
        .target(KITCHEN)
        .field("brightness_pct", 100)
}

pub(crate) async fn morning_routine(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_for_time(time(7, 0, 0, 0)).await;
        if matches!(ha.now().weekday(), Weekday::Saturday | Weekday::Sunday) {
            continue;
        }
        ha.call(&dimmed()).await?;
        ha.sleep(DIMMED).await;
        ha.call(&full()).await?;
    }
}

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    Runtime::builder()
        .connect_to(std::env::var("HA_URL")?, std::env::var("HA_TOKEN")?)
        .automation("morning_routine", morning_routine)
        .dry_run(true)
        .build()?
        .run()
        .await?;
    Ok(())
}
