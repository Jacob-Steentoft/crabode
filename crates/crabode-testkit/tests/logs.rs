//! The log as data: several words at once, and a capture without a scenario.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use crabode_runtime::Ha;
use crabode_runtime::runtime::BoxError;
use crabode_testkit::{Level, Scenario, capture_log};

use common::*;

fn noisy() -> Scenario {
    Scenario::new().automation("noisy", |_ha: Ha| async {
        tracing::warn!(room = "hall", "the lamp is slow");
        tracing::info!(room = "porch", "the lamp is slow");
        Ok::<(), BoxError>(())
    })
}

#[test]
fn lines_are_found_by_several_words_at_once() {
    passes(async {
        let run = noisy().start().await;
        assert_eq!(run.log_lines_with(["lamp", "room=hall"]).len(), 1);
        assert_eq!(run.log_lines_with(["lamp"]).len(), 2);
        assert_eq!(run.log_lines_with("lamp").len(), 2);
        assert_eq!(run.log_count(Level::INFO, ["lamp", "porch"]), 1);
        assert_eq!(run.log_count(Level::INFO, ["lamp", "hall"]), 0);
        let line = run.expect_log(Level::WARN, ["slow", "room=hall"]);
        assert_eq!(line.field("room"), Some("hall"));
        run.finish().await;
    });
}

#[test]
fn a_line_that_lacks_one_of_the_words_is_not_taken_and_the_failure_names_all_of_them() {
    let message = failure_of(async {
        let run = noisy().start().await;
        run.expect_warning(["slow", "room=porch"]);
    });
    has(
        &message,
        "a WARN line that contains all of `slow`, `room=porch`",
    );
}

#[test]
fn a_test_without_a_scenario_reads_what_was_logged() {
    passes(async {
        let log = capture_log();
        tracing::warn!(room = "hall", "the lamp is slow");
        tracing::debug!("not captured");
        assert_eq!(log.lines().len(), 1);
        assert_eq!(log.count(Level::WARN, ["lamp", "room=hall"]), 1);
        assert_eq!(log.count(Level::INFO, "lamp"), 0);
        assert_eq!(log.lines_with("slow")[0].field("room"), Some("hall"));
    });
}

#[test]
fn the_capture_ends_when_it_is_dropped() {
    passes(async {
        let log = capture_log();
        tracing::warn!("before");
        let lines = log.lines();
        drop(log);
        tracing::warn!("after");
        let again = capture_log();
        assert_eq!(lines.len(), 1);
        assert!(again.lines().is_empty());
    });
}

#[test]
#[allow(clippy::needless_borrows_for_generic_args)]
fn words_can_be_strings_vectors_and_slices_of_either() {
    passes(async {
        let run = noisy().start().await;
        let word = format!("room={}", "hall");
        assert_eq!(run.log_count(Level::WARN, &word), 1);
        assert_eq!(run.log_count(Level::WARN, word.clone()), 1);
        assert_eq!(run.log_count(Level::WARN, vec!["lamp", "room=hall"]), 1);
        assert_eq!(run.log_count(Level::WARN, vec![word.clone()]), 1);
        assert_eq!(run.log_count(Level::WARN, [word.clone()].as_slice()), 1);
        assert_eq!(
            run.log_count(Level::WARN, [word.clone(), "lamp".to_owned()]),
            1
        );
        run.expect_warning(&format!("room={}", "hall"));
        run.finish().await;
    });
}

#[test]
fn matching_is_case_sensitive() {
    passes(async {
        let run = noisy().start().await;
        assert_eq!(run.log_count(Level::WARN, "Lamp"), 0);
        run.expect_warning("lamp");
        run.finish().await;
    });
}

#[test]
fn an_empty_list_of_words_is_refused() {
    let message = failure_of(async {
        let run = noisy().start().await;
        let none: [&str; 0] = [];
        let _ = run.log_count(Level::WARN, none);
    });
    has(&message, "an empty list of words");
}

#[test]
fn a_capture_during_a_run_is_refused_so_that_the_run_keeps_its_lines() {
    let message = failure_of(async {
        let run = noisy().start().await;
        let _log = capture_log();
        run.finish().await;
    });
    has(&message, "`capture_log` was called while a `Run` is alive");
}

#[test]
fn a_run_is_refused_during_a_capture() {
    let message = failure_of(async {
        let _log = capture_log();
        let run = noisy().start().await;
        run.finish().await;
    });
    has(
        &message,
        "`Scenario::start` was called while a `capture_log` is alive",
    );
}

#[test]
fn a_run_may_start_after_the_capture_is_dropped() {
    passes(async {
        drop(capture_log());
        let run = noisy().start().await;
        run.expect_warning("lamp");
        run.finish().await;
    });
}
