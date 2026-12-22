//! The task that owns the connection: connects, keeps the session up, and does what the
//! handles ask.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep_until, timeout};

use crate::client::ConnectInfo;
use crate::packet::{self, Packet, PublishPacket};
use crate::topic;
use crate::transport::{Connect, Stream};
use crate::{
    CloseReason, ConnectionState, LinkError, Message, Options, Publish, PublishError, QoS, Refusal,
    SubscribeError,
};

/// The first wait before a new try, and what it doubles to.
const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(60);
/// A connection that lasted this long was a good one: the next loss starts the backoff over.
const STABLE: Duration = Duration::from_secs(60);
/// How long [`Client::shutdown`](crate::Client::shutdown) waits for its farewell.
const FAREWELL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a fence marker may take to come back before the session marks with pings.
const MARKER_WAIT: Duration = Duration::from_secs(10);

pub(crate) type Hook = Arc<dyn Fn(&ConnectInfo) -> Vec<Publish> + Send + Sync>;
type PublishReply = oneshot::Sender<Result<(), PublishError>>;
type SubscribeReply = oneshot::Sender<Result<(), SubscribeError>>;

/// What a stream is sent: a message, or the mark that the retained messages of its
/// subscription have all been delivered.
#[derive(Debug)]
pub(crate) enum Event {
    Message(Message),
    EndOfRetained,
}

/// What the handles ask the session task to do.
pub(crate) enum Command {
    Publish {
        message: Publish,
        reply: PublishReply,
    },
    Subscribe {
        id: u64,
        filter: String,
        events: crabode_queue::Sender<Event>,
        reply: SubscribeReply,
    },
    Unsubscribe {
        id: u64,
    },
    /// A hook, and whether a birth message runs it again.
    OnConnect(Hook, bool),
    RerunHooksOn {
        owner: u64,
        topic: String,
        payload: Vec<u8>,
    },
    StopRerunHooks {
        owner: u64,
    },
    Shutdown {
        farewell: Option<Publish>,
        reply: PublishReply,
    },
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Publish { .. } => "Publish",
            Self::Subscribe { .. } => "Subscribe",
            Self::Unsubscribe { .. } => "Unsubscribe",
            Self::OnConnect(..) => "OnConnect",
            Self::RerunHooksOn { .. } => "RerunHooksOn",
            Self::StopRerunHooks { .. } => "StopRerunHooks",
            Self::Shutdown { .. } => "Shutdown",
        })
    }
}

/// Why the session ends.
#[derive(Debug)]
enum Exit {
    Shutdown,
    Abandoned,
    Fatal(LinkError),
}

enum Served {
    Lost(LinkError),
    Exit(Exit),
}

/// Whether a stream still takes retained messages. The broker sends the retained messages
/// of a subscription right after it, and tells nothing that marks their end; the client
/// marks it (see [`FenceMode`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retained {
    /// The subscription is new (or renewed): retained messages are for this stream.
    Accepting,
    /// The broker has accepted the subscription; the retained messages are all queued
    /// before this marker, or (`None`) before the answer to the next ping.
    Fenced(Option<u64>),
    /// Retained messages are not for this stream, they were not asked for by it.
    Done,
}

/// How the end of the retained messages of a subscription is marked. The session subscribes to
/// a topic of its own, `<client id>/fence`, and after the broker accepts a subscription it
/// publishes a numbered marker there at QoS 1. The broker queues the marker behind the retained
/// messages that the subscription brought, so when the marker is back, they are all delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FenceMode {
    /// The broker has not answered the subscription to the fence topic yet.
    Subscribing,
    Markers,
    /// The answer to a ping marks the end instead: the broker refused the fence topic, a
    /// marker did not come back, or the client id makes no topic. A broker that holds
    /// messages back (Mosquitto, beyond 20 unacknowledged ones) answers the ping first.
    Pings,
}

struct StreamEntry {
    filter: String,
    events: crabode_queue::Sender<Event>,
    retained: Retained,
    /// Waiting for the broker's acceptance.
    join: Option<SubscribeReply>,
}

/// The message that makes the session run its connect hooks again.
struct Trigger {
    owner: u64,
    topic: String,
    payload: Vec<u8>,
}

/// A retained QoS 1 publish that waits for a connection.
struct Queued {
    message: Publish,
    reply: PublishReply,
}

/// A publish that was handed to the connection and is not finished.
struct Pending {
    /// Where its bytes start in the bytes of this connection.
    start: u64,
    reply: Option<PublishReply>,
}

