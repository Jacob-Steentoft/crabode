//! [`Run`]: the program while it runs, how it starts and stops, and what `finish` checks.
//!
//! A [`Scenario`](crate::Scenario) becomes a `Run` at [`start`](crate::Scenario::start). Every
//! method of it that makes something happen ends by *settling*, so that the automations, the fake
//! Home Assistant and the broker have all reacted before it returns, and a check that follows never
//! races the automation.
//!
//! # The rules that keep tests deterministic
//!
//! 1. **Only [`advance`](Run::advance) moves time.** The clock is Tokio's paused clock; use no
//!    `sleep` in a test. The kit refuses to start on a clock that is not paused.
//! 2. **One settle.** See [`time`](crate::time): each step costs one millisecond of virtual
//!    time, so times in messages read `+5.003s`; compare the times that `expect_call` returns when a
//!    test needs "30 s after the first call".
//! 3. **Ordered delivery.** Calls are recorded in the order they arrive, with their time, and are
//!    checked in that order (or with [`expect_calls_in_any_order`](Run::expect_calls_in_any_order)).
//! 4. **`select!` needs `biased;`.** `tokio::select!` picks a ready branch at random, so an
//!    automation that uses it without `biased;` can behave differently from run to run and its test
//!    passes on some runs only. Put the branch that must win first. The same goes for anything else
//!    that draws random numbers: the kit cannot seed what it does not control.
//! 5. **No real sleeps, no real sockets.** A test that needs a socket is a different kind of test
//!    and does not use the paused clock.
//! 6. **A hang is a failure, with a report.** The kit arms a real-time watchdog (20 seconds; see
//!    [`Scenario::real_time_limit`](crate::Scenario::real_time_limit)). An automation that loops
//!    without ever waiting cannot be interrupted on a paused clock; the watchdog ends the test process
//!    (exit code 101; the other tests of that binary report nothing) with a message that names the test
//!    and the automations and prints the last steps. Under a debugger set
//!    `CRABODE_TESTKIT_REAL_TIME_LIMIT` to a number of seconds or to `off`.
//! 7. **One task thread.** The kit runs on Tokio's current-thread runtime (the default of
//!    `#[tokio::test]`; the paused clock needs it). The log is captured on the test's thread only: a
//!    line logged from `spawn_blocking` or from a thread of its own is not seen, and so not counted by
//!    `finish`. A test that installs its own `tracing` subscriber with `set_default` sees nothing while a
//!    `Run` is alive; use [`capture_log`](crate::capture_log) for tests that have no `Run`.
//!
//! # What `finish` checks
//!
//! [`finish`](Run::finish) stops the program and fails the test for anything that happened and
//! that the test did not mention:
//!
//! - a service call that no `expect_call`, `expect_calls` or `expect_next_call` took;
//! - a dry-run call that no `expect_dry_call` took;
//! - a refusal ([`refuse_next_call`](Run::refuse_next_call)) that no call used;
//! - an event the program fired that no `expect_fired_event` took;
//! - a WARN or ERROR log line that no `expect_log`, `expect_warning` or `take_warnings` took (an
//!   automation that panics or fails logs an ERROR, so it shows up here with its message);
//! - an MQTT message the program published that is **not retained** and that no
//!   `Mqtt::expect_published` took (see [`mqtt`](crate::mqtt)).
//!
//! It also fails if the program does not stop cleanly. A `Run` that is dropped without `finish` fails
//! the test with a clear message (unless the test is failing already): a silent pass would mean that
//! nothing was checked at the end. [`Scenario::lenient`](crate::Scenario::lenient) turns the end
//! check off for a test that is about something else. Warnings that the kit causes on purpose (the
//! runtime's "generation ended" when the test drops the connection) are claimed for the test; the same
//! warning at another time still has to be mentioned.
//!
//! # What a failure says
//!
//! Every failure says what was expected, what happened, and the steps so far:
//!
//! ```text
//! the calls are not what the scenario expected (+23.012s into the scenario)
//!   expected: no call
//!   happened (calls not yet checked):
//!     1. climate.set_temperature  climate.studio  {"temperature":24}   (at +20.001s)
//!   0 call(s) expected, but 1 arrived: the extra ones were not expected
//! the scenario so far:
//!         +0s  start: studio_heating
//!     +0.001s  mqtt publish studio-automations/studio_target/set = 22
//!     +0.001s  call  climate.set_temperature  climate.studio  {"temperature":22}
//!    +13.006s  mqtt publish studio-automations/studio_target/set = 24
//!    +20.001s  call  climate.set_temperature  climate.studio  {"temperature":24}
//! ```
//!
//! If an automation panicked, failed or returned, a `note:` line says so, with its message. The
//! failure points at the line of the test.
//!
//! # What does not compile
//!
//! A `Run` belongs to the task of its test: it is neither `Send` nor `Sync`, so it cannot be
//! moved to another task or thread.
//!
//! ```compile_fail,E0277
//! use crabode::testkit::Scenario;
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let run = Scenario::new().start().await;
//! tokio::spawn(async move { run.finish().await });
//! # });
//! ```
//!
//! ```
//! use crabode::testkit::Scenario;
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let run = Scenario::new().start().await;
//! tokio::task::LocalSet::new()
//!     .run_until(async move { run.finish().await })
//!     .await;
//! # });
//! ```
#![expect(clippy::expect_used, clippy::panic)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::future::Future;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crabode_runtime::runtime::{BoxError, RunError};
use crabode_runtime::testing::{Batch, CallReply, FakeHa, FiredEvent, HangGuard, RecordedCall};
use crabode_runtime::{Ha, Runtime, Store};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::Level;

