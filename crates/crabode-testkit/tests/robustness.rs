//! The kit under hard use: threads, restarts, a loop that never waits, and the smaller things
//! (`expect_next_call`, `timeline`, `remembers`) that a test uses every day.

mod common;

use std::sync::{Arc, Barrier};

use crabode_runtime::Ha;
use crabode_runtime::runtime::BoxError;
use crabode_testkit::{Level, Scenario, off, on};

use common::*;

#[test]
fn two_scenarios_on_two_threads_keep_their_logs_apart() {
    let barrier = Arc::new(Barrier::new(2));
    let threads: Vec<_> = ["alpha", "beta"]
        .into_iter()
        .map(|who| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                passes(async move {
                    let run = Scenario::new()
                        .automation(who, move |ha: Ha| async move {
                            ha.sleep(secs(1)).await;
                            tracing::warn!(who, "said by one automation only");
                            Ok::<(), BoxError>(())
                        })
                        .start()
                        .await;
                    // Both scenarios are running (and capturing) before either logs.
                    barrier.wait();
                    run.advance(secs(2)).await;
                    let lines = run.log_lines();
                    let said: Vec<_> = lines
                        .iter()
                        .filter(|line| line.message == "said by one automation only")
                        .collect();
                    assert_eq!(said.len(), 1, "{who}: {said:?}");
                    assert_eq!(said[0].field("who"), Some(who));
                    assert!(
                        lines.iter().all(|line| line.field("automation")
                            != Some(if who == "alpha" { "beta" } else { "alpha" })),
                        "{who} saw the other's lines: {lines:?}"
                    );
                    run.expect_log(Level::WARN, "said by one automation only");
                    run.finish().await;
                });
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("a thread of a test");
    }
}

#[test]
fn a_run_after_a_finished_run_is_fine() {
    passes(async {
        scenario().start().await.finish().await;
        scenario().start().await.finish().await;
    });
}

/// The child of the next test: an automation that never waits. Does nothing unless the parent
/// asks for it, because it ends the process.
#[test]
fn hung_scenario_child() {
    if std::env::var_os("CRABODE_TESTKIT_HANG_CHILD").is_none() {
        return;
    }
    passes(async {
        let run = Scenario::new()
            .real_time_limit(secs(1))
            .automation("spinner", |_ha: Ha| async {
                loop {
                    tokio::task::yield_now().await;
                }
                #[allow(unreachable_code)]
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        run.finish().await;
    });
}

#[test]
fn an_automation_that_never_waits_ends_the_process_with_a_report() {
    let output = std::process::Command::new(std::env::current_exe().expect("this test binary"))
        .args(["hung_scenario_child", "--exact", "--nocapture"])
        .env("CRABODE_TESTKIT_HANG_CHILD", "1")
        // The environment overrides the scenario's own limit (1 s).
        .env("CRABODE_TESTKIT_REAL_TIME_LIMIT", "2")
        .output()
        .expect("the test binary can be run again");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(101), "{stderr}");
    for needle in [
        "the test is still running after 2s of real time",
        "test: hung_scenario_child",
        "raise the limit of 2s",
        "the scenario is still busy after 1 steps",
        "automations: spinner",
        "the last steps:",
        "start: spinner",
    ] {
        assert!(stderr.contains(needle), "`{needle}` is missing:\n{stderr}");
    }
}

#[test]
fn expect_next_call_takes_one_call_and_leaves_the_rest() {
    passes(async {
        let run = scenario().start().await;
        run.set(MOTION, on()).await;
        run.expect_next_call(&turn(true, HALL));
        run.expect_next_call(&turn(true, HALL_2));
        run.expect_no_calls();
        run.finish().await;
    });
}

#[test]
fn the_timeline_lists_what_happened_in_order_of_time() {
    passes(async {
        let run = scenario().start().await;
        run.set(MOTION, on()).await;
        run.advance(secs(30)).await;
        let steps = run.timeline();
        let texts: Vec<&str> = steps.iter().map(|step| step.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "start: hall",
                "set binary_sensor.hall_motion = on",
                "call  light.turn_on  light.hall",
                "call  light.turn_on  light.hall_2",
                "advance 30s",
            ]
        );
        assert!(steps.windows(2).all(|pair| pair[0].at <= pair[1].at));
        let text = run.timeline_text();
        assert!(text.starts_with("      +0s  start: hall\n"), "{text}");
        assert!(text.ends_with("advance 30s\n"), "{text}");
        run.expect_calls_in_any_order([turn(true, HALL), turn(true, HALL_2)]);
        run.finish().await;
    });
}

#[test]
fn the_timeline_also_has_the_warnings() {
    passes(async {
        let run = Scenario::new()
            .automation("noisy", |_ha: Ha| async {
                tracing::warn!("a problem");
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        assert!(
            run.timeline_text().contains("WARN  a problem"),
            "{}",
            run.timeline_text()
        );
        run.expect_log(Level::WARN, "a problem");
        run.finish().await;
    });
}

#[test]
fn remembers_puts_something_in_the_store_before_the_program_starts() {
    passes(async {
        let run = Scenario::new()
            .remembers("reader", "told", &true)
            .automation("reader", |ha: Ha| async move {
                let told: bool = ha.store().get("told")?.unwrap_or(false);
                ha.store().set("seen", &told).await?;
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        assert_eq!(run.remembered::<bool>("reader", "seen"), Some(true));
        run.finish().await;
    });
}

#[test]
fn a_failing_test_does_not_hide_its_own_message_behind_the_finish_check() {
    // The test panics before `finish`: the run is dropped while unwinding, and says nothing
    // more than the test's own failure.
    let message = failure_of(async {
        let run = scenario().start().await;
        run.set(MOTION, off()).await;
        panic!("the test's own failure");
        #[allow(unreachable_code)]
        run.finish().await;
    });
    assert_eq!(message, "the test's own failure");
}

/// The child of the next test: a check that fails. Does nothing unless the parent asks.
#[test]
fn failing_check_child() {
    if std::env::var_os("CRABODE_TESTKIT_FAILING_CHILD").is_none() {
        return;
    }
    passes(async {
        let run = scenario().start().await;
        run.expect_log(Level::WARN, "never said");
        run.finish().await;
    });
}

/// A failing check points at the line of the test, not into the kit.
#[test]
fn a_failure_points_at_the_line_of_the_test() {
    let output = std::process::Command::new(std::env::current_exe().expect("this test binary"))
        .args(["failing_check_child", "--exact"])
        .env("CRABODE_TESTKIT_FAILING_CHILD", "1")
        .output()
        .expect("the test binary can be run again");
    let stdout = String::from_utf8_lossy(&output.stdout).replace('\\', "/");
    assert!(
        stdout.contains("panicked at crates/crabode-testkit/tests/robustness.rs:"),
        "{stdout}"
    );
    assert!(stdout.contains("a line was not logged"), "{stdout}");
}
