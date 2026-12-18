//! [`Scenario`]: what a test sets up. [`Run`]: the program running it, and everything a test
//! does and checks while it runs.
#![expect(clippy::expect_used, clippy::panic)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::future::Future;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crabode_runtime::call::ToServiceCall;
use crabode_runtime::entity::{Entity, Light};
use crabode_runtime::features::HasFeatures;
use crabode_runtime::jiff::civil::DateTime;
use crabode_runtime::runtime::{BoxError, RunError};
use crabode_runtime::service::ServiceCall;
use crabode_runtime::state::{ColorMode, RawState};
use crabode_runtime::testing::{
    Batch, CallReply, FakeHa, FiredEvent, HangGuard, REAL_TIME_LIMIT, RecordedCall,
};
use crabode_runtime::{Ha, Runtime, Store};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::Level;

use crate::devices::{Faults, Refusals, obey};
use crate::format::{Shape, elapsed};
use crate::log::{Line, Lines, capture};
use crate::show::Show;

type Boxed =
    Arc<dyn Fn(Ha) -> Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>> + Send + Sync>;
type Handler = Box<dyn FnMut(&RecordedCall, &mut Batch<'_>) -> CallReply + Send>;

/// The message that a dry-run call is logged with (see `crabode_runtime::call`).
const DRY_RUN_MESSAGE: &str = "dry run: service call not sent";

/// How long, in scenario time, the kit waits for something it waits for itself (the program
/// connecting, Home Assistant starting) before it calls the scenario stuck.
const WAIT_LIMIT: Duration = Duration::from_secs(600);

thread_local! {
    /// Whether a [`Run`] is alive on this thread. The log capture is per thread, so there can
    /// be one at a time.
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

/// One step of a scenario, as the failure messages list them. See [`Run::timeline`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Step {
    /// When it happened, counted from the start of the scenario on the paused clock.
    pub at: Duration,
    /// What happened, in words: `set sensor.x = 21`, `call  light.turn_on  light.porch`,
    /// `WARN  something`.
    pub text: String,
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:>9}  {}", elapsed(self.at), self.text)
    }
}

/// The steps so far, shared with the watchdog thread.
#[derive(Debug, Clone, Default)]
pub(crate) struct Journal(Arc<Mutex<Vec<Step>>>);

impl Journal {
    pub(crate) fn push(&self, at: Duration, text: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Step { at, text });
    }

    /// The steps in the order of their times (steps at the same time keep the order they were
    /// written in).
    fn steps(&self) -> Vec<Step> {
        let mut steps = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        steps.sort_by_key(|step| step.at);
        steps
    }

    fn tail_text(&self, count: usize) -> String {
        let steps = self.steps();
        let skipped = steps.len().saturating_sub(count);
        let mut text = String::new();
        if skipped > 0 {
            let _ = writeln!(text, "  ({skipped} earlier steps not shown)");
        }
        for step in steps.iter().skip(skipped) {
            let _ = writeln!(text, "  {step}");
        }
        text
    }
}

