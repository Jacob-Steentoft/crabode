//! `FakeHa` against answers recorded from real Home Assistant releases.
//!
//! Every case below is a conversation over the WebSocket API: the same frames go to a real Home
//! Assistant (recorded into `tests/fixtures/conformance/home-assistant-<release>.json`) and to a
//! [`FakeHa`] set up like the throwaway instance. The plain test compares the fake's answers with
//! every recording: the message types, ids, success flags, error codes and the order of the
//! messages always; the keys and the JSON types of everything else; and the values where a rule of
//! the case pins them.
//!
//! The recordings are refreshed by the ignored test `record`, against a **throwaway** Home
//! Assistant with one `input_boolean.test_flag` (`scripts/throwaway.sh up` makes one):
//!
//! ```text
//! CRABODE_TEST_HA_URL=http://127.0.0.1:28123 CRABODE_TEST_HA_TOKEN_FILE=/path/to/token-file \
//! cargo test -p crabode-runtime --all-features --test conformance -- --ignored record
//! ```
//!
//! Ids, times, tokens and the address are replaced before a recording is written.
//! `CRABODE_CONFORMANCE_DIR` names another folder to write to and to compare from.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use crabode_runtime::entity::EntityId;
use crabode_runtime::testing::{CallReply, FakeHa};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

const FLAG: EntityId = EntityId::new("input_boolean.test_flag");
const FAKE_TOKEN: &str = "conformance-token";
const TOKEN_MARK: &str = "<token>";

// ---------------------------------------------------------------------------------------
// The cases.

/// How a recorded value is compared with the fake's.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rule {
    /// The same JSON type; for an object the same keys, for an array the same length, and so on
    /// down.
    Shape,
    /// Equal.
    Value,
    /// Equal as a list in any order.
    Unordered,
    /// The same JSON type, nothing below it.
    Type,
    /// Not compared.
    Skip,
}

/// Rules for every message. A later rule wins over an earlier one for the same path.
const ALWAYS: &[(&str, Rule)] = &[
    ("/id", Rule::Value),
    ("/type", Rule::Value),
    ("/success", Rule::Value),
    ("/ha_version", Rule::Value),
    ("/message", Rule::Value),
    ("/error/code", Rule::Value),
    ("/error/message", Rule::Value),
    ("/error/translation_key", Rule::Value),
    ("/error/translation_domain", Rule::Value),
    ("/error/translation_placeholders", Rule::Value),
    ("/event/event_type", Rule::Value),
    ("/closed", Rule::Value),
];

#[derive(Clone, Debug)]
struct Step {
    /// The command, without its id; `None` only listens.
    send: Option<Value>,
    /// Sent with the id of the command before, not a new one.
    reuse_id: bool,
    /// Brings the instance into the starting state; what comes back is not compared.
    setup: bool,
    rules: Vec<(&'static str, Rule)>,
}

fn step(send: Value) -> Step {
    Step {
        send: Some(send),
        reuse_id: false,
        setup: false,
        rules: Vec::new(),
    }
}

fn setup(send: Value) -> Step {
    Step {
        setup: true,
        ..step(send)
    }
}

impl Step {
    fn pin(mut self, path: &'static str, rule: Rule) -> Self {
        self.rules.push((path, rule));
        self
    }

