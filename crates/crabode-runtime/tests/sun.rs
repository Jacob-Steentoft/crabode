//! Waiting for sunrise and sunset: `Ha::wait_for_sunrise` and `Ha::wait_for_sunset`, end
//! to end through the runtime and a `FakeHa`, on the paused clock. The times come from the
//! attributes of `sun.sun`, which the tests move the way Home Assistant does: to the next
//! day's value at the moment of the event.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::time::Duration;

use crabode_runtime::entity::Sun;
use crabode_runtime::runtime::{BoxError, RunError};
use crabode_runtime::testing::FakeHa;
use crabode_runtime::{Ha, Runtime};
use jiff::{SignedDuration, Timestamp};
use serde_json::json;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

const SUN: Sun = Sun::new("sun.sun");
const HALF_HOUR: Duration = Duration::from_secs(30 * 60);

/// The time a test gets, on the paused clock: a test that hangs gets here at once.
const LIMIT: Duration = Duration::from_secs(10 * 24 * 3600);

async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, test)
        .await
        .expect("the test did not finish in time")
}

fn at(time: &str) -> Timestamp {
    time.parse().expect("a time")
}

/// Lets every task that can run do so, without moving the clock.
async fn flush() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

/// A fake whose clock reads `now`.
fn fake_at(now: &str) -> FakeHa {
    let fake = FakeHa::new();
    fake.set_time_zone("UTC");
    fake.set_time(at(now));
    fake
}

/// Moves the sun the way Home Assistant does: the state and the next times of the events.
fn set_sun(fake: &FakeHa, rising: &str, setting: &str) {
    fake.set_state(
        SUN,
        "below_horizon",
        json!({"next_rising": rising, "next_setting": setting, "elevation": -10.0}),
    );
}

/// Sleeps (on the paused clock) until the fake's clock reads `moment`.
async fn sleep_until(fake: &FakeHa, moment: &str) {
    let wait = at(moment).duration_since(fake.now());
    tokio::time::sleep(Duration::try_from(wait).expect("a moment ahead")).await;
}

struct Running {
    stop: oneshot::Sender<()>,
    run: JoinHandle<Result<(), RunError>>,
}

impl Running {
    async fn shut_down(self) {
        drop(self.stop);
        self.run
            .await
            .expect("the task of the runtime")
            .expect("a clean shutdown");
    }
}

/// Runs `automation` against `fake`; what it sends arrives on the receiver.
fn run_with<T, F, Fut>(fake: &FakeHa, automation: F) -> (Running, mpsc::UnboundedReceiver<T>)
where
    T: Send + 'static,
    F: Fn(Ha, mpsc::UnboundedSender<T>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<(), BoxError>> + Send + 'static,
{
    let (sender, receiver) = mpsc::unbounded_channel();
    let runtime = Runtime::builder()
        .connector(fake.connector())
        .automation("test", move |ha: Ha| automation(ha, sender.clone()))
        .build()
        .expect("a runtime");
    let (stop, stopped) = oneshot::channel::<()>();
    let run = tokio::spawn(runtime.run_until(stopped));
    (Running { stop, run }, receiver)
}

type Report = mpsc::UnboundedSender<(Timestamp, Timestamp)>;
type Boxed = std::pin::Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>>;

/// An automation that waits for sunset with `before` ahead of it, once, and reports the
/// moment it waited for and what the clock read then.
fn sunset_once(
    before: Option<Duration>,
    after: Option<Duration>,
) -> impl Fn(Ha, Report) -> Boxed + Send + Sync + 'static {
    move |ha, report| {
        Box::pin(async move {
            let mut wait = ha.wait_for_sunset();
            if let Some(before) = before {
                wait = wait.offset_before(before);
            }
            if let Some(after) = after {
                wait = wait.offset_after(after);
            }
            let moment = wait.await;
            report.send((moment, ha.now_timestamp())).ok();
            Ok(())
        })
    }
}

