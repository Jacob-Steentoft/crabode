//! The public handles: [`Client`], [`Subscription`] and [`ClientOptions`].

use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::Stream;
use serde::Serialize;
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::Lagged;
use crate::connection::{Command, Connection, Phase, authenticate};
use crate::{CallError, CloseReason, ConnectError};

const DEFAULT_MAX_MESSAGE_SIZE: NonZeroUsize = match NonZeroUsize::new(64 * 1024 * 1024) {
    Some(size) => size,
    None => NonZeroUsize::MIN,
};

/// Settings of a connection. Start from [`ClientOptions::default`].
///
/// The settings are checked when connecting: a zero `ping_interval` or `pong_timeout` is
/// refused with [`ConnectError::InvalidOptions`]. (`max_message_size` and `queue_limit` are
/// `NonZeroUsize`, so that a zero cannot be written.)
///
/// The struct is `#[non_exhaustive]`, so that a setting can be added without breaking a program:
/// it is built from the default, with the `with_` methods.
///
/// ```compile_fail,E0639
/// use crabode_client::ClientOptions;
///
/// let options = ClientOptions {
///     ping_interval: None,
///     ..ClientOptions::default()
/// };
/// ```
///
/// ```
/// use std::num::NonZeroUsize;
/// use std::time::Duration;
/// use crabode_client::ClientOptions;
///
/// let options = ClientOptions::default()
///     .with_ping_interval(Duration::from_secs(60))
///     .with_queue_limit(NonZeroUsize::new(256).unwrap());
/// assert_eq!(options.pong_timeout, Duration::from_secs(10));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClientOptions {
    /// The heartbeat: how long after connecting, and after each `pong`, the next `ping`
    /// command is sent. `None` turns the heartbeat off: no ping is sent and no timer runs.
    /// Default: 30 seconds.
    pub ping_interval: Option<Duration>,
    /// How long after a `ping` the connection may stay silent before it is closed with
    /// [`CloseReason::HeartbeatTimeout`]. Any frame from Home Assistant counts as a sign of
    /// life and restarts this time, not only the `pong`. Default: 10 seconds.
    ///
    /// A duration too long to be a point in time (`Duration::MAX`) means "never", here and
    /// for `ping_interval`.
    pub pong_timeout: Duration,
    /// The largest message, in bytes, that is accepted from Home Assistant. A larger one
    /// ends the connection with [`CloseReason::Protocol`]. Default: 64 MiB.
    ///
    /// Home Assistant sends the result of a command as one message, so this bounds the
    /// largest result (all states, a registry, a long history) and the memory one message
    /// can take.
    pub max_message_size: NonZeroUsize,
    /// How many events a [`Subscription`] holds for a reader that has not taken them yet.
    /// When a reader is that far behind, the newer events are dropped and the reader gets one
    /// [`Lagged`] with their number in their place. Default: 4096, the number of messages
    /// Home Assistant itself holds for a slow client before it disconnects it.
    pub queue_limit: NonZeroUsize,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            ping_interval: Some(Duration::from_secs(30)),
            pong_timeout: Duration::from_secs(10),
            max_message_size: DEFAULT_MAX_MESSAGE_SIZE,
            queue_limit: crabode_queue::DEFAULT_LIMIT,
        }
    }
}

impl ClientOptions {
    /// Sets [`ping_interval`](Self::ping_interval): a `Duration`, or `None` for no heartbeat.
    #[must_use]
    pub fn with_ping_interval(mut self, ping_interval: impl Into<Option<Duration>>) -> Self {
        self.ping_interval = ping_interval.into();
        self
    }

    /// Sets [`pong_timeout`](Self::pong_timeout).
    #[must_use]
    pub fn with_pong_timeout(mut self, pong_timeout: Duration) -> Self {
        self.pong_timeout = pong_timeout;
        self
    }

    /// Sets [`max_message_size`](Self::max_message_size).
    #[must_use]
    pub fn with_max_message_size(mut self, max_message_size: NonZeroUsize) -> Self {
        self.max_message_size = max_message_size;
        self
    }

