//! The [`Runtime`]: connects to Home Assistant, runs the automations, and starts them
//! afresh whenever the connection had to be made again.
//!
//! ```no_run
//! use crabode::runtime::{BoxError, Runtime};
//! use crabode::Ha;
//!
//! async fn porch_light(ha: Ha) -> Result<(), BoxError> {
//!     // …
//!     # let _ = ha;
//!     Ok(())
//! }
//!
//! # async fn example() -> Result<(), BoxError> {
//! let token = std::env::var("HA_TOKEN")?;
//! Runtime::builder()
//!     .connect_to("http://homeassistant.local:8123", token)
//!     .automation("porch_light", porch_light)
//!     .build()?
//!     .run() // until SIGTERM or Ctrl-C
//!     .await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Generations
//!
//! A *generation* is the lifetime of one connection. The runtime connects and
//! authenticates, waits until Home Assistant has finished starting (its state is
//! `RUNNING`), takes the full snapshot of the states ([`LiveStates`]), and only then calls
//! the function of every automation, each with a fresh [`Ha`].
//!
//! When the state feed ends, for whatever reason (the connection is lost, Home Assistant
//! closes it or restarts, the heartbeat gets no answer, an event cannot be applied), the
//! generation is over: every automation and every task it [spawned](Ha::spawn) is
//! cancelled, the runtime waits until all of them are gone and the connection is closed,
//! and only then connects again, after a [backoff](Backoff), and starts the next
//! generation. Two generations never overlap.
//!
//! # The supervisor
//!
//! An automation that returns an error or panics is logged and started again from its
//! function after a [backoff](Backoff) (the tasks it spawned are cancelled first); the
//! other automations are not disturbed. An automation that returns `Ok(())` is finished
//! for this generation, and is started again in the next one.
//!
//! Catching a panic needs the default `panic = "unwind"`; with `panic = "abort"` a panic
//! in an automation ends the program.
//!
//! # Logging
//!
//! Through the [`tracing`](https://docs.rs/tracing) crate: the start and the end of each
//! generation with the reason, and the start, finish, error, panic and restart of each
//! automation, with the fields `automation` and `generation`. An automation and its tasks
//! run inside a span `automation` with the fields `name` and `generation`, so what they log
//! themselves carries both. The access token is never logged.

use std::collections::BTreeSet;
#[cfg(feature = "mqtt")]
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::pin::{Pin, pin};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crabode_client::command::SubscribeEntities;
use crabode_client::{CallError, Client, ClientOptions, ConnectError, Subscription};
use futures_util::FutureExt;
use serde_json::{Value, json};
use tokio::time::Instant;
use tracing::Instrument;

use crate::call::{Caller, CallerOptions, Mode};
use crate::clock::{Clock, resolve_time_zone};
#[cfg(feature = "mqtt")]
use crate::ha::Mqtt;
use crate::ha::{Generation, Ha, panic_message};
use crate::limit::{CallLimit, Limiter};
use crate::live::LiveStates;
use crate::store::Store;
use crate::tasks::Tasks;

/// The error an automation may return: any error type converts into it with `?`.
pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// What an automation returns: `Result<(), BoxError>`. Any error converts into it with `?`.
///
/// [`RuntimeBuilder::automation`] accepts any `Result<(), E>` with an `E` that converts into
/// [`BoxError`]; this is the one name for the usual case.
pub type AutomationResult = Result<(), BoxError>;

/// The future of [`Connector::connect`].
pub type ConnectFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Client, ConnectError>> + Send + 'a>>;

/// How the runtime gets a connection, every time it needs a new one.
///
/// [`RuntimeBuilder::connect_to`] is the connector for a real Home Assistant, and
/// `FakeHa::connector` (cargo feature `testing`) the one for tests. Implement this to
/// connect some other way (over a byte stream of your own with
/// [`Client::connect_over`], say). A closure `Fn() -> impl Future<Output = Result<Client,
/// ConnectError>>` is a connector too.
///
/// A connector that returns [`ConnectError::AuthInvalid`], [`ConnectError::NoSupervisorToken`],
/// [`ConnectError::InvalidUrl`], [`ConnectError::InvalidOptions`] or
/// [`ConnectError::TlsNotEnabled`] ends the runtime:
/// see [`Runtime::run_until`].
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a connector to Home Assistant",
    label = "neither a `Connector` nor a closure that returns the future of a `Client`",
    note = "for an address and a token use `.connect_to(url, token)`"
)]
pub trait Connector: Send + Sync + 'static {
    /// Connects and authenticates. Called once per attempt; the runtime does the waiting
    /// between attempts and gives up on an attempt after
    /// [`RuntimeBuilder::connect_timeout`].
    fn connect(&self) -> ConnectFuture<'_>;

    /// The clock that the automations read the time from ([`Ha::now`]), if this connector
    /// has one of its own. The default is none, which makes it the system clock.
    ///
    /// `FakeHa::connector` has one: the clock the fake stamps its states with, so that a
    /// test sees the same time as the states it made. [`RuntimeBuilder::clock`] overrides
    /// it.
    fn clock(&self) -> Option<Clock> {
        None
    }
}

impl<F, Fut> Connector for F
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Client, ConnectError>> + Send + 'static,
{
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(self())
    }
}

/// Connects to a Home Assistant server by its URL.
struct UrlConnector {
    url: String,
    token: String,
    options: ClientOptions,
}

impl Connector for UrlConnector {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(Client::connect_with(
            &self.url,
            &self.token,
            self.options.clone(),
        ))
    }
}

/// Connects through the Supervisor's proxy over an app's Unix socket.
#[cfg(unix)]
struct SocketConnector {
    path: std::path::PathBuf,
    options: ClientOptions,
}

#[cfg(unix)]
impl Connector for SocketConnector {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(Client::connect_unix_with(
            &self.path,
            crabode_client::SUPERVISOR_URL,
            "",
            self.options.clone(),
        ))
    }
}

/// How long to wait before trying again, growing with every failure in a row.
///
/// The first wait is [`initial`](Self::initial), and each one after it is twice the one
/// before, up to [`max`](Self::max). There is no random part: the waits are the same every
/// time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backoff {
    /// The wait after the first failure.
    pub initial: Duration,
    /// The longest wait.
    pub max: Duration,
    /// How long things have to go well before the next failure counts as a first one
    /// again: a generation that lasted this long, or an automation that ran this long.
    pub reset_after: Duration,
}

impl Backoff {
    /// The backoff between connection attempts unless
    /// [`RuntimeBuilder::reconnect_backoff`] sets another: 1 s, doubling up to 60 s; a
    /// generation that lasted 60 s starts it over.
    pub const RECONNECT: Self = Self::new(Duration::from_secs(1), Duration::from_mins(1));

    /// The backoff before a failed automation is started again unless
    /// [`RuntimeBuilder::restart_backoff`] sets another: 1 s, doubling up to 5 minutes; an
    /// automation that ran for 5 minutes starts it over.
    pub const RESTART: Self = Self::new(Duration::from_secs(1), Duration::from_mins(5));

    /// From `initial`, doubling up to `max`, and starting over after things went well for
    /// `max`.
    #[must_use]
    pub const fn new(initial: Duration, max: Duration) -> Self {
        Self {
            initial,
            max,
            reset_after: max,
        }
    }

    /// Sets [`reset_after`](Self::reset_after).
    #[must_use]
    pub const fn with_reset_after(mut self, reset_after: Duration) -> Self {
        self.reset_after = reset_after;
        self
    }

    /// The wait after this many failures in a row (1: the first failure).
    #[must_use]
    pub fn delay(&self, failures: u32) -> Duration {
        let doubled = 1_u32
            .checked_shl(failures.saturating_sub(1))
            .and_then(|factor| self.initial.checked_mul(factor));
        match doubled {
            Some(delay) if delay < self.max => delay,
            _ => self.max,
        }
    }

    fn check(&self, setting: &'static str) -> Result<(), BuildError> {
        let reason = if self.initial.is_zero() {
            "the initial wait must not be zero"
        } else if self.max < self.initial {
            "the longest wait must not be shorter than the initial one"
        } else {
            return Ok(());
        };
        Err(BuildError::InvalidSetting { setting, reason })
    }
}

/// Counts failures in a row for one [`Backoff`].
#[derive(Debug)]
struct Failures {
    backoff: Backoff,
    in_a_row: u32,
}

impl Failures {
    fn new(backoff: Backoff) -> Self {
        Self {
            backoff,
            in_a_row: 0,
        }
    }

    /// Records a failure after things went well for `went_well`, and returns the wait.
    fn failed_after(&mut self, went_well: Duration) -> Duration {
        if went_well >= self.backoff.reset_after {
            self.in_a_row = 0;
        }
        self.in_a_row = self.in_a_row.saturating_add(1);
        self.backoff.delay(self.in_a_row)
    }
}

/// Why [`RuntimeBuilder::build`] refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BuildError {
    /// Neither [`RuntimeBuilder::connect_to`], [`connect_from_env`](RuntimeBuilder::connect_from_env),
    /// [`connect_to_supervisor`](RuntimeBuilder::connect_to_supervisor) nor
    /// [`RuntimeBuilder::connector`] was called.
    #[error(
        "the runtime was not told how to connect: call `connect_to`, `connect_from_env`, `connect_to_supervisor` or `connector`"
    )]
    NoConnection,
    /// [`RuntimeBuilder::connect_to_supervisor`] was called and neither `SUPERVISOR_SOCKET` nor
    /// `SUPERVISOR_TOKEN` is set: the program does not run as an app (add-on), or its
    /// `config.yaml` lacks `homeassistant_api: true`.
    #[error(
        "neither SUPERVISOR_SOCKET nor SUPERVISOR_TOKEN is set: run as an app (add-on) with `homeassistant_api: true`"
    )]
    NoSupervisorToken,
    /// `SUPERVISOR_TOKEN` is set, and is not UTF-8.
    #[error("SUPERVISOR_TOKEN is set, but its value is not UTF-8")]
    SupervisorTokenNotUtf8,
    /// Two automations were registered with the same name.
    #[error("two automations are called `{name}`")]
    DuplicateAutomation {
        /// The name.
        name: String,
    },
    /// A setting makes no sense.
    #[error("invalid {setting}: {reason}")]
    InvalidSetting {
        /// Which setting.
        setting: &'static str,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// A setting for one automation names one that was not registered:
    /// [`RuntimeBuilder::dry_run_for`], [`dry_run_except`](RuntimeBuilder::dry_run_except) or
    /// [`RuntimeBuilder::call_limit_for`].
    #[error(
        "{setting} names `{name}`, which no automation is registered under (the automations are {})",
        known_names(.known)
    )]
    UnknownAutomation {
        /// Which setting.
        setting: &'static str,
        /// The name.
        name: String,
        /// The names the automations are registered under, in the order they were registered.
        known: Vec<String>,
    },
}

/// "`a`, `b`", or "none" for no names at all.
fn known_names(names: &[String]) -> String {
    if names.is_empty() {
        return "none".to_owned();
    }
    let quoted: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    quoted.join(", ")
}

/// What the runtime does when the MQTT connection is gone for good.
///
/// Gone for good: the broker refused the program's credentials, or the client ended in some
/// other way that waiting does not fix. See [`RuntimeBuilder::mqtt_policy`].
#[cfg(feature = "mqtt")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum MqttPolicy {
    /// MQTT is part of what the program is for: [`Runtime::run`] ends with [`RunError::Mqtt`]
    /// (or [`RunError::MqttSetup`] when MQTT could not be started at all), like a rejected
    /// Home Assistant token. Trying again would only fail again.
    ///
    /// No automation starts before the setup has succeeded, and a broker that is not there yet
    /// (the Supervisor says "Service not enabled") is waited for, for as long as it takes.
    #[default]
    Required,
    /// The program is worth running without MQTT. The runtime does not wait for it: when the
    /// first try to set it up finds no broker yet (the Supervisor says "Service not enabled",
    /// which is also what it says when no MQTT app is installed or it was stopped), the
    /// automations start at once and the setup goes on beside them, with the same backoff, for
    /// as long as the run lasts. Until it has succeeded, [`Ha::mqtt`](crate::Ha::mqtt) answers
    /// [`MqttUnavailable::Starting`](crate::ha::MqttUnavailable::Starting); an automation that
    /// returns that error is started again after its backoff, and gets the entities once the
    /// setup has succeeded.
    ///
    /// When the setup ends in a way that waiting does not fix, or the client ends later, the
    /// runtime logs an error and keeps running every automation. [`Ha::mqtt`](crate::Ha::mqtt) then says why there is no MQTT
    /// ([`MqttUnavailable`](crate::ha::MqttUnavailable)), so an automation that asks for it
    /// *after* that fails with that error, and is started again after its backoff.
    ///
    /// An automation that is already running when the client ends is not told: its command
    /// streams end (`next` gives `None`). If it returns `Ok` then, it has *finished*, and the
    /// runtime does not start it again until the next generation. To be started again, it has
    /// to return an error when its commands end:
    ///
    /// ```
    /// use crabode::ha::Ha;
    /// use crabode::runtime::AutomationResult;
    ///
    /// async fn porch_mode(ha: Ha) -> AutomationResult {
    ///     let mode = ha.mqtt()?.select("porch_mode", ["auto", "on", "off"]).declare().await?;
    ///     let commands = mode.commands();
    ///     loop {
    ///         // `None`: the MQTT client has ended. An error, so that the automation is
    ///         // started again, and `ha.mqtt()?` above says why there is no MQTT.
    ///         let Some(chosen) = commands.next().await else {
    ///             return Err("the MQTT client has ended".into());
    ///         };
    ///         let _ = chosen; // handle the command
    ///     }
    /// }
    /// ```
    Optional,
}