struct SubscribePending {
    filter: String,
    /// The streams this subscription is for.
    covered: Vec<u64>,
    /// It is the subscription to the fence topic.
    fence: bool,
}

struct Flush {
    start: u64,
    end: u64,
    reply: PublishReply,
}

/// One connection, after the handshake.
struct Link {
    reader: ReadHalf<Box<dyn Stream>>,
    writer: WriteHalf<Box<dyn Stream>>,
    inbuf: Vec<u8>,
    /// Encoded packets that the socket has not taken yet.
    outbuf: Vec<u8>,
    /// The bytes encoded so far, and the bytes the socket has taken.
    queued_bytes: u64,
    written_bytes: u64,
    unflushed: bool,
    last_sent: Instant,
    last_received: Instant,
    /// `PINGREQ`s the broker has not answered, and since when the oldest is waited for.
    unanswered_pings: u32,
    waiting_since: Instant,
    next_pkid: u16,
    /// QoS 1 publishes that wait for `PUBACK`.
    acks: HashMap<u16, Pending>,
    /// QoS 0 publishes that wait until their bytes are written.
    flushes: VecDeque<Flush>,
    subacks: HashMap<u16, SubscribePending>,
    unsubacks: Vec<u16>,
    fence: FenceMode,
    /// The last marker published.
    markers: u64,
    /// Since when a marker has been waited for, while one is.
    marker_wait: Option<Instant>,
}

impl Link {
    fn send(&mut self, packet: &Packet) -> Result<(), packet::EncodeError> {
        packet::encode(packet, &mut self.outbuf)?;
        self.queued_bytes = self.written_bytes + self.outbuf.len() as u64;
        self.last_sent = Instant::now();
        Ok(())
    }

    fn ping(&mut self) {
        if self.send(&Packet::PingReq).is_ok() {
            if self.unanswered_pings == 0 {
                self.waiting_since = Instant::now();
            }
            self.unanswered_pings += 1;
        }
    }

    fn answered_ping(&mut self) {
        self.unanswered_pings = self.unanswered_pings.saturating_sub(1);
        if self.unanswered_pings > 0 {
            self.waiting_since = Instant::now();
        }
    }

    /// A packet id that nothing in flight uses.
    fn alloc_pkid(&mut self) -> Option<u16> {
        for _ in 0..=u16::MAX {
            self.next_pkid = self.next_pkid.checked_add(1).unwrap_or(1);
            let id = self.next_pkid;
            if !self.acks.contains_key(&id)
                && !self.subacks.contains_key(&id)
                && !self.unsubacks.contains(&id)
            {
                return Some(id);
            }
        }
        None
    }

    /// Starts a publish. The reply, if any, comes when it is written (QoS 0) or
    /// acknowledged (QoS 1).
    fn publish(&mut self, message: &Publish, reply: Option<PublishReply>) {
        let fail = |reply: Option<PublishReply>, error| {
            if let Some(reply) = reply {
                drop(reply.send(Err(error)));
            }
        };
        let start = self.queued_bytes;
        let (qos, pkid) = match message.qos {
            QoS::AtMostOnce => (QoS::AtMostOnce, None),
            QoS::AtLeastOnce => match self.alloc_pkid() {
                Some(pkid) => (QoS::AtLeastOnce, Some(pkid)),
                None => {
                    return fail(
                        reply,
                        PublishError::Invalid("too many messages wait for an answer"),
                    );
                }
            },
        };
        let packet = Packet::Publish(PublishPacket {
            dup: false,
            qos,
            retain: message.retain,
            topic: message.topic.clone(),
            pkid,
            payload: message.payload.clone(),
        });
        if self.send(&packet).is_err() {
            return fail(reply, PublishError::Invalid("the message is too large"));
        }
        match pkid {
            Some(pkid) => {
                self.acks.insert(pkid, Pending { start, reply });
            }
            None => {
                if let Some(reply) = reply {
                    self.flushes.push_back(Flush {
                        start,
                        end: self.queued_bytes,
                        reply,
                    });
                }
            }
        }
    }

    /// Answers the QoS 0 publishes whose bytes are all written.
    fn resolve_flushes(&mut self) {
        while self
            .flushes
            .front()
            .is_some_and(|flush| flush.end <= self.written_bytes)
        {
            if let Some(flush) = self.flushes.pop_front() {
                drop(flush.reply.send(Ok(())));
            }
        }
    }

