//! A fake MQTT broker for tests: [`FakeBroker`]. Cargo feature `testing`.
//!
//! `FakeBroker` speaks real MQTT 3.1.1 over an in-memory connection (`tokio::io::duplex`), so
//! the code under test runs through the real client, the real packets and the real
//! reconnect logic, on Tokio's paused clock (`#[tokio::test(start_paused = true)]`) where
//! "back off for a minute" takes no time. It opens no port.
//!
//! The test plays the broker and the other clients: it sends messages as if another client
//! had published them ([`publish`](FakeBroker::publish)), reads what the client under test
//! published ([`next_published`](FakeBroker::next_published)), and breaks things
//! ([`drop_connection`](FakeBroker::drop_connection), [`refuse_connections`](
//! FakeBroker::refuse_connections), [`stop_answering`](FakeBroker::stop_answering)).
//! It plays Home Assistant too: [`home_assistant_restarts`](FakeBroker::home_assistant_restarts) is
//! its `offline` and `online` on the status topic, which a program that owns entities answers by
//! publishing its configs again.
//!
//! ```
//! use crabode_mqtt::testing::FakeBroker;
//! use crabode_mqtt::{Client, Options, Publish, QoS};
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let broker = FakeBroker::new();
//! let client = Client::start(broker.connector(), Options::new("example"))?;
//! client.wait_connected().await?;
//!
//! // The client publishes, the broker keeps what is retained and records everything.
//! client
//!     .publish(Publish::text("porch/light/state", "ON").qos(QoS::AtLeastOnce).retain(true))
//!     .await?;
//! assert_eq!(broker.next_published().await.payload, b"ON");
//! assert_eq!(broker.retained("porch/light/state").unwrap().payload, b"ON");
//!
//! // Someone else sends a command; the client's subscription gets it.
//! let mut commands = client.subscribe("porch/light/set").await?;
//! broker.publish(Publish::text("porch/light/set", "OFF"));
//! assert_eq!(commands.next().await.unwrap().unwrap().payload_str(), Some("OFF"));
//!
//! // The connection breaks. The client connects again by itself and the stream goes on.
//! broker.drop_connection();
//! broker.wait_until_subscribed("porch/light/set").await;
//! broker.publish(Publish::text("porch/light/set", "ON"));
//! assert_eq!(commands.next().await.unwrap().unwrap().payload_str(), Some("ON"));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! # }).unwrap();
//! ```
//!
//! # What the broker is
//!
//! One broker for any number of connections, with what MQTT 3.1.1 asks of it for QoS 0 and 1:
//! it answers `CONNECT` (or refuses it), keeps retained messages (an empty retained payload
//! deletes one), matches wildcards (`+`, `#`, and the rule for `$` topics), sends a copy of
//! a message for each matching subscription (so overlapping filters of one client give two
//! copies, as Mosquitto does) at the lower of the two QoS, sends the retained messages
//! right after the `SUBACK`, acknowledges QoS 1 publishes, publishes a client's last will when
//! its connection ends without `DISCONNECT`, drops a client that is silent for one and a half
//! keep-alive periods (it answers `PINGREQ`s and [counts](FakeBroker::pings) them), and disconnects an older connection that has the same client id as a
//! new one. It has no sessions that outlive a connection (the client always asks for a clean
//! session), does not retransmit, and does not look at the `PUBACK`s of its own deliveries
//! (unless [`limit_in_flight`](FakeBroker::limit_in_flight) says to).
//!
//! A client marks where the retained messages of a subscription end with markers that it
//! publishes to its own topic `<client id>/fence`. The broker carries them like any message,
//! but leaves them out of what it reports: [`published`](FakeBroker::published) and the like
//! never have them, and [`subscriptions`](FakeBroker::subscriptions) never has that topic.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep_until};

use crate::packet::{self, Packet, PublishPacket};
use crate::topic;
use crate::transport::{Connect, ConnectFuture};
use crate::{Publish, QoS, Refusal};

/// The size of the in-memory pipe, in bytes. A client that writes more than this while the
/// broker [does not answer](FakeBroker::stop_answering) waits, like with a full socket.
const PIPE: usize = 64 * 1024;
const MAX_PACKET: usize = 16 * 1024 * 1024;

/// What a client said in its `CONNECT`: see [`FakeBroker::connects`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectRecord {
    /// The client id (the one the broker made up, if the client sent none).
    pub client_id: String,
    /// The user name, if any.
    pub username: Option<String>,
    /// The password, if any, as text (lossy for bytes that are not UTF-8).
    pub password: Option<String>,
    /// The keep-alive in seconds; 0 means none.
    pub keep_alive: u16,
    /// The clean session flag.
    pub clean_session: bool,
    /// The last will, if any.
    pub will: Option<Publish>,
    /// Whether the broker accepted the connection.
    pub accepted: bool,
}

struct Conn {
    client_id: String,
    outgoing: mpsc::UnboundedSender<Packet>,
    /// Dropping it ends the connection as if the network had broken.
    alive: Option<oneshot::Sender<()>>,
    authenticated: bool,
    clean: bool,
    will: Option<Publish>,
    subscriptions: BTreeMap<String, QoS>,
    next_pkid: u16,
    /// QoS 1 messages sent to the client and not acknowledged, and those held back.
    in_flight: usize,
    held: VecDeque<Packet>,
}

struct State {
    credentials: Option<(String, String)>,
    refusal: Option<Refusal>,
    refusing: bool,
    refused_filters: BTreeSet<String>,
    swallowed_topics: BTreeSet<String>,
    unacknowledged_topics: BTreeSet<String>,
    retained: BTreeMap<String, Publish>,
    conns: HashMap<u64, Conn>,
    next_conn: u64,
    attempts: u64,
    clean_disconnects: u64,
    pings: u64,
    dup_publishes: u64,
    connects: Vec<ConnectRecord>,
    published: VecDeque<Publish>,
    wills: Vec<Publish>,
    in_flight_limit: Option<usize>,
}