    fn reusing_the_id(mut self) -> Self {
        self.reuse_id = true;
        self
    }
}

#[derive(Clone, Debug)]
struct Case {
    name: &'static str,
    /// Presents a token that is not accepted.
    bad_token: bool,
    steps: Vec<Step>,
}

fn case(name: &'static str, steps: Vec<Step>) -> Case {
    Case {
        name,
        bad_token: false,
        steps,
    }
}

fn call(service: &str) -> Value {
    json!({
        "type": "call_service",
        "domain": "input_boolean",
        "service": service,
        "target": {"entity_id": FLAG.as_str()},
    })
}

/// Turns the flag off; after a toggle, its last change is a call of the test either way.
fn flag_off() -> Step {
    setup(call("turn_off"))
}

/// What a subscription to the flag's state sends, pinned: the state and the attributes.
fn state_rules(step: Step) -> Step {
    step.pin("/event/a/*/s", Rule::Value)
        .pin("/event/a/*/a", Rule::Value)
        .pin("/event/c/*/+/s", Rule::Value)
        .pin("/event/data/entity_id", Rule::Value)
        .pin("/event/data/*/state", Rule::Value)
        .pin("/event/data/*/entity_id", Rule::Value)
        .pin("/event/data/*/attributes", Rule::Value)
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "a_wrong_token_is_refused",
            bad_token: true,
            steps: Vec::new(),
        },
        case("ping", vec![step(json!({"type": "ping"}))]),
        case(
            "an_unknown_command",
            vec![step(json!({"type": "crabode_conformance/nothing"}))],
        ),
        case(
            "an_id_used_again",
            vec![
                step(json!({"type": "ping"})),
                step(json!({"type": "ping"})).reusing_the_id(),
            ],
        ),
        case(
            "a_command_without_a_needed_key",
            vec![step(json!({"type": "call_service", "domain": "input_boolean"}))],
        ),
        case(
            "get_config",
            vec![
                step(json!({"type": "get_config"}))
                    .pin("/result/components", Rule::Type)
                    .pin("/result/state", Rule::Value)
                    .pin("/result/time_zone", Rule::Value)
                    .pin("/result/version", Rule::Value)
                    .pin("/result/unit_system", Rule::Value),
            ],
        ),
        case(
            "the_states_of_some_entities",
            vec![
                setup(call("toggle")),
                flag_off(),
                state_rules(step(json!({
                    "type": "subscribe_entities",
                    "entity_ids": [FLAG.as_str()],
                }))),
            ],
        ),
        case(
            "a_state_change_as_entities_and_as_an_event",
            vec![
                setup(call("toggle")),
                flag_off(),
                state_rules(step(json!({
                    "type": "subscribe_entities",
                    "entity_ids": [FLAG.as_str()],
                }))),
                step(json!({"type": "subscribe_events", "event_type": "state_changed"})),
                state_rules(step(call("turn_on"))),
                state_rules(step(call("toggle"))),
                state_rules(step(call("turn_off"))),
            ],
        ),
        case(
            "a_service_call_and_its_context",
            vec![
                setup(call("toggle")),
                flag_off(),
                step(call("turn_off")),
                step(json!({
                    "type": "call_service",
                    "domain": "input_boolean",
                    "service": "turn_off",
                    "service_data": {"entity_id": FLAG.as_str()},
                })),
            ],
        ),
        case(
            "an_unknown_service",
            vec![step(json!({
                "type": "call_service",
                "domain": "crabode_conformance",
                "service": "nothing",
            }))],
        ),
        case(
            "a_service_without_a_response_asked_for_one",
            vec![
                setup(call("toggle")),
                flag_off(),
                step(json!({
                    "type": "call_service",
                    "domain": "input_boolean",
                    "service": "turn_off",
                    "target": {"entity_id": FLAG.as_str()},
                    "return_response": true,
                })),
            ],
        ),
        case(
            "subscribe_and_unsubscribe",
            vec![
                step(json!({"type": "subscribe_events", "event_type": "homeassistant_started"})),
                step(json!({"type": "unsubscribe_events", "subscription": 2})),
                step(json!({"type": "unsubscribe_events", "subscription": 2})),
            ],
        ),
        case(
            "a_fired_event",
            vec![
                step(json!({"type": "subscribe_events", "event_type": "crabode_conformance"})),
                step(json!({
                    "type": "fire_event",
                    "event_type": "crabode_conformance",
                    "event_data": {"level": 3},
                }))
                .pin("/event/data", Rule::Value)
                .pin("/event/origin", Rule::Value),
            ],
        ),
        case(
            "a_trigger_subscription",
            vec![
                step(json!({
                    "type": "subscribe_trigger",
                    "trigger": {"platform": "state", "entity_id": FLAG.as_str()},
                })),
                step(json!({
                    "type": "subscribe_trigger",
                    "trigger": {"trigger": "state", "entity_id": [FLAG.as_str()], "to": "on"},
                    "variables": {"level": 3},
                })),
                step(json!({"type": "subscribe_trigger", "trigger": "state"})),
            ],
        ),
        case(
            "a_trigger_of_no_platform",
            vec![step(json!({
                "type": "subscribe_trigger",
                "trigger": {"platform": "crabode_conformance"},
            }))],
        ),
        case(
            "render_template",
            vec![
                step(json!({
                    "type": "render_template",
                    "template": "Hello {{ name }}",
                    "variables": {"name": "porch"},
                    "report_errors": true,
                }))
                .pin("/event/result", Rule::Value),
                step(json!({"type": "render_template", "template": "plain text"}))
                    .pin("/event/result", Rule::Value),
            ],
        ),
        case(
            "test_condition",
            vec![
                setup(call("toggle")),
                flag_off(),
                step(json!({
                    "type": "test_condition",
                    "condition": {"condition": "state", "entity_id": FLAG.as_str(), "state": "off"},
                }))
                .pin("/result/result", Rule::Value),
                step(json!({
                    "type": "test_condition",
                    "condition": {"condition": "state", "entity_id": FLAG.as_str(), "state": "on"},
                }))
                .pin("/result/result", Rule::Value),
            ],
        ),
        case(
            "execute_script",
            vec![
                step(json!({"type": "subscribe_events", "event_type": "crabode_conformance"})),
                step(json!({
                    "type": "execute_script",
                    "sequence": [
                        {"event": "crabode_conformance", "event_data": {"level": 3}},
                        {"variables": {"answer": {"level": 4}}},
                        {"stop": "done", "response_variable": "answer"},
                    ],
                }))
                .pin("/event/data", Rule::Value)
                .pin("/result/response", Rule::Value),
            ],
        ),
        case(
            "validate_config",
            vec![
                step(json!({
                    "type": "validate_config",
                    "triggers": [{"trigger": "state", "entity_id": FLAG.as_str()}],
                    "conditions": [{"condition": "state", "entity_id": FLAG.as_str(), "state": "on"}],
                    "actions": [{"action": "input_boolean.turn_on", "target": {"entity_id": FLAG.as_str()}}],
                }))
                .pin("/result/*/valid", Rule::Value),
            ],
        ),
        case(
            "extract_from_target",
            vec![
                step(json!({
                    "type": "extract_from_target",
                    "target": {"entity_id": [FLAG.as_str(), "light.crabode_conformance"]},
                }))
                .pin("/result/*", Rule::Unordered),
            ],
        ),
        case(
            "slugify",
            vec![
                step(json!({"type": "slugify", "text": "Porch Light 2"}))
                    .pin("/result", Rule::Value),
            ],
        ),
        case(
            "current_user",
            vec![
                step(json!({"type": "auth/current_user"}))
                    .pin("/result/is_admin", Rule::Value)
                    .pin("/result/is_owner", Rule::Value)
                    .pin("/result/credentials", Rule::Value),
            ],
        ),
    ]
}

