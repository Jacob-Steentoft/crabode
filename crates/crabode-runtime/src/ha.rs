//! [`Ha`]: what an automation is given to work with.
//!
//! The [`Runtime`](crate::runtime::Runtime) calls the function of each automation with a
//! fresh `Ha` every time it starts the automation: once per generation (the lifetime of one
//! connection to Home Assistant), and again after the automation failed.
//!
//! ```no_run
//! use std::time::Duration;
//!
//! use crabode::Ha;
//! use crabode::entity::{BinarySensor, Light};
//! use crabode::runtime::BoxError;
//! use crabode::service::ServiceCall;
//!
//! const PORCH: Light = Light::new("light.porch");
//! const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
//!
//! /// The porch light follows the motion sensor, and stays on for two minutes after it.
//! async fn porch_light(ha: Ha) -> Result<(), BoxError> {
//!     loop {
//!         ha.wait_until(PORCH_MOTION.on()).await;
//!         // Generated code makes this `PORCH.turn_on()`; by hand it is a `ServiceCall`.
//!         ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await?;
//!         ha.wait_until(PORCH_MOTION.off())
//!             .for_at_least(Duration::from_secs(120))
//!             .await;
//!         ha.call(&ServiceCall::new("light", "turn_off").target(PORCH)).await?;
//!     }
//! }
//! ```
//!
//! The automation never looks at the connection. When it is lost, the runtime cancels the
//! automation wherever it is waiting and calls the function again after the reconnect: it
//! then reads the states as they are and goes on from there. That is why a wait here has
//! no error to return, and why what an automation does should be safe to do twice.

#[cfg(feature = "mqtt")]
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

use crabode_client::Client;
use crabode_client::command::{
    Acts, EventFired, ExecuteScript, FireEvent, Observes, ReadOnly, RenderTemplate, ScriptRun,
    TypedSubscription,
};
use futures_util::stream::FuturesUnordered;
use futures_util::{FutureExt, StreamExt};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;
use tracing::Instrument;

use serde::Serialize;
use serde_json::Value;

use crate::cache::Change;
use crate::call::{
    Caller, CommandError, CommandErrorKind, CommandOutcome, Outcome, ServiceError, ToServiceCall,
};
use crate::clock::{AsTimestamp, Clock, next_occurrence};
use crate::condition::Condition;
use crate::entity::{Entity, EntityId};
use crate::features::HasFeatures;
use crate::live::{Changes, LiveStates, Watch};
use crate::runtime::BoxError;
use crate::state::{RawState, Reading};
use crate::store::Store;
use crate::sun::{SunEvent, SunWait};
use crate::tasks::{Run, Tasks};
use crate::trigger::{TriggerError, Triggers};
use crate::wait::{OrNever, Wait};

/// What every [`Ha`] of one generation shares.
#[derive(Debug)]
pub(crate) struct Generation {
    /// Counts the generations of a runtime, from 1.
    pub(crate) number: u64,
    pub(crate) client: Client,
    pub(crate) states: LiveStates,
    pub(crate) tasks: Arc<Tasks>,
    /// The time zone Home Assistant is set to, from `get_config` when the generation began.
    pub(crate) time_zone: Option<String>,
    /// The same, from the time zone database: UTC if Home Assistant's is not in it.
    pub(crate) zone: TimeZone,
    /// What the date and time is: the system's, or the simulated one of a test.
    pub(crate) clock: Clock,
    /// The store of the runtime. It outlives the generations.
    pub(crate) store: Store,
    /// The entities of each automation, in its own mode. The connection underneath is the
    /// runtime's and does not change with the generations.
    #[cfg(feature = "mqtt")]
    pub(crate) mqtt: Mqtt,
}

/// What a generation knows of MQTT.
#[cfg(feature = "mqtt")]
#[derive(Debug)]
pub(crate) enum Mqtt {
    NotConfigured,
    /// It was asked for and could not be started: why.
    Failed(Arc<str>),
    Entities(HashMap<Arc<str>, crabode_mqtt::entities::Entities>),
    /// The setup is still waiting for the broker (under `MqttPolicy::Optional`): empty until it
    /// has succeeded, then the entities, or why it failed for good.
    Late(Arc<LateMqtt>),
}

#[cfg(feature = "mqtt")]
type LateResult = Result<HashMap<Arc<str>, crabode_mqtt::entities::Entities>, Arc<str>>;

/// What the setup of MQTT in the background has come to: nothing yet, then the entities of
/// each automation or why it failed for good, and a signal for those who wait for it.
#[cfg(feature = "mqtt")]
#[derive(Debug)]
pub(crate) struct LateMqtt {
    result: std::sync::OnceLock<LateResult>,
    settled: tokio::sync::watch::Sender<bool>,
}

#[cfg(feature = "mqtt")]
impl Default for LateMqtt {
    fn default() -> Self {
        Self {
            result: std::sync::OnceLock::new(),
            settled: tokio::sync::watch::channel(false).0,
        }
    }
}

#[cfg(feature = "mqtt")]
impl LateMqtt {
    pub(crate) fn get(&self) -> Option<&LateResult> {
        self.result.get()
    }

    pub(crate) fn set(&self, result: LateResult) {
        if self.result.set(result).is_ok() {
            self.settled.send_replace(true);
        }
    }

    /// Returns when the setup has succeeded or failed for good.
    pub(crate) async fn wait(&self) {
        let mut settled = self.settled.subscribe();
        settled.wait_for(|done| *done).await.ok();
    }
}

/// Why [`Ha::mqtt`] has no MQTT to give.
///
/// What to do about it is the program's to say: an automation that cannot do without MQTT
/// returns the error (`ha.mqtt()?`, which the runtime logs and starts the automation again
/// after its backoff), and one that can use [`Ha::mqtt_opt`] instead.
#[cfg(feature = "mqtt")]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MqttUnavailable {
    /// The runtime was built without MQTT: no [`RuntimeBuilder::mqtt`](crate::runtime::RuntimeBuilder::mqtt),
    /// [`mqtt_from_env`](crate::runtime::RuntimeBuilder::mqtt_from_env) or
    /// [`mqtt_from_supervisor`](crate::runtime::RuntimeBuilder::mqtt_from_supervisor).
    #[error("this runtime has no MQTT: give the builder `.mqtt(entities)`")]
    NotConfigured,
    /// MQTT was asked for from the environment and could not be started, and the
    /// [policy](crate::runtime::MqttPolicy) is to run on without it. The text says why.
    #[error("MQTT could not be started: {0}")]
    SetupFailed(String),
    /// MQTT was asked for, the runtime does not wait for it ([`MqttPolicy::Optional`](crate::runtime::MqttPolicy::Optional)),
    /// and the broker is not there yet: the setup keeps trying in the background. An automation
    /// that returns this error is started again as soon as the setup has ended (or after its
    /// backoff, if that comes first), and gets the entities if it has succeeded. The runtime
    /// logs this failure at info level, not as an error.
    #[error("MQTT is not available yet: the setup is still waiting for the broker")]
    Starting,
    /// The MQTT client has ended for good (the broker refused the login, say), and the
    /// [policy](crate::runtime::MqttPolicy) is to run on without it.
    #[error("the MQTT connection has ended: {0}")]
    Closed(#[source] crabode_mqtt::CloseReason),
}

