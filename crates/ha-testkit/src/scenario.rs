//! [`Scenario`]: what a test sets up. [`Run`]: the program running it, and everything a test
//! does and checks while it runs.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use ha_runtime::call::ToServiceCall;
use ha_runtime::entity::Entity;
use ha_runtime::jiff::civil::DateTime;
use ha_runtime::runtime::{BoxError, RunError};
use ha_runtime::service::ServiceCall;
use ha_runtime::state::RawState;
use ha_runtime::testing::{Batch, CallReply, FakeHa, HangGuard, REAL_TIME_LIMIT, RecordedCall};
use ha_runtime::{Ha, Runtime, Store};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::Level;

use crate::devices::{Faults, obey};
use crate::format::{Shape, elapsed};
use crate::log::{Line, Lines, capture};
use crate::show::Show;

type Boxed =
    Arc<dyn Fn(Ha) -> Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>> + Send + Sync>;
type Handler = Box<dyn FnMut(&RecordedCall, &mut Batch<'_>) -> CallReply + Send>;

/// The message that a dry-run call is logged with (see `ha_runtime::call`).
const DRY_RUN_MESSAGE: &str = "dry run: service call not sent";

/// The world and the program of one test, before it starts. Every method but
/// [`start`](Self::start) only describes; nothing runs until `start`.
///
/// ```
/// use ha_runtime::entity::Light;
/// use ha_testkit::{Scenario, on};
///
/// const PORCH: Light = Light::new("light.porch");
///
/// # async fn demo() {
/// let run = Scenario::new()
///     .state(PORCH, on().brightness_pct(60))
///     .devices_obey()
///     // .automation("porch_light", porch_light)
///     .start()
///     .await;
/// run.expect_no_calls();
/// run.finish().await;
/// # }
/// ```
pub struct Scenario {
    fake: FakeHa,
    automations: Vec<(String, Boxed)>,
    dry_run: bool,
    store: Store,
    obey: bool,
    react: Option<Handler>,
    faults: Faults,
    lenient: bool,
    trigger_subscriptions: usize,
    #[cfg(feature = "mqtt")]
    broker: Option<(ha_mqtt::testing::FakeBroker, String)>,
}

impl Default for Scenario {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Scenario {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scenario")
            .field("automations", &self.automations.len())
            .field("dry_run", &self.dry_run)
            .finish_non_exhaustive()
    }
}

impl Scenario {
    /// An empty home, running, with an in-memory store, no broker and live (not dry-run)
    /// automations.
    #[must_use]
    pub fn new() -> Self {
        Self {
            fake: FakeHa::new(),
            automations: Vec::new(),
            dry_run: false,
            store: Store::in_memory(),
            obey: false,
            react: None,
            faults: Faults::default(),
            lenient: false,
            trigger_subscriptions: 0,
            #[cfg(feature = "mqtt")]
            broker: None,
        }
    }

    /// The time at the start, in Home Assistant's time zone: `.at(date(2026, 3, 28).at(18,
    /// 0, 0, 0), "Europe/Berlin")`.
    #[must_use]
    pub fn at(self, local: DateTime, time_zone: &str) -> Self {
        self.fake.set_time_zone(time_zone);
        self.fake.set_local_time(local);
        self
    }

    /// An entity shows this at the start. `Show` is typed by entity: `on()` fits a light and
    /// not a number sensor.
    #[must_use]
    pub fn state<E: Entity>(self, entity: E, shown: impl Show<E>) -> Self {
        let (state, attributes) = shown.into_state();
        self.fake
            .set_state(entity, &state, Value::Object(attributes));
        self
    }

    /// Lights, switches, fans and input booleans do what they are told (a light that is
    /// told to turn on turns on, unless it is unavailable), and a thermostat that is told a
    /// temperature shows it. Break one on purpose with [`Run::deafen`].
    #[must_use]
    pub fn devices_obey(mut self) -> Self {
        self.obey = true;
        self
    }

    /// What else the home does about a service call. Runs after the standard behaviour.
    #[must_use]
    pub fn react(
        mut self,
        handler: impl FnMut(&RecordedCall, &mut Batch<'_>) -> CallReply + Send + 'static,
    ) -> Self {
        self.react = Some(Box::new(handler));
        self
    }

    /// The automations are in dry-run mode: calls are logged, not sent.
    #[must_use]
    pub fn dry_run(mut self) -> Self {
        self.dry_run = true;
        self
    }

    /// A store that already holds something (see [`Store::in_memory`]).
    #[must_use]
    pub fn store(mut self, store: Store) -> Self {
        self.store = store;
        self
    }

    /// Waits at the start until the automations have this many trigger subscriptions.
    #[must_use]
    pub fn waits_for_triggers(mut self, count: usize) -> Self {
        self.trigger_subscriptions = count;
        self
    }

    /// Does not fail [`Run::finish`] for calls and warnings that the test never mentioned.
    /// The default is strict: whatever happened and was not expected is an error.
    #[must_use]
    pub fn lenient(mut self) -> Self {
        self.lenient = true;
        self
    }

    /// An MQTT broker, and the program's own entities on it under the node `node` (needs
    /// the feature `mqtt`).
    #[cfg(feature = "mqtt")]
    #[must_use]
    pub fn mqtt(mut self, node: &str) -> Self {
        self.broker = Some((ha_mqtt::testing::FakeBroker::new(), node.to_owned()));
        self
    }

    /// An automation to run, as the runtime runs it.
    #[must_use]
    pub fn automation<F, Fut, E>(mut self, name: &str, automation: F) -> Self
    where
        F: Fn(Ha) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), E>> + Send + 'static,
        E: Into<BoxError>,
    {
        let boxed: Boxed = Arc::new(move |ha| {
            let run = automation(ha);
            Box::pin(async move { run.await.map_err(Into::into) })
        });
        self.automations.push((name.to_owned(), boxed));
        self
    }

    /// Starts the program and waits until it has connected and looked around.
    ///
    /// Also arms a watchdog in real time: a test that never really waits (an automation that
    /// loops without an `await` that takes time) ends the test process after 20 seconds with
    /// a message, instead of hanging.
    pub async fn start(mut self) -> Run {
        let hang = HangGuard::arm(REAL_TIME_LIMIT);
        let start = Instant::now();
        let (lines, log_guard) = capture(start);
        let faults = self.faults.clone();
        let obeying = self.obey;
        let mut react = self.react.take();
        self.fake.on_call(move |call, home| {
            if obeying {
                obey(&faults, call, home);
            }
            match react.as_mut() {
                Some(react) => react(call, home),
                None => CallReply::Done,
            }
        });
        let run = Run {
            fake: self.fake,
            faults: self.faults,
            store: self.store,
            dry_run: self.dry_run,
            automations: self.automations,
            lenient: self.lenient,
            trigger_subscriptions: self.trigger_subscriptions,
            #[cfg(feature = "mqtt")]
            broker: self.broker,
            program: RefCell::new(None),
            start,
            lines,
            inbox: RefCell::new(VecDeque::new()),
            journal: RefCell::new(Vec::new()),
            finished: Cell::new(false),
            _log_guard: log_guard,
            _hang: hang,
        };
        let names: Vec<&str> = run
            .automations
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        run.record(format!("start: {}", names.join(", ")));
        let program = run.spawn_program().await;
        *run.program.borrow_mut() = Some(program);
        run.settle().await;
        run
    }
}

struct Program {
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
#[must_use = "end a run with `finish().await`"]
pub struct Run {
    fake: FakeHa,
    faults: Faults,
    store: Store,
    dry_run: bool,
    automations: Vec<(String, Boxed)>,
    lenient: bool,
    trigger_subscriptions: usize,
    #[cfg(feature = "mqtt")]
    broker: Option<(ha_mqtt::testing::FakeBroker, String)>,
    program: RefCell<Option<Program>>,
    start: Instant,
    lines: Lines,
    inbox: RefCell<VecDeque<RecordedCall>>,
    journal: RefCell<Vec<(Duration, String)>>,
    finished: Cell<bool>,
    _log_guard: tracing::subscriber::DefaultGuard,
    _hang: HangGuard,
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
        assert!(
            self.finished.get() || std::thread::panicking(),
            "a `Run` was dropped without `finish().await`: nothing checked that the program \
             stopped cleanly or that no call was left unchecked"
        );
    }
}

/// A typed service as a call, to put in a list for [`Run::expect_calls`].
#[must_use]
pub fn call(service: &impl ToServiceCall) -> ServiceCall {
    service.to_service_call()
}

impl Run {
    // ---- the program ----

    async fn spawn_program(&self) -> Program {
        let mut builder = Runtime::builder()
            .connector(self.fake.connector())
            .dry_run(self.dry_run)
            .store(self.store.clone());
        for (name, automation) in &self.automations {
            let automation = Arc::clone(automation);
            builder = builder.automation(name.clone(), move |ha| automation(ha));
        }
        #[cfg(feature = "mqtt")]
        if let Some((broker, node)) = &self.broker {
            let owner = ha_mqtt::entities::Entities::builder(node.as_str())
                .start(broker.connector(), ha_mqtt::Options::new(node.as_str()))
                .expect("MQTT options that a test can build");
            builder = builder.mqtt(owner);
        }
        let runtime = builder.build().expect("a runtime");
        let (stop, stopped) = oneshot::channel::<()>();
        let run = tokio::spawn(runtime.run_until(stopped));
        self.fake.wait_until_subscribed().await;
        if self.trigger_subscriptions > 0 {
            self.fake
                .wait_until_trigger_subscriptions(self.trigger_subscriptions)
                .await;
        }
        Program { stop, run }
    }

    async fn stop_program(&self) {
        let program = self.program.borrow_mut().take();
        if let Some(program) = program {
            drop(program.stop);
            program
                .run
                .await
                .expect("the runtime task")
                .expect("a clean stop");
        }
    }

    /// The program stops cleanly and starts again against the same Home Assistant, store and
    /// broker: a restart of the service. What the store and the broker kept is still there.
    ///
    /// # Panics
    ///
    /// If the program does not stop cleanly.
    pub async fn restart_program(&self) {
        self.record("restart the program".to_owned());
        self.stop_program().await;
        let program = self.spawn_program().await;
        *self.program.borrow_mut() = Some(program);
        self.settle().await;
    }

    /// Stops the program, and checks everything: the program stopped cleanly, no call is
    /// left that the test did not expect, no warning or error was logged that the test did
    /// not expect.
    ///
    /// # Panics
    ///
    /// On any of those.
    pub async fn finish(self) {
        self.settle().await;
        let leftovers = if self.lenient { None } else { self.leftovers() };
        self.finished.set(true);
        self.stop_program().await;
        if let Some(report) = leftovers {
            self.fail("the scenario ended with things nobody expected", report);
        }
    }

    fn leftovers(&self) -> Option<Vec<String>> {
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
                "{} call(s) that no `expect_call` mentioned:",
                calls.len()
            ));
            report.extend(calls.into_iter().map(|c| format!("    {c}")));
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
        (!report.is_empty()).then_some(report)
    }

    // ---- time ----

    /// The time since the scenario started, on the paused clock.
    #[must_use]
    pub fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn since_start(&self, at: Instant) -> Duration {
        at.saturating_duration_since(self.start)
    }

    /// Lets `time` pass, and everything that was waiting for it happen. This is the only
    /// way to move the clock.
    ///
    /// The wait that ends exactly at `time` has ended when this returns, and the clock is
    /// then 1 ms past it (that millisecond is the settling).
    pub async fn advance(&self, time: Duration) {
        self.record(format!("advance {}", elapsed(time).trim_start_matches('+')));
        tokio::time::sleep(time).await;
        self.settle().await;
    }

    /// Lets everything react to what just happened, without moving the clock by more than
    /// a few milliseconds. The one primitive for "has everything reacted?": it covers Home
    /// Assistant, the broker and the automation, in the order that works. The other methods
    /// call it.
    pub async fn settle(&self) {
        self.fake.settle().await;
        #[cfg(feature = "mqtt")]
        if let Some((broker, _)) = &self.broker {
            broker.settle().await;
            self.fake.settle().await;
        }
        self.sync();
    }

    // ---- the home ----

    /// An entity changes to show this. Replaces its attributes. Settles.
    pub async fn set<E: Entity>(&self, entity: E, shown: impl Show<E>) {
        let (state, attributes) = shown.into_state();
        self.record(format!("set {} = {state}", entity.id()));
        self.fake
            .set_state(entity, &state, Value::Object(attributes));
        self.settle().await;
    }

    /// Several entities change in the same instant (one message to the automation, as when a
    /// bridge reports a whole room). Settles.
    pub async fn set_together(&self, changes: impl FnOnce(&mut Changes<'_, '_>)) {
        self.record("set together:".to_owned());
        self.fake.batch(|batch| {
            changes(&mut Changes {
                batch,
                journal: &self.journal,
                start: self.start,
            });
        });
        self.settle().await;
    }

    /// What an entity shows now.
    ///
    /// # Panics
    ///
    /// If the fake home has no such entity.
    #[must_use]
    pub fn raw(&self, entity: impl Entity) -> RawState {
        self.fake
            .state(entity)
            .unwrap_or_else(|| panic!("the fake home has no entity {}", entity.id()))
    }

    /// The state text of an entity: `on`, `21.5`, `unavailable`.
    #[must_use]
    pub fn state(&self, entity: impl Entity) -> String {
        self.raw(entity).state
    }

    /// One attribute of an entity, read as a `T`.
    #[must_use]
    pub fn attr<T: DeserializeOwned>(&self, entity: impl Entity, key: &str) -> Option<T> {
        self.raw(entity).attr(key)
    }

    /// The entity hears nothing: it is reachable but does not do what it is told (needs
    /// [`Scenario::devices_obey`]).
    pub fn deafen(&self, entity: impl Entity) {
        self.record(format!("{} stops hearing commands", entity.id()));
        self.faults.deafen(entity.id());
    }

    /// The entity hears commands again.
    pub fn hear_again(&self, entity: impl Entity) {
        self.record(format!("{} hears commands again", entity.id()));
        self.faults.hear(entity.id());
    }

    /// The connection to Home Assistant breaks. Returns when the program is connected again
    /// (the paused clock runs through the backoff) and settled.
    pub async fn lose_connection(&self) {
        self.record("the connection to Home Assistant breaks".to_owned());
        self.fake.drop_connection();
        self.fake.wait_until_subscribed().await;
        self.settle().await;
        self.claim_generation_end();
    }

    /// Home Assistant restarts: the connection ends, and until
    /// [`ha_running`](Self::ha_running) it is starting. The `restoring` entities are only
    /// restored from the registry (shown as unavailable) until [`loaded`](Self::loaded).
    pub async fn restart_ha(&self, restoring: impl IntoIterator<Item = impl Entity>) {
        self.record("Home Assistant restarts".to_owned());
        self.fake.restart();
        for entity in restoring {
            self.fake.mark_restored(entity);
        }
        self.settle().await;
        self.claim_generation_end();
    }

    /// The runtime warns when a connection ends. A test that ended it on purpose does not
    /// have to say so.
    fn claim_generation_end(&self) {
        self.lines.with(|lines| {
            for line in lines.iter_mut().filter(|line| {
                line.level == Level::WARN && line.message.starts_with("generation ended")
            }) {
                line.claimed = true;
            }
        });
    }

    /// Home Assistant says it is running; waits until the program has subscribed again.
    pub async fn ha_running(&self) {
        self.record("Home Assistant is running".to_owned());
        self.fake.set_core_state("RUNNING");
        self.fake
            .fire_event("homeassistant_started", serde_json::json!({}));
        self.fake.wait_until_subscribed().await;
        self.settle().await;
    }

    /// The integration of a restored entity has loaded: it now shows its real state.
    pub async fn loaded(&self, entity: impl Entity) {
        self.record(format!("{} has loaded", entity.id()));
        self.fake.load(entity);
        self.settle().await;
    }

    /// The fake Home Assistant itself, for what the kit does not cover.
    #[must_use]
    pub fn fake(&self) -> &FakeHa {
        &self.fake
    }

    /// The store the automations share.
    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// What automation `name` has kept under `key`.
    ///
    /// # Panics
    ///
    /// If the store cannot be read.
    #[must_use]
    pub fn remembered<T: DeserializeOwned>(&self, name: &str, key: &str) -> Option<T> {
        self.store.scoped(name).get(key).expect("a readable store")
    }

    /// The broker, from the test's side (needs `Scenario::mqtt`).
    ///
    /// # Panics
    ///
    /// If the scenario has no broker.
    #[cfg(feature = "mqtt")]
    #[must_use]
    pub fn mqtt(&self) -> crate::mqtt::Mqtt<'_> {
        let (broker, _) = self.broker.as_ref().expect("a scenario with `.mqtt(..)`");
        crate::mqtt::Mqtt { run: self, broker }
    }

    // ---- calls ----

    /// Moves what the fake has recorded into the order-keeping inbox.
    fn sync(&self) {
        let mut inbox = self.inbox.borrow_mut();
        for call in self.fake.take_calls() {
            self.journal.borrow_mut().push((
                self.since_start(call.at),
                format!("call  {}", Shape::of_recorded(&call)),
            ));
            inbox.push_back(call);
        }
    }

    pub(crate) fn record(&self, text: String) {
        self.sync();
        self.journal.borrow_mut().push((self.now(), text));
    }

    /// The calls not yet checked are exactly these, in this order. Returns when the first
    /// arrived (time since the start).
    ///
    /// ```text
    /// the calls are not what the scenario expected (+2m01s into the scenario)
    ///   expected, in this order:
    ///     1. light.turn_off  light.porch
    ///   got (every call not yet checked):
    ///     1. light.turn_off  light.porch, light.studio_ceiling   (at +2m00s)
    ///   difference in call 1: target: expected light.porch, got light.porch, light.studio_ceiling
    /// ```
    ///
    /// # Panics
    ///
    /// When the unchecked calls are not exactly `expected`, in this order.
    pub fn expect_calls(&self, expected: impl IntoIterator<Item = ServiceCall>) -> Duration {
        self.check_calls(&expected.into_iter().collect::<Vec<_>>(), true)
    }

    /// Like [`expect_calls`](Self::expect_calls), in any order.
    ///
    /// # Panics
    ///
    /// When the unchecked calls are not exactly `expected`.
    pub fn expect_calls_in_any_order(&self, expected: impl IntoIterator<Item = ServiceCall>) {
        self.check_calls(&expected.into_iter().collect::<Vec<_>>(), false);
    }

    /// Exactly this one call, and nothing else unchecked. See
    /// [`expect_calls`](Self::expect_calls).
    ///
    /// # Panics
    ///
    /// When the unchecked calls are not exactly this one.
    pub fn expect_call(&self, expected: &impl ToServiceCall) -> Duration {
        self.check_calls(&[expected.to_service_call()], true)
    }

    fn check_calls(&self, expected: &[ServiceCall], ordered: bool) -> Duration {
        self.sync();
        let shapes: Vec<Shape> = expected.iter().map(Shape::of_expected).collect();
        let got: Vec<(Shape, Duration)> = self
            .inbox
            .borrow()
            .iter()
            .map(|call| (Shape::of_recorded(call), self.since_start(call.at)))
            .collect();
        match compare(&shapes, &got, ordered) {
            Ok(()) => {
                let first = got.first().map_or(Duration::ZERO, |(_, at)| *at);
                self.inbox.borrow_mut().clear();
                first
            }
            Err(difference) => {
                let mut body = vec![if shapes.is_empty() {
                    "expected: no call".to_owned()
                } else if ordered {
                    "expected, in this order:".to_owned()
                } else {
                    "expected, in any order:".to_owned()
                }];
                body.extend(numbered(shapes.iter().map(ToString::to_string)));
                body.push("got (every call not yet checked):".to_owned());
                body.extend(numbered(
                    got.iter()
                        .map(|(shape, at)| format!("{shape}   (at {})", elapsed(*at))),
                ));
                body.push(difference);
                self.fail("the calls are not what the scenario expected", body)
            }
        }
    }

    /// No call is waiting to be checked.
    ///
    /// # Panics
    ///
    /// If one is.
    pub fn expect_no_calls(&self) {
        self.check_calls(&[], true);
    }

    /// `time` passes and nothing is called: "and nothing else for an hour".
    ///
    /// # Panics
    ///
    /// If something is called.
    pub async fn expect_nothing_for(&self, time: Duration) {
        self.advance(time).await;
        self.expect_no_calls();
    }

    /// The next unchecked call, whatever it is, taken out of the inbox. For a test that
    /// wants to look at one field.
    ///
    /// # Panics
    ///
    /// If there is none.
    pub fn take_call(&self) -> RecordedCall {
        self.sync();
        let call = self.inbox.borrow_mut().pop_front();
        call.unwrap_or_else(|| {
            self.fail("expected a call, but there is none unchecked", Vec::new())
        })
    }

    // ---- the log ----

    /// Every line logged so far at info or above, with the time.
    #[must_use]
    pub fn log(&self) -> Vec<Line> {
        self.lines.with(|lines| lines.clone())
    }

    /// How many lines at `level` contain `text` (in the message or the fields).
    #[must_use]
    pub fn log_count(&self, level: Level, text: &str) -> usize {
        self.lines.with(|lines| {
            lines
                .iter()
                .filter(|line| line.level == level && line.text().contains(text))
                .count()
        })
    }

    /// One line at `level` that contains `text` was logged, and the test has now seen it.
    /// If it was logged twice, the second is still unchecked: that is how "said once" is
    /// written, and a repeated warning shows at [`finish`](Self::finish).
    ///
    /// # Panics
    ///
    /// If there is none.
    pub fn expect_log(&self, level: Level, text: &str) -> Line {
        let found = self.lines.with(|lines| {
            let line = lines
                .iter_mut()
                .find(|line| !line.claimed && line.level == level && line.text().contains(text))?;
            line.claimed = true;
            Some(line.clone())
        });
        found.unwrap_or_else(|| {
            let mut body = vec![format!("expected a {level} line that contains: {text}")];
            let same: Vec<String> = self.lines.with(|lines| {
                lines
                    .iter()
                    .filter(|line| line.level == level)
                    .map(ToString::to_string)
                    .collect()
            });
            body.push(format!("{level} lines so far ({}):", same.len()));
            body.extend(same.into_iter().rev().take(8).map(|l| format!("    {l}")));
            self.fail("a line was not logged", body)
        })
    }

    /// The automation, in dry-run mode, would have made this call. Mentioned once, it is
    /// checked once.
    ///
    /// # Panics
    ///
    /// If it did not.
    pub fn expect_dry_call(&self, expected: &impl ToServiceCall) {
        let expected = Shape::of_expected(&expected.to_service_call());
        let mut seen = Vec::new();
        let found = self.lines.with(|lines| {
            for line in lines
                .iter_mut()
                .filter(|l| !l.claimed && l.message == DRY_RUN_MESSAGE)
            {
                let shape = dry_shape(line);
                if shape.matches(&expected) {
                    line.claimed = true;
                    return true;
                }
                seen.push(format!("{shape}   (at {})", elapsed(line.at)));
            }
            false
        });
        if !found {
            let mut body = vec![format!("expected the dry-run call: {expected}")];
            body.push("dry-run calls not yet checked:".to_owned());
            body.extend(numbered(seen.into_iter()));
            self.fail("the automation did not log that dry-run call", body);
        }
    }

    // ---- failure ----

    fn fail(&self, headline: &str, body: Vec<String>) -> ! {
        let mut text = format!("{headline} ({} into the scenario)\n", elapsed(self.now()));
        for line in body {
            let _ = writeln!(text, "  {line}");
        }
        {
            let journal = self.journal.borrow();
            let skipped = journal.len().saturating_sub(24);
            text.push_str("the scenario so far");
            if skipped > 0 {
                let _ = write!(text, " (the last 24 of {} steps)", journal.len());
            }
            text.push_str(":\n");
            for (at, step) in journal.iter().skip(skipped) {
                let _ = writeln!(text, "  {:>9}  {step}", elapsed(*at));
            }
        }
        let alarms: Vec<String> = self.lines.with(|lines| {
            lines
                .iter()
                .filter(|l| l.level <= Level::WARN)
                .map(ToString::to_string)
                .collect()
        });
        if !alarms.is_empty() {
            text.push_str("warnings and errors in the log:\n");
            for line in alarms.iter().take(10) {
                let _ = writeln!(text, "  {line}");
            }
        }
        panic!("{text}");
    }
}