    /// Sets [`queue_limit`](Self::queue_limit).
    #[must_use]
    pub fn with_queue_limit(mut self, queue_limit: NonZeroUsize) -> Self {
        self.queue_limit = queue_limit;
        self
    }

    fn validate(&self) -> Result<(), ConnectError> {
        let reason = if self
            .ping_interval
            .is_some_and(|interval| interval.is_zero())
        {
            "ping_interval must not be zero (None turns the heartbeat off)"
        } else if self.pong_timeout.is_zero() {
            "pong_timeout must not be zero"
        } else {
            return Ok(());
        };
        Err(ConnectError::InvalidOptions { reason })
    }

    fn websocket_config(&self) -> WebSocketConfig {
        // Home Assistant does not split a message into frames: one limit for both.
        WebSocketConfig::default()
            .max_message_size(Some(self.max_message_size.get()))
            .max_frame_size(Some(self.max_message_size.get()))
    }
}

/// A connection to the WebSocket API of one Home Assistant server.
///
/// A `Client` is a handle: cloning it is cheap, and every clone talks over the same
/// connection. A background task owns the socket. It ends, and the socket closes, when the
/// connection ends or when the last `Client` and the last [`Subscription`] are dropped.
///
/// The client never reconnects. When the connection has ended, [`closed`](Self::closed)
/// resolves, and a new `Client` has to be connected.
///
/// # Queues
///
/// Commands wait in a queue until the socket takes them, and that queue has no limit: a
/// call is never refused or delayed because the queue is full. What bounds it is the
/// callers. A [`call`](Self::call) waits for its reply, so there is at most one queued
/// command per call that is in flight, plus one `unsubscribe_events` per dropped
/// [`Subscription`]. The queue only builds up while Home Assistant does not read; if it
/// has also stopped sending, the heartbeat ends the connection and the commands that were
/// never written fail with [`CallError::NotSent`].
///
/// The events of a subscription wait in a queue of their own, up to
/// [`ClientOptions::queue_limit`]: see [`Subscription`].
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_client::Client;
/// use crabode_client::command::GetConfig;
/// use crabode_runtime::testing::FakeHa;
///
/// let ha = FakeHa::new();
/// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
/// let client: Client = ha.connect().await?;
///
/// let config = client.send(&GetConfig).await?;
/// assert_eq!(config.version.as_deref(), Some(client.ha_version()));
///
/// client.shutdown().await;
/// # Ok(())
/// # }
/// ```
///
/// A `Client` is `Send`, `Sync` and cheap to clone: give a clone to each task.
#[derive(Debug, Clone)]
pub struct Client {
    commands: mpsc::UnboundedSender<Command>,
    closed: watch::Receiver<Phase>,
    ha_version: Arc<str>,
    queue_limit: NonZeroUsize,
}

impl Client {
    /// Connects to Home Assistant and authenticates with a long-lived access token.
    ///
    /// `url` is the address of Home Assistant as a browser has it (`http://host:8123`,
    /// `https://…`) or the WebSocket URL itself (`ws://host:8123/api/websocket`, `wss://…`).
    /// `https` and `wss` need the `rustls` cargo feature.
    ///
    /// There is no timeout: wrap the call in `tokio::time::timeout` to give up on a server
    /// that accepts the connection and then says nothing.
    ///
    /// # Errors
    ///
    /// [`ConnectError::InvalidUrl`] if `url` is not an address this client understands,
    /// [`ConnectError::TlsNotEnabled`] for `https` or `wss` without the `rustls` feature,
    /// [`ConnectError::Transport`] if the TCP connection, the TLS session (also when the operating
    /// system has no certificate authorities) or the WebSocket fails before authentication is
    /// finished, [`ConnectError::AuthInvalid`] if Home Assistant rejects `token`,
    /// [`ConnectError::Protocol`] if the peer sends something other than the authentication
    /// messages, and [`ConnectError::Closed`] if the connection closes before authentication
    /// is finished.
    ///
    /// # Panics
    ///
    /// When polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: dropping the future before it completes closes what it had opened, and
    /// nothing else is kept or lost.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use crabode_client::Client;
    ///
    /// # async fn example() -> Result<(), crabode_client::ConnectError> {
    /// let client = Client::connect("http://homeassistant.local:8123", "long-lived token").await?;
    /// println!("connected to Home Assistant {}", client.ha_version());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// To connect to something that is not a Home Assistant, see
    /// [`connect_over`](Self::connect_over), which the examples of this crate use with a fake.
    pub async fn connect(url: &str, token: &str) -> Result<Self, ConnectError> {
        Self::connect_with(url, token, ClientOptions::default()).await
    }