/// The handle an automation works with: the states of Home Assistant, time, and tasks of
/// its own.
///
/// A `Ha` is cheap to clone, and every clone is the same handle. It belongs to **one start
/// of one automation in one generation**. When the connection to Home Assistant ends, the
/// runtime cancels the automation and every task it [spawned](Self::spawn), and calls the
/// automation's function again, with a new `Ha`, once it has reconnected. An automation
/// therefore never has to notice a reconnect: it is started fresh, reads the states as
/// they are now, and goes on from there.
///
/// A `Ha` that is kept beyond its time (in a thread, or a task started with
/// `tokio::spawn` instead of [`spawn`](Self::spawn)) still answers, with the last states
/// that were known ([`LiveStates::is_stale`] says so), cannot send anything (its connection
/// is closed) and cannot spawn.
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
/// use crabode::entity::{BinarySensor, Light};
/// use crabode::service::ServiceCall;
/// use crabode::testing::FakeHa;
/// use serde_json::json;
///
/// const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
/// const PORCH: Light = Light::new("light.porch");
///
/// let fake = FakeHa::new();
/// fake.set_state(PORCH_MOTION, "on", json!({}));
/// // In a program, this is the body of an automation given to `RuntimeBuilder::automation`.
/// fake.run_automation(|ha| async move {
///     ha.wait_until(PORCH_MOTION.on()).await;
///     ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await
/// })
/// .await
/// .expect("the fake accepts it");
/// assert_eq!(fake.take_calls().len(), 1);
/// # }
/// ```
#[derive(Clone)]
pub struct Ha {
    inner: Arc<Inner>,
}

struct Inner {
    name: Arc<str>,
    run: Run,
    generation: Arc<Generation>,
    /// The part of the runtime's store that belongs to this automation.
    store: Store,
    /// Sends this automation's service calls, in its mode.
    caller: Caller,
    /// The span of this run: the tasks it spawns log under it.
    span: tracing::Span,
}

impl Ha {
    pub(crate) fn new(
        name: Arc<str>,
        run: Run,
        generation: Arc<Generation>,
        caller: Caller,
        span: tracing::Span,
    ) -> Self {
        let store = generation.store.scoped(&name);
        Self {
            inner: Arc::new(Inner {
                name,
                run,
                generation,
                store,
                caller,
                span,
            }),
        }
    }

