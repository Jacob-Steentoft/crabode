//! What every kind of failure says. One test per message; each pins the key lines (what was
//! expected, what happened, the steps so far), not the whole text, so that a message cannot rot
//! without a test noticing and a harmless wording change in one line costs one line to fix.
#![allow(clippy::manual_assert)]

mod common;

use crabode_runtime::Ha;
use crabode_runtime::runtime::BoxError;
use crabode_testkit::{Level, Scenario, on};

use common::*;

fn has(message: &str, needle: &str) {
    assert!(
        message.contains(needle),
        "the message should contain `{needle}`:\n{message}"
    );
}

/// The hall after motion: two calls (hall, then hall 2) at about +1 ms.
async fn after_motion() -> crabode_testkit::Run {
    let run = scenario().start().await;
    run.set(MOTION, on()).await;
    run
}

// ---- Service calls ----

#[test]
fn a_wrong_service_says_which_service() {
    let message = failure_of(async {
        let run = after_motion().await;
        run.expect_calls([turn(false, HALL), turn(true, HALL_2)]);
        run.finish().await;
    });
    has(&message, "the calls are not what the scenario expected (+");
    has(&message, "expected (in this order):");
    has(&message, "1. light.turn_off  light.hall");
    has(&message, "happened (calls not yet checked):");
    has(&message, "1. light.turn_on  light.hall   (at +");
    has(
        &message,
        "difference in call 1: service: expected light.turn_off, got light.turn_on",
    );
    has(&message, "the scenario so far:");
    has(&message, "set binary_sensor.hall_motion = on");
}

#[test]
fn a_wrong_target_says_which_entities() {
    let message = failure_of(async {
        let run = after_motion().await;
        run.expect_calls([turn(true, HALL_2), turn(true, HALL_2)]);
        run.finish().await;
    });
    has(
        &message,
        "difference in call 1: target: expected light.hall_2, got light.hall",
    );
}

#[test]
fn wrong_data_says_which_field() {
    let message = failure_of(async {
        let run = after_motion().await;
        run.expect_calls([turn(true, HALL).field("transition", 2), turn(true, HALL_2)]);
        run.finish().await;
    });
    has(
        &message,
        "difference in call 1: data.transition: expected 2, missing",
    );
}

#[test]
fn calls_in_the_wrong_order_are_told_by_position() {
    let message = failure_of(async {
        let run = after_motion().await;
        run.expect_calls([turn(true, HALL_2), turn(true, HALL)]);
        run.finish().await;
    });
    has(
        &message,
        "difference in call 1: target: expected light.hall_2, got light.hall",
    );
    has(&message, "2. light.turn_on  light.hall_2   (at +");
}

#[test]
fn a_missing_call_says_that_none_arrived() {
    let message = failure_of(async {
        let run = scenario().start().await;
        run.expect_call(&turn(true, HALL));
        run.finish().await;
    });
    has(&message, "expected (in this order):");
    has(&message, "happened: no call that was not checked");
    has(&message, "1 call(s) expected, only 0 arrived");
}

#[test]
fn an_extra_call_says_how_many_came() {
    let message = failure_of(async {
        let run = after_motion().await;
        run.expect_call(&turn(true, HALL));
        run.finish().await;
    });
    has(
        &message,
        "1 call(s) expected, but 2 arrived: the extra ones were not expected",
    );
}

#[test]
fn a_call_where_none_was_expected_says_so() {
    let message = failure_of(async {
        let run = after_motion().await;
        run.expect_no_calls();
        run.finish().await;
    });
    has(&message, "expected: no call");
    has(&message, "0 call(s) expected, but 2 arrived");
}

#[test]
fn the_next_call_that_differs_says_what_comes_after_it() {
    let message = failure_of(async {
        let run = after_motion().await;
        run.expect_next_call(&turn(true, HALL_2));
        run.finish().await;
    });
    has(&message, "the next call is not what the scenario expected");
    has(
        &message,
        "expected (the next call): light.turn_on  light.hall_2",
    );
    has(
        &message,
        "happened (the next call): light.turn_on  light.hall   (at +",
    );
    has(&message, "calls after it, not yet checked: 1");
}

#[test]
fn no_next_call_says_that_none_arrived() {
    let message = failure_of(async {
        let run = scenario().start().await;
        run.expect_next_call(&turn(true, HALL));
        run.finish().await;
    });
    has(
        &message,
        "expected (the next call): light.turn_on  light.hall",
    );
    has(
        &message,
        "happened: no call has arrived that was not checked",
    );
}

#[test]
fn a_call_that_nobody_checked_fails_at_the_end() {
    let message = failure_of(async {
        let run = after_motion().await;
        run.finish().await;
    });
    has(&message, "the scenario ended with things nobody expected");
    has(&message, "expected: nothing that the test did not mention");
    has(
        &message,
        "2 service call(s) that no `expect_call` mentioned:",
    );
    has(&message, "light.turn_on  light.hall_2   (at +");
}

// ---- The log ----

