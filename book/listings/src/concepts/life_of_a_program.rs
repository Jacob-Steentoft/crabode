//! The listings of "The life of a program" (3.10).

#![allow(dead_code)]

use std::time::Duration;

use crabode::entity::BinarySensor;
use crabode::prelude::*;

use crate::generated::entities::{binary_sensor, light};
use crate::generated::prelude::*;

const PORCH_MOTION: BinarySensor = binary_sensor::PORCH_MOTION;
const PORCH: Light = light::PORCH;

// ANCHOR: porch_light
async fn porch_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(PORCH_MOTION.on()).await;
        ha.call(&PORCH.turn_on()).await?;
        ha.wait_until(PORCH_MOTION.off()).await;
        ha.call(&PORCH.turn_off()).await?;
    }
}
// ANCHOR_END: porch_light

// ANCHOR: flaky
#[allow(clippy::panic)]
async fn flaky(ha: Ha) -> AutomationResult {
    let starts: u32 = ha.store().get("starts")?.unwrap_or(0);
    ha.store().set("starts", &(starts + 1)).await?;
    match starts {
        0 => Err("the lamp does not answer".into()),
        1 => panic!("an unexpected state"),
        _ => {
            tracing::info!("running");
            ha.sleep(Duration::from_hours(1)).await;
            Ok(())
        }
    }
}
// ANCHOR_END: flaky

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use crabode::runtime::BuildError;
    use crabode::testing::FakeHa;
    use crabode::testkit::{Level, Scenario, call, off, on};

    use super::*;

    // ANCHOR: test_restart_after_error
    #[tokio::test(start_paused = true)]
    async fn an_automation_that_fails_is_started_again_after_a_wait() {
        let run = Scenario::new()
            .state(PORCH_MOTION, off())
            .automation("porch_light", porch_light)
            .start()
            .await;

        run.refuse_next_call();
        run.set(PORCH_MOTION, on()).await;
        run.expect_log(
            Level::ERROR,
            ["automation failed", "automation=porch_light"],
        );
        run.expect_log(Level::INFO, ["will be started again", "retry_in=1s"]);

        run.advance(Duration::from_secs(1)).await;
        run.expect_calls([call(&PORCH.turn_on()), call(&PORCH.turn_on())]);
        run.finish().await;
    }
    // ANCHOR_END: test_restart_after_error

    // ANCHOR: test_flaky
    #[tokio::test(start_paused = true)]
    async fn an_error_and_a_panic_are_logged_and_the_backoff_doubles() {
        let run = Scenario::new().automation("flaky", flaky).start().await;

        run.expect_log(
            Level::ERROR,
            ["automation failed", "the lamp does not answer"],
        );
        run.expect_log(Level::INFO, "retry_in=1s");
        run.advance(Duration::from_secs(1)).await;

        run.expect_log(Level::ERROR, ["automation panicked", "an unexpected state"]);
        run.expect_log(Level::INFO, "retry_in=2s");
        run.advance(Duration::from_secs(2)).await;

        run.expect_log(Level::INFO, "running");
        run.finish().await;
    }
    // ANCHOR_END: test_flaky

    // ANCHOR: test_reconnect
    #[tokio::test(start_paused = true)]
    async fn after_a_reconnect_the_automation_starts_again_and_reads_the_world_as_it_is() {
        let run = Scenario::new()
            .state(PORCH_MOTION, on())
            .automation("porch_light", porch_light)
            .start()
            .await;
        run.expect_calls([call(&PORCH.turn_on())]);

        run.lose_connection().await;

        run.expect_log(Level::INFO, ["generation started", "generation=2"]);
        run.expect_calls([call(&PORCH.turn_on())]);
        run.finish().await;
    }
    // ANCHOR_END: test_reconnect

    // ANCHOR: test_home_assistant_restart
    #[tokio::test(start_paused = true)]
    async fn the_program_waits_for_home_assistant_to_be_running_and_its_entities_loaded() {
        let run = Scenario::new()
            .state(PORCH_MOTION, on())
            .automation("porch_light", porch_light)
            .start()
            .await;
        run.expect_calls([call(&PORCH.turn_on())]);

        run.restart_home_assistant([PORCH_MOTION]).await;
        run.home_assistant_running().await;
        run.expect_no_calls();

        run.integration_loaded(PORCH_MOTION).await;
        run.expect_calls([call(&PORCH.turn_on())]);
        run.finish().await;
    }
    // ANCHOR_END: test_home_assistant_restart

    // ANCHOR: test_unknown_name
    #[test]
    fn a_name_that_no_automation_has_is_refused_when_the_runtime_is_built() {
        let error = Runtime::builder()
            .connector(FakeHa::new().connector())
            .automation("porch_light", porch_light)
            .dry_run_except(["porch_lite"])
            .build()
            .unwrap_err();

        assert_matches!(error, BuildError::UnknownAutomation { .. });
        assert_eq!(
            error.to_string(),
            "`dry_run_except` names `porch_lite`, which no automation is registered under \
             (the automations are `porch_light`)"
        );
    }
    // ANCHOR_END: test_unknown_name

    #[tokio::test(start_paused = true)]
    async fn a_dry_run_logs_the_call_and_sends_nothing() {
        let run = Scenario::new()
            .dry_run()
            .state(PORCH_MOTION, on())
            .automation("porch_light", porch_light)
            .start()
            .await;

        let lines = run.log_lines_with("dry run: service call not sent");
        let [line] = lines.as_slice() else {
            panic!("one dry-run line");
        };
        assert_eq!(line.field("service"), Some("turn_on"));
        assert_eq!(
            line.field("target"),
            Some(r#"{"entity_id":["light.porch"]}"#)
        );
        assert_eq!(line.field("data"), Some("{}"));
        run.expect_only_dry_calls([call(&PORCH.turn_on())]);
        run.finish().await;
    }
}
