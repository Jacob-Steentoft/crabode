//! A fake Home Assistant for testing automations: [`FakeHa`]. Cargo feature `testing`.
//!
//! `FakeHa` speaks the real WebSocket protocol over an in-memory connection, so an
//! automation under test runs through the real client, the real state cache and the real
//! [`Runtime`](crate::Runtime). The test plays Home Assistant and the people in the house:
//! it sets states, looks at the service calls that arrive, and breaks the connection.
//!
//! It is made for Tokio's paused clock (`#[tokio::test(start_paused = true)]`), where
//! "for two minutes" takes no time at all.
//!
//! ```
//! use std::time::Duration;
//!
//! use crabode::entity::{BinarySensor, Light};
//! use crabode::runtime::BoxError;
//! use crabode::service::ServiceCall;
//! use crabode::testing::{CallReply, FakeHa, within};
//! use crabode::{Ha, Runtime};
//! use serde_json::json;
//! use tokio::sync::oneshot;
//! use tokio::time::Instant;
//!
//! const PORCH: Light = Light::new("light.porch");
//! const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
//!
//! /// The automation under test: the porch light is on while there is motion, and for
//! /// two minutes after. (Generated code makes the calls `PORCH.turn_on()`.)
//! async fn porch_light(ha: Ha) -> Result<(), BoxError> {
//!     loop {
//!         if ha.holds(&PORCH_MOTION.on()) {
//!             ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await?;
//!         }
//!         ha.wait_until(PORCH_MOTION.off())
//!             .for_at_least(Duration::from_secs(120))
//!             .await;
//!         ha.call(&ServiceCall::new("light", "turn_off").target(PORCH)).await?;
//!         ha.wait_until(PORCH_MOTION.on()).await;
//!     }
//! }
//!
//! // In a test of your own: #[tokio::test(start_paused = true)]
//! async fn the_porch_light_follows_motion() -> Result<(), BoxError> {
//!     let fake = FakeHa::new();
//!     fake.set_state(PORCH, "off", json!({}));
//!     fake.set_state(PORCH_MOTION, "on", json!({"device_class": "motion"}));
//!     // Let the fake lights do what they are told.
//!     fake.on_call(|call, home| {
//!         if call.domain == "light" {
//!             let state = if call.service == "turn_on" { "on" } else { "off" };
//!             for light in call.entity_ids() {
//!                 home.update_state(light, state);
//!             }
//!         }
//!         CallReply::Done
//!     });
//!
//!     let runtime = Runtime::builder()
//!         .connector(fake.connector())
//!         .automation("porch_light", porch_light)
//!         .build()?;
//!     let (stop, stopped) = oneshot::channel::<()>();
//!     let running = tokio::spawn(runtime.run_until(stopped));
//!
//!     // There is motion: the light goes on.
//!     let call = fake.expect_call("light", "turn_on").await;
//!     assert_eq!(call.target, json!({"entity_id": ["light.porch"]}));
//!     fake.settle().await;
//!     assert_eq!(fake.state(PORCH).expect("the porch light").state, "on");
//!
//!     // The motion stops: two minutes later, and not before, the light goes off.
//!     let motion_stopped = Instant::now();
//!     fake.update_state(PORCH_MOTION, "off");
//!     // `within`: if it does not happen, the test fails here, and does not hang.
//!     within(Duration::from_secs(300), fake.expect_call("light", "turn_off")).await;
//!     assert!(motion_stopped.elapsed() >= Duration::from_secs(120));
//!
//!     // The connection breaks. The runtime reconnects and starts the automation
//!     // afresh, which looks at the world as it is now and turns the light off again.
//!     fake.drop_connection();
//!     fake.expect_call("light", "turn_off").await;
//!
//!     drop(stop);
//!     running.await??;
//!     Ok(())
//! }
//! # tokio::runtime::Builder::new_current_thread()
//! #     .enable_time()
//! #     .start_paused(true)
//! #     .build()
//! #     .expect("a Tokio runtime")
//! #     .block_on(the_porch_light_follows_motion())
//! #     .expect("the example");
//! ```
//!
//! # Time
//!
//! On the paused clock, Tokio moves time forward by itself whenever every task is
//! waiting. So waiting for something that will happen ([`FakeHa::next_call`],
//! [`FakeHa::expect_call`], `tokio::time::sleep`) takes the test straight to it, and
//! waiting for something that never happens runs into the test's own timeout
//! (`tokio::time::timeout`) at once, instead of hanging.
//!
//! [`FakeHa::settle`] is for the other question, "has everything reacted to what I just
//! did?". Use it before asserting that something did *not* happen.
//!
//! # Hangs
//!
//! One thing the paused clock cannot do: if an automation goes round a loop without ever
//! really waiting, time never moves, so no timeout fires and the test hangs for good.
//! [`within`] is the helper for that. It fails the test if its future takes longer than a
//! limit of virtual time, and a guard in real time (a thread of its own, which does not
//! depend on Tokio) ends the test process with a message that names the hanging call
//! if the future is still running after [20 real seconds](REAL_TIME_LIMIT).
//!
//! A state gets its `last_changed` and `last_updated` from a clock of the fake that
//! follows Tokio's, starting at an arbitrary moment in 2026 unless [`FakeHa::set_time`]
//! chooses one. A runtime connected through [`FakeHa::connector`] gives its automations
//! that same clock ([`Ha::now`](crate::Ha::now), [`Ha::wait_for_time`](crate::Ha::wait_for_time)),
//! so "the sensor changed 37 hours ago" is arithmetic on one time:
//!
//! ```
//! use crabode::runtime::BoxError;
//! use crabode::testing::FakeHa;
//! use crabode::{Ha, Runtime};
//! use jiff::civil::{date, time};
//! use tokio::sync::{mpsc, oneshot};
//!
//! # #[tokio::main(flavor = "current_thread", start_paused = true)]
//! # async fn main() -> Result<(), BoxError> {
//! let fake = FakeHa::new();
//! fake.set_time_zone("Europe/Berlin");
//! // 18:00 in Berlin on 28 March 2026: the clocks go forward the night after.
//! fake.set_local_time(date(2026, 3, 28).at(18, 0, 0, 0));
//!
//! let (woke, mut wakes) = mpsc::unbounded_channel();
//! let runtime = Runtime::builder()
//!     .connector(fake.connector()) // carries the clock of the fake
//!     .automation("morning", move |ha: Ha| {
//!         let woke = woke.clone();
//!         async move {
//!             let nine = ha.wait_for_time(time(9, 0, 0, 0)).await;
//!             woke.send((nine, ha.now())).ok();
//!             Ok::<(), BoxError>(())
//!         }
//!     })
//!     .build()?;
//! let (stop, stopped) = oneshot::channel::<()>();
//! let run = tokio::spawn(runtime.run_until(stopped));
//!
//! // A day passes in no time. Berlin is on summer time by then: 09:00 is 07:00 UTC.
//! let (waited_for, now) = wakes.recv().await.expect("the automation woke up");
//! assert_eq!(waited_for.to_string(), "2026-03-29T09:00:00+02:00[Europe/Berlin]");
//! assert_eq!(now.timestamp(), waited_for.timestamp());
//! drop(stop);
//! run.await??;
//! # Ok(())
//! # }
//! ```
//!
//! # What it knows of Home Assistant
//!
//! The authentication, `supported_features` (with `coalesce_messages`: what one call of
//! [`FakeHa::batch`] changes goes out as one frame), `ping`, `get_config`,
//! `subscribe_entities` (with its compressed diffs), `subscribe_events` (for
//! `homeassistant_started` and whatever [`FakeHa::fire_event`] fires; and every
//! change of state as a `state_changed` event), `subscribe_trigger` (the fake fires `state`,
//! `numeric_state` without a `value_template`, `event`, `tag`, `time` and `time_pattern`
//! triggers by itself, as Home Assistant 2026.12 does, `webhook` and `mqtt` triggers for
//! [`FakeHa::receive_webhook`] and [`FakeHa::receive_mqtt`], and any trigger for
//! [`FakeHa::fire_trigger`]; it can refuse a subscription with
//! [`FakeHa::refuse_next_trigger_subscription`], and does not validate the trigger
//! configuration beyond its being an object or a list and its platform), `unsubscribe_events` and
//! `call_service`. Any other
//! command gets the error `unknown_command`, as from Home Assistant.
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::future::Future;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crabode_client::{Client, ClientOptions, ConnectError, Refusal};
use futures_util::{SinkExt, StreamExt};
use jiff::Timestamp;
use serde_json::{Map, Value, json};
use tokio::io::DuplexStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use crate::clock::Clock;
use crate::entity::{Entity, EntityId, Light};
use crate::features::{Features, HasFeatures};
use crate::runtime::{ConnectFuture, Connector};
use crate::state::{ColorMode, Context, RawState};

mod commands;
mod triggers;

pub use commands::FiredEvent;
use commands::{ConditionSubscription, Selection, TemplateSubscription};

/// The token a new [`FakeHa`] accepts.
const TOKEN: &str = "fake-token";
/// The version a new [`FakeHa`] reports.
const VERSION: &str = "2026.12.0";
/// The user that the token of the fake belongs to: service calls are made in its name.
const USER_ID: &str = "0123456789abcdef0123456789abcdef";
/// The moment the clock of a fake starts at, in microseconds since the Unix epoch.
const CLOCK_START: i64 = 1_797_500_000_000_000;
/// The size of the in-memory pipe of one connection, in bytes.
const PIPE: usize = 64 * 1024;
/// The state of an entity that has no value to show.
const UNAVAILABLE: &str = "unavailable";
/// The attributes that Home Assistant keeps, from its registry, on an entity it has only
/// restored.
const RESTORED_KEEPS: [&str; 5] = [
    "device_class",
    "friendly_name",
    "icon",
    "supported_features",
    "unit_of_measurement",
];

/// A fake Home Assistant. See the [module documentation](self) for an example.
///
/// A `FakeHa` is a handle: cloning it is cheap, and every clone is the same Home
/// Assistant. It starts out running, with no entities, and accepts any number of
/// connections, one after the other or at once.
///
/// The methods that change something return at once; what they send reaches the client a
/// little later. [`settle`](Self::settle) waits for that.
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
/// use crabode::entity::Light;
/// use crabode::service::ServiceCall;
/// use crabode::testing::FakeHa;
/// use serde_json::json;
///
/// const PORCH: Light = Light::new("light.porch");
///
/// let fake = FakeHa::new();
/// fake.set_state(PORCH, "off", json!({}));
/// fake.run_automation(|ha| async move {
///     ha.wait_until(PORCH.off()).await;
///     ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await
/// })
/// .await
/// .expect("the fake accepts it");
/// let calls = fake.take_calls();
/// assert_eq!(calls[0].target, json!({"entity_id": ["light.porch"]}));
/// # }
/// ```
#[derive(Clone)]
pub struct FakeHa {
    inner: Arc<Inner>,
}

struct Inner {
    state: Mutex<State>,
    /// Told whenever something happened that a test may be waiting for.
    activity: watch::Sender<()>,
    /// Whether the fake has stopped answering.
    silent: watch::Sender<bool>,
}

