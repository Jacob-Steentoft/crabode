//! The public handles: [`Client`], [`Subscription`] and [`ConnectionState`].

use std::borrow::Cow;
use std::collections::VecDeque;
use std::future::poll_fn;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use futures_core::Stream;
use tokio::sync::{mpsc, oneshot, watch};

use crate::session::{Command, Event, Hook, Session};
use crate::topic;
use crate::transport::Connect;
use crate::{
    CloseReason, Lagged, LinkError, Message, Options, OptionsError, Publish, PublishError,
    SkipLagged, SubscribeError,
};

/// What the client is doing about its connection. See [`Client::state`] and
/// [`Client::watch_state`].
///
/// The enum may grow.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectionState {
    /// The first connection is being made. The client has not been connected yet.
    Connecting,
    /// Connected, and logged in with the broker. `connections` counts the connections made
    /// since the client started (1 for the first, 2 after the first reconnect, ...), so that
    /// someone who watches the state sees a reconnect even if the short time in between was
    /// missed.
    Connected {
        /// The number of this connection.
        connections: u64,
    },
    /// Not connected, and trying again. The client is in this state from the moment the
    /// connection was lost (or a try failed) until a try succeeds.
    Reconnecting {
        /// Why the last connection or the last try ended.
        cause: LinkError,
        /// How many tries in a row have failed since the last good connection. The loss of a
        /// connection counts as one.
        attempt: u32,
        /// How long the client waits before the next try (1 s, doubling, at most 60 s; no random
        /// part). A try that is under way when this is read has been waiting for this long
        /// already.
        retry_in: Duration,
    },
    /// The client will not connect again. See [`CloseReason`].
    Closed(CloseReason),
}

/// What a connect hook is told. See [`Client::on_connect`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConnectInfo {
    /// The number of this connection since the client started: 1 for the first.
    pub connections: u64,
}

impl ConnectInfo {
    /// Whether this is the first connection since the client started, and not a reconnect.
    #[must_use]
    pub fn is_first(&self) -> bool {
        self.connections == 1
    }
}

/// A connection to an MQTT broker that reconnects by itself. Cloning it is cheap, and every
/// clone is the same session.
///
/// A background task owns the connection. It ends when the client is
/// [shut down](Self::shutdown), when the broker refuses the login in a way that waiting does
/// not fix, or when the last handle (a `Client` or a [`Subscription`]) is dropped.
///
/// See the [crate documentation](crate) for the behaviour as a whole.
///
/// # Queues
///
/// Messages and commands wait in a queue until the connection takes them, and that queue has
/// no limit, like the one of `crabode-client`: what bounds it is the callers, because a publish at
/// QoS 1 and a subscription wait for their answer, and a publish at QoS 0 waits until it has
/// been written. The messages of a [`Subscription`] wait in a queue of their own, up to
/// [`Options::queue_limit`]: see there. The only publishes that wait through a disconnection are
/// retained QoS 1 ones, and there is at most one per topic.
#[derive(Debug, Clone)]
pub struct Client {
    commands: mpsc::UnboundedSender<Command>,
    state: watch::Receiver<ConnectionState>,
    ids: Arc<AtomicU64>,
    max_packet_size: usize,
    queue_limit: NonZeroUsize,
}

