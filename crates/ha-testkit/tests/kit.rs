//! The kit's own tests: what it checks, what it prints when a check fails, and the rules
//! that keep tests deterministic. Fictional entities, a tiny automation.

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use ha_runtime::Ha;
use ha_runtime::entity::{BinarySensor, Light, Sensor, Switch};
use ha_runtime::runtime::BoxError;
use ha_runtime::service::ServiceCall;
use ha_testkit::{Level, Scenario, call, off, on, raw, reading, unavailable};

const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
const HALL: Light = Light::new("light.hall");
const HALL_2: Light = Light::new("light.hall_2");
const TEMPERATURE: Sensor<f64> = Sensor::new("sensor.hall_temperature");
const PLUG: Switch = Switch::new("switch.hall_plug");

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn turn(on: bool, lamp: Light) -> ServiceCall {
    ServiceCall::new("light", if on { "turn_on" } else { "turn_off" }).target(lamp)
}

/// Motion: both lamps on. Two minutes without motion: both off.
async fn hall(ha: Ha) -> Result<(), BoxError> {
    loop {
        ha.wait_until(MOTION.on()).await;
        ha.call(&turn(true, HALL)).await?;
        ha.call(&turn(true, HALL_2)).await?;
        ha.wait_until(MOTION.off()).for_at_least(secs(120)).await;
        ha.call(&ServiceCall::new("light", "turn_off").target([HALL, HALL_2]))
            .await?;
    }
}

fn scenario() -> Scenario {
    Scenario::new()
        .state(MOTION, off())
        .state(HALL, off())
        .state(HALL_2, off())
        .state(TEMPERATURE, reading(20.5).unit("°C"))
        .devices_obey()
        .automation("hall", hall)
}

/// What a test that fails says, as text. Runs the body on a paused clock of its own.
fn failure_of(body: impl Future<Output = ()>) -> String {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("a Tokio runtime");
    let outcome = catch_unwind(AssertUnwindSafe(|| runtime.block_on(body)));
    let payload = outcome.expect_err("the body was meant to fail");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .expect("a panic with text")
}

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
    run.take_call();
    run.take_call();
    run.set(MOTION, off()).await;
    run.advance(secs(121)).await;
    run.expect_call(&ServiceCall::new("light", "turn_off").target([HALL_2, HALL]));
    run.finish().await;

    let run = Scenario::new()
        .state(HALL, off())
        .react(|_, _| ha_runtime::testing::CallReply::Done)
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
    run.deafen(HALL);
    run.set(HALL_2, unavailable()).await;
    run.set(MOTION, on()).await;
    run.take_call();
    run.take_call();
    assert_eq!(run.state(HALL), "off");
    assert_eq!(run.state(HALL_2), "unavailable");

    run.hear_again(HALL);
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
    run.restart_ha([MOTION]).await;
    run.advance(secs(60)).await;
    run.ha_running().await;
    run.advance(secs(60)).await;
    run.expect_no_calls();
    run.loaded(MOTION).await;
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

