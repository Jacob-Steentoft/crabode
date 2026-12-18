//! The mode and the call limit of each automation, end to end through the runtime and a
//! `FakeHa`, on the paused clock. Every entity and value is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crabode_runtime::call::{Caller, Mode, Outcome, ServiceErrorKind};
use crabode_runtime::entity::Light;
use crabode_runtime::limit::CallLimit;
use crabode_runtime::runtime::{Backoff, BoxError, BuildError, RunError};
use crabode_runtime::service::ServiceCall;
use crabode_runtime::state::Context;
use crabode_runtime::testing::{FakeHa, within};
use crabode_runtime::{Ha, Runtime};
use serde_json::json;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

const PORCH: Light = Light::new("light.porch");

/// The virtual time a test gets.
const LIMIT: Duration = Duration::from_secs(24 * 3600);

fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

fn turn_on() -> ServiceCall {
    ServiceCall::new("light", "turn_on").target(PORCH)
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

/// What a call came to, in short.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Came {
    Sent,
    DryRun,
    Limited,
    Other(String),
}

fn short(result: Result<Outcome, crabode_runtime::ServiceError>) -> Came {
    match result {
        Ok(Outcome::Sent { .. }) => Came::Sent,
        Ok(Outcome::DryRun) => Came::DryRun,
        Err(error) if *error.kind() == ServiceErrorKind::RateLimited => {
            assert!(error.not_sent());
            Came::Limited
        }
        other => Came::Other(format!("{other:?}")),
    }
}

// ---------------------------------------------------------------------------------------------
// The mode of each automation
// ---------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn an_automation_can_be_in_dry_run_mode_next_to_live_ones() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        // Each automation reports its mode, and what its one call came to, and its context.
        let automation = |name: &'static str| {
            let report = report.clone();
            move |ha: Ha| {
                let report = report.clone();
                async move {
                    let outcome = ha.call(&turn_on()).await?;
                    let context = outcome.context_id().map(str::to_owned);
                    drop(report.send((
                        name,
                        ha.is_dry_run(),
                        ha.caller().mode(),
                        short(Ok(outcome)),
                        context,
                        ha.caller().clone(),
                    )));
                    Ok::<(), BoxError>(())
                }
            }
        };
        // The order of the calls does not matter: a setting may come first.
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .dry_run_for("trial", true)
            .automation("trial", automation("trial"))
            .automation("steady", automation("steady"))
            .build()
            .expect("a runtime");
        let running = start(runtime);

        let mut reports = [
            seen.recv().await.expect("a report"),
            seen.recv().await.expect("a report"),
        ];
        reports.sort_by_key(|report| report.0);
        let [steady, trial] = &reports[..] else {
            panic!("two reports")
        };
        assert_eq!(steady.0, "steady");
        assert_eq!(
            (steady.1, steady.2, &steady.3),
            (false, Mode::Live, &Came::Sent)
        );
        assert_eq!(trial.0, "trial");
        assert_eq!(
            (trial.1, trial.2, &trial.3),
            (true, Mode::DryRun, &Came::DryRun)
        );

        // Only the live one reached Home Assistant.
        fake.settle().await;
        assert_eq!(fake.calls().len(), 1);

        // One memory of the program's own calls: what the live automation did is its own
        // for the dry-run one too.
        let mut context = Context::default();
        context.id = steady.4.clone();
        assert!(trial.5.is_own_context(&context));
        assert!(steady.5.is_own_context(&context));

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_default_mode_is_the_runtimes_and_a_named_automation_overrides_it() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        let automation = |name: &'static str| {
            let report = report.clone();
            move |ha: Ha| {
                let report = report.clone();
                async move {
                    let _ = report.send((name, ha.is_dry_run()));
                    Ok::<(), BoxError>(())
                }
            }
        };
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("a", automation("a"))
            .automation("b", automation("b"))
            .dry_run_for("a", false)
            .dry_run_for("b", true)
            .dry_run_for("b", false)
            .dry_run_for("a", true)
            .dry_run(true)
            .dry_run_for("b", false)
            .build()
            .expect("a runtime");
        let running = start(runtime);
        let mut reports = [
            seen.recv().await.expect("a report"),
            seen.recv().await.expect("a report"),
        ];
        reports.sort_unstable();
        // The last setting for a name counts.
        assert_eq!(reports, [("a", true), ("b", false)]);
        running.shut_down().await;
    })
    .await;
}