    /// The name the automation was registered with.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.inner.name
    }

    /// The number of the generation this handle belongs to: 1 for the first connection of
    /// the runtime, one more for every connection after it.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.inner.generation.number
    }

    /// The version of Home Assistant, as it reported when this generation connected.
    #[must_use]
    pub fn ha_version(&self) -> &str {
        self.inner.generation.client.ha_version()
    }

    /// The time zone Home Assistant is set to (such as `Europe/Paris`), as `get_config`
    /// reported it when this generation began. `None` if it did not say.
    #[must_use]
    pub fn time_zone(&self) -> Option<&str> {
        self.inner.generation.time_zone.as_deref()
    }

    /// The current time in Home Assistant's time zone ([`time_zone`](Self::time_zone)).
    ///
    /// If Home Assistant did not report a time zone, or the time zone database does not
    /// have the one it reported, this is UTC, and one warning was logged when the
    /// generation began. The clock is the system's, or in a test the one of the `FakeHa`.
    ///
    /// ```no_run
    /// # async fn example(ha: crabode::Ha) {
    /// let hour = ha.now().hour();
    /// let is_night = hour >= 22 || hour < 6;
    /// # let _ = is_night;
    /// # }
    /// ```
    #[must_use]
    pub fn now(&self) -> ZonedDateTime {
        self.now_timestamp()
            .to_zoned_datetime(self.inner.generation.zone.clone())
    }

    /// The current time as a [`Timestamp`], the same moment as [`now`](Self::now): for
    /// comparing with the timestamps of states (`now - last_changed`).
    #[must_use]
    pub fn now_timestamp(&self) -> Timestamp {
        self.inner.generation.clock.now()
    }

    /// The clock this handle reads the time from.
    #[must_use]
    pub fn clock(&self) -> &Clock {
        &self.inner.generation.clock
    }

    /// The connection of this generation: the way to send any command
    /// ([`Client::call`]) or subscribe to anything ([`Client::subscribe`]) that this
    /// handle has no method for.
    ///
    /// The runtime closes the connection when the generation ends. Do not close it from
    /// an automation: that ends the generation for every automation.
    #[must_use]
    pub fn client(&self) -> &Client {
        &self.inner.generation.client
    }

    /// The states of every entity, live for as long as this generation lasts.
    #[must_use]
    pub fn states(&self) -> &LiveStates {
        &self.inner.generation.states
    }

    /// Reads one entity through its typed view, as it is right now.
    ///
    /// An entity that Home Assistant has only restored from its registry, because its
    /// integration has not loaded (yet), reads as [`Reading::NotLoaded`], not as
    /// unavailable.
    pub fn get<E: Entity>(&self, entity: E) -> Reading<E::State> {
        self.states().get(entity)
    }

    /// What an entity can do: its `supported_features` as the flags of its domain, as it
    /// reports them right now. `None` if there is no such entity or it reports no features.
    /// See [`StateCache::supported_features`](crate::StateCache::supported_features).
    #[must_use]
    pub fn supported_features<E: HasFeatures>(&self, entity: E) -> Option<E::Features> {
        self.states().supported_features(entity)
    }

    /// The state of one entity as Home Assistant reported it, as it is right now. `None`
    /// if there is no such entity.
    #[must_use]
    pub fn get_raw(&self, entity: EntityId) -> Option<Arc<RawState>> {
        self.states().get_raw(entity)
    }

    /// Follows some entities: their states as they are now, and every change to them
    /// from now on, one at a time. See [`Watch`].
    ///
    /// A `Watch` is also the stream of the changes of these entities
    /// ([`Watch::next`], or as a `Stream`). Changes are edges, and only live ones: the
    /// states that were there when the generation began are in the view, and never
    /// arrive as a change. The stream ends when the generation does.
    #[must_use]
    pub fn watch(&self, entities: impl IntoIterator<Item = EntityId>) -> Watch {
        self.states().watch(entities)
    }

    /// Follows every entity. See [`watch`](Self::watch).
    #[must_use]
    pub fn watch_all(&self) -> Watch {
        self.states().watch_all()
    }

    /// Every change to any entity from now on, without a view. See
    /// [`LiveStates::changes`].
    #[must_use]
    pub fn changes(&self) -> Changes {
        self.states().changes()
    }

    /// Waits until `condition` holds: at once if it does now, otherwise at the change that
    /// makes it true. A condition is a level, so an automation that is started again after
    /// a reconnect looks at the world as it is instead of at what it missed.
    ///
    /// Add [`for_at_least`](Wait::for_at_least) to wait until it has held without a break
    /// for some time. See [`LiveStates::wait_until`] for how changes are followed (one at
    /// a time, so a pulse is not missed) and [`condition`](crate::condition) for what is
    /// true when (never for an entity without a value, unless that is what is asked).
    ///
    /// The wait has no error: when the generation ends it simply does not return, and the
    /// runtime cancels the automation there. A hold in progress is lost with it and starts
    /// over in the next generation.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one loss: the wait keeps what it has seen, so a wait that is awaited
    /// again (`&mut wait`) goes on where it was, and a dropped one takes nothing from the
    /// states. What it loses is a hold in progress (see [`for_at_least`](Wait::for_at_least)),
    /// which starts over in a new wait.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use std::time::Duration;
    ///
    /// use crabode::entity::BinarySensor;
    /// use crabode::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
    ///
    /// let fake = FakeHa::new();
    /// fake.set_state(PORCH_MOTION, "off", json!({}));
    /// let waited = fake
    ///     .run_automation(|ha| async move {
    ///         // No motion for two minutes: it is off now, so this takes exactly that.
    ///         let began = tokio::time::Instant::now();
    ///         ha.wait_until(PORCH_MOTION.off())
    ///             .for_at_least(Duration::from_secs(120))
    ///             .await;
    ///         began.elapsed()
    ///     })
    ///     .await;
    /// assert!(waited >= Duration::from_secs(120));
    /// # }
    /// ```
    pub fn wait_until(&self, condition: Condition) -> Wait<OrNever> {
        self.states().wait_until(condition).or_never()
    }

    /// Waits for the next time `condition` *becomes* true, also when it is true now: it
    /// has to be false first. For automations that react to something happening and must
    /// not act on how things already are. See [`LiveStates::wait_until_next`].
    ///
    /// Like [`wait_until`](Self::wait_until), it does not return when the generation ends.
    /// What happened while the program was not connected is not seen by it.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, but only what happens while the wait exists counts: a wait that is dropped
    /// and made again does not see a change in between. Await `&mut wait` in a `select!` to keep
    /// it. A hold in progress is lost with the wait.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::entity::BinarySensor;
    /// use crabode::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// const DOORBELL: BinarySensor = BinarySensor::new("binary_sensor.doorbell");
    ///
    /// let fake = FakeHa::new();
    /// fake.set_state(DOORBELL, "off", json!({}));
    /// let pressed = tokio::spawn({
    ///     let fake = fake.clone();
    ///     async move {
    ///         fake.run_automation(|ha| async move {
    ///             // Not at once, even when the bell is already pressed: the next press.
    ///             ha.wait_until_next(DOORBELL.on()).await;
    ///             "ring"
    ///         })
    ///         .await
    ///     }
    /// });
    /// fake.wait_until_subscribed().await;
    /// fake.settle().await;
    /// fake.set_state(DOORBELL, "on", json!({}));
    /// assert_eq!(pressed.await.unwrap(), "ring");
    /// # }
    /// ```
    pub fn wait_until_next(&self, condition: Condition) -> Wait<OrNever> {
        self.states().wait_until_next(condition).or_never()
    }

    /// Subscribes to triggers of Home Assistant: something only its own trigger engine
    /// knows, such as a device trigger, a `webhook`, an `event`, a `zone` or an `mqtt`
    /// trigger. Returns once Home Assistant has accepted the subscription.
    ///
    /// `config` is anything that serialises to the trigger configuration, as it is written
    /// in a Home Assistant automation: one trigger, or a list of them. The builders of the
    /// [`trigger`](crate::trigger) module write it (`StateTrigger::of(DOOR).to("on")`), and
    /// `serde_json::json!` anything else. The firings come through [`Triggers::next`] and as a
    /// `Stream`.
    ///
    /// A firing is an edge, and only a live one: what fired before the subscription, or
    /// while the program was disconnected, is not replayed. Like the waits, `next` does not
    /// return when the generation ends. Dropping the [`Triggers`] unsubscribes.
    ///
    /// This needs the token of an **administrator**; for anybody else Home Assistant
    /// refuses, and the error is [`TriggerError::NotAllowed`]. See the
    /// [`trigger`](crate::trigger) module. This works in dry-run mode too: subscribing
    /// changes nothing in the house.
    ///
    /// # Errors
    ///
    /// If the token may not subscribe to triggers, if Home Assistant does not accept the
    /// configuration, or if the connection has ended.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: dropping it before it returns drops the subscription, which is then cancelled.
    pub async fn triggers(&self, config: impl Serialize + Send) -> Result<Triggers, TriggerError> {
        Triggers::subscribe(self.client(), config, None).await
    }

    /// Like [`triggers`](Self::triggers), with `variables`: values that templates in the
    /// trigger configuration can use (`{{ my_variable }}`), a JSON object.
    ///
    /// # Errors
    ///
    /// As for [`triggers`](Self::triggers).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: dropping it before it returns drops the subscription, which is then cancelled.
    pub async fn triggers_with_variables(
        &self,
        config: impl Serialize + Send,
        variables: Value,
    ) -> Result<Triggers, TriggerError> {
        Triggers::subscribe(self.client(), config, Some(variables)).await
    }

    /// Whether `condition` holds right now.
    #[must_use]
    pub fn holds(&self, condition: &Condition) -> bool {
        self.states().holds(condition)
    }

    /// Calls a service: a generated type (`PORCH.turn_on().brightness_pct(50)`) or a
    /// [`ServiceCall`](crate::service::ServiceCall) built by hand.
    ///
    /// The [`Outcome`] says whether it was sent, skipped because its target was an empty
    /// list, or only logged because the runtime is in
    /// [dry-run mode](crate::runtime::RuntimeBuilder::dry_run) (this automation's own
    /// mode: see [`dry_run_for`](crate::runtime::RuntimeBuilder::dry_run_for)). An error is returned and
    /// nothing is retried; [`ServiceError::outcome_unknown`] says when Home Assistant may
    /// have carried the call out all the same. See [`Caller::call`].
    ///
    /// An automation that calls faster than its [limit](crate::limit) allows gets
    /// [`ServiceErrorKind::RateLimited`](crate::call::ServiceErrorKind::RateLimited):
    /// the call is not sent, and not delayed.
    ///
    /// Nothing is sent until the returned future is first polled, and it waits for the answer.
    ///
    /// # Errors
    ///
    /// [`ServiceError`]: the call was refused by the sender (over the call limit, an empty
    /// target, a field that is `null`), the connection failed, or Home Assistant refused
    /// it. [`ServiceError::delivery`] says whether it can be sent again.
    ///
    /// # Panics
    ///
    /// If the future is polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, and the call is not undone once sent: it is sent on the first poll. Dropped
    /// before that, nothing is sent; after it, dropping the future gives up only the answer, and
    /// whether Home Assistant carried it out is then unknown. What it caused is still this
    /// program's own ([`is_own`](Self::is_own)).
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::service::ServiceCall;
    /// use crabode::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// let fake = FakeHa::new();
    /// fake.run_automation(|ha| async move {
    ///     let call = ServiceCall::new("light", "turn_on").data(json!({"brightness_pct": 50}));
    ///     ha.call(&call).await
    /// })
    /// .await
    /// .expect("the fake accepts it");
    /// assert_eq!(fake.calls()[0].service, "turn_on");
    /// # }
    /// ```
    pub fn call<C: ToServiceCall + ?Sized>(
        &self,
        call: &C,
    ) -> impl Future<Output = Result<Outcome, ServiceError>> + Send + use<C> {
        self.caller().call(call)
    }

    /// Calls a service that answers with data and returns the data. In dry-run mode this
    /// is an error, because nothing is sent. See [`Caller::call_for_response`].
    ///
    /// # Errors
    ///
    /// As for [`call`](Self::call), and [`ServiceErrorKind::DryRun`](crate::call::ServiceErrorKind::DryRun)
    /// in dry-run mode.
    ///
    /// # Panics
    ///
    /// If the future is polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// As for [`call`](Self::call): the call is sent on the first poll, and dropping the future
    /// after that gives up only the data.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::service::ServiceCall;
    /// use crabode::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// let fake = FakeHa::new();
    /// fake.respond_to_next_call(json!({"weather.home": {"forecast": []}}));
    /// let data = fake
    ///     .run_automation(|ha| async move {
    ///         let call = ServiceCall::new("weather", "get_forecasts").data(json!({"type": "daily"}));
    ///         ha.call_for_response(&call.return_response(true)).await
    ///     })
    ///     .await
    ///     .expect("the fake answers");
    /// assert_eq!(data["weather.home"]["forecast"], json!([]));
    /// # }
    /// ```
    pub fn call_for_response<C: ToServiceCall + ?Sized>(
        &self,
        call: &C,
    ) -> impl Future<Output = Result<Value, ServiceError>> + Send + use<C> {
        self.caller().call_for_response(call)
    }

    /// Like [`call_for_response`](Self::call_for_response), and sent in dry-run mode too:
    /// for a service that only reads (a forecast, a calendar). See [`Caller::query`].
    ///
    /// # Errors
    ///
    /// As for [`call`](Self::call), except that dry-run mode is no error.
    ///
    /// # Panics
    ///
    /// If the future is polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// As for [`call`](Self::call): the call is sent on the first poll, and dropping the future
    /// after that gives up only the data.
    pub fn query<C: ToServiceCall + ?Sized>(
        &self,
        call: &C,
    ) -> impl Future<Output = Result<Value, ServiceError>> + Send + use<C> {
        self.caller().query(call)
    }

    /// Sends a WebSocket command that only reads or computes, such as
    /// [`GetConfig`](crabode_client::command::GetConfig) or
    /// [`ExtractFromTarget`](crabode_client::command::ExtractFromTarget), and returns its
    /// result. Sent in dry-run mode too. See [`Caller::command`].
    ///
    /// A command that does something is for [`act`](Self::act), and the compiler keeps the
    /// two apart (E0277: `FireEvent` does not implement `ReadOnly`):
    ///
    /// ```compile_fail,E0277
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::client::command::FireEvent;
    /// use crabode::testing::FakeHa;
    ///
    /// FakeHa::new()
    ///     .run_automation(|ha| async move { ha.command(&FireEvent::new("doorbell")).await.map(|_| ()) })
    ///     .await
    ///     .ok();
    /// # }
    /// ```
    ///
    /// The same with `act` builds:
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::client::command::FireEvent;
    /// use crabode::testing::FakeHa;
    ///
    /// FakeHa::new()
    ///     .run_automation(|ha| async move { ha.act(&FireEvent::new("doorbell")).await.map(|_| ()) })
    ///     .await
    ///     .expect("the fake accepts it");
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`CommandError`]: over the call limit, the connection failed, or Home Assistant refused
    /// the command ([`CommandError::delivery`] says whether it can be sent again).
    ///
    /// `unknown_command` ([`ErrorCode::UnknownCommand`](crabode_client::ErrorCode::UnknownCommand)) is what a
    /// release that is older than the command answers: the documentation of each command says from
    /// which release it is ([supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)).
    ///
    /// # Panics
    ///
    /// If the future is polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: the command is sent on the first poll. Dropped before that, nothing is
    /// sent; after it, dropping the future gives up only the result.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::client::command::GetConfig;
    /// use crabode::testing::FakeHa;
    ///
    /// let config = FakeHa::new()
    ///     .run_automation(|ha| async move { ha.command(&GetConfig).await })
    ///     .await
    ///     .expect("the fake answers");
    /// assert!(config.version.is_some());
    /// # }
    /// ```
    pub fn command<C: ReadOnly + ?Sized>(
        &self,
        command: &C,
    ) -> impl Future<Output = Result<C::Output, CommandError>> + Send + use<C>
    where
        C::Output: Send,
    {
        self.caller().command(command)
    }

    /// Sends a WebSocket command that does something, such as
    /// [`FireEvent`]: only logged in dry-run mode, and
    /// what it causes counts as this program's own ([`is_own`](Self::is_own)). See
    /// [`Caller::act`].
    ///
    /// A command that only reads is for [`command`](Self::command), and the compiler keeps the
    /// two apart (E0277: `GetConfig` does not implement `Acts`):
    ///
    /// ```compile_fail,E0277
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::client::command::GetConfig;
    /// use crabode::testing::FakeHa;
    ///
    /// FakeHa::new()
    ///     .run_automation(|ha| async move { ha.act(&GetConfig).await.map(|_| ()) })
    ///     .await
    ///     .ok();
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`CommandError`]: over the call limit, the connection failed, or Home Assistant refused
    /// the command. In dry-run mode there is no error: the command is logged and
    /// [`CommandOutcome::DryRun`] is returned.
    ///
    /// `unknown_command` ([`ErrorCode::UnknownCommand`](crabode_client::ErrorCode::UnknownCommand)) is what a
    /// release that is older than the command answers: the documentation of each command says from
    /// which release it is ([supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)).
    ///
    /// # Panics
    ///
    /// If the future is polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, and the command is not undone once sent: it is sent on the first poll.
    /// Dropped before that, nothing is sent; after it, dropping the future gives up only the
    /// result, and whether Home Assistant carried it out is then unknown.
    pub fn act<C: Acts + ?Sized + 'static>(
        &self,
        command: &C,
    ) -> impl Future<Output = Result<CommandOutcome<C::Output>, CommandError>> + Send + use<C>
    where
        C::Output: Send + 'static,
    {
        self.caller().act(command)
    }

    /// Fires an event on Home Assistant's event bus, as `fire_event` does: `data` is anything
    /// that serialises to a JSON object (`serde_json::json!` is the easy way), or `()` for
    /// none. Only logged in dry-run mode.
    ///
    /// Needs the token of an administrator.
    ///
    /// # Errors
    ///
    /// [`CommandErrorKind::InvalidFields`] if `data` is not an object, and otherwise as for
    /// [`act`](Self::act): a token that is not an administrator's is refused with
    /// [`ErrorCode::Unauthorized`](crabode_client::ErrorCode::Unauthorized).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, and not undone: the command is sent on the first poll, and dropping the
    /// future gives up the result only. See [`act`](Self::act).
    pub async fn fire_event(
        &self,
        event_type: &str,
        data: impl Serialize,
    ) -> Result<CommandOutcome<EventFired>, CommandError> {
        let mut command = FireEvent::new(event_type);
        match serde_json::to_value(data) {
            Ok(Value::Object(data)) => command = command.data(data),
            Ok(Value::Null) => {}
            _ => {
                return Err(CommandError::new(
                    "fire_event",
                    CommandErrorKind::InvalidFields,
                ));
            }
        }
        self.act(&command).await
    }

    /// Runs a script sequence (a list of actions, as written in a Home Assistant script) with
    /// `execute_script`, and waits until it has finished. Only logged in dry-run mode. Its
    /// [`response`](ScriptRun::response) is what a `stop` action with `response_variable`
    /// returned.
    ///
    /// Needs the token of an administrator.
    ///
    /// # Errors
    ///
    /// [`CommandErrorKind::InvalidFields`] if `sequence` cannot be written as JSON, and
    /// otherwise as for [`act`](Self::act). A sequence that does not validate, or an action
    /// that fails, is refused.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, and not undone: the command is sent on the first poll, and dropping the
    /// future gives up the result only. See [`act`](Self::act).
    pub async fn execute_script(
        &self,
        sequence: impl Serialize,
    ) -> Result<CommandOutcome<ScriptRun>, CommandError> {
        let Ok(sequence) = serde_json::to_value(sequence) else {
            return Err(CommandError::new(
                "execute_script",
                CommandErrorKind::InvalidFields,
            ));
        };
        self.act(&ExecuteScript::new(sequence)).await
    }

    /// Renders a Home Assistant template once: `ha.render_template("{{ states('sun.sun') }}")`,
    /// or a [`RenderTemplate`] with variables. See [`Caller::render_template`].
    ///
    /// # Errors
    ///
    /// As for [`Caller::render_template`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: dropping it drops the subscription, which is then cancelled.
    pub async fn render_template(
        &self,
        template: impl Into<RenderTemplate>,
    ) -> Result<Value, CommandError> {
        self.caller().render_template(&template.into()).await
    }

    /// Sends a subscribing WebSocket command, such as
    /// [`SubscribeEvents`](crabode_client::command::SubscribeEvents) or
    /// [`RenderTemplate`], and returns the stream of its events. Dropping it unsubscribes; it
    /// ends with the connection. See [`Caller::subscribe_to`].
    ///
    /// # Errors
    ///
    /// As for [`Caller::subscribe_to`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: dropping it before it returns drops the subscription, which is then cancelled.
    pub async fn subscribe_to<C: Observes + ?Sized>(
        &self,
        command: &C,
    ) -> Result<TypedSubscription<C::Event>, CommandError> {
        self.caller().subscribe_to(command).await
    }

    /// Whether `change` was caused by a service call of this program (any automation of
    /// it, in this generation or an earlier one). See [`Caller::is_own`] for what this can
    /// and cannot know, and [`caller`](Self::caller) for the variant that waits for calls
    /// that are still on their way.
    #[must_use]
    pub fn is_own(&self, change: &Change) -> bool {
        self.caller().is_own(change)
    }

    /// Whether the service calls of this automation are only logged, not sent. Each
    /// automation has its own mode: [`RuntimeBuilder::dry_run_for`](crate::runtime::RuntimeBuilder::dry_run_for).
    #[must_use]
    pub fn is_dry_run(&self) -> bool {
        self.caller().is_dry_run()
    }

    /// The entities this automation may own (selects, sensors, thermostats, ...), over MQTT
    /// discovery. See [`crabode_mqtt::entities`] for what they are and how to declare them.
    ///
    /// The handle follows **this automation's** dry-run mode, exactly as its service calls
    /// do: in dry-run mode every publish is logged and not sent (subscriptions still work),
    /// so an automation in dry-run mode has no way to publish through it (the handle cannot be
    /// made live again, and the client underneath is not reachable from it). The one exception
    /// is the program's own availability (`online`, the last will, `offline` at shutdown): it
    /// belongs to the connection, which the runtime owns, so a program with a dry-run
    /// automation next to a live one still says `online`. Each automation's
    /// entities are in the mode of that automation; declare an entity again at every start,
    /// which is cheap and sends nothing if nothing changed.
    ///
    /// The MQTT connection belongs to the runtime and not to a generation: a reconnect to Home
    /// Assistant restarts the automations but leaves the connection and the entities alone.
    /// Commands that Home Assistant sends while an automation is not running (between its
    /// end and its restart) are not kept: the handle is what subscribes to them.
    /// There is no limit on publishing, unlike on service calls: what protects the broker is
    /// that an unchanged state is not sent again.
    ///
    /// # Errors
    ///
    /// [`MqttUnavailable`]: the runtime was built without MQTT
    /// ([`NotConfigured`](MqttUnavailable::NotConfigured): a mistake in the program's setup),
    /// MQTT from the environment could not be started or has ended for good, and the
    /// [policy](crate::runtime::MqttPolicy) is to run on without it
    /// ([`SetupFailed`](MqttUnavailable::SetupFailed), [`Closed`](MqttUnavailable::Closed)),
    /// or the setup is still waiting for the broker and the policy is not to wait for it
    /// ([`Starting`](MqttUnavailable::Starting)).
    /// `?` turns it into the automation's error: it is logged and the automation is restarted
    /// after its backoff, like any failure. [`mqtt_opt`](Self::mqtt_opt) is for an automation
    /// that can do without.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::ha::MqttUnavailable;
    /// use crabode::testing::FakeHa;
    ///
    /// let fake = FakeHa::new();
    /// // A runtime without MQTT: say so, and go on.
    /// let error = fake.run_automation(|ha| async move { ha.mqtt().map(|_| ()) }).await;
    /// assert_eq!(error, Err(MqttUnavailable::NotConfigured));
    /// # }
    /// ```
    #[cfg(feature = "mqtt")]
    pub fn mqtt(&self) -> Result<&crabode_mqtt::entities::Entities, MqttUnavailable> {
        let entities = match &self.inner.generation.mqtt {
            Mqtt::NotConfigured => return Err(MqttUnavailable::NotConfigured),
            Mqtt::Failed(why) => return Err(MqttUnavailable::SetupFailed(why.to_string())),
            Mqtt::Entities(entities) => entities,
            Mqtt::Late(late) => match late.get() {
                None => return Err(MqttUnavailable::Starting),
                Some(Err(why)) => return Err(MqttUnavailable::SetupFailed(why.to_string())),
                Some(Ok(entities)) => entities,
            },
        };
        let entities = entities
            .get(&self.inner.name)
            .ok_or(MqttUnavailable::NotConfigured)?;
        match entities.state() {
            crabode_mqtt::ConnectionState::Closed(reason) => Err(MqttUnavailable::Closed(reason)),
            _ => Ok(entities),
        }
    }

    /// [`mqtt`](Self::mqtt) for an automation that can do without: `None` when there is no
    /// MQTT, whatever the reason ([`MqttUnavailable`]).
    ///
    /// Under [`MqttPolicy::Optional`](crate::runtime::MqttPolicy::Optional) the `None` can be
    /// temporary: while the setup is still waiting for the broker
    /// ([`Starting`](MqttUnavailable::Starting)) there is none *yet*, and an automation that
    /// asks once never gets it. [`mqtt_settled`](Self::mqtt_settled) waits for the setup to
    /// end first.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::testing::FakeHa;
    ///
    /// let fake = FakeHa::new();
    /// let has_mqtt = fake.run_automation(|ha| async move { ha.mqtt_opt().is_some() }).await;
    /// assert!(!has_mqtt);
    /// # }
    /// ```
    #[cfg(feature = "mqtt")]
    #[must_use]
    pub fn mqtt_opt(&self) -> Option<&crabode_mqtt::entities::Entities> {
        self.mqtt().ok()
    }

    /// [`mqtt`](Self::mqtt), after waiting for the setup of MQTT to end if it is still waiting
    /// for its broker ([`Starting`](MqttUnavailable::Starting), under
    /// [`MqttPolicy::Optional`](crate::runtime::MqttPolicy::Optional)). It never answers
    /// `Starting`; `.await.ok()` is [`mqtt_opt`](Self::mqtt_opt) that does not give up too
    /// early, and it is the call for an automation that can do without MQTT but wants it when
    /// it comes. It returns at once when the setup ended before or was waited for.
    ///
    /// # Errors
    ///
    /// As for [`mqtt`](Self::mqtt), except `Starting`.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::ha::MqttUnavailable;
    /// use crabode::testing::FakeHa;
    ///
    /// let fake = FakeHa::new();
    /// let error = fake.run_automation(|ha| async move { ha.mqtt_settled().await.map(|_| ()) }).await;
    /// assert_eq!(error, Err(MqttUnavailable::NotConfigured));
    /// # }
    /// ```
    #[cfg(feature = "mqtt")]
    pub async fn mqtt_settled(&self) -> Result<&crabode_mqtt::entities::Entities, MqttUnavailable> {
        if let Mqtt::Late(late) = &self.inner.generation.mqtt {
            late.wait().await;
        }
        self.mqtt()
    }

    /// What sends the service calls of this automation: in its mode, under its call limit.
    /// It shares the memory of the program's own calls with every other automation.
    #[must_use]
    pub fn caller(&self) -> &Caller {
        &self.inner.caller
    }

    /// The store of this automation: typed values by key that outlive the generation, and
    /// the program too when the runtime was [given a file](crate::runtime::RuntimeBuilder::store).
    ///
    /// The keys are this automation's own: two automations can use the same key without
    /// meeting. [`shared_store`](Self::shared_store) is the store they have in common.
    /// Writing is real in dry-run mode too: it is the program's own state.
    #[must_use]
    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    /// The store of the whole runtime, for state that several automations share.
    #[must_use]
    pub fn shared_store(&self) -> &Store {
        &self.inner.generation.store
    }

    /// Waits for `duration`.
    ///
    /// This is Tokio's clock, so a test on the paused clock does not wait. A sleep does
    /// not survive the generation: the automation is cancelled with it and starts over.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits, and dropping it changes nothing.
    pub async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }

    /// Waits until `when` (a [`Timestamp`] or a [`ZonedDateTime`]); returns at once if it
    /// has passed.
    ///
    /// It is right when the system clock is stepped or the machine is suspended: it looks at
    /// the clock again at least every 60 seconds instead of sleeping for the difference (see
    /// [`clock`](crate::clock)). On the simulated clock of a test it is exact.
    ///
    /// Like the other waits, it does not return once the generation has ended (a kept
    /// handle never finishes it); the runtime cancels the automation there.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits, and dropping it changes nothing.
    pub async fn sleep_until(&self, when: impl AsTimestamp) {
        self.clock().sleep_until(when.as_timestamp()).await;
        self.never_after_the_generation().await;
    }

    /// Waits for the **next** time the clock in Home Assistant's time zone reads `time`,
    /// strictly after now, and returns the moment it waited for.
    ///
    /// ```no_run
    /// use crabode::Ha;
    /// use crabode::runtime::BoxError;
    /// use jiff::civil::time;
    ///
    /// async fn every_morning(ha: Ha) -> Result<(), BoxError> {
    ///     loop {
    ///         ha.wait_for_time(time(9, 0, 0, 0)).await;
    ///         // Once per day, even if this takes no time: the next wait is for tomorrow.
    ///         println!("good morning");
    ///     }
    /// }
    /// ```
    ///
    /// - **Strictly after now**: a wait made at 09:00:00 exactly is for tomorrow's 09:00.
    /// - **Daylight saving**: a time that does not exist that day (02:30 when the clocks
    ///   jump from 02:00 to 03:00) is the same distance after the jump, 03:30 ("compatible"
    ///   in [`jiff`]'s terms). A time that happens twice (the clocks go back) is waited for
    ///   once, at the first. See [`next_occurrence`].
    /// - **Nothing is caught up.** If the program was not connected at 09:00 (it was
    ///   starting, or reconnecting), the next wait is for tomorrow's 09:00. An automation that
    ///   must catch up keeps the date of its last run in [`store`](Self::store) and compares
    ///   it with [`now`](Self::now) when it starts:
    ///
    /// ```no_run
    /// use crabode::Ha;
    /// use crabode::runtime::BoxError;
    /// use jiff::civil::{Date, time};
    ///
    /// async fn daily_report(ha: Ha) -> Result<(), BoxError> {
    ///     let nine = time(9, 0, 0, 0);
    ///     loop {
    ///         let now = ha.now();
    ///         let last_run: Option<Date> = ha.store().get("last_run")?;
    ///         // Missed today's run: it is past nine and it did not happen yet today.
    ///         let missed = now.time() >= nine && last_run != Some(now.date());
    ///         if !missed {
    ///             ha.wait_for_time(nine).await;
    ///         }
    ///         // ... the report ...
    ///         ha.store().set("last_run", &ha.now().date()).await?;
    ///     }
    /// }
    /// ```
    ///
    /// - Like the other waits, it does not return once the generation has ended.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits, and dropping it changes nothing.
    pub async fn wait_for_time(&self, time: jiff::civil::Time) -> ZonedDateTime {
        let after = self.now_timestamp();
        let Some(next) = next_occurrence(after, &self.inner.generation.zone, time) else {
            tracing::warn!(%time, "there is no next time to wait for");
            return std::future::pending().await;
        };
        self.sleep_until(next.timestamp()).await;
        next
    }

    /// Waits for the next sunrise, from the `next_rising` attribute of `sun.sun`; add
    /// [`offset_before`](crate::sun::SunWait::offset_before) or
    /// [`offset_after`](crate::sun::SunWait::offset_after) for a moment around it, and
    /// await it. It resolves to the moment it waited for. Always a moment in the future,
    /// see [`sun`](crate::sun) for what that means with an offset, for a missing `sun.sun`,
    /// and for cancelling.
    ///
    /// ```no_run
    /// # use std::time::Duration;
    /// # use crabode::Ha;
    /// # async fn example(ha: Ha) {
    /// let moment = ha.wait_for_sunrise().offset_after(Duration::from_secs(20 * 60)).await;
    /// # let _ = moment;
    /// # }
    /// ```
    ///
    /// # Cancel safety
    ///
    /// Awaiting the wait is cancel safe: it only waits, and dropping it changes nothing.
    pub fn wait_for_sunrise(&self) -> SunWait<'_> {
        SunWait::new(self, SunEvent::Rising)
    }

    /// Waits for the next sunset, from the `next_setting` attribute of `sun.sun`; like
    /// [`wait_for_sunrise`](Self::wait_for_sunrise).
    ///
    /// ```no_run
    /// # use std::time::Duration;
    /// # use crabode::Ha;
    /// # async fn example(ha: Ha) {
    /// let moment = ha.wait_for_sunset().offset_before(Duration::from_secs(30 * 60)).await;
    /// # let _ = moment;
    /// # }
    /// ```
    ///
    /// # Cancel safety
    ///
    /// Awaiting the wait is cancel safe: it only waits, and dropping it changes nothing.
    pub fn wait_for_sunset(&self) -> SunWait<'_> {
        SunWait::new(self, SunEvent::Setting)
    }

    /// Never returns when this handle's generation has ended.
    pub(crate) async fn never_after_the_generation(&self) {
        if self.states().is_stale() {
            std::future::pending::<()>().await;
        }
    }

    /// Runs `future` as a task of its own, next to the automation.
    ///
    /// The task belongs to this start of the automation. It is cancelled when the
    /// generation ends (the connection is lost), when the automation is restarted after an
    /// error or a panic, and when the runtime shuts down; the runtime waits until it is
    /// gone before it goes on. It is *not* cancelled when the automation returns
    /// `Ok(())`: an automation may start its tasks and return, and they run until the
    /// generation ends.
    ///
    /// A panic in the task is logged and ends that task only. Dropping the returned
    /// [`Task`] does nothing to the task ([`Task::detach`] says so); [`Task::abort`] cancels
    /// it. For one task per item, with the first error ending the automation, see
    /// [`spawn_each`](Self::spawn_each).
    ///
    /// If this handle is no longer current (its generation has ended, or the automation
    /// has been restarted since), nothing is started and the returned `Task` is already
    /// finished.
    ///
    /// Cancelling takes effect when the task next waits for something. A task that never
    /// waits (a long computation, blocking I/O) cannot be cancelled and holds up the
    /// reconnect.
    ///
    /// # Panics
    ///
    /// If called outside a Tokio runtime.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use std::time::Duration;
    ///
    /// use crabode::testing::FakeHa;
    ///
    /// let fake = FakeHa::new();
    /// let answer = fake
    ///     .run_automation(|ha| async move {
    ///         let task = ha.spawn({
    ///             let ha = ha.clone();
    ///             async move {
    ///                 ha.sleep(Duration::from_secs(60)).await;
    ///                 42
    ///             }
    ///         });
    ///         task.join().await
    ///     })
    ///     .await;
    /// assert_eq!(answer, Some(42));
    /// # }
    /// ```
    pub fn spawn<F>(&self, future: F) -> Task<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let (sender, result) = oneshot::channel();
        let name = Arc::clone(&self.inner.name);
        let task = async move {
            match AssertUnwindSafe(future).catch_unwind().await {
                // Nobody may be waiting for the output.
                Ok(output) => drop(sender.send(output)),
                Err(panic) => tracing::error!(
                    automation = %name,
                    panic = %panic_message(panic.as_ref()),
                    "a task spawned by the automation panicked",
                ),
            }
        }
        .instrument(self.inner.span.clone());
        let abort = self
            .inner
            .generation
            .tasks
            .spawn(Some(self.inner.run), task);
        Task { abort, result }
    }

    /// Runs `each` as a task for every one of `items`, and waits for all of them: the first
    /// one to fail ends this with its error, so that `?` ends the automation, which the
    /// runtime starts again after its backoff (with every task of this start cancelled).
    ///
    /// `each` gets a clone of this `Ha` and one item, and returns the future of the task: one
    /// per room, per lamp, per sensor. Tasks that never end (a `loop`) are the usual case,
    /// and then this never returns, until one fails. It returns `Ok(())` when every task has
    /// finished without an error. A task that panics counts as failed ([`TaskLost`]).
    ///
    /// Tasks are [`spawn`](Self::spawn)ed, so they are also cancelled with the generation and
    /// with a restart of the automation. The first error cancels every other task of this call
    /// before it is returned, and so does dropping the future. Cancelling is aborting: a task
    /// that is running on another thread of a multi-thread runtime at that moment stops at its
    /// next `await`, so it may still run for a moment after this returns. An empty `items`
    /// starts nothing and returns `Ok(())` at once.
    ///
    /// # Errors
    ///
    /// The error of the first task that fails, or [`TaskLost`] for one that panicked or was
    /// cancelled (a handle that is no longer current starts nothing, and every task is lost).
    ///
    /// # Panics
    ///
    /// If called outside a Tokio runtime (it spawns tasks).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: the tasks are started when the future is first polled, and dropping it
    /// cancels them all. Dropped before the first poll, nothing is started. A task cancelled
    /// that way stops when it next waits for something.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::runtime::BoxError;
    /// use crabode::testing::FakeHa;
    ///
    /// let fake = FakeHa::new();
    /// let result = fake
    ///     .run_automation(|ha| async move {
    ///         // One task per room; here each one is done at once, and the second one fails.
    ///         ha.spawn_each(["hall", "studio", "porch"], |ha, room| async move {
    ///             ha.sleep(std::time::Duration::from_secs(1)).await;
    ///             if room == "studio" {
    ///                 return Err(format!("the {room} lamp does not answer"));
    ///             }
    ///             Ok(())
    ///         })
    ///         .await
    ///     })
    ///     .await;
    /// let error: BoxError = result.unwrap_err();
    /// assert_eq!(error.to_string(), "the studio lamp does not answer");
    /// # }
    /// ```
    pub async fn spawn_each<I, F, Fut, E>(&self, items: I, mut each: F) -> Result<(), BoxError>
    where
        I: IntoIterator,
        F: FnMut(Ha, I::Item) -> Fut,
        Fut: Future<Output = Result<(), E>> + Send + 'static,
        E: Into<BoxError> + Send + 'static,
    {
        let mut cancel = CancelOnDrop(Vec::new());
        let mut running = FuturesUnordered::new();
        for item in items {
            let task = self.spawn(each(self.clone(), item));
            cancel.0.extend(task.abort.clone());
            running.push(task.join());
        }
        while let Some(ended) = running.next().await {
            match ended {
                Some(Ok(())) => {}
                Some(Err(error)) => return Err(error.into()),
                None => return Err(TaskLost.into()),
            }
        }
        Ok(())
    }
}