/// The world and the program of one test, before it starts. Every method but
/// [`start`](Self::start) only describes; nothing runs until `start`.
///
/// ```
/// use crabode_runtime::entity::Light;
/// use crabode_testkit::{Scenario, on};
///
/// const PORCH: Light = Light::new("light.porch");
///
/// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
/// let run = Scenario::new()
///     .state(PORCH, on().brightness_pct(60))
///     .devices_obey()
///     .start()
///     .await;
/// run.expect_no_calls();
/// run.finish().await;
/// # });
/// ```
pub struct Scenario {
    fake: FakeHa,
    automations: Vec<(String, Boxed)>,
    dry_run: bool,
    store: Store,
    presets: Vec<(String, String, Value)>,
    obey: bool,
    react: Option<Handler>,
    faults: Faults,
    lenient: bool,
    trigger_subscriptions: usize,
    real_time_limit: Duration,
    queue_limit: Option<NonZeroUsize>,
    #[cfg(feature = "mqtt")]
    broker: Option<(crabode_mqtt::testing::FakeBroker, String)>,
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
            presets: Vec::new(),
            obey: false,
            react: None,
            faults: Faults::default(),
            lenient: false,
            trigger_subscriptions: 0,
            real_time_limit: REAL_TIME_LIMIT,
            queue_limit: None,
            #[cfg(feature = "mqtt")]
            broker: None,
        }
    }

    /// The time at the start, in Home Assistant's time zone.
    ///
    /// ```
    /// use crabode_runtime::jiff::civil::date;
    /// use crabode_testkit::Scenario;
    ///
    /// // 18:00 in Berlin on the evening before the clocks go forward.
    /// let scenario = Scenario::new().starting_at(date(2026, 3, 28).at(18, 0, 0, 0), "Europe/Berlin");
    /// # let _ = scenario;
    /// ```
    #[must_use]
    pub fn starting_at(self, local: DateTime, time_zone: &str) -> Self {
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

    /// Several entities show the same at the start: `.states(LAMPS, off())`.
    #[must_use]
    #[expect(clippy::needless_pass_by_value)]
    pub fn states<E: Entity, S: Show<E> + Clone>(
        mut self,
        entities: impl IntoIterator<Item = E>,
        shown: S,
    ) -> Self {
        for entity in entities {
            self = self.state(entity, shown.clone());
        }
        self
    }

    /// Many entities show their own state at the start, from an iterator of `(entity, state)`:
    /// `.states_from(lamps.map(|lamp| (lamp, off())))`. The entities are of one type and
    /// shown with one kind of state; for a mix call [`state`](Self::state) for each. The
    /// automations get the whole home as one snapshot when they start, so the order does
    /// not matter here; to change many at once later, see [`Run::set_all`].
    #[must_use]
    pub fn states_from<E: Entity, S: Show<E>>(
        mut self,
        states: impl IntoIterator<Item = (E, S)>,
    ) -> Self {
        for (entity, shown) in states {
            self = self.state(entity, shown);
        }
        self
    }

    /// What an entity can do: its `supported_features`, which it shows in every state from
    /// now on, as in Home Assistant. Typed by entity: a cover takes `CoverFeatures`.
    ///
    /// A call of a generated service that needs a feature the entity lacks then fails in the
    /// automation, before it is sent, as it would against Home Assistant
    /// ([`ServiceErrorKind::Unsupported`](crabode_runtime::call::ServiceErrorKind::Unsupported)).
    /// An entity that is given no features is not checked.
    ///
    /// ```
    /// use crabode_runtime::entity::Cover;
    /// use crabode_runtime::features::CoverFeatures;
    /// use crabode_testkit::{Scenario, raw_state};
    ///
    /// const GATE: Cover = Cover::new("cover.gate");
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .state(GATE, raw_state("closed"))
    ///     .supports(GATE, CoverFeatures::OPEN | CoverFeatures::CLOSE)
    ///     .start()
    ///     .await;
    /// assert_eq!(run.attribute::<u64>(GATE, "supported_features"), Some(3));
    /// run.finish().await;
    /// # });
    /// ```
    #[must_use]
    pub fn supports<E: HasFeatures>(self, entity: E, features: E::Features) -> Self {
        self.fake.set_supported_features(entity, features);
        self
    }

    /// The colour modes a light supports (`supported_color_modes`), shown in every state from
    /// now on. A call that sets a colour the light has no mode for then fails like one that
    /// needs a [feature](Self::supports) it lacks.
    #[must_use]
    pub fn color_modes(self, light: Light, modes: impl IntoIterator<Item = ColorMode>) -> Self {
        self.fake.set_supported_color_modes(light, modes);
        self
    }

    /// The fake Home Assistant before the start, for what the kit does not cover (a call
    /// that will be refused, a command that is refused, the version it reports). Do not
    /// give it a call handler with `on_call`: that replaces the one of the kit
    /// ([`devices_obey`](Self::devices_obey), [`home_reacts`](Self::home_reacts)).
    #[must_use]
    pub fn fake_home_assistant(&self) -> &FakeHa {
        &self.fake
    }

    /// The fake broker before the start (needs [`with_mqtt`](Self::with_mqtt)): a broker that
    /// refuses connections, or a message that another client left retained before the program
    /// starts (`.publish(Publish::text(topic, payload).retain(true))`).
    ///
    /// # Panics
    ///
    /// If the scenario has no broker.
    #[cfg(feature = "mqtt")]
    #[must_use]
    pub fn fake_broker(&self) -> &crabode_mqtt::testing::FakeBroker {
        &self
            .broker
            .as_ref()
            .expect("a scenario with `.with_mqtt(..)` before `fake_broker()`")
            .0
    }

    /// Lights, switches, fans and input booleans do what they are told (a light that is
    /// told to turn on turns on, unless it is unavailable), and a thermostat that is told a
    /// temperature shows it. Break one on purpose with [`Run::stop_obeying`].
    #[must_use]
    pub fn devices_obey(mut self) -> Self {
        self.obey = true;
        self
    }

    /// What else the home does about a service call: the rules that are this home's own (a
    /// group of lamps that follows its members). Runs after the standard behaviour of
    /// [`devices_obey`](Self::devices_obey); the last handler given is the one that is used.
    #[must_use]
    pub fn home_reacts(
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

    /// The store of automation `name` holds `value` under `key` at the start, as if an
    /// earlier run of the program had kept it.
    ///
    /// ```
    /// # use crabode_testkit::Scenario;
    /// let scenario = Scenario::new().remembers("attic_hot", "told", &true);
    /// # let _ = scenario;
    /// ```
    ///
    /// # Panics
    ///
    /// If `value` cannot be turned into JSON.
    #[must_use]
    pub fn remembers<T: Serialize + ?Sized>(mut self, name: &str, key: &str, value: &T) -> Self {
        let value = serde_json::to_value(value).expect("a value that can be stored");
        self.presets.push((name.to_owned(), key.to_owned(), value));
        self
    }

    /// What a Home Assistant template renders to, for the automations that render it
    /// ([`Ha::render_template`]). The fake renders plain text as it is and `{{ name }}` as a
    /// variable; any other template needs this, or it fails. See also
    /// [`Run::render_template_as`].
    #[must_use]
    pub fn renders(self, template: &str, result: Value) -> Self {
        self.fake.render_template_as(template, result);
        self
    }

    /// The token is not an administrator's: Home Assistant refuses what it refuses such a user
    /// (`fire_event`, `execute_script`, triggers, most event subscriptions). See
    /// [`FakeHa::set_admin`].
    #[must_use]
    pub fn not_admin(self) -> Self {
        self.fake.set_admin(false);
        self
    }

    /// The home has these services (domain, service) and no others: a call of any other is
    /// refused as Home Assistant refuses it (`not_found`, `service_not_found`), so a misspelt
    /// service fails the test. Without this, every service is accepted. See
    /// [`FakeHa::refuse_unknown_services`].
    ///
    /// ```
    /// # use crabode_testkit::Scenario;
    /// let scenario = Scenario::new().only_services([("light", "turn_on"), ("light", "turn_off")]);
    /// # let _ = scenario;
    /// ```
    #[must_use]
    pub fn only_services<'a>(self, services: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        for (domain, service) in services {
            self.fake.add_service(domain, service);
        }
        self.fake.refuse_unknown_services();
        self
    }

    /// Waits at the start until the automations have this many trigger subscriptions.
    #[must_use]
    pub fn waiting_for_triggers(mut self, count: usize) -> Self {
        self.trigger_subscriptions = count;
        self
    }

    /// Does not fail [`Run::finish`] for calls, messages and warnings that the test never
    /// mentioned. The default is strict: whatever happened and was not expected is an error.
    #[must_use]
    pub fn lenient(mut self) -> Self {
        self.lenient = true;
        self
    }

    /// How long, in real time, the scenario may take before the watchdog ends the test
    /// process with a report (default: 20 seconds). Only an automation that never waits
    /// gets there: the clock is paused, so waiting costs no real time.
    ///
    /// The watchdog cannot stop one test alone (the automation never gives the thread back),
    /// so it ends the whole test binary with exit code 101, and the other tests of that binary
    /// report nothing. The environment variable `CRABODE_TESTKIT_REAL_TIME_LIMIT` overrides the
    /// limit of every scenario: a number of seconds, or `off` (under a debugger).
    #[must_use]
    pub fn real_time_limit(mut self, limit: Duration) -> Self {
        self.real_time_limit = limit;
        self
    }

    /// How many items each stream of the program holds for an automation that has not read
    /// them yet: the events, changes and trigger firings from Home Assistant, and the MQTT
    /// messages and commands (default: 4096, as in a real program). An automation that falls
    /// that far behind gets a [`Lagged`](crabode_runtime::Lagged) where items were dropped;
    /// a small limit is how a test makes that happen.
    ///
    /// ```
    /// use std::num::NonZeroUsize;
    /// use std::time::Duration;
    /// use crabode_runtime::Ha;
    /// use crabode_runtime::runtime::BoxError;
    /// use crabode_testkit::Scenario;
    /// use serde_json::json;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .queue_limit(NonZeroUsize::new(1).unwrap())
    ///     .automation("doorbell", |ha: Ha| async move {
    ///         let mut rings = ha
    ///             .client()
    ///             .subscribe("subscribe_events", json!({"event_type": "doorbell"}))
    ///             .await?;
    ///         // Busy for a minute: the rings of that minute do not all fit.
    ///         tokio::time::sleep(Duration::from_secs(60)).await;
    ///         while let Some(ring) = rings.next().await {
    ///             match ring {
    ///                 Ok(_) => tracing::info!("ring"),
    ///                 Err(lagged) => tracing::warn!(missed = lagged.missed, "rings missed"),
    ///             }
    ///         }
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// for _ in 0..3 {
    ///     run.fire_event("doorbell", json!({})).await;
    /// }
    /// run.advance(Duration::from_secs(60)).await;
    /// run.expect_warning("rings missed");
    /// run.finish().await;
    /// # });
    /// ```
    #[must_use]
    pub fn queue_limit(mut self, limit: NonZeroUsize) -> Self {
        self.queue_limit = Some(limit);
        self
    }

    /// An MQTT broker, and the program's own entities on it under the node `node` (needs
    /// the feature `mqtt`).
    #[cfg(feature = "mqtt")]
    #[must_use]
    pub fn with_mqtt(mut self, node: &str) -> Self {
        self.broker = Some((crabode_mqtt::testing::FakeBroker::new(), node.to_owned()));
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
    /// # Panics
    ///
    /// - if the clock is not paused: use `#[tokio::test(start_paused = true)]`;
    /// - if another [`Run`] is alive on this thread (the log capture is per thread, so a test
    ///   has one run at a time; a second one after `finish` is fine);
    /// - if the program does not connect.
    pub async fn start(mut self) -> Run {
        require_paused_clock();
        assert!(
            !ACTIVE.with(Cell::get),
            "a second `Run` was started while another is alive on this thread: the log capture \
             belongs to one run at a time. Finish the first (`run.finish().await`) before \
             starting the next."
        );
        for (name, key, value) in std::mem::take(&mut self.presets) {
            self.store
                .scoped(&name)
                .set(&key, &value)
                .await
                .expect("a store that takes the value of `remembers`");
        }
        // From here on nothing panics before the `Run` exists, whose `Drop` clears the flag.
        ACTIVE.with(|active| active.set(true));
        let start = Instant::now();
        let journal = Journal::default();
        let names: Vec<String> = self.automations.iter().map(|(n, _)| n.clone()).collect();
        let hang = real_time_limit(self.real_time_limit).map(|limit| {
            let journal = journal.clone();
            let names = names.clone();
            let test = std::thread::current()
                .name()
                .unwrap_or("(unnamed)")
                .to_owned();
            HangGuard::arm_with_report(limit, move || hang_report(&test, limit, &names, &journal))
        });
        let (lines, log_guard) = capture(start);
        let faults = self.faults.clone();
        let refusals = Refusals::default();
        let refusing = refusals.clone();
        let handler_journal = journal.clone();
        let obeying = self.obey;
        let mut react = self.react.take();
        self.fake.on_call(move |call, home| {
            if let Some((code, message)) = refusing.take_for(call) {
                handler_journal.push(
                    start.elapsed(),
                    format!("refused  {}.{}  ({code})", call.domain, call.service),
                );
                return CallReply::refused(code, message);
            }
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
            refusals,
            broken_from: Cell::new(None),
            store: self.store,
            dry_run: self.dry_run,
            automations: self.automations,
            lenient: self.lenient,
            trigger_subscriptions: self.trigger_subscriptions,
            queue_limit: self.queue_limit,
            #[cfg(feature = "mqtt")]
            broker: self.broker,
            #[cfg(feature = "mqtt")]
            pub_inbox: RefCell::new(Vec::new()),
            program: RefCell::new(None),
            start,
            lines,
            logged: Cell::new(0),
            inbox: RefCell::new(VecDeque::new()),
            fired: RefCell::new(VecDeque::new()),
            journal,
            finished: Cell::new(false),
            _log_guard: log_guard,
            _hang: hang,
        };
        run.record(format!("start: {}", names.join(", ")));
        let program = run.spawn_program().await;
        *run.program.borrow_mut() = Some(program);
        run.settle().await;
        run
    }
}

/// Fails if the clock of this test is not paused. A clock that is not paused makes every
/// wait real, and the results depend on the machine.
///
/// Tokio has no public question for this, so it is asked directly: real time passes (a
/// spin of about a microsecond) without an `.await`, and a paused clock does not move at all
/// while nothing awaits. Costs no virtual time and no measurable real time.
fn require_paused_clock() {
    let tokio_before = Instant::now();
    let real = std::time::Instant::now();
    while real.elapsed() < Duration::from_micros(1) {
        std::hint::spin_loop();
    }
    let moved = tokio_before.elapsed();
    assert!(
        moved.is_zero(),
        "the clock is not paused: the kit needs `#[tokio::test(start_paused = true)]` (Tokio's \
         paused clock, on the current-thread runtime that `#[tokio::test]` uses by default); \
         this clock moved by {moved:?} while no task waited"
    );
}

/// The name of the environment variable that overrides the real-time limit of every scenario:
/// a number of seconds, or `off` (for a debugger, or a machine that is very slow).
const REAL_TIME_LIMIT_VARIABLE: &str = "CRABODE_TESTKIT_REAL_TIME_LIMIT";

/// The real-time limit to arm the watchdog with: the scenario's, unless the environment says
/// otherwise; `None` for `off`.
fn real_time_limit(scenario: Duration) -> Option<Duration> {
    match std::env::var(REAL_TIME_LIMIT_VARIABLE) {
        Ok(value) if value.trim().eq_ignore_ascii_case("off") => None,
        Ok(value) => match value.trim().parse::<u64>().ok() {
            Some(seconds) => Some(Duration::from_secs(seconds)),
            None => panic!(
                "{REAL_TIME_LIMIT_VARIABLE} is `{value}`: give a number of seconds, or `off`"
            ),
        },
        Err(_) => Some(scenario),
    }
}

/// Runs the tasks that are ready now, without moving the clock: the test's task gives way,
/// and Tokio's current-thread scheduler runs the tasks that are queued (up to 61 between two
/// looks at the test's task) before it comes back. A few rounds cover a chain of reactions
/// (automation, fake Home Assistant, automation) that takes more than one.
async fn run_woken_tasks() {
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
}

fn hang_report(test: &str, limit: Duration, names: &[String], journal: &Journal) -> String {
    let steps = journal.steps();
    let mut text = format!(
        "test: {test}\nthe scenario is still busy after {} steps. Most likely an automation is \
         running without ever waiting (a loop with no `.await` that takes time, or one that only \
         yields), so the paused clock cannot move and no step can finish. If the scenario is \
         only slow (very many steps, a loaded machine, a debugger), raise the limit of {limit:?} \
         with `Scenario::real_time_limit`, or set {REAL_TIME_LIMIT_VARIABLE} (seconds, or \
         `off`).\nautomations: {}\n",
        steps.len(),
        names.join(", ")
    );
    if let Some(last) = steps.last() {
        let _ = writeln!(text, "the step in progress, or the last one done: {last}");
    }
    text.push_str("the last steps:\n");
    text.push_str(&journal.tail_text(10));
    text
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
///
/// A `Run` that is dropped without `finish` fails the test, loudly, unless the test is
/// failing already: a test that forgets `finish` has checked nothing at the end, and a silent
/// pass would be the worst outcome. It is neither `Send` nor `Sync`.
#[must_use = "end a run with `finish().await`"]
#[expect(clippy::struct_field_names)]
pub struct Run {
    pub(crate) fake: FakeHa,
    faults: Faults,
    refusals: Refusals,
    broken_from: Cell<Option<usize>>,
    store: Store,
    dry_run: bool,
    automations: Vec<(String, Boxed)>,
    lenient: bool,
    trigger_subscriptions: usize,
    queue_limit: Option<NonZeroUsize>,
    #[cfg(feature = "mqtt")]
    pub(crate) broker: Option<(crabode_mqtt::testing::FakeBroker, String)>,
    #[cfg(feature = "mqtt")]
    pub(crate) pub_inbox: RefCell<Vec<crate::mqtt::Published>>,
    program: RefCell<Option<Program>>,
    start: Instant,
    pub(crate) lines: Lines,
    /// How many lines of the log have been looked at for the timeline.
    logged: Cell<usize>,
    inbox: RefCell<VecDeque<RecordedCall>>,
    /// The events the program fired that the test has not checked.
    fired: RefCell<VecDeque<FiredEvent>>,
    pub(crate) journal: Journal,
    finished: Cell<bool>,
    _log_guard: tracing::subscriber::DefaultGuard,
    _hang: Option<HangGuard>,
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

/// A typed service as a call, to put in a list for [`Run::expect_calls`].
#[must_use]
pub fn call(service: &impl ToServiceCall) -> ServiceCall {
    service.to_service_call()
}

impl Run {
    // ---- the program ----

    async fn spawn_program(&self) -> Program {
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
            builder = builder.mqtt(owner);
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

    async fn stop_program(&self) -> Result<(), String> {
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
    /// # use crabode_testkit::Scenario;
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
    /// test did not expect (unless the scenario is [lenient](Scenario::lenient)).
    ///
    /// # Panics
    ///
    /// On any of those.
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
    /// Every timer that ends within `time` goes off in the order of its time, and the
    /// automations react to each before the clock moves on to the next one (that is how the
    /// paused clock works: it only jumps when every task waits). The wait that ends exactly at
    /// `time` has ended when this returns, and the clock is then one millisecond past it
    /// (that is the settling). `advance(Duration::ZERO)` is a settle.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use crabode_runtime::{Ha, entity::{BinarySensor, Light}, runtime::BoxError, service::ServiceCall};
    /// # use crabode_testkit::{Scenario, off, on};
    /// # const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
    /// # const HALL: Light = Light::new("light.hall");
    /// # async fn hall_light(ha: Ha) -> Result<(), BoxError> {
    /// #     ha.wait_until(MOTION.off()).for_at_least(Duration::from_secs(120)).await;
    /// #     ha.call(&ServiceCall::new("light", "turn_off").target(HALL)).await?;
    /// #     Ok(())
    /// # }
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .state(MOTION, on())
    ///     .state(HALL, on())
    ///     .automation("hall_light", hall_light)
    ///     .start()
    ///     .await;
    /// run.set(MOTION, off()).await;
    /// run.expect_nothing_for(Duration::from_secs(119)).await;
    /// run.advance(Duration::from_secs(2)).await;
    /// run.expect_call(&ServiceCall::new("light", "turn_off").target(HALL));
    /// run.finish().await;
    /// # });
    /// ```
    pub async fn advance(&self, time: Duration) {
        self.record(format!("advance {}", elapsed(time).trim_start_matches('+')));
        tokio::time::sleep(time).await;
        self.settle().await;
    }

    /// Lets everything react to what just happened, moving the clock by one millisecond. The one primitive for "has everything reacted?": it covers Home
    /// Assistant, the broker and the automation, in the order that works. The other methods
    /// call it, so a test rarely needs it.
    ///
    /// How: one sleep of a millisecond on the paused clock, which ends only once every task
    /// of the runtime is waiting (Home Assistant, the broker and the automations all run on
    /// it); then the tasks that the same tick woke (a timer of the automation that ends
    /// exactly then) are run too, before the test goes on, so that the next step of the test
    /// cannot overtake them.
    pub async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(1)).await;
        run_woken_tasks().await;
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
    #[track_caller]
    pub fn raw_state(&self, entity: impl Entity) -> RawState {
        match self.fake.state(entity) {
            Some(state) => state,
            None => panic!("the fake home has no entity {}", entity.id()),
        }
    }

    /// The state text of an entity: `on`, `21.5`, `unavailable`.
    ///
    /// # Panics
    ///
    /// If the fake home has no such entity.
    #[must_use]
    #[track_caller]
    pub fn state(&self, entity: impl Entity) -> String {
        self.raw_state(entity).state
    }

    /// One attribute of an entity, read as a `T`.
    ///
    /// # Panics
    ///
    /// If the fake home has no such entity.
    #[must_use]
    #[track_caller]
    pub fn attribute<T: DeserializeOwned>(&self, entity: impl Entity, key: &str) -> Option<T> {
        self.raw_state(entity).attr(key)
    }

    /// The entity stops obeying: it is reachable but does not do what it is told (needs
    /// [`Scenario::devices_obey`]).
    pub fn stop_obeying(&self, entity: impl Entity) {
        self.record(format!("{} stops obeying commands", entity.id()));
        self.faults.deafen(entity.id());
    }

    /// The entity obeys commands again.
    pub fn obey_again(&self, entity: impl Entity) {
        self.record(format!("{} obeys commands again", entity.id()));
        self.faults.hear(entity.id());
    }

    /// The connection to Home Assistant breaks. Returns when the program is connected again
    /// (the paused clock runs through the backoff) and settled.
    pub async fn lose_connection(&self) {
        self.record("the connection to Home Assistant breaks".to_owned());
        let from = self.lines.with(|lines| lines.len());
        self.fake.drop_connection();
        self.waiting(
            "the program to connect to Home Assistant again",
            self.fake.wait_until_subscribed(),
        )
        .await;
        self.settle().await;
        self.claim_warnings(from, "generation ended");
    }

    /// Home Assistant restarts: the connection ends, and until
    /// [`home_assistant_running`](Self::home_assistant_running) it is starting. The
    /// `restoring` entities are only restored from the registry (shown as unavailable)
    /// until [`integration_loaded`](Self::integration_loaded).
    pub async fn restart_home_assistant(&self, restoring: impl IntoIterator<Item = impl Entity>) {
        self.record("Home Assistant restarts".to_owned());
        let from = self.lines.with(|lines| lines.len());
        self.fake.restart();
        for entity in restoring {
            self.fake.mark_restored(entity);
        }
        self.settle().await;
        self.claim_warnings(from, "generation ended");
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

    /// Home Assistant says it is running; waits until the program has subscribed again.
    pub async fn home_assistant_running(&self) {
        self.record("Home Assistant is running".to_owned());
        self.fake.set_core_state("RUNNING");
        self.fake
            .fire_event("homeassistant_started", serde_json::json!({}));
        self.waiting(
            "the program to subscribe again once Home Assistant is running",
            self.fake.wait_until_subscribed(),
        )
        .await;
        self.settle().await;
    }

    /// The integration of a restored entity has loaded: it now shows its real state.
    pub async fn integration_loaded(&self, entity: impl Entity) {
        self.record(format!("{} has loaded", entity.id()));
        self.fake.load(entity);
        self.settle().await;
    }

    /// The fake Home Assistant itself, for what the kit does not cover. Calls that go
    /// through it (`take_calls`, `expect_call` of the fake) bypass the kit's bookkeeping, and
    /// its `on_call` replaces the kit's own handler (`devices_obey`, `home_reacts`). What it
    /// changes does not settle by itself: follow it with [`settle`](Self::settle).
    #[must_use]
    pub fn fake_home_assistant(&self) -> &FakeHa {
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
    #[track_caller]
    pub fn remembered<T: DeserializeOwned>(&self, name: &str, key: &str) -> Option<T> {
        self.store.scoped(name).get(key).expect("a readable store")
    }

    /// The broker, from the test's side (needs `Scenario::with_mqtt`).
    ///
    /// # Panics
    ///
    /// If the scenario has no broker.
    #[cfg(feature = "mqtt")]
    #[must_use]
    #[track_caller]
    pub fn mqtt(&self) -> crate::mqtt::Mqtt<'_> {
        let (broker, _) = self
            .broker
            .as_ref()
            .expect("a scenario with `.with_mqtt(..)`");
        crate::mqtt::Mqtt { run: self, broker }
    }

    // ---- the timeline ----

    /// The steps so far: what the test did, the calls that arrived, and the warnings and
    /// errors that were logged, each with its time, in the order of their times. It is what
    /// a failure message prints.
    #[must_use]
    pub fn timeline(&self) -> Vec<Step> {
        self.sync();
        self.journal.steps()
    }

    /// [`timeline`](Self::timeline) as text, one step per line. For a test that prints it
    /// or compares it with a snapshot.
    #[must_use]
    pub fn timeline_text(&self) -> String {
        let mut text = String::new();
        for step in self.timeline() {
            let _ = writeln!(text, "{step}");
        }
        text
    }

    // ---- calls ----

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

    /// The calls not yet checked are exactly these, in this order. Returns when the first
    /// arrived (time since the start).
    ///
    /// ```text
    /// the calls are not what the scenario expected (+2m01s into the scenario)
    ///   expected (in this order):
    ///     1. light.turn_off  light.porch
    ///   happened (calls not yet checked):
    ///     1. light.turn_off  light.porch, light.studio_ceiling   (at +2m00s)
    ///   difference in call 1: target: expected light.porch, got light.porch, light.studio_ceiling
    /// ```
    ///
    /// # Panics
    ///
    /// When the unchecked calls are not exactly `expected`, in this order.
    #[track_caller]
    pub fn expect_calls(&self, expected: impl IntoIterator<Item = ServiceCall>) -> Duration {
        self.check_calls(&expected.into_iter().collect::<Vec<_>>(), true)
    }

    /// Like [`expect_calls`](Self::expect_calls), in any order.
    ///
    /// # Panics
    ///
    /// When the unchecked calls are not exactly `expected`.
    #[track_caller]
    pub fn expect_calls_in_any_order(&self, expected: impl IntoIterator<Item = ServiceCall>) {
        self.check_calls(&expected.into_iter().collect::<Vec<_>>(), false);
    }

    /// Exactly this one call, and nothing else unchecked. See
    /// [`expect_calls`](Self::expect_calls).
    ///
    /// # Panics
    ///
    /// When the unchecked calls are not exactly this one.
    #[track_caller]
    pub fn expect_call(&self, expected: &impl ToServiceCall) -> Duration {
        self.check_calls(&[expected.to_service_call()], true)
    }

    /// The oldest unchecked call is this one. Later calls stay unchecked, for the next
    /// `expect_next_call` or `expect_call`. Returns when it arrived.
    ///
    /// # Panics
    ///
    /// When there is no unchecked call, or the oldest one is another.
    #[track_caller]
    pub fn expect_next_call(&self, expected: &impl ToServiceCall) -> Duration {
        self.sync();
        let want = Shape::of_expected(&expected.to_service_call());
        let first = self
            .inbox
            .borrow()
            .front()
            .map(|call| (Shape::of_recorded(call), self.since_start(call.at)));
        let later = self.inbox.borrow().len().saturating_sub(1);
        match first {
            Some((have, at)) if want.matches(&have) => {
                self.inbox.borrow_mut().pop_front();
                at
            }
            Some((have, at)) => self.fail(
                "the next call is not what the scenario expected",
                vec![
                    format!("expected (the next call): {want}"),
                    format!("happened (the next call): {have}   (at {})", elapsed(at)),
                    format!("difference: {}", want.differences(&have).join("; ")),
                    format!("calls after it, not yet checked: {later}"),
                ],
            ),
            None => self.fail(
                "the next call is not what the scenario expected",
                vec![
                    format!("expected (the next call): {want}"),
                    "happened: no call has arrived that was not checked".to_owned(),
                ],
            ),
        }
    }

    #[track_caller]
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
                    "expected (in this order):".to_owned()
                } else {
                    "expected (in any order):".to_owned()
                }];
                body.extend(numbered(shapes.iter().map(ToString::to_string)));
                body.push(if got.is_empty() {
                    "happened: no call that was not checked".to_owned()
                } else {
                    "happened (calls not yet checked):".to_owned()
                });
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
    #[track_caller]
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

    /// The oldest unchecked call, whatever it is, taken out of the inbox. For a test that
    /// wants to look at one field.
    ///
    /// # Panics
    ///
    /// If there is none.
    #[track_caller]
    pub fn take_next_call(&self) -> RecordedCall {
        self.sync();
        let call = self.inbox.borrow_mut().pop_front();
        match call {
            Some(call) => call,
            None => self.fail(
                "there is no call to take",
                vec![
                    "expected: a call that was not checked".to_owned(),
                    "happened: none arrived".to_owned(),
                ],
            ),
        }
    }

    // ---- events the program fired ----

    /// The oldest event that the program fired (`Ha::fire_event`, or an `event` action of a
    /// script it ran) and that the test has not checked is `event_type`, with `data`. Later
    /// events stay unchecked. Returns when it was fired (time since the start).
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError, entity::BinarySensor};
    /// # use crabode_testkit::{Scenario, off, on};
    /// # use serde_json::json;
    /// # const BUTTON: BinarySensor = BinarySensor::new("binary_sensor.gate_button");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .state(BUTTON, off())
    ///     .automation("gate", |ha: Ha| async move {
    ///         ha.wait_until(BUTTON.on()).await;
    ///         ha.fire_event("gate_opened", json!({"by": "button"})).await?;
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.set(BUTTON, on()).await;
    /// run.expect_fired_event("gate_opened", json!({"by": "button"}));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// When there is no unchecked event, or the oldest one is of another type or has other data.
    #[track_caller]
    #[expect(clippy::needless_pass_by_value)]
    pub fn expect_fired_event(&self, event_type: &str, data: Value) -> Duration {
        let event = self.take_next_fired_event();
        if !event.is(event_type) || event.data != data {
            self.fail(
                "the fired event is not what the scenario expected",
                vec![
                    format!("expected: {event_type}  {data}"),
                    format!(
                        "happened: {}  {}   (at {})",
                        event.event_type,
                        event.data,
                        elapsed(self.since_start(event.at))
                    ),
                ],
            );
        }
        self.since_start(event.at)
    }

    /// The oldest event that the program fired and the test has not checked, whatever it is,
    /// taken out of the inbox.
    ///
    /// # Panics
    ///
    /// If there is none.
    #[track_caller]
    pub fn take_next_fired_event(&self) -> FiredEvent {
        self.sync();
        let event = self.fired.borrow_mut().pop_front();
        match event {
            Some(event) => event,
            None => self.fail(
                "there is no fired event to take",
                vec![
                    "expected: an event that the program fired".to_owned(),
                    "happened: none was fired".to_owned(),
                ],
            ),
        }
    }

    /// The program has fired no event that the test has not checked.
    ///
    /// # Panics
    ///
    /// If it has.
    #[track_caller]
    pub fn expect_no_fired_events(&self) {
        self.sync();
        let events: Vec<String> = self
            .fired
            .borrow()
            .iter()
            .map(|event| format!("{}  {}", event.event_type, event.data))
            .collect();
        if !events.is_empty() {
            let mut body = vec![
                "expected: no fired event".to_owned(),
                "happened:".to_owned(),
            ];
            body.extend(events.into_iter().map(|e| format!("    {e}")));
            self.fail("the program fired events", body);
        }
    }

    // ---- templates ----

    /// What `template` renders to from now on; automations that follow it get the new result.
    /// See [`Scenario::renders`].
    pub async fn render_template_as(&self, template: &str, result: Value) {
        self.record(format!("template {template} renders {result}"));
        self.fake.render_template_as(template, result);
        self.settle().await;
    }

    /// `template` fails to render with `error` from now on: [`Ha::render_template`] returns a
    /// `template_error`.
    pub async fn fail_template(&self, template: &str, error: &str) {
        self.record(format!("template {template} fails: {error}"));
        self.fake.fail_template(template, error);
        self.settle().await;
    }

    // ---- the log ----

    /// Every line logged so far at info or above, with the time.
    #[must_use]
    pub fn log_lines(&self) -> Vec<Line> {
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
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError};
    /// # use crabode_testkit::{Level, Scenario};
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .automation("noisy", |_ha: Ha| async {
    ///         tracing::warn!(room = "hall", "the lamp is slow");
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// let line = run.expect_log(Level::WARN, "the lamp is slow");
    /// assert_eq!(line.field("room"), Some("hall"));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// If there is none.
    #[track_caller]
    pub fn expect_log(&self, level: Level, text: &str) -> Line {
        self.sync();
        let found = self.lines.with(|lines| {
            let line = lines
                .iter_mut()
                .find(|line| !line.claimed && line.level == level && line.text().contains(text))?;
            line.claimed = true;
            Some(line.clone())
        });
        if let Some(line) = found {
            return line;
        }
        let mut body = vec![format!("expected: a {level} line that contains `{text}`")];
        let same: Vec<String> = self.lines.with(|lines| {
            lines
                .iter()
                .filter(|line| line.level == level)
                .map(ToString::to_string)
                .collect()
        });
        if same.is_empty() {
            body.push(format!("happened: no {level} line was logged"));
        } else {
            let skipped = same.len().saturating_sub(8);
            body.push(format!(
                "happened: no such line; the {level} lines so far, the newest last{}:",
                if skipped > 0 {
                    format!(" ({skipped} earlier not shown)")
                } else {
                    String::new()
                }
            ));
            body.extend(same.into_iter().skip(skipped).map(|l| format!("    {l}")));
        }
        self.fail("a line was not logged", body)
    }

    /// The automation, in dry-run mode, would have made this call. Mentioned once, it is
    /// checked once.
    ///
    /// # Panics
    ///
    /// If it did not.
    #[track_caller]
    pub fn expect_dry_call(&self, expected: &impl ToServiceCall) {
        self.sync();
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
            let mut body = vec![format!("expected: the dry-run call {expected}")];
            body.push(if seen.is_empty() {
                "happened: the automation logged no dry-run call that was not checked".to_owned()
            } else {
                "happened: other dry-run calls, not yet checked:".to_owned()
            });
            body.extend(numbered(seen.into_iter()));
            self.fail("the automation did not log that dry-run call", body);
        }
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

/// Several changes in the same instant. See [`Run::set_together`].
pub struct Changes<'a, 'b> {
    batch: &'a mut Batch<'b>,
    journal: &'a Journal,
    start: Instant,
}

impl std::fmt::Debug for Changes<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Changes")
            .field("start", &self.start)
            .finish_non_exhaustive()
    }
}

impl Changes<'_, '_> {
    /// Many of the changes, from an iterator of `(entity, state)`, applied in the order given.
    /// See [`Run::set_all`] for when the order matters.
    pub fn set_all<E: Entity, S: Show<E>>(
        &mut self,
        states: impl IntoIterator<Item = (E, S)>,
    ) -> &mut Self {
        for (entity, shown) in states {
            self.set(entity, shown);
        }
        self
    }

    /// One of the changes.
    pub fn set<E: Entity>(&mut self, entity: E, shown: impl Show<E>) -> &mut Self {
        let (state, attributes) = shown.into_state();
        self.journal
            .push(self.start.elapsed(), format!("  {} = {state}", entity.id()));
        self.batch
            .set_state(entity, &state, Value::Object(attributes));
        self
    }
}

pub(crate) fn numbered(items: impl Iterator<Item = String>) -> Vec<String> {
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

pub(crate) fn dry_shape(line: &Line) -> Shape {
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

/// The error code of a refused call when the test names none: what Home Assistant answers when
/// a service fails.
const REFUSED_CODE: &str = "home_assistant_error";
/// The message of a refused call when the test names none.
const REFUSED_MESSAGE: &str = "refused by the test: the device did not answer";

/// Triggers, events, refused calls, a connection that stays broken, many states at once, and
/// warnings in the middle of a test.
impl Run {
    // ---- triggers and events ----

    /// Home Assistant fires a trigger at the automations that subscribed to `config` (with
    /// `Ha::triggers`), and everything settles. `config` is the trigger as the automation
    /// subscribed to it; `trigger` is what Home Assistant puts in the variable `trigger`
    /// (`platform`, `entity_id`, `description`, ...).
    ///
    /// The trigger is delivered when this is **called**, so that a failure points at the
    /// test line; the returned future only settles, and must be awaited.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError, entity::{Light, MediaPlayer}, service::ServiceCall};
    /// # use crabode_testkit::{Scenario, standby};
    /// # use serde_json::json;
    /// # const TV: MediaPlayer = MediaPlayer::new("media_player.living_room_tv");
    /// # const LAMP: Light = Light::new("light.living_room_lamp");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let subscribed = json!({"trigger": "device", "entity_id": "media_player.living_room_tv"});
    /// let config = subscribed.clone();
    /// let run = Scenario::new()
    ///     .state(TV, standby())
    ///     .automation("tv_wakes_the_lamp", move |ha: Ha| {
    ///         let config = config.clone();
    ///         async move {
    ///             let mut asked = ha.triggers(config).await?;
    ///             asked.next().await?;
    ///             ha.call(&ServiceCall::new("light", "turn_on").target(LAMP)).await?;
    ///             Ok::<(), BoxError>(())
    ///         }
    ///     })
    ///     .waiting_for_triggers(1)
    ///     .start()
    ///     .await;
    /// run.fire_trigger(subscribed, json!({"platform": "device", "description": "turn on"})).await;
    /// run.expect_call(&ServiceCall::new("light", "turn_on").target(LAMP));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// If no automation is subscribed to `config`, the test fails and lists what is
    /// subscribed: a trigger that goes nowhere is a test that checks nothing. After a
    /// connection was lost, the automations subscribe again by themselves; wait for that
    /// (`restore_connection`, `lose_connection`) before firing.
    ///
    /// # Panics
    ///
    /// If nobody is subscribed to `config`.
    #[track_caller]
    #[expect(clippy::needless_pass_by_value)]
    pub fn fire_trigger(&self, config: Value, trigger: Value) -> impl Future<Output = ()> + '_ {
        self.record(format!("fire trigger {config}: {trigger}"));
        let reached = self.fake.fire_trigger(&config, trigger);
        if reached == 0 {
            let subscribed: Vec<String> = self
                .fake
                .trigger_subscriptions()
                .into_iter()
                .map(|subscription| subscription.config.to_string())
                .collect();
            let mut body = vec![format!(
                "expected: an automation subscribed to the trigger {config}"
            )];
            if subscribed.is_empty() {
                body.push("happened: no automation is subscribed to any trigger".to_owned());
            } else {
                body.push("happened: only these triggers are subscribed:".to_owned());
                body.extend(numbered(subscribed.into_iter()));
            }
            self.fail("the trigger reached nobody", body);
        }
        self.settle()
    }

    /// Home Assistant fires a trigger at every automation that subscribed to any trigger, and
    /// everything settles. See [`fire_trigger`](Self::fire_trigger).
    ///
    /// # Panics
    ///
    /// If no automation is subscribed to any trigger.
    #[track_caller]
    pub fn fire_trigger_at_all(&self, trigger: Value) -> impl Future<Output = ()> + '_ {
        self.record(format!("fire trigger at all subscribers: {trigger}"));
        if self.fake.fire_trigger_at_all(trigger) == 0 {
            self.fail(
                "the trigger reached nobody",
                vec![
                    "expected: an automation subscribed to a trigger".to_owned(),
                    "happened: no automation is subscribed to any trigger".to_owned(),
                ],
            );
        }
        self.settle()
    }

    /// Home Assistant fires an event (`subscribe_events` gets it) and everything settles.
    /// Nothing fails if nobody listens to that event type: an event is a broadcast.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError, entity::Light, service::ServiceCall};
    /// # use crabode_testkit::Scenario;
    /// # use serde_json::json;
    /// # const PORCH: Light = Light::new("light.porch");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .automation("doorbell", |ha: Ha| async move {
    ///         let mut events = ha
    ///             .client()
    ///             .subscribe("subscribe_events", json!({"event_type": "porch_doorbell"}))
    ///             .await?;
    ///         events.next().await.transpose()?;
    ///         ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await?;
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.fire_event("porch_doorbell", json!({"times": 2})).await;
    /// run.expect_call(&ServiceCall::new("light", "turn_on").target(PORCH));
    /// run.finish().await;
    /// # });
    /// ```
    pub async fn fire_event(&self, event_type: &str, data: Value) {
        self.record(format!("fire event {event_type}: {data}"));
        self.fake.fire_event(event_type, data);
        self.settle().await;
    }

    // ---- refused calls ----

    /// Home Assistant answers the next service call, whichever it is, with an error
    /// (`home_assistant_error`). Only the next one: a second call goes through. Calling it
    /// twice refuses the next two.
    ///
    /// The refused call is still a call that arrived: it must be expected with `expect_call`
    /// like any other, and nothing in the home changes because of it (a light stays as it
    /// was, even with `devices_obey`). A refusal that no call ever used is reported by
    /// `finish`, unless the scenario is lenient.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError, entity::{BinarySensor, Light}, service::ServiceCall};
    /// # use crabode_testkit::{Scenario, off, on};
    /// # const MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
    /// # const PORCH: Light = Light::new("light.porch");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .state(MOTION, off())
    ///     .automation("porch", |ha: Ha| async move {
    ///         ha.wait_until(MOTION.on()).await;
    ///         if let Err(error) = ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await {
    ///             tracing::warn!(%error, "the porch light did not turn on");
    ///         }
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.refuse_next_call();
    /// run.set(MOTION, on()).await;
    /// run.expect_call(&ServiceCall::new("light", "turn_on").target(PORCH));
    /// run.expect_warning("did not turn on");
    /// run.finish().await;
    /// # });
    /// ```
    pub fn refuse_next_call(&self) {
        self.refuse(None, REFUSED_CODE, REFUSED_MESSAGE);
    }

    /// Like [`refuse_next_call`](Self::refuse_next_call), with the error code and message that
    /// Home Assistant answers with (`home_assistant_error`, `service_validation_error`,
    /// `not_found`, ...), for a test that reacts to the code.
    pub fn refuse_next_call_with(&self, code: &str, message: &str) {
        self.refuse(None, code, message);
    }

    /// The next call of this service (`"light.turn_on"`) is refused, as with
    /// [`refuse_next_call`](Self::refuse_next_call); calls of other services before it go
    /// through. Several refusals are used in the order they were made, each by the first call
    /// that fits it.
    ///
    /// # Panics
    ///
    /// If `service` is not `domain.service`.
    #[track_caller]
    pub fn refuse_next_service(&self, service: &str) {
        self.refuse_next_service_with(service, REFUSED_CODE, REFUSED_MESSAGE);
    }

    /// [`refuse_next_service`](Self::refuse_next_service) with the error code and message.
    ///
    /// # Panics
    ///
    /// If `service` is not `domain.service`.
    #[track_caller]
    pub fn refuse_next_service_with(&self, service: &str, code: &str, message: &str) {
        assert!(
            service
                .split_once('.')
                .is_some_and(|(domain, name)| !domain.is_empty() && !name.is_empty()),
            "`refuse_next_service` takes `domain.service`, such as `light.turn_on`; got `{service}`"
        );
        self.refuse(Some(service), code, message);
    }

    fn refuse(&self, service: Option<&str>, code: &str, message: &str) {
        self.record(match service {
            Some(service) => format!("Home Assistant will refuse the next {service} ({code})"),
            None => format!("Home Assistant will refuse the next call ({code})"),
        });
        self.refusals.add(service, code, message);
    }

    // ---- the connection ----

    /// The connection to Home Assistant breaks and **stays broken**: new connections are
    /// refused until [`restore_connection`](Self::restore_connection). Returns when the
    /// program has noticed and settled. Time can pass meanwhile (`advance`): the program
    /// waits and tries again, as it does for real, and fails every time.
    ///
    /// The runtime's warnings about it (the generation that ended, the connection that could
    /// not be made) are the kit's doing and are taken for the test when the connection is
    /// restored; any other warning still has to be mentioned.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use crabode_runtime::{Ha, runtime::BoxError, entity::BinarySensor};
    /// # use crabode_testkit::{Scenario, off};
    /// # const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .state(MOTION, off())
    ///     .automation("watcher", |ha: Ha| async move {
    ///         ha.wait_until(MOTION.on()).await;
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.break_connection().await;
    /// run.advance(Duration::from_secs(3600)).await;   // Home Assistant is away for an hour
    /// run.restore_connection().await;                 // back, and the program has started again
    /// run.finish().await;
    /// # });
    /// ```
    pub async fn break_connection(&self) {
        self.record("the connection to Home Assistant breaks and stays broken".to_owned());
        self.broken_from.set(
            self.broken_from
                .get()
                .or_else(|| Some(self.lines.with(|lines| lines.len()))),
        );
        self.fake.refuse_connections(true);
        self.fake.drop_connection();
        self.settle().await;
    }

    fn claim_outage_warnings(&self, from: usize) {
        self.claim_warnings(from, "generation ended");
        self.claim_warnings(from, "could not connect to Home Assistant");
        self.claim_warnings(from, "connecting to Home Assistant took too long");
    }

    /// Home Assistant accepts connections again. Waits until the program has connected,
    /// subscribed and started its automations again (the paused clock runs through the
    /// backoff), and settles. See [`break_connection`](Self::break_connection).
    ///
    /// Without a break before it, this only waits for the program to be connected, which it
    /// is: it returns after a settle.
    pub async fn restore_connection(&self) {
        self.record("Home Assistant accepts connections again".to_owned());
        self.fake.refuse_connections(false);
        self.waiting(
            "the program to connect to Home Assistant again",
            self.fake.wait_until_subscribed(),
        )
        .await;
        if self.trigger_subscriptions > 0 {
            self.waiting(
                "the automations to subscribe to their triggers again",
                self.fake
                    .wait_until_trigger_subscriptions(self.trigger_subscriptions),
            )
            .await;
        }
        self.settle().await;
        if let Some(from) = self.broken_from.take() {
            self.claim_outage_warnings(from);
        }
    }

    // ---- many states at once ----

    /// Many entities change in the same instant, from an iterator of `(entity, state)`: the
    /// automation gets one update with all of them, as when a bridge reports a whole room.
    /// Settles. The entities must be of one type and shown with one kind of state; for a mix
    /// use [`set_together`](Self::set_together) (it has `set_all` too).
    ///
    /// **When order and atomicity matter.** Everything in one `set_all` (or `set_together`)
    /// reaches the automation as one frame, applied in the order given. An automation that
    /// waits for "all lamps off" sees the moment when the last one went off and never a state
    /// with some of them on; with a `set` per lamp it would see each step in between. An
    /// entity that is listed twice ends with the last state, and one that goes on and off
    /// again within the same frame is a pulse that the automation never sees as on. Use one
    /// `set` per entity when the steps in between are the point of the test.
    ///
    /// ```
    /// # use crabode_runtime::entity::Light;
    /// # use crabode_testkit::{Scenario, off, on};
    /// # const HALL: Light = Light::new("light.hall");
    /// # const KITCHEN: Light = Light::new("light.kitchen");
    /// # const PORCH: Light = Light::new("light.porch");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let lamps = [HALL, KITCHEN, PORCH];
    /// let run = Scenario::new().states(lamps, on()).start().await;
    /// run.set_all(lamps.map(|lamp| (lamp, off()))).await;
    /// assert_eq!(run.state(KITCHEN), "off");
    /// run.finish().await;
    /// # });
    /// ```
    pub async fn set_all<E: Entity, S: Show<E>>(&self, states: impl IntoIterator<Item = (E, S)>) {
        self.set_together(|changes| {
            changes.set_all(states);
        })
        .await;
    }

    // ---- warnings in the middle of a test ----

    /// No warning or error has been logged that the test has not taken (with `expect_log`,
    /// `expect_warning`, `take_warnings`). The same check `finish` makes at the end, usable at
    /// any point: "so far, nothing went wrong". It takes nothing.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use crabode_runtime::{Ha, runtime::BoxError};
    /// # use crabode_testkit::Scenario;
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .automation("slow_lamp", |ha: Ha| async move {
    ///         ha.sleep(Duration::from_secs(60)).await;
    ///         tracing::warn!("the lamp is slow");
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.advance(Duration::from_secs(59)).await;
    /// run.expect_no_warnings();                    // nothing yet
    /// run.advance(Duration::from_secs(2)).await;
    /// run.expect_warning("the lamp is slow");      // now it is said, and taken
    /// run.expect_no_warnings();
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// If one is left; the message lists them.
    #[track_caller]
    pub fn expect_no_warnings(&self) {
        self.sync();
        let left: Vec<String> = self.lines.with(|lines| {
            lines
                .iter()
                .filter(|line| !line.claimed && line.level <= Level::WARN)
                .map(ToString::to_string)
                .collect()
        });
        if left.is_empty() {
            return;
        }
        let mut body = vec!["expected: no warning or error so far".to_owned()];
        body.push(format!(
            "happened: {} line(s) that the test has not taken:",
            left.len()
        ));
        body.extend(left.into_iter().map(|line| format!("    {line}")));
        self.fail("a warning or error was logged", body);
    }

    /// One WARN line that contains `containing` was logged, and the test has now taken it:
    /// [`finish`](Self::finish) will not complain about it. Shorthand for
    /// `expect_log(Level::WARN, containing)`. Mentioned once, it takes one line.
    ///
    /// # Panics
    ///
    /// If there is none.
    #[track_caller]
    pub fn expect_warning(&self, containing: &str) -> Line {
        self.expect_log(Level::WARN, containing)
    }

    /// Takes every WARN and ERROR line that the test has not taken yet, and returns them, for
    /// a test that wants to look at all of them (or to say "whatever it said, start afresh").
    pub fn take_warnings(&self) -> Vec<Line> {
        self.sync();
        self.lines.with(|lines| {
            lines
                .iter_mut()
                .filter(|line| !line.claimed && line.level <= Level::WARN)
                .map(|line| {
                    line.claimed = true;
                    line.clone()
                })
                .collect()
        })
    }
}
