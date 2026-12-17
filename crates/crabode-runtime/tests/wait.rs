//! Waiting for conditions on a `LiveStates` that is fed by a scripted Home Assistant: a
//! real WebSocket server inside the test, over an in-memory pipe, on Tokio's paused clock.
//! Every entity and value is made up.
//!
//! On the paused clock no time passes while anything can still run, so every instant in
//! these tests is exact: a wait that sees a change at second 60 and holds for 120 s ends at
//! second 180, not a millisecond later.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value
)]

use std::future::Future;
use std::time::Duration;

use crabode_client::{Client, CloseReason};
use crabode_runtime::condition::{all, any, not, when};
use crabode_runtime::entity::{BinarySensor, Fan, Light, Sensor};
use crabode_runtime::live::{Changes, FeedEnd};
use crabode_runtime::wait::{OrError, OrNever, Wait};
use crabode_runtime::{Condition, LiveStates};
use futures_util::FutureExt;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use support::{FakeHa, event, success};

/// The scripted server: the helper of `tests/live.rs`, cut down to what these tests need.
mod support {
    use crabode_client::{Client, ClientOptions};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use tokio::io::DuplexStream;
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::Message;

    const TOKEN: &str = "test-token";
    const VERSION: &str = "2026.12.0";

    /// The server side of one connection. The test says what it sends and checks what
    /// arrives.
    pub(crate) struct FakeHa {
        ws: WebSocketStream<DuplexStream>,
    }

    impl FakeHa {
        /// A client and its server, authenticated, over an in-memory pipe. The client has
        /// no heartbeat: on the paused clock these tests jump hours ahead, and nobody
        /// answers a ping here.
        pub(crate) async fn connect() -> (Client, FakeHa) {
            let (client_end, server_end) = tokio::io::duplex(64 * 1024);
            let server = async {
                let ws = tokio_tungstenite::accept_async(server_end)
                    .await
                    .expect("the WebSocket handshake");
                let mut ha = FakeHa { ws };
                ha.authenticate().await;
                ha
            };
            let options = ClientOptions::default().with_ping_interval(None);
            let client = Client::connect_over_with(client_end, TOKEN, options);
            let (client, ha) = tokio::join!(client, server);
            (client.expect("connecting"), ha)
        }

        /// Sends one frame: an object, or an array of coalesced messages.
        pub(crate) async fn send(&mut self, frame: Value) {
            self.ws
                .send(Message::text(frame.to_string()))
                .await
                .expect("sending to the client");
        }

        /// The next command from the client.
        pub(crate) async fn receive(&mut self) -> Value {
            loop {
                let frame = self.ws.next().await.expect("the client hung up");
                if let Message::Text(text) = frame.expect("reading from the client") {
                    return serde_json::from_str(text.as_str()).expect("JSON from the client");
                }
            }
        }

        /// Closes the connection with a closing handshake.
        pub(crate) async fn close(mut self) {
            self.ws.close(None).await.expect("closing");
            // Read until the client has answered, so that it sees a clean close.
            while let Some(Ok(_)) = self.ws.next().await {}
        }

        async fn authenticate(&mut self) {
            self.send(json!({"type": "auth_required", "ha_version": VERSION}))
                .await;
            assert_eq!(
                self.receive().await,
                json!({"type": "auth", "access_token": TOKEN})
            );
            self.send(json!({"type": "auth_ok", "ha_version": VERSION}))
                .await;
            let features = self.receive().await;
            assert_eq!(features["type"], "supported_features");
            let id = features["id"].as_u64().expect("an id");
            self.send(success(id, Value::Null)).await;
        }
    }

    pub(crate) fn success(id: u64, result: Value) -> Value {
        json!({"id": id, "type": "result", "success": true, "result": result})
    }

    pub(crate) fn event(id: u64, payload: Value) -> Value {
        json!({"id": id, "type": "event", "event": payload})
    }
}

const PORCH: Light = Light::new("light.porch");
const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
const SPOT_A: Light = Light::new("light.studio_spot_a");
const SPOT_B: Light = Light::new("light.studio_spot_b");
const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");
const ATTIC_FAN: Fan = Fan::new("fan.attic");
/// Restored from the registry when the snapshot is taken: not loaded.
const CELLAR_PUMP: Light = Light::new("light.cellar_pump");
/// Not in the snapshot at all.
const GARDEN_GATE: BinarySensor = BinarySensor::new("binary_sensor.garden_gate");

const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);

/// The time a test gets, on the paused clock: a test that waits for something that never
/// comes jumps here at once and fails.
const LIMIT: Duration = Duration::from_secs(7 * 24 * 3600);

/// Runs a test with a time limit, so that a regression fails instead of hanging.
async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, test)
        .await
        .expect("the test did not finish in time")
}

fn snapshot() -> Value {
    let state = |state: &str, attributes: Value| json!({"s": state, "a": attributes, "lc": 1_797_500_000.0});
    json!({"a": {
        "light.porch": state("off", json!({"friendly_name": "Porch"})),
        "binary_sensor.porch_motion": state("off", json!({"device_class": "motion"})),
        "light.studio_spot_a": state("on", json!({"brightness": 128})),
        "light.studio_spot_b": state("on", json!({"brightness": 128})),
        "sensor.attic_temperature": state("17.5", json!({"unit_of_measurement": "°C"})),
        "fan.attic": state("off", json!({})),
        "light.cellar_pump": state("unavailable", json!({"restored": true})),
    }})
}

/// One entity gets a new state string.
fn turns(entity: &str, state: &str) -> Value {
    json!({"c": {entity: {"+": {"s": state, "lc": 1_797_500_100.0}}}})
}

/// A `LiveStates` and the server that feeds it.
struct Home {
    states: LiveStates,
    ha: FakeHa,
    client: Client,
    subscription: u64,
    /// Every change, to know when an event has been applied.
    applied: Changes,
}

