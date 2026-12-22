//! The listings of "Time" (3.5).
#![allow(dead_code, clippy::unused_async)]

// ANCHOR: now
use crabode::prelude::*;

async fn time_of_day(ha: Ha) -> AutomationResult {
    let now = ha.now();
    let night = now.hour() >= 22 || now.hour() < 6;
    tracing::info!(%now, night, "the time at home");
    Ok(())
}
// ANCHOR_END: now

// ANCHOR: sleep
use crabode::jiff::SignedDuration;

use crate::generated::entities::light;
use crate::generated::prelude::*;

async fn short_visit(ha: Ha) -> AutomationResult {
    ha.call(&light::PORCH.turn_on()).await?;
    ha.sleep(Duration::from_secs(90)).await;
    ha.call(&light::PORCH.turn_off()).await?;

    let later = ha
        .now_timestamp()
        .checked_add(SignedDuration::from_mins(30))?;
    ha.sleep_until(later).await;
    ha.call(&light::PORCH.toggle()).await?;
    Ok(())
}
// ANCHOR_END: sleep

// ANCHOR: wait_for_time
use crabode::jiff::civil::time;

async fn half_past_two(ha: Ha) -> AutomationResult {
    loop {
        let at = ha.wait_for_time(time(2, 30, 0, 0)).await;
        tracing::info!(%at, "it is half past two");
    }
}
// ANCHOR_END: wait_for_time

// ANCHOR: sun
async fn porch_at_dusk(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_for_sunset()
            .offset_before(Duration::from_mins(30))
            .await;
        ha.call(&light::PORCH.turn_on()).await?;
    }
}
// ANCHOR_END: sun

#[cfg(test)]
mod tests {
    use crabode::jiff::civil::date;
    use crabode::testkit::{Level, Scenario, off, raw_state};

    use super::*;
    use crate::generated::entities::sun;

    // ANCHOR: now_test
    #[tokio::test(start_paused = true)]
    async fn the_test_chooses_the_date_and_the_zone() {
        let run = Scenario::new()
            .starting_at(date(2026, 12, 24).at(23, 15, 0, 0), "Europe/Berlin")
            .automation("time_of_day", time_of_day)
            .start()
            .await;
        run.expect_log(
            Level::INFO,
            [
                "the time at home",
                "2026-12-24T23:15:00+01:00[Europe/Berlin]",
                "night=true",
            ],
        );
        run.finish().await;
    }
    // ANCHOR_END: now_test

    // ANCHOR: sleep_test
    #[tokio::test(start_paused = true)]
    async fn a_sleep_takes_no_real_time() {
        let run = Scenario::new()
            .state(light::PORCH, off())
            .automation("short_visit", short_visit)
            .start()
            .await;
        run.expect_call(&light::PORCH.turn_on());
        run.advance(Duration::from_secs(89)).await;
        run.expect_no_calls();
        run.advance(Duration::from_secs(2)).await;
        run.expect_call(&light::PORCH.turn_off());
        run.advance(Duration::from_mins(30)).await;
        run.expect_call(&light::PORCH.toggle());
        run.finish().await;
    }
    // ANCHOR_END: sleep_test

    // ANCHOR: wait_for_time_test
    #[tokio::test(start_paused = true)]
    async fn half_past_two_does_not_exist_when_the_clocks_go_forward() {
        let run = Scenario::new()
            .starting_at(date(2026, 3, 28).at(18, 0, 0, 0), "Europe/Berlin")
            .automation("half_past_two", half_past_two)
            .start()
            .await;
        run.advance(Duration::from_hours(8) + Duration::from_mins(29))
            .await;
        assert_eq!(run.log_count(Level::INFO, "half past two"), 0);
        run.advance(Duration::from_mins(2)).await;
        run.expect_log(
            Level::INFO,
            ["it is half past two", "2026-03-29T03:30:00+02:00"],
        );

        run.advance(Duration::from_hours(24)).await;
        run.expect_log(
            Level::INFO,
            ["it is half past two", "2026-03-30T02:30:00+02:00"],
        );
        run.finish().await;
    }
    // ANCHOR_END: wait_for_time_test

    // ANCHOR: twice_test
    #[tokio::test(start_paused = true)]
    async fn half_past_two_happens_twice_when_the_clocks_go_back() {
        let run = Scenario::new()
            .starting_at(date(2026, 10, 24).at(18, 0, 0, 0), "Europe/Berlin")
            .automation("half_past_two", half_past_two)
            .start()
            .await;
        run.advance(Duration::from_hours(8) + Duration::from_mins(31))
            .await;
        run.expect_log(
            Level::INFO,
            ["it is half past two", "2026-10-25T02:30:00+02:00"],
        );

        run.advance(Duration::from_hours(2)).await;
        assert_eq!(run.log_count(Level::INFO, "half past two"), 1);
        run.advance(Duration::from_hours(24)).await;
        run.expect_log(
            Level::INFO,
            ["it is half past two", "2026-10-26T02:30:00+01:00"],
        );
        run.finish().await;
    }
    // ANCHOR_END: twice_test

    // ANCHOR: sun_test
    #[tokio::test(start_paused = true)]
    async fn the_porch_light_goes_on_half_an_hour_before_sunset() {
        let run = Scenario::new()
            .starting_at(date(2026, 12, 24).at(9, 0, 0, 0), "Europe/Berlin")
            .state(light::PORCH, off())
            .state(
                sun::SUN,
                raw_state("above_horizon").attr("next_setting", "2026-12-24T15:00:00+00:00"),
            )
            .automation("porch_at_dusk", porch_at_dusk)
            .start()
            .await;
        run.advance(Duration::from_hours(6) + Duration::from_mins(29))
            .await;
        run.expect_no_calls();
        run.advance(Duration::from_mins(2)).await;
        run.expect_call(&light::PORCH.turn_on());
        run.finish().await;
    }
    // ANCHOR_END: sun_test
}