    /// Connects from a program that runs as a Home Assistant app (add-on): to the Supervisor's
    /// proxy at [`SUPERVISOR_URL`](crate::SUPERVISOR_URL), for an app whose `config.yaml` has
    /// `homeassistant_api: true`.
    ///
    /// - On Unix, when the environment variable `SUPERVISOR_SOCKET` is set, over that Unix
    ///   socket, where the Supervisor knows the app without a token (Supervisor 2026.11 and
    ///   later).
    /// - Otherwise over TCP, with the token in `SUPERVISOR_TOKEN`. The Supervisor still accepts
    ///   this, and says it will stop.
    ///
    /// The proxy answers the authentication itself and then passes every command on to Home
    /// Assistant, except `supervisor/*` and `hassio/*` commands, which it refuses.
    ///
    /// # Errors
    ///
    /// [`ConnectError::NoSupervisorToken`] if neither variable is set (or only white space),
    /// and otherwise as for [`connect`](Self::connect) and
    /// [`connect_unix_with`](Self::connect_unix_with).
    ///
    /// # Panics
    ///
    /// When polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, as [`connect`](Self::connect).
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use crabode_client::Client;
    ///
    /// # async fn example() -> Result<(), crabode_client::ConnectError> {
    /// let client = Client::connect_to_supervisor().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn connect_to_supervisor() -> Result<Self, ConnectError> {
        Self::connect_to_supervisor_with(ClientOptions::default()).await
    }

    /// [`connect_to_supervisor`](Self::connect_to_supervisor) with other settings than the
    /// default.
    ///
    /// # Errors
    ///
    /// [`ConnectError::InvalidOptions`] if a setting in `options` makes no sense (nothing is
    /// sent), and otherwise as for [`connect_to_supervisor`](Self::connect_to_supervisor).
    ///
    /// # Panics
    ///
    /// When polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, as [`connect`](Self::connect).
    pub async fn connect_to_supervisor_with(options: ClientOptions) -> Result<Self, ConnectError> {
        let lookup = |name: &str| std::env::var(name).ok();
        #[cfg(unix)]
        if let Some(socket) = crate::url::supervisor_socket(lookup) {
            let token = crate::url::supervisor_token(lookup).unwrap_or_default();
            return Self::connect_unix_with(socket, crate::SUPERVISOR_URL, &token, options).await;
        }
        let token = crate::url::supervisor_token(lookup)?;
        Self::connect_with(crate::SUPERVISOR_URL, &token, options).await
    }

    /// Like [`connect_with`](Self::connect_with), over the Unix socket at `path` instead of
    /// TCP: the WebSocket handshake asks for `url`'s host and path (as
    /// [`connect`](Self::connect) reads it), and nothing else of `url` is used.
    ///
    /// A server that knows the caller by its socket still asks for the token and ignores it
    /// (the Supervisor's proxy), or skips that step and says `auth_ok` at once (Home
    /// Assistant's own Unix sockets); both are accepted.
    ///
    /// # Errors
    ///
    /// [`ConnectError::InvalidUrl`] if `url` is not an address this client understands or is
    /// `https` or `wss`, [`ConnectError::Transport`] if the socket cannot be opened, and
    /// otherwise as for [`connect`](Self::connect).
    ///
    /// # Panics
    ///
    /// When polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, as [`connect`](Self::connect).
    #[cfg(unix)]
    pub async fn connect_unix_with(
        path: impl AsRef<std::path::Path>,
        url: &str,
        token: &str,
        options: ClientOptions,
    ) -> Result<Self, ConnectError> {
        options.validate()?;
        let websocket_url = crate::url::websocket_url(url)?;
        if websocket_url.starts_with("wss://") {
            return Err(ConnectError::InvalidUrl {
                url: crate::url::shown(url),
                reason: "a Unix socket carries no TLS: use http or ws",
            });
        }
        let stream = tokio::net::UnixStream::connect(path)
            .await
            .map_err(|error| ConnectError::from_websocket(error.into()))?;
        let (ws, _response) = tokio_tungstenite::client_async_with_config(
            websocket_url,
            stream,
            Some(options.websocket_config()),
        )
        .await
        .map_err(ConnectError::from_websocket)?;
        Self::start(ws, token, options).await
    }

    /// [`connect`](Self::connect) with other settings than the default.
    ///
    /// # Errors
    ///
    /// [`ConnectError::InvalidOptions`] if a setting in `options` makes no sense (nothing is
    /// sent), and otherwise as for [`connect`](Self::connect).
    ///
    /// # Panics
    ///
    /// When polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, as [`connect`](Self::connect).
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::time::Duration;
    /// use crabode_client::{Client, ClientOptions};
    ///
    /// # async fn example() -> Result<(), crabode_client::ConnectError> {
    /// let options = ClientOptions::default().with_ping_interval(Duration::from_secs(10));
    /// let client = Client::connect_with("http://homeassistant.local:8123", "long-lived token", options).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn connect_with(
        url: &str,
        token: &str,
        options: ClientOptions,
    ) -> Result<Self, ConnectError> {
        options.validate()?;
        let websocket_url = crate::url::websocket_url(url)?;
        let tls = websocket_url.starts_with("wss://");
        if tls && cfg!(not(feature = "rustls")) {
            return Err(ConnectError::TlsNotEnabled {
                url: crate::url::shown(url),
            });
        }
        let request =
            websocket_url
                .into_client_request()
                .map_err(|_| ConnectError::InvalidUrl {
                    url: crate::url::shown(url),
                    reason: "it is not a valid URL",
                })?;
        let config = Some(options.websocket_config());
        // Commands are small and latency matters more than packet count: no Nagle.
        let no_nagle = true;
        #[cfg(feature = "rustls")]
        let connected = {
            let connector = if tls {
                Some(crate::tls::connector()?)
            } else {
                None
            };
            tokio_tungstenite::connect_async_tls_with_config(request, config, no_nagle, connector)
                .await
        };
        #[cfg(not(feature = "rustls"))]
        let connected =
            tokio_tungstenite::connect_async_with_config(request, config, no_nagle).await;
        let (ws, _response) = connected.map_err(ConnectError::from_websocket)?;
        Self::start(ws, token, options).await
    }

    /// Like [`connect`](Self::connect), over a byte stream that is already open.
    ///
    /// The WebSocket handshake and the authentication run over `stream`. This is how a test
    /// connects to an in-memory Home Assistant (`tokio::io::duplex`); it works with Tokio's
    /// paused clock.
    ///
    /// # Errors
    ///
    /// [`ConnectError::Transport`] if the WebSocket fails before authentication is finished,
    /// [`ConnectError::AuthInvalid`] if Home Assistant rejects `token`,
    /// [`ConnectError::Protocol`] if the peer sends something other than the authentication
    /// messages, and [`ConnectError::Closed`] if the stream closes before authentication is
    /// finished.
    ///
    /// # Panics
    ///
    /// When polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, as [`connect`](Self::connect): the stream is dropped with the future.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode_client::Client;
    /// use crabode_runtime::testing::FakeHa;
    ///
    /// let ha = FakeHa::new();
    /// let stream = ha.open_stream();
    /// let client = Client::connect_over(stream, "fake-token").await?;
    /// # client.shutdown().await;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn connect_over<S>(stream: S, token: &str) -> Result<Self, ConnectError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        Self::connect_over_with(stream, token, ClientOptions::default()).await
    }

    /// [`connect_over`](Self::connect_over) with other settings than the default.
    ///
    /// # Errors
    ///
    /// [`ConnectError::InvalidOptions`] if a setting in `options` makes no sense (nothing is
    /// sent), and otherwise as for [`connect_over`](Self::connect_over).
    ///
    /// # Panics
    ///
    /// When polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, as [`connect_over`](Self::connect_over).
    pub async fn connect_over_with<S>(
        stream: S,
        token: &str,
        options: ClientOptions,
    ) -> Result<Self, ConnectError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        options.validate()?;
        // The host only fills the `Host` header of the WebSocket handshake.
        let (ws, _response) = tokio_tungstenite::client_async_with_config(
            "ws://localhost/api/websocket",
            stream,
            Some(options.websocket_config()),
        )
        .await
        .map_err(ConnectError::from_websocket)?;
        Self::start(ws, token, options).await
    }

    /// Authenticates and starts the background task.
    async fn start<S>(
        mut ws: WebSocketStream<S>,
        token: &str,
        options: ClientOptions,
    ) -> Result<Self, ConnectError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let ha_version = authenticate(&mut ws, token).await?;
        let (commands, command_queue) = mpsc::unbounded_channel();
        let (close_reason, closed) = watch::channel(Phase::Open);
        let handles = commands.downgrade();
        let queue_limit = options.queue_limit;
        tokio::spawn(Connection::new(ws, command_queue, handles, close_reason, options).run());
        Ok(Self {
            commands,
            closed,
            ha_version: ha_version.into(),
            queue_limit,
        })
    }

    /// The [`queue_limit`](ClientOptions::queue_limit) this client was connected with, for
    /// streams built on top of it that hold items of their own.
    #[must_use]
    pub fn queue_limit(&self) -> NonZeroUsize {
        self.queue_limit
    }

    /// The version of Home Assistant, as it reported when the connection was authenticated.
    pub fn ha_version(&self) -> &str {
        &self.ha_version
    }

    /// Sends a command and waits for its result.
    ///
    /// `fields` is a JSON object with the fields of the command besides `id` and `type`
    /// (which the client fills in), or `Value::Null` for a command without fields. The
    /// returned value is the `result` of Home Assistant's reply.
    ///
    /// Any number of calls can be in flight at once; replies are matched by id. Nothing is
    /// retried: see [`CallError`] for what each failure says about the command.
    ///
    /// # Errors
    ///
    /// [`CallError::InvalidFields`] if `fields` is neither a JSON object nor `null` (nothing is
    /// sent), [`CallError::NotSent`] if the connection had already ended,
    /// [`CallError::OutcomeUnknown`] if it ended before the reply, and [`CallError::Refused`]
    /// if Home Assistant answered `success: false`.
    ///
    /// # Cancel safety
    ///
    /// Not undone by dropping: the command is queued when the future is first polled, and is
    /// sent whether or not the future is polled again. What is lost when it is dropped is the
    /// reply, and with it the outcome. To keep the outcome, spawn the call as a task, or await
    /// it to the end.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode_runtime::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// let ha = FakeHa::new();
    /// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
    /// let client = ha.connect().await?;
    ///
    /// let fields = json!({"domain": "light", "service": "turn_on", "target": {"entity_id": "light.porch"}});
    /// let result = client.call("call_service", fields).await?;
    /// assert!(result["context"]["id"].is_string());
    /// assert_eq!(ha.calls()[0].domain, "light");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn call(&self, command_type: &str, fields: Value) -> Result<Value, CallError> {
        let (reply, outcome) = oneshot::channel();
        self.queue(Command::Call {
            command_type: command_type.to_owned(),
            fields: object(fields)?,
            reply,
        })?;
        outcome.await.unwrap_or(Err(CallError::OutcomeUnknown))
    }

    /// Sends a [typed command](crate::command) and reads its result.
    ///
    /// Like [`call`](Self::call), with the fields and the result as types.
    ///
    /// # Errors
    ///
    /// As for [`call`](Self::call), and [`CallError::InvalidResult`] if the result does not
    /// fit `C::Output` (the command was carried out), or [`CallError::InvalidFields`] if the
    /// command does not serialise to a JSON object (nothing was sent).
    ///
    /// # Cancel safety
    ///
    /// As for [`call`](Self::call): the command is sent whether or not the future is dropped,
    /// and the result is lost.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode_client::command::{CallService, TargetSelector};
    /// use crabode_runtime::testing::FakeHa;
    ///
    /// let ha = FakeHa::new();
    /// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
    /// let client = ha.connect().await?;
    ///
    /// let turn_on = CallService::new("light", "turn_on").target(TargetSelector::new().entity("light.porch"));
    /// let called = client.send(&turn_on).await?;
    /// assert!(called.context.id.is_some());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A subscribing command is not a [`Command`](crate::command::Command): it goes to
    /// [`subscribe_to`](Self::subscribe_to), and the compiler refuses it here.
    ///
    /// ```compile_fail,E0277
    /// use crabode_client::Client;
    /// use crabode_client::command::SubscribeEvents;
    ///
    /// async fn example(client: Client) {
    ///     let _ = client.send(&SubscribeEvents::all()).await;
    /// }
    /// ```
    ///
    /// ```
    /// use crabode_client::Client;
    /// use crabode_client::command::SubscribeEvents;
    ///
    /// async fn example(client: Client) {
    ///     let _ = client.subscribe_to(&SubscribeEvents::all()).await;
    /// }
    /// ```
    pub async fn send<C: crate::command::Command + ?Sized>(
        &self,
        command: &C,
    ) -> Result<C::Output, CallError> {
        let fields = fields_of(command)?;
        let result = self.call(C::TYPE, fields).await?;
        crate::command::read_result::<C>(result)
    }

    /// Sends a [typed subscribing command](crate::command::SubscribeCommand) and returns the
    /// stream of its events, each read as `C::Event`. Like [`subscribe`](Self::subscribe).
    ///
    /// # Errors
    ///
    /// As for [`subscribe`](Self::subscribe).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, as [`subscribe`](Self::subscribe): the subscription is ended again.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode_client::command::{HaEvent, SubscribeEvents};
    /// use crabode_runtime::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// let ha = FakeHa::new();
    /// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
    /// let client = ha.connect().await?;
    ///
    /// let mut events = client.subscribe_to(&SubscribeEvents::of("doorbell_pressed")).await?;
    /// ha.fire_event("doorbell_pressed", json!({"button": "front"}));
    /// let event: HaEvent = events.next().await.expect("the connection is open")?;
    /// assert_eq!(event.data["button"], "front");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A command that does not subscribe goes to [`send`](Self::send):
    ///
    /// ```compile_fail,E0277
    /// use crabode_client::Client;
    /// use crabode_client::command::GetConfig;
    ///
    /// async fn example(client: Client) {
    ///     let _ = client.subscribe_to(&GetConfig).await;
    /// }
    /// ```
    ///
    /// ```
    /// use crabode_client::Client;
    /// use crabode_client::command::GetConfig;
    ///
    /// async fn example(client: Client) {
    ///     let _ = client.send(&GetConfig).await;
    /// }
    /// ```
    pub async fn subscribe_to<C: crate::command::SubscribeCommand + ?Sized>(
        &self,
        command: &C,
    ) -> Result<crate::command::TypedSubscription<C::Event>, CallError> {
        let fields = fields_of(command)?;
        let events = self.subscribe(C::TYPE, fields).await?;
        Ok(crate::command::TypedSubscription::new(events))
    }

    /// Sends a subscribing command (`subscribe_events`, `subscribe_entities`,
    /// `subscribe_trigger`, …), waits for its result, and returns the stream of its events.
    ///
    /// `fields` is as for [`call`](Self::call). No event is lost between the command and the
    /// first poll of the stream. See [`Subscription`].
    ///
    /// # Errors
    ///
    /// As for [`call`](Self::call).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: dropping the returned future at any point leaves nothing behind. If Home
    /// Assistant accepts the command all the same, the client unsubscribes again, and the
    /// events that came in the meantime are dropped.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode_runtime::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// let ha = FakeHa::new();
    /// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
    /// let client = ha.connect().await?;
    ///
    /// let mut events = client
    ///     .subscribe("subscribe_events", json!({"event_type": "doorbell_pressed"}))
    ///     .await?;
    /// ha.fire_event("doorbell_pressed", json!({}));
    /// let event = events.next().await.expect("the connection is open")?;
    /// assert_eq!(event["event_type"], "doorbell_pressed");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn subscribe(
        &self,
        command_type: &str,
        fields: Value,
    ) -> Result<Subscription, CallError> {
        let (reply, outcome) = oneshot::channel();
        self.queue(Command::Subscribe {
            command_type: command_type.to_owned(),
            fields: object(fields)?,
            reply,
        })?;
        // The task builds the `Subscription`. If this future is dropped at any point, the
        // subscription is dropped with the channel and unsubscribes itself.
        outcome.await.unwrap_or(Err(CallError::OutcomeUnknown))
    }

    /// Closes the connection. Returns at once; [`closed`](Self::closed) tells when it is done.
    ///
    /// Calls that wait for a reply fail with [`CallError::OutcomeUnknown`], every
    /// [`Subscription`] ends, and later calls fail with [`CallError::NotSent`]. Closing a
    /// connection that has already ended does nothing. To wait until it is done, use
    /// [`shutdown`](Self::shutdown).
    pub fn close(&self) {
        let _ = self.commands.send(Command::Close);
    }

    /// Closes the connection, as [`close`](Self::close), and waits until it has ended.
    ///
    /// After a requested close the reason is [`CloseReason::Requested`] (unless the peer ended the
    /// connection first, and then its reason wins), and it is given once
    /// the WebSocket close frame has been sent (or after five seconds, if Home Assistant has
    /// stopped reading), so that a program that exits next does not cut it short. It
    /// closes the connection for every clone of the `Client`, and is the way to end a program's
    /// use of it: the `Client` is consumed, so that it cannot be used afterwards.
    ///
    /// ```compile_fail,E0382
    /// use crabode_client::Client;
    ///
    /// async fn example(client: Client) {
    ///     client.shutdown().await;
    ///     client.close();
    /// }
    /// ```
    ///
    /// ```
    /// use crabode_client::Client;
    ///
    /// async fn example(client: Client) {
    ///     let other = client.clone();
    ///     client.shutdown().await;
    ///     other.close();
    /// }
    /// ```
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: the close has been asked for when the future is first polled and happens
    /// whether or not it is polled again; what is lost is the reason.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode_client::CloseReason;
    /// use crabode_runtime::testing::FakeHa;
    ///
    /// let ha = FakeHa::new();
    /// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
    /// let client = ha.connect().await?;
    /// assert_eq!(client.shutdown().await, CloseReason::Requested);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn shutdown(self) -> CloseReason {
        self.close();
        self.closed().await
    }

    /// Waits until the connection has ended and says why.
    ///
    /// Resolves at once, with the same reason, if the connection has already ended. By then
    /// every pending call has failed and every subscription stream has ended (after the
    /// events it had already received).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: nothing is lost when the future is dropped before it completes.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode_client::CloseReason;
    /// use crabode_runtime::testing::FakeHa;
    ///
    /// let ha = FakeHa::new();
    /// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
    /// let client = ha.connect().await?;
    /// ha.drop_connection();
    /// assert_eq!(client.closed().await, CloseReason::PeerClosed);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn closed(&self) -> CloseReason {
        let mut closed = self.closed.clone();
        let ended = closed
            .wait_for(|phase| matches!(phase, Phase::Closed(_)))
            .await
            .map(|phase| phase.reason().cloned());
        let reason = match ended {
            Ok(reason) => reason,
            Err(_) => closed.borrow().reason().cloned(),
        };
        // Without a reason the task was torn down from outside (the runtime shut down).
        reason.unwrap_or_else(|| CloseReason::Io("the connection task was stopped".to_owned()))
    }

    /// Why the connection ended, or `None` while it is open. Does not wait.
    ///
    /// The reason is there as soon as the connection has ended for its users: calls fail with
    /// [`CallError::NotSent`] and the streams end. [`closed`](Self::closed) resolves a little
    /// later after a close that says goodbye, when the WebSocket close frame is out.
    pub fn close_reason(&self) -> Option<CloseReason> {
        self.closed.borrow().reason().cloned()
    }

    fn queue(&self, command: Command) -> Result<(), CallError> {
        self.commands.send(command).map_err(|_| CallError::NotSent)
    }
}