impl Home {
    /// Starts a `LiveStates` against a server that answers with [`snapshot`].
    async fn start() -> Self {
        let (client, mut ha) = FakeHa::connect().await;
        let (states, subscription) = tokio::join!(LiveStates::start(&client), async {
            let command = ha.receive().await;
            assert_eq!(command["type"], "subscribe_entities");
            let id = command["id"].as_u64().expect("an id");
            ha.send(success(id, Value::Null)).await;
            ha.send(event(id, snapshot())).await;
            id
        });
        let states = states.expect("starting");
        let applied = states.changes();
        Self {
            states,
            ha,
            client,
            subscription,
            applied,
        }
    }

    /// Sends these events in one frame (coalesced, when there are several), and returns
    /// once the cache has applied them all: every wait then has every change of the frame
    /// waiting for it. No time passes.
    async fn frame(&mut self, events: &[Value]) {
        let messages: Vec<Value> = events
            .iter()
            .map(|payload| event(self.subscription, payload.clone()))
            .collect();
        let frame = match <[Value; 1]>::try_from(messages) {
            Ok([message]) => message,
            Err(messages) => Value::Array(messages),
        };
        self.ha.send(frame).await;
        let entries = |payload: &Value, part: &str| match &payload[part] {
            Value::Object(entries) => entries.len(),
            Value::Array(entries) => entries.len(),
            _ => 0,
        };
        let changes: usize = events
            .iter()
            .map(|payload| entries(payload, "a") + entries(payload, "c") + entries(payload, "r"))
            .sum();
        for _ in 0..changes {
            self.applied
                .next()
                .await
                .expect("the feed is live")
                .expect("not lagged");
        }
    }

    /// One entity gets a new state string, in a frame of its own.
    async fn turn(&mut self, entity: &str, state: &str) {
        self.frame(&[turns(entity, state)]).await;
    }

    /// The server closes the connection, and the feed has ended when this returns.
    async fn hang_up(self) -> (LiveStates, FeedEnd) {
        self.ha.close().await;
        let reason = self.states.ended().await;
        (self.states, reason)
    }
}

/// Polls a wait once, without waiting: `None` if it is not done.
fn poll_once<End>(wait: &mut Wait<End>) -> Option<<Wait<End> as Future>::Output>
where
    Wait<End>: Future + Unpin,
{
    wait.now_or_never()
}

/// Awaits a wait in a task of its own, and says when it was done.
fn spawn<W>(wait: W) -> JoinHandle<(W::Output, Instant)>
where
    W: Future + Send + 'static,
    W::Output: Send,
{
    tokio::spawn(async move {
        let output = wait.await;
        (output, Instant::now())
    })
}

/// The instant a spawned wait was done, and that it was met.
async fn met_at(task: JoinHandle<(Result<(), FeedEnd>, Instant)>) -> Instant {
    let (output, at) = task.await.expect("the task of the wait");
    assert_eq!(output, Ok(()));
    at
}