impl fmt::Debug for Ha {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ha")
            .field("name", &self.name())
            .field("generation", &self.generation())
            .field("run", &self.inner.run.number)
            .finish_non_exhaustive()
    }
}

/// Cancels the tasks of a [`Ha::spawn_each`] when it ends, whichever way.
struct CancelOnDrop(Vec<AbortHandle>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        for abort in &self.0 {
            abort.abort();
        }
    }
}

/// A task started with [`Ha::spawn`].
///
/// Dropping this does not cancel the task: it runs until it finishes or the runtime cancels
/// it (see [`Ha::spawn`]).
#[derive(Debug)]
pub struct Task<T> {
    /// `None`: the task was never started.
    abort: Option<AbortHandle>,
    result: oneshot::Receiver<T>,
}

impl<T> Task<T> {
    /// Cancels the task. It stops when it next waits for something; a task that has
    /// finished is not affected.
    pub fn abort(&self) {
        if let Some(abort) = &self.abort {
            abort.abort();
        }
    }

    /// Lets the task run on without a handle: it is cancelled with the generation or the
    /// restart of the automation, as any task is, and its output is dropped when it is done.
    /// The same as dropping the `Task`, said in a word.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::testing::FakeHa;
    ///
    /// let fake = FakeHa::new();
    /// fake.run_automation(|ha| async move {
    ///     ha.spawn(std::future::pending::<()>()).detach();
    /// })
    /// .await;
    /// # }
    /// ```
    pub fn detach(self) {
        drop(self);
    }

    /// Whether the task has ended: it finished, panicked, was cancelled, or was never
    /// started.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.abort.as_ref().is_none_or(AbortHandle::is_finished)
    }

    /// Waits for the task to end and returns its output. `None` if it was cancelled,
    /// panicked, or was never started.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, but the `Task` is consumed: a dropped call gives the handle up, and the
    /// output with it. The task itself runs on.
    pub async fn join(self) -> Option<T> {
        self.result.await.ok()
    }
}

/// A task of [`Ha::spawn_each`] ended without a result: it panicked, or was cancelled, or was
/// never started because the handle was no longer current.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a task started by `spawn_each` panicked or was cancelled")]
pub struct TaskLost;

/// The message of a panic, as far as it can be read.
pub(crate) fn panic_message(panic: &(dyn std::any::Any + Send)) -> &str {
    if let Some(message) = panic.downcast_ref::<&'static str>() {
        message
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message
    } else {
        "(a panic without a text message)"
    }
}
