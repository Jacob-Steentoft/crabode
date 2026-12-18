//! The client against a real MQTT broker (Mosquitto), in real time, over real TCP.
//!
//! `FakeBroker` and the client were written by the same hand: a shared misunderstanding of
//! the protocol would pass every test in `session.rs`. These tests are the check against
//! software that somebody else wrote.
//!
//! They are `#[ignore]`d, and they do nothing unless `CRABODE_TEST_MQTT_BROKER` is set, so a plain
//! `cargo test` never touches a network. Use a **throwaway** broker (for example a container
//! that only listens on `127.0.0.1` on a port of its own): the tests publish to topics under
//! `crabode-mqtt-test/`, clean up the retained messages they make, and open and drop many
//! connections.
//!
//! ```text
//! CRABODE_TEST_MQTT_BROKER=127.0.0.1:18883 \
//! CRABODE_TEST_MQTT_USER=tester CRABODE_TEST_MQTT_PASSWORD=... \
//! cargo test -p crabode-mqtt --all-features --test real_broker -- --ignored --test-threads=1
//! ```
//!
//! As a guard, the address must be on `127.0.0.1` and must not be port 1883, the usual port of
//! a broker that something depends on.
//!
//! The TLS test (cargo feature `rustls`) also needs a TLS listener of the same broker, with the
//! same user, and the certificate authority that signed its certificate (for `127.0.0.1`):
//! `CRABODE_TEST_MQTT_TLS_BROKER=127.0.0.1:18884 CRABODE_TEST_MQTT_TLS_CA=/path/to/ca.crt`.
//! Without them it does nothing. Its guard: not port 8883.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use crabode_mqtt::{
    Client, CloseReason, Connect, ConnectFuture, ConnectionState, LinkError, Message, Options,
    Publish, QoS, Refusal, Stream, Subscription,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};

struct Env {
    address: String,
    user: String,
    password: String,
}

/// `None` (the test returns) unless a test broker is named in the environment.
fn env() -> Option<Env> {
    let address = std::env::var("CRABODE_TEST_MQTT_BROKER").ok()?;
    assert!(
        address.starts_with("127.0.0.1:") && address != "127.0.0.1:1883",
        "refusing to use {address}: only a throwaway broker on 127.0.0.1, never port 1883"
    );
    Some(Env {
        address,
        user: std::env::var("CRABODE_TEST_MQTT_USER").expect("CRABODE_TEST_MQTT_USER"),
        password: std::env::var("CRABODE_TEST_MQTT_PASSWORD").expect("CRABODE_TEST_MQTT_PASSWORD"),
    })
}

