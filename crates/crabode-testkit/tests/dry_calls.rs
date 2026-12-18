//! Dry-run calls, several at once.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use crabode_testkit::{Scenario, on};

use common::*;

fn dry_hall() -> Scenario {
    scenario().dry_run()
}

#[test]
fn every_dry_call_is_checked_in_any_order() {
    passes(async {
        let run = dry_hall().start().await;
        run.set(MOTION, on()).await;
        run.expect_dry_calls([turn(true, HALL_2), turn(true, HALL)]);
        run.expect_only_dry_calls([]);
        run.finish().await;
    });
}

#[test]
fn only_these_dry_calls_means_no_other_dry_call() {
    let message = failure_of(async {
        let run = dry_hall().start().await;
        run.set(MOTION, on()).await;
        run.expect_only_dry_calls([turn(true, HALL)]);
    });
    has(&message, "the automation logged more dry-run calls");
    has(&message, "light.turn_on  light.hall_2");
}

#[test]
fn only_these_dry_calls_means_nothing_was_sent() {
    let message = failure_of(async {
        let run = scenario().start().await;
        run.set(MOTION, on()).await;
        run.expect_only_dry_calls([turn(true, HALL), turn(true, HALL_2)]);
    });
    has(&message, "the calls are not what the scenario expected");
}

#[test]
fn a_dry_call_that_was_not_logged_is_a_failure() {
    let message = failure_of(async {
        let run = dry_hall().start().await;
        run.expect_dry_calls([turn(true, HALL)]);
    });
    has(&message, "the automation did not log that dry-run call");
}