struct Inner {
    state: Mutex<State>,
    activity: watch::Sender<()>,
    silent: watch::Sender<bool>,
}

/// An MQTT broker that lives inside the test. See the [module documentation](self).
///
/// Cloning gives another handle to the same broker.
#[derive(Clone)]
pub struct FakeBroker {
    inner: Arc<Inner>,
}

impl Default for FakeBroker {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for FakeBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeBroker").finish_non_exhaustive()
    }
}

impl FakeBroker {
    /// A broker that accepts every connection, with or without credentials, and has nothing
    /// retained.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    credentials: None,
                    refusal: None,
                    refusing: false,
                    refused_filters: BTreeSet::new(),
                    swallowed_topics: BTreeSet::new(),
                    unacknowledged_topics: BTreeSet::new(),
                    retained: BTreeMap::new(),
                    conns: HashMap::new(),
                    next_conn: 0,
                    attempts: 0,
                    clean_disconnects: 0,
                    pings: 0,
                    dup_publishes: 0,
                    connects: Vec::new(),
                    published: VecDeque::new(),
                    wills: Vec::new(),
                    in_flight_limit: None,
                }),
                activity: watch::Sender::new(()),
                silent: watch::Sender::new(false),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the state and wakes whoever waits for a change.
    fn step<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let result = change(&mut self.lock());
        self.inner.activity.send_replace(());
        result
    }

    /// Waits until `condition` holds of the state.
    async fn wait_for(&self, condition: impl Fn(&State) -> bool) {
        // Subscribed before the first look, so that no change slips by.
        let mut activity = self.inner.activity.subscribe();
        loop {
            if condition(&self.lock()) {
                return;
            }
            if activity.changed().await.is_err() {
                return;
            }
        }
    }

    // ---- Connecting ----

    /// The way a [`Client`](crate::Client) connects to this broker:
    /// `Client::start(broker.connector(), options)`. Every call of the connector is a new
    /// connection.
    #[must_use]
    pub fn connector(&self) -> FakeConnector {
        FakeConnector {
            broker: self.clone(),
        }
    }

    /// A new connection to this broker as a byte stream, before anything has been said on it:
    /// for a test that wants to speak MQTT itself, or to see the bytes.
    ///
    /// Must be called from within a Tokio runtime.
    #[must_use]
    pub fn open_stream(&self) -> DuplexStream {
        let (client_end, server_end) = tokio::io::duplex(PIPE);
        let (outgoing, packets) = mpsc::unbounded_channel();
        let (alive, dropped) = oneshot::channel();
        let id = self.step(|state| {
            state.attempts += 1;
            let id = state.next_conn;
            state.next_conn += 1;
            state.conns.insert(
                id,
                Conn {
                    client_id: String::new(),
                    outgoing,
                    alive: Some(alive),
                    authenticated: false,
                    clean: false,
                    will: None,
                    subscriptions: BTreeMap::new(),
                    next_pkid: 0,
                    in_flight: 0,
                    held: VecDeque::new(),
                },
            );
            id
        });
        tokio::spawn(self.clone().serve(id, server_end, packets, dropped));
        client_end
    }

    /// Makes the broker refuse (`true`) or accept (`false`) connections at the transport
    /// level, as when nothing listens on the port: the connection attempt fails with an I/O
    /// error. Connections that are open stay open.
    pub fn refuse_connections(&self, refuse: bool) {
        self.step(|state| state.refusing = refuse);
    }

    /// Makes the broker answer every `CONNECT` with this refusal (`Some`) or answer normally
    /// (`None`). Connections that are open stay open.
    pub fn refuse_logins_with(&self, refusal: Option<Refusal>) {
        self.step(|state| state.refusal = refusal);
    }

    /// Makes the broker accept only this user name and password: another pair, or none, is
    /// answered with [`Refusal::NotAuthorized`]: that is what Mosquitto 2 says to a wrong
    /// password (the specification has "bad user name or password" for it, which
    /// [`refuse_logins_with`](Self::refuse_logins_with) can still send).
    pub fn require_credentials(&self, username: &str, password: &str) {
        self.step(|state| state.credentials = Some((username.to_owned(), password.to_owned())));
    }

    /// Makes the broker acknowledge a publish to exactly this topic and then drop it: it is not
    /// kept, forwarded or recorded. Mosquitto does that with a publish that its access rules
    /// forbid.
    pub fn swallow_publishes_to(&self, topic: &str) {
        self.step(|state| {
            state.swallowed_topics.insert(topic.to_owned());
        });
    }

    /// Makes the broker keep and deliver publishes to exactly this topic as usual, and never
    /// acknowledge them (`withhold` true), or acknowledge them again (false): a publish at QoS
    /// 1 to it stays in flight, and ends with
    /// [`PublishError::OutcomeUnknown`](crate::PublishError::OutcomeUnknown) when the
    /// connection is [dropped](Self::drop_connection).
    pub fn withhold_acknowledgements(&self, topic: &str, withhold: bool) {
        self.step(|state| {
            if withhold {
                state.unacknowledged_topics.insert(topic.to_owned());
            } else {
                state.unacknowledged_topics.remove(topic);
            }
        });
    }

    /// Makes the broker send each client at most `limit` QoS 1 messages that it has not
    /// acknowledged and hold the rest back until it does, as Mosquitto does
    /// (`max_inflight_messages`, 20 by default). Its other answers, a ping's among them, are not
    /// held back. Without it the broker sends everything at once.
    pub fn limit_in_flight(&self, limit: usize) {
        self.step(|state| state.in_flight_limit = Some(limit));
    }

    /// Makes the broker refuse `SUBSCRIBE` to exactly this filter (the `SUBACK` says `0x80`),
    /// as when a client may not read a topic.
    pub fn refuse_subscriptions_to(&self, filter: &str) {
        self.step(|state| {
            state.refused_filters.insert(filter.to_owned());
        });
    }

    /// How many connections are open and logged in.
    #[must_use]
    pub fn connections(&self) -> usize {
        self.lock()
            .conns
            .values()
            .filter(|conn| conn.authenticated)
            .count()
    }

    /// How many times a client has tried to connect, successfully or not.
    #[must_use]
    pub fn connection_attempts(&self) -> u64 {
        self.lock().attempts
    }

    /// How many connections ended with a `DISCONNECT` from the client.
    #[must_use]
    pub fn clean_disconnects(&self) -> u64 {
        self.lock().clean_disconnects
    }

    /// How many `PINGREQ`s the broker has read, from every connection.
    #[must_use]
    pub fn pings(&self) -> u64 {
        self.lock().pings
    }

    /// How many `PUBLISH` packets with the DUP flag set the broker has read. A client that never
    /// resends has none: DUP is 0 on every first delivery, and always at QoS 0.
    #[must_use]
    pub fn publishes_with_dup(&self) -> u64 {
        self.lock().dup_publishes
    }

    /// Every `CONNECT` the broker has received, in order, with what became of it.
    #[must_use]
    pub fn connects(&self) -> Vec<ConnectRecord> {
        self.lock().connects.clone()
    }

    /// Waits until a client is connected and logged in; at once if one is.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Nothing is changed by waiting.
    pub async fn wait_until_connected(&self) {
        self.wait_for(|state| state.conns.values().any(|conn| conn.authenticated))
            .await;
    }

    /// Waits until no connection is logged in.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Nothing is changed by waiting.
    pub async fn wait_until_disconnected(&self) {
        self.wait_for(|state| !state.conns.values().any(|conn| conn.authenticated))
            .await;
    }

    /// Ends every connection at once, without a `DISCONNECT`, as when the network breaks.
    /// The broker publishes the last will of each, and the client connects again.
    pub fn drop_connection(&self) {
        self.step(|state| {
            for conn in state.conns.values_mut() {
                conn.alive = None;
                // Gone from now on, also for what is routed before its task notices.
                conn.authenticated = false;
                conn.subscriptions.clear();
            }
        });
    }

    /// The broker stops reading and writing, but keeps the connections open: what a broker
    /// that hangs does. Nothing is lost: what the clients send waits in the pipe (up to
    /// 64 KiB), and what the broker would send waits until it
    /// [answers again](Self::resume_answering). A client notices within one and
    /// a half keep-alive periods.
    pub fn stop_answering(&self) {
        self.inner.silent.send_replace(true);
    }

    /// Undoes [`stop_answering`](Self::stop_answering).
    pub fn resume_answering(&self) {
        self.inner.silent.send_replace(false);
    }

    // ---- Messages ----

    /// Publishes a message as if another client had: it is kept if retained and delivered
    /// to the subscribers, whichever client they are. It does not show up in
    /// [`published`](Self::published), which is for what the clients under test sent.
    #[expect(clippy::needless_pass_by_value)]
    pub fn publish(&self, message: Publish) {
        self.step(|state| route(state, &message));
    }

    /// Home Assistant's MQTT integration says something on its status topic
    /// `<prefix>/status` (`homeassistant/status` unless it was changed): `online` is its birth
    /// message, `offline` its last will. Not retained, QoS 0, as Home Assistant sends them.
    pub fn home_assistant_status(&self, prefix: &str, payload: &str) {
        self.publish(Publish::text(format!("{prefix}/status"), payload));
    }

    /// Home Assistant restarts, as the MQTT clients see it on `homeassistant/status`: `offline`
    /// (its will), then `online` (its birth message). The retained messages stay, as they do
    /// on a broker that was not restarted. A program that owns entities publishes its
    /// configs and states again.
    pub fn home_assistant_restarts(&self) {
        self.home_assistant_restarts_with_prefix("homeassistant");
    }

    /// [`home_assistant_restarts`](Self::home_assistant_restarts) for a discovery prefix other
    /// than `homeassistant`.
    pub fn home_assistant_restarts_with_prefix(&self, prefix: &str) {
        self.home_assistant_status(prefix, "offline");
        self.home_assistant_status(prefix, "online");
    }

    /// The retained message of a topic, if there is one.
    #[must_use]
    pub fn retained(&self, topic: &str) -> Option<Publish> {
        self.lock().retained.get(topic).cloned()
    }

    /// Every retained message, sorted by topic.
    #[must_use]
    pub fn all_retained(&self) -> Vec<Publish> {
        self.lock().retained.values().cloned().collect()
    }

    /// Makes the broker forget every retained message, as a broker without persistence does
    /// when it restarts. Combine with [`drop_connection`](Self::drop_connection) to play a
    /// restart.
    pub fn forget_retained(&self) {
        self.lock().retained.clear();
    }

    /// The retained payload of a topic read as JSON, if there is one and it is JSON. For
    /// the discovery configs of entities.
    #[must_use]
    pub fn retained_json(&self, topic: &str) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.retained(topic)?.payload).ok()
    }

    /// The discovery config of one entity as Home Assistant reads it, or `None` when there is
    /// none: `component` is the platform (`sensor`, `select`, ...) and `object_id` the one the
    /// entity was declared with.
    ///
    /// It looks at the retained configs of the entities that are announced on their own
    /// (`<prefix>/<component>/[<node_id>/]<object_id>/config`) and at the components of
    /// devices (`<prefix>/device/<id>/config`). The prefix is whatever comes first, of any
    /// number of levels (`homeassistant`, `ha/test`). For a component of a device the result is
    /// the component's own config with the `device` and `origin` of the device in it and without
    /// the `platform`, so that both ways give the same shape. An empty or unreadable config is
    /// `None`.
    ///
    /// # Panics
    ///
    /// If several configs match: two devices that both have a `select` called `mode`, or an
    /// entity of its own and a component of a device with the same platform and id. Then
    /// [`discovered_at`](Self::discovered_at) names the one that is meant.
    #[must_use]
    #[track_caller]
    #[expect(clippy::panic)]
    pub fn discovered(&self, component: &str, object_id: &str) -> Option<serde_json::Value> {
        use serde_json::Value;
        let state = self.lock();
        let mut found: Vec<(String, Value)> = Vec::new();
        for (topic, message) in &state.retained {
            let parts: Vec<&str> = topic.split('/').collect();
            let n = parts.len();
            if n < 3 || parts[n - 1] != "config" {
                continue;
            }
            let Some(mut config) = discovery_object(&message.payload) else {
                continue;
            };
            let alone = (parts[n - 3] == component && parts[n - 2] == object_id)
                || (n >= 4 && parts[n - 4] == component && parts[n - 2] == object_id);
            if alone {
                found.push((topic.clone(), Value::Object(config)));
            } else if parts[n - 3] == "device"
                && let Some(config) = component_of_device(&mut config, object_id, Some(component))
            {
                found.push((format!("{topic} {object_id}"), config));
            }
        }
        match found.len() {
            0 => None,
            1 => found.pop().map(|(_, config)| config),
            _ => {
                let topics: Vec<String> = found.into_iter().map(|(topic, _)| topic).collect();
                panic!(
                    "several discovery configs match {component} `{object_id}`: {}; ask for one with `discovered_at`",
                    topics.join(", ")
                );
            }
        }
    }

    /// The discovery config at exactly this key, shaped as [`discovered`](Self::discovered)
    /// shapes it, or `None` when there is none.
    ///
    /// `key` is what a handle's `discovery_topic()` returns: the topic of an entity that is
    /// announced on its own, or, for a component of a device, the device's topic, a space and
    /// the component's id (`homeassistant/device/porch/config mode`).
    #[must_use]
    pub fn discovered_at(&self, key: &str) -> Option<serde_json::Value> {
        use serde_json::Value;
        let (topic, id) = match key.split_once(' ') {
            Some((topic, id)) => (topic, Some(id)),
            None => (key, None),
        };
        let mut config = discovery_object(&self.retained(topic)?.payload)?;
        match id {
            None => Some(Value::Object(config)),
            Some(id) => component_of_device(&mut config, id, None),
        }
    }

    /// Every message the clients have published and nobody has [taken](Self::take_published)
    /// yet, oldest first. (A last will is not one of them: see
    /// [`delivered_wills`](Self::delivered_wills).)
    #[must_use]
    pub fn published(&self) -> Vec<Publish> {
        self.lock().published.iter().cloned().collect()
    }

    /// [`published`](Self::published), and forgets them.
    pub fn take_published(&self) -> Vec<Publish> {
        self.lock().published.drain(..).collect()
    }

    /// Waits for a message that a client published and takes it: the oldest one that has not
    /// been taken.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. A message is taken from the record only when the future returns it.
    pub async fn next_published(&self) -> Publish {
        let mut activity = self.inner.activity.subscribe();
        loop {
            if let Some(message) = self.lock().published.pop_front() {
                return message;
            }
            if activity.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    /// The last wills the broker has published, in order: the messages that mean "this client
    /// vanished".
    #[must_use]
    pub fn delivered_wills(&self) -> Vec<Publish> {
        self.lock().wills.clone()
    }

    /// The topic filters that are subscribed to now, by any connection, sorted, each once.
    #[must_use]
    pub fn subscriptions(&self) -> Vec<String> {
        let state = self.lock();
        let filters: BTreeSet<&String> = state
            .conns
            .values()
            .flat_map(|conn| {
                let fence = fence_of(&conn.client_id);
                conn.subscriptions
                    .keys()
                    .filter(move |filter| **filter != fence)
            })
            .collect();
        filters.into_iter().cloned().collect()
    }

    /// Waits until some connection is subscribed to exactly this filter.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Nothing is changed by waiting.
    pub async fn wait_until_subscribed(&self, filter: &str) {
        self.wait_for(|state| {
            state
                .conns
                .values()
                .any(|conn| conn.subscriptions.contains_key(filter))
        })
        .await;
    }

    /// Waits until no connection is subscribed to this filter.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Nothing is changed by waiting.
    pub async fn wait_until_unsubscribed(&self, filter: &str) {
        self.wait_for(|state| {
            !state
                .conns
                .values()
                .any(|conn| conn.subscriptions.contains_key(filter))
        })
        .await;
    }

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

    // ---- One connection ----

    async fn serve(
        self,
        id: u64,
        stream: DuplexStream,
        mut packets: mpsc::UnboundedReceiver<Packet>,
        mut dropped: oneshot::Receiver<()>,
    ) {
        let (mut reader, mut writer) = tokio::io::split(stream);
        let mut silent = self.inner.silent.subscribe();
        let mut inbuf = Vec::new();
        let mut keep_alive: Option<Duration> = None;
        let mut last_received = Instant::now();
        let mut logged_in = false;
        'serve: loop {
            let hearing = !*silent.borrow_and_update();
            let deadline = keep_alive.map(|keep_alive| last_received + keep_alive * 3 / 2);
            // Biased: a change of `silent` is looked at before what is to be read or sent.
            // With the random order, a connection whose task had not run since
            // `stop_answering` could take a packet that arrived in the meantime, and
            // answer it although the broker was said to be silent.
            tokio::select! {
                biased;
                _ = &mut dropped => break,
                _ = silent.changed() => {}
                read = reader.read_buf(&mut inbuf), if hearing => {
                    if !matches!(read, Ok(1..)) {
                        break;
                    }
                    last_received = Instant::now();
                    loop {
                        match packet::decode(&inbuf, MAX_PACKET) {
                            Ok(None) => break,
                            Ok(Some((packet, used))) => {
                                inbuf.drain(..used);
                                let (action, ka) = self.handle(id, packet, logged_in);
                                match action {
                                    Action::Continue => {}
                                    Action::LoggedIn => logged_in = true,
                                    Action::Close => {
                                        // What was queued (a refusal) goes out first.
                                        while let Ok(packet) = packets.try_recv() {
                                            write_packet(&mut writer, &packet).await;
                                        }
                                        break 'serve;
                                    }
                                }
                                if let Some(ka) = ka {
                                    keep_alive = (ka > 0).then(|| Duration::from_secs(u64::from(ka)));
                                }
                            }
                            // Malformed: a broker drops the connection.
                            Err(_) => break 'serve,
                        }
                    }
                }
                packet = packets.recv(), if hearing => {
                    let Some(packet) = packet else { break };
                    write_packet(&mut writer, &packet).await;
                }
                () = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() && hearing => break,
            }
        }
        self.step(|state| {
            let Some(conn) = state.conns.remove(&id) else {
                return;
            };
            if conn.clean {
                state.clean_disconnects += 1;
            } else if let Some(will) = conn.will {
                state.wills.push(will.clone());
                route(state, &will);
            }
        });
    }

    /// One packet from a client.
    fn handle(&self, id: u64, packet: Packet, logged_in: bool) -> (Action, Option<u16>) {
        self.step(|state| {
            if !logged_in {
                return match packet {
                    Packet::Connect(connect) => {
                        let keep_alive = connect.keep_alive;
                        (handle_connect(state, id, &connect), Some(keep_alive))
                    }
                    _ => (Action::Close, None),
                };
            }
            let send = |state: &State, packet: Packet| {
                if let Some(conn) = state.conns.get(&id) {
                    drop(conn.outgoing.send(packet));
                }
            };
            match packet {
                Packet::Publish(publish) => {
                    if publish.dup {
                        state.dup_publishes += 1;
                    }
                    let message = Publish {
                        topic: publish.topic,
                        payload: publish.payload,
                        qos: publish.qos,
                        retain: publish.retain,
                    };
                    let own_fence = state
                        .conns
                        .get(&id)
                        .is_some_and(|conn| message.topic == fence_of(&conn.client_id));
                    if !state.swallowed_topics.contains(&message.topic) {
                        if !own_fence {
                            state.published.push_back(message.clone());
                        }
                        route(state, &message);
                    }
                    if let Some(pkid) = publish.pkid
                        && !state.unacknowledged_topics.contains(&message.topic)
                    {
                        send(state, Packet::PubAck(pkid));
                    }
                }
                Packet::Subscribe { pkid, filters } => {
                    let codes = filters
                        .iter()
                        .map(|(filter, qos)| {
                            if state.refused_filters.contains(filter) {
                                0x80
                            } else {
                                if let Some(conn) = state.conns.get_mut(&id) {
                                    conn.subscriptions.insert(filter.clone(), *qos);
                                }
                                qos_code(*qos)
                            }
                        })
                        .collect();
                    send(state, Packet::SubAck { pkid, codes });
                    // The retained messages come after the answer.
                    for (filter, qos) in &filters {
                        if state.refused_filters.contains(filter) {
                            continue;
                        }
                        let matching: Vec<Publish> = state
                            .retained
                            .values()
                            .filter(|message| topic::matches(filter, &message.topic))
                            .cloned()
                            .collect();
                        for message in matching {
                            deliver(state, id, &message, (*qos).min(message.qos), true);
                        }
                    }
                }
                Packet::Unsubscribe { pkid, filters } => {
                    if let Some(conn) = state.conns.get_mut(&id) {
                        for filter in &filters {
                            conn.subscriptions.remove(filter);
                        }
                    }
                    send(state, Packet::UnsubAck(pkid));
                }
                Packet::PingReq => {
                    state.pings += 1;
                    send(state, Packet::PingResp);
                }
                Packet::PubAck(_) => {
                    let limit = state.in_flight_limit;
                    if let Some(conn) = state.conns.get_mut(&id) {
                        conn.in_flight = conn.in_flight.saturating_sub(1);
                        while limit.is_none_or(|limit| conn.in_flight < limit)
                            && let Some(packet) = conn.held.pop_front()
                        {
                            conn.in_flight += 1;
                            drop(conn.outgoing.send(packet));
                        }
                    }
                }
                Packet::Disconnect => {
                    if let Some(conn) = state.conns.get_mut(&id) {
                        conn.clean = true;
                    }
                    return (Action::Close, None);
                }
                // A second CONNECT, or a packet that only a broker sends.
                _ => return (Action::Close, None),
            }
            (Action::Continue, None)
        })
    }
}