use crate::devices::{Faults, Refusals};
use crate::expect::dry_shape;
use crate::format::{Shape, elapsed};
use crate::log::Lines;
use crate::time::Journal;

pub(crate) type Boxed =
    Arc<dyn Fn(Ha) -> Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>> + Send + Sync>;
pub(crate) type Handler = Box<dyn FnMut(&RecordedCall, &mut Batch<'_>) -> CallReply + Send>;

/// The message that a dry-run call is logged with (see `crabode_runtime::call`).
pub(crate) const DRY_RUN_MESSAGE: &str = "dry run: service call not sent";

/// How long, in scenario time, the kit waits for something it waits for itself (the program
/// connecting, Home Assistant starting) before it calls the scenario stuck.
pub(crate) const WAIT_LIMIT: Duration = Duration::from_secs(600);

thread_local! {
    /// Whether a [`Run`] is alive on this thread. The log capture is per thread, so there can
    /// be one at a time.
    pub(crate) static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

pub(crate) struct Program {
    stop: oneshot::Sender<()>,
    run: JoinHandle<Result<(), RunError>>,
}

/// A scenario that is running. Drive it with [`advance`](Self::advance) and
/// [`set`](Self::set), check it with `expect_*`, and end it with [`finish`](Self::finish).
///
/// Time is Tokio's paused clock. Nothing here waits in real time. Every method that makes
/// something happen (`advance`, `set`, `publish`, ...) ends by *settling*: the automation,
/// the fake Home Assistant and the broker have all reacted before it returns. So a check
/// that follows never races the automation.
///
/// What was called and not yet checked is kept in order. [`finish`](Self::finish) fails if
/// anything is left: a call or a warning that no `expect_*` mentioned.
///
/// A `Run` that is dropped without `finish` fails the test, loudly, unless the test is
/// failing already: a test that forgets `finish` has checked nothing at the end, and a silent
/// pass would be the worst outcome. It is neither `Send` nor `Sync`.
#[must_use = "end a run with `finish().await`"]
#[expect(clippy::struct_field_names)]
pub struct Run {
    pub(crate) fake: FakeHa,
    pub(crate) faults: Faults,
    pub(crate) refusals: Refusals,
    pub(crate) broken_from: Cell<Option<usize>>,
    pub(crate) store: Store,
    pub(crate) dry_run: bool,
    pub(crate) automations: Vec<(String, Boxed)>,
    pub(crate) lenient: bool,
    pub(crate) trigger_subscriptions: usize,
    pub(crate) queue_limit: Option<NonZeroUsize>,
    #[cfg(feature = "mqtt")]
    pub(crate) broker: Option<(crabode_mqtt::testing::FakeBroker, String)>,
    #[cfg(feature = "mqtt")]
    pub(crate) mqtt_policy: crabode_runtime::runtime::MqttPolicy,
    #[cfg(feature = "mqtt")]
    pub(crate) pub_inbox: RefCell<Vec<crate::mqtt::Published>>,
    pub(crate) program: RefCell<Option<Program>>,
    pub(crate) start: Instant,
    pub(crate) lines: Lines,
    /// How many lines of the log have been looked at for the timeline.
    pub(crate) logged: Cell<usize>,
    pub(crate) inbox: RefCell<VecDeque<RecordedCall>>,
    /// The events the program fired that the test has not checked.
    pub(crate) fired: RefCell<VecDeque<FiredEvent>>,
    pub(crate) journal: Journal,
    pub(crate) finished: Cell<bool>,
    pub(crate) _log_guard: tracing::subscriber::DefaultGuard,
    pub(crate) _hang: Option<HangGuard>,
}

impl std::fmt::Debug for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Run")
            .field("at", &self.now())
            .finish_non_exhaustive()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        ACTIVE.with(|active| active.set(false));
        assert!(
            self.finished.get() || std::thread::panicking(),
            "a `Run` was dropped without `finish().await`: nothing checked that the program \
             stopped cleanly or that no call was left unchecked. End every test with \
             `run.finish().await`. (If the test returned early with an error, through `?`, \
             that error is the real failure: it is reported after this message.)"
        );
    }
}

