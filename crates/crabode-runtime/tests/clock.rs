//! The wall clock and the waits for a time: `Ha::now`, `Ha::sleep_until` and
//! `Ha::wait_for_time`, end to end through the runtime and a `FakeHa`, on the paused
//! clock. The date a test sets is the date the automation sees, in a time zone that the
//! test names: nothing here depends on the time zone of the machine.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crabode_runtime::clock::{AsTimestamp, Clock, next_occurrence};
use crabode_runtime::entity::Sensor;
use crabode_runtime::runtime::{BoxError, RunError};
use crabode_runtime::testing::FakeHa;
use crabode_runtime::{Ha, Runtime};
use jiff::civil::{DateTime, Time, date, time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use serde_json::json;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

const LAST_BACKUP: Sensor<Timestamp> = Sensor::new("sensor.last_backup");

/// The time a test gets, on the paused clock: a test that hangs gets here at once.
const LIMIT: Duration = Duration::from_secs(5 * 366 * 24 * 3600);

async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, test)
        .await
        .expect("the test did not finish in time")
}

struct Running {
    stop: oneshot::Sender<()>,
    run: JoinHandle<Result<(), RunError>>,
}

fn start(runtime: Runtime) -> Running {
    let (stop, stopped) = oneshot::channel::<()>();
    Running {
        stop,
        run: tokio::spawn(runtime.run_until(stopped)),
    }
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

/// Lets every task that can run do so, without moving the clock.
async fn flush() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

fn zoned(zone: &str, at: DateTime) -> Timestamp {
    at.to_zoned_datetime(TimeZone::get(zone).expect("a zone of the database"))
        .expect("a time in range")
        .timestamp()
}

/// A fake Home Assistant in `zone`, with its clock at `local`.
fn fake_at(zone: &str, local: DateTime) -> FakeHa {
    let fake = FakeHa::new();
    fake.set_time_zone(zone);
    fake.set_local_time(local);
    fake
}

/// Runs `automation` against `fake`, with whatever it sends to the test arriving on the
/// returned receiver.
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
    (start(runtime), receiver)
}

/// The moments `ha.wait_for_time(at)` returns, the first `count` of them, from `local` in
/// `zone`, for an automation that acts at once.
async fn wake_ups(zone: &str, local: DateTime, at: Time, count: usize) -> Vec<String> {
    let fake = fake_at(zone, local);
    let (running, mut woke) = run_with(&fake, move |ha, woke| async move {
        loop {
            let moment = ha.wait_for_time(at).await;
            woke.send((
                moment.to_string(),
                ha.now().timestamp() == moment.timestamp(),
            ))
            .ok();
        }
    });
    let mut moments = Vec::new();
    for _ in 0..count {
        let (moment, exact) = woke.recv().await.expect("the automation is alive");
        assert!(
            exact,
            "{moment}: the clock reads the moment that was waited for"
        );
        moments.push(moment);
    }
    running.shut_down().await;
    moments
}

// ---- The clock ----