impl Client {
    /// Starts the session: a task that connects through `connector` and keeps the connection
    /// up. It returns at once; the connection is made in the background. Use
    /// [`wait_connected`](Self::wait_connected) to wait for it.
    ///
    /// Must be called from within a Tokio runtime.
    ///
    /// # Errors
    ///
    /// When `options` make no sense (see [`Options`]). Nothing is started then.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::{Client, Options};
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// // In a program: `Client::start(Tcp::new("localhost:1883"), options)`.
    /// let client = Client::start(broker.connector(), Options::new("automations"))?;
    /// client.wait_connected().await?;
    ///
    /// // Options that make no sense are refused, and nothing is started.
    /// let too_long = Options::new("automations").keep_alive(std::time::Duration::from_secs(70_000));
    /// assert!(Client::start(broker.connector(), too_long).is_err());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    pub fn start(connector: impl Connect, options: Options) -> Result<Self, OptionsError> {
        options.validate()?;
        let (commands, command_queue) = mpsc::unbounded_channel();
        let (state_sender, state) = watch::channel(ConnectionState::Connecting);
        let max_packet_size = options.max_packet_size;
        let queue_limit = options.queue_limit;
        let session = Session::new(Arc::new(connector), options, command_queue, state_sender);
        tokio::spawn(session.run());
        Ok(Self {
            commands,
            state,
            ids: Arc::new(AtomicU64::new(0)),
            max_packet_size,
            queue_limit,
        })
    }

    /// The [`queue_limit`](Options::queue_limit) of the client, for queues of the same kind.
    pub(crate) fn queue_limit(&self) -> NonZeroUsize {
        self.queue_limit
    }

    /// What the client is doing now.
    #[must_use]
    pub fn state(&self) -> ConnectionState {
        self.state.borrow().clone()
    }

    /// A receiver that follows the [state](ConnectionState): `changed().await` for the next
    /// change, `borrow()` for the current one.
    #[must_use]
    pub fn watch_state(&self) -> watch::Receiver<ConnectionState> {
        self.state.clone()
    }

    /// Waits until the client is connected; at once if it is.
    ///
    /// This waits for ever for a broker that is not there, because the client keeps trying:
    /// put a `tokio::time::timeout` around it if the program should do something else after a
    /// while. It does not wait for ever for a broker that refuses the login: that ends the
    /// client, and the error is the reason.
    ///
    /// # Errors
    ///
    /// The [`CloseReason`] when the client has closed or closes while waiting.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Nothing is changed by waiting; dropping the future only stops the waiting.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    ///
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::{Client, Options};
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// broker.refuse_connections(true);
    /// let client = Client::start(broker.connector(), Options::new("automations"))?;
    ///
    /// // A broker that is not there is waited for for ever: give up after a while.
    /// let waited = tokio::time::timeout(Duration::from_secs(30), client.wait_connected()).await;
    /// assert!(waited.is_err());
    ///
    /// // It connects as soon as the broker accepts.
    /// broker.refuse_connections(false);
    /// client.wait_connected().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    pub async fn wait_connected(&self) -> Result<(), CloseReason> {
        let mut state = self.state.clone();
        loop {
            match &*state.borrow_and_update() {
                ConnectionState::Connected { .. } => return Ok(()),
                ConnectionState::Closed(reason) => return Err(reason.clone()),
                _ => {}
            }
            if state.changed().await.is_err() {
                // The session task is gone without a word: it was dropped or it panicked.
                return Err(CloseReason::Abandoned);
            }
        }
    }

    /// Publishes a message.
    ///
    /// - At QoS 0 the call returns when the message has been written to the connection; at
    ///   QoS 1 when the broker has acknowledged it.
    /// - While there is no connection, a **retained QoS 1** message waits and is sent after
    ///   the reconnect; the call then returns when the broker acknowledges it, which can be a
    ///   long time later. A newer retained QoS 1 message to the same topic takes its place
    ///   (the older call returns [`PublishError::Superseded`]). Every other message fails at
    ///   once with [`PublishError::NotConnected`]. See the
    ///   [crate documentation](crate#a-publish-while-there-is-no-connection) for why.
    /// - A message that is waiting is sent even if the call is no longer awaited (the future
    ///   was dropped).
    /// - Nothing is repeated: a message that was in flight when the connection ended fails
    ///   with [`PublishError::OutcomeUnknown`].
    ///
    /// # Errors
    ///
    /// See [`PublishError`]; [`not_sent`](PublishError::not_sent) says whether the message
    /// certainly did not go out.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe in the sense that matters: the message is handed to the connection when the
    /// future first runs, so dropping it while it waits loses only the result. The message is
    /// still sent (or fails), and nothing is sent twice.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::{Client, Options, Publish, PublishError, QoS};
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// let client = Client::start(broker.connector(), Options::new("automations"))?;
    /// client.wait_connected().await?;
    ///
    /// // State: retained, at QoS 1, so that Home Assistant finds it after a restart.
    /// let state = Publish::text("porch/light/state", "ON").qos(QoS::AtLeastOnce).retain(true);
    /// client.publish(state).await?;
    /// assert_eq!(broker.retained("porch/light/state").unwrap().payload, b"ON");
    ///
    /// // A topic with a wildcard is refused before anything is sent.
    /// let refused = client.publish(Publish::text("porch/#", "x")).await;
    /// assert!(matches!(refused, Err(PublishError::Invalid(_))));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    pub async fn publish(&self, message: Publish) -> Result<(), PublishError> {
        self.check(&message)?;
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(Command::Publish { message, reply })
            .map_err(|_| PublishError::Closed)?;
        answer.await.unwrap_or(Err(PublishError::Closed))
    }

    /// Subscribes to a topic filter (`a/b`, `a/+/c`, `a/#`) and returns the stream of its
    /// messages once the broker has accepted the subscription.
    ///
    /// - The retained messages that match are delivered on the new stream, and only on it.
    /// - Dropping the stream unsubscribes, unless another stream uses the same filter.
    /// - The stream does not end when the connection does. After a reconnect the client
    ///   subscribes again by itself, and the broker sends the retained messages once more.
    /// - Subscribing while there is no connection waits for the connection.
    ///
    /// If streams have filters that overlap (`a/+` and `a/#`), a message goes to each stream
    /// whose filter matches. The broker sends a client one copy for every subscription that
    /// matches (Mosquitto does; the protocol allows it), so with two overlapping filters every
    /// matching stream shows the message **twice**. Use filters that do not overlap if that
    /// matters. Streams with the same filter do not cause it: they share one subscription.
    ///
    /// # Errors
    ///
    /// [`SubscribeError`]: an invalid filter, a refusal by the broker, or a closed client.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The stream is made before the subscription is asked for, so dropping the
    /// future drops the stream, and that unsubscribes. No message is lost that was not going to
    /// be: nobody has read the stream yet.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::{Client, Options, Publish};
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// let client = Client::start(broker.connector(), Options::new("automations"))?;
    /// let mut doors = client.subscribe("home/+/door").await?;
    ///
    /// broker.publish(Publish::text("home/porch/door", "open"));
    /// let message = doors.next().await.expect("the client is open")?;
    /// assert_eq!(message.topic, "home/porch/door");
    /// assert_eq!(message.payload_str(), Some("open"));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    pub async fn subscribe(
        &self,
        filter: impl Into<String>,
    ) -> Result<Subscription, SubscribeError> {
        let filter = filter.into();
        if !topic::is_valid_filter(&filter) {
            return Err(SubscribeError::InvalidFilter);
        }
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        let (events, receiver) = crabode_queue::channel(self.queue_limit);
        let (reply, answer) = oneshot::channel();
        // Made before the command is sent: if this future is dropped while waiting, the
        // subscription is dropped, and that unsubscribes.
        let subscription = Subscription {
            id,
            filter: filter.clone(),
            events: receiver,
            commands: self.commands.clone(),
            ahead: VecDeque::new(),
            batch: Vec::new(),
            retained_ended: false,
        };
        self.commands
            .send(Command::Subscribe {
                id,
                filter,
                events,
                reply,
            })
            .map_err(|_| SubscribeError::Closed)?;
        match answer.await {
            Ok(Ok(())) => Ok(subscription),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(SubscribeError::Closed),
        }
    }

    /// Registers a hook that runs on every connection: once now if the client is connected,
    /// and again after every reconnect. It returns the messages to publish.
    ///
    /// This is the place for what must be true on every new connection: the "online"
    /// availability message, the discovery messages that declare the entities. The messages
    /// are published first on the new connection, in the order of registration, before the
    /// client subscribes again and before queued publishes are sent. They are published as
    /// they are (QoS and retain as set); a message that is not valid is logged and skipped.
    ///
    /// The hook is called on the client's own task: it must be quick and must not block. It
    /// cannot call the client (which would wait for the task that is running it); returning
    /// the messages is how it publishes. Hooks live as long as the client; there is no way to
    /// remove one.
    ///
    /// If the client is closed, the hook is never called.
    pub fn on_connect(&self, hook: impl Fn(&ConnectInfo) -> Vec<Publish> + Send + Sync + 'static) {
        let hook: Hook = Arc::new(hook);
        // A closed client has nobody to run it.
        drop(self.commands.send(Command::OnConnect(hook, false)));
    }

    /// Like [`on_connect`](Self::on_connect), and the hook is also run again when the message
    /// of [`rerun_hooks_on`](Self::rerun_hooks_on) arrives. Only for the hooks that mean to
    /// repeat what they say.
    pub(crate) fn on_connect_and_rerun(
        &self,
        hook: impl Fn(&ConnectInfo) -> Vec<Publish> + Send + Sync + 'static,
    ) {
        let hook: Hook = Arc::new(hook);
        drop(self.commands.send(Command::OnConnect(hook, true)));
    }

    /// Stops what `rerun_hooks_on` started, if `owner` is the one that started it.
    pub(crate) fn stop_rerunning_hooks(&self, owner: u64) {
        drop(self.commands.send(Command::StopRerunHooks { owner }));
    }

    /// Makes the session run the connect hooks that asked for it again, on the current
    /// connection, when a
    /// message with exactly `payload` that is not retained arrives on `topic`: what a
    /// reconnect does, without the reconnect. Several such messages that arrive together
    /// make one run. The session subscribes to `topic` itself, on every connection.
    pub(crate) fn rerun_hooks_on(&self, owner: u64, topic: String, payload: Vec<u8>) {
        drop(self.commands.send(Command::RerunHooksOn {
            owner,
            topic,
            payload,
        }));
    }

    /// Ends the session cleanly: publishes `farewell` (waiting for the broker's
    /// acknowledgement if it is QoS 1), sends `DISCONNECT`, and closes the connection. The
    /// broker discards the last will on a clean disconnect, so the farewell is how to say
    /// "offline".
    ///
    /// The session ends whatever happens: messages that waited for a reconnect fail with
    /// [`PublishError::Closed`], the streams end, and the state becomes
    /// [`Closed(Requested)`](CloseReason::Requested). The farewell has 5 seconds to be
    /// acknowledged.
    ///
    /// Without a connection the farewell cannot be sent: the result is
    /// [`PublishError::NotConnected`] and the session ends anyway. (The broker publishes the
    /// last will if it noticed the loss; if the connection is dead without the broker knowing,
    /// it does when its own keep-alive runs out.)
    ///
    /// # Errors
    ///
    /// The farewell could not be published; see [`PublishError`]. `Ok` when there was none.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe in the sense that the shutdown is not undone: the request is handed to the
    /// session when the future first runs, and the session ends whether or not the future is
    /// awaited to the end. Dropping it loses only the result.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::{Client, Options, Publish, QoS};
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// let client = Client::start(broker.connector(), Options::new("automations"))?;
    /// client.wait_connected().await?;
    ///
    /// let farewell = Publish::text("automations/status", "offline").qos(QoS::AtLeastOnce).retain(true);
    /// client.shutdown(Some(farewell)).await?;
    /// assert_eq!(broker.retained("automations/status").unwrap().payload, b"offline");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    pub async fn shutdown(&self, farewell: Option<Publish>) -> Result<(), PublishError> {
        if let Some(farewell) = &farewell {
            self.check(farewell)?;
        }
        let (reply, answer) = oneshot::channel();
        if self
            .commands
            .send(Command::Shutdown { farewell, reply })
            .is_err()
        {
            return Err(PublishError::Closed);
        }
        answer.await.unwrap_or(Err(PublishError::Closed))
    }

    /// Checks what can be checked without the broker.
    fn check(&self, message: &Publish) -> Result<(), PublishError> {
        if !topic::is_valid_topic(&message.topic) {
            return Err(PublishError::Invalid(
                "the topic is empty or has wildcards or NUL",
            ));
        }
        // The packet: topic with its length, the packet id, the payload, and the header.
        if message.topic.len() + message.payload.len() + 9 > self.max_packet_size {
            return Err(PublishError::Invalid(
                "the message is larger than the largest packet",
            ));
        }
        Ok(())
    }
}