// -----------------------------------------------------------------------------------------
// Levels and edges
// -----------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_condition_that_holds_already_is_met_at_once() {
    within(async {
        let home = Home::start().await;
        // At the first poll, without anything having to happen.
        assert_eq!(
            poll_once(&mut home.states.wait_until(PORCH.off())),
            Some(Ok(()))
        );
        assert_eq!(
            poll_once(&mut home.states.wait_until(all([SPOT_A.on(), SPOT_B.on()]))),
            Some(Ok(()))
        );
        assert_eq!(
            poll_once(&mut home.states.wait_until(not(PORCH.on()))),
            Some(Ok(()))
        );
        assert_eq!(
            poll_once(&mut home.states.wait_until(all([]))),
            Some(Ok(()))
        );
        // And awaited the usual way.
        let before = Instant::now();
        assert_eq!(
            home.states.wait_until(ATTIC_TEMPERATURE.below(20.0)).await,
            Ok(())
        );
        assert_eq!(Instant::now(), before);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_wait_is_met_when_the_condition_becomes_true() {
    within(async {
        let mut home = Home::start().await;
        let mut wait = home.states.wait_until(PORCH_MOTION.on());
        assert_eq!(poll_once(&mut wait), None);

        // Something else changes, and an attribute of the entity: still not on.
        home.turn("light.porch", "on").await;
        home.frame(&[json!({"c": {"binary_sensor.porch_motion": {
            "+": {"a": {"battery": 80}, "lu": 1_797_500_050.0},
        }}})])
        .await;
        assert_eq!(poll_once(&mut wait), None);

        home.turn("binary_sensor.porch_motion", "on").await;
        assert_eq!(poll_once(&mut wait), Some(Ok(())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn wait_until_next_ignores_that_the_condition_holds_now() {
    within(async {
        let mut home = Home::start().await;
        // The porch light is off already: a level is met, the next edge is not.
        let mut level = home.states.wait_until(PORCH.off());
        let mut edge = home.states.wait_until_next(PORCH.off());
        assert_eq!(poll_once(&mut level), Some(Ok(())));
        assert_eq!(poll_once(&mut edge), None);

        // A change that leaves it true is not "becoming true".
        home.frame(&[json!({"c": {"light.porch": {
            "+": {"a": {"friendly_name": "Porch light"}, "lu": 1_797_500_050.0},
        }}})])
        .await;
        assert_eq!(poll_once(&mut edge), None);
        // It turns false, which is not it either.
        home.turn("light.porch", "on").await;
        assert_eq!(poll_once(&mut edge), None);
        // And true again: that is the edge.
        home.turn("light.porch", "off").await;
        assert_eq!(poll_once(&mut edge), Some(Ok(())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn wait_until_next_is_met_by_the_first_step_to_true_when_the_condition_was_false() {
    within(async {
        let mut home = Home::start().await;
        let mut edge = home.states.wait_until_next(PORCH.on());
        assert_eq!(poll_once(&mut edge), None);
        home.turn("light.porch", "on").await;
        assert_eq!(poll_once(&mut edge), Some(Ok(())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_entity_that_drops_off_and_comes_back_has_become_true_again() {
    within(async {
        let mut home = Home::start().await;
        let mut edge = home.states.wait_until_next(SPOT_A.on());
        home.turn("light.studio_spot_a", "unavailable").await;
        assert_eq!(poll_once(&mut edge), None);
        home.turn("light.studio_spot_a", "on").await;
        assert_eq!(poll_once(&mut edge), Some(Ok(())));
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// One change at a time
// -----------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_pulse_within_one_frame_meets_a_wait() {
    within(async {
        let mut home = Home::start().await;
        let on = PORCH_MOTION.on();
        let mut level = home.states.wait_until(on.clone());
        let mut edge = home.states.wait_until_next(on.clone());
        let mut either = home.states.wait_until(any([on.clone(), PORCH.on()]));
        assert_eq!(poll_once(&mut level), None);

        // On and off again, in one frame: by the time anyone can look, it is off.
        home.frame(&[
            turns("binary_sensor.porch_motion", "on"),
            turns("binary_sensor.porch_motion", "off"),
        ])
        .await;
        assert!(!home.states.holds(&on));
        assert_eq!(poll_once(&mut level), Some(Ok(())));
        assert_eq!(poll_once(&mut edge), Some(Ok(())));
        assert_eq!(poll_once(&mut either), Some(Ok(())));

        // A wait that is made afterwards has not seen it.
        assert_eq!(poll_once(&mut home.states.wait_until(on)), None);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_pulse_within_one_frame_does_not_meet_a_hold() {
    within(async {
        let mut home = Home::start().await;
        let on = PORCH_MOTION.on();
        let held = spawn(home.states.wait_until(on.clone()).for_at_least(SECOND));
        let held_edge = spawn(home.states.wait_until_next(on).for_at_least(SECOND));

        home.frame(&[
            turns("binary_sensor.porch_motion", "on"),
            turns("binary_sensor.porch_motion", "off"),
        ])
        .await;
        tokio::time::sleep(HOUR).await;
        assert!(!held.is_finished());
        assert!(!held_edge.is_finished());

        // The waits are alive: an "on" that stays meets them, one second later.
        let on_at = Instant::now();
        home.turn("binary_sensor.porch_motion", "on").await;
        assert_eq!(met_at(held).await, on_at + SECOND);
        assert_eq!(met_at(held_edge).await, on_at + SECOND);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn several_entities_in_one_frame_are_looked_at_step_by_step() {
    within(async {
        let mut home = Home::start().await;
        let both_lost = all([SPOT_A.unavailable(), SPOT_B.unavailable()]);
        let mut wait = home.states.wait_until(both_lost.clone());
        let mut and = home
            .states
            .wait_until(SPOT_A.unavailable().and(SPOT_B.unavailable()));

        // A drops off and comes back, then B drops off: never both at one moment.
        home.frame(&[
            turns("light.studio_spot_a", "unavailable"),
            turns("light.studio_spot_a", "on"),
            turns("light.studio_spot_b", "unavailable"),
        ])
        .await;
        assert_eq!(poll_once(&mut wait), None);
        assert_eq!(poll_once(&mut and), None);

        // B comes back, A and B drop off, A comes back: both were gone for one step.
        home.frame(&[
            turns("light.studio_spot_b", "on"),
            turns("light.studio_spot_a", "unavailable"),
            turns("light.studio_spot_b", "unavailable"),
            turns("light.studio_spot_a", "on"),
        ])
        .await;
        assert!(!home.states.holds(&both_lost));
        assert_eq!(poll_once(&mut wait), Some(Ok(())));
        assert_eq!(poll_once(&mut and), Some(Ok(())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn all_is_met_by_entities_that_change_in_one_event_and_across_frames() {
    within(async {
        let mut home = Home::start().await;
        let both_lost = all([SPOT_A.unavailable(), SPOT_B.unavailable()]);

        // Across frames: the first is not enough.
        let mut wait = home.states.wait_until(both_lost.clone());
        home.turn("light.studio_spot_a", "unavailable").await;
        assert_eq!(poll_once(&mut wait), None);
        home.turn("light.studio_spot_b", "unavailable").await;
        assert_eq!(poll_once(&mut wait), Some(Ok(())));

        home.frame(&[json!({"c": {
            "light.studio_spot_a": {"+": {"s": "on", "lc": 1_797_500_200.0}},
            "light.studio_spot_b": {"+": {"s": "on", "lc": 1_797_500_200.0}},
        }})])
        .await;
        // In one event: both entries are steps of their own, and the second makes it true.
        let mut wait = home.states.wait_until(both_lost);
        assert_eq!(poll_once(&mut wait), None);
        home.frame(&[json!({"c": {
            "light.studio_spot_a": {"+": {"s": "unavailable", "lc": 1_797_500_300.0}},
            "light.studio_spot_b": {"+": {"s": "unavailable", "lc": 1_797_500_300.0}},
        }})])
        .await;
        assert_eq!(poll_once(&mut wait), Some(Ok(())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn any_and_or_are_met_by_whichever_comes_first() {
    within(async {
        let mut home = Home::start().await;
        let mut any_on = home.states.wait_until(any([PORCH.on(), PORCH_MOTION.on()]));
        let mut or = home.states.wait_until(PORCH.on().or(ATTIC_FAN.on()));
        let mut hot_and_still = home
            .states
            .wait_until(ATTIC_TEMPERATURE.above(28.0).and(ATTIC_FAN.off()));
        let mut nothing = home.states.wait_until(any([]));
        assert_eq!(poll_once(&mut any_on), None);
        assert_eq!(poll_once(&mut or), None);

        home.turn("sensor.attic_temperature", "29").await;
        assert_eq!(poll_once(&mut any_on), None);
        assert_eq!(poll_once(&mut or), None);
        assert_eq!(poll_once(&mut hot_and_still), Some(Ok(())));

        home.turn("binary_sensor.porch_motion", "on").await;
        assert_eq!(poll_once(&mut any_on), Some(Ok(())));
        assert_eq!(poll_once(&mut or), None);

        home.turn("fan.attic", "on").await;
        assert_eq!(poll_once(&mut or), Some(Ok(())));
        // `any` of nothing is never true.
        assert_eq!(poll_once(&mut nothing), None);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_closure_over_two_entities_is_asked_after_a_change_to_either() {
    within(async {
        let mut home = Home::start().await;
        let brighter = when((SPOT_A, SPOT_B), |(a, b)| {
            let brightness =
                |spot: &crabode_runtime::Reading<crabode_runtime::state::LightState>| {
                    spot.value()
                        .and_then(crabode_runtime::state::LightState::brightness)
                };
            matches!((brightness(&a), brightness(&b)), (Some(a), Some(b)) if a > b)
        });
        let mut wait = home.states.wait_until(brighter);
        assert_eq!(poll_once(&mut wait), None);
        home.frame(&[json!({"c": {"light.studio_spot_b": {
            "+": {"a": {"brightness": 200}, "lu": 1_797_500_050.0},
        }}})])
        .await;
        assert_eq!(poll_once(&mut wait), None);
        home.frame(&[json!({"c": {"light.studio_spot_a": {
            "+": {"a": {"brightness": 201}, "lu": 1_797_500_060.0},
        }}})])
        .await;
        assert_eq!(poll_once(&mut wait), Some(Ok(())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_wait_sees_what_happened_between_its_making_and_its_first_poll() {
    within(async {
        let mut home = Home::start().await;
        let wait = home.states.wait_until(PORCH_MOTION.on());
        let next = home.states.wait_until_next(PORCH.off());
        home.frame(&[
            turns("binary_sensor.porch_motion", "on"),
            turns("binary_sensor.porch_motion", "off"),
            turns("light.porch", "on"),
            turns("light.porch", "off"),
            turns("light.porch", "on"),
        ])
        .await;
        assert_eq!(wait.await, Ok(()));
        assert_eq!(next.await, Ok(()));
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// Numbers and availability
// -----------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_number_is_waited_for_through_states_that_are_no_numbers() {
    within(async {
        let mut home = Home::start().await;
        let mut above = home.states.wait_until(ATTIC_TEMPERATURE.above(28.0));
        let mut not_below = home.states.wait_until(not(ATTIC_TEMPERATURE.below(28.0)));
        let mut between = home
            .states
            .wait_until(ATTIC_TEMPERATURE.between(28.0, 30.0));
        for state in ["n/a", "unavailable", "unknown", "", "27.9", "28"] {
            home.turn("sensor.attic_temperature", state).await;
            assert_eq!(poll_once(&mut above), None, "{state:?}");
        }
        // Without a number it is not below 28 either, and `not` says so at the first one.
        assert_eq!(poll_once(&mut not_below), Some(Ok(())));
        // 28 is between 28 and 30, and not above 28.
        assert_eq!(poll_once(&mut between), Some(Ok(())));
        home.turn("sensor.attic_temperature", "28.5").await;
        assert_eq!(poll_once(&mut above), Some(Ok(())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn not_loaded_is_not_waited_for_as_unavailable() {
    within(async {
        let mut home = Home::start().await;
        assert!(home.states.holds(&CELLAR_PUMP.not_loaded()));
        let mut unavailable = home.states.wait_until(CELLAR_PUMP.unavailable());
        let mut loaded = home.states.wait_until(not(CELLAR_PUMP.not_loaded()));
        let mut on = home.states.wait_until(CELLAR_PUMP.on());
        let mut off = home.states.wait_until(CELLAR_PUMP.off());
        let mut value = home.states.wait_until(CELLAR_PUMP.has_value());
        for wait in [&mut unavailable, &mut loaded, &mut on, &mut off, &mut value] {
            assert_eq!(poll_once(wait), None);
        }

        // The integration loads, and the device cannot be reached: now it is unavailable.
        home.frame(&[json!({"c": {"light.cellar_pump": {
            "+": {"lu": 1_797_500_050.0}, "-": {"a": ["restored"]},
        }}})])
        .await;
        assert_eq!(poll_once(&mut unavailable), Some(Ok(())));
        assert_eq!(poll_once(&mut loaded), Some(Ok(())));
        for wait in [&mut on, &mut off, &mut value] {
            assert_eq!(poll_once(wait), None);
        }

        home.turn("light.cellar_pump", "unknown").await;
        assert_eq!(
            poll_once(&mut home.states.wait_until(CELLAR_PUMP.unknown())),
            Some(Ok(()))
        );
        for wait in [&mut on, &mut off, &mut value] {
            assert_eq!(poll_once(wait), None);
        }

        home.turn("light.cellar_pump", "off").await;
        assert_eq!(poll_once(&mut on), None);
        assert_eq!(poll_once(&mut off), Some(Ok(())));
        assert_eq!(poll_once(&mut value), Some(Ok(())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_entity_that_appears_later_is_picked_up() {
    within(async {
        let mut home = Home::start().await;
        assert!(home.states.holds(&GARDEN_GATE.missing()));
        let mut on = home.states.wait_until(GARDEN_GATE.on());
        let mut there = home.states.wait_until(not(GARDEN_GATE.missing()));
        let mut gone_again = home.states.wait_until_next(GARDEN_GATE.missing());
        let mut unavailable = home.states.wait_until(GARDEN_GATE.unavailable());
        assert_eq!(poll_once(&mut on), None);
        assert_eq!(poll_once(&mut there), None);
        // Missing is not unavailable.
        assert_eq!(poll_once(&mut unavailable), None);

        home.frame(&[json!({"a": {"binary_sensor.garden_gate": {
            "s": "off", "a": {"device_class": "door"}, "lc": 1_797_500_400.0,
        }}})])
        .await;
        assert_eq!(poll_once(&mut on), None);
        assert_eq!(poll_once(&mut there), Some(Ok(())));

        home.turn("binary_sensor.garden_gate", "on").await;
        assert_eq!(poll_once(&mut on), Some(Ok(())));

        // And one that is removed is missing again.
        assert_eq!(poll_once(&mut gone_again), None);
        home.frame(&[json!({"r": ["binary_sensor.garden_gate"]})])
            .await;
        assert_eq!(poll_once(&mut gone_again), Some(Ok(())));
        assert_eq!(poll_once(&mut unavailable), None);
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// Holding for a time
// -----------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_hold_ends_exactly_when_the_duration_is_over() {
    within(async {
        let mut home = Home::start().await;
        let start = Instant::now();
        // True when the wait is made: counted from the making.
        let already = spawn(home.states.wait_until(PORCH.off()).for_at_least(2 * MINUTE));
        // False when the wait is made: counted from the step that makes it true.
        let later = spawn(
            home.states
                .wait_until(PORCH_MOTION.on())
                .for_at_least(2 * MINUTE),
        );

        tokio::time::sleep(45 * SECOND).await;
        home.turn("binary_sensor.porch_motion", "on").await;

        assert_eq!(met_at(already).await, start + 2 * MINUTE);
        assert_eq!(met_at(later).await, start + 45 * SECOND + 2 * MINUTE);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_hold_is_not_met_a_moment_before_the_duration_is_over() {
    within(async {
        let home = Home::start().await;
        let mut wait = home.states.wait_until(PORCH.off()).for_at_least(2 * MINUTE);
        assert_eq!(poll_once(&mut wait), None);
        tokio::time::sleep((2 * MINUTE).checked_sub(Duration::from_millis(1)).unwrap()).await;
        assert_eq!(poll_once(&mut wait), None);
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(poll_once(&mut wait), Some(Ok(())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_time_before_the_wait_was_made_is_not_counted() {
    within(async {
        let home = Home::start().await;
        // The porch light has been off all along.
        tokio::time::sleep(HOUR).await;
        let made = Instant::now();
        let wait = home.states.wait_until(PORCH.off()).for_at_least(2 * MINUTE);
        assert_eq!(wait.await, Ok(()));
        assert_eq!(Instant::now(), made + 2 * MINUTE);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_hold_counts_from_the_making_of_the_wait_when_nothing_changed_since() {
    within(async {
        let home = Home::start().await;
        let made = Instant::now();
        let wait = home.states.wait_until(PORCH.off()).for_at_least(2 * MINUTE);
        // Awaited later: the light was off the whole time, and the wait knows it.
        tokio::time::sleep(MINUTE).await;
        assert_eq!(wait.await, Ok(()));
        assert_eq!(Instant::now(), made + 2 * MINUTE);

        // Awaited after the duration: met at once.
        let mut wait = home.states.wait_until(PORCH.off()).for_at_least(2 * MINUTE);
        tokio::time::sleep(3 * MINUTE).await;
        assert_eq!(poll_once(&mut wait), Some(Ok(())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_change_that_is_there_when_the_duration_is_over_is_looked_at_first() {
    within(async {
        let mut home = Home::start().await;
        let mut wait = home.states.wait_until(PORCH.off()).for_at_least(2 * MINUTE);
        assert_eq!(poll_once(&mut wait), None);
        // The two minutes are over and the light has just turned on: when the wait is
        // looked at, both are there. The light is on, so this is not the moment.
        tokio::time::sleep(2 * MINUTE).await;
        home.turn("light.porch", "on").await;
        assert_eq!(poll_once(&mut wait), None);
        // Off again: the two minutes start over.
        home.turn("light.porch", "off").await;
        assert_eq!(poll_once(&mut wait), None);
        tokio::time::sleep((2 * MINUTE).checked_sub(SECOND).unwrap()).await;
        assert_eq!(poll_once(&mut wait), None);
        tokio::time::sleep(SECOND).await;
        assert_eq!(poll_once(&mut wait), Some(Ok(())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn flapping_starts_the_hold_over() {
    within(async {
        let mut home = Home::start().await;
        let start = Instant::now();
        let wait = spawn(home.states.wait_until(PORCH.off()).for_at_least(2 * MINUTE));

        // Off from the start. After 90 s it turns on, and 10 s later off again.
        tokio::time::sleep(90 * SECOND).await;
        home.turn("light.porch", "on").await;
        tokio::time::sleep(10 * SECOND).await;
        home.turn("light.porch", "off").await;
        // 119 s into the second run it flaps within one frame: on and off at once.
        tokio::time::sleep(119 * SECOND).await;
        assert!(!wait.is_finished());
        home.frame(&[turns("light.porch", "on"), turns("light.porch", "off")])
            .await;
        // The same through "no value": the light drops off and comes back, off.
        tokio::time::sleep(119 * SECOND).await;
        assert!(!wait.is_finished());
        home.frame(&[
            turns("light.porch", "unavailable"),
            turns("light.porch", "off"),
        ])
        .await;
        // A change that leaves the condition true does not start it over.
        tokio::time::sleep(MINUTE).await;
        home.frame(&[json!({"c": {"light.porch": {
            "+": {"a": {"friendly_name": "Porch light"}, "lu": 1_797_500_900.0},
        }}})])
        .await;

        let last_flap = start + (90 + 10 + 119 + 119) * SECOND;
        assert_eq!(met_at(wait).await, last_flap + 2 * MINUTE);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_hold_after_an_edge_counts_from_the_edge() {
    within(async {
        let mut home = Home::start().await;
        // Off already, which does not count for the next edge, however long it lasts.
        let wait = spawn(
            home.states
                .wait_until_next(PORCH.off())
                .for_at_least(2 * MINUTE),
        );
        tokio::time::sleep(HOUR).await;
        assert!(!wait.is_finished());

        home.turn("light.porch", "on").await;
        tokio::time::sleep(MINUTE).await;
        let edge = Instant::now();
        home.turn("light.porch", "off").await;
        assert_eq!(met_at(wait).await, edge + 2 * MINUTE);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_hold_of_several_entities_starts_over_when_any_of_them_breaks_it() {
    within(async {
        let mut home = Home::start().await;
        let start = Instant::now();
        let quiet = all([PORCH_MOTION.off(), PORCH.off(), ATTIC_FAN.off()]);
        let wait = spawn(home.states.wait_until(quiet).for_at_least(10 * MINUTE));

        tokio::time::sleep(9 * MINUTE).await;
        home.turn("fan.attic", "on").await;
        tokio::time::sleep(MINUTE).await;
        home.turn("binary_sensor.porch_motion", "on").await;
        home.turn("fan.attic", "off").await;
        tokio::time::sleep(MINUTE).await;
        home.turn("binary_sensor.porch_motion", "off").await;

        assert_eq!(met_at(wait).await, start + 11 * MINUTE + 10 * MINUTE);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_duration_of_a_hold_can_be_nothing_and_can_be_forever() {
    within(async {
        let mut home = Home::start().await;
        // Zero is no hold at all: a pulse meets it.
        let mut zero = home
            .states
            .wait_until(PORCH_MOTION.on())
            .for_at_least(Duration::ZERO);
        // The last duration counts.
        let mut replaced = home
            .states
            .wait_until(PORCH.off())
            .for_at_least(HOUR)
            .for_at_least(SECOND);
        // Too long to be a point in time: never met, and nothing overflows.
        let mut forever = home
            .states
            .wait_until(PORCH.off())
            .for_at_least(Duration::MAX);
        home.frame(&[
            turns("binary_sensor.porch_motion", "on"),
            turns("binary_sensor.porch_motion", "off"),
        ])
        .await;
        assert_eq!(poll_once(&mut zero), Some(Ok(())));
        assert_eq!(poll_once(&mut replaced), None);
        assert_eq!(poll_once(&mut forever), None);
        tokio::time::sleep(SECOND).await;
        assert_eq!(poll_once(&mut replaced), Some(Ok(())));
        tokio::time::sleep(24 * HOUR).await;
        assert_eq!(poll_once(&mut forever), None);
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// Time limits, races, and picking a wait up again
// -----------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_wait_takes_a_time_limit_from_tokio() {
    within(async {
        let mut home = Home::start().await;
        let start = Instant::now();
        let limited = tokio::time::timeout(30 * SECOND, home.states.wait_until(PORCH.on())).await;
        assert!(limited.is_err(), "{limited:?}");
        assert_eq!(Instant::now(), start + 30 * SECOND);

        // Met in time: the result of the wait is inside.
        let wait = home.states.wait_until(PORCH.on());
        let limited = spawn(tokio::time::timeout(30 * SECOND, wait));
        tokio::time::sleep(10 * SECOND).await;
        home.turn("light.porch", "on").await;
        let (output, at) = limited.await.expect("the task");
        assert_eq!(output.expect("in time"), Ok(()));
        assert_eq!(at, start + 40 * SECOND);

        // A limit shorter than the hold wins over it.
        let held = home.states.wait_until(PORCH.on()).for_at_least(MINUTE);
        assert!(tokio::time::timeout(59 * SECOND, held).await.is_err());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_was_interrupted_goes_on_where_it_was() {
    within(async {
        let mut home = Home::start().await;
        let start = Instant::now();
        let mut wait = home.states.wait_until(PORCH.off()).for_at_least(2 * MINUTE);
        // Twice given up on: the wait itself is kept, and so is its hold.
        assert!(tokio::time::timeout(50 * SECOND, &mut wait).await.is_err());
        assert!(tokio::time::timeout(50 * SECOND, &mut wait).await.is_err());
        assert_eq!((&mut wait).await, Ok(()));
        assert_eq!(Instant::now(), start + 2 * MINUTE);

        // The same in a `select!` that is run again and again: what the wait had seen
        // (a pulse, here) is not lost between the rounds.
        let mut wait = home.states.wait_until(PORCH_MOTION.on());
        let mut rounds = 0;
        loop {
            tokio::select! {
                biased;
                result = &mut wait => {
                    assert_eq!(result, Ok(()));
                    break;
                }
                () = tokio::time::sleep(SECOND) => rounds += 1,
            }
            if rounds == 3 {
                home.frame(&[
                    turns("binary_sensor.porch_motion", "on"),
                    turns("binary_sensor.porch_motion", "off"),
                ])
                .await;
            }
        }
        assert_eq!(rounds, 3);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn two_waits_race_in_a_select() {
    within(async {
        let mut home = Home::start().await;
        let motion = home.states.wait_until(PORCH_MOTION.on());
        let quiet = home
            .states
            .wait_until(PORCH_MOTION.off())
            .for_at_least(MINUTE);
        let race = spawn(async move {
            tokio::select! {
                result = motion => ("motion", result),
                result = quiet => ("quiet", result),
            }
        });
        tokio::time::sleep(59 * SECOND).await;
        home.turn("binary_sensor.porch_motion", "on").await;
        let (output, _) = race.await.expect("the task");
        assert_eq!(output, ("motion", Ok(())));
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// When the feed ends
// -----------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_wait_reports_the_end_of_the_feed() {
    within(async {
        let home = Home::start().await;
        let plain = spawn(home.states.wait_until(PORCH.on()));
        let edge = spawn(home.states.wait_until_next(PORCH.off()));
        // A hold that is running cannot be finished: nothing can be seen any more.
        let held = spawn(home.states.wait_until(PORCH.off()).for_at_least(MINUTE));
        let never = spawn(home.states.wait_until(any([])));
        tokio::time::sleep(30 * SECOND).await;
        let ended = Instant::now();

        let (states, reason) = home.hang_up().await;
        assert_eq!(reason, FeedEnd::Closed(CloseReason::PeerClosed));
        for wait in [plain, edge, held, never] {
            let (output, at) = wait.await.expect("the task of the wait");
            assert_eq!(output, Err(reason.clone()));
            assert_eq!(at, ended);
        }
        assert!(states.is_stale());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_is_made_after_the_end_reports_it_whatever_the_last_states_say() {
    within(async {
        let home = Home::start().await;
        let (states, reason) = home.hang_up().await;
        // The porch light was off when the feed ended, and nobody knows what it is now.
        assert!(states.holds(&PORCH.off()));
        assert_eq!(
            poll_once(&mut states.wait_until(PORCH.off())),
            Some(Err(reason.clone()))
        );
        assert_eq!(
            poll_once(&mut states.wait_until(all([]))),
            Some(Err(reason.clone()))
        );
        assert_eq!(
            poll_once(&mut states.wait_until(PORCH.on())),
            Some(Err(reason.clone()))
        );
        assert_eq!(
            poll_once(&mut states.wait_until_next(PORCH.on())),
            Some(Err(reason.clone()))
        );
        let held = states.wait_until(PORCH.off()).for_at_least(MINUTE);
        assert_eq!(held.await, Err(reason));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn what_changed_before_the_end_still_meets_a_wait() {
    within(async {
        let mut home = Home::start().await;
        let mut on = home.states.wait_until(PORCH.on());
        let mut motion = home.states.wait_until(PORCH_MOTION.on());
        let mut held = home.states.wait_until(PORCH.on()).for_at_least(MINUTE);
        home.turn("light.porch", "on").await;
        let (_states, reason) = home.hang_up().await;
        // Seen while the feed was alive: met.
        assert_eq!(poll_once(&mut on), Some(Ok(())));
        // Not seen: the end. The hold started and could not finish.
        assert_eq!(poll_once(&mut motion), Some(Err(reason.clone())));
        assert_eq!(poll_once(&mut held), Some(Err(reason.clone())));
        // Asked again, a wait answers the same.
        assert_eq!(poll_once(&mut on), Some(Ok(())));
        assert_eq!(poll_once(&mut motion), Some(Err(reason)));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_hold_that_is_over_when_the_end_is_noticed_is_still_not_met() {
    within(async {
        let home = Home::start().await;
        let mut held = home.states.wait_until(PORCH.off()).for_at_least(MINUTE);
        assert_eq!(poll_once(&mut held), None);
        tokio::time::sleep(30 * SECOND).await;
        let (_states, reason) = home.hang_up().await;
        // The wait is looked at again only after the minute: for half of it nobody saw
        // the light.
        tokio::time::sleep(HOUR).await;
        assert_eq!(poll_once(&mut held), Some(Err(reason)));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_never_reports_the_end_stays_pending() {
    within(async {
        let mut home = Home::start().await;
        // Met like any other, with `()`.
        let met: Wait<OrNever> = home.states.wait_until(PORCH.off()).or_never();
        let () = met.await;
        let held = home
            .states
            .wait_until(PORCH.off())
            .for_at_least(MINUTE)
            .or_never();
        let before = Instant::now();
        let () = held.await;
        assert_eq!(Instant::now(), before + MINUTE);
        // `for_at_least` can come after `or_never` too.
        let pulse = spawn(
            home.states
                .wait_until_next(PORCH_MOTION.on())
                .or_never()
                .for_at_least(Duration::ZERO),
        );
        home.turn("binary_sensor.porch_motion", "on").await;
        let ((), _) = pulse.await.expect("the task");

        let plain = spawn(home.states.wait_until(PORCH.on()).or_never());
        let holding = spawn(
            home.states
                .wait_until(PORCH.off())
                .for_at_least(MINUTE)
                .or_never(),
        );
        let mut polled_by_hand = home.states.wait_until(PORCH.on()).or_never();
        tokio::time::sleep(SECOND).await;
        let (states, _reason) = home.hang_up().await;
        tokio::time::sleep(24 * HOUR).await;
        assert!(!plain.is_finished());
        assert!(!holding.is_finished());
        assert_eq!(poll_once(&mut polled_by_hand), None);
        assert_eq!(poll_once(&mut polled_by_hand), None);
        // Made after the end: pending as well, although the light is off in the last states.
        assert_eq!(
            poll_once(&mut states.wait_until(PORCH.off()).or_never()),
            None
        );
        // The tasks are still there to be cancelled, as the runtime does.
        plain.abort();
        holding.abort();
        assert!(plain.await.expect_err("aborted").is_cancelled());
        assert!(holding.await.expect_err("aborted").is_cancelled());
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// Dropping
// -----------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_wait_keeps_the_feed_going_and_dropping_it_lets_go() {
    within(async {
        let Home {
            states,
            mut ha,
            client,
            subscription,
            applied,
        } = Home::start().await;
        // A wait in the middle of a hold, with its timer running, and one that was never
        // polled.
        let mut holding = states.wait_until(PORCH.off()).for_at_least(MINUTE);
        assert_eq!(poll_once(&mut holding), None);
        let unpolled = states.wait_until(PORCH.on());
        drop(applied);
        drop(states);

        // The waits alone keep the subscription: a change still reaches them.
        ha.send(event(subscription, turns("light.porch", "on")))
            .await;
        assert_eq!(unpolled.await, Ok(()));
        assert_eq!(poll_once(&mut holding), None);

        // With the last wait dropped nothing is left that listens: the feed gives the
        // subscription back.
        drop(holding);
        let unsubscribe = ha.receive().await;
        assert_eq!(unsubscribe["type"], "unsubscribe_events");
        assert_eq!(unsubscribe["subscription"], subscription);
        assert_eq!(client.close_reason(), None);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_was_dropped_or_timed_out_leaves_the_next_one_untouched() {
    within(async {
        let mut home = Home::start().await;
        drop(home.states.wait_until(PORCH.on()));
        let aborted = spawn(home.states.wait_until(PORCH.on()).for_at_least(MINUTE));
        tokio::time::sleep(SECOND).await;
        aborted.abort();
        assert!(aborted.await.expect_err("aborted").is_cancelled());
        assert!(
            tokio::time::timeout(SECOND, home.states.wait_until(PORCH.on()))
                .await
                .is_err()
        );

        let start = Instant::now();
        let wait = spawn(home.states.wait_until(PORCH.on()).for_at_least(MINUTE));
        home.turn("light.porch", "on").await;
        assert_eq!(met_at(wait).await, start + MINUTE);
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// The types
// -----------------------------------------------------------------------------------------

#[test]
fn a_wait_can_be_sent_to_a_task_and_moved_while_it_waits() {
    fn assert_wait<T: Future + Send + Sync + Unpin + 'static>() {}
    assert_wait::<Wait>();
    assert_wait::<Wait<OrError>>();
    assert_wait::<Wait<OrNever>>();
}

#[tokio::test(start_paused = true)]
async fn a_wait_says_what_it_waits_for() {
    within(async {
        let home = Home::start().await;
        let condition: Condition = PORCH.on().and(PORCH_MOTION.off());
        let wait = home
            .states
            .wait_until(condition.clone())
            .for_at_least(MINUTE);
        assert_eq!(wait.condition().to_string(), condition.to_string());
        assert_eq!(
            wait.condition().to_string(),
            "all(on(light.porch), off(binary_sensor.porch_motion))"
        );
        // And the level right now, without waiting.
        assert!(!home.states.holds(&condition));
        assert!(home.states.holds(&PORCH.off().and(PORCH_MOTION.off())));
        assert!(home.client.close_reason().is_none());
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// Corners found in review
// -----------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn an_edge_that_is_true_at_the_start_is_met_by_off_and_on_in_one_frame() {
    within(async {
        let mut home = Home::start().await;
        home.turn("binary_sensor.porch_motion", "on").await;
        let mut edge = home.states.wait_until_next(PORCH_MOTION.on());
        let mut held = home
            .states
            .wait_until_next(PORCH_MOTION.on())
            .for_at_least(SECOND);
        assert_eq!(poll_once(&mut edge), None);
        home.frame(&[
            turns("binary_sensor.porch_motion", "off"),
            turns("binary_sensor.porch_motion", "on"),
        ])
        .await;
        assert_eq!(poll_once(&mut edge), Some(Ok(())));
        assert_eq!(poll_once(&mut held), None);
        let from = Instant::now();
        assert_eq!(held.await, Ok(()));
        assert_eq!(Instant::now(), from + SECOND);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_entity_removed_during_a_hold_breaks_it_and_the_edge_wait_ends_with_the_feed() {
    within(async {
        let mut home = Home::start().await;
        let held = spawn(home.states.wait_until(PORCH.off()).for_at_least(MINUTE));
        let edge = spawn(home.states.wait_until_next(PORCH.on()));
        tokio::time::sleep(30 * SECOND).await;
        home.frame(&[json!({"r": ["light.porch"]})]).await;
        tokio::time::sleep(HOUR).await;
        assert!(!held.is_finished());
        let (_states, reason) = home.hang_up().await;
        assert_eq!(held.await.expect("task").0, Err(reason.clone()));
        assert_eq!(edge.await.expect("task").0, Err(reason));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_condition_that_panics_does_not_leave_a_listener_behind() {
    within(async {
        let home = Home::start().await;
        let boom = when(PORCH, |_| -> bool { panic!("a bug in the closure") });
        let states = home.states.clone();
        let result = tokio::spawn(async move { states.wait_until(boom).await }).await;
        assert!(result.expect_err("the closure panicked").is_panic());
        // The cache and the feed are fine.
        assert!(home.states.holds(&PORCH.off()));
        assert_eq!(home.states.wait_until(PORCH.off()).await, Ok(()));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_hold_of_nothing_on_an_edge_is_met_by_the_step() {
    within(async {
        let mut home = Home::start().await;
        let edge = spawn(
            home.states
                .wait_until_next(PORCH.on())
                .for_at_least(Duration::ZERO),
        );
        home.frame(&[turns("light.porch", "on"), turns("light.porch", "off")])
            .await;
        assert_eq!(edge.await.expect("task").0, Ok(()));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_select_loop_loses_no_change_and_no_hold() {
    within(async {
        let mut home = Home::start().await;
        let mut held = home
            .states
            .wait_until(PORCH_MOTION.on())
            .for_at_least(MINUTE);
        let mut ticks = 0;
        let started = Instant::now();
        let mut flap = tokio::time::interval(10 * SECOND);
        flap.tick().await;
        home.turn("binary_sensor.porch_motion", "on").await;
        loop {
            tokio::select! {
                result = &mut held => { assert_eq!(result, Ok(())); break; }
                _ = flap.tick() => { ticks += 1; }
            }
        }
        assert_eq!(Instant::now(), started + MINUTE);
        assert!((5..=6).contains(&ticks), "{ticks} ticks");
    })
    .await;
}