/// A name that no other test (or earlier run) uses.
fn unique(what: &str) -> String {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!(
        "{what}-{}-{nanos}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// What went over the wire, in each direction, and how many times a connection was opened.
#[derive(Default)]
struct Wire {
    read: Mutex<Vec<u8>>,
    written: Mutex<Vec<u8>>,
    opened: AtomicUsize,
}

impl Wire {
    fn read_contains(&self, needle: &[u8]) -> bool {
        contains(&self.read.lock().unwrap(), needle)
    }
    fn pings_sent(&self) -> usize {
        // PINGREQ is two bytes, 0xC0 0x00. After the CONNECT and with the payloads used in
        // these tests (printable text), nothing else contains them.
        let written = self.written.lock().unwrap();
        written
            .windows(2)
            .filter(|pair| pair == &[0xC0, 0x00])
            .count()
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// The real TCP connector, which also records the bytes.
struct Tap {
    address: String,
    wire: Arc<Wire>,
}

struct TapStream {
    inner: TcpStream,
    wire: Arc<Wire>,
}

impl AsyncRead for TapStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let poll = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = poll {
            let wire = self.wire.clone();
            wire.read
                .lock()
                .unwrap()
                .extend_from_slice(&buf.filled()[before..]);
        }
        poll
    }
}

impl AsyncWrite for TapStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let poll = Pin::new(&mut self.inner).poll_write(cx, data);
        if let Poll::Ready(Ok(count)) = poll {
            self.wire
                .written
                .lock()
                .unwrap()
                .extend_from_slice(&data[..count]);
        }
        poll
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl Connect for Tap {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(async move {
            self.wire.opened.fetch_add(1, Ordering::SeqCst);
            let stream = TcpStream::connect(&self.address).await?;
            stream.set_nodelay(true)?;
            Ok(Box::new(TapStream {
                inner: stream,
                wire: self.wire.clone(),
            }) as Box<dyn Stream>)
        })
    }
}

fn options(env: &Env, id: &str) -> Options {
    Options::new(id).credentials(&env.user, &env.password)
}

fn start(env: &Env, options: Options) -> (Client, Arc<Wire>) {
    let wire = Arc::new(Wire::default());
    let tap = Tap {
        address: env.address.clone(),
        wire: wire.clone(),
    };
    (Client::start(tap, options).expect("valid options"), wire)
}

async fn connect(env: &Env, id: &str) -> Client {
    let (client, _) = start(env, options(env, id));
    timeout(Duration::from_secs(10), client.wait_connected())
        .await
        .expect("connected within 10 s")
        .expect("the broker accepts the login");
    client
}

async fn next(stream: &mut Subscription) -> Message {
    timeout(Duration::from_secs(10), stream.next())
        .await
        .expect("a message within 10 s")
        .expect("the stream is open")
        .expect("not lagged")
}

async fn silence(stream: &mut Subscription, millis: u64) {
    if let Ok(message) = timeout(Duration::from_millis(millis), stream.next()).await {
        panic!("no message was expected, got {message:?}");
    }
}

fn qos1(topic: &str, payload: impl Into<Vec<u8>>) -> Publish {
    Publish::new(topic, payload).qos(QoS::AtLeastOnce)
}

#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn connects_with_good_credentials() {
    let Some(env) = env() else { return };
    let (client, _) = start(&env, options(&env, &unique("crabode-mqtt-test-connect")));
    timeout(Duration::from_secs(10), client.wait_connected())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        client.state(),
        ConnectionState::Connected { connections: 1 }
    );
    client.shutdown(None).await.unwrap();
    assert_eq!(
        client.state(),
        ConnectionState::Closed(CloseReason::Requested)
    );
}

#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn a_wrong_password_is_fatal_and_tried_once() {
    let Some(env) = env() else { return };
    let id = unique("crabode-mqtt-test-badpw");
    let (client, wire) = start(
        &env,
        Options::new(&id).credentials(&env.user, "not-the-password"),
    );
    let result = timeout(Duration::from_secs(10), client.wait_connected())
        .await
        .expect("it ends, it does not retry for ever");
    // Mosquitto 2 answers "not authorized" (5) to a wrong password, where the specification
    // has "bad user name or password" (4) for it. Both are fatal.
    assert!(
        matches!(
            result,
            Err(CloseReason::Fatal(LinkError::Refused(
                Refusal::BadCredentials | Refusal::NotAuthorized
            )))
        ),
        "{result:?}"
    );
    // The first retry of an ordinary failure would come after 1 s: wait for three.
    sleep(Duration::from_secs(3)).await;
    assert_eq!(wire.opened.load(Ordering::SeqCst), 1);
    assert!(matches!(
        client.state(),
        ConnectionState::Closed(CloseReason::Fatal(_))
    ));
    // Without credentials at all it is refused as well (Mosquitto: not authorized).
    let (client, wire) = start(&env, Options::new(unique("crabode-mqtt-test-nocred")));
    let result = timeout(Duration::from_secs(10), client.wait_connected())
        .await
        .unwrap();
    assert!(
        matches!(result, Err(CloseReason::Fatal(LinkError::Refused(_)))),
        "{result:?}"
    );
    sleep(Duration::from_secs(2)).await;
    assert_eq!(wire.opened.load(Ordering::SeqCst), 1);
}

