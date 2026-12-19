//! The authentication handshake and the background task that owns the socket.

use std::collections::{HashMap, VecDeque};
use std::future::poll_fn;
use std::task::Poll;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::{CallError, ClientOptions, CloseReason, ConnectError, Refusal, Subscription};

/// How long a requested close may spend sending the WebSocket close frame.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// The reply to a `call`.
pub(crate) type CallReply = oneshot::Sender<Result<Value, CallError>>;
/// The reply to a `subscribe`. The [`Subscription`] unsubscribes when it is dropped, also
/// when that happens inside this channel because the caller stopped waiting.
pub(crate) type SubscribeReply = oneshot::Sender<Result<Subscription, CallError>>;

/// What the handles ask the connection task to do.
#[derive(Debug)]
pub(crate) enum Command {
    Call {
        command_type: String,
        fields: Map<String, Value>,
        reply: CallReply,
    },
    Subscribe {
        command_type: String,
        fields: Map<String, Value>,
        reply: SubscribeReply,
    },
    Unsubscribe {
        id: u64,
    },
    Close,
}

/// Where the connection is in ending: the reason is known from `Closing` on, and `Closed` is
/// when the socket has been said goodbye to and the task is done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Phase {
    Open,
    Closing(CloseReason),
    Closed(CloseReason),
}

impl Phase {
    pub(crate) fn reason(&self) -> Option<&CloseReason> {
        match self {
            Self::Open => None,
            Self::Closing(reason) | Self::Closed(reason) => Some(reason),
        }
    }
}

/// Who waits for the reply to a command.
#[derive(Debug)]
enum Waiter {
    Call(CallReply),
    /// The receiving end of the events waits here until the command has succeeded.
    Subscribe {
        reply: SubscribeReply,
        events: crabode_queue::Receiver<Value>,
    },
    /// A heartbeat ping: the reply is a `pong`, tracked in `Connection::awaiting_pong`.
    Ping,
    /// A command sent by the task itself (`supported_features`, `unsubscribe_events`).
    Nobody,
}

impl Waiter {
    fn fail(self, error: CallError) {
        match self {
            Self::Call(reply) => drop(reply.send(Err(error))),
            Self::Subscribe { reply, .. } => drop(reply.send(Err(error))),
            Self::Ping | Self::Nobody => {}
        }
    }
}

/// A command that is queued and not yet handed to the socket.
#[derive(Debug)]
struct Outgoing {
    id: u64,
    text: String,
    waiter: Waiter,
}

/// Runs the authentication handshake and returns the Home Assistant version.
pub(crate) async fn authenticate<S>(
    ws: &mut WebSocketStream<S>,
    token: &str,
) -> Result<String, ConnectError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let hello = read_handshake_message(ws).await?;
    match message_type(&hello) {
        "auth_required" => {}
        "auth_ok" => return Ok(text_field(&hello, "ha_version")),
        _ => return Err(unexpected("auth_required", &hello)),
    }

    let auth = json!({"type": "auth", "access_token": token});
    ws.send(Message::text(auth.to_string()))
        .await
        .map_err(ConnectError::from_websocket)?;

    let reply = read_handshake_message(ws).await?;
    match message_type(&reply) {
        "auth_ok" => {
            let version = [&reply, &hello]
                .into_iter()
                .find_map(|message| message.get("ha_version").and_then(Value::as_str));
            Ok(version.unwrap_or_default().to_owned())
        }
        "auth_invalid" => Err(ConnectError::AuthInvalid {
            message: text_field(&reply, "message"),
        }),
        _ => Err(unexpected("auth_ok or auth_invalid", &reply)),
    }
}

async fn read_handshake_message<S>(ws: &mut WebSocketStream<S>) -> Result<Value, ConnectError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    loop {
        match ws.next().await {
            None | Some(Ok(Message::Close(_))) => return Err(ConnectError::Closed),
            Some(Err(WsError::ConnectionClosed | WsError::AlreadyClosed)) => {
                return Err(ConnectError::Closed);
            }
            Some(Err(error)) => return Err(ConnectError::from_websocket(error)),
            Some(Ok(Message::Text(text))) => {
                return serde_json::from_str(text.as_str())
                    .map_err(|error| ConnectError::Protocol(format!("invalid JSON: {error}")));
            }
            // WebSocket pings and pongs are answered by the WebSocket layer.
            Some(Ok(_)) => {}
        }
    }
}