/// Several changes in the same instant. See [`Run::set_together`].
pub struct Changes<'a, 'b> {
    batch: &'a mut Batch<'b>,
    journal: &'a RefCell<Vec<(Duration, String)>>,
    start: Instant,
}

impl Changes<'_, '_> {
    /// One of the changes.
    pub fn set<E: Entity>(&mut self, entity: E, shown: impl Show<E>) -> &mut Self {
        let (state, attributes) = shown.into_state();
        self.journal
            .borrow_mut()
            .push((self.start.elapsed(), format!("  {} = {state}", entity.id())));
        self.batch
            .set_state(entity, &state, Value::Object(attributes));
        self
    }
}

fn numbered(items: impl Iterator<Item = String>) -> Vec<String> {
    items
        .enumerate()
        .map(|(index, item)| format!("  {}. {item}", index + 1))
        .collect()
}

/// `Ok` if the calls are the expected ones, else the first difference in words.
fn compare(expected: &[Shape], got: &[(Shape, Duration)], ordered: bool) -> Result<(), String> {
    if ordered {
        for (index, (want, (have, _))) in expected.iter().zip(got).enumerate() {
            if !want.matches(have) {
                let reasons = want.differences(have).join("; ");
                return Err(format!("difference in call {}: {reasons}", index + 1));
            }
        }
    } else {
        let mut remaining: Vec<&Shape> = got.iter().map(|(shape, _)| shape).collect();
        for want in expected {
            match remaining.iter().position(|have| want.matches(have)) {
                Some(index) => {
                    remaining.remove(index);
                }
                None => return Err(format!("no call matches: {want}")),
            }
        }
    }
    match expected.len().cmp(&got.len()) {
        std::cmp::Ordering::Equal => Ok(()),
        std::cmp::Ordering::Greater => Err(format!(
            "{} call(s) expected, only {} arrived",
            expected.len(),
            got.len()
        )),
        std::cmp::Ordering::Less => Err(format!(
            "{} call(s) expected, but {} arrived: the extra ones were not expected",
            expected.len(),
            got.len()
        )),
    }
}

fn dry_shape(line: &Line) -> Shape {
    let json = |key: &str| {
        line.field(key)
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .unwrap_or(Value::Null)
    };
    Shape::build(
        format!(
            "{}.{}",
            line.field("domain").unwrap_or("?"),
            line.field("service").unwrap_or("?")
        ),
        json("target"),
        json("data"),
    )
}
