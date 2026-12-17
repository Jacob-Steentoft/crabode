//! `Cooldown` on Tokio's paused clock.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::time::Duration;

use crabode_runtime::Cooldown;
use tokio::time::{advance, sleep};

const MINUTE: Duration = Duration::from_secs(60);
const SECOND: Duration = Duration::from_secs(1);
const MILLISECOND: Duration = Duration::from_millis(1);

/// Runs a test with a time limit on the paused clock, so that a regression fails instead of
/// hanging.
async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(1000 * 24 * 3600), test)
        .await
        .expect("the test did not finish in time")
}

#[tokio::test(start_paused = true)]
async fn the_first_goes_through_and_then_nothing_until_the_period_is_over() {
    within(async {
        let cooldown = Cooldown::new(MINUTE);
        assert_eq!(cooldown.period(), MINUTE);
        assert!(!cooldown.is_cooling());
        assert_eq!(cooldown.remaining(), None);

        assert!(cooldown.ready());
        assert!(cooldown.is_cooling());
        assert_eq!(cooldown.remaining(), Some(MINUTE));
        assert!(!cooldown.ready());

        advance(MINUTE.checked_sub(MILLISECOND).unwrap()).await;
        assert!(!cooldown.ready());
        assert_eq!(cooldown.remaining(), Some(MILLISECOND));

        // Over exactly one period after the call that started it.
        advance(MILLISECOND).await;
        assert!(!cooldown.is_cooling());
        assert_eq!(cooldown.remaining(), None);
        assert!(cooldown.ready());
        assert!(!cooldown.ready());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_call_that_is_refused_does_not_extend_the_period() {
    within(async {
        let cooldown = Cooldown::new(MINUTE);
        assert!(cooldown.ready());
        // Asked every second, and refused every time: the period still ends on time.
        for _ in 0..59 {
            advance(SECOND).await;
            assert!(!cooldown.ready());
        }
        advance(SECOND).await;
        assert!(cooldown.ready());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn clones_share_the_period() {
    within(async {
        let cooldown = Cooldown::new(MINUTE);
        let clone = cooldown.clone();
        assert!(clone.ready());
        assert!(!cooldown.ready());
        assert!(cooldown.is_cooling());

        // Also from another task, as when an automation is started again.
        let moved = cooldown.clone();
        let refused = tokio::spawn(async move {
            sleep(30 * SECOND).await;
            moved.ready()
        });
        assert!(!refused.await.expect("the task"));
        assert_eq!(cooldown.remaining(), Some(30 * SECOND));

        // A new one has nothing to do with it.
        assert!(Cooldown::new(MINUTE).ready());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn reset_ends_the_period() {
    within(async {
        let cooldown = Cooldown::new(MINUTE);
        cooldown.reset();
        assert!(cooldown.ready());
        advance(SECOND).await;
        cooldown.reset();
        assert!(!cooldown.is_cooling());
        assert!(cooldown.ready());
        assert_eq!(cooldown.remaining(), Some(MINUTE));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_period_of_nothing_lets_everything_through_and_an_endless_one_only_the_first() {
    within(async {
        let none = Cooldown::new(Duration::ZERO);
        assert!(none.ready());
        assert!(none.ready());
        assert!(!none.is_cooling());

        let endless = Cooldown::new(Duration::MAX);
        assert!(endless.ready());
        advance(365 * 24 * 60 * MINUTE).await;
        assert!(!endless.ready());
        assert!(endless.is_cooling());
    })
    .await;
}

#[test]
fn a_cooldown_works_without_a_runtime_and_can_be_shared() {
    fn assert_shared<T: Clone + Send + Sync + 'static>() {}
    assert_shared::<Cooldown>();
    let cooldown = Cooldown::new(MINUTE);
    assert!(cooldown.ready());
    assert!(!cooldown.ready());
}