/// Why the MQTT connection that [`RuntimeBuilder::mqtt_from_env`] or
/// [`RuntimeBuilder::mqtt_from_supervisor`] asked for could not be started.
#[cfg(feature = "mqtt")]
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MqttSetupError {
    /// The environment does not describe a broker.
    #[error("the environment does not describe an MQTT broker: {0}")]
    Env(#[from] crabode_mqtt::env::EnvError),
    /// The Supervisor gave no broker.
    #[error("the Supervisor gave no MQTT broker: {0}")]
    Supervisor(#[from] crabode_mqtt::supervisor::SupervisorError),
    /// The client ID or another option makes no sense.
    #[error("invalid MQTT options: {0}")]
    Options(#[from] crabode_mqtt::OptionsError),
}

/// Why [`Runtime::run`] or [`Runtime::run_until`] gave up.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RunError {
    /// Connecting failed in a way that trying again cannot fix: Home Assistant rejected
    /// the access token, or the URL or the settings are wrong. One attempt was made.
    #[error("cannot connect to Home Assistant, and trying again would not help: {0}")]
    Connect(#[source] ConnectError),
    /// The handlers for SIGTERM and Ctrl-C could not be installed. Nothing was started.
    #[error("could not install the signal handlers: {0}")]
    Signals(#[source] std::io::Error),
    /// The MQTT client ended while the runtime was running, most likely because the broker
    /// refused the credentials (which trying again cannot fix). Only under
    /// [`MqttPolicy::Required`].
    #[cfg(feature = "mqtt")]
    #[error("the MQTT connection ended: {0}")]
    Mqtt(#[source] crabode_mqtt::CloseReason),
    /// The MQTT connection that was asked for with [`RuntimeBuilder::mqtt_from_env`] or
    /// [`RuntimeBuilder::mqtt_from_supervisor`] could not be started. Nothing was started. Only
    /// under [`MqttPolicy::Required`].
    #[cfg(feature = "mqtt")]
    #[error("MQTT could not be started: {0}")]
    MqttSetup(#[source] MqttSetupError),
}

/// The function of an automation, with its future and its error type erased.
type Factory = Box<dyn Fn(Ha) -> AutomationFuture + Send + Sync>;
type AutomationFuture = Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>>;

struct Automation {
    name: Arc<str>,
    factory: Factory,
}

/// How to connect, as the builder was told.
enum Connection {
    Url {
        url: String,
        token: String,
    },
    Supervisor,
    #[cfg(unix)]
    Socket {
        path: std::path::PathBuf,
    },
    Custom(Arc<dyn Connector>),
}

/// Where the program's MQTT connection comes from, as the builder was told.
#[cfg(feature = "mqtt")]
enum MqttSource {
    /// Already started by the program.
    Owner(Arc<crabode_mqtt::entities::EntitiesOwner>),
    /// To be started when the runtime runs, from the Supervisor in an app and from `MQTT_*`
    /// variables otherwise.
    Environment {
        entities: crabode_mqtt::entities::EntitiesBuilder,
        client_id: String,
    },
    /// To be started when the runtime runs, from the Supervisor.
    Supervisor {
        entities: crabode_mqtt::entities::EntitiesBuilder,
        client_id: String,
    },
}

/// The settings that are plain values.
#[derive(Debug, Clone, Copy)]
struct Settings {
    reconnect: Backoff,
    restart: Backoff,
    connect_timeout: Duration,
    startup_poll_interval: Duration,
}

/// Builds a [`Runtime`]. From [`Runtime::builder`].
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
/// use crabode::Runtime;
/// use crabode::testing::FakeHa;
///
/// let fake = FakeHa::new();
/// let runtime = Runtime::builder()
///     .connector(fake.connector())
///     .dry_run(true)
///     .automation("porch", async |_ha| { Ok::<(), crabode::runtime::BoxError>(()) })
///     .build()
///     .expect("one automation, and a connection");
/// # drop(runtime);
/// # }
/// ```
#[must_use]
pub struct RuntimeBuilder {
    connection: Option<Connection>,
    client_options: ClientOptions,
    automations: Vec<Automation>,
    settings: Settings,
    caller_options: CallerOptions,
    dry_run_for: Vec<(String, bool)>,
    /// The automations that `dry_run_except` leaves live.
    live: Vec<String>,
    call_limit: CallLimit,
    call_limit_for: Vec<(String, CallLimit)>,
    store: Option<Store>,
    clock: Option<Clock>,
    entities: SubscribeEntities,
    #[cfg(feature = "mqtt")]
    mqtt: Option<MqttSource>,
    #[cfg(feature = "mqtt")]
    mqtt_policy: MqttPolicy,
}

impl RuntimeBuilder {
    /// Gives the automations entities of their own over MQTT ([`Ha::mqtt`]): the
    /// `EntitiesOwner`, made with `Entities::builder(..).start(..)` (the will of the
    /// availability must be in the client's options when it connects, which `start` does).
    /// `None` takes MQTT away again, so that `if let Some(x) = owner { builder = builder.mqtt(x) }`
    /// is `builder.mqtt(owner)`. The last of this, [`mqtt_from_env`](Self::mqtt_from_env) and
    /// [`mqtt_from_supervisor`](Self::mqtt_from_supervisor) counts.
    ///
    /// - The MQTT connection is the program's and lives as long as `run` does. A reconnect to
    ///   Home Assistant restarts the automations and does not touch it; an automation that
    ///   starts again declares its entities again.
    /// - When the runtime shuts down (the signal, or `run_until`'s future) it publishes
    ///   `offline` and disconnects cleanly, so that the entities show as unavailable.
    /// - If the broker refuses the credentials, the client gives up (see `crabode-mqtt`), and
    ///   `run` ends with [`RunError::Mqtt`], like a rejected Home Assistant token: trying
    ///   again would only fail again. Any other end of the MQTT client while the runtime runs
    ///   ends it the same way. A broker that is merely away is waited for.
    ///   [`mqtt_policy`](Self::mqtt_policy) with [`MqttPolicy::Optional`] runs on without MQTT
    ///   instead.
    /// - The mode of an automation ([`dry_run`](Self::dry_run), [`dry_run_for`](Self::dry_run_for))
    ///   decides whether what it publishes is sent.
    /// - Only the runtime can shut the connection down: the owner is kept here, and the
    ///   automations get `Entities`, which has no `shutdown`.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode::runtime::Runtime;
    /// use crabode::testing::FakeHa;
    /// use crabode_mqtt::entities::Entities;
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::Options;
    ///
    /// let broker = FakeBroker::new();
    /// // In a program: `Entities::builder("porch").start(Tcp::new("mqtt.local:1883"), Options::new("porch"))?`
    /// let entities = Entities::builder("porch").start(broker.connector(), Options::new("porch"))?;
    /// let runtime = Runtime::builder()
    ///     .connector(FakeHa::new().connector())
    ///     .mqtt(entities)
    ///     .build()?;
    /// # drop(runtime);
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "mqtt")]
    pub fn mqtt(
        mut self,
        entities: impl Into<Option<crabode_mqtt::entities::EntitiesOwner>>,
    ) -> Self {
        self.mqtt = entities
            .into()
            .map(|owner| MqttSource::Owner(Arc::new(owner)));
        self
    }

    /// Gives the automations entities over MQTT ([`Ha::mqtt`]) from the environment, when
    /// the runtime runs: from the `MQTT_*` variables of [`Broker`](crabode_mqtt::env::Broker)
    /// when `MQTT_HOST` is set, otherwise from the Supervisor's broker when `SUPERVISOR_SOCKET`
    /// or `SUPERVISOR_TOKEN` is set (an app; see [`MqttService`](crabode_mqtt::supervisor::MqttService)). A host that
    /// is set wins, as `HASS_SERVER` does for Home Assistant. Which one is used is logged at
    /// info level.
    ///
    /// `entities` holds the topics and the discovery settings (`Entities::builder("porch")`),
    /// and `client_id` is the MQTT client's ID: one broker connection per ID. Everything else
    /// is as for [`mqtt`](Self::mqtt). A broker or an environment that cannot be used is not
    /// an error of the builder: [`run`](Runtime::run) ends with [`RunError::MqttSetup`], or
    /// under [`MqttPolicy::Optional`] logs it and runs on without MQTT.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode::runtime::{MqttPolicy, Runtime};
    /// use crabode_mqtt::entities::Entities;
    ///
    /// let builder = Runtime::builder()
    ///     .connect_to_supervisor()
    ///     .mqtt_from_env(Entities::builder("porch"), "porch-automations")
    ///     .mqtt_policy(MqttPolicy::Optional);
    /// # let _ = builder;
    /// ```
    #[cfg(feature = "mqtt")]
    pub fn mqtt_from_env(
        mut self,
        entities: crabode_mqtt::entities::EntitiesBuilder,
        client_id: impl Into<String>,
    ) -> Self {
        self.mqtt = Some(MqttSource::Environment {
            entities,
            client_id: client_id.into(),
        });
        self
    }

    /// Like [`mqtt_from_env`](Self::mqtt_from_env), and always from the Supervisor's broker:
    /// the program runs as an app whose `config.yaml` has `services: ["mqtt:need"]` (or
    /// `"mqtt:want"`).
    ///
    /// The Supervisor is asked when the run starts. Under [`MqttPolicy::Required`] the
    /// automations start after it has answered; under [`MqttPolicy::Optional`] they start at
    /// once when the first answer is one that waiting can change, and the asking goes on in
    /// the background. An answer that waiting can change is asked for again, after the
    /// [reconnect backoff](Self::reconnect_backoff), for as long as it takes: the Supervisor
    /// could not be reached or was slow, it failed (5xx), or no app provides a broker yet
    /// (400 "Service not enabled": the broker app has not started, which is usual at boot).
    /// These end the setup at once, under either [`MqttPolicy`]: no socket and no token, a
    /// refusal (403: `config.yaml` does not ask for the service), an answer that cannot be
    /// read, TLS that this build lacks, and a broker or option that is wrong
    /// ([`MqttSetupError`]).
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode::runtime::Runtime;
    /// use crabode_mqtt::entities::Entities;
    ///
    /// let builder = Runtime::builder()
    ///     .connect_to_supervisor()
    ///     .mqtt_from_supervisor(Entities::builder("porch"), "porch-automations");
    /// # let _ = builder;
    /// ```
    #[cfg(feature = "mqtt")]
    pub fn mqtt_from_supervisor(
        mut self,
        entities: crabode_mqtt::entities::EntitiesBuilder,
        client_id: impl Into<String>,
    ) -> Self {
        self.mqtt = Some(MqttSource::Supervisor {
            entities,
            client_id: client_id.into(),
        });
        self
    }

    /// What the runtime does when MQTT is gone for good or cannot be started. Default:
    /// [`MqttPolicy::Required`]. A broker that is only away, or not yet provided (the app that
    /// runs it has not started), is not gone for good: see
    /// [`mqtt_from_supervisor`](Self::mqtt_from_supervisor).
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode::runtime::{MqttPolicy, Runtime};
    ///
    /// // The automations that need no MQTT run on when the broker refuses the login.
    /// let builder = Runtime::builder().mqtt_policy(MqttPolicy::Optional);
    /// # let _ = builder;
    /// ```
    #[cfg(feature = "mqtt")]
    pub fn mqtt_policy(mut self, policy: MqttPolicy) -> Self {
        self.mqtt_policy = policy;
        self
    }

    /// Connects to the Home Assistant at `url` with a long-lived access token. See
    /// [`Client::connect`] for the forms of the URL.
    ///
    /// The token is kept in memory for reconnecting, and is never logged.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode::runtime::Runtime;
    ///
    /// let builder = Runtime::builder().connect_to("http://homeassistant.local:8123", "long-lived token");
    /// # let _ = builder;
    /// ```
    pub fn connect_to(mut self, url: impl Into<String>, token: impl Into<String>) -> Self {
        self.connection = Some(Connection::Url {
            url: url.into(),
            token: token.into(),
        });
        self
    }

    /// Connects as an app (add-on) of the Home Assistant Supervisor does: to the Supervisor's
    /// proxy ([`SUPERVISOR_URL`](crabode_client::SUPERVISOR_URL)), for an app whose `config.yaml`
    /// has `homeassistant_api: true`: on Unix over the app's socket in `SUPERVISOR_SOCKET` when
    /// that is set, otherwise with the token in `SUPERVISOR_TOKEN`. See
    /// [`Client::connect_to_supervisor`].
    ///
    /// The variables are read by [`build`](Self::build), which fails with
    /// [`BuildError::NoSupervisorToken`] when neither is set.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode::runtime::Runtime;
    ///
    /// let builder = Runtime::builder().connect_to_supervisor();
    /// # let _ = builder;
    /// ```
    pub fn connect_to_supervisor(mut self) -> Self {
        self.connection = Some(Connection::Supervisor);
        self
    }

    /// Connects as the environment says: to the server in `HASS_SERVER` when that is set, with
    /// the token in `HASS_TOKEN` or `HASS_TOKEN_FILE` (the variables that Home Assistant's own
    /// command-line tool uses), and otherwise through the Supervisor when `SUPERVISOR_SOCKET` or
    /// `SUPERVISOR_TOKEN` is set. An address that is set wins also where those are (the
    /// terminal and editor apps of Home Assistant have them). Which one was chosen is logged at info level,
    /// without the token. See
    /// [`env::HomeAssistant`](crate::env::HomeAssistant) for the rules.
    ///
    /// The token file is read now, once.
    ///
    /// # Errors
    ///
    /// [`EnvError`](crate::env::EnvError) if the environment does not say where Home
    /// Assistant is, or the token cannot be read.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use crabode::runtime::{AutomationResult, Runtime};
    ///
    /// async fn porch_light(_ha: crabode::Ha) -> AutomationResult {
    ///     Ok(())
    /// }
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// Runtime::builder()
    ///     .connect_from_env()?
    ///     .automation("porch_light", porch_light)
    ///     .build()?
    ///     .run()
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn connect_from_env(self) -> Result<Self, crate::env::EnvError> {
        let home_assistant = crate::env::HomeAssistant::from_env()?;
        match &home_assistant {
            crate::env::HomeAssistant::Supervisor { .. } => {
                tracing::info!(
                    source = "SUPERVISOR_TOKEN",
                    url = crabode_client::SUPERVISOR_URL,
                    "connecting through the Supervisor"
                );
            }
            #[cfg(unix)]
            crate::env::HomeAssistant::SupervisorSocket { path } => {
                tracing::info!(
                    source = "SUPERVISOR_SOCKET",
                    socket = %path.display(),
                    url = crabode_client::SUPERVISOR_URL,
                    "connecting through the Supervisor"
                );
            }
            crate::env::HomeAssistant::Url { url, .. } => {
                tracing::info!(
                    source = "HASS_SERVER",
                    server = %address_for_log(url),
                    "connecting to the server the environment names"
                );
            }
        }
        Ok(self.connect_from(home_assistant))
    }

    /// Connects as `home_assistant` says: [`connect_from_env`](Self::connect_from_env) with
    /// the answer in hand, for settings that do not come from the process's environment.
    pub fn connect_from(mut self, home_assistant: crate::env::HomeAssistant) -> Self {
        use crate::env::HomeAssistant;
        self.connection = Some(match home_assistant {
            HomeAssistant::Supervisor { token } => Connection::Url {
                url: crabode_client::SUPERVISOR_URL.to_owned(),
                token,
            },
            #[cfg(unix)]
            HomeAssistant::SupervisorSocket { path } => Connection::Socket { path },
            HomeAssistant::Url { url, token } => Connection::Url { url, token },
        });
        self
    }

    /// Connects through `connector` instead of to a URL. See [`Connector`].
    pub fn connector(mut self, connector: impl Connector) -> Self {
        self.connection = Some(Connection::Custom(Arc::new(connector)));
        self
    }

    /// The settings of the connections made by [`connect_to`](Self::connect_to) (the
    /// heartbeat, the largest message). A [`connector`](Self::connector) has its own.
    pub fn client_options(mut self, options: ClientOptions) -> Self {
        self.client_options = options;
        self
    }

    /// Registers an automation: a name, for the logs, and the function that is called
    /// with a fresh [`Ha`] every time the automation is started.
    ///
    /// The function is called once per generation, and again after the automation
    /// returned an error or panicked. Returning `Ok(())` ends the automation until the
    /// next generation. The error can be of any type that converts into [`BoxError`]; the
    /// usual return type is [`AutomationResult`].
    ///
    /// A closure is written `async |ha: Ha| { … }`. One that uses a value from outside clones it
    /// for every start: `move |ha: Ha| { let room = room.clone(); async move { … } }`.
    pub fn automation<F, Fut, E>(mut self, name: impl Into<String>, automation: F) -> Self
    where
        F: Fn(Ha) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), E>> + Send + 'static,
        E: Into<BoxError>,
    {
        let factory: Factory = Box::new(move |ha| {
            let run = automation(ha);
            Box::pin(async move { run.await.map_err(Into::into) })
        });
        self.automations.push(Automation {
            name: name.into().into(),
            factory,
        });
        self
    }

    /// The waits between connection attempts. Default: [`Backoff::RECONNECT`].
    ///
    /// The first attempt of a runtime is made at once. After a generation has ended the
    /// runtime waits before it connects again, the initial wait if the generation lasted
    /// [`reset_after`](Backoff::reset_after) or longer.
    pub fn reconnect_backoff(mut self, backoff: Backoff) -> Self {
        self.settings.reconnect = backoff;
        self
    }

    /// The waits before an automation that failed is started again. Default:
    /// [`Backoff::RESTART`]. Each automation has its own count, and every generation
    /// starts it from zero.
    pub fn restart_backoff(mut self, backoff: Backoff) -> Self {
        self.settings.restart = backoff;
        self
    }

    /// How long one connection attempt (connecting and authenticating) may take before
    /// it counts as failed. Default: 30 seconds.
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.settings.connect_timeout = timeout;
        self
    }

    /// While Home Assistant is still starting: how often to ask whether it is done.
    /// Default: 5 seconds.
    ///
    /// The runtime also subscribes to the event that Home Assistant fires when it has
    /// started, so with an administrator's token it does not depend on this. Other tokens
    /// are not allowed that subscription.
    pub fn startup_poll_interval(mut self, interval: Duration) -> Self {
        self.settings.startup_poll_interval = interval;
        self
    }

    /// Which entities the runtime follows: by default every entity the token may read. With
    /// [`SubscribeEntities::only`] or a [filter](SubscribeEntities::filtered), the state cache
    /// ([`Ha::get`], the waits, [`Ha::watch`]) holds only those, and every other entity reads as
    /// missing: a wait for one never ends, and the first read or watch of each logs a warning.
    /// For a large home, this is less to receive and to keep.
    ///
    /// `sun.sun` is always followed, because the sun waits ([`Ha::wait_for_sunrise`],
    /// [`Ha::wait_for_sunset`]) read it.
    ///
    /// ```
    /// use crabode::runtime::Runtime;
    /// use crabode::client::command::{EntityFilter, SubscribeEntities};
    ///
    /// let builder = Runtime::builder().entities(
    ///     SubscribeEntities::all().filtered(EntityFilter::new().include_domain("light")),
    /// );
    /// # let _ = builder;
    /// ```
    pub fn entities(mut self, entities: SubscribeEntities) -> Self {
        self.entities = entities.with("sun.sun");
        self
    }

    /// Whether service calls are only logged and not sent: `true` is
    /// [`Mode::DryRun`], `false` (the default) is [`Mode::Live`]. This is the mode of
    /// every automation that [`dry_run_for`](Self::dry_run_for) does not name, and it
    /// takes back what [`dry_run_except`](Self::dry_run_except) said.
    ///
    /// In dry-run mode an automation runs as it would, reads the real states and waits for
    /// the real changes, and every call it makes through [`Ha::call`] is written to the log
    /// instead of being sent. That is how an automation is tried out next to the one it
    /// replaces. See [`Caller`] for what exactly is logged and what a call returns then.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode::runtime::Runtime;
    ///
    /// // Every automation only logs what it would do.
    /// let builder = Runtime::builder().dry_run(true);
    /// # let _ = builder;
    /// ```
    pub fn dry_run(mut self, dry_run: bool) -> Self {
        let mode = if dry_run { Mode::DryRun } else { Mode::Live };
        self.caller_options = self.caller_options.with_mode(mode);
        self.live.clear();
        self
    }

    /// Dry-run mode for every automation but the ones named: they are live, and the others
    /// only log their service calls. That is how a program that was live before runs a new
    /// automation without risk, and how it is switched on later by adding its name.
    /// [`dry_run_for`](Self::dry_run_for) still has the last word for an automation it names.
    ///
    /// The order of the builder's calls does not matter, except between this and
    /// [`dry_run`](Self::dry_run), which both say what the automations are by default: the
    /// last of the two counts. [`build`](Self::build) fails with
    /// [`BuildError::UnknownAutomation`], which lists the names there are, if a name is not
    /// that of an automation. No automation named (an empty list) is [`dry_run(true)`](Self::dry_run).
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode::runtime::{AutomationResult, Runtime};
    /// use crabode::testing::FakeHa;
    ///
    /// async fn porch_light(_ha: crabode::Ha) -> AutomationResult {
    ///     Ok(())
    /// }
    /// async fn morning_routine(_ha: crabode::Ha) -> AutomationResult {
    ///     Ok(())
    /// }
    ///
    /// let runtime = Runtime::builder()
    ///     .connector(FakeHa::new().connector())
    ///     .automation("porch_light", porch_light)
    ///     .automation("morning_routine", morning_routine)
    ///     // Only the porch light is live.
    ///     .dry_run_except(["porch_light"])
    ///     .build()?;
    /// # let _ = runtime;
    /// # Ok::<(), crabode::runtime::BuildError>(())
    /// ```
    ///
    /// A name that no automation has is an error that says which names there are:
    ///
    /// ```
    /// use crabode::runtime::{BuildError, Runtime};
    /// use crabode::testing::FakeHa;
    ///
    /// let error = Runtime::builder()
    ///     .connector(FakeHa::new().connector())
    ///     .automation("porch_light", async |_ha| { Ok::<(), crabode::runtime::BoxError>(()) })
    ///     .dry_run_except(["porch_lite"])
    ///     .build()
    ///     .unwrap_err();
    /// assert!(matches!(error, BuildError::UnknownAutomation { name, known, .. }
    ///     if name == "porch_lite" && known == ["porch_light"]));
    /// ```
    pub fn dry_run_except<N: Into<String>>(mut self, live: impl IntoIterator<Item = N>) -> Self {
        self.caller_options = self.caller_options.with_mode(Mode::DryRun);
        self.live = live.into_iter().map(Into::into).collect();
        self
    }

    /// Sets the mode of one automation, the one registered under `name`, whatever
    /// [`dry_run`](Self::dry_run) says for the others. That is how a new automation runs
    /// in dry-run mode next to ones that are live (`dry_run_for("porch_light", true)`), or
    /// the other way round.
    ///
    /// The order of the builder's calls does not matter: it may come before the automation
    /// is registered. [`build`](Self::build) fails if there is no such automation. The
    /// last call for a name counts.
    pub fn dry_run_for(mut self, name: impl Into<String>, dry_run: bool) -> Self {
        self.dry_run_for.push((name.into(), dry_run));
        self
    }

    /// The [limit](crate::limit) on how fast an automation may call services, for every
    /// automation that [`call_limit_for`](Self::call_limit_for) does not name. The default
    /// is a burst of 100 calls and one more call every second; [`CallLimit::unlimited`]
    /// turns the safety net off.
    ///
    /// Each automation has a bucket of its own, which lasts as long as the program runs:
    /// restarts of the automation and reconnects do not refill it.
    pub fn call_limit(mut self, limit: CallLimit) -> Self {
        self.call_limit = limit;
        self
    }

    /// The [limit](crate::limit) of one automation, the one registered under `name`. Like
    /// [`dry_run_for`](Self::dry_run_for): the order of calls does not matter, and an
    /// unknown name is an error from [`build`](Self::build).
    pub fn call_limit_for(mut self, name: impl Into<String>, limit: CallLimit) -> Self {
        self.call_limit_for.push((name.into(), limit));
        self
    }

    /// How service calls are sent: how many of the program's own calls are remembered and for
    /// how long.
    ///
    /// The [mode](CallerOptions::mode) in the options can only make the runtime safer: `DryRun`
    /// makes dry-run the default for every automation (like [`dry_run(true)`](Self::dry_run),
    /// except that the names given to [`dry_run_except`](Self::dry_run_except) stay live, and
    /// [`dry_run_for`](Self::dry_run_for) still decides for the automations it names); `Live`
    /// changes nothing.
    ///
    /// The [`limit`](CallerOptions::limit) in the options is not used by a runtime: each
    /// automation gets its limit from [`call_limit`](Self::call_limit) and
    /// [`call_limit_for`](Self::call_limit_for).
    pub fn caller_options(mut self, options: CallerOptions) -> Self {
        let mode = if options.mode == Mode::DryRun {
            Mode::DryRun
        } else {
            self.caller_options.mode
        };
        self.caller_options = options.with_mode(mode);
        self
    }

    /// The store that automations keep their little state in ([`Ha::store`]): usually
    /// [`Store::open`] on a file, so that the state survives a restart of the program.
    /// `None` is the default, a store in memory.
    ///
    /// Without this, automations get a store in memory: it lasts across reconnects, and is
    /// empty again when the program starts.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode::Store;
    /// use crabode::runtime::Runtime;
    ///
    /// // A program that may or may not be given a file: `Option<Store>` goes in as it is.
    /// let store: Option<Store> = Some(Store::in_memory());
    /// let builder = Runtime::builder().store(store);
    /// # let _ = builder;
    /// ```
    pub fn store(mut self, store: impl Into<Option<Store>>) -> Self {
        self.store = store.into();
        self
    }

    /// The clock that automations read the time from ([`Ha::now`], [`Ha::sleep_until`],
    /// [`Ha::wait_for_time`]). By default it is the [connector's](Connector::clock) (a
    /// `FakeHa` has one) or else the system clock.
    pub fn clock(mut self, clock: Clock) -> Self {
        self.clock = Some(clock);
        self
    }

    /// Checks the settings and builds the runtime. Nothing is connected yet.
    ///
    /// # Errors
    ///
    /// If it was not told how to connect, two automations have the same name, a setting
    /// for one automation names one that does not exist
    /// ([`dry_run_for`](Self::dry_run_for), [`dry_run_except`](Self::dry_run_except),
    /// [`call_limit_for`](Self::call_limit_for): the error lists the names there are), the
    /// program is to connect as an app and has no token
    /// ([`connect_to_supervisor`](Self::connect_to_supervisor)), or a setting makes no sense (a
    /// wait of zero).
    pub fn build(self) -> Result<Runtime, BuildError> {
        let connector: Arc<dyn Connector> = match self.connection {
            None => return Err(BuildError::NoConnection),
            Some(Connection::Custom(connector)) => connector,
            Some(Connection::Url { url, token }) => Arc::new(UrlConnector {
                url,
                token,
                options: self.client_options,
            }),
            #[cfg(unix)]
            Some(Connection::Socket { path }) => Arc::new(SocketConnector {
                path,
                options: self.client_options,
            }),
            Some(Connection::Supervisor) => {
                supervisor_connector(|name| std::env::var_os(name), self.client_options)?
            }
        };
        let mut names = BTreeSet::new();
        for automation in &self.automations {
            if !names.insert(&*automation.name) {
                return Err(BuildError::DuplicateAutomation {
                    name: automation.name.to_string(),
                });
            }
        }
        let clock = self
            .clock
            .or_else(|| connector.clock())
            .unwrap_or_else(Clock::system);
        for (setting, unknown) in [
            (
                "`dry_run_for`",
                self.dry_run_for
                    .iter()
                    .map(|(name, _)| name)
                    .collect::<Vec<_>>(),
            ),
            ("`dry_run_except`", self.live.iter().collect::<Vec<_>>()),
            (
                "`call_limit_for`",
                self.call_limit_for
                    .iter()
                    .map(|(name, _)| name)
                    .collect::<Vec<_>>(),
            ),
        ] {
            if let Some(name) = unknown
                .into_iter()
                .find(|name| !names.contains(name.as_str()))
            {
                return Err(BuildError::UnknownAutomation {
                    setting,
                    name: name.clone(),
                    known: self
                        .automations
                        .iter()
                        .map(|automation| automation.name.to_string())
                        .collect(),
                });
            }
        }
        // The last setting for a name counts, and what is named beats what is general.
        let modes: Vec<Mode> = self
            .automations
            .iter()
            .map(|automation| {
                self.dry_run_for
                    .iter()
                    .rev()
                    .find(|(name, _)| *name == *automation.name)
                    .map_or_else(
                        || {
                            if self.live.iter().any(|name| *name == *automation.name) {
                                Mode::Live
                            } else {
                                self.caller_options.mode
                            }
                        },
                        |(_, dry_run)| if *dry_run { Mode::DryRun } else { Mode::Live },
                    )
            })
            .collect();
        // One bucket per automation for as long as the program runs.
        let limiters: Vec<Arc<Limiter>> = self
            .automations
            .iter()
            .map(|automation| {
                let limit = self
                    .call_limit_for
                    .iter()
                    .rev()
                    .find(|(name, _)| *name == *automation.name)
                    .map_or(self.call_limit, |(_, limit)| *limit);
                Limiter::new(Some(Arc::clone(&automation.name)), limit)
            })
            .collect();
        let settings = self.settings;
        settings.reconnect.check("reconnect backoff")?;
        settings.restart.check("restart backoff")?;
        for (setting, value) in [
            ("connect timeout", settings.connect_timeout),
            ("startup poll interval", settings.startup_poll_interval),
        ] {
            if value.is_zero() {
                return Err(BuildError::InvalidSetting {
                    setting,
                    reason: "it must not be zero",
                });
            }
        }
        Ok(Runtime {
            connector,
            automations: self.automations.into(),
            settings,
            caller_options: self.caller_options,
            modes,
            limiters,
            caller: OnceLock::new(),
            store: self.store.unwrap_or_else(Store::in_memory),
            clock,
            entities: self.entities,
            #[cfg(feature = "mqtt")]
            mqtt: self.mqtt,
            #[cfg(feature = "mqtt")]
            mqtt_policy: self.mqtt_policy,
            #[cfg(feature = "mqtt")]
            mqtt_owner: None,
            #[cfg(feature = "mqtt")]
            mqtt_failure: None,
            #[cfg(feature = "mqtt")]
            mqtt_late: None,
        })
    }
}

impl fmt::Debug for RuntimeBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Not the connection: it holds the token.
        f.debug_struct("RuntimeBuilder")
            .field("automations", &names(&self.automations))
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

fn names(automations: &[Automation]) -> Vec<&str> {
    automations
        .iter()
        .map(|automation| &*automation.name)
        .collect()
}

/// Runs automations against one Home Assistant. See the [module documentation](self).
pub struct Runtime {
    connector: Arc<dyn Connector>,
    automations: Arc<[Automation]>,
    settings: Settings,
    caller_options: CallerOptions,
    /// The mode of each automation, in the order of `automations`.
    modes: Vec<Mode>,
    /// The bucket of each automation, in the order of `automations`. They are made once,
    /// so that restarts and later generations take from the same one.
    limiters: Vec<Arc<Limiter>>,
    /// The caller of the first generation. Every later one is made from it, with the new
    /// connection, so that the calls the program made are remembered across reconnects.
    caller: OnceLock<Caller>,
    store: Store,
    clock: Clock,
    entities: SubscribeEntities,
    /// What the builder was told about MQTT, until `run_until` has started it.
    #[cfg(feature = "mqtt")]
    mqtt: Option<MqttSource>,
    #[cfg(feature = "mqtt")]
    mqtt_policy: MqttPolicy,
    /// The MQTT connection, once started.
    #[cfg(feature = "mqtt")]
    mqtt_owner: Option<Arc<crabode_mqtt::entities::EntitiesOwner>>,
    /// Why there is no MQTT connection, when it was asked for and could not be started.
    #[cfg(feature = "mqtt")]
    mqtt_failure: Option<Arc<str>>,
    /// The result of the setup that goes on in the background, when it was not waited for.
    #[cfg(feature = "mqtt")]
    mqtt_late: Option<Arc<crate::ha::LateMqtt>>,
}

impl fmt::Debug for Runtime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime")
            .field("automations", &names(&self.automations))
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

/// How one connection ended, as far as the loop in [`Runtime::run_until`] cares.
enum Outcome {
    /// The shutdown future resolved.
    Shutdown,
    /// No generation came of it.
    Failed,
    /// A generation ran, for this long.
    Ended { lasted: Duration },
}

/// What Home Assistant says about itself in `get_config`, as far as it is used.
struct CoreConfig {
    time_zone: Option<String>,
}

/// Why a connection did not get as far as a generation. Every case is tried again.
#[derive(Debug, thiserror::Error)]
enum SetupError {
    #[error("asking Home Assistant for its state failed: {0}")]
    Config(#[source] CallError),
    #[error("Home Assistant's answer to `get_config` has no `state`")]
    NoState,
    #[error("{0}")]
    States(#[source] crate::Error),
}

impl Runtime {
    /// Starts building a runtime.
    pub fn builder() -> RuntimeBuilder {
        RuntimeBuilder {
            connection: None,
            client_options: ClientOptions::default(),
            automations: Vec::new(),
            settings: Settings {
                reconnect: Backoff::RECONNECT,
                restart: Backoff::RESTART,
                connect_timeout: Duration::from_secs(30),
                startup_poll_interval: Duration::from_secs(5),
            },
            caller_options: CallerOptions::default(),
            dry_run_for: Vec::new(),
            live: Vec::new(),
            call_limit: CallLimit::default(),
            call_limit_for: Vec::new(),
            store: None,
            clock: None,
            entities: SubscribeEntities::all(),
            #[cfg(feature = "mqtt")]
            mqtt: None,
            #[cfg(feature = "mqtt")]
            mqtt_policy: MqttPolicy::default(),
        }
    }

    /// Runs until the process is told to stop: SIGTERM or SIGINT (Ctrl-C) on Unix,
    /// Ctrl-C elsewhere. Otherwise like [`run_until`](Self::run_until).
    ///
    /// # Errors
    ///
    /// As [`run_until`](Self::run_until), and if the signal handlers cannot be installed.
    ///
    /// # Cancel safety
    ///
    /// As [`run_until`](Self::run_until): dropping the future stops the runtime.
    pub async fn run(self) -> Result<(), RunError> {
        let signal = signals::install().map_err(RunError::Signals)?;
        self.run_until(signal).await
    }

    /// Runs the automations until `shutdown` resolves, reconnecting for as long as it
    /// takes. See the [module documentation](self).
    ///
    /// When `shutdown` resolves, every automation and every task is cancelled, the
    /// connection is closed, and this returns `Ok(())`. Dropping the returned future
    /// stops everything as well, without waiting for it.
    ///
    /// # Errors
    ///
    /// If Home Assistant rejects the access token ([`ConnectError::AuthInvalid`]), or the
    /// URL or the client settings are wrong ([`ConnectError::InvalidUrl`],
    /// [`ConnectError::InvalidOptions`], [`ConnectError::TlsNotEnabled`]). These are not
    /// tried again: the answer would be the same, and Home Assistant counts and reports
    /// failed logins and can ban the address they come from. This also ends a runtime
    /// that has been running, when its token is rejected on a reconnect.
    ///
    /// Every other failure to connect is logged and tried again, for as long as it takes.
    ///
    /// With the cargo feature `mqtt`, and under [`MqttPolicy::Required`], also
    /// [`RunError::Mqtt`] when the MQTT client has given up and [`RunError::MqttSetup`] when
    /// MQTT from the environment could not be started.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future is the same as `shutdown` resolving, without the wait: the
    /// automations and their tasks are cancelled and the connection is closed, but nothing is
    /// waited for, and the program's MQTT connection is not told to say `offline` (its last
    /// will does that, when the connection ends).
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode::runtime::{AutomationResult, Runtime};
    /// use crabode::testing::FakeHa;
    ///
    /// async fn porch_light(ha: crabode::Ha) -> AutomationResult {
    ///     ha.sleep(std::time::Duration::from_secs(1)).await;
    ///     Ok(())
    /// }
    ///
    /// let fake = FakeHa::new();
    /// let runtime = Runtime::builder()
    ///     .connector(fake.connector())
    ///     .automation("porch_light", porch_light)
    ///     .build()?;
    /// // In a program: `runtime.run().await?`, which stops at SIGTERM or Ctrl-C.
    /// let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    /// let running = tokio::spawn(runtime.run_until(async { stopped.await.ok(); }));
    /// tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    /// stop.send(()).ok();
    /// running.await??;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run_until<S: Future>(self, shutdown: S) -> Result<(), RunError> {
        #[cfg(feature = "mqtt")]
        {
            self.run_until_with(shutdown, supervisor_connection).await
        }
        #[cfg(not(feature = "mqtt"))]
        self.run_loop(shutdown).await
    }

    /// `run_until`, with the way to get the connection to the Supervisor's broker given.
    #[cfg(feature = "mqtt")]
    async fn run_until_with<S, F, Fut>(mut self, shutdown: S, connection: F) -> Result<(), RunError>
    where
        S: Future,
        F: FnMut(String) -> Fut,
        Fut: Future<Output = Result<MqttConnection, crabode_mqtt::supervisor::SupervisorError>>,
    {
        let mut shutdown = pin!(shutdown);
        if let Some(source) = self.mqtt.take() {
            let optional = self.mqtt_policy == MqttPolicy::Optional;
            let (waiting_sender, mut waiting) = tokio::sync::oneshot::channel::<()>();
            let mut waiting_sender = Some(waiting_sender);
            let lookup = |name: &str| std::env::var_os(name);
            let mut setup = Box::pin(start_mqtt(
                source,
                &lookup,
                self.settings.reconnect,
                || {
                    if let Some(sender) = waiting_sender.take() {
                        sender.send(()).ok();
                    }
                },
                connection,
            ));
            let started = tokio::select! {
                biased;
                _ = shutdown.as_mut() => return Ok(()),
                started = setup.as_mut() => started,
                Ok(()) = &mut waiting, if optional => {
                    tracing::warn!("MQTT is not available yet; starting the automations without it");
                    return Box::pin(self.run_with_late_mqtt(setup, shutdown)).await;
                }
            };
            match started {
                Ok(owner) => self.mqtt_owner = Some(owner),
                Err(error) if optional => {
                    tracing::error!(%error, "MQTT could not be started; running without it");
                    self.mqtt_failure = Some(error.to_string().into());
                }
                Err(error) => {
                    tracing::error!(%error, "MQTT could not be started; stopping");
                    return Err(RunError::MqttSetup(error));
                }
            }
        }
        if let Some(entities) = self.mqtt_owner.clone() {
            return self.run_with_mqtt(entities, shutdown).await;
        }
        self.run_loop(shutdown).await
    }

    /// `run_until` under [`MqttPolicy::Optional`] while the setup of MQTT is still waiting
    /// for its broker: the automations run, and the setup goes on beside them.
    #[cfg(feature = "mqtt")]
    async fn run_with_late_mqtt<S, P>(mut self, setup: P, shutdown: S) -> Result<(), RunError>
    where
        S: Future,
        P: Future<Output = Result<Arc<crabode_mqtt::entities::EntitiesOwner>, MqttSetupError>>,
    {
        let late = Arc::new(crate::ha::LateMqtt::default());
        let owner = OnceLock::new();
        self.mqtt_late = Some(Arc::clone(&late));
        let targets: Vec<(Arc<str>, Mode)> = self
            .automations
            .iter()
            .zip(&self.modes)
            .map(|(automation, mode)| (Arc::clone(&automation.name), *mode))
            .collect();
        let background = async {
            match setup.await {
                Ok(started) => {
                    tracing::info!("MQTT started");
                    owner.set(Arc::clone(&started)).ok();
                    late.set(Ok(entities_by_name(&started, targets.iter().cloned())))
                        .ok();
                    let reason = closed(&started).await;
                    tracing::error!(%reason, "the MQTT connection ended; running on without it");
                }
                Err(error) => {
                    tracing::error!(%error, "MQTT could not be started; running without it");
                    late.set(Err(error.to_string().into())).ok();
                }
            }
            std::future::pending::<std::convert::Infallible>().await
        };
        let result = tokio::select! {
            result = self.run_loop(shutdown) => result,
            never = background => match never {},
        };
        if let Some(started) = owner.get()
            && let Err(error) = started.shutdown().await
        {
            tracing::warn!(%error, "could not say offline over MQTT");
        }
        result
    }

    /// `run_until` with an MQTT connection beside it: it ends the run if the client gives
    /// up (under [`MqttPolicy::Required`]), and says `offline` when the run ends in any
    /// other way.
    #[cfg(feature = "mqtt")]
    async fn run_with_mqtt<S: Future>(
        self,
        entities: Arc<crabode_mqtt::entities::EntitiesOwner>,
        shutdown: S,
    ) -> Result<(), RunError> {
        let policy = self.mqtt_policy;
        let mut run = pin!(self.run_loop(shutdown));
        let result = tokio::select! {
            result = run.as_mut() => result,
            reason = closed(&entities) => {
                if policy == MqttPolicy::Required {
                    tracing::error!(%reason, "the MQTT connection ended; stopping");
                    return Err(RunError::Mqtt(reason));
                }
                tracing::error!(%reason, "the MQTT connection ended; running on without it");
                return run.await;
            }
        };
        // Whatever ended the run, the entities are not available any more.
        if let Err(error) = entities.shutdown().await {
            tracing::warn!(%error, "could not say offline over MQTT");
        }
        result
    }

    async fn run_loop<S: Future>(self, shutdown: S) -> Result<(), RunError> {
        let mut shutdown = pin!(shutdown);
        let mut failures = Failures::new(self.settings.reconnect);
        let mut generation: u64 = 0;
        loop {
            let connecting =
                tokio::time::timeout(self.settings.connect_timeout, self.connector.connect());
            let connected = tokio::select! {
                biased;
                _ = shutdown.as_mut() => return Ok(()),
                connected = connecting => connected,
            };
            let outcome = match connected {
                Ok(Ok(client)) => {
                    let outcome = self
                        .on_connection(&client, &mut generation, shutdown.as_mut())
                        .await;
                    // Whatever happened: nothing is sent over this connection any more.
                    client.close();
                    client.closed().await;
                    outcome
                }
                Ok(Err(error)) if is_final(&error) => {
                    tracing::error!(%error, "cannot connect to Home Assistant; giving up");
                    return Err(RunError::Connect(error));
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error, "could not connect to Home Assistant");
                    Outcome::Failed
                }
                Err(_) => {
                    tracing::warn!(
                        timeout = ?self.settings.connect_timeout,
                        "connecting to Home Assistant took too long",
                    );
                    Outcome::Failed
                }
            };
            let delay = match outcome {
                Outcome::Shutdown => return Ok(()),
                Outcome::Failed => failures.failed_after(Duration::ZERO),
                Outcome::Ended { lasted } => failures.failed_after(lasted),
            };
            tracing::info!(retry_in = ?delay, "connecting to Home Assistant again after a wait");
            tokio::select! {
                biased;
                _ = shutdown.as_mut() => return Ok(()),
                () = tokio::time::sleep(delay) => {}
            }
        }
    }

    /// Everything that happens on one connection: waiting for Home Assistant to be
    /// ready, the snapshot, and the generation. The caller closes the connection.
    async fn on_connection<S: Future>(
        &self,
        client: &Client,
        generation: &mut u64,
        mut shutdown: Pin<&mut S>,
    ) -> Outcome {
        tracing::debug!(
            ha_version = client.ha_version(),
            "connected to Home Assistant"
        );
        let set_up = tokio::select! {
            biased;
            _ = shutdown.as_mut() => return Outcome::Shutdown,
            set_up = self.set_up(client) => set_up,
        };
        let (states, config) = match set_up {
            Ok(set_up) => set_up,
            Err(error) => {
                tracing::warn!(%error, "the connection to Home Assistant did not get as far as starting the automations");
                return Outcome::Failed;
            }
        };
        *generation += 1;
        self.generation(*generation, client, states, config, shutdown)
            .await
    }

    /// Waits until Home Assistant is running, then takes the snapshot of the states.
    async fn set_up(&self, client: &Client) -> Result<(LiveStates, CoreConfig), SetupError> {
        let config = self.running(client).await?;
        let states = LiveStates::start_with(client, &self.entities)
            .await
            .map_err(SetupError::States)?;
        Ok((states, config))
    }

    /// Returns when Home Assistant reports the state `RUNNING`.
    async fn running(&self, client: &Client) -> Result<CoreConfig, SetupError> {
        // Subscribed before the first look, so that the end of the startup cannot fall
        // between the look and the subscription. Only administrators may subscribe to this
        // event; for everyone else, asking again from time to time has to do.
        let subscribed = client
            .subscribe(
                "subscribe_events",
                json!({"event_type": "homeassistant_started"}),
            )
            .await;
        let mut started: Option<Subscription> = match subscribed {
            Ok(started) => Some(started),
            Err(CallError::Refused(refusal)) => {
                tracing::debug!(
                    code = %refusal.code,
                    "not allowed to subscribe to `homeassistant_started`; asking instead",
                );
                None
            }
            Err(error) => return Err(SetupError::Config(error)),
        };
        let mut said_so = false;
        loop {
            let config = client
                .call("get_config", Value::Null)
                .await
                .map_err(SetupError::Config)?;
            let state = config
                .get("state")
                .and_then(Value::as_str)
                .ok_or(SetupError::NoState)?;
            if state == "RUNNING" {
                let time_zone = config.get("time_zone").and_then(Value::as_str);
                return Ok(CoreConfig {
                    time_zone: time_zone.map(str::to_owned),
                });
            }
            if !said_so {
                tracing::info!(
                    state,
                    "Home Assistant is not running yet; waiting until it has started",
                );
                said_so = true;
            }
            let event = async {
                match &mut started {
                    Some(started) => started.next().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                event = event => {
                    if event.is_none() {
                        // The connection ended; the next `get_config` says how.
                        started = None;
                    }
                }
                () = tokio::time::sleep(self.settings.startup_poll_interval) => {}
            }
        }
    }

    /// One generation: starts every automation, waits for the feed to end or for the
    /// shutdown, and returns when every task is gone and the connection is closed.
    async fn generation<S: Future>(
        &self,
        number: u64,
        client: &Client,
        states: LiveStates,
        config: CoreConfig,
        shutdown: Pin<&mut S>,
    ) -> Outcome {
        let tasks = Tasks::new(self.automations.len());
        // If this future is dropped (the caller stopped waiting for `run_until`), the
        // tasks must not outlive it.
        let _stop = StopOnDrop {
            tasks: Arc::clone(&tasks),
            client: client.clone(),
        };
        let entities = states.read(crate::cache::StateCache::len);
        let base = self
            .caller
            .get_or_init(|| Caller::with_options(client.clone(), self.caller_options.clone()))
            .with_client(client.clone());
        // One caller per automation: its mode and its bucket, the program's memory.
        let callers: Vec<Caller> = self
            .modes
            .iter()
            .zip(&self.limiters)
            .map(|(mode, limiter)| {
                base.with_mode(*mode)
                    .with_limiter(Arc::clone(limiter))
                    .with_states(states.clone())
            })
            .collect();
        let dry_run: Vec<&str> = self
            .automations
            .iter()
            .zip(&self.modes)
            .filter(|(_, mode)| **mode == Mode::DryRun)
            .map(|(automation, _)| &*automation.name)
            .collect();
        let generation = Arc::new(Generation {
            number,
            client: client.clone(),
            states: states.clone(),
            tasks: Arc::clone(&tasks),
            zone: resolve_time_zone(config.time_zone.as_deref()),
            time_zone: config.time_zone,
            clock: self.clock.clone(),
            store: self.store.clone(),
            #[cfg(feature = "mqtt")]
            mqtt: match (&self.mqtt_late, &self.mqtt_owner, &self.mqtt_failure) {
                (Some(late), _, _) => Mqtt::Late(Arc::clone(late)),
                (None, Some(entities), _) => Mqtt::Entities(entities_by_name(
                    entities,
                    self.automations
                        .iter()
                        .zip(&self.modes)
                        .map(|(automation, mode)| (Arc::clone(&automation.name), *mode)),
                )),
                (None, None, Some(failure)) => Mqtt::Failed(Arc::clone(failure)),
                (None, None, None) => Mqtt::NotConfigured,
            },
        });
        tracing::info!(
            generation = number,
            ha_version = client.ha_version(),
            entities,
            automations = self.automations.len(),
            dry_run = dry_run.len() == self.automations.len() && !dry_run.is_empty(),
            dry_run_automations = ?dry_run,
            "generation started",
        );
        let started = Instant::now();
        for (index, caller) in callers.into_iter().enumerate() {
            let supervisor = supervise(
                Arc::clone(&self.automations),
                index,
                Arc::clone(&generation),
                caller,
                self.settings.restart,
            );
            tasks.spawn(None, supervisor);
        }
        // The supervisors have their own.
        drop(generation);

        let end = tokio::select! {
            biased;
            _ = shutdown => None,
            end = states.ended() => Some(end),
        };
        let lasted = started.elapsed();

        // Cancelled first, closed second: a task that is waiting for an answer is dropped
        // without seeing the connection close. Neither of the two waits.
        tasks.close();
        client.close();
        gone(&tasks, number).await;
        client.closed().await;
        if let Some(reason) = end {
            tracing::warn!(generation = number, %reason, ?lasted, "generation ended");
            Outcome::Ended { lasted }
        } else {
            tracing::info!(
                generation = number,
                ?lasted,
                "generation ended: shutting down"
            );
            Outcome::Shutdown
        }
    }
}

/// What the Supervisor gave for MQTT: the connector and the options of the client.
#[cfg(feature = "mqtt")]
type MqttConnection = (Box<dyn crabode_mqtt::Connect>, crabode_mqtt::Options);

/// Asks the Supervisor for its MQTT service.
#[cfg(feature = "mqtt")]
async fn supervisor_connection(
    client_id: String,
) -> Result<MqttConnection, crabode_mqtt::supervisor::SupervisorError> {
    let service = crabode_mqtt::supervisor::MqttService::fetch().await?;
    Ok((service.connector()?, service.options(client_id)))
}

/// The entities of each automation, in its own mode; the connection underneath is shared.
#[cfg(feature = "mqtt")]
fn entities_by_name(
    owner: &crabode_mqtt::entities::EntitiesOwner,
    automations: impl IntoIterator<Item = (Arc<str>, Mode)>,
) -> HashMap<Arc<str>, crabode_mqtt::entities::Entities> {
    automations
        .into_iter()
        .map(|(name, mode)| (name, owner.with_dry_run(mode == Mode::DryRun)))
        .collect()
}

/// Resolves when the client of `entities` has ended for good.
#[cfg(feature = "mqtt")]
async fn closed(entities: &crabode_mqtt::entities::EntitiesOwner) -> crabode_mqtt::CloseReason {
    let mut state = entities.watch_state();
    loop {
        if let crabode_mqtt::ConnectionState::Closed(reason) = &*state.borrow_and_update() {
            return reason.clone();
        }
        if state.changed().await.is_err() {
            return crabode_mqtt::CloseReason::Abandoned;
        }
    }
}

/// Starts the MQTT client a builder asked for. `lookup` reads the environment, and
/// `on_wait` is called whenever the setup waits for the broker to turn up.
#[cfg(feature = "mqtt")]
async fn start_mqtt<Fut>(
    source: MqttSource,
    lookup: &(dyn Fn(&str) -> Option<std::ffi::OsString> + Sync),
    backoff: Backoff,
    on_wait: impl FnMut(),
    mut connection: impl FnMut(String) -> Fut,
) -> Result<Arc<crabode_mqtt::entities::EntitiesOwner>, MqttSetupError>
where
    Fut: Future<Output = Result<MqttConnection, crabode_mqtt::supervisor::SupervisorError>>,
{
    use crabode_mqtt::env::Broker;

    let (entities, client_id, from_supervisor) = match source {
        MqttSource::Owner(owner) => return Ok(owner),
        MqttSource::Supervisor {
            entities,
            client_id,
        } => (entities, client_id, true),
        MqttSource::Environment {
            entities,
            client_id,
        } => {
            let app = broker_is_the_supervisors(lookup);
            (entities, client_id, app)
        }
    };
    tracing::info!(
        source = if from_supervisor {
            "the Supervisor"
        } else {
            "MQTT_HOST and the variables beside it"
        },
        "starting MQTT"
    );
    let owner = if from_supervisor {
        let (connector, options) =
            fetch_with_retry(backoff, || connection(client_id.clone()), on_wait).await?;
        entities.start(connector, options)?
    } else {
        let broker = Broker::from_lookup("MQTT", lookup)?;
        entities.start(broker.connector()?, broker.options(client_id))?
    };
    Ok(Arc::new(owner))
}

/// Whether asking the Supervisor for the broker again can end differently: it could not be
/// reached or was slow, it failed (5xx), or no app provides a broker *yet* (400 "Service not
/// enabled": the broker app has not started, which is usual at boot). Not a missing token, a
/// refusal (403: `config.yaml` does not ask for the service), an answer that cannot be read,
/// or TLS that this build lacks.
#[cfg(feature = "mqtt")]
fn is_transient(error: &crabode_mqtt::supervisor::SupervisorError) -> bool {
    use crabode_mqtt::supervisor::SupervisorError;
    match error {
        SupervisorError::Io(_) | SupervisorError::Timeout => true,
        SupervisorError::Refused { status, message } => {
            *status >= 500
                || (*status == 400
                    && message
                        .as_deref()
                        .is_some_and(|text| text.to_ascii_lowercase().contains("not enabled")))
        }
        _ => false,
    }
}

/// Runs `fetch` until it succeeds or fails in a way that waiting does not fix, waiting
/// between the tries as `backoff` says, like the connection to Home Assistant.
#[cfg(feature = "mqtt")]
async fn fetch_with_retry<T, F, Fut>(
    backoff: Backoff,
    mut fetch: F,
    mut on_wait: impl FnMut(),
) -> Result<T, crabode_mqtt::supervisor::SupervisorError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, crabode_mqtt::supervisor::SupervisorError>>,
{
    let mut failures = Failures::new(backoff);
    loop {
        let began = Instant::now();
        match fetch().await {
            Err(error) if is_transient(&error) => {
                let delay = failures.failed_after(began.elapsed());
                tracing::warn!(%error, ?delay, "no MQTT broker from the Supervisor yet; trying again");
                on_wait();
                tokio::time::sleep(delay).await;
            }
            result => return result,
        }
    }
}

/// Whether the broker is the Supervisor's: `SUPERVISOR_TOKEN` or, on Unix, `SUPERVISOR_SOCKET`
/// is set and `MQTT_HOST` is not.
/// A host that is set wins, as `HASS_SERVER` does.
#[cfg(feature = "mqtt")]
fn broker_is_the_supervisors(lookup: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    let set =
        |name: &str| lookup(name).is_some_and(|value| !value.to_string_lossy().trim().is_empty());
    let app = set(crabode_client::SUPERVISOR_TOKEN_VARIABLE)
        || (cfg!(unix) && set(crabode_client::SUPERVISOR_SOCKET_VARIABLE));
    app && !set("MQTT_HOST")
}

/// The scheme and the host (with the port) of `url`: nothing of a user name, a password, a
/// path or a query.
fn address_for_log(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    if scheme.is_empty() {
        host.to_owned()
    } else {
        format!("{scheme}://{host}")
    }
}

/// How an app reaches the Supervisor, as `lookup` reads its environment: over the socket in
/// `SUPERVISOR_SOCKET` on Unix, otherwise with the token in `SUPERVISOR_TOKEN`.
fn supervisor_connector(
    lookup: impl Fn(&str) -> Option<std::ffi::OsString>,
    options: ClientOptions,
) -> Result<Arc<dyn Connector>, BuildError> {
    #[cfg(unix)]
    if let Some(path) = lookup(crabode_client::SUPERVISOR_SOCKET_VARIABLE)
        .map(|value| match value.to_str() {
            Some(text) => std::path::PathBuf::from(text.trim()),
            None => std::path::PathBuf::from(value),
        })
        .filter(|path| !path.as_os_str().is_empty())
    {
        return Ok(Arc::new(SocketConnector { path, options }));
    }
    let token = supervisor_token(lookup(crabode_client::SUPERVISOR_TOKEN_VARIABLE))?;
    Ok(Arc::new(UrlConnector {
        url: crabode_client::SUPERVISOR_URL.to_owned(),
        token,
        options,
    }))
}

/// The token of the Supervisor from the value of `SUPERVISOR_TOKEN`: trimmed, and not empty.
fn supervisor_token(value: Option<std::ffi::OsString>) -> Result<String, BuildError> {
    let value = value.ok_or(BuildError::NoSupervisorToken)?;
    let value = value
        .into_string()
        .map_err(|_| BuildError::SupervisorTokenNotUtf8)?;
    let token = value.trim();
    if token.is_empty() {
        return Err(BuildError::NoSupervisorToken);
    }
    Ok(token.to_owned())
}
/// The connection errors that trying again cannot fix.
fn is_final(error: &ConnectError) -> bool {
    matches!(
        error,
        ConnectError::AuthInvalid { .. }
            | ConnectError::NoSupervisorToken
            | ConnectError::InvalidUrl { .. }
            | ConnectError::InvalidOptions { .. }
            | ConnectError::TlsNotEnabled { .. }
    )
}

/// Cancels the tasks of a generation and closes its connection when dropped. Harmless
/// after the generation has done both itself.
struct StopOnDrop {
    tasks: Arc<Tasks>,
    client: Client,
}

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.tasks.close();
        self.client.close();
    }
}

/// Waits until every task of an ended generation is gone, however long it takes: the
/// next generation must not start next to a task of this one.
async fn gone(tasks: &Tasks, generation: u64) {
    /// How often to say that it is still waiting.
    const REMINDER: Duration = Duration::from_secs(10);
    let mut gone = pin!(tasks.gone());
    while tokio::time::timeout(REMINDER, gone.as_mut()).await.is_err() {
        tracing::warn!(
            generation,
            tasks = tasks.alive(),
            "still waiting for the tasks of the ended generation to stop; a task that never waits cannot be cancelled",
        );
    }
}

/// Runs one automation for one generation: starts it, and starts it again after a backoff
/// whenever it failed. Ends when the automation returns `Ok(())`; cancelled with the
/// generation.
async fn supervise(
    automations: Arc<[Automation]>,
    index: usize,
    generation: Arc<Generation>,
    caller: Caller,
    backoff: Backoff,
) {
    let automation = &automations[index];
    let name = &automation.name;
    let number = generation.number;
    let mut failures = Failures::new(backoff);
    loop {
        let run = generation.tasks.begin_run(index);
        let span = tracing::info_span!("automation", name = %name, generation = number);
        let ha = Ha::new(
            Arc::clone(name),
            run,
            Arc::clone(&generation),
            caller.clone(),
            span.clone(),
        );
        tracing::info!(
            automation = %name,
            generation = number,
            start = run.number,
            dry_run = ha.is_dry_run(),
            "automation started"
        );
        let started = Instant::now();
        // Inside the block, so that a panic in the function itself, before there is a
        // future, is caught as well.
        let outcome = AssertUnwindSafe(async { (automation.factory)(ha).await })
            .catch_unwind()
            .instrument(span)
            .await;
        let ran = started.elapsed();

        let mut starting = false;
        let failure = match outcome {
            Ok(Ok(())) => {
                tracing::info!(automation = %name, generation = number, "automation finished");
                // Its tasks stay: they belong to the generation now.
                return;
            }
            Ok(Err(error)) => {
                starting = is_mqtt_starting(error.as_ref());
                Failure::Error(error_text(error.as_ref()))
            }
            Err(panic) => Failure::Panic(panic_message(panic.as_ref()).to_owned()),
        };
        if generation.client.close_reason().is_some() || generation.states.is_stale() {
            // Most likely a call that failed because the connection is gone. The
            // generation is about to cancel this task, and the next one starts the
            // automation afresh: no restart here.
            tracing::debug!(
                automation = %name,
                generation = number,
                failure = %failure,
                "automation failed while the generation was ending",
            );
            std::future::pending::<()>().await;
        }
        match &failure {
            Failure::Error(error) if starting => {
                tracing::info!(automation = %name, generation = number, %error, "automation needs MQTT, which is not up yet");
            }
            Failure::Error(error) => {
                tracing::error!(automation = %name, generation = number, %error, "automation failed");
            }
            Failure::Panic(panic) => {
                tracing::error!(automation = %name, generation = number, %panic, "automation panicked");
            }
        }

        // Nothing of the failed run is left when the next one starts.
        generation.tasks.end_run(index).await;
        let delay = failures.failed_after(ran);
        tracing::info!(
            automation = %name,
            generation = number,
            retry_in = ?delay,
            "automation will be started again after a wait",
        );
        let wake = async {
            #[cfg(feature = "mqtt")]
            if starting && let Mqtt::Late(late) = &generation.mqtt {
                late.wait().await;
                return;
            }
            std::future::pending::<()>().await;
        };
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            () = wake => {}
        }
    }
}

