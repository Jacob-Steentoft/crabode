//! `testing::within`: the limit of virtual time and the guard in real time.

#![allow(clippy::expect_used)]

use std::process::Command;
use std::time::{Duration, Instant};

use crabode_runtime::testing::{within, within_real};

#[tokio::test(start_paused = true)]
async fn a_future_that_finishes_in_time_gives_its_output() {
    let answer = within(Duration::from_secs(60), async {
        tokio::time::sleep(Duration::from_secs(30)).await;
        7
    })
    .await;
    assert_eq!(answer, 7);
}

/// The message names this file as the compiler writes it (`file!()`: with `\` on Windows).
#[tokio::test(start_paused = true)]
async fn a_future_that_waits_too_long_fails_the_test_and_names_the_place() {
    let result = tokio::spawn(within(
        Duration::from_secs(60),
        tokio::time::sleep(Duration::from_secs(61)),
    ))
    .await;
    let error = result.expect_err("the wait is too long");
    let payload = error.into_panic();
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
        })
        .expect("a text panic");
    assert!(message.contains(file!()), "{message}");
    assert!(message.contains("60s of virtual time"), "{message}");
}

#[tokio::test(start_paused = true)]
async fn a_future_that_waits_for_ever_fails_at_once_on_the_paused_clock() {
    let began = Instant::now();
    let result = tokio::spawn(within(
        Duration::from_secs(3600),
        std::future::pending::<()>(),
    ))
    .await;
    assert!(result.is_err_and(|error| error.is_panic()));
    assert!(began.elapsed() < Duration::from_secs(5));
}

/// The guard is disarmed when the future completes or is dropped: a real limit of a tenth
/// of a second does not end this process half a second later.
#[tokio::test]
async fn the_guard_is_disarmed_when_the_future_completes_or_is_dropped() {
    within_real(Duration::from_secs(60), Duration::from_millis(100), async {
    })
    .await;
    {
        let dropped = within_real(
            Duration::from_secs(60),
            Duration::from_millis(100),
            std::future::pending::<()>(),
        );
        // Polled once, so that it is armed, and then dropped.
        let mut dropped = Box::pin(dropped);
        let _ = tokio::time::timeout(Duration::from_millis(10), dropped.as_mut()).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
}

/// The test that hangs: only run by the test below, in a process of its own.
#[tokio::test(start_paused = true)]
async fn hangs_for_real_child_only() {
    if std::env::var_os("CRABODE_RUNTIME_WITHIN_CHILD").is_none() {
        return;
    }
    within_real(
        Duration::from_secs(3600),
        Duration::from_millis(500),
        async {
            // Never really waits: the paused clock cannot move, and no timeout can fire.
            loop {
                tokio::task::yield_now().await;
            }
        },
    )
    .await;
}

#[test]
fn a_future_that_never_really_waits_ends_the_process_with_a_message() {
    let output = Command::new(std::env::current_exe().expect("the test binary"))
        // Without `--nocapture`: the message must be visible in a normal `cargo test`.
        .args(["--exact", "hangs_for_real_child_only"])
        .env("CRABODE_RUNTIME_WITHIN_CHILD", "1")
        .output()
        .expect("the child process");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(101), "{stderr}");
    assert!(stderr.contains(file!()), "{stderr}");
    assert!(stderr.contains("still running"), "{stderr}");
}

/// Runs the test binary again for one test, with the real-time limit variable set.
fn run_child(test: &str, limit: &str) -> std::process::Output {
    Command::new(std::env::current_exe().expect("the test binary"))
        .args(["--exact", test])
        .env("CRABODE_RUNTIME_WITHIN_CHILD", "1")
        .env("CRABODE_TESTKIT_REAL_TIME_LIMIT", limit)
        .output()
        .expect("the child process")
}

/// The limit of the call is 1 hour; the variable says 1 second.
#[tokio::test(start_paused = true)]
async fn hangs_for_real_with_a_long_limit_child_only() {
    if std::env::var_os("CRABODE_RUNTIME_WITHIN_CHILD").is_none() {
        return;
    }
    within(Duration::from_secs(3600), async {
        loop {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[test]
fn the_environment_overrides_the_real_time_limit() {
    let began = Instant::now();
    let output = run_child("hangs_for_real_with_a_long_limit_child_only", "1");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(101), "{stderr}");
    assert!(stderr.contains("after 1s of real time"), "{stderr}");
    assert!(began.elapsed() < Duration::from_secs(15), "{stderr}");
}

#[test]
fn a_limit_that_is_not_a_number_is_refused_with_its_name() {
    let output = run_child("hangs_for_real_with_a_long_limit_child_only", "soon");
    // The panic message of a test goes to its captured output, which the harness prints on stdout.
    let stderr = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.status.success());
    assert!(
        stderr.contains("CRABODE_TESTKIT_REAL_TIME_LIMIT is `soon`"),
        "{stderr}"
    );
}

/// With `off`, a future that really waits for longer than the limit would have been is left
/// alone.
#[tokio::test(start_paused = true)]
async fn waits_for_real_child_only() {
    if std::env::var_os("CRABODE_RUNTIME_WITHIN_CHILD").is_none() {
        return;
    }
    within_real(
        Duration::from_secs(3600),
        Duration::from_millis(100),
        async {
            let began = Instant::now();
            while began.elapsed() < Duration::from_millis(800) {
                tokio::task::yield_now().await;
            }
        },
    )
    .await;
}

#[test]
fn off_takes_the_guard_away() {
    let output = run_child("waits_for_real_child_only", "off");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
}
