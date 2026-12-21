//! "A thermostat schedule".

// ANCHOR: thermostat_schedule
use crabode::jiff::civil::{Time, Weekday, time};
use crabode::prelude::*;

use crate::generated::entities::climate;
use crate::generated::prelude::*;

const THERMOSTAT: Climate = climate::LIVING_ROOM;

const WEEKDAYS: &[Weekday] = &[
    Weekday::Monday,
    Weekday::Tuesday,
    Weekday::Wednesday,
    Weekday::Thursday,
    Weekday::Friday,
];
const WEEKEND: &[Weekday] = &[Weekday::Saturday, Weekday::Sunday];

struct Step {
    at: Time,
    on: &'static [Weekday],
    celsius: f64,
}

const SCHEDULE: [Step; 6] = [
    Step {
        at: time(6, 30, 0, 0),
        on: WEEKDAYS,
        celsius: 21.0,
    },
    Step {
        at: time(8, 30, 0, 0),
        on: WEEKDAYS,
        celsius: 18.0,
    },
    Step {
        at: time(17, 0, 0, 0),
        on: WEEKDAYS,
        celsius: 21.0,
    },
    Step {
        at: time(22, 30, 0, 0),
        on: WEEKDAYS,
        celsius: 17.0,
    },
    Step {
        at: time(8, 0, 0, 0),
        on: WEEKEND,
        celsius: 21.0,
    },
    Step {
        at: time(23, 0, 0, 0),
        on: WEEKEND,
        celsius: 17.0,
    },
];

async fn thermostat_schedule(ha: Ha) -> AutomationResult {
    ha.spawn_each(SCHEDULE, follow).await
}

async fn follow(ha: Ha, step: Step) -> AutomationResult {
    loop {
        let moment = ha.wait_for_time(step.at).await;
        if step.on.contains(&moment.weekday()) {
            ha.call(&THERMOSTAT.set_temperature().temperature(step.celsius))
                .await?;
        }
    }
}
// ANCHOR_END: thermostat_schedule

#[cfg(test)]
mod tests {
    use crabode::features::ClimateFeatures;
    use crabode::jiff::civil::date;
    use crabode::testkit::{Scenario, thermostat};

    use crate::generated::services::climate::SetTemperature;

    use super::*;

    fn scenario(starting: crabode::jiff::civil::DateTime) -> Scenario {
        Scenario::new()
            .starting_at(starting, "Europe/Berlin")
            .state(THERMOSTAT, thermostat("heat").target(20.0))
            .supports(THERMOSTAT, ClimateFeatures::TARGET_TEMPERATURE)
            .automation("thermostat_schedule", thermostat_schedule)
    }

    fn set(celsius: f64) -> SetTemperature {
        THERMOSTAT.set_temperature().temperature(celsius)
    }

    // ANCHOR: thermostat_schedule_test
    #[tokio::test(start_paused = true)]
    async fn a_weekday_follows_the_weekday_schedule() {
        // Monday 2026-12-21, 06:00.
        let run = scenario(date(2026, 12, 21).at(6, 0, 0, 0)).start().await;

        run.advance(Duration::from_secs(29 * 60)).await;
        run.expect_no_calls();
        run.advance(Duration::from_secs(60)).await;
        run.expect_call(&set(21.0));

        run.advance(Duration::from_secs(2 * 3600)).await;
        run.expect_call(&set(18.0));

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_weekend_has_its_own_times_and_summer_time_does_not_move_them() {
        // Saturday 2026-03-28, 22:00. The clocks in Berlin go forward during the night.
        let run = scenario(date(2026, 3, 28).at(22, 0, 0, 0)).start().await;

        run.advance(Duration::from_secs(3600)).await;
        run.expect_call(&set(17.0));

        // 08:00 on Sunday is eight hours after 23:00, not nine: one hour was skipped.
        run.advance(Duration::from_secs(8 * 3600 - 1)).await;
        run.expect_no_calls();
        run.advance(Duration::from_secs(1)).await;
        run.expect_call(&set(21.0));

        run.finish().await;
    }
    // ANCHOR_END: thermostat_schedule_test
}