#[test]
fn a_setting_for_an_automation_that_does_not_exist_is_an_error_whatever_the_order() {
    async fn nothing(_ha: Ha) -> Result<(), BoxError> {
        Ok(())
    }
    let fake = FakeHa::new();
    let unknown = |setting: &'static str| BuildError::UnknownAutomation {
        setting,
        name: "ghost".to_owned(),
        known: vec!["real".to_owned()],
    };
    let builders = [
        (
            Runtime::builder()
                .connector(fake.connector())
                .automation("real", nothing)
                .dry_run_for("ghost", true)
                .build(),
            unknown("`dry_run_for`"),
        ),
        (
            Runtime::builder()
                .connector(fake.connector())
                .dry_run_for("ghost", true)
                .automation("real", nothing)
                .build(),
            unknown("`dry_run_for`"),
        ),
        (
            Runtime::builder()
                .connector(fake.connector())
                .call_limit_for("ghost", CallLimit::unlimited())
                .automation("real", nothing)
                .build(),
            unknown("`call_limit_for`"),
        ),
        (
            Runtime::builder()
                .connector(fake.connector())
                .automation("real", nothing)
                .call_limit_for("ghost", CallLimit::unlimited())
                .build(),
            unknown("`call_limit_for`"),
        ),
    ];
    for (built, expected) in builders {
        assert_eq!(built.err(), Some(expected));
    }
    // A name that exists is fine, registered before or after.
    let built = Runtime::builder()
        .connector(fake.connector())
        .call_limit_for("real", CallLimit::unlimited())
        .dry_run_for("real", true)
        .automation("real", nothing)
        .build();
    assert!(built.is_ok());
}

// ---------------------------------------------------------------------------------------------
// The call limit
// ---------------------------------------------------------------------------------------------

/// An automation that makes `calls` calls in a row, reports what each came to, and then
/// waits for ever.
fn burst_of(
    calls: usize,
    report: mpsc::UnboundedSender<Vec<Came>>,
) -> impl Fn(Ha) -> std::pin::Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>>
+ Send
+ Sync
+ 'static {
    move |ha: Ha| {
        let report = report.clone();
        Box::pin(async move {
            let mut results = Vec::new();
            for _ in 0..calls {
                results.push(short(ha.call(&turn_on()).await));
            }
            drop(report.send(results));
            ha.sleep(LIMIT).await;
            Ok(())
        })
    }
}

#[tokio::test(start_paused = true)]
async fn a_call_that_finds_the_bucket_empty_is_refused_at_once_in_dry_run_mode_too() {
    for dry_run in [false, true] {
        within(LIMIT, async {
            let fake = FakeHa::new();
            let (report, mut seen) = mpsc::unbounded_channel();
            let runtime = Runtime::builder()
                .connector(fake.connector())
                .dry_run(dry_run)
                .call_limit(CallLimit::new(5, seconds(2)))
                .automation("burst", burst_of(8, report))
                .build()
                .expect("a runtime");
            let began = Instant::now();
            let running = start(runtime);

            let results = seen.recv().await.expect("a report");
            let ok = if dry_run { Came::DryRun } else { Came::Sent };
            let mut expected = vec![ok; 5];
            expected.extend(vec![Came::Limited; 3]);
            assert_eq!(results, expected, "dry run: {dry_run}");
            // Not delayed: no time passed.
            assert_eq!(began.elapsed(), Duration::ZERO);
            fake.settle().await;
            assert_eq!(fake.calls().len(), if dry_run { 0 } else { 5 });

            running.shut_down().await;
        })
        .await;
    }
}