fn fields_of<T: Serialize + ?Sized>(command: &T) -> Result<Value, CallError> {
    serde_json::to_value(command).map_err(|_| CallError::InvalidFields)
}

fn object(fields: Value) -> Result<Map<String, Value>, CallError> {
    match fields {
        Value::Object(fields) => Ok(fields),
        Value::Null => Ok(Map::new()),
        _ => Err(CallError::InvalidFields),
    }
}

/// The events of one subscription, as a [`Stream`] of the `event` payload of each message.
///
/// Events arrive in the order Home Assistant sent them. The stream ends when the connection
/// ends. Dropping the `Subscription` sends `unsubscribe_events` for it (best effort: nothing
/// waits for the answer).
///
/// # A slow reader
///
/// Events wait until they are read, and the socket never waits for a reader: one slow
/// reader must not hold up every call and every other subscription. They wait up to
/// [`ClientOptions::queue_limit`]. When a reader is that far behind, newer events are
/// dropped and counted, and after the events it still has the reader gets one
/// `Err(`[`Lagged`]`)` with the number it missed, then the events that came after it,
/// in order. What was missed is gone: read a state again, or subscribe again, to know where
/// things stand. A reader that cannot do anything about a gap but say so reads the events
/// through [`skip_lagged`](Self::skip_lagged).
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_runtime::testing::FakeHa;
/// use serde_json::json;
///
/// let ha = FakeHa::new();
/// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
/// let client = ha.connect().await?;
///
/// let mut events = client.subscribe("subscribe_events", json!({"event_type": "doorbell_pressed"})).await?;
/// ha.fire_event("doorbell_pressed", json!({}));
/// match events.next().await {
///     Some(Ok(event)) => assert_eq!(event["event_type"], "doorbell_pressed"),
///     Some(Err(lagged)) => eprintln!("{lagged}"),
///     None => eprintln!("the connection ended"),
/// }
/// # Ok(())
/// # }
/// ```
///
/// A subscription is one reader's: it cannot be cloned.
///
/// ```compile_fail,E0599
/// use crabode_client::Subscription;
///
/// fn example(events: Subscription) {
///     let second_reader = events.clone();
/// }
/// ```
#[derive(Debug)]
pub struct Subscription {
    id: u64,
    events: crabode_queue::Receiver<Value>,
    commands: mpsc::UnboundedSender<Command>,
}

