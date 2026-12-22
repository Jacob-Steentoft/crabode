//! The `connect` example: which automations are live, and its automation tested with the kit.

#[allow(dead_code)]
#[path = "../examples/connect.rs"]
mod connect;

use std::assert_matches;
use std::time::Duration;

use connect::{PORCH, lights_out, live_automations, runtime, turn_off};
use crabode::runtime::{BuildError, Runtime};
use crabode::testing::FakeHa;
use crabode::testkit::{Scenario, off, on};

#[test]
fn live_automations_are_a_comma_separated_list() {
    assert_eq!(live_automations(None), Vec::<String>::new());
    assert_eq!(live_automations(Some("  ")), Vec::<String>::new());
    assert_eq!(
        live_automations(Some("lights_out, porch_light,")),
        ["lights_out", "porch_light"]
    );
}

#[test]
fn a_live_automation_that_does_not_exist_is_refused_with_the_names_there_are() {
    let builder = Runtime::builder().connector(FakeHa::new().connector());
    let error = runtime(builder, vec!["lights_off".to_owned()]).unwrap_err();
    assert_matches!(
        error,
        BuildError::UnknownAutomation { name, known, .. }
            if name == "lights_off" && known == ["lights_out"],
    );

    let builder = Runtime::builder().connector(FakeHa::new().connector());
    assert!(runtime(builder, vec!["lights_out".to_owned()]).is_ok());
}

#[tokio::test(start_paused = true)]
async fn the_porch_light_is_turned_off_after_eight_hours() {
    let run = Scenario::new()
        .state(PORCH, off())
        .automation("lights_out", lights_out)
        .start()
        .await;
    run.set(PORCH, on()).await;
    run.expect_nothing_for(Duration::from_secs(8 * 3600 - 1))
        .await;
    run.advance(Duration::from_secs(2)).await;
    run.expect_call(&turn_off());
    run.finish().await;
}