/// What a [`FakeHa::on_call`] handler is.
type Handler = Box<dyn FnMut(&RecordedCall, &mut Batch<'_>) -> CallReply + Send>;

#[expect(clippy::struct_field_names)]
struct State {
    token: String,
    ha_version: String,
    time_zone: String,
    core_state: String,
    refusing: bool,
    entities: BTreeMap<EntityId, Entry>,
    /// What each entity can do (`supported_features`, `supported_color_modes`, …): put into
    /// every state it is given that does not say otherwise.
    capabilities: BTreeMap<EntityId, Map<String, Value>>,
    connections: HashMap<u64, Connection>,
    next_connection: u64,
    attempts: u64,
    rejected_logins: u64,
    clean_closes: u64,
    next_context: u64,
    clock: Clock,
    calls: VecDeque<RecordedCall>,
    scripted: VecDeque<CallReply>,
    handler: Option<Handler>,
    /// Commands that are refused, by type, with the code and the message.
    refused: HashMap<String, (String, String)>,
    /// How many commands of each type have arrived.
    received: HashMap<String, u64>,
    /// How the next `subscribe_trigger` commands are refused: the code and the message.
    trigger_refusals: VecDeque<(String, String)>,
    /// The messages of the step in progress, by connection: sent together when it is done.
    outbox: BTreeMap<u64, Vec<Value>>,
    /// Whether the user of the token is an administrator.
    admin: bool,
    /// The services, by domain, that `get_services` lists.
    services: BTreeMap<String, BTreeSet<String>>,
    /// Whether a call of a service that is not in `services` is refused.
    refuse_unknown_services: bool,
    /// The events that clients fired, oldest first.
    fired: VecDeque<FiredEvent>,
    /// What templates render to, or the error they fail with.
    templates: HashMap<String, Result<Value, String>>,
    /// The assistants each entity was exposed to, or not.
    exposure: BTreeMap<String, BTreeMap<String, bool>>,
    /// The entities of each area.
    areas: BTreeMap<String, BTreeSet<EntityId>>,
    /// The moments a task will wake the fake for its triggers.
    trigger_wakes: BTreeSet<Timestamp>,
}

/// One entity of the fake.
struct Entry {
    /// What Home Assistant reports.
    shown: RawState,
    /// What the entity will show once its integration has loaded, while it is only
    /// restored. See [`FakeHa::mark_restored`].
    shelved: Option<RawState>,
}

/// One connection, from the moment a client asks for it.
struct Connection {
    /// The frames to write, as text.
    outgoing: mpsc::UnboundedSender<String>,
    /// Dropping this ends the connection at once, with whatever was not written yet.
    _alive: oneshot::Sender<()>,
    authenticated: bool,
    /// Whether the client asked for `coalesce_messages`.
    coalesce: bool,
    last_id: u64,
    /// `subscribe_entities` subscriptions, with the entities they get.
    entity_subscriptions: BTreeMap<u64, Selection>,
    /// `subscribe_events` subscriptions, with their event type.
    event_subscriptions: BTreeMap<u64, Option<String>>,
    /// `subscribe_trigger` subscriptions.
    trigger_subscriptions: BTreeMap<u64, TriggerSubscription>,
    /// The triggers of each `subscribe_trigger` subscription that the fake plays itself.
    armed_triggers: BTreeMap<u64, Vec<triggers::Armed>>,
    /// `render_template` subscriptions.
    template_subscriptions: BTreeMap<u64, TemplateSubscription>,
    /// `subscribe_condition` subscriptions.
    condition_subscriptions: BTreeMap<u64, ConditionSubscription>,
}

/// One subscription to triggers (`subscribe_trigger`) that a client made at a [`FakeHa`].
///
/// See [`FakeHa::trigger_subscriptions`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TriggerSubscription {
    /// The trigger configuration as it was sent: one trigger (an object) or a list.
    pub config: Value,
    /// The `variables` that were sent with it, if any.
    pub variables: Option<Value>,
}

impl TriggerSubscription {
    /// Whether this subscription is for `trigger`: its configuration is `trigger`, or a
    /// list that has `trigger` as one of its items. A subscription with a list of two
    /// triggers therefore answers to both.
    #[must_use]
    pub fn includes(&self, trigger: &Value) -> bool {
        match &self.config {
            Value::Array(items) => items.contains(trigger),
            config => config == trigger,
        }
    }
}

/// One service call that arrived at a [`FakeHa`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RecordedCall {
    /// The domain of the service, such as `light`.
    pub domain: String,
    /// The name of the service, such as `turn_on`.
    pub service: String,
    /// The `service_data` as it was sent. `Value::Null` if there was none.
    pub service_data: Value,
    /// The `target` as it was sent. `Value::Null` if there was none.
    pub target: Value,
    /// Whether the caller asked for the response of the service.
    pub return_response: bool,
    /// The context id the fake gave this call, and returned to the caller. States that
    /// the call's [handler](FakeHa::on_call) sets carry it.
    pub context_id: String,
    /// When the call arrived, on Tokio's clock (on the paused clock: the virtual time).
    /// Differences between two calls are exact; tests that compare calls with `==` should
    /// compare the fields they care about.
    pub at: tokio::time::Instant,
}

impl RecordedCall {
    /// Whether this is a call of `domain.service`.
    #[must_use]
    pub fn is(&self, domain: &str, service: &str) -> bool {
        self.domain == domain && self.service == service
    }

    /// The entities the call names, in its target and in its data (`entity_id`, as one id
    /// or a list), each once. Areas, floors, labels and devices are not resolved: the
    /// fake does not know what is in them.
    #[must_use]
    pub fn entity_ids(&self) -> Vec<EntityId> {
        let mut entities = Vec::new();
        for place in [&self.target, &self.service_data] {
            let ids = match place.get("entity_id") {
                Some(Value::String(id)) => vec![id.as_str()],
                Some(Value::Array(ids)) => ids.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            for id in ids {
                if let Ok(entity) = EntityId::parse(id)
                    && !entities.contains(&entity)
                {
                    entities.push(entity);
                }
            }
        }
        entities
    }
}

/// How a [`FakeHa`] answers a service call.
#[derive(Debug, Clone, PartialEq)]
pub enum CallReply {
    /// The call succeeded. If the caller asked for a response, it is `null`.
    Done,
    /// The call succeeded, with this response. As with Home Assistant, the response is
    /// only sent if the caller asked for it (`return_response`).
    Response(Value),
    /// Home Assistant refuses the call, with a code such as `home_assistant_error` or
    /// `service_validation_error`.
    Refused(Refusal),
}

impl CallReply {
    /// A refusal with this code and message.
    #[must_use]
    pub fn refused(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Refused(Refusal::new(code.into(), message))
    }
}

/// Whose doing a change of state is.
#[derive(Clone)]
enum Cause {
    /// Home Assistant itself: every change gets a context of its own.
    Nobody,
    /// A service call: every change carries its context.
    Call(Context),
}

/// Several changes in one step. From [`FakeHa::batch`], and what a
/// [`FakeHa::on_call`] handler changes states through.
///
/// Everything that is changed through one `Batch` reaches each client as **one frame**,
/// in the order it was done. An entity can change more than once in it: a motion sensor
/// that goes on and off again in one frame is a pulse, which the state cache then holds as
/// off without ever having held it as on.
pub struct Batch<'a> {
    state: &'a mut State,
    cause: Cause,
}

impl Batch<'_> {
    /// Like [`FakeHa::set_state`].
    ///
    /// # Panics
    ///
    /// If `attributes` is neither a JSON object nor `null`.
    #[track_caller]
    pub fn set_state(&mut self, entity: impl Entity, state: &str, attributes: Value) -> &mut Self {
        let attributes = attributes_of(attributes);
        let context = self.state.context(&self.cause);
        self.state.write(entity.id(), state, attributes, context);
        self
    }

    /// Like [`FakeHa::update_state`].
    pub fn update_state(&mut self, entity: impl Entity, state: &str) -> &mut Self {
        let entity = entity.id();
        let attributes = match self.state.entities.get(&entity) {
            Some(entry) => entry.shown.attributes.clone(),
            None => Map::new(),
        };
        let context = self.state.context(&self.cause);
        self.state.write(entity, state, attributes, context);
        self
    }

    /// Like [`FakeHa::remove`].
    pub fn remove(&mut self, entity: impl Entity) -> &mut Self {
        self.state.remove(entity.id());
        self
    }

    /// Like [`FakeHa::mark_restored`].
    pub fn mark_restored(&mut self, entity: impl Entity) -> &mut Self {
        self.state.mark_restored(entity.id());
        self
    }

    /// Like [`FakeHa::load`].
    pub fn load(&mut self, entity: impl Entity) -> &mut Self {
        self.state.load(entity.id());
        self
    }

    /// Like [`FakeHa::fire_event`].
    #[expect(clippy::needless_pass_by_value)]
    pub fn fire_event(&mut self, event_type: &str, data: Value) -> &mut Self {
        self.state.fire_event(event_type, &data);
        self
    }

    /// The state of an entity as the fake has it at this point of the batch.
    #[must_use]
    pub fn state(&self, entity: impl Entity) -> Option<RawState> {
        self.state.shown(entity.id())
    }
}

impl fmt::Debug for Batch<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Batch").finish_non_exhaustive()
    }
}

impl Default for FakeHa {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for FakeHa {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.lock();
        f.debug_struct("FakeHa")
            .field("core_state", &state.core_state)
            .field("entities", &state.entities.len())
            .field("connections", &state.connections.len())
            .field("calls", &state.calls.len())
            .finish_non_exhaustive()
    }
}