// ---------------------------------------------------------------------------------------
// The conversation.

struct Wire<S> {
    ws: WebSocketStream<S>,
    pending: Vec<Value>,
    closed: bool,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Wire<S> {
    async fn open(stream: S, url: &str) -> Self {
        let (ws, _) = tokio_tungstenite::client_async(url, stream)
            .await
            .expect("the WebSocket handshake");
        Self {
            ws,
            pending: Vec::new(),
            closed: false,
        }
    }

    async fn send(&mut self, message: &Value) {
        self.ws
            .send(Message::text(message.to_string()))
            .await
            .expect("sending");
    }

    /// The next message, a coalesced frame taken apart; `{"closed": true}` once at the end.
    async fn next(&mut self) -> Option<Value> {
        loop {
            if !self.pending.is_empty() {
                return Some(self.pending.remove(0));
            }
            if self.closed {
                return None;
            }
            match self.ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    match serde_json::from_str(text.as_str()).expect("JSON from the server") {
                        Value::Array(messages) => self.pending.extend(messages),
                        message => self.pending.push(message),
                    }
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => {
                    self.closed = true;
                    return Some(json!({"closed": true}));
                }
                Some(Ok(_)) => {}
            }
        }
    }
}

/// One step as it was played: what was sent and what came back.
#[derive(Clone, Debug)]
struct Played {
    sent: Option<Value>,
    received: Vec<Value>,
}

