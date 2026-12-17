//! The kit's own tests: what it does, on a tiny fictional home.

mod common;

use crabode_runtime::Ha;
use crabode_runtime::runtime::BoxError;
use crabode_runtime::service::ServiceCall;
use crabode_testkit::{Scenario, call, off, on, raw_state, reading, unavailable};

use common::*;

#[tokio::test(start_paused = true)]
async fn the_scenario_in_the_words_of_the_story() {
    let run = scenario().start().await;
    run.set(MOTION, on()).await;
    run.expect_calls([call(&turn(true, HALL)), call(&turn(true, HALL_2))]);
    assert_eq!(run.state(HALL), "on");

    run.set(MOTION, off()).await;
    run.expect_nothing_for(secs(119)).await;
    run.advance(secs(2)).await;
    run.expect_call(&ServiceCall::new("light", "turn_off").target([HALL, HALL_2]));
    assert_eq!(run.state(HALL_2), "off");
    run.expect_nothing_for(secs(3600)).await;
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn the_order_of_entities_in_a_target_does_not_matter_and_one_is_one_point_zero() {
    let run = scenario().start().await;
    run.set(MOTION, on()).await;
    run.take_next_call();
    run.take_next_call();
    run.set(MOTION, off()).await;
    run.advance(secs(121)).await;
    run.expect_call(&ServiceCall::new("light", "turn_off").target([HALL_2, HALL]));
    run.finish().await;

    let run = Scenario::new()
        .state(HALL, off())
        .home_reacts(|_, _| crabode_runtime::testing::CallReply::Done)
        .automation("fade", |ha: Ha| async move {
            ha.call(
                &ServiceCall::new("light", "turn_on")
                    .target(HALL)
                    .field("transition", 1.0),
            )
            .await?;
            Ok::<(), BoxError>(())
        })
        .lenient()
        .start()
        .await;
    run.expect_call(
        &ServiceCall::new("light", "turn_on")
            .target(HALL)
            .field("transition", 1),
    );
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn calls_in_any_order() {
    let run = scenario().start().await;
    run.set(MOTION, on()).await;
    run.expect_calls_in_any_order([turn(true, HALL_2), turn(true, HALL)]);
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn simultaneous_changes_arrive_as_one() {
    let run = scenario().start().await;
    run.set_together(|home| {
        home.set(MOTION, on()).set(TEMPERATURE, reading(30.0));
    })
    .await;
    run.expect_calls([turn(true, HALL), turn(true, HALL_2)]);
    assert_eq!(run.state(TEMPERATURE), "30");
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_deaf_lamp_and_an_unavailable_one_do_not_follow_and_hear_again() {
    let run = scenario().start().await;
    run.stop_obeying(HALL);
    run.set(HALL_2, unavailable()).await;
    run.set(MOTION, on()).await;
    run.take_next_call();
    run.take_next_call();
    assert_eq!(run.state(HALL), "off");
    assert_eq!(run.state(HALL_2), "unavailable");

    run.obey_again(HALL);
    run.set(MOTION, off()).await;
    run.advance(secs(121)).await;
    run.expect_call(&ServiceCall::new("light", "turn_off").target([HALL, HALL_2]));
    run.set(MOTION, on()).await;
    run.expect_calls([turn(true, HALL), turn(true, HALL_2)]);
    assert_eq!(run.state(HALL), "on");
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_restart_of_home_assistant_in_steps() {
    let run = scenario().start().await;
    // While Home Assistant starts, the lamps are only restored from the registry.
    run.restart_home_assistant([MOTION]).await;
    run.advance(secs(60)).await;
    run.home_assistant_running().await;
    run.advance(secs(60)).await;
    run.expect_no_calls();
    run.integration_loaded(MOTION).await;
    run.set(MOTION, on()).await;
    run.expect_calls([turn(true, HALL), turn(true, HALL_2)]);
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn the_program_restarts_with_what_the_store_kept() {
    let run = Scenario::new()
        .automation("counter", |ha: Ha| async move {
            let n: u32 = ha.store().get("starts")?.unwrap_or(0);
            ha.store().set("starts", &(n + 1)).await?;
            Ok::<(), BoxError>(())
        })
        .start()
        .await;
    assert_eq!(run.remembered::<u32>("counter", "starts"), Some(1));
    run.restart_program().await;
    run.restart_program().await;
    assert_eq!(run.remembered::<u32>("counter", "starts"), Some(3));
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn the_state_of_an_entity_can_be_raw_and_numbers_are_typed() {
    let run = Scenario::new()
        .state(PLUG, raw_state("on").attr("power", 12))
        .state(TEMPERATURE, 19.25)
        .start()
        .await;
    assert_eq!(run.state(PLUG), "on");
    assert_eq!(run.attribute::<u32>(PLUG, "power"), Some(12));
    assert_eq!(
        run.attribute::<String>(TEMPERATURE, "unit_of_measurement"),
        None
    );
    assert_eq!(run.state(TEMPERATURE), "19.25");
    run.finish().await;
}