    /// The connection is gone: what was not acknowledged was either never started or has an
    /// unknown outcome.
    fn fail_pending(&mut self) {
        let written = self.written_bytes;
        let error = |start: u64| {
            if written <= start {
                PublishError::NotConnected
            } else {
                PublishError::OutcomeUnknown
            }
        };
        for (_, pending) in self.acks.drain() {
            if let Some(reply) = pending.reply {
                drop(reply.send(Err(error(pending.start))));
            }
        }
        for flush in self.flushes.drain(..) {
            drop(flush.reply.send(Err(error(flush.start))));
        }
    }
}

/// A shutdown in progress: waiting for the farewell.
struct Closing {
    reply: PublishReply,
    /// The farewell's own answer.
    done: Option<oneshot::Receiver<Result<(), PublishError>>>,
    deadline: Instant,
}

pub(crate) struct Session {
    connector: Arc<dyn Connect>,
    options: Arc<Options>,
    commands: mpsc::UnboundedReceiver<Command>,
    state: watch::Sender<ConnectionState>,
    hooks: Vec<(Hook, bool)>,
    streams: BTreeMap<u64, StreamEntry>,
    /// Retained QoS 1 publishes that wait for a connection, oldest first, one per topic.
    queued: VecDeque<Queued>,
    connections: u64,
    trigger: Option<Trigger>,
    rerun_hooks: bool,
    /// `<client id>/fence`, unless that is no topic.
    fence_topic: Option<String>,
}

impl Session {
    pub(crate) fn new(
        connector: Arc<dyn Connect>,
        options: Options,
        commands: mpsc::UnboundedReceiver<Command>,
        state: watch::Sender<ConnectionState>,
    ) -> Self {
        let fence_topic = Some(format!("{}/fence", options.client_id))
            .filter(|topic| !options.client_id.is_empty() && topic::is_valid_topic(topic));
        Self {
            connector,
            options: Arc::new(options),
            commands,
            state,
            hooks: Vec::new(),
            streams: BTreeMap::new(),
            queued: VecDeque::new(),
            connections: 0,
            trigger: None,
            rerun_hooks: false,
            fence_topic,
        }
    }

    pub(crate) async fn run(mut self) {
        let mut backoff = BACKOFF_START;
        let exit = loop {
            let attempt = handshake(self.connector.clone(), self.options.clone());
            let (error, attempts) = match self.offline(attempt).await {
                Err(exit) => break exit,
                Ok(Err(error)) if error.is_fatal() => break Exit::Fatal(error),
                Ok(Err(error)) => (error, None),
                Ok(Ok(link)) => {
                    self.connections += 1;
                    self.state.send_replace(ConnectionState::Connected {
                        connections: self.connections,
                    });
                    tracing::info!(
                        connections = self.connections,
                        "connected to the MQTT broker"
                    );
                    let connected_at = Instant::now();
                    match self.serve(link).await {
                        Served::Exit(exit) => break exit,
                        Served::Lost(error) => {
                            if connected_at.elapsed() >= STABLE {
                                backoff = BACKOFF_START;
                            }
                            (error, Some(1))
                        }
                    }
                }
            };
            // `attempts`: the loss of a good connection is the first failure of a row.
            let attempt_number = match (attempts, self.state.borrow().clone()) {
                (Some(first), _) => first,
                (None, ConnectionState::Reconnecting { attempt, .. }) => attempt + 1,
                (None, _) => 1,
            };
            let retry_in = backoff;
            backoff = (backoff * 2).min(BACKOFF_MAX);
            tracing::warn!(%error, attempt = attempt_number, ?retry_in, "no MQTT connection, will try again");
            self.state.send_replace(ConnectionState::Reconnecting {
                cause: error,
                attempt: attempt_number,
                retry_in,
            });
            if let Err(exit) = self.offline(tokio::time::sleep(retry_in)).await {
                break exit;
            }
        };
        let reason = match exit {
            Exit::Shutdown => CloseReason::Requested,
            Exit::Abandoned => CloseReason::Abandoned,
            Exit::Fatal(error) => {
                tracing::error!(%error, "the MQTT broker refused the connection: giving up");
                CloseReason::Fatal(error)
            }
        };
        // Dropping `self` ends the streams and answers what waits with `Closed`.
        self.state.send_replace(ConnectionState::Closed(reason));
    }

