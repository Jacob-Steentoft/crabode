//! `FakeHa` itself, through the real client and the real state cache, on the paused clock.
//! Every entity and value is made up.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::float_cmp
)]

use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;

use crabode_client::{
    CallError, Client, ClientOptions, CloseReason, ConnectError, ErrorCode, Refusal,
};
use crabode_runtime::entity::{BinarySensor, EntityId, Light, Sensor, Switch};
use crabode_runtime::live::FeedEnd;
use crabode_runtime::runtime::Connector;
use crabode_runtime::testing::{CallReply, FakeHa, RecordedCall};
use crabode_runtime::{LiveStates, RawState};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

const PORCH: Light = Light::new("light.porch");
const ATTIC: Light = Light::new("light.attic");
const STUDIO_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.studio_temperature");
const CELLAR_PUMP: Switch = Switch::new("switch.cellar_pump");
const GARDEN_GATE: BinarySensor = BinarySensor::new("binary_sensor.garden_gate");

/// The time a test gets, on the paused clock: a test that hangs gets here at once.
const LIMIT: Duration = Duration::from_secs(3600);

/// Runs a test with a time limit, so that a regression fails instead of hanging.
async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, test)
        .await
        .expect("the test did not finish in time")
}

/// Everything the cache of a client holds.
fn cached(states: &LiveStates) -> BTreeMap<EntityId, RawState> {
    states.read(|cache| {
        cache
            .iter()
            .map(|(entity, state)| (entity, (**state).clone()))
            .collect()
    })
}

fn call_service(domain: &str, service: &str) -> Value {
    json!({"domain": domain, "service": service})
}

/// A raw WebSocket connection to the fake, authenticated: for looking at frames.
struct Raw {
    ws: WebSocketStream<tokio::io::DuplexStream>,
}

impl Raw {
    async fn connect(fake: &FakeHa) -> Self {
        let (ws, _response) =
            tokio_tungstenite::client_async("ws://localhost/api/websocket", fake.open_stream())
                .await
                .expect("the WebSocket handshake");
        let mut raw = Self { ws };
        assert_eq!(raw.frame().await["type"], "auth_required");
        raw.send(json!({"type": "auth", "access_token": "fake-token"}))
            .await;
        assert_eq!(raw.frame().await["type"], "auth_ok");
        raw
    }

    async fn send(&mut self, message: Value) {
        self.send_text(&message.to_string()).await;
    }

    async fn send_text(&mut self, text: &str) {
        self.ws
            .send(Message::text(text))
            .await
            .expect("sending to the fake");
    }