#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn publish_at_both_qos_reaches_wildcard_subscriptions() {
    let Some(env) = env() else { return };
    let root = unique("crabode-mqtt-test/wild");
    let sub_client = connect(&env, &unique("crabode-mqtt-test-sub")).await;
    let hash_client = connect(&env, &unique("crabode-mqtt-test-sub-hash")).await;
    let pub_client = connect(&env, &unique("crabode-mqtt-test-pub")).await;
    let mut plus = sub_client
        .subscribe(format!("{root}/+/state"))
        .await
        .unwrap();
    let mut hash = hash_client.subscribe(format!("{root}/#")).await.unwrap();

    pub_client
        .publish(Publish::text(format!("{root}/lamp/state"), "zero"))
        .await
        .unwrap();
    pub_client
        .publish(qos1(&format!("{root}/lamp/state"), "one"))
        .await
        .unwrap();
    pub_client
        .publish(qos1(&format!("{root}/deep/er/level"), "deep"))
        .await
        .unwrap();

    let mut payloads = Vec::new();
    for _ in 0..3 {
        let message = next(&mut hash).await;
        assert!(!message.retain);
        payloads.push(message.payload_str().unwrap().to_owned());
    }
    assert_eq!(payloads, ["zero", "one", "deep"]);
    let first = next(&mut plus).await;
    let second = next(&mut plus).await;
    assert_eq!(first.topic, format!("{root}/lamp/state"));
    assert_eq!(
        [first.payload_str().unwrap(), second.payload_str().unwrap()],
        ["zero", "one"]
    );
    // `+` is one level: the deep topic is not for it.
    silence(&mut plus, 500).await;
    sub_client.shutdown(None).await.unwrap();
    hash_client.shutdown(None).await.unwrap();
    pub_client.shutdown(None).await.unwrap();
}