    /// Runs `future` while there is no connection, doing what the handles ask in the
    /// meantime. `Err` when the session ends.
    async fn offline<F: Future>(&mut self, future: F) -> Result<F::Output, Exit> {
        tokio::pin!(future);
        loop {
            tokio::select! {
                output = &mut future => return Ok(output),
                command = self.commands.recv() => match command {
                    None => return Err(Exit::Abandoned),
                    Some(command) => {
                        if let Some((farewell, reply)) = self.handle_command(None, command) {
                            // Nothing can be said without a connection.
                            let result = match farewell {
                                Some(_) => Err(PublishError::NotConnected),
                                None => Ok(()),
                            };
                            drop(reply.send(result));
                            return Err(Exit::Shutdown);
                        }
                    }
                },
            }
        }
    }

    /// Does what a handle asked. `Some(farewell and reply)` for a shutdown.
    fn handle_command(
        &mut self,
        link: Option<&mut Link>,
        command: Command,
    ) -> Option<(Option<Publish>, PublishReply)> {
        match command {
            Command::Publish { message, reply } => match link {
                Some(link) => link.publish(&message, Some(reply)),
                None => self.queue_or_refuse(message, reply),
            },
            Command::Subscribe {
                id,
                filter,
                events,
                reply,
            } => {
                self.streams.insert(
                    id,
                    StreamEntry {
                        filter: filter.clone(),
                        events,
                        retained: Retained::Accepting,
                        join: Some(reply),
                    },
                );
                if let Some(link) = link {
                    send_subscribe(link, filter, vec![id]);
                }
            }
            Command::Unsubscribe { id } => self.remove_stream(link, id),
            Command::OnConnect(hook, rerun) => {
                if let Some(link) = link {
                    run_hook(
                        link,
                        &hook,
                        ConnectInfo {
                            connections: self.connections,
                        },
                    );
                }
                self.hooks.push((hook, rerun));
            }
            Command::RerunHooksOn {
                owner,
                topic,
                payload,
            } => {
                let old = self.trigger.take();
                self.trigger = Some(Trigger {
                    owner,
                    topic: topic.clone(),
                    payload,
                });
                if let Some(link) = link {
                    send_subscribe(link, topic.clone(), Vec::new());
                    if let Some(old) = old
                        && old.topic != topic
                    {
                        self.release_filter(Some(link), old.topic);
                    }
                }
            }
            Command::StopRerunHooks { owner } => {
                if self
                    .trigger
                    .as_ref()
                    .is_some_and(|trigger| trigger.owner == owner)
                    && let Some(old) = self.trigger.take()
                {
                    self.release_filter(link, old.topic);
                }
            }
            Command::Shutdown { farewell, reply } => return Some((farewell, reply)),
        }
        None
    }

    /// A publish while there is no connection.
    fn queue_or_refuse(&mut self, message: Publish, reply: PublishReply) {
        if message.qos != QoS::AtLeastOnce || !message.retain {
            drop(reply.send(Err(PublishError::NotConnected)));
            return;
        }
        // The latest per topic wins.
        if let Some(position) = self
            .queued
            .iter()
            .position(|queued| queued.message.topic == message.topic)
            && let Some(old) = self.queued.remove(position)
        {
            drop(old.reply.send(Err(PublishError::Superseded)));
        }
        self.queued.push_back(Queued { message, reply });
    }

    /// Takes a stream away, and ends the broker's subscription if it was the last one of its
    /// filter.
    fn remove_stream(&mut self, link: Option<&mut Link>, id: u64) {
        let Some(removed) = self.streams.remove(&id) else {
            return;
        };
        self.release_filter(link, removed.filter);
    }

    /// Ends the broker's subscription to `filter` unless a stream or the birth trigger still
    /// needs it.
    fn release_filter(&mut self, link: Option<&mut Link>, filter: String) {
        if self.streams.values().any(|other| other.filter == filter)
            || self.fence_topic.as_ref() == Some(&filter)
            || self
                .trigger
                .as_ref()
                .is_some_and(|trigger| trigger.topic == filter)
        {
            return;
        }
        if let Some(link) = link
            && let Some(pkid) = link.alloc_pkid()
        {
            link.unsubacks.push(pkid);
            drop(link.send(&Packet::Unsubscribe {
                pkid,
                filters: vec![filter],
            }));
        }
    }

