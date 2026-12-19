//! The `morning_routine` example, tested with the kit.

#[allow(dead_code)]
#[path = "../examples/morning_routine.rs"]
mod morning_routine;

use std::time::Duration;

use crabode::jiff::civil::date;
use crabode::testkit::{Scenario, off};
use morning_routine::{KITCHEN, dimmed, full, morning_routine};

fn hours(hours: u64, minutes: u64) -> Duration {
    Duration::from_secs(hours * 3600 + minutes * 60)
}

// Friday 27 March 2026, 06:00 in Berlin. Summer time starts on Sunday 29 March at 02:00.
#[tokio::test(start_paused = true)]
async fn weekdays_at_seven_dimmed_and_ten_minutes_later_full() {
    let run = Scenario::new()
        .starting_at(date(2026, 3, 27).at(6, 0, 0, 0), "Europe/Berlin")
        .state(KITCHEN, off())
        .automation("morning_routine", morning_routine)
        .start()
        .await;
    run.advance(hours(0, 59)).await;
    run.expect_no_calls();

    run.advance(hours(0, 2)).await;
    run.expect_call(&dimmed());
    run.advance(hours(0, 8)).await;
    run.expect_no_calls();
    run.advance(hours(0, 2)).await;
    run.expect_call(&full());
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn the_weekend_is_skipped_and_summer_time_does_not_move_monday() {
    let run = Scenario::new()
        .starting_at(date(2026, 3, 27).at(7, 20, 0, 0), "Europe/Berlin")
        .state(KITCHEN, off())
        .automation("morning_routine", morning_routine)
        .start()
        .await;
    // Friday 07:20 is past the routine; Saturday and Sunday are skipped, and Monday 30 March
    // at 07:00 comes 70 hours and 40 minutes later, because Sunday is an hour short.
    run.advance(hours(70, 30)).await;
    run.expect_no_calls();
    run.advance(hours(0, 11)).await;
    run.expect_call(&dimmed());
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn the_end_of_summer_time_does_not_move_monday_either() {
    let run = Scenario::new()
        .starting_at(date(2026, 10, 23).at(7, 20, 0, 0), "Europe/Berlin")
        .state(KITCHEN, off())
        .automation("morning_routine", morning_routine)
        .start()
        .await;
    // Friday 23 October 07:20 to Monday 26 October 07:00: Sunday is an hour long.
    run.advance(hours(72, 30)).await;
    run.expect_no_calls();
    run.advance(hours(0, 11)).await;
    run.expect_call(&dimmed());
    run.finish().await;
}