/// Whether `error`, or an error behind it, is [`MqttUnavailable::Starting`](crate::ha::MqttUnavailable::Starting).
#[cfg(feature = "mqtt")]
fn is_mqtt_starting(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(error) = current {
        if error.downcast_ref::<crate::ha::MqttUnavailable>()
            == Some(&crate::ha::MqttUnavailable::Starting)
        {
            return true;
        }
        current = error.source();
    }
    false
}

#[cfg(not(feature = "mqtt"))]
fn is_mqtt_starting(_error: &(dyn std::error::Error + 'static)) -> bool {
    false
}

/// How a run of an automation failed.
enum Failure {
    Error(String),
    Panic(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Error(error) => write!(f, "error: {error}"),
            Self::Panic(panic) => write!(f, "panic: {panic}"),
        }
    }
}

/// An error with the errors behind it, each once: many error types repeat their source
/// in their own message, and many do not.
fn error_text(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

/// The signals that end [`Runtime::run`].
mod signals {
    use std::future::Future;

    /// Installs the handlers now, and returns the future that resolves at the first
    /// signal.
    #[cfg(unix)]
    pub(super) fn install() -> std::io::Result<impl Future<Output = ()>> {
        use tokio::signal::unix::{SignalKind, signal};

        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        Ok(async move {
            let received = tokio::select! {
                _ = terminate.recv() => "SIGTERM",
                _ = interrupt.recv() => "SIGINT",
            };
            tracing::info!(signal = received, "shutting down");
        })
    }

    /// Returns the future that resolves at Ctrl-C.
    #[cfg(not(unix))]
    #[expect(clippy::unnecessary_wraps)]
    pub(super) fn install() -> std::io::Result<impl Future<Output = ()>> {
        Ok(async {
            match tokio::signal::ctrl_c().await {
                Ok(()) => tracing::info!(signal = "Ctrl-C", "shutting down"),
                Err(error) => {
                    tracing::error!(%error, "cannot listen for Ctrl-C; running until stopped from outside");
                    std::future::pending::<()>().await;
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_scheme_and_the_host_of_an_address_are_logged() {
        for (url, shown) in [
            (
                "http://homeassistant.local:8123",
                "http://homeassistant.local:8123",
            ),
            (
                "https://porch:secret@ha.example.org/api?token=abc#x",
                "https://ha.example.org",
            ),
            (
                "ws://user@10.0.0.2:8123/api/websocket",
                "ws://10.0.0.2:8123",
            ),
            ("homeassistant.local:8123/path", "homeassistant.local:8123"),
        ] {
            assert_eq!(address_for_log(url), shown);
        }
    }

    #[test]
    fn the_sun_is_always_followed() {
        let only = Runtime::builder().entities(SubscribeEntities::only(["light.porch"]));
        assert!(only.entities.includes("sun.sun"));
        assert!(only.entities.includes("light.porch"));
        assert!(!only.entities.includes("light.attic"));
        let lights =
            Runtime::builder()
                .entities(SubscribeEntities::all().filtered(
                    crabode_client::command::EntityFilter::new().include_domain("light"),
                ));
        assert!(lights.entities.includes("sun.sun"));
        assert!(!lights.entities.includes("switch.fan"));
    }

    #[test]
    fn the_wait_doubles_up_to_the_longest() {
        let backoff = Backoff::new(Duration::from_secs(1), Duration::from_secs(10));
        let waits: Vec<u64> = (1..=6)
            .map(|failures| backoff.delay(failures).as_secs())
            .collect();
        assert_eq!(waits, [1, 2, 4, 8, 10, 10]);
        // Nothing overflows, however long it goes on.
        assert_eq!(backoff.delay(0), Duration::from_secs(1));
        assert_eq!(backoff.delay(33), Duration::from_secs(10));
        assert_eq!(backoff.delay(u32::MAX), Duration::from_secs(10));
        let huge = Backoff::new(Duration::MAX, Duration::MAX);
        assert_eq!(huge.delay(2), Duration::MAX);
    }

    #[test]
    fn a_failure_after_a_good_while_counts_as_the_first_again() {
        let backoff = Backoff::new(Duration::from_secs(1), Duration::from_secs(8))
            .with_reset_after(Duration::from_mins(1));
        let mut failures = Failures::new(backoff);
        let secs = |failures: &mut Failures, went_well: u64| {
            failures
                .failed_after(Duration::from_secs(went_well))
                .as_secs()
        };
        assert_eq!(secs(&mut failures, 0), 1);
        assert_eq!(secs(&mut failures, 0), 2);
        assert_eq!(secs(&mut failures, 59), 4);
        assert_eq!(secs(&mut failures, 60), 1);
        assert_eq!(secs(&mut failures, 0), 2);
    }

    #[test]
    fn an_error_is_written_with_its_causes_each_once() {
        #[derive(Debug, thiserror::Error)]
        #[error("the porch light did not answer")]
        struct Inner;

        #[derive(Debug, thiserror::Error)]
        #[error("could not greet")]
        struct Silent(#[source] Inner);

        #[derive(Debug, thiserror::Error)]
        #[error("could not greet: {0}")]
        struct Repeating(#[source] Inner);

        let expected = "could not greet: the porch light did not answer";
        assert_eq!(error_text(&Silent(Inner)), expected);
        assert_eq!(error_text(&Repeating(Inner)), expected);
    }

    #[test]
    fn only_a_rejected_token_and_wrong_settings_are_final() {
        let invalid_url = ConnectError::InvalidUrl {
            url: "example".to_owned(),
            reason: "made up",
        };
        let rejected = ConnectError::AuthInvalid {
            message: "made up".to_owned(),
        };
        assert!(is_final(&invalid_url));
        assert!(is_final(&rejected));
        assert!(is_final(&ConnectError::InvalidOptions {
            reason: "made up"
        }));
        assert!(is_final(&ConnectError::TlsNotEnabled {
            url: "example".to_owned()
        }));
        assert!(!is_final(&ConnectError::Closed));
        assert!(!is_final(&ConnectError::Protocol("made up".to_owned())));
    }
}

#[cfg(all(test, feature = "mqtt"))]
mod mqtt_setup_tests {
    use std::assert_matches;
    use std::cell::Cell;
    use std::time::Duration;

    use crabode_mqtt::supervisor::SupervisorError;

    use super::{Backoff, broker_is_the_supervisors, fetch_with_retry, is_transient};

    fn refused(status: u16, message: Option<&str>) -> SupervisorError {
        SupervisorError::Refused {
            status,
            message: message.map(str::to_owned),
        }
    }

    #[test]
    fn a_broker_host_that_is_set_beats_the_supervisor() {
        let with = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(known, _)| *known == name)
                    .map(|(_, value)| std::ffi::OsString::from(*value))
            }
        };
        assert!(broker_is_the_supervisors(&with(&[(
            "SUPERVISOR_TOKEN",
            "app"
        )])));
        assert!(!broker_is_the_supervisors(&with(&[
            ("SUPERVISOR_TOKEN", "app"),
            ("MQTT_HOST", "broker.example"),
        ])));
        assert!(!broker_is_the_supervisors(&with(&[(
            "MQTT_HOST",
            "broker.example"
        )])));
        assert!(!broker_is_the_supervisors(&with(&[])));
        assert_eq!(
            broker_is_the_supervisors(&with(&[(
                "SUPERVISOR_SOCKET",
                "/run/supervisor/api/supervisor.sock"
            )])),
            cfg!(unix)
        );
    }

    #[test]
    fn the_supervisor_token_is_trimmed_and_must_be_text() {
        use super::{BuildError, supervisor_token};
        use std::ffi::OsString;

        assert_eq!(supervisor_token(Some(" app\n".into())).unwrap(), "app");
        assert_matches!(supervisor_token(None), Err(BuildError::NoSupervisorToken));
        assert_matches!(
            supervisor_token(Some("  ".into())),
            Err(BuildError::NoSupervisorToken)
        );
        #[cfg(unix)]
        let bad: OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![0x66, 0xFF]);
        #[cfg(windows)]
        let bad: OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0x66, 0xD800]);
        assert_matches!(
            supervisor_token(Some(bad)),
            Err(BuildError::SupervisorTokenNotUtf8)
        );
    }

    #[test]
    fn only_what_waiting_can_fix_is_transient() {
        let io = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        assert!(is_transient(&SupervisorError::Io(io)));
        assert!(is_transient(&SupervisorError::Timeout));
        assert!(is_transient(&refused(500, None)));
        assert!(is_transient(&refused(503, Some("busy"))));
        assert!(is_transient(&refused(400, Some("Service not enabled"))));
        assert!(!is_transient(&refused(400, Some("something else"))));
        assert!(!is_transient(&refused(400, None)));
        assert!(!is_transient(&refused(403, None)));
        assert!(!is_transient(&SupervisorError::NoSupervisorToken));
        assert!(!is_transient(&SupervisorError::TlsNotEnabled));
        assert!(!is_transient(
            &SupervisorError::InvalidAnswer(String::new())
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_transient_failure_is_tried_again_with_the_backoff_and_a_final_one_ends_it() {
        let backoff = Backoff::new(Duration::from_secs(1), Duration::from_mins(1));
        let tries = Cell::new(0_u32);
        let waits = Cell::new(0_u32);
        let began = tokio::time::Instant::now();
        let result: Result<(), SupervisorError> = fetch_with_retry(
            backoff,
            || {
                tries.set(tries.get() + 1);
                let error = match tries.get() {
                    1 => SupervisorError::Timeout,
                    2 => refused(400, Some("Service not enabled")),
                    _ => SupervisorError::NoSupervisorToken,
                };
                std::future::ready(Err(error))
            },
            || waits.set(waits.get() + 1),
        )
        .await;
        assert_matches!(result, Err(SupervisorError::NoSupervisorToken));
        assert_eq!(tries.get(), 3);
        assert_eq!(waits.get(), 2);
        // 1 s after the first failure, 2 s after the second.
        assert_eq!(began.elapsed(), Duration::from_secs(3));
    }

    #[tokio::test(start_paused = true)]
    async fn a_broker_that_comes_up_ends_the_retries() {
        let backoff = Backoff::new(Duration::from_secs(1), Duration::from_mins(1));
        let tries = Cell::new(0_u32);
        let result: Result<u32, SupervisorError> = fetch_with_retry(
            backoff,
            || {
                tries.set(tries.get() + 1);
                std::future::ready(if tries.get() < 4 {
                    Err(refused(400, Some("Service not enabled")))
                } else {
                    Ok(tries.get())
                })
            },
            || {},
        )
        .await;
        assert_eq!(result.unwrap(), 4);
    }
}

#[cfg(all(test, feature = "mqtt"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod late_mqtt_tests {
    use std::time::Duration;

    use crabode_mqtt::Options;
    use crabode_mqtt::entities::Entities;
    use crabode_mqtt::supervisor::SupervisorError;
    use crabode_mqtt::testing::FakeBroker;
    use tokio::sync::{mpsc, oneshot};

    use super::{Backoff, MqttConnection, MqttPolicy, Runtime};
    use crate::ha::MqttUnavailable;
    use crate::testing::{FakeHa, within};

    const HOUR: Duration = Duration::from_hours(1);

    /// What `ha.mqtt()` said, and when an automation without MQTT ran.
    #[derive(Debug, PartialEq, Eq)]
    enum Seen {
        Mqtt(Result<(), MqttUnavailable>),
        Plain,
    }

    fn runtime(fake: &FakeHa, policy: MqttPolicy, seen: &mpsc::UnboundedSender<Seen>) -> Runtime {
        let ask = seen.clone();
        let plain = seen.clone();
        Runtime::builder()
            .connector(fake.connector())
            .mqtt_from_supervisor(Entities::builder("porch-automations"), "porch-automations")
            .mqtt_policy(policy)
            .restart_backoff(Backoff::new(HOUR, HOUR))
            .automation("asks", move |ha| {
                let ask = ask.clone();
                async move {
                    let answer = ha.mqtt().map(|_| ());
                    ask.send(Seen::Mqtt(answer.clone())).ok();
                    answer.map_err(crate::runtime::BoxError::from)
                }
            })
            .automation("plain", move |_ha| {
                let plain = plain.clone();
                async move {
                    plain.send(Seen::Plain).ok();
                    Ok::<(), crate::runtime::BoxError>(())
                }
            })
            .build()
            .unwrap()
    }

    /// A Supervisor that answers `decide(attempt)` with a failure, or with `broker` when that
    /// is `None`.
    fn supervisor(
        broker: &FakeBroker,
        decide: fn(u32) -> Option<SupervisorError>,
    ) -> impl FnMut(String) -> std::future::Ready<Result<MqttConnection, SupervisorError>> {
        let connector = broker.connector();
        let mut attempt = 0;
        move |client_id| {
            attempt += 1;
            std::future::ready(match decide(attempt) {
                Some(error) => Err(error),
                None => Ok((
                    Box::new(connector.clone()) as Box<dyn crabode_mqtt::Connect>,
                    Options::new(client_id),
                )),
            })
        }
    }

    fn not_enabled() -> SupervisorError {
        SupervisorError::Refused {
            status: 400,
            message: Some("Service not enabled".to_owned()),
        }
    }

    async fn run(
        runtime: Runtime,
        connection: impl FnMut(String) -> std::future::Ready<Result<MqttConnection, SupervisorError>>,
        drive: impl AsyncFnOnce(),
    ) {
        let (stop, stopped) = oneshot::channel::<()>();
        let running = runtime.run_until_with(
            async {
                stopped.await.ok();
            },
            connection,
        );
        let driver = async {
            drive().await;
            stop.send(()).ok();
        };
        let (result, ()) = tokio::join!(running, driver);
        result.unwrap();
    }

    async fn next(seen: &mut mpsc::UnboundedReceiver<Seen>) -> Seen {
        tokio::time::timeout(Duration::from_hours(1), seen.recv())
            .await
            .expect("something to be seen")
            .expect("the runtime to be running")
    }

    #[tokio::test(start_paused = true)]
    async fn an_optional_setup_that_keeps_waiting_does_not_hold_the_automations_back() {
        within(Duration::from_hours(24), async {
            let fake = FakeHa::new();
            let broker = FakeBroker::new();
            let (seen, mut rx) = mpsc::unbounded_channel();
            let runtime = runtime(&fake, MqttPolicy::Optional, &seen);
            run(
                runtime,
                supervisor(&broker, |_| Some(not_enabled())),
                async || {
                    let mut got = Vec::new();
                    while got.len() < 2 {
                        got.push(next(&mut rx).await);
                    }
                    assert!(got.contains(&Seen::Plain));
                    assert!(got.contains(&Seen::Mqtt(Err(MqttUnavailable::Starting))));
                },
            )
            .await;
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_automation_that_asked_too_early_gets_the_entities_once_the_setup_has_succeeded() {
        within(Duration::from_hours(24), async {
            let fake = FakeHa::new();
            let broker = FakeBroker::new();
            let (seen, mut rx) = mpsc::unbounded_channel();
            let runtime = runtime(&fake, MqttPolicy::Optional, &seen);
            let connection = supervisor(&broker, |attempt| (attempt < 4).then(not_enabled));
            run(runtime, connection, async || {
                let mut first = [next(&mut rx).await, next(&mut rx).await];
                first.sort_by_key(|seen| matches!(seen, Seen::Plain));
                assert_eq!(first[0], Seen::Mqtt(Err(MqttUnavailable::Starting)));
                loop {
                    match next(&mut rx).await {
                        Seen::Mqtt(Ok(())) => break,
                        Seen::Mqtt(Err(MqttUnavailable::Starting)) | Seen::Plain => {}
                        other @ Seen::Mqtt(_) => panic!("unexpected {other:?}"),
                    }
                }
            })
            .await;
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_optional_setup_that_fails_for_good_says_why() {
        within(Duration::from_hours(24), async {
            let fake = FakeHa::new();
            let broker = FakeBroker::new();
            let (seen, mut rx) = mpsc::unbounded_channel();
            let runtime = runtime(&fake, MqttPolicy::Optional, &seen);
            let connection = supervisor(&broker, |attempt| {
                Some(if attempt < 2 {
                    not_enabled()
                } else {
                    SupervisorError::Refused {
                        status: 403,
                        message: None,
                    }
                })
            });
            run(runtime, connection, async || {
                loop {
                    match next(&mut rx).await {
                        Seen::Mqtt(Err(MqttUnavailable::SetupFailed(_))) => break,
                        Seen::Mqtt(Err(MqttUnavailable::Starting)) | Seen::Plain => {}
                        other @ Seen::Mqtt(_) => panic!("unexpected {other:?}"),
                    }
                }
            })
            .await;
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_required_setup_holds_every_automation_back_until_it_has_succeeded() {
        within(Duration::from_hours(24), async {
            let fake = FakeHa::new();
            let broker = FakeBroker::new();
            let (seen, mut rx) = mpsc::unbounded_channel();
            let runtime = runtime(&fake, MqttPolicy::Required, &seen);
            let connection = supervisor(&broker, |attempt| (attempt < 4).then(not_enabled));
            run(runtime, connection, async || {
                // The attempts fail at 0 s, 1 s and 3 s, and succeed at 7 s.
                tokio::time::sleep(Duration::from_secs(6)).await;
                assert!(rx.try_recv().is_err());
                let mut got = Vec::new();
                while got.len() < 2 {
                    got.push(next(&mut rx).await);
                }
                assert!(got.contains(&Seen::Mqtt(Ok(()))));
            })
            .await;
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_automation_that_got_starting_is_started_again_when_the_setup_succeeds_not_after_its_backoff()
     {
        within(Duration::from_hours(24), async {
            let fake = FakeHa::new();
            let broker = FakeBroker::new();
            let (seen, mut rx) = mpsc::unbounded_channel();
            // The restart backoff is an hour; the setup succeeds after 1 s + 2 s + 4 s.
            let runtime = runtime(&fake, MqttPolicy::Optional, &seen);
            let connection = supervisor(&broker, |attempt| (attempt < 4).then(not_enabled));
            let began = tokio::time::Instant::now();
            run(runtime, connection, async || {
                loop {
                    if next(&mut rx).await == Seen::Mqtt(Ok(())) {
                        break;
                    }
                }
                assert!(
                    began.elapsed() < Duration::from_mins(1),
                    "{:?}",
                    began.elapsed()
                );
            })
            .await;
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn mqtt_settled_waits_for_the_setup_and_gives_the_entities() {
        within(Duration::from_hours(24), async {
            let fake = FakeHa::new();
            let broker = FakeBroker::new();
            let (seen, mut rx) = mpsc::unbounded_channel();
            let runtime = Runtime::builder()
                .connector(fake.connector())
                .mqtt_from_supervisor(Entities::builder("porch-automations"), "porch-automations")
                .mqtt_policy(MqttPolicy::Optional)
                .automation("waits", move |ha| {
                    let seen = seen.clone();
                    async move {
                        let began = tokio::time::Instant::now();
                        let answer = ha.mqtt_settled().await.map(|_| ());
                        seen.send((answer, began.elapsed())).ok();
                        Ok::<(), crate::runtime::BoxError>(())
                    }
                })
                .build()
                .unwrap();
            let connection = supervisor(&broker, |attempt| (attempt < 4).then(not_enabled));
            run(runtime, connection, async || {
                let (answer, waited) = rx.recv().await.unwrap();
                assert_eq!(answer, Ok(()));
                assert_eq!(waited, Duration::from_secs(7));
            })
            .await;
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_late_success_shutdown_says_offline() {
        within(Duration::from_hours(24), async {
            let fake = FakeHa::new();
            let broker = FakeBroker::new();
            let (seen, mut rx) = mpsc::unbounded_channel();
            let runtime = runtime(&fake, MqttPolicy::Optional, &seen);
            let connection = supervisor(&broker, |attempt| (attempt < 3).then(not_enabled));
            run(runtime, connection, async || {
                while next(&mut rx).await != Seen::Mqtt(Ok(())) {}
                broker.settle().await;
                assert_eq!(
                    broker.retained("porch-automations/status").unwrap().payload,
                    b"online"
                );
            })
            .await;
            let status = broker.retained("porch-automations/status").unwrap();
            assert_eq!(status.payload, b"offline");
            assert_eq!(broker.clean_disconnects(), 1);
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_late_success_a_new_generation_gets_the_entities_too() {
        within(Duration::from_hours(24), async {
            let fake = FakeHa::new();
            let observer = fake.clone();
            let broker = FakeBroker::new();
            let (seen, mut rx) = mpsc::unbounded_channel();
            let runtime = runtime(&fake, MqttPolicy::Optional, &seen);
            let connection = supervisor(&broker, |attempt| (attempt < 3).then(not_enabled));
            run(runtime, connection, async || {
                while next(&mut rx).await != Seen::Mqtt(Ok(())) {}
                let attempts = broker.connection_attempts();
                observer.drop_connection();
                // The automation that finished is started again by the new generation.
                loop {
                    match next(&mut rx).await {
                        Seen::Mqtt(Ok(())) => break,
                        Seen::Mqtt(Err(error)) => panic!("{error:?}"),
                        Seen::Plain => {}
                    }
                }
                assert_eq!(broker.connection_attempts(), attempts);
            })
            .await;
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_while_the_setup_is_waiting_returns_at_once_and_publishes_nothing() {
        within(Duration::from_hours(24), async {
            let fake = FakeHa::new();
            let broker = FakeBroker::new();
            let (seen, mut rx) = mpsc::unbounded_channel();
            let runtime = runtime(&fake, MqttPolicy::Optional, &seen);
            let stopped_at = std::cell::Cell::new(None);
            // The setup waits for ever: every answer is "not enabled".
            let connection = supervisor(&broker, |_| Some(not_enabled()));
            run(runtime, connection, async || {
                while next(&mut rx).await != Seen::Plain {}
                tokio::time::sleep(Duration::from_secs(5)).await;
                stopped_at.set(Some(tokio::time::Instant::now()));
            })
            .await;
            let stopped_at = stopped_at.get().unwrap();
            assert!(stopped_at.elapsed() < Duration::from_secs(1));
            assert_eq!(broker.published(), []);
            assert_eq!(broker.connection_attempts(), 0);
        })
        .await;
    }

    /// Counts the errors that say MQTT could not be started.
    struct SetupErrors(std::sync::Arc<std::sync::atomic::AtomicUsize>);

    struct HasText(bool);

    impl tracing::field::Visit for HasText {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.0 |= format!("{value:?}").contains("MQTT could not be started");
            }
        }
    }

    impl tracing::Subscriber for SetupErrors {
        fn register_callsite(
            &self,
            _: &'static tracing::Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            tracing::subscriber::Interest::sometimes()
        }
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            *metadata.level() == tracing::Level::ERROR
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let mut text = HasText(false);
            event.record(&mut text);
            if text.0 {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[tokio::test(start_paused = true)]
    async fn a_setup_that_fails_for_good_is_logged_once() {
        let errors = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let _guard = tracing::subscriber::set_default(SetupErrors(std::sync::Arc::clone(&errors)));
        within(Duration::from_hours(24), async {
            let fake = FakeHa::new();
            let broker = FakeBroker::new();
            let (seen, mut rx) = mpsc::unbounded_channel();
            let runtime = runtime(&fake, MqttPolicy::Optional, &seen);
            let connection = supervisor(&broker, |attempt| {
                Some(if attempt < 2 {
                    not_enabled()
                } else {
                    SupervisorError::Refused {
                        status: 403,
                        message: None,
                    }
                })
            });
            run(runtime, connection, async || {
                while !matches!(
                    next(&mut rx).await,
                    Seen::Mqtt(Err(MqttUnavailable::SetupFailed(_)))
                ) {}
                // Long enough for any second report.
                tokio::time::sleep(Duration::from_hours(3)).await;
            })
            .await;
        })
        .await;
        assert_eq!(errors.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
