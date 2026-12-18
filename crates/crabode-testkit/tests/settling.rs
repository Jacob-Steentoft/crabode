//! The core promises of the kit, each at its edge: what one settle covers, the order in which
//! `advance` lets timers go off, how targets compare, and what `finish` counts.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crabode_runtime::Ha;
use crabode_runtime::entity::Light;
use crabode_runtime::ids::AreaId;
use crabode_runtime::runtime::BoxError;
use crabode_runtime::service::{ServiceCall, Target};
use crabode_testkit::{Level, Scenario, off, on};

use common::*;

const PORCH: Light = Light::new("light.porch");
const GARDEN: Light = Light::new("light.garden");

fn turn_on(lamp: Light) -> ServiceCall {
    ServiceCall::new("light", "turn_on").target(lamp)
}

/// Starting costs no virtual time but the one settle (the check of the paused clock waits for
/// nothing).
#[tokio::test(start_paused = true)]
async fn starting_takes_one_millisecond_of_the_scenario() {
    let run = Scenario::new().start().await;
    assert_eq!(run.now(), Duration::from_millis(1));
    run.advance(Duration::ZERO).await;
    assert_eq!(
        run.now(),
        Duration::from_millis(2),
        "advance(0) is a settle"
    );
    run.finish().await;
}

/// The automation's timer ends exactly when the settle does: its call is seen in the same step,
/// and a change the test makes next cannot overtake it.
#[tokio::test(start_paused = true)]
async fn a_timer_that_ends_on_the_tick_of_the_settle_is_seen_in_that_step() {
    let run = Scenario::new()
        .state(MOTION, off())
        .state(PORCH, off())
        .automation("quick", |ha: Ha| async move {
            ha.wait_until(MOTION.on()).await;
            ha.sleep(Duration::from_millis(1)).await;
            // What the motion sensor shows when the timer ends.
            let still = ha
                .get_raw(MOTION.id())
                .is_some_and(|state| state.state == "on");
            if still {
                ha.call(&turn_on(PORCH)).await?;
            }
            Ok::<(), BoxError>(())
        })
        .lenient()
        .start()
        .await;
    run.set(MOTION, on()).await;
    run.expect_call(&turn_on(PORCH));
    run.set(MOTION, off()).await;
    run.expect_no_calls();
    run.finish().await;
}

/// Two timers a millisecond apart are two steps of the automation, in their order, and the
/// test can tell the order from the times.
#[tokio::test(start_paused = true)]
async fn advance_lets_timers_go_off_in_order_of_time() {
    let run = Scenario::new()
        .automation("one", |ha: Ha| async move {
            ha.sleep(Duration::from_millis(5001)).await;
            ha.call(&turn_on(GARDEN)).await?;
            Ok::<(), BoxError>(())
        })
        .automation("two", |ha: Ha| async move {
            ha.sleep(Duration::from_secs(5)).await;
            ha.call(&turn_on(PORCH)).await?;
            Ok::<(), BoxError>(())
        })
        .lenient()
        .start()
        .await;
    run.advance(secs(10)).await;
    let first = run.expect_next_call(&turn_on(PORCH));
    let second = run.expect_next_call(&turn_on(GARDEN));
    assert_eq!(second.checked_sub(first).unwrap(), Duration::from_millis(1));
    run.finish().await;
}

/// Areas, devices and labels are sets, as entities are: the order does not matter.
#[tokio::test(start_paused = true)]
async fn area_targets_compare_as_sets() {
    const PORCH_AREA: AreaId = AreaId::new("porch");
    const GARDEN_AREA: AreaId = AreaId::new("garden");
    let run = Scenario::new()
        .automation("areas", |ha: Ha| async move {
            ha.call(
                &ServiceCall::new("light", "turn_off")
                    .target(Target::new().area(PORCH_AREA).area(GARDEN_AREA)),
            )
            .await?;
            Ok::<(), BoxError>(())
        })
        .start()
        .await;
    run.expect_call(
        &ServiceCall::new("light", "turn_off")
            .target(Target::new().area(GARDEN_AREA).area(PORCH_AREA)),
    );
    run.finish().await;
}

