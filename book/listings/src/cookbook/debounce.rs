//! "Debouncing a flappy sensor".

// ANCHOR: debounce
use crabode::prelude::*;

use crate::generated::entities::sensor;

const HUMIDITY: Sensor<f64> = sensor::LIVING_ROOM_HUMIDITY;
const TOO_DAMP: f64 = 65.0;
const DRY_AGAIN: f64 = 60.0;
const SETTLE: Duration = Duration::from_secs(10 * 60);

fn notify(message: &str) -> ServiceCall {
    ServiceCall::new("notify", "mobile_app_alex_phone").field("message", message)
}

async fn damp_air(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(HUMIDITY.above(TOO_DAMP))
            .for_at_least(SETTLE)
            .await;
        ha.call(&notify("The living room air is damp: open a window"))
            .await?;

        ha.wait_until(HUMIDITY.below(DRY_AGAIN))
            .for_at_least(SETTLE)
            .await;
    }
}
// ANCHOR_END: debounce

#[cfg(test)]
mod tests {
    use crabode::testkit::{Scenario, reading};

    use super::*;

    // ANCHOR: debounce_test
    #[tokio::test(start_paused = true)]
    async fn a_sensor_that_flaps_says_nothing_until_it_settles() {
        let run = Scenario::new()
            .state(HUMIDITY, reading(55.0))
            .automation("damp_air", damp_air)
            .start()
            .await;

        for _ in 0..5 {
            run.set(HUMIDITY, reading(70.0)).await;
            run.advance(Duration::from_secs(5 * 60)).await;
            run.set(HUMIDITY, reading(64.0)).await;
            run.advance(Duration::from_secs(5 * 60)).await;
        }
        run.expect_no_calls();

        run.set(HUMIDITY, reading(70.0)).await;
        run.advance(SETTLE).await;
        run.expect_call(&notify("The living room air is damp: open a window"));

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_tells_again_only_after_the_air_has_been_dry_for_a_while() {
        let run = Scenario::new()
            .state(HUMIDITY, reading(70.0))
            .automation("damp_air", damp_air)
            .start()
            .await;
        run.advance(SETTLE).await;
        run.expect_call(&notify("The living room air is damp: open a window"));

        run.set(HUMIDITY, reading(61.0)).await;
        run.set(HUMIDITY, reading(70.0)).await;
        run.advance(SETTLE).await;
        run.expect_no_calls();

        run.set(HUMIDITY, reading(55.0)).await;
        run.advance(SETTLE).await;
        run.set(HUMIDITY, reading(70.0)).await;
        run.advance(SETTLE).await;
        run.expect_call(&notify("The living room air is damp: open a window"));

        run.finish().await;
    }
    #[tokio::test(start_paused = true)]
    async fn a_short_dip_does_not_arm_it_again() {
        let run = Scenario::new()
            .state(HUMIDITY, reading(70.0))
            .automation("damp_air", damp_air)
            .start()
            .await;
        run.advance(SETTLE).await;
        run.expect_call(&notify("The living room air is damp: open a window"));

        run.set(HUMIDITY, reading(55.0)).await;
        run.advance(Duration::from_secs(9 * 60)).await;
        run.set(HUMIDITY, reading(70.0)).await;
        run.expect_nothing_for(Duration::from_secs(3600)).await;

        run.finish().await;
    }
    // ANCHOR_END: debounce_test
}