enum Action {
    Continue,
    LoggedIn,
    Close,
}

/// A client's own topic for the markers of the end of retained messages.
fn fence_of(client_id: &str) -> String {
    format!("{client_id}/fence")
}

fn qos_code(qos: QoS) -> u8 {
    match qos {
        QoS::AtMostOnce => 0,
        QoS::AtLeastOnce => 1,
    }
}

async fn write_packet(writer: &mut tokio::io::WriteHalf<DuplexStream>, packet: &Packet) {
    let mut bytes = Vec::new();
    if packet::encode(packet, &mut bytes).is_ok() {
        // A write that fails is a connection that is gone: the read side finds out.
        drop(writer.write_all(&bytes).await);
        drop(writer.flush().await);
    }
}

fn handle_connect(state: &mut State, id: u64, connect: &packet::Connect) -> Action {
    let client_id = if connect.client_id.is_empty() {
        format!("fake-client-{id}")
    } else {
        connect.client_id.clone()
    };
    let will = connect.will.as_ref().map(|will| Publish {
        topic: will.topic.clone(),
        payload: will.payload.clone(),
        qos: will.qos,
        retain: will.retain,
    });
    let refusal = if connect.protocol_level != 4 {
        Some(Refusal::UnacceptableProtocolVersion)
    } else if let Some(refusal) = state.refusal {
        Some(refusal)
    } else if state.credentials.as_ref().is_some_and(|(user, password)| {
        connect.username.as_ref() != Some(user)
            || connect.password.as_deref() != Some(password.as_bytes())
    }) {
        Some(Refusal::NotAuthorized)
    } else {
        None
    };
    state.connects.push(ConnectRecord {
        client_id: client_id.clone(),
        username: connect.username.clone(),
        password: connect
            .password
            .as_ref()
            .map(|password| String::from_utf8_lossy(password).into_owned()),
        keep_alive: connect.keep_alive,
        clean_session: connect.clean_session,
        will: will.clone(),
        accepted: refusal.is_none(),
    });
    let reply = |state: &State, packet: Packet| {
        if let Some(conn) = state.conns.get(&id) {
            drop(conn.outgoing.send(packet));
        }
    };
    if let Some(refusal) = refusal {
        reply(
            state,
            Packet::ConnAck {
                session_present: false,
                code: refusal.code(),
            },
        );
        return Action::Close;
    }
    // A client id is on the broker once: the older connection goes.
    for (other, conn) in &mut state.conns {
        if *other != id && conn.authenticated && conn.client_id == client_id {
            conn.alive = None;
            conn.authenticated = false;
            conn.subscriptions.clear();
        }
    }
    if let Some(conn) = state.conns.get_mut(&id) {
        conn.client_id = client_id;
        conn.authenticated = true;
        conn.will = will;
    }
    reply(
        state,
        Packet::ConnAck {
            session_present: false,
            code: 0,
        },
    );
    Action::LoggedIn
}