    /// The first things on a new connection, in this order: the fence topic, the hooks,
    /// subscribing again, the publishes that waited.
    fn on_connected(&mut self, link: &mut Link) {
        match &self.fence_topic {
            Some(fence) => {
                link.fence = FenceMode::Subscribing;
                send_subscribe_to(link, fence.clone(), Vec::new(), true);
            }
            None => link.fence = FenceMode::Pings,
        }
        let info = ConnectInfo {
            connections: self.connections,
        };
        self.rerun_hooks = false;
        for (hook, _) in &self.hooks {
            run_hook(link, hook, info);
        }
        let mut filters: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for (id, stream) in &mut self.streams {
            stream.retained = Retained::Accepting;
            filters.entry(stream.filter.clone()).or_default().push(*id);
        }
        for (filter, covered) in filters {
            send_subscribe(link, filter, covered);
        }
        if let Some(trigger) = &self.trigger {
            send_subscribe(link, trigger.topic.clone(), Vec::new());
        }
        while let Some(queued) = self.queued.pop_front() {
            link.publish(&queued.message, Some(queued.reply));
        }
    }

    /// Serves one connection until it ends.
    async fn serve(&mut self, mut link: Link) -> Served {
        self.on_connected(&mut link);
        let mut closing: Option<Closing> = None;
        let keep_alive = Duration::from_secs(u64::from(self.options.keep_alive_secs()));
        // What came in right behind the `CONNACK` has not been looked at yet.
        if let Err(error) = self.process_input(&mut link) {
            return self.lose(link, None, error).await;
        }
        self.rerun(&mut link, false);
        let lost = loop {
            let waiting = link.unanswered_pings > 0;
            let ping_at = if waiting {
                link.last_sent + keep_alive
            } else {
                link.last_sent.min(link.last_received) + keep_alive
            };
            let silent_at = link.waiting_since.max(link.last_received) + keep_alive / 2;
            let timers = !keep_alive.is_zero();
            let deadline = closing.as_ref().map(|closing| closing.deadline);
            let marker_due = link.marker_wait.map(|since| since + MARKER_WAIT);
            tokio::select! {
                read = link.reader.read_buf(&mut link.inbuf) => match read {
                    Ok(0) => break LinkError::PeerClosed,
                    Ok(_) => {
                        link.last_received = Instant::now();
                        let ended = read_ready(&mut link);
                        if let Err(error) = self.process_input(&mut link) {
                            return self.lose(link, closing, error).await;
                        }
                        self.rerun(&mut link, closing.is_some());
                        if let Some(error) = ended {
                            break error;
                        }
                    }
                    Err(error) => break error.into(),
                },
                written = async {
                    // Write what is queued; when all of it is written, flush.
                    if link.outbuf.is_empty() {
                        link.writer.flush().await.map(|()| None)
                    } else {
                        link.writer.write(&link.outbuf).await.map(Some)
                    }
                }, if !link.outbuf.is_empty() || link.unflushed => match written {
                    Ok(Some(0)) => break LinkError::PeerClosed,
                    Ok(Some(count)) => {
                        link.outbuf.drain(..count);
                        link.written_bytes += count as u64;
                        link.unflushed = true;
                        link.resolve_flushes();
                    }
                    Ok(None) => link.unflushed = false,
                    Err(error) => break error.into(),
                },
                command = self.commands.recv() => {
                    let Some(command) = command else {
                        link.fail_pending();
                        return Served::Exit(Exit::Abandoned);
                    };
                    if closing.is_some() {
                        refuse_while_closing(command);
                        continue;
                    }
                    if let Some((farewell, reply)) = self.handle_command(Some(&mut link), command) {
                        let done = farewell.map(|farewell| {
                            let (sender, receiver) = oneshot::channel();
                            link.publish(&farewell, Some(sender));
                            receiver
                        });
                        closing = Some(Closing {
                            reply,
                            done,
                            deadline: Instant::now() + FAREWELL_TIMEOUT,
                        });
                    }
                }
                () = sleep_until(ping_at), if timers => link.ping(),
                () = sleep_until(marker_due.unwrap_or_else(Instant::now)), if marker_due.is_some() => {
                    tracing::warn!(topic = ?self.fence_topic, "the MQTT broker did not send back the client's marker on its own fence topic within 10 s (may the client publish there?): the end of the retained messages of a subscription is now the answer to a ping, which can come before all of them");
                    link.fence = FenceMode::Pings;
                    self.end_retained(&mut link, u64::MAX);
                }
                () = sleep_until(silent_at), if timers && waiting => break LinkError::KeepAliveTimeout,
                result = async {
                    match closing.as_mut().and_then(|closing| closing.done.as_mut()) {
                        Some(done) => done.await.unwrap_or(Err(PublishError::Closed)),
                        None => Ok(()),
                    }
                }, if closing.is_some() => {
                    return self.finish_shutdown(link, closing, result).await;
                }
                () = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                    return self.finish_shutdown(link, closing, Err(PublishError::OutcomeUnknown)).await;
                }
            }
        };
        self.lose(link, closing, lost).await
    }

    /// Runs the hooks that a birth message repeats, if one arrived. Not while the session is
    /// closing: the broker has been told "offline" and the clean disconnect would keep what a
    /// rerun said.
    fn rerun(&mut self, link: &mut Link, closing: bool) {
        if !std::mem::take(&mut self.rerun_hooks) || closing {
            return;
        }
        let info = ConnectInfo {
            connections: self.connections,
        };
        for (hook, rerun) in &self.hooks {
            if *rerun {
                run_hook(link, hook, info);
            }
        }
    }

    /// Handles every whole packet in the input buffer, then takes them all out of it at once.
    fn process_input(&mut self, link: &mut Link) -> Result<(), LinkError> {
        let mut handled = 0;
        while let Some((packet, used)) =
            packet::decode(&link.inbuf[handled..], self.options.max_packet_size)
                .map_err(|error| LinkError::Protocol(error.to_string()))?
        {
            handled += used;
            self.handle_packet(link, packet)?;
        }
        link.inbuf.drain(..handled);
        Ok(())
    }

    /// The connection ended without being asked to.
    async fn lose(&mut self, mut link: Link, closing: Option<Closing>, error: LinkError) -> Served {
        link.fail_pending();
        if let Some(closing) = closing {
            // A shutdown was under way: the session ends, there is no reconnect.
            let result = match closing.done {
                Some(done) => done.await.unwrap_or(Err(PublishError::NotConnected)),
                None => Ok(()),
            };
            drop(closing.reply.send(result));
            return Served::Exit(Exit::Shutdown);
        }
        Served::Lost(error)
    }

    /// Says goodbye: `DISCONNECT`, then closes the connection.
    async fn finish_shutdown(
        &mut self,
        mut link: Link,
        closing: Option<Closing>,
        result: Result<(), PublishError>,
    ) -> Served {
        if let Some(closing) = closing {
            drop(closing.reply.send(result));
        }
        drop(link.send(&Packet::Disconnect));
        // Written and flushed, so that the broker reads it before it sees the end.
        drop(
            timeout(FAREWELL_TIMEOUT, async {
                link.writer.write_all(&link.outbuf).await?;
                link.writer.flush().await?;
                link.writer.shutdown().await
            })
            .await,
        );
        link.fail_pending();
        Served::Exit(Exit::Shutdown)
    }

    fn handle_packet(&mut self, link: &mut Link, packet: Packet) -> Result<(), LinkError> {
        match packet {
            Packet::Publish(publish) => self.deliver(link, publish),
            Packet::PubAck(pkid) => {
                // An acknowledgement of nothing we know is ignored, like a late one.
                if let Some(pending) = link.acks.remove(&pkid)
                    && let Some(reply) = pending.reply
                {
                    drop(reply.send(Ok(())));
                }
            }
            Packet::SubAck { pkid, codes } => {
                let Some(pending) = link.subacks.remove(&pkid) else {
                    return Err(LinkError::Protocol("a SUBACK for no SUBSCRIBE".into()));
                };
                let [code] = codes[..] else {
                    return Err(LinkError::Protocol(
                        "a SUBACK with the wrong number of codes".into(),
                    ));
                };
                self.subscribed(link, pending, code == 0x80);
            }
            Packet::UnsubAck(pkid) => link.unsubacks.retain(|id| *id != pkid),
            Packet::PingResp => {
                link.answered_ping();
                // Every retained message that the broker queued before this answer has been
                // delivered: the streams that were waiting for them are complete.
                for stream in self.streams.values_mut() {
                    if stream.retained == Retained::Fenced(None) {
                        stream.retained = Retained::Done;
                        // A stream that is gone does not need the mark.
                        let _ = stream.events.send_unlimited(Event::EndOfRetained);
                    }
                }
            }
            Packet::ConnAck { .. }
            | Packet::Connect(_)
            | Packet::Subscribe { .. }
            | Packet::Unsubscribe { .. }
            | Packet::PingReq
            | Packet::Disconnect => {
                return Err(LinkError::Protocol(
                    "the broker sent a packet that only a client sends".into(),
                ));
            }
        }
        Ok(())
    }

    /// The broker answered a `SUBSCRIBE`.
    fn subscribed(&mut self, link: &mut Link, pending: SubscribePending, refused: bool) {
        if pending.fence {
            link.fence = if refused {
                tracing::warn!(topic = %pending.filter, "the MQTT broker refused the subscription to the client's own fence topic: the end of the retained messages of a subscription is now the answer to a ping, which can come before all of them");
                FenceMode::Pings
            } else {
                FenceMode::Markers
            };
            return;
        }
        let marker = (link.fence == FenceMode::Markers).then(|| link.markers + 1);
        if refused
            && pending.covered.is_empty()
            && self
                .trigger
                .as_ref()
                .is_some_and(|trigger| trigger.topic == pending.filter)
        {
            tracing::warn!(filter = %pending.filter, "the MQTT broker refused the subscription to Home Assistant's birth message");
        }
        let mut fenced = false;
        for id in pending.covered {
            let Some(stream) = self.streams.get_mut(&id) else {
                continue;
            };
            if refused {
                match stream.join.take() {
                    // A new stream: the caller is told, and there is no stream.
                    Some(join) => {
                        drop(join.send(Err(SubscribeError::Refused)));
                        self.streams.remove(&id);
                    }
                    // One that was subscribed before: it stays, and says nothing from now.
                    None => {
                        tracing::warn!(filter = %pending.filter, "the MQTT broker refused a subscription it had accepted before");
                    }
                }
            } else {
                if let Some(join) = stream.join.take() {
                    drop(join.send(Ok(())));
                }
                if stream.retained == Retained::Accepting {
                    stream.retained = Retained::Fenced(marker);
                    fenced = true;
                }
            }
        }
        if fenced {
            match (marker, &self.fence_topic) {
                (Some(marker), Some(fence)) => {
                    link.markers = marker;
                    link.publish(
                        &Publish::new(fence.clone(), marker.to_string()).qos(QoS::AtLeastOnce),
                        None,
                    );
                    link.marker_wait.get_or_insert_with(Instant::now);
                }
                _ => link.ping(),
            }
        }
    }

    /// The marker `up_to` is back: the streams fenced by it or an earlier one have all their
    /// retained messages.
    fn end_retained(&mut self, link: &mut Link, up_to: u64) {
        let mut waiting = false;
        for stream in self.streams.values_mut() {
            if let Retained::Fenced(Some(marker)) = stream.retained {
                if marker <= up_to {
                    stream.retained = Retained::Done;
                    let _ = stream.events.send_unlimited(Event::EndOfRetained);
                } else {
                    waiting = true;
                }
            }
        }
        link.marker_wait = waiting.then(Instant::now);
    }

    /// A message from the broker goes to every stream whose filter matches.
    fn deliver(&mut self, link: &mut Link, publish: PublishPacket) {
        if self.fence_topic.as_deref() == Some(publish.topic.as_str()) {
            if let Some(pkid) = publish.pkid {
                drop(link.send(&Packet::PubAck(pkid)));
            }
            let marker = std::str::from_utf8(&publish.payload)
                .ok()
                .and_then(|text| text.parse::<u64>().ok());
            if let Some(marker) = marker {
                self.end_retained(link, marker);
            }
            return;
        }
        let message = Message {
            topic: publish.topic,
            payload: publish.payload,
            retain: publish.retain,
        };
        if let Some(trigger) = &self.trigger
            && !message.retain
            && message.topic == trigger.topic
            && message.payload == trigger.payload
        {
            self.rerun_hooks = true;
        }
        let mut closed = Vec::new();
        for (id, stream) in &self.streams {
            if !topic::matches(&stream.filter, &message.topic) {
                continue;
            }
            // A retained message is the answer to a subscription: only for streams that
            // asked for it just now.
            if message.retain && stream.retained == Retained::Done {
                continue;
            }
            if stream.events.send(Event::Message(message.clone())).is_err() {
                closed.push(*id);
            }
        }
        if let Some(pkid) = publish.pkid {
            drop(link.send(&Packet::PubAck(pkid)));
        }
        for id in closed {
            self.remove_stream(Some(link), id);
        }
    }
}