fn unexpected(expected: &str, got: &Value) -> ConnectError {
    // Only the type is quoted: the rest of the message is of no use and is not ours to log.
    ConnectError::Protocol(format!(
        "expected {expected}, got a message of type `{}`",
        message_type(got)
    ))
}

fn message_type(message: &Value) -> &str {
    message
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn text_field(message: &Value, key: &str) -> String {
    message
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// `now + duration`. `None` means never: the duration is too long to be a point in time
/// (`Duration::MAX`), and no timer is set for it.
fn after(duration: Duration) -> Option<Instant> {
    Instant::now().checked_add(duration)
}

/// Sleeps until `instant`; for ever when there is none.
async fn sleep_until(instant: Option<Instant>) {
    match instant {
        Some(instant) => tokio::time::sleep_until(instant).await,
        None => std::future::pending().await,
    }
}

/// The state of one authenticated connection. [`Connection::run`] is the background task.
pub(crate) struct Connection<S> {
    ws: WebSocketStream<S>,
    commands: mpsc::UnboundedReceiver<Command>,
    /// The sending side of `commands`, for the subscriptions this task hands out. Weak, so
    /// that the task itself does not keep the connection open.
    handles: mpsc::WeakUnboundedSender<Command>,
    closed: watch::Sender<Phase>,
    options: ClientOptions,
    next_id: u64,
    /// Commands not yet handed to the socket. If the connection ends they were *not sent*.
    outbox: VecDeque<Outgoing>,
    /// Whether the socket holds written data that is not flushed yet.
    unflushed: bool,
    /// Commands handed to the socket and not yet answered. If the connection ends their
    /// outcome is *unknown*.
    waiters: HashMap<u64, Waiter>,
    subscriptions: HashMap<u64, crabode_queue::Sender<Value>>,
    /// When to send the next ping. `None`: the heartbeat is off.
    next_ping: Option<Instant>,
    /// The id of the ping that is not answered yet, and when to give up on the connection
    /// (`None`: never). Every frame that arrives moves the deadline.
    awaiting_pong: Option<(u64, Option<Instant>)>,
}

impl<S> Connection<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    pub(crate) fn new(
        ws: WebSocketStream<S>,
        commands: mpsc::UnboundedReceiver<Command>,
        handles: mpsc::WeakUnboundedSender<Command>,
        closed: watch::Sender<Phase>,
        options: ClientOptions,
    ) -> Self {
        Self {
            ws,
            commands,
            handles,
            closed,
            next_ping: options.ping_interval.and_then(after),
            options,
            next_id: 1,
            outbox: VecDeque::new(),
            unflushed: false,
            waiters: HashMap::new(),
            subscriptions: HashMap::new(),
            awaiting_pong: None,
        }
    }

    /// Runs the connection until it ends, then fails or ends everything that waits on it.
    pub(crate) async fn run(mut self) {
        let mut features = Map::new();
        features.insert("features".to_owned(), json!({"coalesce_messages": 1}));
        self.queue("supported_features", features, Waiter::Nobody);

        let reason = self.drive().await;
        self.shut_down(reason).await;
    }

    async fn drive(&mut self) -> CloseReason {
        loop {
            let timer = match self.awaiting_pong {
                Some((_, deadline)) => deadline,
                None => self.next_ping,
            };
            tokio::select! {
                frame = pump(
                    &mut self.ws,
                    &mut self.outbox,
                    &mut self.waiters,
                    &mut self.unflushed,
                ) => match frame {
                    Ok(Some(frame)) => {
                        // Any frame shows that Home Assistant is there, not only the pong.
                        if let Some((_, deadline)) = &mut self.awaiting_pong {
                            *deadline = after(self.options.pong_timeout);
                        }
                        if let Err(reason) = self.on_frame(frame) {
                            return reason;
                        }
                    }
                    Ok(None) => return CloseReason::PeerClosed,
                    Err(error) => return CloseReason::from_websocket(error),
                },
                command = self.commands.recv() => match command {
                    // `None`: every `Client` and `Subscription` is gone.
                    None | Some(Command::Close) => return CloseReason::Requested,
                    Some(command) => self.on_command(command),
                },
                () = sleep_until(timer) => {
                    if self.awaiting_pong.is_some() {
                        return CloseReason::HeartbeatTimeout;
                    }
                    let id = self.queue("ping", Map::new(), Waiter::Ping);
                    // The deadline runs from here, not from the write, so that a socket
                    // that no longer accepts data is caught as well.
                    self.awaiting_pong = Some((id, after(self.options.pong_timeout)));
                }
            }
        }
    }

    /// Gives the command the next id and queues it for sending.
    fn queue(
        &mut self,
        command_type: impl Into<String>,
        mut fields: Map<String, Value>,
        waiter: Waiter,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        fields.insert("id".to_owned(), id.into());
        fields.insert("type".to_owned(), Value::String(command_type.into()));
        self.outbox.push_back(Outgoing {
            id,
            text: Value::Object(fields).to_string(),
            waiter,
        });
        id
    }

    fn on_command(&mut self, command: Command) {
        match command {
            Command::Call {
                command_type,
                fields,
                reply,
            } => {
                self.queue(command_type, fields, Waiter::Call(reply));
            }
            Command::Subscribe {
                command_type,
                fields,
                reply,
            } => {
                // The slot exists before the command goes out, so no event can be missed.
                let (slot, events) = crabode_queue::channel(self.options.queue_limit);
                let id = self.queue(command_type, fields, Waiter::Subscribe { reply, events });
                self.subscriptions.insert(id, slot);
            }
            Command::Unsubscribe { id } => self.unsubscribe(id),
            // Handled by `drive`.
            Command::Close => {}
        }
    }

    fn unsubscribe(&mut self, id: u64) {
        if self.subscriptions.remove(&id).is_some() {
            let mut fields = Map::new();
            fields.insert("subscription".to_owned(), id.into());
            self.queue("unsubscribe_events", fields, Waiter::Nobody);
        }
    }

    /// Handles one WebSocket frame: a single message or an array of coalesced messages.
    fn on_frame(&mut self, frame: Message) -> Result<(), CloseReason> {
        match frame {
            Message::Text(text) => {
                // The error names a position and never quotes the frame.
                let value: Value = serde_json::from_str(text.as_str())
                    .map_err(|error| CloseReason::Protocol(format!("invalid JSON: {error}")))?;
                match value {
                    Value::Array(messages) => {
                        for message in messages {
                            self.on_message(message)?;
                        }
                        Ok(())
                    }
                    message => self.on_message(message),
                }
            }
            Message::Close(_) => Err(CloseReason::PeerClosed),
            // Home Assistant sends no binary frames; WebSocket pings are answered by the
            // WebSocket layer.
            _ => Ok(()),
        }
    }

    /// Handles one message. Unknown types and unknown ids are ignored.
    fn on_message(&mut self, mut message: Value) -> Result<(), CloseReason> {
        let Some(id) = message.get("id").and_then(Value::as_u64) else {
            return Ok(());
        };
        match message_type(&message) {
            "result" => return self.on_result(id, message),
            "event" => {
                if let Some(events) = self.subscriptions.get(&id)
                    && events.send(message["event"].take()).is_err()
                {
                    // Nobody can read the events any more: the `Subscription` is gone.
                    self.unsubscribe(id);
                }
            }
            "pong" => {
                // Only a ping is answered by a pong: a call with this id keeps waiting.
                if matches!(self.waiters.get(&id), Some(Waiter::Ping)) {
                    self.waiters.remove(&id);
                }
                if matches!(self.awaiting_pong, Some((ping, _)) if ping == id) {
                    self.awaiting_pong = None;
                    self.next_ping = self.options.ping_interval.and_then(after);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn on_result(&mut self, id: u64, mut message: Value) -> Result<(), CloseReason> {
        if !self.waiters.contains_key(&id) {
            return Ok(());
        }
        // A result that does not say whether the command succeeded tells nothing about what
        // Home Assistant did. Reporting it as refused would claim that nothing happened.
        let Some(success) = message.get("success").and_then(Value::as_bool) else {
            return Err(CloseReason::Protocol(
                "a result without a boolean `success`".to_owned(),
            ));
        };
        let Some(waiter) = self.waiters.remove(&id) else {
            return Ok(());
        };
        let outcome = if success {
            Ok(message["result"].take())
        } else {
            Err(CallError::Refused(Refusal::from_error(&message["error"])))
        };
        match waiter {
            Waiter::Call(reply) => drop(reply.send(outcome)),
            Waiter::Subscribe { reply, events } => match (outcome, self.handles.upgrade()) {
                (Ok(_), Some(commands)) => {
                    // From here the `Subscription` owns the slot: wherever it is dropped (in
                    // this channel, if the caller has stopped waiting or stops before it
                    // looks) it asks this task to unsubscribe.
                    drop(reply.send(Ok(Subscription::new(id, events, commands))));
                }
                // No handle is left, so nobody waits, and the connection is about to close.
                (Ok(_), None) => self.unsubscribe(id),
                (Err(error), _) => {
                    self.subscriptions.remove(&id);
                    drop(reply.send(Err(error)));
                }
            },
            // Not an answer Home Assistant gives; the heartbeat keeps waiting for its pong.
            Waiter::Ping => {
                self.waiters.insert(id, Waiter::Ping);
            }
            Waiter::Nobody => {}
        }
        Ok(())
    }

    async fn shut_down(mut self, reason: CloseReason) {
        // From here the connection is over for everyone who asks.
        self.closed.send_replace(Phase::Closing(reason.clone()));
        self.commands.close();
        for (_, waiter) in self.waiters.drain() {
            waiter.fail(CallError::OutcomeUnknown);
        }
        for outgoing in self.outbox.drain(..) {
            outgoing.waiter.fail(CallError::NotSent);
        }
        // Dropping the senders ends the streams, after the events they still hold.
        self.subscriptions.clear();
        while let Some(command) = self.commands.recv().await {
            match command {
                Command::Call { reply, .. } => drop(reply.send(Err(CallError::NotSent))),
                Command::Subscribe { reply, .. } => drop(reply.send(Err(CallError::NotSent))),
                Command::Unsubscribe { .. } | Command::Close => {}
            }
        }

        // After an I/O error or a heartbeat timeout the socket is of no use any more.
        let say_goodbye = matches!(
            reason,
            CloseReason::Requested | CloseReason::Protocol(_) | CloseReason::PeerClosed
        );
        // `closed` waits for the close frame, so that a program that exits right after
        // `Client::shutdown` has said goodbye. Only a requested close or one the peer asked for
        // sends one; `close_reason` has had the reason since the start of this function.
        if say_goodbye {
            // Sends the close frame, or the answer to the peer's. Best effort, and bounded:
            // the peer may have stopped reading.
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, self.ws.close(None)).await;
        }
        self.closed.send_replace(Phase::Closed(reason));
    }
}

/// Moves queued commands into the socket, flushes it, and returns the next incoming frame
/// (`None` when the peer has closed the connection).
///
/// Reading does not wait for writing: a peer that is slow to read cannot stop the client
/// from reading. Cancel-safe: a command is either still in `outbox` or owned by the socket
/// and listed in `waiters`.
async fn pump<S>(
    ws: &mut WebSocketStream<S>,
    outbox: &mut VecDeque<Outgoing>,
    waiters: &mut HashMap<u64, Waiter>,
    unflushed: &mut bool,
) -> Result<Option<Message>, WsError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    poll_fn(|cx| {
        while !outbox.is_empty() {
            if ws.poll_ready_unpin(cx)?.is_pending() {
                break;
            }
            let Some(outgoing) = outbox.pop_front() else {
                break;
            };
            // Listed before the write: if the write fails half-way, "unknown" is the
            // honest answer.
            waiters.insert(outgoing.id, outgoing.waiter);
            *unflushed = true;
            ws.start_send_unpin(Message::text(outgoing.text))?;
        }
        if *unflushed && ws.poll_flush_unpin(cx)?.is_ready() {
            *unflushed = false;
        }
        match ws.poll_next_unpin(cx) {
            Poll::Ready(Some(Ok(frame))) => Poll::Ready(Ok(Some(frame))),
            Poll::Ready(Some(Err(error))) => Poll::Ready(Err(error)),
            Poll::Ready(None) => Poll::Ready(Ok(None)),
            Poll::Pending => Poll::Pending,
        }
    })
    .await
}