impl Played {
    fn to_json(&self) -> Value {
        json!({"sent": self.sent, "received": self.received})
    }
}

/// The frames of a case, with their ids: the handshake, then each step.
struct Script {
    next_id: u64,
}

impl Script {
    fn frame(&mut self, step: &Step) -> Option<Value> {
        let mut message = step.send.clone()?;
        if !step.reuse_id {
            self.next_id += 1;
        }
        message
            .as_object_mut()
            .expect("a command is an object")
            .insert("id".to_owned(), json!(self.next_id));
        Some(message)
    }
}

fn answers(message: &Value, id: u64) -> bool {
    message["id"] == json!(id) && (message["type"] == "result" || message["type"] == "pong")
}

/// Plays a case against a real Home Assistant, in real time: after each answer it listens until
/// nothing more comes for a while.
async fn record_case<S: AsyncRead + AsyncWrite + Unpin>(
    mut wire: Wire<S>,
    token: &str,
    case: &Case,
) -> Vec<Played> {
    const QUIET: Duration = Duration::from_millis(700);
    const LONGEST: Duration = Duration::from_secs(20);
    async fn listen<S: AsyncRead + AsyncWrite + Unpin>(
        wire: &mut Wire<S>,
        id: Option<u64>,
    ) -> Vec<Value> {
        let mut received = Vec::new();
        let mut answered = id.is_none();
        let started = tokio::time::Instant::now();
        loop {
            let wait = if answered { QUIET } else { LONGEST };
            match timeout(wait, wire.next()).await {
                Ok(Some(message)) => {
                    if id.is_some_and(|id| answers(&message, id)) {
                        answered = true;
                    }
                    let closed = message.get("closed").is_some();
                    received.push(message);
                    if closed {
                        break;
                    }
                }
                Ok(None) | Err(_) => break,
            }
            assert!(started.elapsed() < LONGEST * 2, "no end to the messages");
        }
        received
    }

    let mut played = vec![Played {
        sent: None,
        received: listen(&mut wire, None).await,
    }];
    let auth = json!({"type": "auth", "access_token": token});
    wire.send(&auth).await;
    played.push(Played {
        sent: Some(json!({"type": "auth", "access_token": TOKEN_MARK})),
        received: listen(&mut wire, None).await,
    });
    if case.bad_token {
        return played;
    }
    let mut script = Script { next_id: 0 };
    for step in std::iter::once(&hello()).chain(&case.steps) {
        let frame = script.frame(step);
        if let Some(frame) = &frame {
            wire.send(frame).await;
        }
        let received = listen(&mut wire, frame.as_ref().map(|_| script.next_id)).await;
        played.push(Played {
            sent: frame,
            received,
        });
    }
    let _ = wire.ws.close(None).await;
    played
}

fn hello() -> Step {
    step(json!({"type": "supported_features", "features": {"coalesce_messages": 1}}))
}

