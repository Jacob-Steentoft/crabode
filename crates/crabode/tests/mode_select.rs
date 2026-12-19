//! The `mode_select` example, tested with the kit and its fake broker.

#![cfg(feature = "mqtt")]

#[allow(dead_code)]
#[path = "../examples/mode_select.rs"]
mod mode_select;

use crabode::testkit::{Scenario, off};
use mode_select::{PORCH, porch_mode, turn_off, turn_on};

const SET: &str = "porch-automations/porch_mode/set";
const SHOWN: &str = "porch-automations/porch_mode/state";

fn porch() -> Scenario {
    Scenario::new()
        .state(PORCH, off())
        .devices_obey()
        .with_mqtt("porch-automations")
        .automation("porch_mode", porch_mode)
}

#[tokio::test(start_paused = true)]
async fn the_select_starts_in_auto_and_acts_on_a_choice() {
    let run = porch().start().await;
    assert_eq!(run.mqtt().retained(SHOWN).as_deref(), Some("auto"));
    run.expect_no_calls();

    run.mqtt().publish(SET, "on").await;
    run.expect_call(&turn_on());
    assert_eq!(run.mqtt().retained(SHOWN).as_deref(), Some("on"));

    run.mqtt().publish(SET, "off").await;
    run.expect_call(&turn_off());
    assert_eq!(run.mqtt().retained(SHOWN).as_deref(), Some("off"));

    run.mqtt().publish(SET, "auto").await;
    run.expect_no_calls();
    assert_eq!(run.mqtt().retained(SHOWN).as_deref(), Some("auto"));
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn the_choice_is_shown_again_after_a_restart_of_the_program() {
    let run = porch().start().await;
    run.mqtt().publish(SET, "off").await;
    run.expect_call(&turn_off());

    run.mqtt().discard_published();
    run.restart_program().await;
    assert_eq!(run.mqtt().retained(SHOWN).as_deref(), Some("off"));
    run.mqtt().expect_no_publish();
    run.expect_no_calls();
    run.finish().await;
}