/// Keeps a retained message and delivers a message to every subscription that matches its
/// topic, at the lower of the two QoS.
fn route(state: &mut State, message: &Publish) {
    if message.retain {
        if message.payload.is_empty() {
            state.retained.remove(&message.topic);
        } else {
            state
                .retained
                .insert(message.topic.clone(), message.clone());
        }
    }
    // Like Mosquitto: a copy for every matching subscription, so a client with two filters
    // that both match gets the message twice (MQTT 3.1.1, 3.3.5 allows it).
    // The copies of one client go out in the order of their filters, level by level: a name,
    // then `+`, then `#`.
    let targets: Vec<(u64, QoS)> = state
        .conns
        .iter()
        .filter(|(_, conn)| conn.authenticated)
        .flat_map(|(id, conn)| {
            let mut matching: Vec<(&String, &QoS)> = conn
                .subscriptions
                .iter()
                .filter(|(filter, _)| topic::matches(filter, &message.topic))
                .collect();
            matching.sort_by_key(|(filter, _)| walk_order(filter));
            matching.into_iter().map(|(_, qos)| (*id, *qos))
        })
        .collect();
    for (id, qos) in targets {
        // A message that is forwarded live has no retain flag.
        deliver(state, id, message, qos.min(message.qos), false);
    }
}