#[test]
fn a_log_line_that_is_missing_says_what_there_was() {
    let message = failure_of(async {
        let run = Scenario::new()
            .automation("quiet", |_ha: Ha| async {
                tracing::warn!("a different warning");
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        run.expect_log(Level::WARN, "refused");
        run.finish().await;
    });
    has(&message, "a line was not logged (+");
    has(&message, "expected: a WARN line that contains `refused`");
    has(
        &message,
        "happened: no such line; the WARN lines so far, the newest last:",
    );
    has(&message, "a different warning");
}

#[test]
fn a_warning_that_nobody_checked_fails_at_the_end() {
    let message = failure_of(async {
        let run = Scenario::new()
            .automation("noisy", |_ha: Ha| async {
                tracing::error!(room = "hall", "something broke");
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        run.finish().await;
    });
    has(&message, "the scenario ended with things nobody expected");
    has(
        &message,
        "1 warning(s), error(s) or dry-run call(s) that no `expect_log`",
    );
    has(&message, "ERROR +0s  something broke room=hall");
}

#[test]
fn a_line_logged_twice_leaves_the_second_one_unchecked() {
    let message = failure_of(async {
        let run = Scenario::new()
            .automation("noisy", |_ha: Ha| async {
                tracing::warn!("the lamp is slow");
                tracing::warn!("the lamp is slow");
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        run.expect_log(Level::WARN, "the lamp is slow");
        run.finish().await;
    });
    has(&message, "1 warning(s), error(s) or dry-run call(s)");
    has(&message, "the lamp is slow");
}

// ---- Dry run ----

#[test]
fn a_dry_run_call_that_differs_says_what_was_logged() {
    let message = failure_of(async {
        let run = Scenario::new()
            .state(MOTION, on())
            .dry_run()
            .automation("hall", hall)
            .start()
            .await;
        run.expect_dry_call(&turn(false, HALL));
        run.finish().await;
    });
    has(&message, "the automation did not log that dry-run call");
    has(
        &message,
        "expected: the dry-run call light.turn_off  light.hall",
    );
    has(&message, "happened: other dry-run calls, not yet checked:");
    has(&message, "1. light.turn_on  light.hall   (at +");
}

#[test]
fn no_dry_run_call_says_that_none_was_logged() {
    let message = failure_of(async {
        let run = Scenario::new()
            .dry_run()
            .automation("hall", hall)
            .start()
            .await;
        run.expect_dry_call(&turn(true, HALL));
        run.finish().await;
    });
    has(
        &message,
        "happened: the automation logged no dry-run call that was not checked",
    );
}

// ---- The automation itself ----

#[test]
fn an_automation_that_panics_is_named_with_its_message() {
    let message = failure_of(async {
        let run = Scenario::new()
            .automation("boom", |_ha: Ha| async {
                if true {
                    panic!("kaboom");
                }
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        run.finish().await;
    });
    has(&message, "the automation `boom` panicked: kaboom (+");
    has(&message, "ERROR automation panicked");
}

#[test]
fn an_automation_that_fails_is_named_with_its_error() {
    let message = failure_of(async {
        let run = Scenario::new()
            .automation("broken", |_ha: Ha| async {
                Err::<(), BoxError>("it broke".into())
            })
            .start()
            .await;
        run.finish().await;
    });
    has(&message, "the automation `broken` failed: it broke (+");
}

#[test]
fn a_failure_notes_the_automation_that_panicked() {
    let message = failure_of(async {
        let run = Scenario::new()
            .automation("boom", |_ha: Ha| async {
                if true {
                    panic!("kaboom");
                }
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        run.expect_call(&turn(true, HALL));
        run.finish().await;
    });
    has(&message, "1 call(s) expected, only 0 arrived");
    has(&message, "note: the automation `boom` panicked: kaboom");
}

#[test]
fn a_failure_notes_an_automation_that_returned() {
    let message = failure_of(async {
        let run = Scenario::new()
            .automation("done", |_ha: Ha| async { Ok::<(), BoxError>(()) })
            .start()
            .await;
        run.expect_call(&turn(true, HALL));
        run.finish().await;
    });
    has(&message, "note: the automation `done` returned at +");
    has(&message, "does not run again until the next connection");
}

// ---- The scenario itself ----

#[test]
fn waiting_for_what_never_comes_is_a_message_not_a_hang() {
    let message = failure_of(async {
        let run = scenario().start().await;
        run.fake_home_assistant().refuse_connections(true);
        run.lose_connection().await;
        run.finish().await;
    });
    has(&message, "the scenario is stuck (+");
    has(
        &message,
        "expected: the program to connect to Home Assistant again",
    );
    has(
        &message,
        "happened: it did not happen within 10m00s of scenario time",
    );
    has(&message, "the connection to Home Assistant breaks");
}

#[test]
fn a_clock_that_is_not_paused_is_refused() {
    let message = failure_of_unpaused(async {
        let run = scenario().start().await;
        run.finish().await;
    });
    has(&message, "the clock is not paused");
    has(&message, "#[tokio::test(start_paused = true)]");
}

#[test]
fn a_run_that_is_not_finished_is_refused_loudly() {
    let message = failure_of(async {
        let run = scenario().start().await;
        drop(run);
    });
    has(&message, "a `Run` was dropped without `finish().await`");
    has(&message, "End every test with `run.finish().await`");
}

#[test]
fn a_second_run_at_the_same_time_is_refused() {
    let message = failure_of(async {
        let first = scenario().start().await;
        let second = scenario().start().await;
        second.finish().await;
        first.finish().await;
    });
    has(
        &message,
        "a second `Run` was started while another is alive on this thread",
    );
    has(&message, "Finish the first");
}

#[test]
fn the_multi_threaded_runtime_is_refused_with_the_reason() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .expect("a Tokio runtime");
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(async {
            let run = scenario().start().await;
            run.finish().await;
        });
    }));
    let payload = outcome.expect_err("refused");
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .expect("a panic with text");
    has(&message, "the clock is not paused");
    has(&message, "current-thread runtime");
}