/// A command that arrives while the session is closing.
fn refuse_while_closing(command: Command) {
    match command {
        Command::Publish { reply, .. } | Command::Shutdown { reply, .. } => {
            drop(reply.send(Err(PublishError::Closed)));
        }
        Command::Subscribe { reply, .. } => drop(reply.send(Err(SubscribeError::Closed))),
        Command::Unsubscribe { .. }
        | Command::OnConnect(..)
        | Command::RerunHooksOn { .. }
        | Command::StopRerunHooks { .. } => {}
    }
}

/// Reads what the socket has ready without waiting, so that what arrived together is handled
/// together. `Some` when the connection ended meanwhile.
fn read_ready(link: &mut Link) -> Option<LinkError> {
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..64 {
        let mut read = std::pin::pin!(link.reader.read_buf(&mut link.inbuf));
        match read.as_mut().poll(&mut cx) {
            Poll::Ready(Ok(0)) => return Some(LinkError::PeerClosed),
            Poll::Ready(Ok(_)) => {}
            Poll::Ready(Err(error)) => return Some(error.into()),
            Poll::Pending => return None,
        }
    }
    None
}

fn send_subscribe(link: &mut Link, filter: String, covered: Vec<u64>) {
    send_subscribe_to(link, filter, covered, false);
}