    /// The next frame as JSON.
    async fn frame(&mut self) -> Value {
        loop {
            let frame = self.ws.next().await.expect("the fake hung up");
            if let Message::Text(text) = frame.expect("reading from the fake") {
                return serde_json::from_str(text.as_str()).expect("JSON from the fake");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_client_connects_and_reads_the_states_that_were_set() {
    within(async {
        let fake = FakeHa::new();
        fake.set_state(PORCH, "on", json!({"brightness": 128}));
        fake.set_state(
            STUDIO_TEMPERATURE,
            "21.5",
            json!({"unit_of_measurement": "°C"}),
        );

        let client = fake.connect().await.expect("connecting");
        assert_eq!(client.ha_version(), "2026.12.0");
        assert_eq!(fake.connections(), 1);
        assert_eq!(fake.connection_attempts(), 1);

        let states = LiveStates::start(&client).await.expect("the snapshot");
        assert_eq!(
            states
                .get(PORCH)
                .value()
                .and_then(crabode_runtime::state::LightState::brightness),
            Some(128)
        );
        assert!(
            states
                .get(STUDIO_TEMPERATURE)
                .is_and(|studio| *studio.value() == 21.5)
        );
        assert_eq!(cached(&states), fake.states());

        // A change, an addition and a removal arrive.
        fake.update_state(PORCH, "off");
        fake.set_state(ATTIC, "on", Value::Null);
        fake.remove(STUDIO_TEMPERATURE);
        fake.settle().await;
        assert!(
            states
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off)
        );
        // `update_state` keeps the attributes.
        assert_eq!(
            fake.state(PORCH).expect("the porch light").attributes["brightness"],
            128
        );
        assert!(
            states
                .get(ATTIC)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        assert!(states.get(STUDIO_TEMPERATURE).is_missing());
        assert_eq!(cached(&states), fake.states());
        assert!(!states.is_stale());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn times_follow_the_paused_clock_and_a_repeated_state_changes_nothing() {
    within(async {
        let fake = FakeHa::new();
        fake.set_state(PORCH, "on", json!({"brightness": 10}));
        let first = fake.state(PORCH).expect("the porch light");
        assert_eq!(first.last_changed, first.last_updated);
        assert!(first.context.id.is_some());

        // The same state again, later: Home Assistant reports nothing, and neither does
        // the fake.
        tokio::time::sleep(Duration::from_secs(5)).await;
        fake.set_state(PORCH, "on", json!({"brightness": 10}));
        assert_eq!(fake.state(PORCH).expect("the porch light"), first);

        // Only an attribute: updated, not changed, and a new context.
        tokio::time::sleep(Duration::from_secs(5)).await;
        fake.set_state(PORCH, "on", json!({"brightness": 20}));
        let second = fake.state(PORCH).expect("the porch light");
        assert_eq!(second.last_changed, first.last_changed);
        assert_eq!(
            second.last_updated.duration_since(first.last_updated),
            jiff::SignedDuration::from_secs(10)
        );
        assert_ne!(second.context.id, first.context.id);

        // The state string: both times move.
        tokio::time::sleep(Duration::from_secs(1)).await;
        fake.update_state(PORCH, "off");
        let third = fake.state(PORCH).expect("the porch light");
        assert_eq!(third.last_changed, third.last_updated);
        assert_eq!(
            third.last_changed.duration_since(first.last_changed),
            jiff::SignedDuration::from_secs(11)
        );
    })
    .await;
}

/// A small deterministic generator of pseudo-random numbers (xorshift): the tests need
/// variety, not quality, and no dependency.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: usize) -> usize {
        usize::try_from(self.next() % limit as u64).expect("a small number")
    }

    fn pick<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())].clone()
    }
}

const ENTITIES: [EntityId; 5] = [
    PORCH.id(),
    ATTIC.id(),
    STUDIO_TEMPERATURE.id(),
    CELLAR_PUMP.id(),
    GARDEN_GATE.id(),
];

fn random_attributes(random: &mut Random) -> Value {
    let values = [
        json!(1),
        json!(2.5),
        json!("text"),
        json!(null),
        json!(true),
        json!([1, 2]),
        json!({"nested": {"deep": 1}}),
    ];
    let mut attributes = serde_json::Map::new();
    for key in ["brightness", "friendly_name", "mode", "restored", "note"] {
        if random.below(3) == 0 {
            attributes.insert(key.to_owned(), random.pick(&values));
        }
    }
    Value::Object(attributes)
}

/// One random change through a `Batch`.
fn random_change(random: &mut Random, home: &mut crabode_runtime::testing::Batch<'_>) {
    let entity = random.pick(&ENTITIES);
    let state = random.pick(&["on", "off", "unavailable", "unknown", "17.5"]);
    match random.below(10) {
        0..=4 => {
            home.set_state(entity, state, random_attributes(random));
        }
        5 | 6 => {
            home.update_state(entity, state);
        }
        7 => {
            home.remove(entity);
        }
        8 => {
            home.mark_restored(entity);
        }
        _ => {
            home.load(entity);
        }
    }
}

/// The property: whatever is done to the fake, in whatever order, the real cache of a
/// client that follows along holds exactly the states the fake holds, down to the times
/// and the contexts. Checked after every step, so a failure names the step.
async fn the_cache_follows(seed: u64) {
    let mut random = Random(seed);
    let fake = FakeHa::new();
    // A service that changes a state, so that states with the context of a call (an
    // object with a user id, not a bare id) are part of it.
    fake.on_call(|call, home| {
        for entity in call.entity_ids() {
            let state = call.service_data["state"].as_str().unwrap_or("on");
            home.update_state(entity, state);
        }
        CallReply::Done
    });
    for _ in 0..3 {
        fake.batch(|home| random_change(&mut random, home));
    }

    let client = fake.connect().await.expect("connecting");
    let early = LiveStates::start(&client).await.expect("the snapshot");
    let mut late: Option<LiveStates> = None;

    for step in 0..300 {
        match random.below(12) {
            0..=6 => fake.batch(|home| random_change(&mut random, home)),
            // Several changes in one frame, often to the same entity.
            7 | 8 => fake.batch(|home| {
                for _ in 0..=random.below(4) {
                    random_change(&mut random, home);
                }
            }),
            9 => {
                let entity = random.pick(&ENTITIES);
                let fields = json!({
                    "domain": "test",
                    "service": "set",
                    "service_data": {"state": random.pick(&["on", "off"])},
                    "target": {"entity_id": entity.as_str()},
                });
                client.call("call_service", fields).await.expect("the call");
            }
            _ => {
                let millis = [0, 1, 250, 5_000][random.below(4)];
                tokio::time::sleep(Duration::from_millis(millis)).await;
            }
        }
        if step == 150 {
            // A second subscription starts from a snapshot of the middle.
            late = Some(LiveStates::start(&client).await.expect("the snapshot"));
        }
        fake.settle().await;
        let expected = fake.states();
        assert_eq!(cached(&early), expected, "seed {seed}, step {step}");
        if let Some(late) = &late {
            assert_eq!(cached(late), expected, "seed {seed}, step {step} (late)");
        }
    }
    assert_eq!(early.skipped_changes(), 0);
    assert_eq!(early.end_reason(), None);
    // Something happened at all.
    assert_ne!(fake.take_calls(), [] as [RecordedCall; 0]);
}

#[tokio::test(start_paused = true)]
async fn the_real_cache_arrives_at_exactly_the_states_of_the_fake() {
    within(async {
        for seed in [1, 2, 3, 0x5eed, 0xdead_beef, 987_654_321, u64::MAX] {
            the_cache_follows(seed).await;
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_batch_is_one_frame_and_a_pulse_is_two_changes() {
    within(async {
        let fake = FakeHa::new();
        fake.update_state(GARDEN_GATE, "off");

        // What a client that asked for coalesced messages gets: one frame.
        let mut raw = Raw::connect(&fake).await;
        raw.send(
            json!({"id": 1, "type": "supported_features", "features": {"coalesce_messages": 1}}),
        )
        .await;
        assert_eq!(raw.frame().await["success"], true);
        raw.send(json!({"id": 2, "type": "subscribe_entities"}))
            .await;
        // The result and the snapshot come together.
        let frame = raw.frame().await;
        let together = frame.as_array().expect("one frame with two messages");
        assert_eq!(together.len(), 2);
        assert_eq!(
            together[0],
            json!({"id": 2, "type": "result", "success": true, "result": null})
        );
        assert_eq!(
            together[1]["event"]["a"]["binary_sensor.garden_gate"]["s"],
            "off"
        );

        // And what the real client makes of it.
        let client = fake.connect().await.expect("connecting");
        let states = LiveStates::start(&client).await.expect("the snapshot");
        let mut watch = states.watch([GARDEN_GATE.id()]);

        fake.batch(|home| {
            home.update_state(GARDEN_GATE, "on");
            home.update_state(GARDEN_GATE, "off");
        });
        let frame = raw.frame().await;
        let pulse = frame.as_array().expect("one frame with two messages");
        assert_eq!(pulse.len(), 2);
        assert_eq!(
            pulse[0]["event"]["c"]["binary_sensor.garden_gate"]["+"]["s"],
            "on"
        );
        assert_eq!(
            pulse[1]["event"]["c"]["binary_sensor.garden_gate"]["+"]["s"],
            "off"
        );

        // The watch sees both steps, each with a consistent view, while the cache is
        // already at the end.
        let on = watch
            .next()
            .await
            .expect("the first change")
            .expect("not lagged");
        assert_eq!(on.new.as_ref().expect("a state").state, "on");
        assert!(
            watch
                .get(GARDEN_GATE)
                .is_and(crabode_runtime::state::OnOffState::is_on)
        );
        assert!(
            states
                .get(GARDEN_GATE)
                .is_and(crabode_runtime::state::OnOffState::is_off)
        );
        let off = watch
            .next()
            .await
            .expect("the second change")
            .expect("not lagged");
        assert_eq!(off.new.expect("a state").state, "off");

        // A single change is a single message, not an array of one.
        fake.update_state(GARDEN_GATE, "on");
        assert!(raw.frame().await.is_object());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_client_that_did_not_ask_for_coalescing_gets_one_message_per_frame() {
    within(async {
        let fake = FakeHa::new();
        fake.update_state(GARDEN_GATE, "off");
        let mut raw = Raw::connect(&fake).await;
        raw.send(json!({"id": 1, "type": "subscribe_entities"}))
            .await;
        assert_eq!(raw.frame().await["type"], "result");
        assert_eq!(raw.frame().await["type"], "event");
        fake.batch(|home| {
            home.update_state(GARDEN_GATE, "on");
            home.update_state(GARDEN_GATE, "off");
        });
        assert_eq!(
            raw.frame().await["event"]["c"]["binary_sensor.garden_gate"]["+"]["s"],
            "on"
        );
        assert_eq!(
            raw.frame().await["event"]["c"]["binary_sensor.garden_gate"]["+"]["s"],
            "off"
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_diff_frames_have_the_form_home_assistant_sends() {
    within(async {
        let fake = FakeHa::new();
        fake.set_state(
            PORCH,
            "off",
            json!({"friendly_name": "Porch", "effect": "none"}),
        );
        let mut raw = Raw::connect(&fake).await;
        raw.send(json!({"id": 1, "type": "subscribe_entities"}))
            .await;
        assert_eq!(raw.frame().await["success"], true);
        let snapshot = raw.frame().await;
        let porch = &snapshot["event"]["a"]["light.porch"];
        assert_eq!(porch["s"], "off");
        assert_eq!(
            porch["a"],
            json!({"friendly_name": "Porch", "effect": "none"})
        );
        // The context is the bare id, and `lu` is left out when it equals `lc`.
        assert!(porch["c"].is_string());
        assert!(porch["lc"].is_f64());
        assert!(porch.get("lu").is_none());

        // The state string changes, an attribute is added, one changes, one goes.
        tokio::time::sleep(Duration::from_secs(3)).await;
        fake.set_state(
            PORCH,
            "on",
            json!({"friendly_name": "Porch light", "brightness": 255}),
        );
        let change = raw.frame().await;
        let diff = &change["event"]["c"]["light.porch"];
        assert_eq!(diff["+"]["s"], "on");
        assert_eq!(
            diff["+"]["a"],
            json!({"friendly_name": "Porch light", "brightness": 255})
        );
        assert_eq!(diff["-"], json!({"a": ["effect"]}));
        assert!(diff["+"]["c"].is_string());
        assert_eq!(
            diff["+"]["lc"].as_f64().expect("a time") - porch["lc"].as_f64().expect("a time"),
            3.0
        );
        assert!(diff["+"].get("lu").is_none());

        // Only an attribute: `lu`, no `s`, no `lc`, no `-`.
        tokio::time::sleep(Duration::from_secs(1)).await;
        fake.set_state(
            PORCH,
            "on",
            json!({"friendly_name": "Porch light", "brightness": 100}),
        );
        let change = raw.frame().await;
        let diff = &change["event"]["c"]["light.porch"];
        assert_eq!(diff["+"]["a"], json!({"brightness": 100}));
        assert!(diff["+"]["lu"].is_f64());
        assert!(diff["+"].get("s").is_none());
        assert!(diff["+"].get("lc").is_none());
        assert!(diff.get("-").is_none());

        // An added entity, and a removed one.
        fake.set_state(ATTIC, "on", json!({}));
        assert_eq!(raw.frame().await["event"]["a"]["light.attic"]["s"], "on");
        fake.remove(ATTIC);
        assert_eq!(raw.frame().await["event"], json!({"r": ["light.attic"]}));
        // Removing what is not there says nothing: the next frame is the answer to this.
        fake.remove(ATTIC);
        raw.send(json!({"id": 2, "type": "get_config"})).await;
        assert_eq!(raw.frame().await["id"], 2);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_subscription_to_some_entities_hears_only_of_them() {
    within(async {
        let fake = FakeHa::new();
        fake.update_state(PORCH, "off");
        fake.update_state(ATTIC, "off");
        let mut raw = Raw::connect(&fake).await;
        raw.send(json!({"id": 1, "type": "subscribe_entities", "entity_ids": ["light.attic"]}))
            .await;
        assert_eq!(raw.frame().await["success"], true);
        let snapshot = raw.frame().await;
        assert_eq!(
            snapshot["event"]["a"].as_object().expect("an object").len(),
            1
        );
        fake.update_state(PORCH, "on");
        fake.update_state(ATTIC, "on");
        assert!(raw.frame().await["event"]["c"].get("light.attic").is_some());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_wrong_token_is_rejected() {
    within(async {
        let fake = FakeHa::new();
        let rejected = fake.connector().with_token("not the token").connect().await;
        match rejected {
            Err(ConnectError::AuthInvalid { message }) => {
                assert_eq!(message, "Invalid access token or password");
            }
            other => panic!("expected a rejected token, got {other:?}"),
        }
        assert_eq!(fake.rejected_logins(), 1);
        assert_eq!(fake.connection_attempts(), 1);
        fake.settle().await;
        assert_eq!(fake.connections(), 0);

        // The token can be changed; a connector keeps the one it was made with.
        let old = fake.connector();
        fake.set_token("another token");
        assert!(matches!(
            old.connect().await,
            Err(ConnectError::AuthInvalid { .. })
        ));
        fake.connector().connect().await.expect("the new token");
        fake.connect().await.expect("the new token");
        assert_eq!(fake.rejected_logins(), 2);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn pings_are_answered_so_an_idle_connection_stays_open() {
    within(async {
        let fake = FakeHa::new();
        let client = fake.connect().await.expect("connecting");
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert_eq!(client.close_reason(), None);
        // One every 30 seconds.
        assert!(fake.received("ping") >= 19, "{}", fake.received("ping"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_fake_that_stops_answering_runs_into_the_heartbeat() {
    within(async {
        let fake = FakeHa::new();
        let client = fake.connect().await.expect("connecting");
        let started = Instant::now();
        fake.stop_answering();
        // A call gets no answer, and fails when the heartbeat gives up: the ping after
        // 30 seconds, and 10 more for the pong.
        let call = client.call("get_config", Value::Null).await;
        assert_eq!(call, Err(CallError::OutcomeUnknown));
        assert_eq!(client.closed().await, CloseReason::HeartbeatTimeout);
        assert_eq!(started.elapsed(), Duration::from_secs(40));

        // A new connection gets no answer either.
        let connecting = tokio::time::timeout(Duration::from_secs(120), fake.connect()).await;
        assert!(
            connecting.is_err(),
            "connected to a fake that does not answer"
        );

        // With a client that has no heartbeat, the call is answered after all.
        let patient = ClientOptions::default().with_ping_interval(None);
        let connecting = tokio::spawn({
            let connector = fake.connector().with_options(patient);
            async move { connector.connect().await }
        });
        tokio::time::sleep(Duration::from_secs(300)).await;
        assert!(!connecting.is_finished());
        fake.resume_answering();
        let client = connecting.await.expect("the task").expect("connecting");
        assert_eq!(
            client
                .call("get_config", Value::Null)
                .await
                .expect("the config")["state"],
            "RUNNING"
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn get_config_says_how_far_home_assistant_is() {
    within(async {
        let fake = FakeHa::new();
        fake.set_time_zone("Pacific/Auckland");
        let client = fake.connect().await.expect("connecting");
        let config = client
            .call("get_config", Value::Null)
            .await
            .expect("the config");
        assert_eq!(config["state"], "RUNNING");
        assert_eq!(config["time_zone"], "Pacific/Auckland");
        assert_eq!(config["version"], "2026.12.0");

        fake.set_core_state("STOPPING");
        let config = client
            .call("get_config", Value::Null)
            .await
            .expect("the config");
        assert_eq!(config["state"], "STOPPING");
        assert_eq!(fake.received("get_config"), 2);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn events_reach_those_who_subscribed_to_them() {
    within(async {
        let fake = FakeHa::new();
        let client = fake.connect().await.expect("connecting");
        let mut started = client
            .subscribe(
                "subscribe_events",
                json!({"event_type": "homeassistant_started"}),
            )
            .await
            .expect("subscribing");
        let mut everything = client
            .subscribe("subscribe_events", Value::Null)
            .await
            .expect("subscribing");

        fake.fire_event("porch_doorbell", json!({"times": 2}));
        let event = everything
            .next()
            .await
            .expect("an event")
            .expect("not lagged");
        assert_eq!(event["event_type"], "porch_doorbell");
        assert_eq!(event["data"], json!({"times": 2}));
        assert!(event["time_fired"].is_string());
        assert!(event["context"]["id"].is_string());

        fake.fire_event("homeassistant_started", json!({}));
        assert_eq!(
            started.next().await.expect("an event").expect("not lagged")["event_type"],
            "homeassistant_started"
        );
        assert_eq!(
            everything
                .next()
                .await
                .expect("an event")
                .expect("not lagged")["event_type"],
            "homeassistant_started"
        );

        // Dropping the subscription unsubscribes; the other one goes on.
        drop(started);
        fake.settle().await;
        assert_eq!(fake.received("unsubscribe_events"), 1);
        fake.fire_event("homeassistant_started", json!({}));
        assert!(everything.next().await.is_some());

        // Unsubscribing from what is not there is an error, not a hang.
        let unknown = client
            .call("unsubscribe_events", json!({"subscription": 999}))
            .await;
        assert!(matches!(unknown, Err(CallError::Refused(refusal)) if refusal.code == "not_found"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn service_calls_are_recorded_as_they_were_sent() {
    within(async {
        let fake = FakeHa::new();
        let client = fake.connect().await.expect("connecting");
        assert_eq!(fake.calls(), [] as [RecordedCall; 0]);

        let fields = json!({
            "domain": "light",
            "service": "turn_on",
            "service_data": {"brightness_pct": 50, "transition": 0.5},
            "target": {"entity_id": ["light.porch", "light.attic"], "area_id": ["cellar"]},
        });
        let result = client.call("call_service", fields).await.expect("the call");
        // Like Home Assistant: the context of the call, and no response that was not
        // asked for.
        let context_id = result["context"]["id"].as_str().expect("a context id");
        assert_eq!(context_id.len(), 26);
        assert!(result["context"]["user_id"].is_string());
        assert!(result.get("response").is_none());

        let calls = fake.calls();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert!(call.is("light", "turn_on"));
        assert_eq!(call.domain, "light");
        assert_eq!(call.service, "turn_on");
        assert_eq!(
            call.service_data,
            json!({"brightness_pct": 50, "transition": 0.5})
        );
        assert_eq!(
            call.target,
            json!({"entity_id": ["light.porch", "light.attic"], "area_id": ["cellar"]})
        );
        assert!(!call.return_response);
        assert_eq!(call.context_id, context_id);
        assert_eq!(call.entity_ids(), [PORCH.id(), ATTIC.id()]);

        // A call with nothing but its name, and one that asks for the response.
        client
            .call("call_service", call_service("script", "water_the_garden"))
            .await
            .expect("the call");
        let mut fields = call_service("weather", "get_forecasts");
        fields["return_response"] = json!(true);
        fields["service_data"] = json!({"entity_id": "weather.garden", "type": "daily"});
        fake.respond_to_next_call(json!({"weather.garden": {"forecast": []}}));
        let result = client
            .call("call_service", fields.clone())
            .await
            .expect("the call");
        assert_eq!(
            result["response"],
            json!({"weather.garden": {"forecast": []}})
        );

        // Without a response to give, a call that asks for one is refused, as by Home Assistant.
        let refused = client.call("call_service", fields).await;
        let Err(CallError::Refused(refusal)) = refused else {
            panic!("refused: {refused:?}");
        };
        assert_eq!(refusal.code, ErrorCode::ServiceValidationError);
        assert_eq!(
            refusal.translation.expect("a translation").key,
            "service_does_not_support_response"
        );

        // `calls` looks, `take_calls` takes.
        assert_eq!(fake.calls().len(), 4);
        let taken = fake.take_calls();
        assert_eq!(taken.len(), 4);
        assert!(taken[1].is("script", "water_the_garden"));
        assert_eq!(taken[1].service_data, Value::Null);
        assert_eq!(taken[1].target, Value::Null);
        assert_eq!(taken[1].entity_ids(), [] as [EntityId; 0]);
        assert!(taken[2].return_response);
        assert_eq!(taken[2].entity_ids(), [EntityId::new("weather.garden")]);
        assert_eq!(fake.calls(), [] as [RecordedCall; 0]);
        // Every call has a context of its own.
        assert_ne!(taken[0].context_id, taken[1].context_id);

        // A call without a service is refused, not recorded.
        let nameless = client
            .call("call_service", json!({"domain": "light"}))
            .await;
        assert!(
            matches!(nameless, Err(CallError::Refused(refusal)) if refusal.code == "invalid_format")
        );
        assert_eq!(fake.calls(), [] as [RecordedCall; 0]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_answer_to_a_call_can_be_scripted() {
    within(async {
        let fake = FakeHa::new();
        let client = fake.connect().await.expect("connecting");

        fake.refuse_next_call("service_validation_error", "The porch light is not for you");
        fake.respond_to_next_call(json!({"forecast": [{"temperature": 4.5}]}));

        let refused = client
            .call("call_service", call_service("light", "turn_on"))
            .await;
        assert_eq!(
            refused,
            Err(CallError::Refused(Refusal::new(
                "service_validation_error",
                "The porch light is not for you"
            )))
        );

        let mut fields = call_service("weather", "get_forecasts");
        fields["return_response"] = json!(true);
        let answered = client.call("call_service", fields).await.expect("the call");
        assert_eq!(
            answered["response"],
            json!({"forecast": [{"temperature": 4.5}]})
        );

        // A response that was not asked for is not sent, as with Home Assistant.
        fake.respond_to_next_call(json!({"ignored": true}));
        let unasked = client
            .call("call_service", call_service("weather", "get_forecasts"))
            .await
            .expect("the call");
        assert!(unasked.get("response").is_none());

        // After the script, calls succeed again. All of them were recorded.
        client
            .call("call_service", call_service("light", "turn_on"))
            .await
            .expect("the call");
        assert_eq!(fake.calls().len(), 4);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_handler_lets_a_call_change_states_with_the_context_of_the_call() {
    within(async {
        let fake = FakeHa::new();
        fake.set_state(PORCH, "off", json!({"friendly_name": "Porch"}));
        fake.on_call(|call, home| {
            if call.is("light", "turn_on") {
                for light in call.entity_ids() {
                    home.update_state(light, "on");
                }
                CallReply::Done
            } else if call.is("light", "toggle") {
                for light in call.entity_ids() {
                    let on = home.state(light).is_some_and(|light| light.state == "on");
                    home.update_state(light, if on { "off" } else { "on" });
                }
                CallReply::Response(json!({"toggled": true}))
            } else {
                CallReply::refused("service_not_found", "Service not found.")
            }
        });
        let client = fake.connect().await.expect("connecting");
        let states = LiveStates::start(&client).await.expect("the snapshot");
        let mut changes = states.changes();
        let before = fake.state(PORCH).expect("the porch light");

        let mut fields = call_service("light", "turn_on");
        fields["target"] = json!({"entity_id": "light.porch"});
        let result = client.call("call_service", fields).await.expect("the call");
        let context_id = result["context"]["id"].as_str().expect("a context id");

        // The change is in the cache when the call returns: it came first, in the same
        // frame. It carries the context of the call, so the caller knows it as its own.
        let porch = states.get_raw(PORCH.id()).expect("the porch light");
        assert_eq!(porch.state, "on");
        assert_eq!(porch.context.id.as_deref(), Some(context_id));
        assert!(porch.context.user_id.is_some());
        assert_ne!(porch.context.id, before.context.id);
        assert_eq!(porch.friendly_name(), Some("Porch"));
        let change = changes.next().await.expect("a change").expect("not lagged");
        assert_eq!(change.new, Some(porch));
        assert_eq!(cached(&states), fake.states());

        // A change that nobody called for has a context of its own and no user.
        fake.update_state(PORCH, "off");
        fake.settle().await;
        let porch = states.get_raw(PORCH.id()).expect("the porch light");
        assert_ne!(porch.context.id.as_deref(), Some(context_id));
        assert_eq!(porch.context.user_id, None);
        assert_eq!(cached(&states), fake.states());

        // The handler reads the state, and can answer with a response or a refusal.
        let mut fields = call_service("light", "toggle");
        fields["target"] = json!({"entity_id": ["light.porch"]});
        fields["return_response"] = json!(true);
        let result = client.call("call_service", fields).await.expect("the call");
        assert_eq!(result["response"], json!({"toggled": true}));
        assert!(
            states
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        let refused = client
            .call("call_service", call_service("light", "dance"))
            .await;
        assert!(
            matches!(refused, Err(CallError::Refused(refusal)) if refusal.code == "service_not_found")
        );
        assert_eq!(fake.calls().len(), 3);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn waiting_for_a_call_skips_ahead_to_it() {
    within(async {
        let fake = FakeHa::new();
        let client = fake.connect().await.expect("connecting");
        let started = Instant::now();
        tokio::spawn(async move {
            for (after, service) in [(90, "turn_on"), (30, "turn_off")] {
                tokio::time::sleep(Duration::from_secs(after)).await;
                client
                    .call("call_service", call_service("light", service))
                    .await
                    .expect("the call");
            }
        });
        let call: RecordedCall = fake.next_call().await;
        assert!(call.is("light", "turn_on"));
        assert_eq!(started.elapsed(), Duration::from_secs(90));
        fake.expect_call("light", "turn_off").await;
        assert_eq!(started.elapsed(), Duration::from_secs(120));
        // Each call is handed out once.
        assert_eq!(fake.calls(), [] as [RecordedCall; 0]);
        let nothing = tokio::time::timeout(Duration::from_secs(600), fake.next_call()).await;
        assert!(nothing.is_err());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_unknown_command_gets_an_error_and_so_does_a_refused_one() {
    within(async {
        let fake = FakeHa::new();
        let client = fake.connect().await.expect("connecting");
        let unknown = client.call("porch/dance", Value::Null).await;
        assert_eq!(
            unknown,
            Err(CallError::Refused(Refusal::new(
                "unknown_command",
                "Unknown command."
            )))
        );
        let subscription = client.subscribe("porch/subscribe", Value::Null).await;
        assert!(matches!(subscription, Err(CallError::Refused(_))));

        fake.refuse_command("subscribe_entities", "unauthorized", "Unauthorized");
        match LiveStates::start(&client).await {
            Err(crabode_runtime::Error::Subscribe(CallError::Refused(refusal))) => {
                assert_eq!(refusal.code, "unauthorized");
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
        fake.accept_command("subscribe_entities");
        LiveStates::start(&client).await.expect("the snapshot");
        // The connection took no harm.
        assert_eq!(client.close_reason(), None);
        assert_eq!(fake.received("porch/dance"), 1);
        assert_eq!(fake.received("subscribe_entities"), 2);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn messages_that_break_the_protocol_get_the_errors_of_home_assistant() {
    within(async {
        let fake = FakeHa::new();
        let mut raw = Raw::connect(&fake).await;

        raw.send(json!({"id": 5, "type": "get_config"})).await;
        assert_eq!(raw.frame().await["success"], true);
        // An id that does not increase.
        raw.send(json!({"id": 5, "type": "get_config"})).await;
        let reply = raw.frame().await;
        assert_eq!(reply["id"], 5);
        assert_eq!(reply["error"]["code"], "id_reuse");
        // No id, and no type.
        raw.send(json!({"type": "get_config"})).await;
        assert_eq!(raw.frame().await["error"]["code"], "invalid_format");
        raw.send(json!({"id": 6})).await;
        let reply = raw.frame().await;
        assert_eq!(reply["id"], 6);
        assert_eq!(reply["error"]["code"], "invalid_format");
        // A ping.
        raw.send(json!({"id": 7, "type": "ping"})).await;
        assert_eq!(raw.frame().await, json!({"id": 7, "type": "pong"}));
        assert_eq!(fake.connections(), 1);

        // What is not JSON ends the connection.
        raw.send_text("this is not JSON").await;
        loop {
            match raw.ws.next().await {
                None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            }
        }
        fake.settle().await;
        assert_eq!(fake.connections(), 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_connection_can_be_dropped_and_refused() {
    within(async {
        let fake = FakeHa::new();
        fake.update_state(PORCH, "on");
        let client = fake.connect().await.expect("connecting");
        let states = LiveStates::start(&client).await.expect("the snapshot");

        fake.drop_connection();
        assert_eq!(client.closed().await, CloseReason::PeerClosed);
        assert_eq!(
            states.ended().await,
            FeedEnd::Closed(CloseReason::PeerClosed)
        );
        fake.settle().await;
        assert_eq!(fake.connections(), 0);
        assert_eq!(fake.clean_closes(), 0);

        // The states are still there for the next connection.
        let client = fake.connect().await.expect("connecting again");
        let states = LiveStates::start(&client).await.expect("the snapshot");
        assert!(
            states
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );

        // A client that closes is told apart from one that was dropped.
        client.close();
        client.closed().await;
        fake.settle().await;
        assert_eq!(fake.clean_closes(), 1);
        assert_eq!(fake.connections(), 0);

        fake.refuse_connections(true);
        assert!(matches!(
            fake.connect().await,
            Err(ConnectError::Transport(_) | ConnectError::Closed)
        ));
        fake.refuse_connections(false);
        fake.connect().await.expect("connecting once more");
        assert_eq!(fake.connection_attempts(), 4);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_restart_leaves_entities_restored_until_the_startup_has_finished() {
    within(async {
        let fake = FakeHa::new();
        fake.set_state(
            PORCH,
            "on",
            json!({"friendly_name": "Porch", "brightness": 200, "supported_features": 4}),
        );
        fake.update_state(CELLAR_PUMP, "off");
        let client = fake.connect().await.expect("connecting");

        fake.restart();
        assert_eq!(client.closed().await, CloseReason::PeerClosed);
        fake.mark_restored(PORCH);
        // An entity of the registry that had no state before.
        fake.mark_restored(ATTIC);

        let client = fake.connect().await.expect("connecting again");
        let config = client
            .call("get_config", Value::Null)
            .await
            .expect("the config");
        assert_eq!(config["state"], "NOT_RUNNING");
        let mut started = client
            .subscribe(
                "subscribe_events",
                json!({"event_type": "homeassistant_started"}),
            )
            .await
            .expect("subscribing");
        let states = LiveStates::start(&client).await.expect("the snapshot");

        // Restored is not unavailable, and what the registry knows is still there.
        assert!(states.get(PORCH).is_not_loaded());
        assert!(!states.get(PORCH).is_unavailable());
        let porch = states.get_raw(PORCH.id()).expect("the porch light");
        assert_eq!(porch.state, "unavailable");
        assert_eq!(
            Value::Object(porch.attributes.clone()),
            json!({"friendly_name": "Porch", "supported_features": 4, "restored": true})
        );
        assert!(states.get(ATTIC).is_not_loaded());
        assert!(
            states
                .get(CELLAR_PUMP)
                .is_and(crabode_runtime::state::OnOffState::is_off)
        );

        fake.finish_startup();
        assert!(started.next().await.is_some());
        let config = client
            .call("get_config", Value::Null)
            .await
            .expect("the config");
        assert_eq!(config["state"], "RUNNING");
        // The porch light has its state back; the attic light never had one.
        assert_eq!(
            states
                .get(PORCH)
                .value()
                .and_then(crabode_runtime::state::LightState::brightness),
            Some(200)
        );
        assert!(states.get(ATTIC).is_not_loaded());
        assert_eq!(cached(&states), fake.states());

        // Until its integration loads, here by setting a state.
        fake.set_state(ATTIC, "off", json!({}));
        fake.settle().await;
        assert!(
            states
                .get(ATTIC)
                .is_and(crabode_runtime::state::LightState::is_off)
        );

        // One entity can be loaded by itself.
        fake.mark_restored(CELLAR_PUMP);
        fake.settle().await;
        assert!(states.get(CELLAR_PUMP).is_not_loaded());
        fake.load(CELLAR_PUMP);
        fake.load(PORCH); // nothing to load: nothing happens
        fake.settle().await;
        assert!(
            states
                .get(CELLAR_PUMP)
                .is_and(crabode_runtime::state::OnOffState::is_off)
        );
        assert_eq!(cached(&states), fake.states());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_event_that_cannot_be_applied_can_be_sent() {
    within(async {
        let fake = FakeHa::new();
        fake.update_state(PORCH, "on");
        let client: Client = fake.connect().await.expect("connecting");
        let states = LiveStates::start(&client).await.expect("the snapshot");
        fake.send_entities_event(json!({"c": {"light.porch": {"+": {"s": 5}}}}));
        assert!(matches!(states.ended().await, FeedEnd::Malformed(_)));
        // The fake itself still has the state it had.
        assert_eq!(fake.state(PORCH).expect("the porch light").state, "on");
    })
    .await;
}

#[tokio::test]
#[should_panic(expected = "the attributes of a state are a JSON object or null")]
async fn attributes_that_are_not_an_object_are_a_mistake_of_the_test() {
    FakeHa::new().set_state(PORCH, "on", json!([1, 2]));
}