impl Subscription {
    pub(crate) fn new(
        id: u64,
        events: crabode_queue::Receiver<Value>,
        commands: mpsc::UnboundedSender<Command>,
    ) -> Self {
        Self {
            id,
            events,
            commands,
        }
    }

    /// Waits for the next event: `Ok` with one, `Err` where events were dropped because the
    /// reader was too far behind (see [A slow reader](Self#a-slow-reader)), `None` when the
    /// connection has ended and every event before that has been read.
    ///
    /// The same as `StreamExt::next`, without the import.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: a call that is dropped before it completes has taken no event.
    pub async fn next(&mut self) -> Option<Result<Value, Lagged>> {
        self.events.recv().await
    }

    /// The events alone, as a stream: a gap is logged as a warning that names `what`, and
    /// skipped. See [`SkipLagged`](crabode_queue::SkipLagged).
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode_runtime::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// let ha = FakeHa::new();
    /// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
    /// let client = ha.connect().await?;
    ///
    /// let mut events = client
    ///     .subscribe("subscribe_events", json!({"event_type": "doorbell_pressed"}))
    ///     .await?
    ///     .skip_lagged("doorbell presses");
    /// ha.fire_event("doorbell_pressed", json!({}));
    /// assert_eq!(events.next().await.expect("the connection is open")["event_type"], "doorbell_pressed");
    /// # Ok(())
    /// # }
    /// ```
    pub fn skip_lagged(
        self,
        what: impl Into<std::borrow::Cow<'static, str>>,
    ) -> crabode_queue::SkipLagged<Self> {
        crabode_queue::SkipLagged::new(self, what)
    }
}

impl Stream for Subscription {
    type Item = Result<Value, Lagged>;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Value, Lagged>>> {
        self.events.poll_recv(cx)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Unsubscribe { id: self.id });
    }
}