fn walk_order(filter: &str) -> Vec<u8> {
    filter
        .split('/')
        .map(|level| match level {
            "#" => 2,
            "+" => 1,
            _ => 0,
        })
        .collect()
}

fn deliver(state: &mut State, id: u64, message: &Publish, qos: QoS, retain: bool) {
    let limit = state.in_flight_limit;
    let Some(conn) = state.conns.get_mut(&id) else {
        return;
    };
    let pkid = match qos {
        QoS::AtMostOnce => None,
        QoS::AtLeastOnce => {
            conn.next_pkid = conn.next_pkid.checked_add(1).unwrap_or(1);
            Some(conn.next_pkid)
        }
    };
    let packet = Packet::Publish(PublishPacket {
        dup: false,
        qos,
        retain,
        topic: message.topic.clone(),
        pkid,
        payload: message.payload.clone(),
    });
    if pkid.is_some() {
        if limit.is_some_and(|limit| conn.in_flight >= limit) || !conn.held.is_empty() {
            conn.held.push_back(packet);
            return;
        }
        conn.in_flight += 1;
    }
    drop(conn.outgoing.send(packet));
}

/// Connects a [`Client`](crate::Client) to a [`FakeBroker`]. From
/// [`FakeBroker::connector`].
#[derive(Clone)]
pub struct FakeConnector {
    broker: FakeBroker,
}

