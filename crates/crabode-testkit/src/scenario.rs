//! [`Scenario`]: what a test sets up before the program starts. Every method only describes;
//! nothing runs until [`start`](Scenario::start), which returns the [`Run`].
//!
//! # The home at the start
//!
//! [`state`](Scenario::state) says what an entity shows. It is typed by entity: `on()` fits a
//! light, a switch or a binary sensor, a number fits a `Sensor<f64>`,
//! `thermostat("heat").current(20.6).target(21.0)` fits a climate entity, and `unavailable()`
//! and `unknown()` fit everything (see [`show`](crate::show)).
//! [`states`](Scenario::states) gives several entities the same state, and
//! [`states_from`](Scenario::states_from) each its own, from an iterator of pairs. The
//! automations get the whole home as one snapshot when they start, so the order does not matter.
//!
//! [`supports`](Scenario::supports) and [`color_modes`](Scenario::color_modes) say what a
//! device can do: a call that needs a feature the entity lacks fails in the automation, before
//! it is sent, as it would against Home Assistant.
//! [`starting_at`](Scenario::starting_at) sets the clock of the home and its time zone.
//!
//! # Devices that obey
//!
//! With [`devices_obey`](Scenario::devices_obey) lights, switches, fans and input booleans do
//! what they are told, and a thermostat shows the temperature it was given; an unavailable
//! entity does not. [`Run::stop_obeying`](crate::Run::stop_obeying) plays a lamp that is
//! reachable but deaf. What is the home's own (a group of lamps that follows its members) goes
//! in [`home_reacts`](Scenario::home_reacts).
//!
//! ```
//! use crabode_runtime::{Ha, entity::Light, runtime::BoxError, service::ServiceCall};
//! use crabode::testkit::{Scenario, off};
//!
//! const HALL: Light = Light::new("light.hall");
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let run = Scenario::new()
//!     .state(HALL, off())
//!     .devices_obey()
//!     .automation("one_call", |ha: Ha| async move {
//!         ha.call(&ServiceCall::new("light", "turn_on").target(HALL)).await?;
//!         Ok::<(), BoxError>(())
//!     })
//!     .start()
//!     .await;
//! run.expect_call(&ServiceCall::new("light", "turn_on").target(HALL));
//! assert_eq!(run.state(HALL), "on");
//! run.finish().await;
//! # });
//! ```
//!
//! # The program
//!
//! [`automation`](Scenario::automation) adds an automation as the runtime runs it;
//! [`dry_run`](Scenario::dry_run) puts them in dry-run mode, where calls are logged and not
//! sent; [`store`](Scenario::store) and [`remembers`](Scenario::remembers) give the store
//! something from an earlier run; [`waiting_for_triggers`](Scenario::waiting_for_triggers) holds
//! the start until the automations have subscribed to their triggers;
//! [`queue_limit`](Scenario::queue_limit) makes the streams small, so that a test can show what
//! an automation does when it falls behind.
//!
//! [`lenient`](Scenario::lenient) turns off what [`Run::finish`](crate::Run::finish) is strict
//! about; [`real_time_limit`](Scenario::real_time_limit) sets the watchdog.
//!
//! # The fakes behind it
//!
//! The kit does not hide [`FakeHa`] and
//! `FakeBroker`. [`fake_home_assistant`](Scenario::fake_home_assistant) (and
//! `fake_broker`, with the feature `mqtt`) return them before the start, for what the kit does
//! not cover: a broker that refuses connections, a message that another client left retained, the
//! version Home Assistant reports. [`only_services`](Scenario::only_services) gives the home
//! the services it has and no others, so that a misspelt service fails the test, and
//! [`renders`](Scenario::renders) says what a template renders to.
//! [`home_reacts`](Scenario::home_reacts) is the supported way to script how the home answers a
//! call: the fake's own `on_call` would replace the kit's handler.
//!
//! # What does not compile
//!
//! A state must fit its entity, and a feature its entity's own feature set:
//!
//! ```compile_fail,E0277
//! use crabode_runtime::entity::Light;
//! use crabode::testkit::{Scenario, thermostat};
//!
//! let _ = Scenario::new().state(Light::new("light.hall"), thermostat("heat"));
//! ```
//!
//! ```
//! use crabode_runtime::entity::{Climate, Light};
//! use crabode::testkit::{Scenario, on, thermostat};
//!
//! let _ = Scenario::new()
//!     .state(Light::new("light.hall"), on())
//!     .state(Climate::new("climate.hall"), thermostat("heat"));
//! ```
//!
//! ```compile_fail,E0308
//! use crabode_runtime::entity::Cover;
//! use crabode_runtime::features::LightFeatures;
//! use crabode::testkit::Scenario;
//!
//! let _ = Scenario::new().supports(Cover::new("cover.gate"), LightFeatures::TRANSITION);
//! ```
//!
//! ```
//! use crabode_runtime::entity::Cover;
//! use crabode_runtime::features::CoverFeatures;
//! use crabode::testkit::Scenario;
//!
//! let _ = Scenario::new().supports(Cover::new("cover.gate"), CoverFeatures::OPEN);
//! ```
//!
//! An automation returns a `Result`, so that `?` works in it:
//!
//! ```compile_fail
//! use crabode_runtime::Ha;
//! use crabode::testkit::Scenario;
//!
//! let _ = Scenario::new().automation("counts", |_ha: Ha| async { 1 });
//! ```
//!
//! ```
//! use crabode_runtime::{Ha, runtime::BoxError};
//! use crabode::testkit::Scenario;
//!
//! let _ = Scenario::new().automation("counts", |_ha: Ha| async { Ok::<(), BoxError>(()) });
//! ```
#![expect(clippy::expect_used)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::future::Future;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use crabode_runtime::answer::{CalendarEvent, Forecast, ForecastKind, TodoItem, TodoStatus};
use crabode_runtime::entity::{Calendar, Entity, Light, Todo, Weather};
use crabode_runtime::features::HasFeatures;
use crabode_runtime::jiff::civil::DateTime;
use crabode_runtime::runtime::BoxError;
use crabode_runtime::state::ColorMode;
use crabode_runtime::testing::{
    Batch, CallReply, FakeHa, HangGuard, REAL_TIME_LIMIT, REAL_TIME_LIMIT_VARIABLE, RecordedCall,
    real_time_limit,
};
use crabode_runtime::{Ha, Store};
use serde::Serialize;
use serde_json::Value;
use tokio::time::Instant;

