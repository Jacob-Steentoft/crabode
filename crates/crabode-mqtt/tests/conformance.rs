//! `FakeBroker` against packets recorded from a real Mosquitto.
//!
//! Every case below is a short play of raw MQTT 3.1.1 packets between a few clients: the same
//! packets go to a real broker (recorded into `tests/fixtures/conformance/mosquitto.json`) and
//! to a [`FakeBroker`]. The plain test compares what each client received after each action:
//! every packet and every field, except the packet ids the broker chooses.
//!
//! The recording is refreshed by the ignored test `record`, against a **throwaway** Mosquitto
//! (`scripts/throwaway.sh up` makes one):
//!
//! ```text
//! CRABODE_TEST_MQTT_BROKER=127.0.0.1:28883 CRABODE_TEST_MQTT_USER=tester CRABODE_TEST_MQTT_PASSWORD=... \
//! cargo test -p crabode-mqtt --all-features --test conformance -- --ignored record
//! ```
//!
//! The cases use topics under `crabode-conformance/` and leave no retained message behind.
//! `CRABODE_CONFORMANCE_DIR` names another folder to write to and to compare from.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use crabode_mqtt::testing::FakeBroker;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::timeout;

const FAKE_USER: &str = "tester";
const FAKE_PASSWORD: &str = "conformance-password";

// ---------------------------------------------------------------------------------------
// Packets.