impl Connect for FakeConnector {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(async move {
            if self.broker.lock().refusing {
                self.broker.step(|state| state.attempts += 1);
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    "the fake broker refuses connections",
                ));
            }
            Ok(Box::new(self.broker.open_stream()) as Box<dyn crate::Stream>)
        })
    }
}

impl std::fmt::Debug for FakeConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeConnector").finish_non_exhaustive()
    }
}

fn discovery_object(payload: &[u8]) -> Option<serde_json::Map<String, serde_json::Value>> {
    match serde_json::from_slice(payload) {
        Ok(serde_json::Value::Object(config)) => Some(config),
        _ => None,
    }
}

/// The config of component `id` of a device config, with what the components share, or `None`
/// when there is no such component or (given) it is of another platform.
fn component_of_device(
    device: &mut serde_json::Map<String, serde_json::Value>,
    id: &str,
    component: Option<&str>,
) -> Option<serde_json::Value> {
    use serde_json::Value;
    let Some(Value::Object(components)) = device.remove("components") else {
        return None;
    };
    let Some(Value::Object(mut found)) = components.get(id).cloned() else {
        return None;
    };
    let platform = found.remove("platform");
    if let Some(component) = component
        && platform.as_ref().and_then(Value::as_str) != Some(component)
    {
        return None;
    }
    for (key, value) in std::mem::take(device) {
        found.entry(key).or_insert(value);
    }
    Some(Value::Object(found))
}