#[tokio::test(start_paused = true)]
async fn it_ends_at_the_event_without_an_offset() {
    within(async {
        let fake = fake_at("2026-06-01T10:00:00Z");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T19:00:00Z");
        let (running, mut report) = run_with(&fake, sunset_once(None, None));
        let (moment, clock) = report.recv().await.expect("the wait ends");
        assert_eq!(moment, at("2026-06-01T19:00:00Z"));
        assert_eq!(clock, moment, "exactly then, on the paused clock");
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_offset_before_ends_that_long_ahead_of_the_event() {
    within(async {
        let fake = fake_at("2026-06-01T10:00:00Z");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T19:00:00Z");
        let (running, mut report) = run_with(&fake, sunset_once(Some(HALF_HOUR), None));
        let (moment, clock) = report.recv().await.expect("the wait ends");
        assert_eq!(moment, at("2026-06-01T18:30:00Z"));
        assert_eq!(clock, moment);
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn sunrise_reads_next_rising_and_not_next_setting() {
    within(async {
        let fake = fake_at("2026-06-01T10:00:00Z");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T19:00:00Z");
        let (running, mut report) = run_with(&fake, |ha, report| async move {
            let moment = ha
                .wait_for_sunrise()
                .offset_after(Duration::from_secs(20 * 60))
                .await;
            report.send((moment, ha.now_timestamp())).ok();
            Ok(())
        });
        let (moment, clock) = report.recv().await.expect("the wait ends");
        assert_eq!(moment, at("2026-06-02T03:20:00Z"));
        assert_eq!(clock, moment);
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_offset_after_ends_at_the_offset_even_though_the_attribute_moved_on_at_the_event() {
    within(async {
        let fake = fake_at("2026-06-01T10:00:00Z");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T19:00:00Z");
        let (running, mut report) = run_with(&fake, sunset_once(None, Some(HALF_HOUR)));
        sleep_until(&fake, "2026-06-01T19:00:00Z").await;
        // Home Assistant moves to tomorrow's sunset at the event.
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-02T19:01:00Z");
        let (moment, clock) = report.recv().await.expect("the wait ends");
        assert_eq!(
            moment,
            at("2026-06-01T19:30:00Z"),
            "today's sunset plus 30 minutes"
        );
        assert_eq!(clock, moment);
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_offset_after_made_inside_the_offset_waits_for_the_next_event() {
    // Documented limit: Home Assistant no longer says when today's sunset was.
    within(async {
        let fake = fake_at("2026-06-01T19:10:00Z");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-02T19:01:00Z");
        let (running, mut report) = run_with(&fake, sunset_once(None, Some(HALF_HOUR)));
        let (moment, _) = report.recv().await.expect("the wait ends");
        assert_eq!(moment, at("2026-06-02T19:31:00Z"));
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_moment_that_has_passed_never_ends_the_wait_at_once() {
    within(async {
        // 17:45, sunset 18:00, 30 minutes before: 17:30 has passed.
        let fake = fake_at("2026-06-01T17:45:00Z");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T18:00:00Z");
        let (running, mut report) = run_with(&fake, sunset_once(Some(HALF_HOUR), None));
        flush().await;
        assert!(report.try_recv().is_err(), "ended at once");
        sleep_until(&fake, "2026-06-01T18:00:00Z").await;
        flush().await;
        assert!(
            report.try_recv().is_err(),
            "ended at today's sunset, which is not the moment waited for"
        );
        // Home Assistant moves to tomorrow's sunset when today's is over.
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-02T18:02:00Z");
        let (moment, clock) = report.recv().await.expect("the wait ends");
        assert_eq!(moment, at("2026-06-02T17:32:00Z"));
        assert_eq!(clock, moment);
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_wait_follows_the_attribute_when_home_assistant_changes_it() {
    within(async {
        let fake = fake_at("2026-06-01T10:00:00Z");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T19:00:00Z");
        let (running, mut report) = run_with(&fake, sunset_once(Some(HALF_HOUR), None));
        sleep_until(&fake, "2026-06-01T12:00:00Z").await;
        // Later (a changed location, say) ...
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T20:00:00Z");
        sleep_until(&fake, "2026-06-01T14:00:00Z").await;
        // ... and earlier again.
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T18:40:00Z");
        let (moment, clock) = report.recv().await.expect("the wait ends");
        assert_eq!(moment, at("2026-06-01T18:10:00Z"));
        assert_eq!(clock, moment);
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_wait_follows_the_attribute_across_a_restart_of_home_assistant() {
    within(async {
        let fake = fake_at("2026-06-01T10:00:00Z");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T19:00:00Z");
        let (running, mut report) = run_with(&fake, sunset_once(Some(HALF_HOUR), None));
        sleep_until(&fake, "2026-06-01T11:00:00Z").await;
        // Unavailable for a while, then back with a value that was recalculated.
        fake.update_state(SUN, "unavailable");
        sleep_until(&fake, "2026-06-01T11:05:00Z").await;
        flush().await;
        assert!(report.try_recv().is_err());
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T19:10:00Z");
        let (moment, _) = report.recv().await.expect("the wait ends");
        assert_eq!(moment, at("2026-06-01T18:40:00Z"));
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_missing_sun_is_waited_for_until_it_appears() {
    within(async {
        let fake = fake_at("2026-06-01T10:00:00Z");
        let (running, mut report) = run_with(&fake, sunset_once(Some(HALF_HOUR), None));
        sleep_until(&fake, "2026-06-01T20:00:00Z").await;
        flush().await;
        assert!(report.try_recv().is_err(), "no sun, no end");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-02T19:00:00Z");
        let (moment, clock) = report.recv().await.expect("the wait ends");
        assert_eq!(moment, at("2026-06-02T18:30:00Z"));
        assert_eq!(clock, moment);
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_sun_without_usable_attributes_is_waited_for_too() {
    within(async {
        let fake = fake_at("2026-06-01T10:00:00Z");
        // No next_setting at all, and a next_rising that is not a time.
        fake.set_state(SUN, "below_horizon", json!({"next_rising": "soon"}));
        let (running, mut report) = run_with(&fake, sunset_once(None, None));
        sleep_until(&fake, "2026-06-01T23:00:00Z").await;
        flush().await;
        assert!(report.try_recv().is_err());
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-02T19:00:00Z");
        let (moment, _) = report.recv().await.expect("the wait ends");
        assert_eq!(moment, at("2026-06-02T19:00:00Z"));
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn dropping_the_wait_cancels_it() {
    within(async {
        let fake = fake_at("2026-06-01T10:00:00Z");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T19:00:00Z");
        let (running, mut report) = run_with(&fake, |ha, report| async move {
            // Gives up after an hour; then waits for something else.
            let gave_up =
                tokio::time::timeout(Duration::from_secs(3600), ha.wait_for_sunset()).await;
            report
                .send(("gave up", gave_up.is_err(), ha.now_timestamp()))
                .ok();
            ha.sleep_until(at("2026-06-01T23:00:00Z")).await;
            report.send(("later", true, ha.now_timestamp())).ok();
            Ok(())
        });
        let (what, gave_up, when) = report.recv().await.expect("a report");
        assert_eq!((what, gave_up), ("gave up", true));
        assert_eq!(when, at("2026-06-01T11:00:00Z"));
        // Past the sunset that the dropped wait was for: it did not end anything.
        let (what, _, when) = report.recv().await.expect("a report");
        assert_eq!(what, "later");
        assert_eq!(when, at("2026-06-01T23:00:00Z"));
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_loop_acts_once_a_day_as_the_attribute_moves() {
    within(async {
        let fake = fake_at("2026-06-01T10:00:00Z");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T19:00:00Z");
        let (running, mut report) = run_with(&fake, |ha, report| async move {
            loop {
                let moment = ha.wait_for_sunset().offset_before(HALF_HOUR).await;
                report.send(moment).ok();
            }
        });
        // Each day, the attribute moves on at the sunset, as Home Assistant does it.
        for (day, next_setting) in [
            ("2026-06-01T18:30:00Z", "2026-06-02T19:01:00Z"),
            ("2026-06-02T18:31:00Z", "2026-06-03T19:02:00Z"),
        ] {
            let moment = report.recv().await.expect("a wake-up");
            assert_eq!(moment, at(day));
            flush().await;
            assert!(report.try_recv().is_err(), "twice in one day");
            // The sunset passes, and Home Assistant says tomorrow's.
            let sunset = moment + SignedDuration::from_mins(30);
            sleep_until(&fake, &sunset.to_string()).await;
            set_sun(&fake, "2026-06-03T03:00:00Z", next_setting);
        }
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_revised_event_that_has_not_happened_yet_is_replaced_and_not_remembered() {
    within(async {
        let fake = fake_at("2026-06-01T10:00:00Z");
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T19:00:00Z");
        let (running, mut report) = run_with(&fake, sunset_once(None, Some(HALF_HOUR)));
        sleep_until(&fake, "2026-06-01T12:00:00Z").await;
        // Moved to later before it happened: 19:30 (the old plus the offset) is not a moment.
        set_sun(&fake, "2026-06-02T03:00:00Z", "2026-06-01T20:00:00Z");
        let (moment, clock) = report.recv().await.expect("the wait ends");
        assert_eq!(moment, at("2026-06-01T20:30:00Z"));
        assert_eq!(clock, moment);
        running.shut_down().await;
    })
    .await;
}