/// Plays a case against the fake, with the recording as the guide for how much to wait for.
async fn play_case<S: AsyncRead + AsyncWrite + Unpin>(
    mut wire: Wire<S>,
    token: &str,
    case: &Case,
    recorded: &[Played],
) -> Vec<Played> {
    async fn take<S: AsyncRead + AsyncWrite + Unpin>(
        wire: &mut Wire<S>,
        count: usize,
    ) -> Vec<Value> {
        let mut received = Vec::new();
        while received.len() < count {
            match timeout(Duration::from_secs(10), wire.next()).await {
                Ok(Some(message)) => received.push(message),
                Ok(None) | Err(_) => return received,
            }
        }
        if let Ok(Some(more)) = timeout(Duration::from_secs(1), wire.next()).await {
            received.push(more);
        }
        received
    }
    let expected = |index: usize| {
        recorded
            .get(index)
            .map_or(0, |played| played.received.len())
    };

    let mut played = vec![Played {
        sent: None,
        received: take(&mut wire, expected(0)).await,
    }];
    wire.send(&json!({"type": "auth", "access_token": token}))
        .await;
    played.push(Played {
        sent: Some(json!({"type": "auth", "access_token": TOKEN_MARK})),
        received: take(&mut wire, expected(1)).await,
    });
    if case.bad_token {
        return played;
    }
    let mut script = Script { next_id: 0 };
    for step in std::iter::once(&hello()).chain(&case.steps) {
        let frame = script.frame(step);
        if let Some(frame) = &frame {
            wire.send(frame).await;
        }
        let received = take(&mut wire, expected(played.len())).await;
        played.push(Played {
            sent: frame,
            received,
        });
    }
    played
}

// ---------------------------------------------------------------------------------------
// The comparison.

fn path_matches(pattern: &str, path: &[String]) -> bool {
    let parts: Vec<&str> = pattern.split('/').skip(1).collect();
    parts.len() == path.len()
        && parts
            .iter()
            .zip(path)
            .all(|(part, segment)| *part == "*" || part == segment)
}