fn send_subscribe_to(link: &mut Link, filter: String, covered: Vec<u64>, fence: bool) {
    let Some(pkid) = link.alloc_pkid() else {
        // 65535 requests in flight: the connection is broken in some other way.
        return;
    };
    drop(link.send(&Packet::Subscribe {
        pkid,
        filters: vec![(filter.clone(), QoS::AtLeastOnce)],
    }));
    link.subacks.insert(
        pkid,
        SubscribePending {
            filter,
            covered,
            fence,
        },
    );
}

fn run_hook(link: &mut Link, hook: &Hook, info: ConnectInfo) {
    for message in hook(&info) {
        if topic::is_valid_topic(&message.topic) {
            link.publish(&message, None);
        } else {
            tracing::warn!(topic = %message.topic, "a connect hook returned a message with an invalid topic; skipped");
        }
    }
}

// ---- Connecting ----

/// Connects, sends `CONNECT` and reads the answer, all within the connect timeout.
async fn handshake(connector: Arc<dyn Connect>, options: Arc<Options>) -> Result<Link, LinkError> {
    match timeout(
        options.connect_timeout,
        handshake_inner(&*connector, &options),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => Err(LinkError::ConnectTimeout),
    }
}

fn connect_packet(options: &Options) -> Packet {
    Packet::Connect(packet::Connect {
        protocol_level: 4,
        client_id: options.client_id.clone(),
        keep_alive: options.keep_alive_secs(),
        clean_session: true,
        username: options.credentials.as_ref().map(|(user, _)| user.clone()),
        password: options
            .credentials
            .as_ref()
            .map(|(_, password)| password.as_bytes().to_vec()),
        will: options.will.as_ref().map(|will| packet::Will {
            topic: will.topic.clone(),
            payload: will.payload.clone(),
            qos: will.qos,
            retain: will.retain,
        }),
    })
}

