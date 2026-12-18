//! `Ha::spawn_each` and `Task::detach`, on the paused clock, against `FakeHa`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crabode_runtime::ha::TaskLost;
use crabode_runtime::runtime::{AutomationResult, BoxError};
use crabode_runtime::testing::{FakeHa, within};
use crabode_runtime::{Ha, Runtime};
use tokio::sync::{mpsc, oneshot};

const LIMIT: Duration = Duration::from_secs(24 * 3600);

/// Counts how many of these are alive: one more when made, one fewer when dropped.
struct Alive(Arc<AtomicUsize>);

impl Alive {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(count))
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[tokio::test(start_paused = true)]
async fn it_returns_when_every_task_has_finished_without_an_error() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let (done, sum) = fake
            .run_automation(|ha| async move {
                let total = Arc::new(AtomicUsize::new(0));
                let each = {
                    let total = Arc::clone(&total);
                    move |ha: Ha, number: usize| {
                        let total = Arc::clone(&total);
                        async move {
                            ha.sleep(Duration::from_secs(number as u64)).await;
                            total.fetch_add(number, Ordering::SeqCst);
                            Ok::<(), BoxError>(())
                        }
                    }
                };
                let done = ha.spawn_each([1, 2, 3], each).await.is_ok();
                (done, total.load(Ordering::SeqCst))
            })
            .await;
        assert!(done);
        assert_eq!(sum, 6);

        // No items, nothing to wait for.
        let none = fake
            .run_automation(|ha| async move {
                ha.spawn_each(Vec::<u8>::new(), |_ha, _item| async {
                    Ok::<(), BoxError>(())
                })
                .await
                .is_ok()
            })
            .await;
        assert!(none);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_first_error_is_the_result_and_a_panic_is_a_lost_task() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let error = fake
            .run_automation(|ha| async move {
                ha.spawn_each([5_u64, 1, 3], |ha, seconds| async move {
                    ha.sleep(Duration::from_secs(seconds)).await;
                    Err::<(), _>(format!("failed after {seconds} s"))
                })
                .await
            })
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "failed after 1 s");

        let lost = fake
            .run_automation(|ha| async move {
                ha.spawn_each([1], |_ha, _item| async {
                    let exploded = true;
                    assert!(!exploded, "a lamp exploded");
                    Ok::<(), BoxError>(())
                })
                .await
            })
            .await
            .unwrap_err();
        assert!(lost.downcast_ref::<TaskLost>().is_some(), "{lost}");
    })
    .await;
}

/// The automation of the test returns the error, so the runtime starts it again after the
/// backoff, and every task of the first start is gone by then.
#[tokio::test(start_paused = true)]
async fn the_tasks_of_a_failed_start_are_gone_when_the_next_one_begins() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let alive = Arc::new(AtomicUsize::new(0));
        let (seen, mut starts) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("rooms", {
                let alive = Arc::clone(&alive);
                move |ha: Ha| {
                    let alive = Arc::clone(&alive);
                    let seen = seen.clone();
                    async move {
                        seen.send(alive.load(Ordering::SeqCst)).ok();
                        ha.spawn_each(["hall", "studio", "porch"], move |ha, room| {
                            let alive = Alive::new(&alive);
                            async move {
                                let _alive = alive;
                                if room == "studio" {
                                    ha.sleep(Duration::from_secs(1)).await;
                                    return Err(BoxError::from("the studio lamp does not answer"));
                                }
                                std::future::pending::<()>().await;
                                Ok(())
                            }
                        })
                        .await
                    }
                }
            })
            .build()
            .unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let running = tokio::spawn(runtime.run_until(stopped));

        // The first start sees nobody; the second sees that the three of the first are gone.
        assert_eq!(starts.recv().await, Some(0));
        assert_eq!(starts.recv().await, Some(0));
        drop(stop);
        running.await.unwrap().unwrap();
        assert_eq!(alive.load(Ordering::SeqCst), 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_detached_task_runs_on_after_the_automation_has_returned() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let alive = Arc::new(AtomicUsize::new(0));
        let (finished, mut finishes) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("detaches", {
                let alive = Arc::clone(&alive);
                move |ha: Ha| {
                    let alive = Alive::new(&alive);
                    let finished = finished.clone();
                    async move {
                        ha.spawn({
                            let ha = ha.clone();
                            async move {
                                let _alive = alive;
                                ha.sleep(Duration::from_secs(30)).await;
                                finished.send(()).ok();
                            }
                        })
                        .detach();
                        AutomationResult::Ok(())
                    }
                }
            })
            .build()
            .unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let running = tokio::spawn(runtime.run_until(stopped));
        assert_eq!(finishes.recv().await, Some(()));
        drop(stop);
        running.await.unwrap().unwrap();
        assert_eq!(alive.load(Ordering::SeqCst), 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_first_error_of_spawn_each_cancels_the_other_tasks() {
    within(LIMIT, async {
        let alive = Arc::new(AtomicUsize::new(0));
        let fake = FakeHa::new();
        let counter = Arc::clone(&alive);
        let seen = fake
            .run_automation(|ha| async move {
                let counter = Arc::clone(&counter);
                let result = ha
                    .spawn_each([1_u64, 2, 3], |_ha, item| {
                        let guard = Alive::new(&counter);
                        async move {
                            let _guard = guard;
                            tokio::time::sleep(Duration::from_secs(item)).await;
                            if item == 1 {
                                return Err(BoxError::from("the first one fails"));
                            }
                            Ok(())
                        }
                    })
                    .await;
                assert!(result.is_err());
                // The automation goes on after the error: the others must be gone already.
                ha.sleep(Duration::from_secs(1)).await;
                counter.load(Ordering::SeqCst)
            })
            .await;
        assert_eq!(seen, 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn dropping_spawn_each_cancels_all_its_tasks() {
    within(LIMIT, async {
        let alive = Arc::new(AtomicUsize::new(0));
        let fake = FakeHa::new();
        let counter = Arc::clone(&alive);
        let seen = fake
            .run_automation(|ha| async move {
                let started = Arc::clone(&counter);
                let each = ha.spawn_each([1, 2, 3], |_ha, _item| {
                    let guard = Alive::new(&started);
                    async move {
                        let _guard = guard;
                        std::future::pending::<Result<(), BoxError>>().await
                    }
                });
                // Let the tasks start, then give the call up.
                let _ = tokio::time::timeout(Duration::from_secs(1), each).await;
                ha.sleep(Duration::from_secs(1)).await;
                counter.load(Ordering::SeqCst)
            })
            .await;
        assert_eq!(seen, 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn spawn_each_of_nothing_returns_at_once() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let result = fake
            .run_automation(|ha| async move {
                ha.spawn_each(Vec::<u8>::new(), |_ha, _item| async {
                    Ok::<(), BoxError>(())
                })
                .await
            })
            .await;
        assert!(result.is_ok());
    })
    .await;
}