fn string(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&u16::try_from(text.len()).unwrap().to_be_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn frame(first: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    let mut length = body.len();
    loop {
        let mut byte = u8::try_from(length % 128).unwrap();
        length /= 128;
        if length > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if length == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

#[derive(Clone, Debug)]
struct Will {
    topic: &'static str,
    payload: &'static str,
}

#[derive(Clone, Debug)]
enum Send {
    Connect {
        client_id: &'static str,
        password: Password,
        will: Option<Will>,
    },
    Subscribe(u16, Vec<(&'static str, u8)>),
    Unsubscribe(u16, Vec<&'static str>),
    Publish {
        topic: &'static str,
        payload: &'static str,
        qos: u8,
        retain: bool,
        id: u16,
    },
    PingReq,
    Disconnect,
}

#[derive(Clone, Copy, Debug)]
enum Password {
    Right,
    Wrong,
}

fn encode(send: &Send, user: &str, password: &str) -> Vec<u8> {
    match send {
        Send::Connect {
            client_id,
            password: which,
            will,
        } => {
            let mut body = Vec::new();
            string(&mut body, "MQTT");
            body.push(4);
            let mut flags = 0b1100_0010;
            if will.is_some() {
                flags |= 0b0000_0100;
            }
            body.push(flags);
            body.extend_from_slice(&60u16.to_be_bytes());
            string(&mut body, client_id);
            if let Some(will) = will {
                string(&mut body, will.topic);
                string(&mut body, will.payload);
            }
            string(&mut body, user);
            match which {
                Password::Right => string(&mut body, password),
                Password::Wrong => string(&mut body, "wrong"),
            }
            frame(0x10, &body)
        }
        Send::Subscribe(id, filters) => {
            let mut body = id.to_be_bytes().to_vec();
            for (filter, qos) in filters {
                string(&mut body, filter);
                body.push(*qos);
            }
            frame(0x82, &body)
        }
        Send::Unsubscribe(id, filters) => {
            let mut body = id.to_be_bytes().to_vec();
            for filter in filters {
                string(&mut body, filter);
            }
            frame(0xA2, &body)
        }
        Send::Publish {
            topic,
            payload,
            qos,
            retain,
            id,
        } => {
            let mut body = Vec::new();
            string(&mut body, topic);
            if *qos > 0 {
                body.extend_from_slice(&id.to_be_bytes());
            }
            body.extend_from_slice(payload.as_bytes());
            frame(0x30 | (qos << 1) | u8::from(*retain), &body)
        }
        Send::PingReq => vec![0xC0, 0],
        Send::Disconnect => vec![0xE0, 0],
    }
}

/// A packet from the broker as JSON. The broker's own packet ids are kept as `true`.
fn decode(first: u8, body: &[u8]) -> Value {
    let id = |at: usize| u16::from_be_bytes([body[at], body[at + 1]]);
    match first >> 4 {
        2 => json!({"packet": "connack", "session_present": body[0] & 1 == 1, "code": body[1]}),
        3 => {
            let qos = (first >> 1) & 3;
            let length = usize::from(id(0));
            let topic = String::from_utf8_lossy(&body[2..2 + length]).into_owned();
            let mut at = 2 + length;
            let mut packet = json!({
                "packet": "publish",
                "topic": topic,
                "qos": qos,
                "retain": first & 1 == 1,
                "dup": first & 8 == 8,
            });
            if qos > 0 {
                packet["id"] = json!(true);
                at += 2;
            }
            packet["payload"] = json!(String::from_utf8_lossy(&body[at..]));
            packet
        }
        4 => json!({"packet": "puback", "id": id(0)}),
        9 => json!({"packet": "suback", "id": id(0), "codes": body[2..].to_vec()}),
        11 => json!({"packet": "unsuback", "id": id(0)}),
        13 => json!({"packet": "pingresp"}),
        other => json!({"packet": format!("type {other}")}),
    }
}

// ---------------------------------------------------------------------------------------
// A raw client.

struct Peer {
    writer: Box<dyn AsyncWrite + Unpin + std::marker::Send>,
    received: mpsc::UnboundedReceiver<Value>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl Peer {
    fn new<S: AsyncRead + AsyncWrite + Unpin + std::marker::Send + 'static>(stream: S) -> Self {
        let (mut reader, writer) = tokio::io::split(stream);
        let (sender, received) = mpsc::unbounded_channel();
        let (acks, mut to_ack) = mpsc::unbounded_channel::<[u8; 2]>();
        let reading = tokio::spawn(async move {
            while let Ok(first) = reader.read_u8().await {
                let mut length = 0usize;
                let mut shift = 0;
                loop {
                    let Ok(byte) = reader.read_u8().await else {
                        let _ = sender.send(json!({"closed": true}));
                        return;
                    };
                    length |= usize::from(byte & 0x7F) << shift;
                    shift += 7;
                    if byte & 0x80 == 0 {
                        break;
                    }
                }
                let mut body = vec![0; length];
                if reader.read_exact(&mut body).await.is_err() {
                    break;
                }
                if first >> 4 == 3 && (first >> 1) & 3 == 1 {
                    let length = usize::from(u16::from_be_bytes([body[0], body[1]]));
                    let _ = acks.send([body[2 + length], body[3 + length]]);
                }
                let _ = sender.send(decode(first, &body));
            }
            let _ = sender.send(json!({"closed": true}));
        });
        let mut peer = Self {
            writer: Box::new(writer),
            received,
            tasks: vec![reading],
        };
        let (writer_sender, mut writes) = mpsc::unbounded_channel::<Vec<u8>>();
        let mut writer = std::mem::replace(&mut peer.writer, Box::new(tokio::io::sink()));
        let writing = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    Some(id) = to_ack.recv() => {
                        if writer.write_all(&[0x40, 2, id[0], id[1]]).await.is_err() {
                            return;
                        }
                    }
                    bytes = writes.recv() => {
                        let Some(bytes) = bytes else { return };
                        if writer.write_all(&bytes).await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
        peer.writer = Box::new(ChannelWriter(writer_sender));
        peer.tasks.push(writing);
        peer
    }

    async fn send(&mut self, bytes: &[u8]) {
        let _ = self.writer.write_all(bytes).await;
    }
}

struct ChannelWriter(mpsc::UnboundedSender<Vec<u8>>);

impl AsyncWrite for ChannelWriter {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let _ = self.0.send(bytes.to_vec());
        std::task::Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

// ---------------------------------------------------------------------------------------
// The cases.

#[derive(Clone, Debug)]
enum Act {
    /// Opens a connection for a client and sends its `CONNECT`.
    Open(&'static str, Send),
    Send(&'static str, Send),
    /// Ends a connection without `DISCONNECT`.
    Drop(&'static str),
}

struct Case {
    name: &'static str,
    acts: Vec<Act>,
}

fn connect(client_id: &'static str) -> Send {
    Send::Connect {
        client_id,
        password: Password::Right,
        will: None,
    }
}

fn publish(topic: &'static str, payload: &'static str, qos: u8, retain: bool, id: u16) -> Send {
    Send::Publish {
        topic,
        payload,
        qos,
        retain,
        id,
    }
}

fn cases() -> Vec<Case> {
    const RETAINED: &str = "crabode-conformance/retained";
    const LOWER: &str = "crabode-conformance/lower";
    const WILL: &str = "crabode-conformance/will";
    const PLAIN: &str = "crabode-conformance/plain";
    vec![
        Case {
            name: "a_wrong_password_is_refused",
            acts: vec![Act::Open(
                "a",
                Send::Connect {
                    client_id: "crabode-conformance-a",
                    password: Password::Wrong,
                    will: None,
                },
            )],
        },
        Case {
            name: "connect_and_ping",
            acts: vec![
                Act::Open("a", connect("crabode-conformance-a")),
                Act::Send("a", Send::PingReq),
                Act::Send("a", Send::Disconnect),
            ],
        },
        Case {
            name: "retained_messages",
            acts: vec![
                Act::Open("a", connect("crabode-conformance-a")),
                Act::Send("a", publish(RETAINED, "on", 1, true, 1)),
                Act::Open("b", connect("crabode-conformance-b")),
                Act::Send("b", Send::Subscribe(1, vec![(RETAINED, 1)])),
                Act::Send("a", publish(RETAINED, "off", 0, false, 0)),
                Act::Send("a", publish(RETAINED, "kept", 1, true, 2)),
                Act::Send("a", publish(RETAINED, "", 1, true, 3)),
                Act::Open("c", connect("crabode-conformance-c")),
                Act::Send("c", Send::Subscribe(1, vec![(RETAINED, 1)])),
            ],
        },
        Case {
            name: "a_retained_message_comes_at_the_lower_qos",
            acts: vec![
                Act::Open("a", connect("crabode-conformance-a")),
                Act::Send("a", publish(LOWER, "on", 1, true, 1)),
                Act::Open("b", connect("crabode-conformance-b")),
                Act::Send("b", Send::Subscribe(1, vec![(LOWER, 0)])),
                Act::Send("a", publish(LOWER, "", 0, true, 0)),
            ],
        },
        Case {
            name: "a_ping_after_a_subscribe_comes_after_its_retained_messages",
            acts: vec![
                Act::Open("a", connect("crabode-conformance-a")),
                Act::Send("a", publish(RETAINED, "on", 1, true, 1)),
                Act::Open("b", connect("crabode-conformance-b")),
                Act::Send("b", Send::Subscribe(1, vec![(RETAINED, 1)])),
                Act::Send("b", Send::PingReq),
                Act::Send("a", publish(RETAINED, "", 1, true, 2)),
            ],
        },
        Case {
            name: "overlapping_subscriptions",
            acts: vec![
                Act::Open("a", connect("crabode-conformance-a")),
                Act::Open("b", connect("crabode-conformance-b")),
                Act::Send(
                    "b",
                    Send::Subscribe(
                        1,
                        vec![("crabode-conformance/#", 1), ("crabode-conformance/+", 0)],
                    ),
                ),
                Act::Send("a", publish(PLAIN, "one", 1, false, 1)),
                Act::Open("c", connect("crabode-conformance-c")),
                Act::Send(
                    "c",
                    Send::Subscribe(
                        1,
                        vec![("crabode-conformance/#", 0), ("crabode-conformance/+", 1)],
                    ),
                ),
                Act::Send("a", publish(PLAIN, "two", 1, false, 2)),
            ],
        },
        Case {
            name: "unsubscribed_messages_do_not_come",
            acts: vec![
                Act::Open("a", connect("crabode-conformance-a")),
                Act::Open("b", connect("crabode-conformance-b")),
                Act::Send("b", Send::Subscribe(1, vec![(PLAIN, 0)])),
                Act::Send("a", publish(PLAIN, "one", 0, false, 0)),
                Act::Send("b", Send::Unsubscribe(2, vec![PLAIN])),
                Act::Send("a", publish(PLAIN, "two", 0, false, 0)),
            ],
        },
        Case {
            name: "a_will_on_a_dropped_connection_and_none_on_a_goodbye",
            acts: vec![
                Act::Open("b", connect("crabode-conformance-b")),
                Act::Send("b", Send::Subscribe(1, vec![(WILL, 0)])),
                Act::Open(
                    "a",
                    Send::Connect {
                        client_id: "crabode-conformance-a",
                        password: Password::Right,
                        will: Some(Will {
                            topic: WILL,
                            payload: "gone",
                        }),
                    },
                ),
                Act::Drop("a"),
                Act::Open(
                    "c",
                    Send::Connect {
                        client_id: "crabode-conformance-c",
                        password: Password::Right,
                        will: Some(Will {
                            topic: WILL,
                            payload: "also gone",
                        }),
                    },
                ),
                Act::Send("c", Send::Disconnect),
            ],
        },
        Case {
            name: "a_second_connection_with_the_same_client_id_takes_over",
            acts: vec![
                Act::Open("a", connect("crabode-conformance-same")),
                Act::Open("b", connect("crabode-conformance-same")),
                Act::Send("b", Send::PingReq),
            ],
        },
        Case {
            name: "a_publish_to_a_wildcard_ends_the_connection",
            acts: vec![
                Act::Open("a", connect("crabode-conformance-a")),
                Act::Send("a", publish("crabode-conformance/+", "x", 0, false, 0)),
            ],
        },
        Case {
            name: "a_malformed_filter_ends_the_connection",
            acts: vec![
                Act::Open("a", connect("crabode-conformance-a")),
                Act::Send(
                    "a",
                    Send::Subscribe(1, vec![("crabode-conformance/#/x", 0)]),
                ),
            ],
        },
    ]
}

// ---------------------------------------------------------------------------------------
// Playing a case.

type Received = BTreeMap<String, Vec<Value>>;

/// Plays a case. `open` makes a connection; `listen` collects what came after an action, given
/// the clients and, when comparing, the recorded packets of that action.
async fn play<S, O, F>(
    case: &Case,
    mut open: O,
    user: &str,
    password: &str,
    recorded: Option<&[Received]>,
) -> Vec<Received>
where
    S: AsyncRead + AsyncWrite + Unpin + std::marker::Send + 'static,
    O: FnMut() -> F,
    F: Future<Output = S>,
{
    let mut peers: BTreeMap<&str, Peer> = BTreeMap::new();
    let mut played = Vec::new();
    for (index, act) in case.acts.iter().enumerate() {
        match act {
            Act::Open(name, send) => {
                let mut peer = Peer::new(open().await);
                peer.send(&encode(send, user, password)).await;
                peers.insert(name, peer);
            }
            Act::Send(name, send) => {
                let peer = peers.get_mut(name).expect("an open client");
                peer.send(&encode(send, user, password)).await;
            }
            Act::Drop(name) => {
                peers.remove(name);
            }
        }
        let expected = recorded.and_then(|recorded| recorded.get(index));
        let mut received = Received::new();
        for (name, peer) in &mut peers {
            let mut packets = Vec::new();
            match expected {
                None => {
                    while let Ok(Some(packet)) =
                        timeout(Duration::from_millis(400), peer.received.recv()).await
                    {
                        packets.push(packet);
                    }
                }
                Some(expected) => {
                    let count = expected.get(*name).map_or(0, Vec::len);
                    while packets.len() < count {
                        match timeout(Duration::from_secs(5), peer.received.recv()).await {
                            Ok(Some(packet)) => packets.push(packet),
                            Ok(None) | Err(_) => break,
                        }
                    }
                    if let Ok(Some(more)) =
                        timeout(Duration::from_millis(400), peer.received.recv()).await
                    {
                        packets.push(more);
                    }
                }
            }
            if !packets.is_empty() {
                received.insert((*name).to_owned(), packets);
            }
        }
        played.push(received);
    }
    played
}

fn describe(act: &Act) -> String {
    match act {
        Act::Open(name, send) => format!("{name} opens with {send:?}"),
        Act::Send(name, send) => format!("{name} sends {send:?}"),
        Act::Drop(name) => format!("{name} drops its connection"),
    }
}

fn fixture_file() -> PathBuf {
    std::env::var_os("CRABODE_CONFORMANCE_DIR")
        .map_or_else(
            || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/conformance"),
            PathBuf::from,
        )
        .join("mosquitto.json")
}

fn received_of(value: &Value) -> Vec<Received> {
    value
        .as_array()
        .expect("the actions")
        .iter()
        .map(|act| serde_json::from_value(act["received"].clone()).expect("packets by client"))
        .collect()
}

// ---------------------------------------------------------------------------------------
// The tests.

#[tokio::test(start_paused = true)]
async fn the_fake_broker_answers_as_mosquitto() {
    let text = std::fs::read_to_string(fixture_file()).expect("the recording");
    let recording: Value = serde_json::from_str(&text).expect("JSON");
    let mut report = String::new();
    for case in cases() {
        let Some(recorded) = recording["cases"].get(case.name) else {
            let _ = writeln!(report, "no recording of {}: record again", case.name);
            continue;
        };
        let recorded = received_of(recorded);
        if recorded.len() != case.acts.len() {
            let _ = writeln!(
                report,
                "{}: the recording has other actions: record again",
                case.name
            );
            continue;
        }
        let broker = FakeBroker::new();
        broker.require_credentials(FAKE_USER, FAKE_PASSWORD);
        let open = || {
            let stream = broker.open_stream();
            async move { stream }
        };
        let played = play(&case, open, FAKE_USER, FAKE_PASSWORD, Some(&recorded)).await;
        for (index, (expected, actual)) in recorded.iter().zip(&played).enumerate() {
            if expected != actual {
                let _ = writeln!(
                    report,
                    "{}, after \"{}\":\n    Mosquitto: {}\n    the fake:  {}",
                    case.name,
                    describe(&case.acts[index]),
                    serde_json::to_string(expected).unwrap(),
                    serde_json::to_string(actual).unwrap(),
                );
            }
        }
    }
    assert!(
        report.is_empty(),
        "the fake broker differs from Mosquitto:\n{report}"
    );
}

#[test]
fn every_recorded_case_is_a_case_here() {
    let text = std::fs::read_to_string(fixture_file()).expect("the recording");
    let recording: Value = serde_json::from_str(&text).expect("JSON");
    let names: Vec<&str> = cases().iter().map(|case| case.name).collect();
    for name in recording["cases"].as_object().expect("cases").keys() {
        assert!(
            names.contains(&name.as_str()),
            "{name} is no case any more: record again"
        );
    }
}

/// Records every case against the broker named by `CRABODE_TEST_MQTT_BROKER`.
#[tokio::test]
#[ignore = "needs a throwaway Mosquitto, see the module documentation"]
async fn record() {
    let Ok(address) = std::env::var("CRABODE_TEST_MQTT_BROKER") else {
        return;
    };
    assert!(
        address.starts_with("127.0.0.1:") && address != "127.0.0.1:1883",
        "refusing to use {address}: only a throwaway broker on 127.0.0.1, never port 1883"
    );
    let user = std::env::var("CRABODE_TEST_MQTT_USER").expect("CRABODE_TEST_MQTT_USER");
    let password = std::env::var("CRABODE_TEST_MQTT_PASSWORD").expect("CRABODE_TEST_MQTT_PASSWORD");
    let mut cases_json = serde_json::Map::new();
    for case in cases() {
        let open = || {
            let address = address.clone();
            async move {
                tokio::net::TcpStream::connect(address)
                    .await
                    .expect("connecting")
            }
        };
        let played = play(&case, open, &user, &password, None).await;
        let acts: Vec<Value> = case
            .acts
            .iter()
            .zip(&played)
            .map(|(act, received)| json!({"act": describe(act), "received": received}))
            .collect();
        cases_json.insert(case.name.to_owned(), Value::Array(acts));
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let text = serde_json::to_string_pretty(&json!({"broker": "Mosquitto 2", "cases": cases_json}))
        .unwrap();
    let file = fixture_file();
    std::fs::create_dir_all(file.parent().unwrap()).expect("the fixture folder");
    std::fs::write(&file, text + "\n").expect("writing the recording");
    eprintln!("recorded {}", file.display());
}