#[test]
fn a_line_that_is_logged_twice_is_a_line_that_was_not_said_once() {
    let message = failure_of(async {
        let run = Scenario::new()
            .automation("noisy", |_ha: Ha| async {
                tracing::warn!(room = "hall", "the lamp is slow");
                tracing::warn!(room = "hall", "the lamp is slow");
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        let line = run.expect_log(Level::WARN, "the lamp is slow");
        assert_eq!(line.field("room"), Some("hall"));
        run.finish().await;
    });
    assert!(
        message.contains("1 warning(s), error(s) or dry-run call(s)"),
        "{message}"
    );
    assert!(message.contains("the lamp is slow room=hall"), "{message}");
}

// ---- What a failure says ----

#[test]
fn a_call_that_differs_says_where() {
    let message = failure_of(async {
        let run = scenario().start().await;
        run.set(MOTION, on()).await;
        run.advance(secs(125)).await;
        run.expect_calls([call(&turn(true, HALL)), call(&turn(true, HALL_2))]);
        run.set(MOTION, off()).await;
        run.advance(secs(125)).await;
        run.expect_call(
            &ServiceCall::new("light", "turn_off")
                .target(HALL)
                .field("transition", 1),
        );
        run.finish().await;
    });
    println!("{message}");
    assert!(
        message.starts_with("the calls are not what the scenario expected"),
        "{message}"
    );
    assert!(
        message.contains("1. light.turn_off  light.hall  {\"transition\":1}"),
        "{message}"
    );
    assert!(
        message.contains("light.hall, light.hall_2   (at +"),
        "{message}"
    );
    assert!(
        message.contains("target: expected light.hall, got light.hall, light.hall_2"),
        "{message}"
    );
    assert!(
        message.contains("data.transition: expected 1, missing"),
        "{message}"
    );
    assert!(message.contains("the scenario so far:"), "{message}");
    assert!(
        message.contains("set binary_sensor.hall_motion = off"),
        "{message}"
    );
}

#[test]
fn a_missing_call_and_an_extra_call_are_told_apart() {
    let missing = failure_of(async {
        let run = scenario().start().await;
        run.expect_call(&turn(true, HALL));
        run.finish().await;
    });
    assert!(
        missing.contains("1 call(s) expected, only 0 arrived"),
        "{missing}"
    );

    let extra = failure_of(async {
        let run = scenario().start().await;
        run.set(MOTION, on()).await;
        run.expect_call(&turn(true, HALL));
        run.finish().await;
    });
    assert!(
        extra.contains("1 call(s) expected, but 2 arrived"),
        "{extra}"
    );
}

#[test]
fn a_call_nobody_expected_fails_at_the_end() {
    let message = failure_of(async {
        let run = scenario().start().await;
        run.set(MOTION, on()).await;
        run.finish().await;
    });
    assert!(
        message.contains("the scenario ended with things nobody expected"),
        "{message}"
    );
    assert!(
        message.contains("2 call(s) that no `expect_call` mentioned"),
        "{message}"
    );
    assert!(message.contains("light.turn_on  light.hall"), "{message}");
}

#[test]
fn an_unexpected_warning_fails_at_the_end_unless_the_scenario_is_lenient() {
    let noisy = |lenient: bool| async move {
        let mut scenario = Scenario::new().automation("noisy", |_ha: Ha| async {
            tracing::error!("something broke");
            Ok::<(), BoxError>(())
        });
        if lenient {
            scenario = scenario.lenient();
        }
        scenario.start().await.finish().await;
    };
    let message = failure_of(noisy(false));
    assert!(message.contains("ERROR"), "{message}");
    assert!(message.contains("something broke"), "{message}");

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("a Tokio runtime");
    runtime.block_on(noisy(true));
}

#[test]
fn a_run_that_is_not_finished_is_an_error() {
    let message = failure_of(async {
        let run = scenario().start().await;
        drop(run);
    });
    assert!(message.contains("without `finish().await`"), "{message}");
}

#[test]
fn an_expected_log_line_that_is_missing_shows_what_there_was() {
    let message = failure_of(async {
        let run = Scenario::new()
            .automation("quiet", |_ha: Ha| async {
                tracing::info!("all is well");
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        run.expect_log(Level::WARN, "refused");
        run.finish().await;
    });
    assert!(
        message.contains("expected a WARN line that contains: refused"),
        "{message}"
    );
}

#[test]
fn a_loop_that_never_waits_is_caught_by_the_watchdog_not_tested_here() {
    // The watchdog ends the whole process after 20 s of real time, so it cannot be a test
    // that passes. What can be checked: arming it and finishing disarms it.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("a Tokio runtime");
    runtime.block_on(async {
        let run = Scenario::new().start().await;
        run.finish().await;
    });
}

#[tokio::test(start_paused = true)]
async fn the_state_of_an_entity_can_be_raw_and_numbers_are_typed() {
    let run = Scenario::new()
        .state(PLUG, raw("on").attr("power", 12))
        .state(TEMPERATURE, 19.25)
        .start()
        .await;
    assert_eq!(run.state(PLUG), "on");
    assert_eq!(run.attr::<u32>(PLUG, "power"), Some(12));
    assert_eq!(run.attr::<String>(TEMPERATURE, "unit_of_measurement"), None);
    assert_eq!(run.state(TEMPERATURE), "19.25");
    run.finish().await;
}