use crate::answers::Answers;
use crate::devices::{Faults, Refusals, obey};
use crate::log::capture;
use crate::run::{ACTIVE, Boxed, Handler, Run};
use crate::show::Show;
use crate::time::Journal;

/// The world and the program of one test, before it starts. Every method but
/// [`start`](Self::start) only describes; nothing runs until `start`.
///
/// ```
/// use crabode_runtime::entity::Light;
/// use crabode::testkit::{Scenario, on};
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
    answers: Answers,
    time_zone: String,
    #[cfg(feature = "mqtt")]
    broker: Option<(crabode_mqtt::testing::FakeBroker, String)>,
    #[cfg(feature = "mqtt")]
    mqtt_policy: Option<crabode_runtime::runtime::MqttPolicy>,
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
            answers: Answers::default(),
            time_zone: "UTC".to_owned(),
            #[cfg(feature = "mqtt")]
            broker: None,
            #[cfg(feature = "mqtt")]
            mqtt_policy: None,
        }
    }

    /// The time at the start, in Home Assistant's time zone.
    ///
    /// # Panics
    ///
    /// If `time_zone` is not a name of the time zone database. The panic points at the call of
    /// this method.
    ///
    /// ```
    /// use crabode_runtime::jiff::civil::date;
    /// use crabode::testkit::Scenario;
    ///
    /// // 18:00 in Berlin on the evening before the clocks go forward.
    /// let scenario = Scenario::new().starting_at(date(2026, 3, 28).at(18, 0, 0, 0), "Europe/Berlin");
    /// # let _ = scenario;
    /// ```
    #[must_use]
    #[track_caller]
    pub fn starting_at(mut self, local: DateTime, time_zone: &str) -> Self {
        self.fake.set_time_zone(time_zone);
        self.fake.set_local_time(local);
        time_zone.clone_into(&mut self.time_zone);
        self
    }

    /// The events of a calendar: what `calendar.get_events` answers with
    /// ([`Ha::calendar_events`](crabode_runtime::Ha::calendar_events)). The fake gives the
    /// events that overlap the time asked for, as Home Assistant does; an all-day event lasts
    /// from midnight to midnight in the time zone of [`starting_at`](Self::starting_at) (UTC
    /// without one). The calendar's state is the test's to set.
    ///
    /// ```
    /// use crabode_runtime::answer::CalendarEvent;
    /// use crabode_runtime::entity::Calendar;
    /// use crabode_runtime::jiff::civil::date;
    /// use crabode::testkit::{Scenario, off};
    ///
    /// const BINS: Calendar = Calendar::new("calendar.bin_collection");
    ///
    /// let scenario = Scenario::new()
    ///     .state(BINS, off().attr("message", "Paper"))
    ///     .calendar(BINS, [CalendarEvent::new("Paper", date(2026, 12, 28), date(2026, 12, 29))]);
    /// # let _ = scenario;
    /// ```
    #[must_use]
    pub fn calendar(
        mut self,
        calendar: Calendar,
        events: impl IntoIterator<Item = CalendarEvent>,
    ) -> Self {
        self.answers
            .calendars
            .insert(calendar.id(), events.into_iter().collect());
        self
    }

    /// The items of a to-do list: what `todo.get_items` answers with
    /// ([`Ha::todo_items`](crabode_runtime::Ha::todo_items)), only those of the `status` asked
    /// for if one is. The list's state becomes the number of items that need doing.
    #[must_use]
    pub fn todo_list(mut self, list: Todo, items: impl IntoIterator<Item = TodoItem>) -> Self {
        let items: Vec<TodoItem> = items.into_iter().collect();
        let needed = items
            .iter()
            .filter(|item| item.status() == Some(TodoStatus::NeedsAction))
            .count();
        self.fake.set_state(
            list,
            &needed.to_string(),
            Value::Object(serde_json::Map::new()),
        );
        self.answers.lists.insert(list.id(), items);
        self
    }

    /// The forecasts of one kind of a weather entity: what `weather.get_forecasts` answers
    /// with ([`Ha::forecasts`](crabode_runtime::Ha::forecasts)). Asked for a kind it was given
    /// none of, the fake refuses as Home Assistant does (`service_validation_error`).
    #[must_use]
    pub fn forecast(
        mut self,
        weather: Weather,
        kind: ForecastKind,
        forecasts: impl IntoIterator<Item = Forecast>,
    ) -> Self {
        self.answers
            .forecasts
            .entry(weather.id())
            .or_default()
            .insert(kind, forecasts.into_iter().collect());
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
    /// use crabode::testkit::{Scenario, raw_state};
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
    /// # use crabode::testkit::Scenario;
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
    /// # use crabode::testkit::Scenario;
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
    /// use crabode::testkit::Scenario;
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

    /// What the runtime does when MQTT is gone for good, as
    /// [`RuntimeBuilder::mqtt_policy`](crabode_runtime::runtime::RuntimeBuilder::mqtt_policy)
    /// says (default [`MqttPolicy::Required`](crabode_runtime::runtime::MqttPolicy::Required); needs [`with_mqtt`](Self::with_mqtt)).
    ///
    /// With [`MqttPolicy::Optional`](crabode_runtime::runtime::MqttPolicy::Optional) a broker that refuses the program's login mid-run is an
    /// ERROR in the log, and the other automations keep running. The test takes that line with
    /// `expect_log`, and breaks the login with
    /// [`Mqtt::fake_broker`](crate::Mqtt::fake_broker).
    ///
    /// ```
    /// use std::time::Duration;
    /// use crabode_mqtt::Refusal;
    /// use crabode_runtime::{Ha, entity::{BinarySensor, Light}, runtime::BoxError, service::ServiceCall};
    /// use crabode::testkit::{Level, MqttPolicy, Scenario, off, on};
    ///
    /// const MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
    /// const PORCH: Light = Light::new("light.porch");
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .state(MOTION, off())
    ///     .with_mqtt("porch-automations")
    ///     .mqtt_policy(MqttPolicy::Optional)
    ///     .automation("porch", |ha: Ha| async move {
    ///         ha.wait_until(MOTION.on()).await;
    ///         ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await?;
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// let broker = run.mqtt().fake_broker();
    /// broker.refuse_logins_with(Some(Refusal::NotAuthorized));
    /// broker.drop_connection();
    /// run.advance(Duration::from_secs(5)).await;   // the program tries again, and is refused
    /// run.expect_log(Level::ERROR, "MQTT");
    /// run.take_warnings();                          // the retries before that
    /// run.set(MOTION, on()).await;
    /// run.expect_call(&ServiceCall::new("light", "turn_on").target(PORCH));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// [`start`](Self::start) panics if the scenario has no broker: the policy would be
    /// ignored.
    #[cfg(feature = "mqtt")]
    #[must_use]
    pub fn mqtt_policy(mut self, policy: crabode_runtime::runtime::MqttPolicy) -> Self {
        self.mqtt_policy = Some(policy);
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
    /// - if a [`capture_log`](crate::capture_log) is alive on this thread (the run collects the log
    ///   itself);
    /// - if `mqtt_policy` was set and there is no broker (feature `mqtt`);
    /// - if the program does not connect.
    ///
    /// # Cancel safety
    ///
    /// Not cancel safe. If it is dropped after the program has started, the [`Run`] inside is
    /// dropped without `finish` and fails the test.
    pub async fn start(mut self) -> Run {
        require_paused_clock();
        assert!(
            crate::log::CAPTURES.with(Cell::get) == 0,
            "`Scenario::start` was called while a `capture_log` is alive on this thread: the run \
             collects the log itself. Drop the capture first."
        );
        #[cfg(feature = "mqtt")]
        assert!(
            self.mqtt_policy.is_none() || self.broker.is_some(),
            "`mqtt_policy` was set on a scenario without a broker: add `.with_mqtt(..)`, or the \
             policy has nothing to apply to"
        );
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
        let answers = std::mem::take(&mut self.answers);
        let clock = self.fake.clock();
        let time_zone = self.time_zone.clone();
        self.fake.on_call(move |call, home| {
            if let Some((code, message)) = refusing.take_for(call) {
                handler_journal.push(
                    start.elapsed(),
                    format!("refused  {}.{}  ({code})", call.domain, call.service),
                );
                return CallReply::refused(code, message);
            }
            if obeying && let Some((code, message)) = obey(&faults, call, home) {
                handler_journal.push(
                    start.elapsed(),
                    format!("refused  {}.{}  ({code})", call.domain, call.service),
                );
                return CallReply::refused(code, message);
            }
            if let Some(reply) = answers.reply(call, clock.now(), &time_zone) {
                return reply;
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
            mqtt_policy: self.mqtt_policy.unwrap_or_default(),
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
