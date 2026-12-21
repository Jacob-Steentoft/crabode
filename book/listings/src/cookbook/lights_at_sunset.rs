//! "Lights at sunset".

// ANCHOR: lights_at_sunset
use crabode::jiff::civil::time;
use crabode::prelude::*;

use crate::generated::entities::light;
use crate::generated::prelude::*;

const EVENING_LIGHTS: [Light; 2] = [light::PORCH, light::HALL];
const BEFORE_SUNSET: Duration = Duration::from_secs(30 * 60);

async fn lights_on_at_sunset(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_for_sunset().offset_before(BEFORE_SUNSET).await;
        ha.call(&EVENING_LIGHTS.turn_on().brightness_pct(70))
            .await?;
    }
}

async fn lights_off_at_night(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_for_time(time(23, 0, 0, 0)).await;
        ha.call(&EVENING_LIGHTS.turn_off()).await?;
    }
}
// ANCHOR_END: lights_at_sunset

#[cfg(test)]
mod tests {
    use crabode::jiff::civil::date;
    use crabode::testkit::{Scenario, off, raw_state};

    use super::*;
    use crate::generated::entities::sun;

    // ANCHOR: lights_at_sunset_test
    #[tokio::test(start_paused = true)]
    async fn the_lights_go_on_before_sunset_and_off_at_eleven() {
        let run = Scenario::new()
            .starting_at(date(2026, 12, 21).at(12, 0, 0, 0), "Europe/Berlin")
            .state(
                sun::SUN,
                raw_state("above_horizon").attr("next_setting", "2026-12-21T15:30:00+01:00"),
            )
            .state(light::PORCH, off())
            .state(light::HALL, off())
            .automation("lights_on_at_sunset", lights_on_at_sunset)
            .automation("lights_off_at_night", lights_off_at_night)
            .start()
            .await;

        run.advance(Duration::from_secs(3 * 3600 - 1)).await;
        run.expect_no_calls();
        run.advance(Duration::from_secs(1)).await;
        run.expect_call(&EVENING_LIGHTS.turn_on().brightness_pct(70));

        run.restart_program().await;
        run.advance(Duration::from_secs(8 * 3600 - 1)).await;
        run.expect_no_calls();
        run.advance(Duration::from_secs(1)).await;
        run.expect_call(&EVENING_LIGHTS.turn_off());

        run.finish().await;
    }
    // ANCHOR_END: lights_at_sunset_test
}