/// The messages of one subscription. Dropping it unsubscribes (if no other stream uses the
/// filter). From [`Client::subscribe`].
///
/// It ends when the client closes, not when a connection does.
///
/// # A slow reader
///
/// Messages wait until they are read, and the connection never waits for a reader. They wait
/// up to [`Options::queue_limit`]. When a reader is that far behind, newer messages are
/// dropped and counted, and after the messages it still has the reader gets one
/// `Err(`[`Lagged`]`)` with the number it missed, then the messages after them.
///
/// There is one reader per stream, so it cannot be cloned: to read a filter in two places,
/// subscribe twice (the streams share one subscription at the broker).
///
/// ```compile_fail
/// # use crabode_mqtt::Subscription;
/// fn twice(stream: &Subscription) -> Subscription {
///     stream.clone()
/// }
/// ```
///
/// ```
/// # use crabode_mqtt::Client;
/// async fn twice(client: &Client) {
///     let one = client.subscribe("a/b").await;
///     let two = client.subscribe("a/b").await;
/// }
/// ```
#[derive(Debug)]
pub struct Subscription {
    id: u64,
    filter: String,
    events: crabode_queue::Receiver<Event>,
    commands: mpsc::UnboundedSender<Command>,
    /// Live messages (and gaps) that arrived before the end of the retained ones, while
    /// [`retained`](Self::retained) was reading.
    ahead: VecDeque<Result<Message, Lagged>>,
    /// The retained messages that [`retained`](Self::retained) has read so far (kept in the
    /// stream so that a cancelled call loses nothing).
    batch: Vec<Message>,
    /// Whether the end of the first batch of retained messages has gone by.
    retained_ended: bool,
}

