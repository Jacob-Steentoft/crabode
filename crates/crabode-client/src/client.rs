//! The public handles: [`Client`], [`Subscription`] and [`ClientOptions`].

use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::Stream;
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::Lagged;
use crate::connection::{Command, Connection, authenticate};
use crate::{CallError, CloseReason, ConnectError};

/// Settings of a connection. Start from [`ClientOptions::default`].
///
/// The settings are checked when connecting: a zero `ping_interval`, `pong_timeout` or
/// `max_message_size` is refused with [`ConnectError::InvalidOptions`].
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
    pub max_message_size: usize,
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
            max_message_size: 64 * 1024 * 1024,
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
    pub fn with_max_message_size(mut self, max_message_size: usize) -> Self {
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
        } else if self.max_message_size == 0 {
            "max_message_size must not be zero"
        } else {
            return Ok(());
        };
        Err(ConnectError::InvalidOptions { reason })
    }

    fn websocket_config(&self) -> WebSocketConfig {
        // Home Assistant does not split a message into frames: one limit for both.
        WebSocketConfig::default()
            .max_message_size(Some(self.max_message_size))
            .max_frame_size(Some(self.max_message_size))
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
#[derive(Debug, Clone)]
pub struct Client {
    commands: mpsc::UnboundedSender<Command>,
    closed: watch::Receiver<Option<CloseReason>>,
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
    pub async fn connect(url: &str, token: &str) -> Result<Self, ConnectError> {
        Self::connect_with(url, token, ClientOptions::default()).await
    }

    /// Connects from a program that runs as a Home Assistant app (add-on): to the Supervisor's
    /// proxy at [`SUPERVISOR_URL`](crate::SUPERVISOR_URL), with the token in the environment
    /// variable `SUPERVISOR_TOKEN`, which the Supervisor sets for an app whose `config.yaml` has
    /// `homeassistant_api: true`.
    ///
    /// The proxy answers the authentication itself and then passes every command on to Home
    /// Assistant, except `supervisor/*` and `hassio/*` commands, which it refuses.
    ///
    /// # Errors
    ///
    /// [`ConnectError::NoSupervisorToken`] if the variable is not set or empty, and otherwise as
    /// for [`connect`](Self::connect).
    pub async fn connect_to_supervisor() -> Result<Self, ConnectError> {
        let token = crate::url::supervisor_token(|name| std::env::var(name).ok())?;
        Self::connect(crate::SUPERVISOR_URL, &token).await
    }

    /// [`connect`](Self::connect) with other settings than the default.
    ///
    /// # Errors
    ///
    /// [`ConnectError::InvalidOptions`] if a setting in `options` makes no sense (nothing is
    /// sent), and otherwise as for [`connect`](Self::connect).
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
                url: url.to_owned(),
            });
        }
        let request =
            websocket_url
                .into_client_request()
                .map_err(|_| ConnectError::InvalidUrl {
                    url: url.to_owned(),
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
        let (ws, _response) = connected?;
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
        .await?;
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
        let (close_reason, closed) = watch::channel(None);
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
    /// Dropping the returned future does not take the command back if it was already sent.
    ///
    /// # Errors
    ///
    /// [`CallError::InvalidFields`] if `fields` is neither a JSON object nor `null` (nothing is
    /// sent), [`CallError::NotSent`] if the connection had already ended,
    /// [`CallError::OutcomeUnknown`] if it ended before the reply, and [`CallError::Refused`]
    /// if Home Assistant answered `success: false`.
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
    /// Like [`call`](Self::call), with the fields and the result as types:
    ///
    /// ```no_run
    /// use crabode_client::Client;
    /// use crabode_client::command::{ExtractFromTarget, TargetSelector};
    ///
    /// # async fn example(client: Client) -> Result<(), crabode_client::CallError> {
    /// let porch = client.send(&ExtractFromTarget::new(TargetSelector::new().area("porch"))).await?;
    /// println!("the porch has {:?}", porch.referenced_entities);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// As for [`call`](Self::call), and [`CallError::InvalidResult`] if the result does not
    /// fit `C::Output` (the command was carried out), or [`CallError::InvalidFields`] if the
    /// command does not serialise to a JSON object (nothing was sent).
    pub async fn send<C: crate::command::Command + ?Sized>(
        &self,
        command: &C,
    ) -> Result<C::Output, CallError> {
        let fields = serde_json::to_value(command).map_err(|_| CallError::InvalidFields)?;
        let result = self.call(C::TYPE, fields).await?;
        crate::command::read_result::<C>(result)
    }

    /// Sends a [typed subscribing command](crate::command::SubscribeCommand) and returns the
    /// stream of its events, each read as `C::Event`. Like [`subscribe`](Self::subscribe).
    ///
    /// # Errors
    ///
    /// As for [`subscribe`](Self::subscribe).
    pub async fn subscribe_to<C: crate::command::SubscribeCommand + ?Sized>(
        &self,
        command: &C,
    ) -> Result<crate::command::TypedSubscription<C::Event>, CallError> {
        let fields = serde_json::to_value(command).map_err(|_| CallError::InvalidFields)?;
        let events = self.subscribe(C::TYPE, fields).await?;
        Ok(crate::command::TypedSubscription::new(events))
    }

    /// Sends a subscribing command (`subscribe_events`, `subscribe_entities`,
    /// `subscribe_trigger`, …), waits for its result, and returns the stream of its events.
    ///
    /// `fields` is as for [`call`](Self::call). No event is lost between the command and the
    /// first poll of the stream. See [`Subscription`].
    ///
    /// Dropping the returned future is safe at any point: if Home Assistant accepts the
    /// command all the same, the client unsubscribes again.
    ///
    /// # Errors
    ///
    /// As for [`call`](Self::call).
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
    /// connection that has already ended does nothing.
    pub fn close(&self) {
        let _ = self.commands.send(Command::Close);
    }

    /// Waits until the connection has ended and says why.
    ///
    /// Resolves at once, with the same reason, if the connection has already ended. By then
    /// every pending call has failed and every subscription stream has ended (after the
    /// events it had already received).
    pub async fn closed(&self) -> CloseReason {
        let mut closed = self.closed.clone();
        let reason = match closed.wait_for(Option::is_some).await {
            Ok(reason) => reason.clone(),
            Err(_) => None,
        };
        // Without a reason the task was torn down from outside (the runtime shut down).
        reason.unwrap_or_else(|| CloseReason::Io("the connection task was stopped".to_owned()))
    }

    /// Why the connection ended, or `None` while it is open. Does not wait.
    pub fn close_reason(&self) -> Option<CloseReason> {
        self.closed.borrow().clone()
    }

    fn queue(&self, command: Command) -> Result<(), CallError> {
        self.commands.send(command).map_err(|_| CallError::NotSent)
    }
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
/// things stand.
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
    /// The same as `StreamExt::next`, without the import. Cancel-safe.
    pub async fn next(&mut self) -> Option<Result<Value, Lagged>> {
        self.events.recv().await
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