impl Run {
    pub(crate) async fn spawn_program(&self) -> Program {
        let mut connector = self.fake.connector();
        if let Some(limit) = self.queue_limit {
            connector = connector
                .with_options(crabode_client::ClientOptions::default().with_queue_limit(limit));
        }
        let mut builder = Runtime::builder()
            .connector(connector)
            .dry_run(self.dry_run)
            .store(self.store.clone());
        for (name, automation) in &self.automations {
            let automation = Arc::clone(automation);
            builder = builder.automation(name.clone(), move |ha| automation(ha));
        }
        #[cfg(feature = "mqtt")]
        if let Some((broker, node)) = &self.broker {
            let mut options = crabode_mqtt::Options::new(node.as_str());
            if let Some(limit) = self.queue_limit {
                options = options.queue_limit(limit);
            }
            let owner = crabode_mqtt::entities::Entities::builder(node.as_str())
                .start(broker.connector(), options)
                .expect("MQTT options that a test can build");
            builder = builder.mqtt(owner).mqtt_policy(self.mqtt_policy);
        }
        let runtime = builder.build().expect("a runtime");
        let (stop, stopped) = oneshot::channel::<()>();
        let run = tokio::spawn(runtime.run_until(stopped));
        self.waiting(
            "the program to connect to Home Assistant and subscribe to the states",
            self.fake.wait_until_subscribed(),
        )
        .await;
        if self.trigger_subscriptions > 0 {
            self.waiting(
                "the automations to subscribe to their triggers",
                self.fake
                    .wait_until_trigger_subscriptions(self.trigger_subscriptions),
            )
            .await;
        }
        Program { stop, run }
    }

    /// Waits for something the kit waits for itself, and fails with a message if it does
    /// not come within ten minutes of scenario time.
    pub(crate) async fn waiting<T>(&self, what: &str, future: impl Future<Output = T>) -> T {
        match tokio::time::timeout(WAIT_LIMIT, future).await {
            Ok(value) => value,
            Err(_) => self.fail(
                "the scenario is stuck",
                vec![
                    format!("expected: {what}"),
                    format!(
                        "happened: it did not happen within {} of scenario time",
                        elapsed(WAIT_LIMIT).trim_start_matches('+')
                    ),
                ],
            ),
        }
    }