impl Subscription {
    /// The next message, `Err` where messages were dropped because this stream fell too far
    /// behind (see [A slow reader](Self#a-slow-reader)), or `None` when the client has closed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: a message is taken from the stream only when the future returns it, so
    /// dropping the future (a `select!` branch that lost) never loses one.
    pub async fn next(&mut self) -> Option<Result<Message, Lagged>> {
        poll_fn(|cx| self.poll_message(cx)).await
    }

    fn poll_message(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<Message, Lagged>>> {
        loop {
            if let Some(message) = self.ahead.pop_front() {
                return Poll::Ready(Some(message));
            }
            match ready!(self.events.poll_recv(cx)) {
                None => return Poll::Ready(None),
                Some(Ok(Event::Message(message))) => return Poll::Ready(Some(Ok(message))),
                Some(Ok(Event::EndOfRetained)) => self.retained_ended = true,
                Some(Err(lagged)) => return Poll::Ready(Some(Err(lagged))),
            }
        }
    }

    /// These messages without the gaps: a [`Lagged`] is logged as a warning that says `what`
    /// was missed, and skipped. For a program that cannot do anything about a gap. See
    /// [`SkipLagged`]; [`retained`](Self::retained) is reached through
    /// [`SkipLagged::get_mut`].
    pub fn skip_lagged(self, what: impl Into<Cow<'static, str>>) -> SkipLagged<Self> {
        SkipLagged::new(self, what)
    }

    /// The next message if there is one now, like [`next`](Self::next) without waiting.
    pub fn try_next(&mut self) -> Option<Result<Message, Lagged>> {
        loop {
            if let Some(message) = self.ahead.pop_front() {
                return Some(message);
            }
            match self.events.try_recv()? {
                Ok(Event::Message(message)) => return Some(Ok(message)),
                Ok(Event::EndOfRetained) => self.retained_ended = true,
                Err(lagged) => return Some(Err(lagged)),
            }
        }
    }

    /// Waits until the broker has delivered the retained messages of this subscription, and
    /// returns them (oldest first). This is how a program learns what was left on a topic
    /// before it started: the retained state of an entity it owns, for example.
    ///
    /// The broker sends the retained messages right after it accepts the subscription and
    /// says nothing when it is done. The client finds the end with a QoS 1 marker that it
    /// publishes to its own topic `<client id>/fence` and is subscribed to: the broker queues it
    /// behind them. So the answer is complete, also when there is nothing retained (an empty
    /// list) and when the broker holds messages back (Mosquitto sends at most 20 that are not
    /// acknowledged). The client's access to that topic is needed for this: a broker that
    /// refuses the subscription, or drops the marker (and so 10 s pass), makes the client fall
    /// back to a ping, logged as a warning; the broker answers a ping at once, so the list can
    /// then miss messages that it held back.
    ///
    /// Call it first, right after [`Client::subscribe`]. Messages that were published live in
    /// the meantime are not lost: [`next`](Self::next) returns them afterwards. When the
    /// first batch has already been passed by `next` (or by an earlier call) this returns
    /// at once with an empty list. Also returns when the client closes.
    ///
    /// More retained messages than [`Options::queue_limit`] do not all fit: the list then
    /// holds those that did, and [`next`](Self::next) reports the rest as [`Lagged`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: the retained messages read so far are kept in the stream, so a call that
    /// was dropped and made again goes on where it was and returns all of them.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::{Client, Options, Publish, QoS};
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// broker.publish(Publish::text("porch/mode", "auto").qos(QoS::AtLeastOnce).retain(true));
    /// let client = Client::start(broker.connector(), Options::new("automations"))?;
    /// let mut mode = client.subscribe("porch/mode").await?;
    ///
    /// // What was left on the topic before this program started.
    /// let before = mode.retained().await;
    /// assert_eq!(before[0].payload_str(), Some("auto"));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    pub async fn retained(&mut self) -> Vec<Message> {
        while !self.retained_ended {
            match self.events.recv().await {
                Some(Ok(Event::Message(message))) if message.retain => self.batch.push(message),
                Some(Ok(Event::Message(message))) => self.ahead.push_back(Ok(message)),
                Some(Ok(Event::EndOfRetained)) => self.retained_ended = true,
                Some(Err(lagged)) => self.ahead.push_back(Err(lagged)),
                None => break,
            }
        }
        std::mem::take(&mut self.batch)
    }

    /// The filter this stream was made with.
    #[must_use]
    pub fn filter(&self) -> &str {
        &self.filter
    }
}

impl Stream for Subscription {
    type Item = Result<Message, Lagged>;

    /// Like [`Subscription::next`].
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().poll_message(cx)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // If the client is closed there is nothing to unsubscribe.
        drop(self.commands.send(Command::Unsubscribe { id: self.id }));
    }
}