#[tokio::test(start_paused = true)]
async fn queries_and_calls_for_a_response_count_too() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let client = fake.connect().await.expect("a connection");
        let caller = Caller::new(client, Mode::DryRun).with_limit(CallLimit::new(3, seconds(60)));
        let forecast = ServiceCall::new("weather", "get_forecasts");
        // A dry-run `call_for_response` fails, but it was a call.
        let first = caller
            .call_for_response(&forecast)
            .await
            .expect_err("dry run");
        assert_eq!(*first.kind(), ServiceErrorKind::DryRun);
        fake.respond_to_next_call(json!({"weather.porch": {"forecast": []}}));
        assert!(caller.query(&forecast).await.is_ok());
        assert_eq!(short(caller.call(&turn_on()).await), Came::DryRun);
        for result in [
            caller.call_for_response(&forecast).await.map(drop),
            caller.query(&forecast).await.map(drop),
            caller.call(&turn_on()).await.map(drop),
        ] {
            let error = result.expect_err("the bucket is empty");
            assert_eq!(*error.kind(), ServiceErrorKind::RateLimited);
            assert!(error.not_sent() && !error.outcome_unknown());
        }
        // Only the query went out.
        fake.settle().await;
        assert_eq!(fake.calls().len(), 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn calls_that_were_turned_away_before_sending_do_not_count() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let client = fake.connect().await.expect("a connection");
        let caller = Caller::new(client, Mode::Live).with_limit(CallLimit::new(1, seconds(60)));
        let empty = ServiceCall::new("light", "turn_on").target(Vec::<Light>::new());
        let null = turn_on().field("brightness_pct", f64::NAN);
        for _ in 0..10 {
            assert!(matches!(
                caller.call(&empty).await,
                Ok(Outcome::EmptyTarget)
            ));
            let error = caller.call(&null).await.expect_err("a NaN");
            assert!(matches!(error.kind(), ServiceErrorKind::NullFields { .. }));
        }
        // The one call of the bucket is still there.
        assert_eq!(short(caller.call(&turn_on()).await), Came::Sent);
        assert_eq!(short(caller.call(&turn_on()).await), Came::Limited);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_caller_made_by_hand_has_no_limit_unless_it_is_given_one() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let client = fake.connect().await.expect("a connection");
        let caller = Caller::new(client, Mode::Live);
        for _ in 0..300 {
            assert_eq!(short(caller.call(&turn_on()).await), Came::Sent);
        }
        // A clone with another mode shares the bucket, which here is no limit.
        assert_eq!(
            short(caller.with_mode(Mode::DryRun).call(&turn_on()).await),
            Came::DryRun
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_limit_can_be_set_for_all_and_for_one_and_can_be_turned_off() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .dry_run(true)
            .call_limit(CallLimit::new(2, seconds(60)))
            .call_limit_for("free", CallLimit::unlimited())
            .call_limit_for("tight", CallLimit::new(1, seconds(60)))
            .automation("default", burst_of(4, report.clone()))
            .automation("free", burst_of(300, report.clone()))
            .automation("tight", burst_of(3, report))
            .build()
            .expect("a runtime");
        let running = start(runtime);
        let mut by_length = Vec::new();
        for _ in 0..3 {
            let results = seen.recv().await.expect("a report");
            let sent = results.iter().filter(|r| **r == Came::DryRun).count();
            by_length.push((results.len(), sent));
        }
        by_length.sort_unstable();
        // Each automation has a bucket of its own.
        assert_eq!(by_length, [(3, 1), (4, 2), (300, 300)]);
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_bucket_is_kept_across_restarts_and_reconnects() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .call_limit(CallLimit::new(7, Duration::from_secs(3600)))
            .restart_backoff(Backoff::new(seconds(1), seconds(1)))
            .reconnect_backoff(Backoff::new(seconds(1), seconds(1)))
            .automation("restarting", move |ha: Ha| {
                let report = report.clone();
                async move {
                    // Three calls, then a failure: a restart after a second.
                    let mut results = Vec::new();
                    for _ in 0..3 {
                        results.push(short(ha.call(&turn_on()).await));
                    }
                    drop(report.send((ha.generation(), results)));
                    Err::<(), BoxError>("made-up failure".into())
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);

        let (generation, first) = seen.recv().await.expect("a report");
        assert_eq!((generation, first), (1, vec![Came::Sent; 3]));
        // The restart did not refill the bucket: four are left, then one.
        let (_, second) = seen.recv().await.expect("a report");
        assert_eq!(second, vec![Came::Sent; 3]);
        // A new generation does not either: one is left.
        fake.drop_connection();
        let (generation, third) = loop {
            let (generation, results) = seen.recv().await.expect("a report");
            if generation == 2 {
                break (generation, results);
            }
        };
        assert_eq!(generation, 2);
        assert_eq!(third, [Came::Sent, Came::Limited, Came::Limited]);

        running.shut_down().await;
    })
    .await;
}

/// The incident this is for: a loop that never waits.
#[tokio::test(start_paused = true)]
async fn a_loop_that_never_waits_is_stopped_restarted_with_backoff_and_cannot_flood() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let starts = Arc::new(AtomicUsize::new(0));
        let started_at = Arc::new(std::sync::Mutex::new(Vec::<Duration>::new()));
        let began = Instant::now();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .restart_backoff(Backoff::new(seconds(1), seconds(8)))
            .automation("runaway", {
                let starts = Arc::clone(&starts);
                let started_at = Arc::clone(&started_at);
                move |ha: Ha| {
                    starts.fetch_add(1, Ordering::SeqCst);
                    started_at.lock().expect("no panic").push(began.elapsed());
                    async move {
                        loop {
                            ha.call(&turn_on()).await?;
                        }
                        #[allow(unreachable_code)]
                        Ok::<(), BoxError>(())
                    }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);

        tokio::time::sleep(seconds(60)).await;
        let virtual_seconds = usize::try_from(began.elapsed().as_secs()).unwrap();
        let calls = fake.calls().len();
        // The burst, and at most one more call for every second that passed.
        assert!(calls >= 100, "{calls} calls reached Home Assistant");
        assert!(
            calls <= 100 + virtual_seconds,
            "{calls} calls in {virtual_seconds} seconds"
        );
        // Restarted by the supervisor with its backoff: 1, 2, 4, 8, 8 ... seconds apart,
        // each start a little later for the time the calls took (none: virtual time).
        let started_at = started_at.lock().expect("no panic").clone();
        assert!(started_at.len() >= 5, "{started_at:?}");
        let gaps: Vec<u64> = started_at
            .windows(2)
            .map(|w| w[1].checked_sub(w[0]).unwrap().as_secs())
            .collect();
        assert_eq!(gaps[..4], [1, 2, 4, 8], "{started_at:?}");
        assert!(gaps[4..].iter().all(|gap| *gap == 8), "{started_at:?}");
        assert_eq!(starts.load(Ordering::SeqCst), started_at.len());

        running.shut_down().await;
    })
    .await;
}