/// The broker is tested with a client written by hand, so that what it says on the wire is
/// checked against the specification and not against this crate's own client.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::{Connect as ConnectPacket, Will};

    struct Raw {
        stream: DuplexStream,
        buf: Vec<u8>,
    }

    impl Raw {
        async fn send(&mut self, packet: &Packet) {
            let mut bytes = Vec::new();
            packet::encode(packet, &mut bytes).unwrap();
            self.stream.write_all(&bytes).await.unwrap();
        }

        /// The next packet, or `None` if the broker closed the connection.
        async fn recv(&mut self) -> Option<Packet> {
            loop {
                if let Some((packet, used)) = packet::decode(&self.buf, MAX_PACKET).unwrap() {
                    self.buf.drain(..used);
                    return Some(packet);
                }
                if self.stream.read_buf(&mut self.buf).await.unwrap() == 0 {
                    return None;
                }
            }
        }

        /// Nothing arrives within a second of virtual time.
        async fn quiet(&mut self) -> bool {
            tokio::time::timeout(Duration::from_secs(1), self.recv())
                .await
                .is_err()
        }

        async fn connect_with(broker: &FakeBroker, connect: ConnectPacket) -> (Self, Packet) {
            let mut raw = Self {
                stream: broker.open_stream(),
                buf: Vec::new(),
            };
            raw.send(&Packet::Connect(connect)).await;
            let answer = raw.recv().await.expect("a CONNACK");
            (raw, answer)
        }

        async fn connect(broker: &FakeBroker, id: &str) -> Self {
            let (raw, answer) = Self::connect_with(broker, connect_packet(id)).await;
            assert_eq!(
                answer,
                Packet::ConnAck {
                    session_present: false,
                    code: 0
                }
            );
            raw
        }

        async fn subscribe(&mut self, filter: &str, qos: QoS) {
            self.send(&Packet::Subscribe {
                pkid: 1,
                filters: vec![(filter.into(), qos)],
            })
            .await;
            assert_eq!(
                self.recv().await,
                Some(Packet::SubAck {
                    pkid: 1,
                    codes: vec![qos_code(qos)]
                })
            );
        }

        async fn publish(&mut self, topic: &str, payload: &str, qos: QoS, retain: bool) {
            let pkid = (qos == QoS::AtLeastOnce).then_some(9);
            self.send(&Packet::Publish(PublishPacket {
                dup: false,
                qos,
                retain,
                topic: topic.into(),
                pkid,
                payload: payload.into(),
            }))
            .await;
            if pkid.is_some() {
                assert_eq!(self.recv().await, Some(Packet::PubAck(9)));
            }
        }
    }

    fn connect_packet(id: &str) -> ConnectPacket {
        ConnectPacket {
            protocol_level: 4,
            client_id: id.into(),
            keep_alive: 0,
            clean_session: true,
            username: None,
            password: None,
            will: None,
        }
    }

    fn delivered(packet: Option<Packet>) -> (String, Vec<u8>, QoS, bool) {
        match packet {
            Some(Packet::Publish(p)) => (p.topic, p.payload, p.qos, p.retain),
            other => panic!("expected a PUBLISH, got {other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_goes_to_each_matching_subscription_at_the_lower_qos() {
        let broker = FakeBroker::new();
        let mut sub = Raw::connect(&broker, "sub").await;
        sub.subscribe("a/+", QoS::AtMostOnce).await;
        sub.subscribe("a/#", QoS::AtLeastOnce).await;
        let mut other = Raw::connect(&broker, "other").await;
        other.subscribe("a/b", QoS::AtMostOnce).await;
        let mut publisher = Raw::connect(&broker, "pub").await;
        publisher.publish("a/b", "x", QoS::AtLeastOnce, false).await;

        // Two matching subscriptions, a copy for each (as Mosquitto does), each at its own QoS.
        let mut copies = Vec::new();
        for _ in 0..2 {
            let (topic, payload, qos, retain) = delivered(sub.recv().await);
            assert_eq!(
                (topic.as_str(), payload.as_slice(), retain),
                ("a/b", &b"x"[..], false)
            );
            copies.push(qos);
        }
        copies.sort();
        assert_eq!(copies, [QoS::AtMostOnce, QoS::AtLeastOnce]);
        assert!(sub.quiet().await);
        // A subscription at QoS 0 limits the message to QoS 0.
        let (_, _, qos, _) = delivered(other.recv().await);
        assert_eq!(qos, QoS::AtMostOnce);
        assert!(
            publisher.quiet().await,
            "not subscribed: nothing comes back"
        );
        assert_eq!(broker.published().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn retained_messages_come_after_the_suback_and_an_empty_one_deletes() {
        let broker = FakeBroker::new();
        let mut publisher = Raw::connect(&broker, "pub").await;
        publisher.publish("r/1", "one", QoS::AtMostOnce, true).await;
        publisher
            .publish("r/2", "two", QoS::AtLeastOnce, true)
            .await;
        publisher.publish("other", "x", QoS::AtMostOnce, true).await;
        publisher.publish("r/1", "", QoS::AtMostOnce, true).await;
        broker.settle().await;
        assert!(broker.retained("r/1").is_none());

        let mut sub = Raw::connect(&broker, "sub").await;
        sub.subscribe("r/#", QoS::AtLeastOnce).await;
        let (topic, payload, qos, retain) = delivered(sub.recv().await);
        assert_eq!(
            (topic.as_str(), payload.as_slice(), qos, retain),
            ("r/2", &b"two"[..], QoS::AtLeastOnce, true)
        );
        assert!(sub.quiet().await);
    }

    #[tokio::test(start_paused = true)]
    async fn dollar_topics_are_not_for_wildcard_subscriptions() {
        let broker = FakeBroker::new();
        let mut sub = Raw::connect(&broker, "sub").await;
        sub.subscribe("#", QoS::AtMostOnce).await;
        broker.publish(Publish::text("$SYS/uptime", "1"));
        broker.publish(Publish::text("plain", "2"));
        assert_eq!(delivered(sub.recv().await).0, "plain");
    }

    #[tokio::test(start_paused = true)]
    async fn unsubscribe_stops_delivery() {
        let broker = FakeBroker::new();
        let mut sub = Raw::connect(&broker, "sub").await;
        sub.subscribe("a", QoS::AtMostOnce).await;
        sub.send(&Packet::Unsubscribe {
            pkid: 2,
            filters: vec!["a".into()],
        })
        .await;
        assert_eq!(sub.recv().await, Some(Packet::UnsubAck(2)));
        broker.publish(Publish::text("a", "x"));
        assert!(sub.quiet().await);
        assert_eq!(broker.subscriptions(), Vec::<String>::new());
    }

    #[tokio::test(start_paused = true)]
    async fn the_will_is_published_on_a_drop_and_not_after_disconnect() {
        let broker = FakeBroker::new();
        let will = |topic: &str| {
            Some(Will {
                topic: topic.into(),
                payload: b"gone".to_vec(),
                qos: QoS::AtMostOnce,
                retain: true,
            })
        };
        let mut watcher = Raw::connect(&broker, "watcher").await;
        watcher.subscribe("will/#", QoS::AtMostOnce).await;

        let (mut clean, _) = Raw::connect_with(
            &broker,
            ConnectPacket {
                will: will("will/clean"),
                ..connect_packet("clean")
            },
        )
        .await;
        let (broken, _) = Raw::connect_with(
            &broker,
            ConnectPacket {
                will: will("will/broken"),
                ..connect_packet("broken")
            },
        )
        .await;
        clean.send(&Packet::Disconnect).await;
        assert!(watcher.quiet().await, "a clean goodbye discards the will");
        assert_eq!(broker.clean_disconnects(), 1);

        drop(broken);
        let (topic, payload, _, retain) = delivered(watcher.recv().await);
        assert_eq!(
            (topic.as_str(), payload.as_slice(), retain),
            ("will/broken", &b"gone"[..], false)
        );
        assert_eq!(broker.retained("will/broken").unwrap().payload, b"gone");
        assert_eq!(broker.delivered_wills().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_client_is_dropped_after_one_and_a_half_keep_alive_periods() {
        let broker = FakeBroker::new();
        let (mut raw, _) = Raw::connect_with(
            &broker,
            ConnectPacket {
                keep_alive: 10,
                will: Some(Will {
                    topic: "will".into(),
                    payload: b"gone".to_vec(),
                    qos: QoS::AtMostOnce,
                    retain: false,
                }),
                ..connect_packet("sleepy")
            },
        )
        .await;
        tokio::time::sleep(Duration::from_secs(14)).await;
        assert_eq!(broker.connections(), 1);
        // A ping is a sign of life.
        raw.send(&Packet::PingReq).await;
        assert_eq!(raw.recv().await, Some(Packet::PingResp));
        tokio::time::sleep(Duration::from_secs(14)).await;
        assert_eq!(broker.connections(), 1);
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(broker.connections(), 0);
        assert_eq!(broker.delivered_wills().len(), 1);
        assert_eq!(raw.recv().await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn logins_can_be_refused_in_every_way() {
        let broker = FakeBroker::new();
        let (_, answer) = Raw::connect_with(
            &broker,
            ConnectPacket {
                protocol_level: 3,
                ..connect_packet("old")
            },
        )
        .await;
        assert_eq!(
            answer,
            Packet::ConnAck {
                session_present: false,
                code: 1
            }
        );

        broker.require_credentials("u", "p");
        for (username, password, code) in [
            (None, None, 5),
            (Some("u"), Some("x"), 5),
            (Some("x"), Some("p"), 5),
            (Some("u"), Some("p"), 0),
        ] {
            let (_, answer) = Raw::connect_with(
                &broker,
                ConnectPacket {
                    username: username.map(Into::into),
                    password: password.map(|password: &str| password.as_bytes().to_vec()),
                    ..connect_packet("c")
                },
            )
            .await;
            assert_eq!(
                answer,
                Packet::ConnAck {
                    session_present: false,
                    code
                }
            );
        }
        broker.refuse_logins_with(Some(Refusal::NotAuthorized));
        let (mut raw, answer) = Raw::connect_with(&broker, connect_packet("d")).await;
        assert_eq!(
            answer,
            Packet::ConnAck {
                session_present: false,
                code: 5
            }
        );
        assert_eq!(raw.recv().await, None, "and the broker hangs up");
        assert_eq!(broker.connects().iter().filter(|c| c.accepted).count(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_packet_before_connect_ends_the_connection() {
        let broker = FakeBroker::new();
        let mut raw = Raw {
            stream: broker.open_stream(),
            buf: Vec::new(),
        };
        raw.send(&Packet::PingReq).await;
        assert_eq!(raw.recv().await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_connection_with_the_same_client_id_replaces_the_old_one() {
        let broker = FakeBroker::new();
        let mut first = Raw::connect(&broker, "same").await;
        let _second = Raw::connect(&broker, "same").await;
        assert_eq!(first.recv().await, None);
        assert_eq!(broker.connections(), 1);
    }
}
