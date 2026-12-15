//! The public handles: [`Client`], [`Subscription`] and [`ClientOptions`].

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::connection::{Command, Connection, authenticate};
use crate::{CallError, CloseReason, ConnectError};

/// Settings of a connection. Start from [`ClientOptions::default`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClientOptions {
    /// How long after connecting, and after each `pong`, the next `ping` command is sent.
    /// Default: 30 seconds. `Duration::MAX` turns the heartbeat off.
    pub ping_interval: Duration,
    /// How long to wait for the `pong` before the connection is closed with
    /// [`CloseReason::HeartbeatTimeout`]. Default: 10 seconds.
    pub pong_timeout: Duration,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            ping_interval: Duration::from_secs(30),
            pong_timeout: Duration::from_secs(10),
        }
    }
}

impl ClientOptions {
    /// Sets [`ping_interval`](Self::ping_interval).
    #[must_use]
    pub fn with_ping_interval(mut self, ping_interval: Duration) -> Self {
        self.ping_interval = ping_interval;
        self
    }

    /// Sets [`pong_timeout`](Self::pong_timeout).
    #[must_use]
    pub fn with_pong_timeout(mut self, pong_timeout: Duration) -> Self {
        self.pong_timeout = pong_timeout;
        self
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
#[derive(Debug, Clone)]
pub struct Client {
    commands: mpsc::UnboundedSender<Command>,
    closed: watch::Receiver<Option<CloseReason>>,
    ha_version: Arc<str>,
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
    /// Must be called from within a Tokio runtime.
    pub async fn connect(url: &str, token: &str) -> Result<Self, ConnectError> {
        Self::connect_with(url, token, ClientOptions::default()).await
    }

    /// [`connect`](Self::connect) with other settings than the default.
    pub async fn connect_with(
        url: &str,
        token: &str,
        options: ClientOptions,
    ) -> Result<Self, ConnectError> {
        let websocket_url = crate::url::websocket_url(url)?;
        if cfg!(not(feature = "rustls")) && websocket_url.starts_with("wss://") {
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
        // Commands are small and latency matters more than packet count: no Nagle.
        let (ws, _response) =
            tokio_tungstenite::connect_async_with_config(request, None, true).await?;
        Self::start(ws, token, options).await
    }

    /// Like [`connect`](Self::connect), over a byte stream that is already open.
    ///
    /// The WebSocket handshake and the authentication run over `stream`. This is how a test
    /// connects to an in-memory Home Assistant (`tokio::io::duplex`); it works with Tokio's
    /// paused clock.
    pub async fn connect_over<S>(stream: S, token: &str) -> Result<Self, ConnectError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        Self::connect_over_with(stream, token, ClientOptions::default()).await
    }

    /// [`connect_over`](Self::connect_over) with other settings than the default.
    pub async fn connect_over_with<S>(
        stream: S,
        token: &str,
        options: ClientOptions,
    ) -> Result<Self, ConnectError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        // The host only fills the `Host` header of the WebSocket handshake.
        let (ws, _response) =
            tokio_tungstenite::client_async("ws://localhost/api/websocket", stream).await?;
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
        tokio::spawn(Connection::new(ws, command_queue, close_reason, options).run());
        Ok(Self {
            commands,
            closed,
            ha_version: ha_version.into(),
        })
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
    pub async fn call(&self, command_type: &str, fields: Value) -> Result<Value, CallError> {
        let (reply, outcome) = oneshot::channel();
        self.send(Command::Call {
            command_type: command_type.to_owned(),
            fields: object(fields)?,
            reply,
        })?;
        outcome.await.unwrap_or(Err(CallError::OutcomeUnknown))
    }

    /// Sends a subscribing command (`subscribe_events`, `subscribe_entities`,
    /// `subscribe_trigger`, …), waits for its result, and returns the stream of its events.
    ///
    /// `fields` is as for [`call`](Self::call). No event is lost between the command and the
    /// first poll of the stream. See [`Subscription`].
    pub async fn subscribe(
        &self,
        command_type: &str,
        fields: Value,
    ) -> Result<Subscription, CallError> {
        let (events, event_queue) = mpsc::unbounded_channel();
        let (reply, outcome) = oneshot::channel();
        self.send(Command::Subscribe {
            command_type: command_type.to_owned(),
            fields: object(fields)?,
            events,
            reply,
        })?;
        let id = outcome.await.unwrap_or(Err(CallError::OutcomeUnknown))?;
        Ok(Subscription {
            id,
            events: event_queue,
            commands: self.commands.clone(),
        })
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

    fn send(&self, command: Command) -> Result<(), CallError> {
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
/// Events are buffered without limit until they are read. This is deliberate: one slow
/// reader must not hold up the socket, and with it every call and every other
/// subscription. A reader that stays slower than its events for good grows the buffer for
/// good, so read promptly or drop the subscription.
#[derive(Debug)]
pub struct Subscription {
    id: u64,
    events: mpsc::UnboundedReceiver<Value>,
    commands: mpsc::UnboundedSender<Command>,
}

impl Subscription {
    /// Waits for the next event. `None` when the connection has ended.
    ///
    /// The same as `StreamExt::next`, without the import. Cancel-safe.
    pub async fn next(&mut self) -> Option<Value> {
        self.events.recv().await
    }
}

impl Stream for Subscription {
    type Item = Value;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Value>> {
        self.events.poll_recv(cx)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Unsubscribe { id: self.id });
    }
}