// ---------------------------------------------------------------------------------------------
// With triggers and with the wall clock
// ---------------------------------------------------------------------------------------------

/// A firing from `ha.triggers`, followed by a call, in a dry-run automation: the call is
/// only logged, and the live automation next to it does send its own.
#[tokio::test(start_paused = true)]
async fn a_call_after_a_trigger_firing_in_a_dry_run_automation_is_only_logged() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        let automation = |name: &'static str| {
            let report = report.clone();
            move |ha: Ha| {
                let report = report.clone();
                async move {
                    let mut triggers = ha
                        .triggers(serde_json::json!({"platform": "event", "event_type": "ring"}))
                        .await?;
                    triggers.next().await.expect("not lagged");
                    let came = short(ha.call(&turn_on()).await);
                    drop(report.send((name, came)));
                    std::future::pending::<()>().await;
                    Ok::<(), BoxError>(())
                }
            }
        };
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .dry_run_for("trial", true)
            .automation("trial", automation("trial"))
            .automation("steady", automation("steady"))
            .build()
            .expect("a runtime");
        let running = start(runtime);
        fake.wait_until_subscribed_to_triggers().await;
        fake.settle().await;
        assert_eq!(
            fake.fire_trigger_at_all(serde_json::json!({"platform": "event"})),
            2
        );
        let mut reports = [
            seen.recv().await.expect("a report"),
            seen.recv().await.expect("a report"),
        ];
        reports.sort_by_key(|report| report.0);
        assert_eq!(reports[0], ("steady", Came::Sent));
        assert_eq!(reports[1], ("trial", Came::DryRun));
        fake.settle().await;
        assert_eq!(fake.calls().len(), 1);
        running.shut_down().await;
    })
    .await;
}

/// The bucket counts Tokio time: moving the fake's wall clock refills nothing.
#[tokio::test(start_paused = true)]
async fn the_bucket_does_not_follow_the_wall_clock_of_the_fake() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .call_limit(CallLimit::new(2, seconds(3600)))
            .automation("a", move |ha: Ha| {
                let report = report.clone();
                async move {
                    for step in 0..2 {
                        let _ = report.send(short(ha.call(&turn_on()).await));
                        if step == 0 {
                            // Wait for the test to move the wall clock a day on.
                            let _ = report.send(Came::Other("moved?".into()));
                            tokio::time::sleep(seconds(1)).await;
                        }
                    }
                    let _ = report.send(short(ha.call(&turn_on()).await));
                    std::future::pending::<()>().await;
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        assert_eq!(seen.recv().await, Some(Came::Sent));
        assert_eq!(seen.recv().await, Some(Came::Other("moved?".into())));
        fake.set_time("2030-01-01T00:00:00Z".parse().expect("a time"));
        assert_eq!(seen.recv().await, Some(Came::Sent));
        assert_eq!(seen.recv().await, Some(Came::Limited));
        running.shut_down().await;
    })
    .await;
}