/// A connection that drops by itself is a warning the test has to mention, even when the test
/// breaks the connection on purpose later (which it does not have to mention).
#[test]
fn only_the_warning_of_the_break_the_kit_made_is_taken() {
    let message = failure_of(async {
        let run = Scenario::new().start().await;
        run.fake_home_assistant().drop_connection();
        run.advance(secs(30)).await;
        run.lose_connection().await;
        run.finish().await;
    });
    assert!(
        message.contains("1 warning(s), error(s) or dry-run call(s)"),
        "{message}"
    );
    assert!(message.contains("generation ended"), "{message}");
}

/// `states` gives several entities the same start, and the fake home can be prepared before
/// the start.
#[tokio::test(start_paused = true)]
async fn several_entities_at_once_and_the_fake_before_the_start() {
    let scenario =
        Scenario::new()
            .states([PORCH, GARDEN], on())
            .automation("off", |ha: Ha| async move {
                ha.call(&ServiceCall::new("light", "turn_off").target([PORCH, GARDEN]))
                    .await?;
                Ok::<(), BoxError>(())
            });
    scenario
        .fake_home_assistant()
        .refuse_next_call("home_assistant_error", "the bridge did not answer");
    let run = scenario.start().await;
    run.expect_call(&ServiceCall::new("light", "turn_off").target([GARDEN, PORCH]));
    run.expect_log(Level::ERROR, "automation failed");
    assert_eq!(run.state(PORCH), "on");
    // The runtime starts it again after its wait, and the second call goes through.
    run.advance(secs(10)).await;
    run.expect_call(&ServiceCall::new("light", "turn_off").target([GARDEN, PORCH]));
    run.finish().await;
}

/// Starts a chain of tasks: the first sleeps for the 1 ms that a settle sleeps, and every one
/// hands over to the next, five hand-overs in all. True when the last has run.
fn chain_woken_by_the_tick() -> Arc<AtomicBool> {
    let done = Arc::new(AtomicBool::new(false));
    let (first, mut receiver) = tokio::sync::mpsc::channel::<()>(1);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1)).await;
        first.send(()).await.ok();
    });
    for _ in 0..4 {
        let (sender, next) = tokio::sync::mpsc::channel::<()>(1);
        let mut previous = std::mem::replace(&mut receiver, next);
        tokio::spawn(async move {
            previous.recv().await;
            sender.send(()).await.ok();
        });
    }
    let flag = Arc::clone(&done);
    tokio::spawn(async move {
        receiver.recv().await;
        flag.store(true, Ordering::SeqCst);
    });
    done
}

/// The three `settle`s give the same promise: a chain of hand-overs that the tick of the settle
/// itself starts has run when they return.
#[tokio::test(start_paused = true)]
async fn the_fakes_settle_runs_the_chain_that_its_own_tick_starts() {
    let done = chain_woken_by_the_tick();
    crabode_runtime::testing::FakeHa::new().settle().await;
    assert!(done.load(Ordering::SeqCst), "FakeHa::settle");
}

#[tokio::test(start_paused = true)]
async fn the_brokers_settle_runs_the_chain_that_its_own_tick_starts() {
    let done = chain_woken_by_the_tick();
    crabode_mqtt::testing::FakeBroker::new().settle().await;
    assert!(done.load(Ordering::SeqCst), "FakeBroker::settle");
}

#[tokio::test(start_paused = true)]
async fn the_runs_settle_runs_the_chain_that_its_own_tick_starts() {
    let run = Scenario::new().start().await;
    let done = chain_woken_by_the_tick();
    run.settle().await;
    assert!(done.load(Ordering::SeqCst), "Run::settle");
    run.finish().await;
}