async fn handshake_inner(connector: &dyn Connect, options: &Options) -> Result<Link, LinkError> {
    let stream = connector.connect().await?;
    let (mut reader, mut writer) = tokio::io::split(stream);
    let mut out = Vec::new();
    packet::encode(&connect_packet(options), &mut out)
        .map_err(|error| LinkError::Protocol(error.to_string()))?;
    writer.write_all(&out).await?;
    writer.flush().await?;
    let mut inbuf = Vec::new();
    let packet = loop {
        match packet::decode(&inbuf, options.max_packet_size) {
            Ok(Some((packet, used))) => {
                inbuf.drain(..used);
                break packet;
            }
            Ok(None) => {}
            Err(error) => return Err(LinkError::Protocol(error.to_string())),
        }
        if reader.read_buf(&mut inbuf).await? == 0 {
            return Err(LinkError::PeerClosed);
        }
    };
    match packet {
        Packet::ConnAck { code: 0, .. } => {}
        Packet::ConnAck { code, .. } => {
            return Err(match Refusal::from_code(code) {
                Some(refusal) => LinkError::Refused(refusal),
                None => LinkError::Protocol(format!("CONNACK with the unknown code {code}")),
            });
        }
        _ => {
            return Err(LinkError::Protocol(
                "the first packet from the broker was not CONNACK".into(),
            ));
        }
    }
    let now = Instant::now();
    Ok(Link {
        reader,
        writer,
        inbuf,
        outbuf: Vec::new(),
        queued_bytes: 0,
        written_bytes: 0,
        unflushed: false,
        last_sent: now,
        last_received: now,
        unanswered_pings: 0,
        waiting_since: now,
        next_pkid: 0,
        acks: HashMap::new(),
        flushes: VecDeque::new(),
        subacks: HashMap::new(),
        unsubacks: Vec::new(),
        fence: FenceMode::Pings,
        markers: 0,
        marker_wait: None,
    })
}