#[tokio::test(start_paused = true)]
async fn the_fake_has_one_clock_for_its_states_and_for_the_automations() {
    within(async {
        let local = date(2026, 3, 28).at(9, 30, 0, 0);
        let fake = fake_at("Europe/Berlin", local);
        let start = zoned("Europe/Berlin", local);
        assert_eq!(fake.now(), start);

        // A state is stamped with the time the test chose.
        fake.set_state(LAST_BACKUP, "2026-03-26T20:00:00+00:00", json!({}));
        assert_eq!(
            fake.state(LAST_BACKUP).expect("a state").last_changed,
            start
        );

        // The runtime gets that clock from the connector of the fake, with no code in the
        // test, so "the sensor is 37 hours old" can be set up to the second.
        let (running, mut reports) = run_with(&fake, move |ha, reports| async move {
            let changed = ha
                .get_raw(LAST_BACKUP.id())
                .expect("the sensor")
                .last_changed;
            ha.sleep_until(start + SignedDuration::from_hours(37)).await;
            reports
                .send((ha.now(), ha.now_timestamp().duration_since(changed)))
                .ok();
            Ok(())
        });
        let (now, age) = reports.recv().await.expect("a report");
        assert_eq!(now.time_zone().iana_name(), Some("Europe/Berlin"));
        // 37 hours after 09:30 on the 28th (+01:00): across the change to summer time, so
        // 23:30 on the 29th (+02:00).
        assert_eq!(now.to_string(), "2026-03-29T23:30:00+02:00[Europe/Berlin]");
        assert_eq!(age, SignedDuration::from_hours(37));
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_clock_moves_with_tokios_clock_and_only_with_it() {
    within(async {
        let fake = FakeHa::new();
        let start: Timestamp = "2026-06-01T12:00:00Z".parse().expect("a time");
        fake.set_time(start);
        assert_eq!(fake.now(), start);
        flush().await;
        assert_eq!(fake.now(), start);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(fake.now(), start + SignedDuration::from_millis(1500));
        tokio::time::advance(Duration::from_secs(3600)).await;
        assert_eq!(
            fake.now(),
            start + SignedDuration::from_millis(1500) + SignedDuration::from_hours(1)
        );

        // Setting it again moves it, and it goes on from there.
        let later: Timestamp = "2027-01-01T00:00:00Z".parse().expect("a time");
        fake.set_time(later);
        assert_eq!(fake.now(), later);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(fake.now(), later + SignedDuration::from_secs(1));
        // Every clone of the clock is the same clock.
        let clock = fake.clock();
        fake.set_time(start);
        assert_eq!(clock.now(), start);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_local_time_is_set_in_the_time_zone_of_the_fake() {
    within(async {
        for (zone, utc) in [
            ("UTC", "2026-07-01T12:00:00Z"),
            ("Europe/Berlin", "2026-07-01T10:00:00Z"),
            ("America/New_York", "2026-07-01T16:00:00Z"),
        ] {
            let fake = fake_at(zone, date(2026, 7, 1).at(12, 0, 0, 0));
            assert_eq!(fake.now().to_string(), utc, "{zone}");
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_runtime_can_be_given_a_clock_of_its_own() {
    within(async {
        let fake = FakeHa::new();
        let mine = Clock::simulated("2030-02-03T04:05:06Z".parse().expect("a time"));
        let (sender, mut reports) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .clock(mine)
            .automation("test", move |ha: Ha| {
                let sender = sender.clone();
                async move {
                    sender
                        .send((ha.clock().is_simulated(), ha.now().to_string()))
                        .ok();
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        // A panic in an automation is caught by the runtime, so the test is told by message.
        let (simulated, now) = reports.recv().await.expect("a report");
        assert!(simulated);
        assert_eq!(now, "2030-02-03T04:05:06+00:00[UTC]");
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_new_generation_takes_the_time_zone_that_home_assistant_has_then() {
    within(async {
        let fake = fake_at("Europe/Berlin", date(2026, 7, 1).at(12, 0, 0, 0));
        let (running, mut reports) = run_with(&fake, |ha, reports| async move {
            reports.send(ha.now().to_string()).ok();
            std::future::pending::<()>().await;
            Ok(())
        });
        assert_eq!(
            reports.recv().await.as_deref(),
            Some("2026-07-01T12:00:00+02:00[Europe/Berlin]")
        );
        fake.set_time_zone("Asia/Tokyo");
        fake.drop_connection();
        let second = reports.recv().await.expect("the next generation");
        assert!(second.ends_with("+09:00[Asia/Tokyo]"), "{second}");
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_unknown_time_zone_is_utc_with_one_warning() {
    within(async {
        let warnings = Arc::new(AtomicUsize::new(0));
        let _logging = tracing::subscriber::set_default(CountWarnings(Arc::clone(&warnings)));

        for zone in ["Mars/Olympus_Mons", ""] {
            let fake = fake_at("UTC", date(2026, 7, 1).at(12, 0, 0, 0));
            fake.set_time_zone_unchecked(zone);
            let (running, mut reports) = run_with(&fake, |ha, reports| async move {
                for _ in 0..5 {
                    reports.send(ha.now().to_string()).ok();
                    ha.sleep(Duration::from_secs(1)).await;
                }
                Ok(())
            });
            for _ in 0..5 {
                let now = reports.recv().await.expect("a report");
                assert!(now.ends_with("+00:00[UTC]"), "{now}");
            }
            running.shut_down().await;
        }
        // One per start of a connection, none per call of `now`.
        assert_eq!(warnings.load(Ordering::SeqCst), 2);
    })
    .await;
}

/// A subscriber that counts the warnings and nothing else.
struct CountWarnings(Arc<AtomicUsize>);

impl tracing::Subscriber for CountWarnings {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        if *event.metadata().level() == tracing::Level::WARN {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test]
async fn the_system_clock_is_the_system_time() {
    let clock = Clock::system();
    assert!(!clock.is_simulated());
    let (before, now, after) = (Timestamp::now(), clock.now(), Timestamp::now());
    assert!(before <= now && now <= after);
    // A time that has passed is no wait; one in 80 ms is.
    tokio::time::timeout(Duration::from_secs(5), clock.sleep_until(before))
        .await
        .expect("a time in the past ends the wait at once");
    let target = Timestamp::now() + SignedDuration::from_millis(80);
    tokio::time::timeout(Duration::from_secs(5), clock.sleep_until(target))
        .await
        .expect("a time 80 ms away");
    assert!(clock.now() >= target);
}

// ---- sleep_until ----

#[tokio::test(start_paused = true)]
async fn sleep_until_is_exact_on_the_simulated_clock() {
    within(async {
        let fake = fake_at("Europe/Berlin", date(2026, 3, 28).at(8, 0, 0, 0));
        let target = zoned("Europe/Berlin", date(2026, 3, 28).at(9, 0, 0, 0));
        let done = Arc::new(AtomicBool::new(false));
        let (running, _) = run_with::<(), _, _>(&fake, {
            let done = Arc::clone(&done);
            move |ha, _| {
                let done = Arc::clone(&done);
                async move {
                    ha.sleep_until(target).await;
                    done.store(true, Ordering::SeqCst);
                    Ok(())
                }
            }
        });
        fake.wait_until_subscribed().await;
        flush().await;
        assert!(!done.load(Ordering::SeqCst));

        // To one millisecond before: still waiting. To the time: done.
        let remaining = Duration::try_from(fake.now().duration_until(target)).expect("positive");
        tokio::time::advance(remaining.checked_sub(Duration::from_millis(1)).unwrap()).await;
        flush().await;
        assert!(fake.now() < target);
        assert!(!done.load(Ordering::SeqCst));
        tokio::time::advance(Duration::from_millis(1)).await;
        flush().await;
        assert_eq!(fake.now(), target);
        assert!(done.load(Ordering::SeqCst));
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn sleep_until_returns_at_once_for_a_time_that_has_passed_and_takes_every_form() {
    within(async {
        let fake = fake_at("America/New_York", date(2026, 3, 28).at(8, 0, 0, 0));
        let now = fake.now();
        let (running, mut reports) = run_with(&fake, move |ha, reports| async move {
            let started = tokio::time::Instant::now();
            ha.sleep_until(now - SignedDuration::from_hours(1)).await;
            ha.sleep_until(now).await;
            ha.sleep_until(&now).await;
            ha.sleep_until(ha.now() - SignedDuration::from_secs(1))
                .await;
            ha.sleep_until(&ha.now()).await;
            reports.send(started.elapsed()).ok();
            // A zoned time a minute away, by reference and by value.
            let soon = ha.now() + SignedDuration::from_secs(60);
            ha.sleep_until(&soon).await;
            ha.sleep_until(soon.clone()).await;
            reports.send(started.elapsed()).ok();
            Ok(())
        });
        assert_eq!(reports.recv().await, Some(Duration::ZERO));
        assert_eq!(reports.recv().await, Some(Duration::from_secs(60)));
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn sleep_until_looks_at_the_clock_again_when_it_is_stepped() {
    within(async {
        // The fake's clock is stepped forward by the test, as NTP or a resume would: the
        // wait notices within a minute, instead of sleeping for the day it was computed for.
        let fake = fake_at("UTC", date(2026, 3, 28).at(8, 0, 0, 0));
        let target = fake.now() + SignedDuration::from_hours(24);
        let (running, mut reports) = run_with(&fake, move |ha, reports| async move {
            ha.sleep_until(target).await;
            reports.send(tokio::time::Instant::now()).ok();
            Ok(())
        });
        fake.wait_until_subscribed().await;
        flush().await;
        tokio::time::advance(Duration::from_secs(1000)).await;
        flush().await;
        let stepped = tokio::time::Instant::now();
        fake.set_time(target);
        let ended = reports.recv().await.expect("the wait ended");
        assert!(
            ended - stepped <= Duration::from_secs(60),
            "{:?}",
            ended - stepped
        );
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_time_wait_does_not_return_when_the_generation_ends() {
    within(async {
        let fake = fake_at("Europe/Berlin", date(2026, 3, 28).at(8, 0, 0, 0));
        let (running, mut handles) = run_with(&fake, |ha, handles| async move {
            handles.send(ha.clone()).ok();
            ha.wait_for_time(time(9, 0, 0, 0)).await;
            Ok(())
        });
        let old = handles.recv().await.expect("the handle of generation 1");
        fake.wait_until_subscribed().await;
        fake.drop_connection();
        flush().await;
        assert!(old.states().is_stale());

        // A kept handle: its waits last as long as they ask and then stay waiting.
        let returned = Arc::new(Mutex::new(Vec::new()));
        for (index, wait) in [0, 1].into_iter().enumerate() {
            let (old, returned) = (old.clone(), Arc::clone(&returned));
            tokio::spawn(async move {
                if wait == 0 {
                    old.sleep_until(old.now_timestamp() + SignedDuration::from_secs(10))
                        .await;
                } else {
                    old.wait_for_time(time(23, 0, 0, 0)).await;
                }
                returned.lock().expect("lock").push(index);
            });
        }
        tokio::time::sleep(Duration::from_secs(3 * 24 * 3600)).await;
        assert_eq!(*returned.lock().expect("lock"), Vec::<usize>::new());
        running.shut_down().await;
    })
    .await;
}

// ---- wait_for_time ----

#[tokio::test(start_paused = true)]
async fn a_loop_on_a_time_of_day_acts_once_a_day_even_when_it_takes_no_time() {
    within(async {
        let moments = wake_ups(
            "Europe/Berlin",
            date(2026, 5, 10).at(8, 59, 59, 999_000_000),
            time(9, 0, 0, 0),
            4,
        )
        .await;
        assert_eq!(
            moments,
            [
                "2026-05-10T09:00:00+02:00[Europe/Berlin]",
                "2026-05-11T09:00:00+02:00[Europe/Berlin]",
                "2026-05-12T09:00:00+02:00[Europe/Berlin]",
                "2026-05-13T09:00:00+02:00[Europe/Berlin]",
            ]
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn it_is_strictly_after_now() {
    within(async {
        // At 09:00:00 exactly, the wait is for tomorrow.
        let moments = wake_ups("UTC", date(2026, 5, 10).at(9, 0, 0, 0), time(9, 0, 0, 0), 2).await;
        assert_eq!(
            moments,
            [
                "2026-05-11T09:00:00+00:00[UTC]",
                "2026-05-12T09:00:00+00:00[UTC]"
            ]
        );
        // And a minute past is no different from an hour past.
        let moments = wake_ups("UTC", date(2026, 5, 10).at(9, 0, 1, 0), time(9, 0, 0, 0), 1).await;
        assert_eq!(moments, ["2026-05-11T09:00:00+00:00[UTC]"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn nothing_is_caught_up_when_the_program_was_not_connected() {
    within(async {
        // The program starts at 10:00, an hour after the time: tomorrow's is the next.
        let moments = wake_ups(
            "America/New_York",
            date(2026, 5, 10).at(10, 0, 0, 0),
            time(9, 0, 0, 0),
            1,
        )
        .await;
        assert_eq!(moments, ["2026-05-11T09:00:00-04:00[America/New_York]"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_time_that_does_not_exist_is_the_same_distance_after_the_jump() {
    within(async {
        // Berlin, 29 March 2026: the clocks go from 02:00 to 03:00 (+01:00 to +02:00).
        let moments = wake_ups(
            "Europe/Berlin",
            date(2026, 3, 28).at(12, 0, 0, 0),
            time(2, 30, 0, 0),
            3,
        )
        .await;
        assert_eq!(
            moments,
            [
                "2026-03-29T03:30:00+02:00[Europe/Berlin]",
                "2026-03-30T02:30:00+02:00[Europe/Berlin]",
                "2026-03-31T02:30:00+02:00[Europe/Berlin]",
            ]
        );
        // New York, 8 March 2026: 02:00 to 03:00.
        let moments = wake_ups(
            "America/New_York",
            date(2026, 3, 7).at(12, 0, 0, 0),
            time(2, 30, 0, 0),
            3,
        )
        .await;
        assert_eq!(
            moments,
            [
                "2026-03-08T03:30:00-04:00[America/New_York]",
                "2026-03-09T02:30:00-04:00[America/New_York]",
                "2026-03-10T02:30:00-04:00[America/New_York]",
            ]
        );
        // A time that does exist, on that day, is the time it says.
        let moments = wake_ups(
            "Europe/Berlin",
            date(2026, 3, 28).at(12, 0, 0, 0),
            time(9, 0, 0, 0),
            2,
        )
        .await;
        assert_eq!(
            moments,
            [
                "2026-03-29T09:00:00+02:00[Europe/Berlin]",
                "2026-03-30T09:00:00+02:00[Europe/Berlin]",
            ]
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_time_that_happens_twice_is_waited_for_once_at_the_first() {
    within(async {
        // Berlin, 25 October 2026: 03:00 goes back to 02:00, so 02:30 happens twice.
        let moments = wake_ups(
            "Europe/Berlin",
            date(2026, 10, 24).at(12, 0, 0, 0),
            time(2, 30, 0, 0),
            3,
        )
        .await;
        assert_eq!(
            moments,
            [
                "2026-10-25T02:30:00+02:00[Europe/Berlin]",
                "2026-10-26T02:30:00+01:00[Europe/Berlin]",
                "2026-10-27T02:30:00+01:00[Europe/Berlin]",
            ]
        );
        // New York, 1 November 2026: 02:00 goes back to 01:00, so 01:30 happens twice.
        let moments = wake_ups(
            "America/New_York",
            date(2026, 10, 31).at(12, 0, 0, 0),
            time(1, 30, 0, 0),
            3,
        )
        .await;
        assert_eq!(
            moments,
            [
                "2026-11-01T01:30:00-04:00[America/New_York]",
                "2026-11-02T01:30:00-05:00[America/New_York]",
                "2026-11-03T01:30:00-05:00[America/New_York]",
            ]
        );
        // Started between the two: the second one is not an occurrence of its own.
        let moments = wake_ups(
            "Europe/Berlin",
            date(2026, 10, 25).at(2, 45, 0, 0),
            time(2, 30, 0, 0),
            1,
        )
        .await;
        assert_eq!(moments, ["2026-10-26T02:30:00+01:00[Europe/Berlin]"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn there_is_one_wake_up_per_day_across_both_changes() {
    within(async {
        // Daily waits at 02:30 in Berlin, a week around each change: never two on a day,
        // never a day missed.
        for start in [date(2026, 3, 26), date(2026, 10, 23)] {
            let fake = fake_at("Europe/Berlin", start.at(12, 0, 0, 0));
            let (running, mut woke) = run_with(&fake, |ha, woke| async move {
                loop {
                    woke.send(ha.wait_for_time(time(2, 30, 0, 0)).await).ok();
                }
            });
            let mut moments = Vec::new();
            for _ in 0..7 {
                moments.push(woke.recv().await.expect("alive"));
            }
            running.shut_down().await;
            for (index, moment) in moments.iter().enumerate() {
                let day =
                    start.checked_add(jiff::Span::new().days(i64::try_from(index).unwrap() + 1));
                assert_eq!(Some(moment.date()), day.ok(), "{moment}");
            }
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_automation_that_must_catch_up_keeps_its_last_run_in_the_store() {
    within(async {
        // The pattern of the documentation: run at once if today's run was missed.
        let fake = fake_at("Europe/Berlin", date(2026, 5, 10).at(10, 0, 0, 0));
        let (running, mut ran) = run_with(&fake, |ha, ran| async move {
            let nine = time(9, 0, 0, 0);
            loop {
                let now = ha.now();
                let last_run: Option<jiff::civil::Date> = ha.store().get("last_run")?;
                let missed = now.time() >= nine && last_run != Some(now.date());
                if !missed {
                    ha.wait_for_time(nine).await;
                }
                ran.send(ha.now().to_string()).ok();
                ha.store().set("last_run", &ha.now().date()).await?;
            }
        });
        // Not connected at nine today: it runs when it starts, then at nine tomorrow.
        assert_eq!(
            ran.recv().await.as_deref(),
            Some("2026-05-10T10:00:00+02:00[Europe/Berlin]")
        );
        assert_eq!(
            ran.recv().await.as_deref(),
            Some("2026-05-11T09:00:00+02:00[Europe/Berlin]")
        );
        assert_eq!(
            ran.recv().await.as_deref(),
            Some("2026-05-12T09:00:00+02:00[Europe/Berlin]")
        );
        running.shut_down().await;
    })
    .await;
}

// ---- next_occurrence ----

fn next(zone: &str, after: &str, at: Time) -> String {
    let tz = TimeZone::get(zone).expect("a zone");
    next_occurrence(after.parse().expect("a time"), &tz, at)
        .map_or_else(|| "none".to_owned(), |zdt: ZonedDateTime| zdt.to_string())
}

#[test]
fn next_occurrence_uses_the_zone_it_is_given() {
    // Nothing here reads the time zone of the machine.
    assert_eq!(
        next("UTC", "2026-05-10T09:00:00Z", time(9, 0, 0, 0)),
        "2026-05-11T09:00:00+00:00[UTC]"
    );
    assert_eq!(
        next("Asia/Tokyo", "2026-05-10T09:00:00Z", time(9, 0, 0, 0)),
        "2026-05-11T09:00:00+09:00[Asia/Tokyo]"
    );
}

#[test]
fn next_occurrence_follows_the_local_day_not_the_utc_day() {
    // 23:30 UTC on the 10th is 01:30 on the 11th in Berlin: nine on the 11th is next.
    assert_eq!(
        next("Europe/Berlin", "2026-05-10T23:30:00Z", time(9, 0, 0, 0)),
        "2026-05-11T09:00:00+02:00[Europe/Berlin]"
    );
    // 23:30 UTC on the 10th is 19:30 on the 10th in New York.
    assert_eq!(
        next("America/New_York", "2026-05-10T23:30:00Z", time(9, 0, 0, 0)),
        "2026-05-11T09:00:00-04:00[America/New_York]"
    );
    // A time with seconds and fractions.
    assert_eq!(
        next("UTC", "2026-05-10T00:00:00Z", time(0, 0, 0, 1)),
        "2026-05-10T00:00:00.000000001+00:00[UTC]"
    );
}

#[test]
fn next_occurrence_across_daylight_saving() {
    // The wait made in the gap itself, and just after it.
    assert_eq!(
        next("Europe/Berlin", "2026-03-29T00:45:00Z", time(2, 30, 0, 0)),
        "2026-03-29T03:30:00+02:00[Europe/Berlin]"
    );
    assert_eq!(
        next("Europe/Berlin", "2026-03-29T01:10:00Z", time(2, 30, 0, 0)),
        "2026-03-29T03:30:00+02:00[Europe/Berlin]"
    );
    assert_eq!(
        next("Europe/Berlin", "2026-03-29T01:40:00Z", time(2, 30, 0, 0)),
        "2026-03-30T02:30:00+02:00[Europe/Berlin]"
    );
    // The first and the second 02:30 of the day the clocks go back.
    assert_eq!(
        next("Europe/Berlin", "2026-10-24T22:00:00Z", time(2, 30, 0, 0)),
        "2026-10-25T02:30:00+02:00[Europe/Berlin]"
    );
    assert_eq!(
        next("Europe/Berlin", "2026-10-25T00:30:00Z", time(2, 30, 0, 0)),
        "2026-10-26T02:30:00+01:00[Europe/Berlin]"
    );
}

#[test]
fn next_occurrence_with_a_change_of_the_clocks_at_midnight() {
    // Sao Paulo, 2018: at 00:00 on 4 November the clocks went to 01:00. 00:30 did not exist.
    let zone = "America/Sao_Paulo";
    assert_eq!(
        next(zone, "2018-11-04T02:59:00Z", time(0, 30, 0, 0)),
        "2018-11-04T01:30:00-02:00[America/Sao_Paulo]"
    );
    // Already past midnight by the clock, before the moment that was waited for.
    assert_eq!(
        next(zone, "2018-11-04T03:10:00Z", time(0, 30, 0, 0)),
        "2018-11-04T01:30:00-02:00[America/Sao_Paulo]"
    );
    assert_eq!(
        next(zone, "2018-11-04T03:40:00Z", time(0, 30, 0, 0)),
        "2018-11-05T00:30:00-02:00[America/Sao_Paulo]"
    );
    // 2019-02-17 at 00:00 the clocks went back to 23:00 on the 16th: 23:30 happens twice.
    assert_eq!(
        next(zone, "2019-02-17T00:00:00Z", time(23, 30, 0, 0)),
        "2019-02-16T23:30:00-02:00[America/Sao_Paulo]"
    );
    assert_eq!(
        next(zone, "2019-02-17T01:45:00Z", time(23, 30, 0, 0)),
        "2019-02-17T23:30:00-03:00[America/Sao_Paulo]"
    );
}

#[test]
fn next_occurrence_with_offsets_that_are_not_whole_hours() {
    assert_eq!(
        next("Asia/Kathmandu", "2026-05-10T03:30:00Z", time(9, 0, 0, 0)),
        "2026-05-11T09:00:00+05:45[Asia/Kathmandu]"
    );
    // Lord Howe: the clocks go back by half an hour on 5 April 2026 at 02:00, so 01:45
    // happens twice.
    let zone = "Australia/Lord_Howe";
    assert_eq!(
        next(zone, "2026-04-04T14:00:00Z", time(1, 45, 0, 0)),
        "2026-04-05T01:45:00+11:00[Australia/Lord_Howe]"
    );
    assert_eq!(
        next(zone, "2026-04-04T14:50:00Z", time(1, 45, 0, 0)),
        "2026-04-06T01:45:00+10:30[Australia/Lord_Howe]"
    );
}

#[test]
fn next_occurrence_when_a_whole_day_was_skipped() {
    // Samoa had no 30 December 2011: the clocks went from the 29th, 24:00, to the 31st.
    let zone = "Pacific/Apia";
    let first = next(zone, "2011-12-30T00:00:00Z", time(9, 0, 0, 0));
    assert_eq!(first, "2011-12-31T09:00:00+14:00[Pacific/Apia]");
    // The wait that follows is for the next day, not for the same moment again.
    let after: Timestamp = first
        .split('[')
        .next()
        .expect("a time")
        .parse()
        .expect("a timestamp");
    let tz = TimeZone::get(zone).expect("a zone");
    let second = next_occurrence(after, &tz, time(9, 0, 0, 0)).expect("a next time");
    assert_eq!(
        second.to_string(),
        "2012-01-01T09:00:00+14:00[Pacific/Apia]"
    );
}

#[test]
fn next_occurrence_at_the_ends_of_the_range_does_not_panic() {
    for zone in [
        "UTC",
        "Asia/Tokyo",
        "America/Los_Angeles",
        "Pacific/Kiritimati",
    ] {
        let tz = TimeZone::get(zone).expect("a zone");
        for after in [Timestamp::MIN, Timestamp::MAX] {
            for at in [time(0, 0, 0, 0), time(23, 59, 59, 999_999_999)] {
                let _ = next_occurrence(after, &tz, at);
            }
        }
    }
}

#[test]
fn next_occurrence_at_the_end_of_time_is_none() {
    assert_eq!(
        next("UTC", "9999-12-30T21:59:59Z", time(9, 0, 0, 0)),
        "none"
    );
}

#[test]
fn every_form_of_point_in_time_is_one() {
    fn takes(when: impl AsTimestamp) -> Timestamp {
        when.as_timestamp()
    }
    let timestamp: Timestamp = "2026-05-10T09:00:00Z".parse().expect("a time");
    let berlin = timestamp.to_zoned_datetime(TimeZone::get("Europe/Berlin").expect("a zone"));
    assert_eq!(takes(timestamp), timestamp);
    let by_reference = &timestamp;
    assert_eq!(takes(by_reference), timestamp);
    assert_eq!(takes(&berlin), timestamp);
    assert_eq!(takes(berlin), timestamp);
}

#[test]
#[should_panic(expected = "`Europe/Berlni` is not a time zone of the time zone database")]
fn a_time_zone_that_is_not_in_the_database_panics_where_it_is_set() {
    FakeHa::new().set_time_zone("Europe/Berlni");
}

#[test]
fn a_time_zone_of_the_database_is_reported_and_the_unchecked_one_takes_any_name() {
    let fake = FakeHa::new();
    fake.set_time_zone("Pacific/Auckland");
    fake.set_local_time(date(2026, 7, 1).at(12, 0, 0, 0));
    fake.set_time_zone_unchecked("Mars/Olympus_Mons");
}