    pub(crate) async fn stop_program(&self) -> Result<(), String> {
        let program = self.program.borrow_mut().take();
        let Some(program) = program else {
            return Ok(());
        };
        drop(program.stop);
        match program.run.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(error.to_string()),
            Err(error) => Err(format!("the task of the runtime ended abnormally: {error}")),
        }
    }

    /// The program stops cleanly and starts again against the same Home Assistant, store and
    /// broker: a restart of the service. What the store and the broker kept is still there.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError};
    /// # use crabode::testkit::Scenario;
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .automation("counter", |ha: Ha| async move {
    ///         let starts: u32 = ha.store().get("starts")?.unwrap_or(0);
    ///         ha.store().set("starts", &(starts + 1)).await?;
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.restart_program().await;
    /// assert_eq!(run.remembered::<u32>("counter", "starts"), Some(2));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// If the program does not stop cleanly.
    ///
    /// # Cancel safety
    ///
    /// Not cancel safe. If it is dropped after the program stopped and before the new one
    /// started, the program stays stopped, and every later step of the test acts on a home that
    /// nothing automates.
    pub async fn restart_program(&self) {
        self.record("restart the program".to_owned());
        if let Err(error) = self.stop_program().await {
            self.fail(
                "the program did not stop cleanly",
                vec![
                    "expected: the runtime stops when asked".to_owned(),
                    format!("happened: {error}"),
                ],
            );
        }
        let program = self.spawn_program().await;
        *self.program.borrow_mut() = Some(program);
        self.settle().await;
    }

    /// Stops the program, and checks everything: the program stopped cleanly, no call or
    /// message is left that the test did not expect, no warning or error was logged that the
    /// test did not expect (unless the scenario is [lenient](crate::Scenario::lenient)).
    ///
    /// # Panics
    ///
    /// On any of those.
    ///
    /// # Cancel safety
    ///
    /// Not cancel safe. Dropping it before it ends skips the checks, and fails the test like a
    /// [`Run`] that is dropped without `finish`.
    pub async fn finish(self) {
        self.settle().await;
        self.finished.set(true);
        if let Err(error) = self.stop_program().await {
            self.fail(
                "the program did not stop cleanly",
                vec![
                    "expected: the runtime stops when asked".to_owned(),
                    format!("happened: {error}"),
                ],
            );
        }
        // What the program did while it shut down counts too.
        self.sync();
        // A connection that is still broken on purpose explains the warnings of the outage.
        if let Some(from) = self.broken_from.take() {
            self.claim_outage_warnings(from);
        }
        if !self.lenient
            && let Some((headline, body)) = self.leftovers()
        {
            self.fail(&headline, body);
        }
    }

    fn leftovers(&self) -> Option<(String, Vec<String>)> {
        let mut report = Vec::new();
        let calls: Vec<String> = self
            .inbox
            .borrow()
            .iter()
            .map(|call| {
                format!(
                    "{}   (at {})",
                    Shape::of_recorded(call),
                    elapsed(self.since_start(call.at))
                )
            })
            .collect();
        if !calls.is_empty() {
            report.push(format!(
                "{} service call(s) that no `expect_call` mentioned:",
                calls.len()
            ));
            report.extend(calls.into_iter().map(|c| format!("    {c}")));
        }
        let events: Vec<String> = self
            .fired
            .borrow()
            .iter()
            .map(|event| {
                format!(
                    "{}  {}   (at {})",
                    event.event_type,
                    event.data,
                    elapsed(self.since_start(event.at))
                )
            })
            .collect();
        if !events.is_empty() {
            report.push(format!(
                "{} fired event(s) that no `expect_fired_event` mentioned:",
                events.len()
            ));
            report.extend(events.into_iter().map(|e| format!("    {e}")));
        }
        let refusals = self.refusals.unused();
        if !refusals.is_empty() {
            report.push(format!("{} refusal(s) that no call used:", refusals.len()));
            report.extend(refusals.into_iter().map(|r| format!("    {r}")));
        }
        #[cfg(feature = "mqtt")]
        {
            let messages = self.unclaimed_messages();
            if !messages.is_empty() {
                report.push(format!(
                    "{} MQTT message(s) (not retained) that no `expect_published` mentioned:",
                    messages.len()
                ));
                report.extend(messages.into_iter().map(|m| format!("    {m}")));
            }
        }
        let lines: Vec<String> = self.lines.with(|lines| {
            lines
                .iter()
                .filter(|l| !l.claimed && (l.level <= Level::WARN || l.message == DRY_RUN_MESSAGE))
                .map(ToString::to_string)
                .collect()
        });
        if !lines.is_empty() {
            report.push(format!(
                "{} warning(s), error(s) or dry-run call(s) that no `expect_log` or \
                 `expect_dry_call` mentioned:",
                lines.len()
            ));
            report.extend(lines.into_iter().map(|l| format!("    {l}")));
        }
        if report.is_empty() {
            return None;
        }
        let headline = self
            .automation_problems()
            .into_iter()
            .next()
            .unwrap_or_else(|| "the scenario ended with things nobody expected".to_owned());
        let mut body = vec!["expected: nothing that the test did not mention".to_owned()];
        body.push("happened:".to_owned());
        body.extend(report);
        Some((headline, body))
    }

    /// The automations that failed or panicked and that the test has not mentioned, in words.
    fn automation_problems(&self) -> Vec<String> {
        self.lines.with(|lines| {
            lines
                .iter()
                .filter(|l| !l.claimed && l.level == Level::ERROR)
                .filter_map(|l| {
                    let what = match l.message.as_str() {
                        "automation panicked" => ("panicked", l.field("panic")),
                        "automation failed" => ("failed", l.field("error")),
                        _ => return None,
                    };
                    Some(format!(
                        "the automation `{}` {}: {}",
                        l.field("automation").unwrap_or("?"),
                        what.0,
                        what.1.unwrap_or("(no message)")
                    ))
                })
                .collect()
        })
    }

    /// Takes the WARN lines from line `from` on that begin with `prefix`: warnings that the
    /// kit itself caused just now, when it broke something on purpose. (The runtime warns
    /// when a connection ends; a test that ended it on purpose does not have to say so. The
    /// same warning at another time still has to be mentioned.)
    pub(crate) fn claim_warnings(&self, from: usize, prefix: &str) {
        self.lines.with(|lines| {
            for line in lines
                .iter_mut()
                .skip(from)
                .filter(|line| line.level == Level::WARN && line.message.starts_with(prefix))
            {
                line.claimed = true;
            }
        });
    }

    /// Moves what the fake has recorded into the order-keeping inbox, and the log lines that
    /// matter into the timeline.
    pub(crate) fn sync(&self) {
        {
            let mut inbox = self.inbox.borrow_mut();
            for call in self.fake.take_calls() {
                self.journal.push(
                    self.since_start(call.at),
                    format!("call  {}", Shape::of_recorded(&call)),
                );
                inbox.push_back(call);
            }
        }
        {
            let mut fired = self.fired.borrow_mut();
            for event in self.fake.take_fired_events() {
                self.journal.push(
                    self.since_start(event.at),
                    format!("event {}  {}", event.event_type, event.data),
                );
                fired.push_back(event);
            }
        }
        #[cfg(feature = "mqtt")]
        self.sync_published();
        let seen = self.logged.get();
        let news: Vec<(Duration, String)> = self.lines.with(|lines| {
            self.logged.set(lines.len());
            lines
                .iter()
                .skip(seen)
                .filter(|l| l.level <= Level::WARN || l.message == DRY_RUN_MESSAGE)
                .map(|l| {
                    let text = if l.message == DRY_RUN_MESSAGE {
                        format!("dry-run call  {}", dry_shape(l))
                    } else {
                        format!("{:<5} {}", l.level, l.text())
                    };
                    (l.at, text)
                })
                .collect()
        });
        for (at, text) in news {
            self.journal.push(at, text);
        }
    }

    pub(crate) fn record(&self, text: String) {
        self.sync();
        self.journal.push(self.now(), text);
    }

    // ---- failure ----

    /// Fails the test: what was expected and what happened (`body`), a note for every
    /// automation that failed, panicked or ended, and the timeline.
    #[track_caller]
    pub(crate) fn fail(&self, headline: &str, body: Vec<String>) -> ! {
        self.sync();
        let mut text = format!("{headline} ({} into the scenario)\n", elapsed(self.now()));
        for line in body {
            let _ = writeln!(text, "  {line}");
        }
        for problem in self.automation_problems() {
            let _ = writeln!(text, "  note: {problem}");
        }
        let finished: Vec<String> = self.lines.with(|lines| {
            lines
                .iter()
                .filter(|l| l.message == "automation finished")
                .map(|l| {
                    format!(
                        "the automation `{}` returned at {} and does not run again until the \
                         next connection",
                        l.field("automation").unwrap_or("?"),
                        elapsed(l.at)
                    )
                })
                .collect()
        });
        for note in finished {
            let _ = writeln!(text, "  note: {note}");
        }
        text.push_str("the scenario so far:\n");
        text.push_str(&self.journal.tail_text(24));
        panic!("{text}");
    }
}