impl FakeHa {
    /// A Home Assistant that is running, has no entities, and accepts connections.
    #[must_use]
    pub fn new() -> Self {
        let state = State {
            token: TOKEN.to_owned(),
            ha_version: VERSION.to_owned(),
            time_zone: "UTC".to_owned(),
            core_state: "RUNNING".to_owned(),
            refusing: false,
            entities: BTreeMap::new(),
            capabilities: BTreeMap::new(),
            connections: HashMap::new(),
            next_connection: 0,
            attempts: 0,
            rejected_logins: 0,
            clean_closes: 0,
            next_context: 0,
            clock: Clock::simulated(
                Timestamp::from_microsecond(CLOCK_START).unwrap_or(Timestamp::UNIX_EPOCH),
            ),
            calls: VecDeque::new(),
            scripted: VecDeque::new(),
            handler: None,
            refused: HashMap::new(),
            received: HashMap::new(),
            trigger_refusals: VecDeque::new(),
            outbox: BTreeMap::new(),
            admin: true,
            services: BTreeMap::new(),
            refuse_unknown_services: false,
            fired: VecDeque::new(),
            templates: HashMap::new(),
            exposure: BTreeMap::new(),
            areas: BTreeMap::new(),
            trigger_wakes: BTreeSet::new(),
        };
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(state),
                activity: watch::Sender::new(()),
                silent: watch::Sender::new(false),
            }),
        }
    }

    // ---- Connecting ----

    /// The way a [`Runtime`](crate::Runtime) connects to this fake:
    /// `Runtime::builder().connector(fake.connector())`. Every call of the connector is a
    /// new connection.
    ///
    /// The connector presents the token that the fake accepts at the time of this call.
    #[must_use]
    pub fn connector(&self) -> FakeConnector {
        let state = self.lock();
        FakeConnector {
            fake: self.clone(),
            token: state.token.clone(),
            options: ClientOptions::default(),
            clock: state.clock.clone(),
        }
    }

    /// Connects a client to this fake, with the token it accepts: for a test that needs
    /// no runtime.
    ///
    /// # Errors
    ///
    /// If the fake [refuses connections](Self::refuse_connections).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: the connection is made by the fake in memory; a dropped one is dropped with
    /// its half.
    pub async fn connect(&self) -> Result<Client, ConnectError> {
        let token = self.lock().token.clone();
        self.connect_with(&token, ClientOptions::default()).await
    }

    /// Runs `automation` once, in a runtime connected to this fake, and returns what it
    /// returns: the shortest way to try something with a real [`Ha`](crate::Ha) (an example, a quick
    /// test of a helper). Whatever the automation spawned is cancelled when it is done, and the
    /// runtime is shut down.
    ///
    /// For a test of an automation with several steps, with calls to expect and time to move,
    /// use `Scenario` of the test kit (`crabode::testkit`, feature `testing`), or [`Runtime`](crate::Runtime) and the fake
    /// by hand.
    ///
    /// # Panics
    ///
    /// If the fake [refuses connections](Self::refuse_connections) when the returned future is
    /// first polled, if the automation panics, or if the runtime ends before the automation
    /// returned (the token is rejected). A refusal that begins later makes the runtime try
    /// again for ever, and this wait for ever: put the call under [`within`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: dropping the future stops the runtime and the automation.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::entity::Light;
    /// use crabode::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// const PORCH: Light = Light::new("light.porch");
    ///
    /// let fake = FakeHa::new();
    /// fake.set_state(PORCH, "on", json!({"brightness": 128}));
    /// let brightness = fake
    ///     .run_automation(|ha| async move { ha.get(PORCH).value().and_then(|porch| porch.brightness_percent()) })
    ///     .await;
    /// assert_eq!(brightness, Some(50));
    /// # }
    /// ```
    #[expect(clippy::panic)]
    pub async fn run_automation<F, Fut, T>(&self, automation: F) -> T
    where
        F: FnOnce(crate::Ha) -> Fut + Send + 'static,
        Fut: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        assert!(
            !self.step(|state| state.refusing),
            "`run_automation`: the fake refuses connections, so the runtime could never start the automation"
        );
        let (output, answer) = oneshot::channel();
        let once = Mutex::new(Some((automation, output)));
        let runtime = crate::Runtime::builder()
            .connector(self.connector())
            .automation("run_automation", move |ha| {
                let started = once.lock().unwrap_or_else(PoisonError::into_inner).take();
                async move {
                    if let Some((automation, output)) = started {
                        drop(output.send(automation(ha).await));
                    }
                    Ok::<(), crate::runtime::BoxError>(())
                }
            })
            .build()
            .unwrap_or_else(|error| panic!("`run_automation` cannot build a runtime: {error}"));
        let running = runtime.run_until(std::future::pending::<()>());
        tokio::select! {
            output = answer => {
                output.unwrap_or_else(|_| panic!("the automation of `run_automation` panicked"))
            }
            ended = running => panic!("the runtime of `run_automation` ended before the automation did: {ended:?}"),
        }
    }

    /// A new connection to this fake as a byte stream, before anything has been said on
    /// it: for a client of your own ([`Client::connect_over`]), or for a test that wants
    /// to see the frames themselves. The fake waits on the far end for the WebSocket
    /// handshake.
    ///
    /// If the fake [refuses connections](Self::refuse_connections), the far end of the
    /// stream is closed.
    ///
    /// Must be called from within a Tokio runtime.
    #[must_use]
    pub fn open_stream(&self) -> DuplexStream {
        let (client_end, server_end) = tokio::io::duplex(PIPE);
        let accepted = self.step(|state| {
            state.attempts += 1;
            if state.refusing {
                return None;
            }
            let id = state.next_connection;
            state.next_connection += 1;
            let (outgoing, frames) = mpsc::unbounded_channel();
            let (alive, dropped) = oneshot::channel();
            state.connections.insert(
                id,
                Connection {
                    outgoing,
                    _alive: alive,
                    authenticated: false,
                    coalesce: false,
                    last_id: 0,
                    entity_subscriptions: BTreeMap::new(),
                    event_subscriptions: BTreeMap::new(),
                    trigger_subscriptions: BTreeMap::new(),
                    armed_triggers: BTreeMap::new(),
                    template_subscriptions: BTreeMap::new(),
                    condition_subscriptions: BTreeMap::new(),
                },
            );
            Some((id, frames, dropped))
        });
        match accepted {
            Some((id, frames, dropped)) => {
                tokio::spawn(self.clone().serve(id, server_end, frames, dropped));
            }
            // Nobody is there: the client finds the pipe closed.
            None => drop(server_end),
        }
        client_end
    }

    async fn connect_with(
        &self,
        token: &str,
        options: ClientOptions,
    ) -> Result<Client, ConnectError> {
        Client::connect_over_with(self.open_stream(), token, options).await
    }

    /// The token this Home Assistant accepts from now on. A connection that presents
    /// another one gets `auth_invalid`. Connections that are open stay open.
    ///
    /// A new fake accepts the token that its own [`connector`](Self::connector) presents.
    pub fn set_token(&self, token: &str) {
        token.clone_into(&mut self.lock().token);
    }

    /// How many connections are open and authenticated.
    #[must_use]
    pub fn connections(&self) -> usize {
        let state = self.lock();
        state
            .connections
            .values()
            .filter(|connection| connection.authenticated)
            .count()
    }

    /// How many times a client has tried to connect, successfully or not.
    #[must_use]
    pub fn connection_attempts(&self) -> u64 {
        self.lock().attempts
    }

    /// How many connections presented a token that was not accepted.
    #[must_use]
    pub fn rejected_logins(&self) -> u64 {
        self.lock().rejected_logins
    }

    /// How many connections the client closed properly, with a closing handshake.
    #[must_use]
    pub fn clean_closes(&self) -> u64 {
        self.lock().clean_closes
    }

    /// How many commands of this type (`subscribe_entities`, `call_service`, `ping`, …)
    /// have arrived, over every connection.
    #[must_use]
    pub fn received(&self, command_type: &str) -> u64 {
        self.lock().received.get(command_type).copied().unwrap_or(0)
    }

    // ---- States ----

    /// Sets the state of an entity, as an integration would: the state string and *all*
    /// its attributes (a JSON object, or `null` for none). An entity that is not there
    /// yet is added.
    ///
    /// Clients that have subscribed to the states get the difference, as Home Assistant
    /// sends it. As with Home Assistant, setting an entity to the state and the
    /// attributes it has already changes nothing and sends nothing. An entity that was
    /// [only restored](Self::mark_restored) is loaded by this.
    ///
    /// # Panics
    ///
    /// If `attributes` is neither a JSON object nor `null`.
    #[track_caller]
    pub fn set_state(&self, entity: impl Entity, state: &str, attributes: Value) {
        let attributes = attributes_of(attributes);
        self.step(|home| {
            let context = home.context(&Cause::Nobody);
            home.write(entity.id(), state, attributes, context);
        });
    }

    /// Gives an entity its `supported_features`: the attribute is in every state the entity has
    /// from now on, as in Home Assistant, unless a state is given with an attribute of that name.
    /// The state it has now gets it at once.
    ///
    /// Calls of generated services check the features before they are sent, so a test that gives
    /// a cover no `SET_POSITION` sees a call to set its position refused, as the program would
    /// against Home Assistant.
    ///
    /// ```
    /// use crabode::entity::Cover;
    /// use crabode::features::CoverFeatures;
    /// use crabode::testing::FakeHa;
    ///
    /// const GATE: Cover = Cover::new("cover.gate");
    ///
    /// let fake = FakeHa::new();
    /// fake.set_supported_features(GATE, CoverFeatures::OPEN | CoverFeatures::CLOSE);
    /// fake.update_state(GATE, "closed");
    /// fake.set_state(GATE, "open", serde_json::json!({"current_position": 100}));
    /// let state = fake.state(GATE).expect("the cover");
    /// assert_eq!(state.supported_features(), Some(3));
    /// ```
    pub fn set_supported_features<E: HasFeatures>(&self, entity: E, features: E::Features) {
        self.set_capability(entity, "supported_features", Value::from(features.bits()));
    }

    /// Gives a light its `supported_color_modes`, kept like the
    /// [features](Self::set_supported_features).
    pub fn set_supported_color_modes(
        &self,
        light: Light,
        modes: impl IntoIterator<Item = ColorMode>,
    ) {
        let modes: Vec<Value> = modes
            .into_iter()
            .map(|mode| Value::from(mode.as_str()))
            .collect();
        self.set_capability(light, "supported_color_modes", Value::Array(modes));
    }

    /// Gives an entity any attribute that it keeps in every state, like the
    /// [features](Self::set_supported_features): `min_temp`, `options`, `effect_list`, ….
    pub fn set_capability(&self, entity: impl Entity, key: &str, value: Value) {
        self.step(|home| home.set_capability(entity.id(), key, value));
    }

    /// Changes the state string of an entity and keeps its attributes. An entity that is
    /// not there yet is added, without attributes.
    pub fn update_state(&self, entity: impl Entity, state: &str) {
        self.batch(|home| {
            home.update_state(entity, state);
        });
    }

    /// Removes an entity. Nothing happens if there is none.
    pub fn remove(&self, entity: impl Entity) {
        self.step(|home| home.remove(entity.id()));
    }

    /// Makes an entity one that Home Assistant has only restored from its registry: the
    /// state `unavailable` with the attribute `restored: true`, which is what every entity
    /// looks like after a restart until its integration has loaded. The runtime reads it
    /// as [`Reading::NotLoaded`](crate::Reading::NotLoaded).
    ///
    /// The fake remembers the state the entity had, and [`load`](Self::load) or
    /// [`finish_startup`](Self::finish_startup) brings it back. An entity that is not
    /// there yet is added as restored, with nothing to bring back: it stays restored
    /// until [`set_state`](Self::set_state) gives it a state.
    pub fn mark_restored(&self, entity: impl Entity) {
        self.step(|home| home.mark_restored(entity.id()));
    }

    /// The integration of an entity that was [only restored](Self::mark_restored) has
    /// loaded: the entity has the state again that it had before. Nothing happens to any
    /// other entity.
    pub fn load(&self, entity: impl Entity) {
        self.step(|home| home.load(entity.id()));
    }

    /// Makes several changes in one step, which reaches each client as one frame. See
    /// [`Batch`].
    ///
    /// The closure must not use this `FakeHa`, only the `Batch` it is given: the fake is
    /// locked while it runs.
    ///
    /// ```
    /// use crabode::entity::BinarySensor;
    /// use crabode::testing::FakeHa;
    ///
    /// const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
    ///
    /// let fake = FakeHa::new();
    /// fake.update_state(PORCH_MOTION, "off");
    /// // A pulse: on and off again before anyone could look.
    /// fake.batch(|home| {
    ///     home.update_state(PORCH_MOTION, "on");
    ///     home.update_state(PORCH_MOTION, "off");
    /// });
    /// assert_eq!(fake.state(PORCH_MOTION).expect("the sensor").state, "off");
    /// ```
    pub fn batch<T>(&self, changes: impl FnOnce(&mut Batch<'_>) -> T) -> T {
        self.step(|state| {
            changes(&mut Batch {
                state,
                cause: Cause::Nobody,
            })
        })
    }

    /// The state of an entity as this Home Assistant has it, which is what a client's
    /// cache should arrive at. `None` if there is no such entity.
    #[must_use]
    pub fn state(&self, entity: impl Entity) -> Option<RawState> {
        self.lock().shown(entity.id())
    }

    /// The state of every entity as this Home Assistant has it.
    #[must_use]
    pub fn states(&self) -> BTreeMap<EntityId, RawState> {
        let state = self.lock();
        state
            .entities
            .iter()
            .map(|(entity, entry)| (*entity, entry.shown.clone()))
            .collect()
    }

    /// Sends `event` as it is to every client that has subscribed to the states, as an
    /// event of `subscribe_entities`. The states of the fake do not change. This is for
    /// sending what Home Assistant would not: an event that cannot be applied.
    #[expect(clippy::needless_pass_by_value)]
    pub fn send_entities_event(&self, event: Value) {
        self.step(|state| {
            let subscriptions: Vec<(u64, u64)> = state
                .connections
                .iter()
                .flat_map(|(connection, entry)| {
                    entry
                        .entity_subscriptions
                        .keys()
                        .map(|subscription| (*connection, *subscription))
                })
                .collect();
            for (connection, subscription) in subscriptions {
                state.send(connection, event_message(subscription, &event));
            }
        });
    }

    // ---- Events and the core ----

    /// Fires an event: clients that subscribed to `event_type`, or to every event, with
    /// `subscribe_events` get it, with `data` as its data.
    #[expect(clippy::needless_pass_by_value)]
    pub fn fire_event(&self, event_type: &str, data: Value) {
        self.step(|state| state.fire_event(event_type, &data));
    }

    /// The clock of this fake: the one it stamps its states with (`last_changed`), and the
    /// one a runtime connected through [`connector`](Self::connector) gives its automations
    /// ([`Ha::now`](crate::Ha::now)). It follows Tokio's clock, so on the paused clock it
    /// moves only when that does.
    #[must_use]
    pub fn clock(&self) -> Clock {
        self.lock().clock.clone()
    }

    /// The time the fake's clock reads now.
    #[must_use]
    pub fn now(&self) -> Timestamp {
        self.clock().now()
    }

    /// Sets the date and time of the fake's clock: it reads `time` now and moves with
    /// Tokio's clock from there. A new fake starts in 2026, at an arbitrary moment.
    ///
    /// Call it before the fake is used, so that no state is stamped with the earlier time;
    /// states that were stamped before keep their stamps. A wait that is in progress has
    /// looked at the old time and notices the new one when it next looks (within a minute,
    /// on the clock of the fake).
    ///
    /// To state the time as a local time, see [`set_local_time`](Self::set_local_time).
    ///
    /// The `time` and `time_pattern` triggers fire next at their first moment after `time`;
    /// the moments between are skipped.
    pub fn set_time(&self, time: Timestamp) {
        self.clock().set(time);
        self.step(State::reschedule_times);
    }

    /// Like [`set_time`](Self::set_time), with a date and time on the clocks of the
    /// time zone of the fake ([`set_time_zone`](Self::set_time_zone), `UTC` for a new
    /// fake): set the time zone first. A local time that happens twice is the first of
    /// them; one that does not exist is the one that far after the jump.
    ///
    /// # Panics
    ///
    /// If the time zone of the fake is not in the time zone database, or the time is out
    /// of range.
    #[expect(clippy::expect_used)]
    pub fn set_local_time(&self, time: jiff::civil::DateTime) {
        let zone = jiff::tz::TimeZone::get(&self.lock().time_zone)
            .expect("the time zone of the fake is in the time zone database");
        let zoned = time
            .to_zoned_datetime(zone)
            .expect("the time is in the range of timestamps");
        self.set_time(zoned.timestamp());
    }

    /// The time zone that `get_config` reports, by its name in the time zone database
    /// (`Europe/Berlin`). A new fake says `UTC`.
    ///
    /// # Panics
    ///
    /// If `time_zone` is not in the time zone database: the test would fail later, in
    /// [`set_local_time`](Self::set_local_time), with no word of which name was wrong. To
    /// play a Home Assistant that reports a name this machine does not know, see
    /// [`set_time_zone_unchecked`](Self::set_time_zone_unchecked).
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode::jiff::civil::date;
    /// use crabode::testing::FakeHa;
    ///
    /// let fake = FakeHa::new();
    /// fake.set_time_zone("Europe/Berlin");
    /// fake.set_local_time(date(2026, 3, 28).at(18, 0, 0, 0));
    /// ```
    ///
    /// A name that is not in the database fails at once, and says which:
    ///
    /// ```should_panic
    /// use crabode::testing::FakeHa;
    ///
    /// FakeHa::new().set_time_zone("Europe/Berlni");
    /// ```
    #[track_caller]
    #[expect(clippy::panic)]
    pub fn set_time_zone(&self, time_zone: &str) {
        if let Err(error) = jiff::tz::TimeZone::get(time_zone) {
            panic!("`{time_zone}` is not a time zone of the time zone database: {error}");
        }
        self.step(|state| {
            time_zone.clone_into(&mut state.time_zone);
            state.reschedule_times();
        });
    }

    /// Like [`set_time_zone`](Self::set_time_zone), without the check: `get_config` reports
    /// `time_zone` whatever it is, to test that a program copes with a name it does not know
    /// (the runtime then uses UTC and logs one warning). A later
    /// [`set_local_time`](Self::set_local_time) panics for such a name.
    pub fn set_time_zone_unchecked(&self, time_zone: &str) {
        self.step(|state| {
            time_zone.clone_into(&mut state.time_zone);
            state.reschedule_times();
        });
    }

    /// The version this Home Assistant reports to connections made from now on.
    pub fn set_ha_version(&self, version: &str) {
        version.clone_into(&mut self.lock().ha_version);
    }

    /// The `state` that `get_config` reports (`RUNNING`, `NOT_RUNNING`, `STARTING`,
    /// `STOPPING`, …), and nothing else: no event is fired. See [`restart`](Self::restart)
    /// and [`finish_startup`](Self::finish_startup) for the usual way.
    pub fn set_core_state(&self, state: &str) {
        state.clone_into(&mut self.lock().core_state);
    }

    /// Home Assistant restarts: every connection is dropped, and from now on it is
    /// starting (`get_config` says `NOT_RUNNING`) until
    /// [`finish_startup`](Self::finish_startup) is called.
    ///
    /// The entities keep their states. Use [`mark_restored`](Self::mark_restored) for the
    /// ones whose integration is to be still loading.
    pub fn restart(&self) {
        self.step(|state| {
            state.connections.clear();
            state.outbox.clear();
            "NOT_RUNNING".clone_into(&mut state.core_state);
        });
    }

    /// Home Assistant has finished starting: every entity that was
    /// [only restored](Self::mark_restored) and has a state to bring back is loaded,
    /// `get_config` says `RUNNING`, and the event `homeassistant_started` is fired.
    pub fn finish_startup(&self) {
        self.step(|state| {
            let restored: Vec<EntityId> = state
                .entities
                .iter()
                .filter(|(_, entry)| entry.shelved.is_some())
                .map(|(entity, _)| *entity)
                .collect();
            for entity in restored {
                state.load(entity);
            }
            "RUNNING".clone_into(&mut state.core_state);
            state.fire_event("homeassistant_started", &json!({}));
        });
    }

    // ---- Service calls ----

    /// Every service call that has arrived and was not taken yet, oldest first.
    #[must_use]
    pub fn calls(&self) -> Vec<RecordedCall> {
        self.lock().calls.iter().cloned().collect()
    }

    /// Takes every service call that has arrived: the next look sees only later ones.
    pub fn take_calls(&self) -> Vec<RecordedCall> {
        self.lock().calls.drain(..).collect()
    }

    /// Takes the oldest service call that was not taken yet, waiting for one to arrive
    /// if there is none.
    ///
    /// On the paused clock this skips ahead to the moment of the call. If no call ever
    /// comes it waits for ever: run tests under `tokio::time::timeout`.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: a call is taken only when the future returns it, so a dropped one leaves the
    /// call for the next look.
    pub async fn next_call(&self) -> RecordedCall {
        self.wait_for(|state| state.calls.pop_front()).await
    }

    /// [`next_call`](Self::next_call), which has to be a call of `domain.service`.
    ///
    /// # Panics
    ///
    /// If the next call is of another service.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: a call is taken only when the future returns it, so a dropped one leaves the
    /// call for the next look.
    pub async fn expect_call(&self, domain: &str, service: &str) -> RecordedCall {
        let call = self.next_call().await;
        assert!(
            call.is(domain, service),
            "expected a call of {domain}.{service}, got {}.{}: {call:?}",
            call.domain,
            call.service,
        );
        call
    }

    /// Decides how the next service call is answered, whichever it is. Called more than
    /// once, the replies are used in order, one per call. A call that is answered this
    /// way is recorded, and does not reach the [`on_call`](Self::on_call) handler.
    pub fn reply_to_next_call(&self, reply: CallReply) {
        self.lock().scripted.push_back(reply);
    }

    /// The next service call is refused with this error code and message. See
    /// [`reply_to_next_call`](Self::reply_to_next_call).
    pub fn refuse_next_call(&self, code: &str, message: &str) {
        self.reply_to_next_call(CallReply::refused(code, message));
    }

    /// The next service call succeeds with this response. See
    /// [`reply_to_next_call`](Self::reply_to_next_call).
    pub fn respond_to_next_call(&self, response: Value) {
        self.reply_to_next_call(CallReply::Response(response));
    }

    /// Installs what the fake home does about a service call: `handler` is called for
    /// every call, can change states through the [`Batch`] it is given, and decides the
    /// reply. Without a handler every call succeeds and changes nothing.
    ///
    /// The states it sets carry the context of the call (its
    /// [`context_id`](RecordedCall::context_id), and the user of the token), so the
    /// caller can tell them from changes that someone else made. They reach the caller
    /// in the same frame as the result of the call, before it.
    ///
    /// The handler must not use this `FakeHa`, only the `Batch`: the fake is locked
    /// while it runs. It should not panic either: check what was called in the test,
    /// with [`calls`](Self::calls).
    ///
    /// ```
    /// use crabode::testing::{CallReply, FakeHa};
    ///
    /// let fake = FakeHa::new();
    /// fake.on_call(|call, home| {
    ///     if call.is("light", "turn_on") {
    ///         for light in call.entity_ids() {
    ///             home.update_state(light, "on");
    ///         }
    ///     }
    ///     CallReply::Done
    /// });
    /// ```
    pub fn on_call(
        &self,
        handler: impl FnMut(&RecordedCall, &mut Batch<'_>) -> CallReply + Send + 'static,
    ) {
        self.lock().handler = Some(Box::new(handler));
    }

    // ---- Triggers ----

    /// The trigger subscriptions that are open now, in no particular order: what
    /// automations subscribed to with `subscribe_trigger` (see
    /// [`Ha::triggers`](crate::Ha::triggers)) and have not dropped. A connection that ended
    /// takes its subscriptions with it.
    #[must_use]
    pub fn trigger_subscriptions(&self) -> Vec<TriggerSubscription> {
        let state = self.lock();
        state
            .connections
            .values()
            .flat_map(|connection| connection.trigger_subscriptions.values().cloned())
            .collect()
    }

    /// Fires `trigger` at the trigger subscriptions for `config` (see
    /// [`TriggerSubscription::includes`]): each gets a firing whose variables are
    /// `{"trigger": trigger}`, as from Home Assistant. Returns how many subscriptions it
    /// went to.
    ///
    /// `trigger` is what Home Assistant calls the `trigger` variable, for example
    /// `{"platform": "device", "entity_id": "media_player.tv", "description": "..."}`.
    /// There is no context; [`fire_trigger_with`](Self::fire_trigger_with) gives one.
    #[must_use = "0 means nobody was subscribed, and the test fires at nothing: check it"]
    pub fn fire_trigger(&self, config: &impl serde::Serialize, trigger: Value) -> usize {
        let config = serde_json::to_value(config).unwrap_or(Value::Null);
        self.fire_trigger_with(|subscription| subscription.includes(&config), trigger, None)
    }

    /// A request with this JSON body arrives at the webhook `webhook_id`, by `POST`: the
    /// subscribed `webhook` triggers for it fire, as Home Assistant fires them. Returns how many
    /// fired.
    ///
    /// The fake plays `state`, `numeric_state` (without a `value_template`), `event`, `tag`,
    /// `time` and `time_pattern` triggers by itself, when a state changes, an event is fired or
    /// the clock comes to their time; a webhook and an MQTT message
    /// ([`receive_mqtt`](Self::receive_mqtt)) come from outside, and a test sends them. Any
    /// other trigger fires only by [`fire_trigger`](Self::fire_trigger).
    #[must_use = "0 means no trigger was for this webhook, and the test fires at nothing: check it"]
    pub fn receive_webhook(&self, webhook_id: &str, body: &Value) -> usize {
        self.step(|state| state.receive_webhook(webhook_id, "POST", body))
    }

    /// A message arrives on Home Assistant's MQTT broker: the subscribed `mqtt` triggers whose
    /// topic matches and whose `payload`, if they have one, is this payload fire. A trigger with
    /// a `value_template` and a `payload` never fires here: the fake renders no templates.
    /// Returns how many fired. See [`receive_webhook`](Self::receive_webhook).
    #[must_use = "0 means no trigger was for this message, and the test fires at nothing: check it"]
    pub fn receive_mqtt(&self, topic: &str, payload: &str) -> usize {
        self.step(|state| state.receive_mqtt(topic, payload))
    }

    /// Fires `trigger` at every trigger subscription, whatever it is for. Returns how many
    /// there were.
    #[must_use = "0 means nobody was subscribed, and the test fires at nothing: check it"]
    pub fn fire_trigger_at_all(&self, trigger: Value) -> usize {
        self.fire_trigger_with(|_| true, trigger, None)
    }

    /// Fires `trigger` at the trigger subscriptions that `chosen` picks, with a context if
    /// one is given (without one, Home Assistant's message has `"context": null`).
    /// Returns how many subscriptions it went to.
    #[must_use = "0 means nobody was subscribed, and the test fires at nothing: check it"]
    #[expect(clippy::needless_pass_by_value)]
    pub fn fire_trigger_with(
        &self,
        chosen: impl Fn(&TriggerSubscription) -> bool,
        trigger: Value,
        context: Option<Context>,
    ) -> usize {
        self.step(|state| state.fire_trigger(chosen, &trigger, context.as_ref()))
    }

    /// Refuses the next `subscribe_trigger` command with this error code and message, as
    /// Home Assistant does when the token is not an administrator's (`unauthorized`,
    /// `Unauthorized`) or the trigger does not validate (`invalid_format`, with what is
    /// wrong). Only the next one: the one after is accepted again. Calling it twice
    /// refuses the next two.
    pub fn refuse_next_trigger_subscription(&self, code: &str, message: &str) {
        self.lock()
            .trigger_refusals
            .push_back((code.to_owned(), message.to_owned()));
    }

    // ---- Things going wrong ----

    /// Drops every connection at once, without a closing handshake, as when the network
    /// goes away. What was not sent yet is lost. New connections are accepted.
    pub fn drop_connection(&self) {
        self.step(|state| {
            state.connections.clear();
            state.outbox.clear();
        });
    }

    /// Whether to refuse new connections, as when nothing listens on the port.
    /// Connections that are open stay open.
    pub fn refuse_connections(&self, refuse: bool) {
        self.lock().refusing = refuse;
    }

    /// Stops answering: connections stay open and silent, and a new connection gets no
    /// answer to its handshake. This is a Home Assistant that hangs. A client with a
    /// heartbeat gives up on it when its `pong_timeout` has passed
    /// ([`CloseReason::HeartbeatTimeout`](crabode_client::CloseReason::HeartbeatTimeout)).
    ///
    /// What arrives in the meantime is answered after
    /// [`resume_answering`](Self::resume_answering).
    pub fn stop_answering(&self) {
        self.inner.silent.send_replace(true);
    }

    /// Answers again. See [`stop_answering`](Self::stop_answering).
    pub fn resume_answering(&self) {
        self.inner.silent.send_replace(false);
    }

    /// Refuses every command of this type (`subscribe_entities`, `get_config`,
    /// `subscribe_events`, …) with this error code and message, from now on.
    pub fn refuse_command(&self, command_type: &str, code: &str, message: &str) {
        self.lock().refused.insert(
            command_type.to_owned(),
            (code.to_owned(), message.to_owned()),
        );
    }

    /// Answers commands of this type again. See [`refuse_command`](Self::refuse_command).
    pub fn accept_command(&self, command_type: &str) {
        self.lock().refused.remove(command_type);
    }

    // ---- Waiting ----

    /// Lets everything that can happen without time passing happen. Use it before asserting
    /// that something did *not* happen.
    ///
    /// **The guarantee, the same for `FakeHa::settle`, `FakeBroker::settle` and
    /// `Run::settle`:** when it returns, the paused clock has moved by exactly 1 ms; every
    /// task of the runtime that was ready has run until it waits (the clock only moves when
    /// all of them do); and the tasks that the end of that millisecond woke (a timer that
    /// ends exactly then, a reaction to a message just delivered) have had eight turns of the
    /// scheduler, which covers a chain of up to eight hand-overs between tasks. It promises
    /// nothing for a task that waits on something outside the runtime (a thread, the real
    /// clock), and nothing for a wait that is itself on a timer: sleep past that first.
    ///
    /// It needs Tokio's paused clock on the current-thread runtime. On any other clock it is
    /// only a sleep and a few yields.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits, and dropping it changes nothing.
    pub async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(1)).await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    /// Waits until a client has subscribed to the states and has been sent its
    /// snapshot: until a runtime that connects to this fake has all it needs to start
    /// its automations. Works on any clock.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits, and dropping it changes nothing.
    pub async fn wait_until_subscribed(&self) {
        self.wait_for(|state| {
            state
                .connections
                .values()
                .any(|connection| !connection.entity_subscriptions.is_empty())
                .then_some(())
        })
        .await;
    }

    /// Waits until a client has subscribed to triggers (`subscribe_trigger`): until an
    /// automation that calls [`Ha::triggers`](crate::Ha::triggers) has been accepted, so
    /// that a [`fire_trigger`](Self::fire_trigger) reaches it. Works on any clock.
    ///
    /// Returns at once if a subscription is open already, so after a reconnect (which ends
    /// the old subscriptions) it waits for the new one.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits, and dropping it changes nothing.
    pub async fn wait_until_subscribed_to_triggers(&self) {
        self.wait_until_trigger_subscriptions(1).await;
    }

    /// Waits until at least `count` trigger subscriptions are open at the same time.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits, and dropping it changes nothing.
    pub async fn wait_until_trigger_subscriptions(&self, count: usize) {
        self.wait_for(|state| {
            let open: usize = state
                .connections
                .values()
                .map(|connection| connection.trigger_subscriptions.len())
                .sum();
            (open >= count).then_some(())
        })
        .await;
    }

    /// Waits until `check` finds something, looking again whenever anything happened.
    async fn wait_for<T>(&self, mut check: impl FnMut(&mut State) -> Option<T>) -> T {
        // Subscribed before the first look: what happens after the look is not missed.
        let mut activity = self.inner.activity.subscribe();
        loop {
            let found = check(&mut self.lock());
            if let Some(found) = found {
                return found;
            }
            // The sender is in `self`: this cannot fail.
            let _ = activity.changed().await;
        }
    }

    // ---- Inside ----

    fn lock(&self) -> MutexGuard<'_, State> {
        // A handler that panicked must not take the fake away from the test.
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Does one step under the lock, sends what it produced (one frame per connection),
    /// and wakes whoever waits for something to happen.
    fn step<T>(&self, step: impl FnOnce(&mut State) -> T) -> T {
        let done = {
            let mut state = self.lock();
            let done = step(&mut state);
            state.flush();
            self.wake_for_triggers(&mut state);
            done
        };
        self.inner.activity.send_replace(());
        done
    }

    /// Makes sure a task wakes the fake when the next time-bound trigger is due: a time, a
    /// pattern, or the end of a `for`. Without a Tokio runtime nothing wakes it.
    fn wake_for_triggers(&self, state: &mut State) {
        let Some(due) = state.next_trigger_due() else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if !state.trigger_wakes.insert(due) {
            return;
        }
        let wait = Duration::try_from(state.clock.now().duration_until(due)).unwrap_or_default();
        let fake = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep(wait).await;
            fake.step(|state| {
                state.trigger_wakes.remove(&due);
                state.fire_due_triggers();
            });
        });
    }

    /// The task of one connection, until it ends one way or another.
    async fn serve(
        self,
        id: u64,
        stream: DuplexStream,
        mut frames: mpsc::UnboundedReceiver<String>,
        dropped: oneshot::Receiver<()>,
    ) {
        tokio::select! {
            biased;
            // The connection was taken off the list: drop the socket as it is.
            _ = dropped => {}
            () = self.session(id, stream, &mut frames) => {}
        }
        self.step(|state| {
            state.connections.remove(&id);
        });
    }

    /// Plays Home Assistant on one connection.
    async fn session(
        &self,
        id: u64,
        stream: DuplexStream,
        frames: &mut mpsc::UnboundedReceiver<String>,
    ) {
        let mut silent = self.inner.silent.subscribe();
        until_answering(&mut silent).await;
        let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
            return;
        };
        let version = self.lock().ha_version.clone();
        let hello = json!({"type": "auth_required", "ha_version": version});
        if send(&mut ws, &hello).await.is_err() {
            return;
        }
        let Some(auth) = receive(&mut ws).await else {
            return;
        };
        until_answering(&mut silent).await;
        let accepted = self.step(|state| {
            let accepted = auth.get("type").and_then(Value::as_str) == Some("auth")
                && auth.get("access_token").and_then(Value::as_str) == Some(state.token.as_str());
            if !accepted {
                state.rejected_logins += 1;
            } else if let Some(connection) = state.connections.get_mut(&id) {
                connection.authenticated = true;
            }
            accepted
        });
        if !accepted {
            let invalid = json!({
                "type": "auth_invalid",
                "message": "Invalid access token or password",
            });
            let _ = send(&mut ws, &invalid).await;
            let _ = ws.close(None).await;
            return;
        }
        let welcome = json!({"type": "auth_ok", "ha_version": version});
        if send(&mut ws, &welcome).await.is_err() {
            return;
        }

        loop {
            if *silent.borrow_and_update() {
                if silent.changed().await.is_err() {
                    return;
                }
                continue;
            }
            tokio::select! {
                // What the client said comes before what the fake says in turn: a client
                // that has sent its closing handshake and gone must be seen to have closed
                // properly, not as a connection that broke when the fake wrote to it.
                biased;
                changed = silent.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                message = ws.next() => match message {
                    Some(Ok(Message::Text(text))) => {
                        let go_on = self.step(|state| state.on_text(id, text.as_str()));
                        if !go_on {
                            return;
                        }
                    }
                    Some(Ok(Message::Close(_))) => {
                        self.lock().clean_closes += 1;
                        // Reading on sends the answer to the closing handshake.
                        while let Some(Ok(_)) = ws.next().await {}
                        return;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => return,
                },
                frame = frames.recv() => {
                    let Some(frame) = frame else {
                        return;
                    };
                    if ws.send(Message::text(frame)).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

/// Waits while the fake does not answer.
async fn until_answering(silent: &mut watch::Receiver<bool>) {
    // The sender is in the `FakeHa` that the caller holds: this cannot fail.
    let _ = silent.wait_for(|silent| !silent).await;
}

async fn send(
    ws: &mut WebSocketStream<DuplexStream>,
    message: &Value,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    ws.send(Message::text(message.to_string())).await
}

/// The next text message as JSON. `None` if the connection ended or it is not JSON.
async fn receive(ws: &mut WebSocketStream<DuplexStream>) -> Option<Value> {
    loop {
        match ws.next().await? {
            Ok(Message::Text(text)) => return serde_json::from_str(text.as_str()).ok(),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// The attributes given to `set_state`, as a map.
#[track_caller]
#[expect(clippy::panic)]
fn attributes_of(attributes: Value) -> Map<String, Value> {
    match attributes {
        Value::Object(attributes) => attributes,
        Value::Null => Map::new(),
        other => panic!("the attributes of a state are a JSON object or null, not `{other}`"),
    }
}

fn result_message(id: u64, result: &Value) -> Value {
    json!({"id": id, "type": "result", "success": true, "result": result})
}

fn refusal_message(id: u64, refusal: &Refusal) -> Value {
    json!({
        "id": id,
        "type": "result",
        "success": false,
        "error": refusal.to_json(),
    })
}

fn error_message(id: u64, code: &str, message: &str) -> Value {
    json!({
        "id": id,
        "type": "result",
        "success": false,
        "error": {"code": code, "message": message},
    })
}

fn event_message(subscription: u64, event: &Value) -> Value {
    json!({"id": subscription, "type": "event", "event": event})
}

/// A point in time as Home Assistant writes it in a compressed state: seconds since the
/// Unix epoch, as a float.
fn seconds(time: Timestamp) -> Value {
    // Exact: a count of microseconds of this size fits the 53 bits of a float.
    #[expect(clippy::cast_precision_loss)]
    let micros = time.as_microsecond() as f64;
    json!(micros / 1e6)
}

/// A point in time as Home Assistant writes it in an event: ISO 8601 in UTC, with
/// microseconds unless there are none.
fn iso_time(time: Timestamp) -> String {
    let civil = jiff::tz::TimeZone::UTC.to_datetime(time);
    let seconds = civil.strftime("%Y-%m-%dT%H:%M:%S");
    let micros = time.subsec_microsecond();
    if micros == 0 {
        format!("{seconds}+00:00")
    } else {
        format!("{seconds}.{micros:06}+00:00")
    }
}

/// A state as a `state_changed` event carries it.
fn full_state(entity: EntityId, state: &RawState) -> Value {
    json!({
        "entity_id": entity.as_str(),
        "state": state.state,
        "attributes": state.attributes,
        "last_changed": iso_time(state.last_changed),
        "last_reported": iso_time(state.last_updated),
        "last_updated": iso_time(state.last_updated),
        "context": context_object(&state.context),
    })
}

fn context_object(context: &Context) -> Value {
    json!({
        "id": context.id,
        "parent_id": context.parent_id,
        "user_id": context.user_id,
    })
}

/// A state as `subscribe_entities` sends an added one.
fn compressed(state: &RawState) -> Value {
    let mut compressed = Map::new();
    compressed.insert("s".to_owned(), json!(state.state));
    compressed.insert("a".to_owned(), Value::Object(state.attributes.clone()));
    // The id alone, when that is all there is to the context.
    let context = if state.context.parent_id.is_none() && state.context.user_id.is_none() {
        json!(state.context.id)
    } else {
        context_object(&state.context)
    };
    compressed.insert("c".to_owned(), context);
    compressed.insert("lc".to_owned(), seconds(state.last_changed));
    if state.last_updated != state.last_changed {
        compressed.insert("lu".to_owned(), seconds(state.last_updated));
    }
    Value::Object(compressed)
}

/// The difference between two states of one entity as `subscribe_entities` sends it:
/// `{"+": what was added or changed, "-": {"a": [the attributes that are gone]}}`.
fn difference(old: &RawState, new: &RawState) -> Value {
    let mut additions = Map::new();
    if old.state != new.state {
        additions.insert("s".to_owned(), json!(new.state));
    }
    if old.last_changed != new.last_changed {
        additions.insert("lc".to_owned(), seconds(new.last_changed));
    } else if old.last_updated != new.last_updated {
        additions.insert("lu".to_owned(), seconds(new.last_updated));
    }

    let mut context = Map::new();
    if old.context.parent_id != new.context.parent_id {
        context.insert("parent_id".to_owned(), json!(new.context.parent_id));
    }
    if old.context.user_id != new.context.user_id {
        context.insert("user_id".to_owned(), json!(new.context.user_id));
    }
    if old.context.id != new.context.id {
        if context.is_empty() {
            additions.insert("c".to_owned(), json!(new.context.id));
        } else {
            context.insert("id".to_owned(), json!(new.context.id));
        }
    }
    if !context.is_empty() {
        additions.insert("c".to_owned(), Value::Object(context));
    }

    let changed: Map<String, Value> = new
        .attributes
        .iter()
        .filter(|(key, value)| old.attributes.get(*key) != Some(value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if !changed.is_empty() {
        additions.insert("a".to_owned(), Value::Object(changed));
    }
    let gone: Vec<&String> = old
        .attributes
        .keys()
        .filter(|key| !new.attributes.contains_key(*key))
        .collect();

    let mut difference = Map::new();
    difference.insert("+".to_owned(), Value::Object(additions));
    if !gone.is_empty() {
        difference.insert("-".to_owned(), json!({"a": gone}));
    }
    Value::Object(difference)
}

impl State {
    // ---- Sending ----

    /// Queues a message for a connection. It goes out when the step is done.
    fn send(&mut self, connection: u64, message: Value) {
        self.outbox.entry(connection).or_default().push(message);
    }

    /// Sends what the step produced: to each connection one frame, if it takes them
    /// coalesced, as Home Assistant sends what it produced in one go.
    fn flush(&mut self) {
        for (id, mut messages) in std::mem::take(&mut self.outbox) {
            let Some(connection) = self.connections.get(&id) else {
                continue;
            };
            let frames = if connection.coalesce && messages.len() > 1 {
                vec![Value::Array(messages)]
            } else {
                std::mem::take(&mut messages)
            };
            for frame in frames {
                // The task of the connection may have ended already.
                let _ = connection.outgoing.send(frame.to_string());
            }
        }
    }

    /// Tells the subscribers about a change of one entity: every `subscribe_entities`
    /// subscription that includes it gets `event`, and every subscription to `state_changed`
    /// events gets one, each connection in the order of its subscriptions.
    fn tell_entity_subscribers(
        &mut self,
        entity: EntityId,
        event: &Value,
        old: Option<&RawState>,
        new: Option<&RawState>,
    ) {
        let context = new.or(old).map(|state| state.context.clone());
        let changed = context.map(|context| {
            json!({
                "event_type": "state_changed",
                "data": {
                    "entity_id": entity.as_str(),
                    "old_state": old.map(|state| full_state(entity, state)),
                    "new_state": new.map(|state| full_state(entity, state)),
                },
                "origin": "LOCAL",
                "time_fired": iso_time(self.clock.now()),
                "context": context_object(&context),
            })
        });
        let mut messages = Vec::new();
        for (id, connection) in &self.connections {
            for (subscription, selection) in &connection.entity_subscriptions {
                if selection.includes(entity.as_str()) {
                    messages.push((*id, *subscription, event_message(*subscription, event)));
                }
            }
            if let Some(changed) = &changed {
                for (subscription, only) in &connection.event_subscriptions {
                    if only.as_deref().is_none_or(|only| only == "state_changed") {
                        messages.push((*id, *subscription, event_message(*subscription, changed)));
                    }
                }
            }
        }
        messages.sort_by_key(|(connection, subscription, _)| (*connection, *subscription));
        for (connection, _, message) in messages {
            self.send(connection, message);
        }
    }

    // ---- States ----

    fn shown(&self, entity: EntityId) -> Option<RawState> {
        self.entities.get(&entity).map(|entry| entry.shown.clone())
    }

    fn new_context_id(&mut self) -> String {
        self.next_context += 1;
        // The length and the look of the ULIDs that Home Assistant uses.
        format!("01FAKE{:020}", self.next_context)
    }

    /// The context of a change of state with this cause.
    fn context(&mut self, cause: &Cause) -> Context {
        match cause {
            Cause::Nobody => Context::new(self.new_context_id()),
            Cause::Call(context) => context.clone(),
        }
    }

    /// Writes a state, as an integration does, and tells the subscribers.
    fn write(
        &mut self,
        entity: EntityId,
        state: &str,
        mut attributes: Map<String, Value>,
        context: Context,
    ) {
        if let Some(capabilities) = self.capabilities.get(&entity) {
            for (key, value) in capabilities {
                attributes
                    .entry(key.clone())
                    .or_insert_with(|| value.clone());
            }
        }
        let now = self.clock.now();
        match self.entities.get_mut(&entity) {
            None => {
                let new = RawState {
                    state: state.to_owned(),
                    attributes,
                    last_changed: now,
                    last_updated: now,
                    context,
                };
                let event = json!({"a": {entity.as_str(): compressed(&new)}});
                self.tell_entity_subscribers(entity, &event, None, Some(&new));
                self.entities.insert(
                    entity,
                    Entry {
                        shown: new.clone(),
                        shelved: None,
                    },
                );
                self.tell_triggers_of_change(entity, None, Some(&new));
            }
            Some(entry) => {
                // Whatever was waiting to be loaded is overtaken by this.
                entry.shelved = None;
                let old = &entry.shown;
                if old.state == state && old.attributes == attributes {
                    // Home Assistant does not report a state that says nothing new.
                    return;
                }
                let new = RawState {
                    last_changed: if old.state == state {
                        old.last_changed
                    } else {
                        now
                    },
                    state: state.to_owned(),
                    attributes,
                    last_updated: now,
                    context,
                };
                let event = json!({"c": {entity.as_str(): difference(old, &new)}});
                let old = std::mem::replace(&mut entry.shown, new.clone());
                self.tell_entity_subscribers(entity, &event, Some(&old), Some(&new));
                self.tell_triggers_of_change(entity, Some(&old), Some(&new));
            }
        }
        self.tell_condition_subscribers();
    }

    /// Gives an entity a capability, and its current state with it.
    fn set_capability(&mut self, entity: EntityId, key: &str, value: Value) {
        self.capabilities
            .entry(entity)
            .or_default()
            .insert(key.to_owned(), value.clone());
        if let Some(entry) = self.entities.get(&entity) {
            let (state, mut attributes) =
                (entry.shown.state.clone(), entry.shown.attributes.clone());
            let shelved = entry.shelved.clone();
            attributes.insert(key.to_owned(), value);
            let context = self.context(&Cause::Nobody);
            self.write(entity, &state, attributes, context);
            if let Some(entry) = self.entities.get_mut(&entity) {
                entry.shelved = shelved;
            }
        }
    }

    fn remove(&mut self, entity: EntityId) {
        if let Some(entry) = self.entities.remove(&entity) {
            let mut old = entry.shown;
            old.context = Context::new(self.new_context_id());
            self.tell_entity_subscribers(
                entity,
                &json!({"r": [entity.as_str()]}),
                Some(&old),
                None,
            );
            self.tell_triggers_of_change(entity, Some(&old), None);
            self.tell_condition_subscribers();
        }
    }

    fn mark_restored(&mut self, entity: EntityId) {
        let (shelved, mut attributes) = match self.entities.get_mut(&entity) {
            // Restored already: what it will be loaded as stays.
            Some(entry) if entry.shown.is_not_loaded() => return,
            Some(entry) => {
                let kept = entry
                    .shown
                    .attributes
                    .iter()
                    .filter(|(key, _)| RESTORED_KEEPS.contains(&key.as_str()))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                (Some(entry.shown.clone()), kept)
            }
            None => (None, Map::new()),
        };
        attributes.insert("restored".to_owned(), Value::Bool(true));
        let context = self.context(&Cause::Nobody);
        self.write(entity, UNAVAILABLE, attributes, context);
        if let Some(entry) = self.entities.get_mut(&entity) {
            entry.shelved = shelved;
        }
    }

    fn load(&mut self, entity: EntityId) {
        let shelved = self
            .entities
            .get_mut(&entity)
            .and_then(|entry| entry.shelved.take());
        if let Some(shelved) = shelved {
            let context = self.context(&Cause::Nobody);
            self.write(entity, &shelved.state, shelved.attributes, context);
        }
    }

    fn fire_event(&mut self, event_type: &str, data: &Value) {
        let context = Context::new(self.new_context_id());
        self.fire_event_in(event_type, data, &context);
    }

    /// Fires an event in a context: every subscriber to its type, or to all, gets it.
    fn fire_event_in(&mut self, event_type: &str, data: &Value, context: &Context) {
        let time_fired = self.clock.now().to_string();
        let event = json!({
            "event_type": event_type,
            "data": data,
            "origin": "LOCAL",
            "time_fired": time_fired,
            "context": context_object(context),
        });
        let mut messages = Vec::new();
        for (id, connection) in &self.connections {
            for (subscription, only) in &connection.event_subscriptions {
                if only.as_deref().is_none_or(|only| only == event_type) {
                    messages.push((*id, event_message(*subscription, &event)));
                }
            }
        }
        for (connection, message) in messages {
            self.send(connection, message);
        }
        self.tell_triggers_of_event(&event, context);
    }

    // ---- Commands ----

    /// Handles one text frame of a client. False: the connection is to be closed.
    fn on_text(&mut self, connection: u64, text: &str) -> bool {
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            // Home Assistant hangs up on what is not JSON.
            return false;
        };
        let id = message
            .get("id")
            .and_then(Value::as_u64)
            .filter(|id| *id > 0);
        let command_type = message.get("type").and_then(Value::as_str);
        let (Some(id), Some(command_type)) = (id, command_type) else {
            // Home Assistant answers with the id as it came, or `null`.
            let reply = json!({
                "id": message.get("id").cloned().unwrap_or(Value::Null),
                "type": "result",
                "success": false,
                "error": {"code": "invalid_format", "message": "Message incorrectly formatted."},
            });
            self.send(connection, reply);
            return true;
        };
        let Some(entry) = self.connections.get_mut(&connection) else {
            return false;
        };
        if id <= entry.last_id {
            let reply = error_message(id, "id_reuse", "Identifier values have to increase.");
            self.send(connection, reply);
            return true;
        }
        entry.last_id = id;
        *self.received.entry(command_type.to_owned()).or_default() += 1;

        if let Some((code, text)) = self.refused.get(command_type) {
            let reply = error_message(id, code, text);
            self.send(connection, reply);
            return true;
        }
        if let Some(reply) = self.gate(id, command_type, &message) {
            self.send(connection, reply);
            return true;
        }
        if self.on_command(connection, id, command_type, &message) {
            return true;
        }
        match command_type {
            "ping" => self.send(connection, json!({"id": id, "type": "pong"})),
            "supported_features" => {
                let coalesce = message
                    .pointer("/features/coalesce_messages")
                    .is_some_and(|wanted| wanted == 1);
                if let Some(entry) = self.connections.get_mut(&connection) {
                    entry.coalesce = coalesce;
                }
                self.send(connection, result_message(id, &Value::Null));
            }
            "subscribe_entities" => self.subscribe_entities(connection, id, &message),
            "subscribe_events" => {
                let event_type = message.get("event_type").and_then(Value::as_str);
                if let Some(entry) = self.connections.get_mut(&connection) {
                    entry
                        .event_subscriptions
                        .insert(id, event_type.map(str::to_owned));
                }
                self.send(connection, result_message(id, &Value::Null));
            }
            "unsubscribe_events" => {
                let subscription = message.get("subscription").and_then(Value::as_u64);
                let found = subscription.is_some_and(|subscription| {
                    self.connections.get_mut(&connection).is_some_and(|entry| {
                        entry.entity_subscriptions.remove(&subscription).is_some()
                            | entry.event_subscriptions.remove(&subscription).is_some()
                            | entry.trigger_subscriptions.remove(&subscription).is_some()
                            | entry.armed_triggers.remove(&subscription).is_some()
                            | entry.template_subscriptions.remove(&subscription).is_some()
                            | entry
                                .condition_subscriptions
                                .remove(&subscription)
                                .is_some()
                    })
                });
                let reply = if found {
                    result_message(id, &Value::Null)
                } else {
                    error_message(id, "not_found", "Subscription not found.")
                };
                self.send(connection, reply);
            }
            "subscribe_trigger" => self.subscribe_trigger(connection, id, &message),
            "call_service" => self.call_service(connection, id, &message),
            _ => {
                let reply = error_message(id, "unknown_command", "Unknown command.");
                self.send(connection, reply);
            }
        }
        true
    }

    fn subscribe_entities(&mut self, connection: u64, id: u64, message: &Value) {
        let selection = match Selection::read(message) {
            Ok(selection) => selection,
            Err(problem) => {
                self.send(connection, error_message(id, "invalid_format", &problem));
                return;
            }
        };
        let snapshot: Map<String, Value> = self
            .entities
            .iter()
            .filter(|(entity, _)| selection.includes(entity.as_str()))
            .map(|(entity, entry)| (entity.as_str().to_owned(), compressed(&entry.shown)))
            .collect();
        if let Some(entry) = self.connections.get_mut(&connection) {
            entry.entity_subscriptions.insert(id, selection);
        }
        self.send(connection, result_message(id, &Value::Null));
        self.send(connection, event_message(id, &json!({"a": snapshot})));
    }

    fn subscribe_trigger(&mut self, connection: u64, id: u64, message: &Value) {
        if let Some((code, text)) = self.trigger_refusals.pop_front() {
            let reply = error_message(id, &code, &text);
            self.send(connection, reply);
            return;
        }
        let config = message.get("trigger").cloned().unwrap_or(Value::Null);
        if let Some(refusal) = commands::trigger_refusal(&self.ha_version, message) {
            self.send(connection, error_message(id, "invalid_format", &refusal));
            return;
        }
        let variables = message.get("variables").cloned();
        if variables
            .as_ref()
            .is_some_and(|variables| !variables.is_object())
        {
            let reply = error_message(
                id,
                "invalid_format",
                "expected dict for dictionary value @ data['variables']",
            );
            self.send(connection, reply);
            return;
        }
        let armed = self.arm_triggers(&config);
        if let Some(entry) = self.connections.get_mut(&connection) {
            entry
                .trigger_subscriptions
                .insert(id, TriggerSubscription { config, variables });
            entry.armed_triggers.insert(id, armed);
        }
        self.send(connection, result_message(id, &Value::Null));
    }

    /// Sends a firing to every trigger subscription that `chosen` picks. Returns how many.
    fn fire_trigger(
        &mut self,
        chosen: impl Fn(&TriggerSubscription) -> bool,
        trigger: &Value,
        context: Option<&Context>,
    ) -> usize {
        let event = crate::trigger::event(trigger, context);
        let mut messages = Vec::new();
        for (id, connection) in &self.connections {
            for (subscription, entry) in &connection.trigger_subscriptions {
                if chosen(entry) {
                    messages.push((*id, event_message(*subscription, &event)));
                }
            }
        }
        let count = messages.len();
        for (connection, message) in messages {
            self.send(connection, message);
        }
        count
    }

    fn call_service(&mut self, connection: u64, id: u64, message: &Value) {
        let domain = message.get("domain").and_then(Value::as_str);
        let service = message.get("service").and_then(Value::as_str);
        let (Some(domain), Some(service)) = (domain, service) else {
            let missing = if domain.is_none() {
                "domain"
            } else {
                "service"
            };
            let text = commands::missing_key(&self.ha_version, missing);
            self.send(connection, error_message(id, "invalid_format", &text));
            return;
        };
        if self.unknown_service(domain, service) {
            let refusal = Refusal::new(
                crabode_client::ErrorCode::NotFound,
                format!("Service {domain}.{service} not found."),
            )
            .with_translation(
                crabode_client::Translation::new("homeassistant", "service_not_found")
                    .placeholder("domain", domain)
                    .placeholder("service", service),
            );
            self.send(connection, refusal_message(id, &refusal));
            return;
        }
        let context = Context::new(self.new_context_id()).with_user(USER_ID);
        let call = RecordedCall {
            domain: domain.to_owned(),
            service: service.to_owned(),
            service_data: message.get("service_data").cloned().unwrap_or(Value::Null),
            target: message.get("target").cloned().unwrap_or(Value::Null),
            return_response: message
                .get("return_response")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            context_id: context.id.clone().unwrap_or_default(),
            at: tokio::time::Instant::now(),
        };
        let reply = self.carry_out(call.clone(), &context);
        let response = match reply {
            CallReply::Done if call.return_response => {
                let refusal = Refusal::new(
                    crabode_client::ErrorCode::ServiceValidationError,
                    "Validation error: An action which does not return responses can't be called \
                     with return_response=True",
                )
                .with_translation(
                    crabode_client::Translation::new(
                        "homeassistant",
                        "service_does_not_support_response",
                    )
                    .placeholder("return_response", "return_response=True"),
                );
                self.send(connection, refusal_message(id, &refusal));
                return;
            }
            CallReply::Done => Value::Null,
            CallReply::Response(response) => response,
            CallReply::Refused(refusal) => {
                self.send(connection, refusal_message(id, &refusal));
                return;
            }
        };
        // What Home Assistant answers: the context of the call, and the response only
        // when it was asked for.
        let mut result = Map::new();
        result.insert("context".to_owned(), context_object(&context));
        if call.return_response {
            result.insert("response".to_owned(), response);
        }
        self.send(connection, result_message(id, &Value::Object(result)));
    }

    /// Records a service call and decides its reply: scripted, from the handler, or done.
    fn carry_out(&mut self, call: RecordedCall, context: &Context) -> CallReply {
        let reply = if let Some(scripted) = self.scripted.pop_front() {
            scripted
        } else if let Some(mut handler) = self.handler.take() {
            let reply = handler(
                &call,
                &mut Batch {
                    state: self,
                    cause: Cause::Call(context.clone()),
                },
            );
            self.handler = Some(handler);
            reply
        } else {
            CallReply::Done
        };
        self.calls.push_back(call);
        reply
    }
}

/// Connects a [`Runtime`](crate::Runtime) to a [`FakeHa`]. From [`FakeHa::connector`].
#[derive(Clone)]
pub struct FakeConnector {
    fake: FakeHa,
    token: String,
    options: ClientOptions,
    clock: Clock,
}

impl FakeConnector {
    /// Presents this token instead of the one the fake accepts: for testing what happens
    /// when Home Assistant rejects the token.
    #[must_use]
    pub fn with_token(mut self, token: &str) -> Self {
        token.clone_into(&mut self.token);
        self
    }

    /// Connects with these client settings (the heartbeat, the largest message) instead
    /// of the default ones.
    #[must_use]
    pub fn with_options(mut self, options: ClientOptions) -> Self {
        self.options = options;
        self
    }
}

impl Connector for FakeConnector {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(self.fake.connect_with(&self.token, self.options.clone()))
    }

    /// The clock of the fake: a runtime connected to it reads the time that its states
    /// are stamped with.
    fn clock(&self) -> Option<Clock> {
        Some(self.clock.clone())
    }
}

impl fmt::Debug for FakeConnector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Not the token: a habit worth keeping even for a fake one.
        f.debug_struct("FakeConnector")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------------------------
// Against hangs
// ---------------------------------------------------------------------------------------------

/// How long [`within`] lets its future run in real time before it ends the test process.
pub const REAL_TIME_LIMIT: Duration = Duration::from_secs(20);

/// The environment variable that overrides every real-time limit.
///
/// It reaches [`within`], [`within_real`], [`HangGuard`] and the test kit's scenarios: a number
/// of seconds, or `off` (for a debugger, or a machine that is very slow).
pub const REAL_TIME_LIMIT_VARIABLE: &str = "CRABODE_TESTKIT_REAL_TIME_LIMIT";

/// The real-time limit to arm a watchdog with: `limit`, unless
/// [`REAL_TIME_LIMIT_VARIABLE`] says otherwise; `None` for `off`.
///
/// The variable is a whole number of seconds, at least 1 (a limit of 0 s would end every test
/// at once, so it is refused), or `off`. It is trimmed, and empty or only white space counts as
/// not set.
///
/// # Panics
///
/// If the variable is set to something that is neither a whole number of seconds above 0 nor
/// `off`, or is not UTF-8. The message names the variable.
///
/// # Examples
///
/// ```
/// use crabode::testing::{REAL_TIME_LIMIT, real_time_limit};
///
/// // The limit asked for, unless the environment says another, or `off`: then `None`.
/// let limit = real_time_limit(REAL_TIME_LIMIT);
/// # let _ = limit;
/// ```
#[must_use]
pub fn real_time_limit(limit: Duration) -> Option<Duration> {
    real_time_limit_from(limit, std::env::var_os(REAL_TIME_LIMIT_VARIABLE))
}

/// [`real_time_limit`] for a value that is already read.
#[expect(clippy::panic)]
fn real_time_limit_from(limit: Duration, value: Option<std::ffi::OsString>) -> Option<Duration> {
    let Some(value) = value else {
        return Some(limit);
    };
    let Ok(value) = value.into_string() else {
        panic!("{REAL_TIME_LIMIT_VARIABLE} is not UTF-8: give a number of seconds, or `off`");
    };
    let text = value.trim();
    if text.is_empty() {
        return Some(limit);
    }
    if text.eq_ignore_ascii_case("off") {
        return None;
    }
    match text.parse::<u64>() {
        Ok(0) => panic!(
            "{REAL_TIME_LIMIT_VARIABLE} is `{value}`: a limit of 0 seconds would end every test at once; give 1 or more, or `off`"
        ),
        Ok(seconds) => Some(Duration::from_secs(seconds)),
        Err(error) => panic!(
            "{REAL_TIME_LIMIT_VARIABLE} is `{value}`: give a number of seconds, or `off` ({error})"
        ),
    }
}

#[cfg(test)]
mod real_time_limit_tests {
    use std::ffi::OsString;
    use std::time::Duration;

    use super::{REAL_TIME_LIMIT_VARIABLE, real_time_limit_from};

    const LIMIT: Duration = Duration::from_secs(20);

    fn read(value: &str) -> Option<Duration> {
        real_time_limit_from(LIMIT, Some(OsString::from(value)))
    }

    #[test]
    fn not_set_empty_and_blank_leave_the_limit_alone() {
        assert_eq!(real_time_limit_from(LIMIT, None), Some(LIMIT));
        assert_eq!(read(""), Some(LIMIT));
        assert_eq!(read("  \n"), Some(LIMIT));
    }

    #[test]
    fn seconds_and_off_are_read_trimmed() {
        assert_eq!(read(" 90 "), Some(Duration::from_secs(90)));
        assert_eq!(read("OFF"), None);
        assert_eq!(read(" off\n"), None);
    }

    #[test]
    #[should_panic(expected = "a limit of 0 seconds")]
    fn zero_is_refused() {
        let _ = read("0");
    }

    #[test]
    #[should_panic(expected = "CRABODE_TESTKIT_REAL_TIME_LIMIT is `soon`")]
    fn text_is_refused_with_the_name() {
        let _ = read("soon");
    }

    #[test]
    fn a_value_that_is_not_utf8_is_refused_with_the_name() {
        #[cfg(unix)]
        let bad: OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![0x31, 0xFF]);
        #[cfg(windows)]
        let bad: OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0x31, 0xD800]);
        let panic = std::panic::catch_unwind(|| real_time_limit_from(LIMIT, Some(bad)))
            .expect_err("a value that is not UTF-8 is refused");
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or_default();
        assert!(message.contains(REAL_TIME_LIMIT_VARIABLE), "{message}");
    }
}

/// The exit code of a process that [`within`] ended: the one a panic gives.
const HANG_EXIT_CODE: i32 = 101;

/// Fails the test if `future` takes longer than `limit` of virtual time, and ends the
/// test process if it is still running after [20 seconds of real time](REAL_TIME_LIMIT).
///
/// Use it around what an automation test waits for, so that a regression fails the test
/// instead of hanging it:
///
/// ```
/// use std::time::Duration;
///
/// use crabode::testing::within;
///
/// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
/// // On the paused clock: ten virtual minutes pass at once, and the limit is an hour.
/// let answer = within(Duration::from_secs(3600), async {
///     tokio::time::sleep(Duration::from_secs(600)).await;
///     42
/// })
/// .await;
/// assert_eq!(answer, 42);
/// # });
/// ```
///
/// There are two limits because there are two ways to wait forever:
///
/// - **Virtual time.** A future that waits for something that never happens would wait
///   for ever. On the paused clock Tokio moves time forward whenever every task waits, so
///   the `limit` is reached at once, and `within` panics with the place it was called
///   from. (This is `tokio::time::timeout`, with a message that says where.)
/// - **Real time.** A future that never really waits (a loop that calls and calls) keeps
///   the clock from moving, so the limit of virtual time can never be reached and
///   Tokio's own timeout never fires. A plain thread, which does not depend on Tokio,
///   watches the real clock: when the future is still running after the
///   [real-time limit](REAL_TIME_LIMIT), it prints which call of `within` hung
///   (file and line) and ends the process with a failure (exit code 101).
///   [`within_real`] sets another real-time limit.
///
/// The guard starts when the future is first polled, and is disarmed when the future
/// completes or is dropped. The real-time limit counts time in which the thread of the test
/// does not run as well, so give it room on a busy machine. The environment variable
/// [`REAL_TIME_LIMIT_VARIABLE`] overrides it (a number of seconds, or `off`), as it does for
/// every scenario of the test kit.
///
/// # Panics
///
/// When the future does not finish within `limit` of virtual time, and when the environment
/// variable holds something that is not a number of seconds or `off`.
///
/// # Cancel safety
///
/// The returned future owns `future`: dropping it drops `future` at whatever it was waiting for,
/// and disarms the real-time guard.
#[track_caller]
pub fn within<F: Future>(limit: Duration, future: F) -> impl Future<Output = F::Output> {
    within_real(limit, REAL_TIME_LIMIT, future)
}

/// Like [`within`], with a real-time limit of your own, for a test that does a lot of
/// work in no virtual time. [`REAL_TIME_LIMIT_VARIABLE`] overrides it too.
///
/// # Panics
///
/// As [`within`].
///
/// # Cancel safety
///
/// As [`within`].
#[track_caller]
#[expect(clippy::panic)]
pub fn within_real<F: Future>(
    limit: Duration,
    real_limit: Duration,
    future: F,
) -> impl Future<Output = F::Output> {
    let place = std::panic::Location::caller();
    async move {
        let _guard = RealTimeGuard::arm(real_limit, place, None);
        match tokio::time::timeout(limit, future).await {
            Ok(output) => output,
            Err(tokio::time::error::Elapsed { .. }) => {
                panic!("{place}: `within` did not finish in {limit:?} of virtual time")
            }
        }
    }
}

/// The real-time half of [`within`] on its own, for a harness that wraps a whole test.
///
/// While it exists, a thread watches the real clock, and ends the test process (exit code 101,
/// with a message that names the place that armed it) if it is still alive after the limit. Use
/// it where each future cannot be wrapped in `within`.
#[derive(Debug)]
pub struct HangGuard {
    _guard: RealTimeGuard,
}

impl HangGuard {
    /// Starts watching: the process ends if this is still alive after `real_limit` of real
    /// time (see [`REAL_TIME_LIMIT`] for the usual one). [`REAL_TIME_LIMIT_VARIABLE`] overrides
    /// `real_limit` (`off` takes the watch away), and a value it cannot read panics.
    #[must_use]
    #[track_caller]
    pub fn arm(real_limit: Duration) -> Self {
        Self {
            _guard: RealTimeGuard::arm(real_limit, std::panic::Location::caller(), None),
        }
    }

    /// Like [`arm`](Self::arm) (the variable overrides the limit in the same way), and `report` is
    /// called on the watching thread when the limit is reached: what it returns is printed with
    /// the message, so that a harness can say where the test was (the steps so far, the
    /// automations that run). It must not wait for the thread of
    /// the test.
    #[must_use]
    #[track_caller]
    pub fn arm_with_report(
        real_limit: Duration,
        report: impl Fn() -> String + Send + 'static,
    ) -> Self {
        Self {
            _guard: RealTimeGuard::arm(
                real_limit,
                std::panic::Location::caller(),
                Some(Box::new(report)),
            ),
        }
    }
}

/// What a [`HangGuard`] asks for when it ends the process.
type Report = Box<dyn Fn() -> String + Send>;

/// A thread that ends the process when real time runs out, until it is dropped.
#[derive(Debug)]
struct RealTimeGuard {
    disarmed: Arc<(Mutex<bool>, Condvar)>,
}

impl RealTimeGuard {
    fn arm(
        limit: Duration,
        place: &'static std::panic::Location<'static>,
        report: Option<Report>,
    ) -> Self {
        let disarmed = Arc::new((Mutex::new(false), Condvar::new()));
        let Some(limit) = real_time_limit(limit) else {
            return Self { disarmed };
        };
        let watcher = Arc::clone(&disarmed);
        let spawned = std::thread::Builder::new()
            .name("crabode-runtime-within".to_owned())
            .spawn(move || {
                let (flag, wake) = &*watcher;
                let flag = flag.lock().unwrap_or_else(PoisonError::into_inner);
                let (flag, _) = wake
                    .wait_timeout_while(flag, limit, |disarmed| !*disarmed)
                    .unwrap_or_else(PoisonError::into_inner);
                if !*flag {
                    // Not `eprintln!`: a thread started by a test inherits its output
                    // capture, which would swallow the message as the process ends.
                    let message = if let Some(report) = &report {
                        format!(
                            "\n{place}: the test is still running after {limit:?} of real time. \
                             Ending the test process.\n{}\n",
                            report()
                        )
                    } else {
                        format!(
                            "\n{place}: `within` is still running after {limit:?} of real time: \
                             the future never really waits (a loop without an await that takes \
                             time?) and the paused clock cannot move. Ending the test process.\n"
                        )
                    };
                    let _ = std::io::Write::write_all(&mut std::io::stderr(), message.as_bytes());
                    std::process::exit(HANG_EXIT_CODE);
                }
            });
        // Without a thread there is no guard, and the test runs without one.
        drop(spawned);
        Self { disarmed }
    }
}

impl Drop for RealTimeGuard {
    fn drop(&mut self) {
        let (flag, wake) = &*self.disarmed;
        *flag.lock().unwrap_or_else(PoisonError::into_inner) = true;
        wake.notify_all();
    }
}
