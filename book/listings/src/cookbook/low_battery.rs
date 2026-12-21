//! "A low-battery report".

// ANCHOR: low_battery
use crabode::jiff::civil::time;
use crabode::prelude::*;

use crate::generated::entities::sensor;

const LOW: f64 = 20.0;

fn notify(message: &str) -> ServiceCall {
    ServiceCall::new("notify", "mobile_app_alex_phone").field("message", message)
}

fn low_batteries(ha: &Ha) -> Vec<String> {
    sensor::ALL
        .iter()
        .filter_map(|id| Sensor::<f64>::from_id(*id).ok())
        .filter_map(|battery| ha.get(battery).into_value())
        .filter(|state| state.device_class() == Some("battery") && *state.value() < LOW)
        .map(|state| {
            let name = state.raw().friendly_name().unwrap_or("A battery");
            format!("{name} {:.0}%", state.value())
        })
        .collect()
}

async fn low_battery_report(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_for_time(time(9, 0, 0, 0)).await;
        let low = low_batteries(&ha);
        if !low.is_empty() {
            ha.call(&notify(&format!("Low batteries: {}", low.join(", "))))
                .await?;
        }
    }
}
// ANCHOR_END: low_battery

#[cfg(test)]
mod tests {
    use crabode::jiff::civil::date;
    use crabode::testkit::{Scenario, raw_state, reading, unavailable};

    use super::*;

    fn battery(percent: f64, name: &str) -> crabode::testkit::show::Raw {
        raw_state(&percent.to_string())
            .attr("device_class", "battery")
            .attr("unit_of_measurement", "%")
            .attr("friendly_name", name)
    }

    fn scenario() -> Scenario {
        Scenario::new()
            .starting_at(date(2026, 12, 21).at(8, 0, 0, 0), "Europe/Berlin")
            .state(
                sensor::FRONT_DOOR_BATTERY,
                battery(8.0, "Front door Battery"),
            )
            .state(
                sensor::HALL_MOTION_BATTERY,
                battery(55.0, "Hall motion Battery"),
            )
            .state(
                sensor::PORCH_MOTION_BATTERY,
                battery(15.0, "Porch motion Battery"),
            )
            .state(sensor::ALEX_PHONE_BATTERY, unavailable())
            .state(sensor::OUTDOOR_TEMPERATURE, reading(4.5))
            .automation("low_battery_report", low_battery_report)
    }

    // ANCHOR: low_battery_test
    #[tokio::test(start_paused = true)]
    async fn one_report_lists_every_battery_below_the_limit() {
        let run = scenario().start().await;

        run.advance(Duration::from_secs(3600)).await;
        run.expect_call(&notify(
            "Low batteries: Front door Battery 8%, Porch motion Battery 15%",
        ));

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_sent_when_every_battery_is_fine() {
        let run = scenario().start().await;
        run.set(
            sensor::FRONT_DOOR_BATTERY,
            battery(90.0, "Front door Battery"),
        )
        .await;
        run.set(
            sensor::PORCH_MOTION_BATTERY,
            battery(80.0, "Porch motion Battery"),
        )
        .await;

        run.advance(Duration::from_secs(3600)).await;
        run.expect_no_calls();

        run.finish().await;
    }
    // ANCHOR_END: low_battery_test
}