/// Mosquitto sends a message once for every matching subscription of a client, so streams
/// with overlapping filters see it twice. The protocol allows it (MQTT 3.1.1, 3.3.5), the
/// documentation of `Client::subscribe` says so, and this test pins the behaviour down.
#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn overlapping_filters_see_a_message_once_per_subscription() {
    let Some(env) = env() else { return };
    let root = unique("crabode-mqtt-test/overlap");
    let client = connect(&env, &unique("crabode-mqtt-test-overlap")).await;
    let mut plus = client.subscribe(format!("{root}/+")).await.unwrap();
    let mut hash = client.subscribe(format!("{root}/#")).await.unwrap();
    client
        .publish(qos1(&format!("{root}/x"), "m"))
        .await
        .unwrap();
    for stream in [&mut plus, &mut hash] {
        assert_eq!(next(stream).await.payload_str(), Some("m"));
        assert_eq!(next(stream).await.payload_str(), Some("m"));
        silence(stream, 500).await;
    }
    client.shutdown(None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn retained_messages_reach_late_subscribers_and_can_be_cleared() {
    let Some(env) = env() else { return };
    let topic = unique("crabode-mqtt-test/retained");
    let client = connect(&env, &unique("crabode-mqtt-test-retain")).await;
    client
        .publish(qos1(&topic, "kept").retain(true))
        .await
        .unwrap();

    let mut late = client.subscribe(topic.clone()).await.unwrap();
    let message = next(&mut late).await;
    assert_eq!(message.payload_str(), Some("kept"));
    assert!(
        message.retain,
        "a retained message arrives with the retain flag"
    );

    // A message published while subscribed is not flagged as retained, even if it is stored.
    client
        .publish(qos1(&topic, "newer").retain(true))
        .await
        .unwrap();
    let message = next(&mut late).await;
    assert_eq!(message.payload_str(), Some("newer"));
    assert!(!message.retain);

    // The empty payload clears it.
    client.publish(qos1(&topic, "").retain(true)).await.unwrap();
    drop(late);
    let mut after = client.subscribe(topic.clone()).await.unwrap();
    silence(&mut after, 1500).await;
    client.shutdown(None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn retained_gives_all_retained_messages_also_behind_a_full_queue() {
    // Mosquitto sends at most 20 QoS 1 messages before their acknowledgements and queues the
    // rest; it answers a ping at once.
    let Some(env) = env() else { return };
    let prefix = unique("crabode-mqtt-test/many");
    let single = unique("crabode-mqtt-test/single");
    let client = connect(&env, &unique("crabode-mqtt-test-many")).await;
    for i in 0..200 {
        client
            .publish(qos1(&format!("{prefix}/{i}"), format!("{i}")).retain(true))
            .await
            .unwrap();
    }
    client
        .publish(qos1(&single, "kept").retain(true))
        .await
        .unwrap();

    let mut many = client.subscribe(format!("{prefix}/#")).await.unwrap();
    let mut one = client.subscribe(single.clone()).await.unwrap();
    let found = one.retained().await;
    let all = many.retained().await;

    for i in 0..200 {
        client
            .publish(qos1(&format!("{prefix}/{i}"), "").retain(true))
            .await
            .unwrap();
    }
    client
        .publish(qos1(&single, "").retain(true))
        .await
        .unwrap();
    client.shutdown(None).await.unwrap();
    assert_eq!(all.len(), 200);
    assert_eq!(
        found.iter().map(Message::payload_str).collect::<Vec<_>>(),
        [Some("kept")]
    );
}

#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn large_payloads_and_length_boundaries() {
    let Some(env) = env() else { return };
    let topic = unique("crabode-mqtt-test/big");
    let client = connect(&env, &unique("crabode-mqtt-test-big")).await;
    let mut stream = client.subscribe(topic.clone()).await.unwrap();
    // A QoS 1 packet is 2 + topic + 2 + payload bytes after the header, which gives the sizes
    // of the payload for which that number is exactly on a boundary of the length encoding.
    let overhead = 4 + topic.len();
    let mut sizes = vec![0, 1, 100_000, 1024 * 1024];
    // The boundaries above 16383 are not here: Mosquitto 2.1 closes the connection on a
    // packet of more than 2 MiB by default ("oversize packet"), and those two lengths are
    // that big. `packet.rs` tests the encoding of them.
    for boundary in [127, 128, 16_383, 16_384] {
        sizes.push(boundary - overhead);
        // And one on each side.
        sizes.push(boundary - overhead - 1);
        sizes.push(boundary - overhead + 1);
    }
    for size in sizes {
        let payload: Vec<u8> = (0..size).map(|i| u8::try_from(i % 251).unwrap()).collect();
        client
            .publish(qos1(&topic, payload.clone()))
            .await
            .unwrap_or_else(|error| panic!("{size} bytes: {error}"));
        let message = next(&mut stream).await;
        assert!(
            message.payload == payload,
            "{size} bytes came back different"
        );
    }
    client.shutdown(None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn the_last_will_follows_the_way_the_connection_ended() {
    let Some(env) = env() else { return };
    let root = unique("crabode-mqtt-test/will");
    let watcher = connect(&env, &unique("crabode-mqtt-test-watcher")).await;
    let mut wills = watcher.subscribe(format!("{root}/#")).await.unwrap();

    let will = |name: &str| qos1(&format!("{root}/{name}"), "gone");
    // Dropped without a goodbye: the broker publishes the will.
    let (rude, _) = start(
        &env,
        options(&env, &unique("crabode-mqtt-test-rude")).will(will("rude")),
    );
    rude.wait_connected().await.unwrap();
    drop(rude);
    let message = next(&mut wills).await;
    assert_eq!(message.topic, format!("{root}/rude"));
    assert_eq!(message.payload_str(), Some("gone"));

    // Shut down cleanly: no will, only the farewell.
    let (polite, _) = start(
        &env,
        options(&env, &unique("crabode-mqtt-test-polite")).will(will("polite")),
    );
    polite.wait_connected().await.unwrap();
    polite
        .shutdown(Some(qos1(&format!("{root}/polite"), "bye")))
        .await
        .unwrap();
    let message = next(&mut wills).await;
    assert_eq!(message.payload_str(), Some("bye"));
    silence(&mut wills, 1500).await;

    // And a clean shutdown without a farewell sends no will either.
    let (quiet, _) = start(
        &env,
        options(&env, &unique("crabode-mqtt-test-quiet")).will(will("quiet")),
    );
    quiet.wait_connected().await.unwrap();
    quiet.shutdown(None).await.unwrap();
    silence(&mut wills, 1500).await;
    watcher.shutdown(None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn an_idle_connection_with_a_short_keep_alive_stays_up() {
    let Some(env) = env() else { return };
    let (client, wire) = start(
        &env,
        options(&env, &unique("crabode-mqtt-test-keepalive")).keep_alive(Duration::from_secs(2)),
    );
    client.wait_connected().await.unwrap();
    // Mosquitto disconnects a client that is silent for 1.5 keep-alive periods (3 s).
    sleep(Duration::from_secs(7)).await;
    assert_eq!(
        client.state(),
        ConnectionState::Connected { connections: 1 }
    );
    let pings = wire.pings_sent();
    assert!(
        pings >= 2,
        "only {pings} pings in 7 s with a keep-alive of 2 s"
    );
    assert!(pings <= 5, "{pings} pings in 7 s with a keep-alive of 2 s");
    client
        .publish(qos1("crabode-mqtt-test/keepalive", "x"))
        .await
        .unwrap();
    client.shutdown(None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn unsubscribing_really_stops_delivery() {
    let Some(env) = env() else { return };
    let topic = unique("crabode-mqtt-test/unsub");
    let (client, wire) = start(&env, options(&env, &unique("crabode-mqtt-test-unsub")));
    client.wait_connected().await.unwrap();
    let other = connect(&env, &unique("crabode-mqtt-test-unsub-other")).await;

    let mut first = client.subscribe(topic.clone()).await.unwrap();
    let second = client.subscribe(topic.clone()).await.unwrap();
    other.publish(qos1(&topic, "before-1")).await.unwrap();
    assert_eq!(next(&mut first).await.payload_str(), Some("before-1"));

    // One of two streams on the filter goes: the subscription stays.
    drop(second);
    other.publish(qos1(&topic, "before-2")).await.unwrap();
    assert_eq!(next(&mut first).await.payload_str(), Some("before-2"));

    // The last one goes: the broker must be told, and stop sending.
    drop(first);
    // A stream on another filter makes sure the unsubscribe has been written and answered
    // (the commands are handled in order).
    let mut marker = client
        .subscribe(unique("crabode-mqtt-test/unsub-marker"))
        .await
        .unwrap();
    other.publish(qos1(&topic, "after-the-end")).await.unwrap();
    silence(&mut marker, 1000).await;
    assert!(
        !wire.read_contains(b"after-the-end"),
        "the broker still sent a message for a filter that was unsubscribed"
    );
    assert!(wire.read_contains(b"before-2"));
    client.shutdown(None).await.unwrap();
    other.shutdown(None).await.unwrap();
}

/// Two connections with one client id: the broker closes the older one. The older client
/// reconnects (and so pushes the other off in turn), but with the backoff growing, so the two
/// do not fight in a tight loop.
#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn two_clients_with_one_id_do_not_fight_in_a_tight_loop() {
    let Some(env) = env() else { return };
    let id = unique("crabode-mqtt-test-twin");
    let (first, first_wire) = start(&env, options(&env, &id));
    first.wait_connected().await.unwrap();
    let (second, second_wire) = start(&env, options(&env, &id));
    second.wait_connected().await.unwrap();

    // The first one has been taken over: it notices and goes into the backoff.
    let mut state = first.watch_state();
    timeout(Duration::from_secs(5), async {
        loop {
            if matches!(
                &*state.borrow_and_update(),
                ConnectionState::Reconnecting { .. }
            ) {
                return;
            }
            state.changed().await.unwrap();
        }
    })
    .await
    .expect("the first client notices that the broker closed its connection");

    sleep(Duration::from_secs(20)).await;
    let total =
        first_wire.opened.load(Ordering::SeqCst) + second_wire.opened.load(Ordering::SeqCst);
    // Waits of 1, 2, 4, 8 s, ... alternate between the two: a handful of connections in 20 s.
    assert!(total <= 10, "{total} connections in 20 s");
    assert!(total >= 3, "the clients did not take turns: {total}");
    first.shutdown(None).await.ok();
    second.shutdown(None).await.ok();
}

#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn a_connection_that_only_publishes_stays_up() {
    let Some(env) = env() else { return };
    let (client, wire) = start(
        &env,
        options(&env, &unique("crabode-mqtt-test-publish-only")).keep_alive(Duration::from_secs(2)),
    );
    client.wait_connected().await.unwrap();
    // The broker says nothing back to QoS 0 publishes; more often than the keep-alive.
    for _ in 0..16 {
        sleep(Duration::from_millis(700)).await;
        client
            .publish(Publish::text("crabode-mqtt-test/publish-only", "x"))
            .await
            .unwrap();
    }
    assert_eq!(
        client.state(),
        ConnectionState::Connected { connections: 1 }
    );
    assert_eq!(wire.opened.load(Ordering::SeqCst), 1);
    client.shutdown(None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn the_birth_message_makes_the_entities_publish_their_configs_again() {
    use crabode_mqtt::entities::Entities;

    let Some(env) = env() else { return };
    let prefix = unique("crabode-mqtt-test-discovery");
    let base = unique("crabode-mqtt-test/birth");
    let (tap_wire, config_topic) = (
        Arc::new(Wire::default()),
        format!("{prefix}/sensor/uptime/config"),
    );
    let owner = Entities::builder(base.as_str())
        .discovery_prefix(prefix.as_str())
        .start(
            Tap {
                address: env.address.clone(),
                wire: tap_wire,
            },
            options(&env, &unique("crabode-mqtt-test-birth")),
        )
        .unwrap();
    timeout(Duration::from_secs(10), owner.wait_connected())
        .await
        .unwrap()
        .unwrap();
    let sensor = owner.sensor("uptime").declare().await.unwrap();
    sensor.set(1).await.unwrap();

    let other = connect(&env, &unique("crabode-mqtt-test-other")).await;
    other
        .publish(qos1(&config_topic, Vec::new()).retain(true))
        .await
        .unwrap();
    let mut gone = other.subscribe(config_topic.clone()).await.unwrap();
    assert!(gone.retained().await.is_empty(), "the config is deleted");
    drop(gone);

    other
        .publish(Publish::text(format!("{prefix}/status"), "offline"))
        .await
        .unwrap();
    other
        .publish(Publish::text(format!("{prefix}/status"), "online"))
        .await
        .unwrap();

    let mut back = None;
    for _ in 0..50 {
        sleep(Duration::from_millis(100)).await;
        let mut check = other.subscribe(config_topic.clone()).await.unwrap();
        let retained = check.retained().await;
        if let Some(message) = retained.into_iter().next() {
            back = Some(message);
            break;
        }
    }
    let message = back.expect("the config was published again within 5 s");
    assert!(
        std::str::from_utf8(&message.payload)
            .unwrap()
            .contains("\"unique_id\"")
    );

    sensor.remove().await.unwrap();
    other.shutdown(None).await.unwrap();
    owner.shutdown().await.unwrap();
    let cleaner = connect(&env, &unique("crabode-mqtt-test-clean")).await;
    cleaner
        .publish(qos1(&format!("{base}/status"), Vec::new()).retain(true))
        .await
        .unwrap();
    cleaner.shutdown(None).await.unwrap();
}

#[cfg(feature = "rustls")]
#[tokio::test]
#[ignore = "needs a throwaway broker: see the module documentation"]
async fn over_tls_a_session_works_and_a_wrong_name_is_refused() {
    use crabode_mqtt::Tls;

    let Some(env) = env() else { return };
    let Ok(address) = std::env::var("CRABODE_TEST_MQTT_TLS_BROKER") else {
        return;
    };
    assert!(
        address.starts_with("127.0.0.1:") && address != "127.0.0.1:8883",
        "refusing to use {address}: only a throwaway broker on 127.0.0.1, never port 8883"
    );
    let ca =
        std::fs::read(std::env::var("CRABODE_TEST_MQTT_TLS_CA").expect("CRABODE_TEST_MQTT_TLS_CA"))
            .expect("the authority's PEM file");
    let connector = Tls::with_ca_pem(&address, &ca).unwrap();

    let client = Client::start(
        connector.clone(),
        options(&env, &unique("crabode-mqtt-test-tls")),
    )
    .unwrap();
    timeout(Duration::from_secs(10), client.wait_connected())
        .await
        .unwrap()
        .unwrap();
    let topic = format!("crabode-mqtt-test/{}", unique("tls"));
    client
        .publish(qos1(&topic, b"over tls".to_vec()).retain(true))
        .await
        .unwrap();
    let mut check = client.subscribe(topic.clone()).await.unwrap();
    let retained = check.retained().await;
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].payload, b"over tls");
    client
        .publish(qos1(&topic, Vec::new()).retain(true))
        .await
        .unwrap();
    client.shutdown(None).await.unwrap();

    let wrong = Client::start(
        connector.server_name("wrong.example").unwrap(),
        options(&env, &unique("crabode-mqtt-test-tls")),
    )
    .unwrap();
    let mut state = wrong.watch_state();
    let cause = timeout(Duration::from_secs(10), async {
        loop {
            if let ConnectionState::Reconnecting { cause, .. } = &*state.borrow_and_update() {
                return cause.clone();
            }
            state.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(
        matches!(&cause, LinkError::Io(text) if text.contains("certificate")),
        "{cause}"
    );
}