fn rule_for(rules: &[(&str, Rule)], path: &[String]) -> Rule {
    rules
        .iter()
        .rev()
        .find(|(pattern, _)| path_matches(pattern, path))
        .map_or(Rule::Shape, |(_, rule)| *rule)
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn compare(
    rules: &[(&str, Rule)],
    path: &mut Vec<String>,
    recorded: &Value,
    fake: &Value,
    out: &mut Vec<String>,
) {
    let rule = rule_for(rules, path);
    let at = format!("/{}", path.join("/"));
    match rule {
        Rule::Skip => {}
        Rule::Value => {
            if recorded != fake {
                out.push(format!("{at}: Home Assistant {recorded}, the fake {fake}"));
            }
        }
        Rule::Unordered => {
            let sorted = |value: &Value| {
                let mut items: Vec<String> = value
                    .as_array()
                    .map(|items| items.iter().map(Value::to_string).collect())
                    .unwrap_or_default();
                items.sort();
                items
            };
            if kind(recorded) != kind(fake) || sorted(recorded) != sorted(fake) {
                out.push(format!(
                    "{at}: Home Assistant {recorded}, the fake {fake} (in any order)"
                ));
            }
        }
        Rule::Type => {
            if kind(recorded) != kind(fake) {
                out.push(format!(
                    "{at}: Home Assistant a {}, the fake a {}",
                    kind(recorded),
                    kind(fake)
                ));
            }
        }
        Rule::Shape => match (recorded, fake) {
            (Value::Object(recorded), Value::Object(fake)) => {
                for key in recorded.keys() {
                    if !fake.contains_key(key) {
                        path.push(key.clone());
                        if rule_for(rules, path) != Rule::Skip {
                            out.push(format!("{at}: the fake has no `{key}`"));
                        }
                        path.pop();
                    }
                }
                for (key, value) in fake {
                    path.push(key.clone());
                    match recorded.get(key) {
                        Some(expected) => compare(rules, path, expected, value, out),
                        None if rule_for(rules, path) != Rule::Skip => {
                            out.push(format!("{at}: Home Assistant has no `{key}`"));
                        }
                        None => {}
                    }
                    path.pop();
                }
            }
            (Value::Array(recorded), Value::Array(fake)) => {
                if recorded.len() != fake.len() {
                    out.push(format!(
                        "{at}: Home Assistant {} items, the fake {}",
                        recorded.len(),
                        fake.len()
                    ));
                }
                for (index, (expected, value)) in recorded.iter().zip(fake).enumerate() {
                    path.push(index.to_string());
                    compare(rules, path, expected, value, out);
                    path.pop();
                }
            }
            _ if kind(recorded) != kind(fake) => out.push(format!(
                "{at}: Home Assistant a {} ({recorded}), the fake a {} ({fake})",
                kind(recorded),
                kind(fake)
            )),
            _ => {}
        },
    }
}

fn compare_case(case: &Case, recorded: &[Played], fake: &[Played]) -> Vec<String> {
    let mut steps: Vec<Option<&Step>> = vec![None, None];
    if !case.bad_token {
        steps.push(None);
        steps.extend(case.steps.iter().map(Some));
    }
    let mut out = Vec::new();
    if recorded.len() != steps.len() {
        out.push(format!(
            "the recording has {} steps, the case {}: record again",
            recorded.len(),
            steps.len()
        ));
        return out;
    }
    for (index, (step, (recorded, fake))) in steps.iter().zip(recorded.iter().zip(fake)).enumerate()
    {
        if step.is_some_and(|step| step.setup) {
            continue;
        }
        let mut rules: Vec<(&str, Rule)> = ALWAYS.to_vec();
        if let Some(step) = step {
            rules.extend(step.rules.iter().copied());
        }
        let mut problems = Vec::new();
        if recorded.received.len() != fake.received.len() {
            problems.push(format!(
                "Home Assistant sent {} messages, the fake {}",
                recorded.received.len(),
                fake.received.len()
            ));
        }
        for (expected, actual) in recorded.received.iter().zip(&fake.received) {
            compare(&rules, &mut Vec::new(), expected, actual, &mut problems);
        }
        if !problems.is_empty() {
            let mut text = format!("step {index}");
            if let Some(sent) = &recorded.sent {
                let _ = write!(text, " ({sent})");
            }
            let _ = write!(
                text,
                ":\n      Home Assistant: {}\n      the fake:       {}",
                Value::Array(recorded.received.clone()),
                Value::Array(fake.received.clone())
            );
            for problem in problems {
                let _ = write!(text, "\n      - {problem}");
            }
            out.push(text);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------
// The recordings on disk.

fn fixture_dir() -> PathBuf {
    std::env::var_os("CRABODE_CONFORMANCE_DIR").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/conformance"),
        PathBuf::from,
    )
}

struct Recording {
    file: String,
    ha_version: String,
    cases: Map<String, Value>,
}

fn recordings() -> Vec<Recording> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(fixture_dir()).expect("the fixture folder") {
        let path = entry.expect("a fixture").path();
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        if !(file.starts_with("home-assistant-")
            && path
                .extension()
                .is_some_and(|extension| extension == "json"))
        {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("the fixture");
        let mut json: Value = serde_json::from_str(&text).expect("the fixture is JSON");
        found.push(Recording {
            file,
            ha_version: json["home_assistant"]
                .as_str()
                .expect("a version")
                .to_owned(),
            cases: json["cases"]
                .as_object_mut()
                .map(std::mem::take)
                .expect("cases"),
        });
    }
    found.sort_by(|a, b| a.file.cmp(&b.file));
    found
}

fn played_of(recorded: &Value) -> Vec<Played> {
    recorded
        .as_array()
        .expect("steps")
        .iter()
        .map(|step| Played {
            sent: step.get("sent").filter(|sent| !sent.is_null()).cloned(),
            received: step["received"].as_array().cloned().unwrap_or_default(),
        })
        .collect()
}

fn is_ulid(text: &str) -> bool {
    text.len() == 26
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase())
}

fn is_hex_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 20
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[10] == b'T'
}

/// Replaces what is particular to one instance and one moment: ids, times, the token and the
/// address.
fn scrub(value: &mut Value, key: Option<&str>, token: &str, address: &str) {
    match value {
        Value::String(text) => {
            if !token.is_empty() && text.contains(token) {
                *text = text.replace(token, TOKEN_MARK);
            }
            if text.contains(address) {
                *text = text.replace(address, "127.0.0.1:8123");
            }
            if is_ulid(text) {
                "01ARZ3NDEKTSV4RRFFQ69G5FAV".clone_into(text);
            } else if is_hex_id(text) {
                "0123456789abcdef0123456789abcdef".clone_into(text);
            } else if is_time(text) {
                "2026-01-01T00:00:00+00:00".clone_into(text);
            }
        }
        Value::Number(_) if matches!(key, Some("lc" | "lu" | "lr")) => {
            *value = json!(1_767_225_600.0);
        }
        Value::Array(items) => {
            for item in items {
                scrub(item, None, token, address);
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                scrub(item, Some(key), token, address);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------
// The fake, set up like the throwaway instance.

fn release(version: &str) -> String {
    version.splitn(3, '.').take(2).collect::<Vec<_>>().join(".")
}

fn fake_like_the_throwaway(version: &str) -> FakeHa {
    let fake = FakeHa::new();
    fake.set_ha_version(version);
    fake.set_token(FAKE_TOKEN);
    fake.set_state(
        FLAG,
        "off",
        json!({"editable": false, "friendly_name": "Test flag"}),
    );
    for service in ["turn_on", "turn_off", "toggle", "reload"] {
        fake.add_service("input_boolean", service);
    }
    fake.refuse_unknown_services();
    fake.on_call(|call, home| {
        if call.domain == "input_boolean" {
            for entity in call.entity_ids() {
                let now = home.state(entity).map(|state| state.state);
                let next = match call.service.as_str() {
                    "turn_on" => "on",
                    "turn_off" => "off",
                    _ if now.as_deref() == Some("on") => "off",
                    _ => "on",
                };
                home.update_state(entity, next);
            }
        }
        CallReply::Done
    });
    fake
}

// ---------------------------------------------------------------------------------------
// The tests.

#[tokio::test(start_paused = true)]
async fn the_fake_answers_as_every_recorded_home_assistant() {
    let recordings = recordings();
    assert!(
        !recordings.is_empty(),
        "no recordings in {}",
        fixture_dir().display()
    );
    let mut report = String::new();
    for recording in &recordings {
        for case in cases() {
            let Some(recorded) = recording.cases.get(case.name) else {
                let _ = writeln!(
                    report,
                    "{} has no recording of {}: record again",
                    recording.file, case.name
                );
                continue;
            };
            let recorded = played_of(recorded);
            let fake = fake_like_the_throwaway(&recording.ha_version);
            let wire = Wire::open(fake.open_stream(), "ws://fake/api/websocket").await;
            let token = if case.bad_token { "wrong" } else { FAKE_TOKEN };
            let played = play_case(wire, token, &case, &recorded).await;
            for problem in compare_case(&case, &recorded, &played) {
                let _ = writeln!(
                    report,
                    "{} ({}), {}: {problem}",
                    recording.file, recording.ha_version, case.name
                );
            }
        }
    }
    assert!(
        report.is_empty(),
        "the fake differs from Home Assistant:\n{report}"
    );
}

#[test]
fn every_recording_is_of_the_cases_here() {
    let names: Vec<&str> = cases().iter().map(|case| case.name).collect();
    for recording in recordings() {
        for name in recording.cases.keys() {
            assert!(
                names.contains(&name.as_str()),
                "{} records {name}, which is no case any more: record again",
                recording.file
            );
        }
    }
}

#[test]
fn the_comparison_finds_what_differs() {
    let rules: Vec<(&str, Rule)> = ALWAYS
        .iter()
        .copied()
        .chain([("/result/n", Rule::Value), ("/result/x", Rule::Skip)])
        .collect();
    let recorded =
        json!({"id": 3, "type": "result", "result": {"n": 1, "s": "a", "x": 1, "l": [1]}});
    let same = json!({"id": 3, "type": "result", "result": {"n": 1, "s": "b", "l": [2]}});
    let mut out = Vec::new();
    compare(&rules, &mut Vec::new(), &recorded, &same, &mut out);
    assert!(out.is_empty(), "{out:?}");

    let other = json!({"id": 4, "type": "result", "result": {"n": 2, "s": 1, "l": [], "y": 0}});
    compare(&rules, &mut Vec::new(), &recorded, &other, &mut out);
    assert_eq!(out.len(), 5, "{out:#?}");
}

#[test]
fn a_recording_keeps_nothing_of_the_instance() {
    let mut value = json!({
        "context": {"id": "01KCZ5Q3D3W7G8Y9ZZX4M3B2A1", "user_id": "9f86d081884c7d659a2feaa0c55ad015"},
        "lc": 1_797_000_123.456,
        "time_fired": "2026-12-18T10:11:12.345678+00:00",
        "message": "token secret-token at http://127.0.0.1:28123/",
    });
    scrub(&mut value, None, "secret-token", "127.0.0.1:28123");
    assert_eq!(
        value,
        json!({
            "context": {"id": "01ARZ3NDEKTSV4RRFFQ69G5FAV", "user_id": "0123456789abcdef0123456789abcdef"},
            "lc": 1_767_225_600.0,
            "time_fired": "2026-01-01T00:00:00+00:00",
            "message": "token <token> at http://127.0.0.1:8123/",
        })
    );
}

/// Records every case against the Home Assistant named by `CRABODE_TEST_HA_URL` into
/// `home-assistant-<release>.json`.
#[tokio::test]
#[ignore = "needs a throwaway Home Assistant, see the module documentation"]
async fn record() {
    let Ok(url) = std::env::var("CRABODE_TEST_HA_URL") else {
        return;
    };
    assert!(
        url.starts_with("http://127.0.0.1:") && !url.contains(":8123"),
        "refusing to use {url}: only a throwaway Home Assistant on 127.0.0.1, never port 8123"
    );
    let address = url.trim_start_matches("http://").trim_end_matches('/');
    let token_file =
        std::env::var("CRABODE_TEST_HA_TOKEN_FILE").expect("CRABODE_TEST_HA_TOKEN_FILE");
    let token = std::fs::read_to_string(token_file)
        .expect("the token file")
        .trim()
        .to_owned();
    let ws_url = format!("ws://{address}/api/websocket");

    let mut version = String::new();
    let mut recorded = Map::new();
    for case in cases() {
        let stream = tokio::net::TcpStream::connect(address)
            .await
            .expect("connecting");
        let wire = Wire::open(stream, &ws_url).await;
        let presented = if case.bad_token { "wrong" } else { &token };
        let played = record_case(wire, presented, &case).await;
        if version.is_empty() {
            version = played[0].received[0]["ha_version"]
                .as_str()
                .expect("the version in auth_required")
                .to_owned();
        }
        let mut steps = Value::Array(played.iter().map(Played::to_json).collect());
        scrub(&mut steps, None, &token, address);
        recorded.insert(case.name.to_owned(), steps);
    }
    let file = fixture_dir().join(format!("home-assistant-{}.json", release(&version)));
    let text = serde_json::to_string_pretty(&json!({
        "home_assistant": version,
        "cases": recorded,
    }))
    .unwrap();
    std::fs::create_dir_all(fixture_dir()).expect("the fixture folder");
    std::fs::write(&file, text + "\n").expect("writing the recording");
    eprintln!("recorded {}", file.display());
}
