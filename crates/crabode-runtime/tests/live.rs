//! `LiveStates` against a scripted Home Assistant: a real WebSocket server inside the test,
//! over an in-memory pipe. Every entity and value is made up.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    clippy::float_cmp
)]

use std::future::Future;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crabode_client::{CallError, Client, ClientOptions, CloseReason, Lagged, Refusal};
use crabode_runtime::cache::{CacheError, Change, EntryProblem};
use crabode_runtime::entity::{EntityId, Light, Sensor};
use crabode_runtime::live::{Changes, FeedEnd, Watch};
use crabode_runtime::{Error, LiveStates, StateView};
use futures_util::StreamExt;
use serde_json::{Value, json};

use support::{FakeHa, event, refusal, success};

/// The scripted server: the idea of the helper in `crabode-client`'s tests, cut down to what
/// these tests need.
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
        /// A client and its server, authenticated, over an in-memory pipe.
        pub(crate) async fn connect() -> (Client, FakeHa) {
            Self::connect_with(ClientOptions::default()).await
        }

        /// Like [`connect`](Self::connect), with settings.
        pub(crate) async fn connect_with(options: ClientOptions) -> (Client, FakeHa) {
            let (client_end, server_end) = tokio::io::duplex(64 * 1024);
            let server = async {
                let ws = tokio_tungstenite::accept_async(server_end)
                    .await
                    .expect("the WebSocket handshake");
                let mut ha = FakeHa { ws };
                ha.authenticate().await;
                ha
            };
            let (client, ha) = tokio::join!(
                Client::connect_over_with(client_end, TOKEN, options),
                server
            );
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

        /// Waits for `subscribe_entities` and returns its id, without answering.
        pub(crate) async fn expect_subscribe_entities(&mut self) -> u64 {
            let command = self.receive().await;
            assert_eq!(command["type"], "subscribe_entities");
            // All entities: no filter.
            assert_eq!(command.as_object().expect("an object").len(), 2);
            command["id"].as_u64().expect("an id")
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

    pub(crate) fn refusal(id: u64, code: &str, message: &str) -> Value {
        json!({
            "id": id,
            "type": "result",
            "success": false,
            "error": {"code": code, "message": message},
        })
    }

    pub(crate) fn event(id: u64, payload: Value) -> Value {
        json!({"id": id, "type": "event", "event": payload})
    }
}

const PORCH: Light = Light::new("light.porch");
const GARAGE: Light = Light::new("light.garage");
const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");

/// The time a test gets.
const LIMIT: Duration = Duration::from_secs(20);

/// Runs a test with a time limit, so that a regression fails instead of hanging.
async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, test)
        .await
        .expect("the test did not finish in time")
}

fn snapshot() -> Value {
    json!({"a": {
        "light.porch": {
            "s": "off",
            "a": {"friendly_name": "Porch"},
            "c": "01JFAAAAAAAAAAAAAAAAAAAAAA",
            "lc": 1_797_500_000.0,
        },
        "sensor.attic_temperature": {
            "s": "17.5",
            "a": {"unit_of_measurement": "°C"},
            "c": "01JFBBBBBBBBBBBBBBBBBBBBBB",
            "lc": 1_797_500_001.0,
        },
    }})
}

/// The porch light turns on or off at second `n`.
fn porch_turns(state: &str, n: u32) -> Value {
    json!({"c": {"light.porch": {"+": {
        "s": state, "lc": 1_797_500_100.0 + f64::from(n), "c": "01JFCCCCCCCCCCCCCCCCCCCCCC",
    }}}})
}

/// The attic temperature at second `n`.
fn attic_reads(temperature: f64, n: u32) -> Value {
    json!({"c": {"sensor.attic_temperature": {"+": {
        "s": temperature.to_string(), "lc": 1_797_500_100.0 + f64::from(n), "c": "01JFDDDDDDDDDDDDDDDDDDDDDD",
    }}}})
}

/// Starts `LiveStates` against a server that answers with [`snapshot`]. Returns the id of
/// the subscription too.
async fn start() -> (LiveStates, FakeHa, Client, u64) {
    start_with(ClientOptions::default()).await
}

/// Like [`start`], with settings.
async fn start_with(options: ClientOptions) -> (LiveStates, FakeHa, Client, u64) {
    let (client, mut ha) = FakeHa::connect_with(options).await;
    let (states, id) = tokio::join!(LiveStates::start(&client), async {
        let id = ha.expect_subscribe_entities().await;
        ha.send(success(id, Value::Null)).await;
        ha.send(event(id, snapshot())).await;
        id
    });
    (states.expect("starting"), ha, client, id)
}

/// The next change of a stream that must have one.
async fn next(changes: &mut Changes) -> Change {
    match changes.next().await {
        Some(Ok(change)) => change,
        Some(Err(lagged)) => panic!("the reader lagged: {lagged:?}"),
        None => panic!("the feed is live, but it ended: {:?}", changes.end_reason()),
    }
}

/// The attic temperatures of the next `count` changes.
async fn temperatures(changes: &mut Changes, count: usize) -> Vec<f64> {
    let mut seen = Vec::new();
    for _ in 0..count {
        let change = next(changes).await;
        assert_eq!(change.entity, ATTIC_TEMPERATURE.id());
        let state = &change.new.as_ref().expect("a new state").state;
        seen.push(state.parse().expect("a number"));
    }
    seen
}

#[tokio::test]
async fn the_snapshot_is_there_when_start_returns() {
    within(async {
        let (states, _ha, _client, _id) = start().await;
        assert!(!states.is_stale());
        assert_eq!(states.end_reason(), None);
        assert_eq!(states.read(crabode_runtime::StateCache::len), 2);
        assert!(
            states
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off)
        );
        assert!(states.get(GARAGE).is_missing());
        assert!(
            states
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 17.5)
        );
        let raw = states.get_raw(PORCH.id()).expect("the porch light");
        assert_eq!(raw.friendly_name(), Some("Porch"));
        assert!(states.get_raw(GARAGE.id()).is_none());
    })
    .await;
}

#[tokio::test]
async fn diffs_update_the_cache_and_arrive_as_changes() {
    within(async {
        let (states, mut ha, _client, id) = start().await;
        let mut changes = states.changes();

        ha.send(event(id, porch_turns("on", 1))).await;
        let change = next(&mut changes).await;
        assert_eq!(change.entity, PORCH.id());
        assert!(change.state_changed());
        assert_eq!(change.old.as_ref().expect("the old state").state, "off");
        assert_eq!(change.new.as_ref().expect("the new state").state, "on");
        // The cache has the change by the time the stream hands it out.
        assert!(states.get(PORCH).is_and(crabode_runtime::state::LightState::is_on));
        assert_eq!(states.get_raw(PORCH.id()), change.new);

        // An addition, an attribute change and a removal.
        ha.send(event(
            id,
            json!({"a": {"light.garage": {
                "s": "on", "a": {"brightness": 40}, "c": "01JFEEEEEEEEEEEEEEEEEEEEEE", "lc": 1_797_500_200.0,
            }}}),
        ))
        .await;
        let change = next(&mut changes).await;
        assert_eq!(change.entity, GARAGE.id());
        assert!(change.is_addition());
        assert_eq!(states.read(crabode_runtime::StateCache::len), 3);

        ha.send(event(
            id,
            json!({"c": {"light.garage": {"+": {"lu": 1_797_500_201.0, "a": {"brightness": 80}}}}}),
        ))
        .await;
        let change = next(&mut changes).await;
        assert!(change.only_attributes_changed());
        assert_eq!(
            states.get(GARAGE).value().and_then(crabode_runtime::state::LightState::brightness),
            Some(80)
        );

        ha.send(event(id, json!({"r": ["light.garage"]}))).await;
        let change = next(&mut changes).await;
        assert!(change.is_removal());
        assert!(states.get(GARAGE).is_missing());
        assert!(!states.is_stale());
    })
    .await;
}

#[tokio::test]
async fn every_subscriber_sees_every_change_since_it_subscribed() {
    within(async {
        let (states, mut ha, _client, id) = start().await;
        let mut first = states.changes();
        let mut second = states.clone().changes();

        ha.send(event(id, attic_reads(18.0, 1))).await;
        ha.send(event(id, attic_reads(18.5, 2))).await;
        // Both have the first two; reading one does not take from the other.
        assert_eq!(temperatures(&mut first, 2).await, [18.0, 18.5]);

        // A subscriber that comes later starts from here.
        let mut third = states.changes();
        assert_eq!(third.end_reason(), None);

        ha.send(event(id, attic_reads(19.0, 3))).await;
        ha.send(event(id, attic_reads(19.5, 4))).await;
        assert_eq!(temperatures(&mut third, 2).await, [19.0, 19.5]);
        assert_eq!(temperatures(&mut first, 2).await, [19.0, 19.5]);
        // The second was not read all along and has all four, in order.
        assert_eq!(temperatures(&mut second, 4).await, [18.0, 18.5, 19.0, 19.5]);

        // As a `Stream`.
        ha.send(event(id, attic_reads(20.0, 5))).await;
        let change = StreamExt::next(&mut second)
            .await
            .expect("a change")
            .expect("not lagged");
        assert_eq!(change.new.expect("a new state").state, "20");
    })
    .await;
}

#[tokio::test]
async fn a_reader_that_does_not_read_does_not_hold_up_the_cache() {
    within(async {
        let (states, mut ha, _client, id) = start().await;
        let mut idle = states.changes();
        let mut reader = states.changes();
        // A reader that went away is forgotten.
        drop(states.changes());

        const EVENTS: u32 = 500;
        for n in 1..=EVENTS {
            ha.send(event(id, attic_reads(f64::from(n), n))).await;
        }
        // The cache gets there while `idle` has not read a thing.
        for _ in 0..EVENTS {
            next(&mut reader).await;
        }
        assert!(
            states
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == f64::from(EVENTS))
        );
        // And `idle` has lost nothing.
        let seen = temperatures(&mut idle, EVENTS as usize).await;
        let expected: Vec<f64> = (1..=EVENTS).map(f64::from).collect();
        assert_eq!(seen, expected);
    })
    .await;
}

#[tokio::test]
async fn coalesced_frames_are_applied_in_order() {
    within(async {
        // The answer to the subscription and the snapshot in one frame.
        let (client, mut ha) = FakeHa::connect().await;
        let (states, id) = tokio::join!(LiveStates::start(&client), async {
            let id = ha.expect_subscribe_entities().await;
            ha.send(json!([success(id, Value::Null), event(id, snapshot())]))
                .await;
            id
        });
        let states = states.expect("starting");
        assert_eq!(states.read(crabode_runtime::StateCache::len), 2);

        // Three events in one frame.
        let mut changes = states.changes();
        ha.send(json!([
            event(id, porch_turns("on", 1)),
            event(id, attic_reads(21.0, 2)),
            event(id, porch_turns("off", 3)),
        ]))
        .await;
        let seen: Vec<(EntityId, String)> = [
            next(&mut changes).await,
            next(&mut changes).await,
            next(&mut changes).await,
        ]
        .into_iter()
        .map(|change| {
            (
                change.entity,
                change.new.expect("a new state").state.clone(),
            )
        })
        .collect();
        assert_eq!(
            seen,
            [
                (PORCH.id(), "on".to_owned()),
                (ATTIC_TEMPERATURE.id(), "21".to_owned()),
                (PORCH.id(), "off".to_owned()),
            ]
        );
        assert!(
            states
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off)
        );
    })
    .await;
}

/// A connection whose queues hold `limit` items.
fn limited(limit: usize) -> ClientOptions {
    ClientOptions::default().with_queue_limit(NonZeroUsize::new(limit).expect("not zero"))
}

/// The porch light and the attic temperature change in one event, at second `n`.
fn both_change(porch: &str, temperature: f64, n: u32) -> Value {
    json!({"c": {
        "light.porch": {"+": {
            "s": porch, "lc": 1_797_500_100.0 + f64::from(n), "c": "01JFCCCCCCCCCCCCCCCCCCCCCC",
        }},
        "sensor.attic_temperature": {"+": {
            "s": temperature.to_string(), "lc": 1_797_500_100.0 + f64::from(n), "c": "01JFDDDDDDDDDDDDDDDDDDDDDD",
        }},
    }})
}

/// Waits until the cache shows the attic at `temperature`.
async fn attic_at(states: &LiveStates, temperature: f64) {
    while !states
        .get(ATTIC_TEMPERATURE)
        .is_and(|attic| *attic.value() == temperature)
    {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_changes_stream_that_falls_behind_is_told_how_many_it_missed() {
    within(async {
        let (states, mut ha, _client, id) = start_with(limited(1)).await;
        let mut changes = states.changes();
        ha.send(event(id, both_change("on", 18.0, 1))).await;
        attic_at(&states, 18.0).await;

        assert_eq!(next(&mut changes).await.entity, PORCH.id());
        assert_eq!(changes.next().await, Some(Err(Lagged { missed: 1 })));
        // It carries on with the changes after the gap.
        ha.send(event(id, attic_reads(19.0, 2))).await;
        assert_eq!(temperatures(&mut changes, 1).await, [19.0]);
        assert!(!states.is_stale(), "the feed itself kept up");
    })
    .await;
}

#[tokio::test]
async fn a_watch_that_falls_behind_moves_its_view_to_the_cache() {
    within(async {
        let (states, mut ha, _client, id) = start_with(limited(1)).await;
        let mut watch = states.watch([PORCH.id(), ATTIC_TEMPERATURE.id()]);
        // Each event applied before the next: the feed's own queue holds one.
        ha.send(event(id, both_change("on", 18.0, 1))).await;
        attic_at(&states, 18.0).await;
        ha.send(event(id, both_change("off", 18.5, 2))).await;
        attic_at(&states, 18.5).await;

        let porch_on = watch.next().await.expect("live").expect("not lagged");
        assert_eq!(porch_on.entity, PORCH.id());
        assert!(
            watch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        assert!(
            watch
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 17.5)
        );

        assert_eq!(watch.next().await, Some(Err(Lagged { missed: 3 })));
        assert!(
            watch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off)
        );
        assert!(
            watch
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 18.5)
        );

        ha.send(event(id, attic_reads(19.0, 3))).await;
        let change = watch.next().await.expect("live").expect("not lagged");
        assert_eq!(change.new.expect("a new state").state, "19");
        assert!(
            watch
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 19.0)
        );
    })
    .await;
}

#[tokio::test]
async fn a_watch_without_its_gaps_skips_the_lag_with_its_view_caught_up() {
    within(async {
        let (states, mut ha, _client, id) = start_with(limited(1)).await;
        let mut watch = states
            .watch([PORCH.id(), ATTIC_TEMPERATURE.id()])
            .skip_lagged("porch and attic");
        ha.send(event(id, both_change("on", 18.0, 1))).await;
        attic_at(&states, 18.0).await;
        ha.send(event(id, both_change("off", 18.5, 2))).await;
        attic_at(&states, 18.5).await;

        let porch_on = watch.next().await.expect("live");
        assert_eq!(porch_on.entity, PORCH.id());

        ha.send(event(id, attic_reads(19.0, 3))).await;
        let change = watch.next().await.expect("live");
        assert_eq!(
            change.new.expect("a new state").state,
            "19",
            "the three that were missed are skipped"
        );
        assert!(
            watch
                .get_ref()
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off),
            "the view caught up over the gap"
        );
        assert!(
            watch
                .get_ref()
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 19.0)
        );
    })
    .await;
}

#[tokio::test]
async fn a_watch_catching_up_drops_the_changes_it_held_and_counts_them() {
    within(async {
        let (states, mut ha, _client, id) = start_with(limited(1)).await;
        let mut watch = states.watch([PORCH.id(), ATTIC_TEMPERATURE.id()]);
        ha.send(event(id, both_change("on", 18.0, 1))).await;
        attic_at(&states, 18.0).await;
        assert_eq!(
            watch
                .next()
                .await
                .expect("live")
                .expect("not lagged")
                .entity,
            PORCH.id()
        );
        // The gap is still unread when the next change arrives behind it.
        ha.send(event(id, attic_reads(19.0, 2))).await;
        attic_at(&states, 19.0).await;

        assert_eq!(watch.next().await, Some(Err(Lagged { missed: 2 })));
        assert!(
            watch
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 19.0)
        );
        ha.send(event(id, porch_turns("off", 3))).await;
        let change = watch.next().await.expect("live").expect("not lagged");
        assert_eq!(change.entity, PORCH.id());
        assert!(
            watch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off)
        );
    })
    .await;
}

#[tokio::test]
async fn the_feed_ends_when_it_falls_behind_home_assistant() {
    within(async {
        let (states, mut ha, _client, id) = start_with(limited(1)).await;
        let mut changes = states.changes();
        // One frame: the connection queues all three before the feed can take any.
        ha.send(json!([
            event(id, attic_reads(18.0, 1)),
            event(id, attic_reads(19.0, 2)),
            event(id, attic_reads(20.0, 3)),
        ]))
        .await;

        assert_eq!(states.ended().await, FeedEnd::Lagged(Lagged { missed: 2 }));
        assert!(states.is_stale());
        assert!(
            states
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 18.0),
            "the cache stops before the gap"
        );
        assert_eq!(temperatures(&mut changes, 1).await, [18.0]);
        assert_eq!(changes.next().await, None);
    })
    .await;
}

#[tokio::test]
async fn the_feed_ends_when_the_server_closes() {
    within(async {
        let (states, mut ha, client, id) = start().await;
        let mut changes = states.changes();
        ha.send(event(id, porch_turns("on", 1))).await;
        ha.close().await;

        assert_eq!(
            states.ended().await,
            FeedEnd::Closed(CloseReason::PeerClosed)
        );
        assert!(states.is_stale());
        assert_eq!(
            states.end_reason(),
            Some(FeedEnd::Closed(CloseReason::PeerClosed))
        );
        assert_eq!(client.closed().await, CloseReason::PeerClosed);
        // Asking again gives the same answer, from any clone.
        assert_eq!(
            states.clone().ended().await,
            FeedEnd::Closed(CloseReason::PeerClosed)
        );

        // What was applied before the end is still handed out, then the stream ends.
        assert!(next(&mut changes).await.state_changed());
        assert_eq!(changes.next().await, None);
        assert_eq!(changes.next().await, None);
        // A stream that starts after the end ends at once.
        assert_eq!(states.changes().next().await, None);

        // Reads still answer, with the last state that was known.
        assert!(
            states
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        assert_eq!(states.read(crabode_runtime::StateCache::len), 2);
    })
    .await;
}

#[tokio::test]
async fn the_feed_ends_when_the_client_is_closed() {
    within(async {
        let (states, _ha, client, _id) = start().await;
        client.close();
        assert_eq!(
            states.ended().await,
            FeedEnd::Closed(CloseReason::Requested)
        );
        assert!(states.is_stale());
        assert!(
            states
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off)
        );
    })
    .await;
}

#[tokio::test]
async fn an_event_that_cannot_be_applied_ends_the_feed() {
    within(async {
        let (states, mut ha, client, id) = start().await;
        let mut changes = states.changes();
        ha.send(event(id, porch_turns("on", 1))).await;
        // Malformed, with a well-formed part that must not be applied either.
        ha.send(event(
            id,
            json!({
                "a": {"light.garage": {"s": "on", "lc": 1_797_500_300.0}},
                "c": {"light.porch": {"+": {"s": "PRIVATE-VALUE", "lc": "PRIVATE-VALUE"}}},
            }),
        ))
        .await;

        let end = states.ended().await;
        let expected = CacheError::Entity {
            entity: PORCH.id(),
            problem: EntryProblem::WrongType {
                field: "lc",
                expected: "a number",
            },
        };
        assert_eq!(end, FeedEnd::Malformed(expected));
        assert!(!format!("{end} {end:?}").contains("PRIVATE-VALUE"));
        assert!(end.to_string().contains("light.porch"));
        assert!(states.is_stale());

        // The cache stopped before that event.
        assert!(
            states
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        assert!(states.get(GARAGE).is_missing());
        assert!(next(&mut changes).await.state_changed());
        assert_eq!(changes.next().await, None);

        // It is the feed that ended, not the connection: the subscription is given back.
        let unsubscribe = ha.receive().await;
        assert_eq!(unsubscribe["type"], "unsubscribe_events");
        assert_eq!(unsubscribe["subscription"], id);
        assert_eq!(client.close_reason(), None);
    })
    .await;
}

#[tokio::test]
async fn dropping_every_handle_unsubscribes() {
    within(async {
        let (states, mut ha, client, id) = start().await;
        let clone = states.clone();
        let changes = states.changes();
        drop(states);
        drop(clone);

        // A stream alone keeps the feed going.
        let mut changes = changes;
        ha.send(event(id, porch_turns("on", 1))).await;
        assert!(next(&mut changes).await.state_changed());

        drop(changes);
        let unsubscribe = ha.receive().await;
        assert_eq!(unsubscribe["type"], "unsubscribe_events");
        assert_eq!(unsubscribe["subscription"], id);
        // The connection is the caller's, and stays.
        assert_eq!(client.close_reason(), None);
    })
    .await;
}

#[tokio::test]
async fn start_fails_when_the_subscription_is_refused() {
    within(async {
        let (client, mut ha) = FakeHa::connect().await;
        let (states, ()) = tokio::join!(LiveStates::start(&client), async {
            let id = ha.expect_subscribe_entities().await;
            ha.send(refusal(id, "unauthorized", "Not allowed")).await;
        });
        let error = states.expect_err("the subscription was refused");
        assert_eq!(
            error,
            Error::Subscribe(CallError::Refused(Refusal::new(
                "unauthorized",
                "Not allowed"
            )))
        );
    })
    .await;
}

#[tokio::test]
async fn start_fails_when_the_connection_ends_before_the_snapshot() {
    within(async {
        let (client, mut ha) = FakeHa::connect().await;
        let (states, ()) = tokio::join!(LiveStates::start(&client), async {
            let id = ha.expect_subscribe_entities().await;
            ha.send(success(id, Value::Null)).await;
            ha.close().await;
        });
        let error = states.expect_err("no snapshot arrived");
        assert_eq!(error, Error::Closed(CloseReason::PeerClosed));

        // And on a connection that has already ended, nothing is sent.
        let error = LiveStates::start(&client)
            .await
            .expect_err("the connection has ended");
        assert_eq!(error, Error::Subscribe(CallError::NotSent));
    })
    .await;
}

#[tokio::test]
async fn start_fails_on_a_malformed_snapshot() {
    within(async {
        let (client, mut ha) = FakeHa::connect().await;
        let (states, id) = tokio::join!(LiveStates::start(&client), async {
            let id = ha.expect_subscribe_entities().await;
            ha.send(success(id, Value::Null)).await;
            ha.send(event(
                id,
                json!({"a": {"light.porch": {"s": "PRIVATE-VALUE", "a": {}, "c": "01JF"}}}),
            ))
            .await;
            id
        });
        let error = states.expect_err("the snapshot is malformed");
        assert_eq!(
            error,
            Error::Snapshot(CacheError::Entity {
                entity: PORCH.id(),
                problem: EntryProblem::Missing { field: "lc" },
            })
        );
        assert!(!format!("{error} {error:?}").contains("PRIVATE-VALUE"));
        // The subscription is given back.
        let unsubscribe = ha.receive().await;
        assert_eq!(unsubscribe["type"], "unsubscribe_events");
        assert_eq!(unsubscribe["subscription"], id);
    })
    .await;
}

#[tokio::test]
async fn a_panic_in_a_reader_leaves_the_cache_usable() {
    within(async {
        let (states, mut ha, _client, id) = start().await;
        let mut changes = states.changes();

        let reader = states.clone();
        let panicked = tokio::task::spawn_blocking(move || {
            reader.read(|_| panic!("a reader's own bug"));
        })
        .await;
        assert!(panicked.is_err());

        ha.send(event(id, porch_turns("on", 1))).await;
        assert!(next(&mut changes).await.state_changed());
        assert!(
            states
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// A change for an entity that was not in the snapshot
// -----------------------------------------------------------------------------------------

#[tokio::test]
async fn a_change_for_an_entity_that_is_not_in_the_cache_does_not_end_the_feed() {
    within(async {
        let (states, mut ha, client, id) = start().await;
        let mut changes = states.changes();
        assert_eq!(states.skipped_changes(), 0);
        assert_eq!(states.skipped_entities(), [] as [EntityId; 0]);

        // Home Assistant left `sensor.cellar_humidity` out of the snapshot (its state could
        // not be written as JSON) and sends its changes all the same, here twice, the
        // second time next to a change that can be applied.
        let orphan = |n: u32| {
            json!({"+": {"s": n.to_string(), "lc": 1_797_500_100.0 + f64::from(n), "c": "01JFEEEEEEEEEEEEEEEEEEEEEE"}})
        };
        ha.send(event(id, json!({"c": {"sensor.cellar_humidity": orphan(1)}})))
            .await;
        ha.send(event(
            id,
            json!({"c": {
                "sensor.cellar_humidity": orphan(2),
                "light.porch": {"+": {"s": "on", "lc": 1_797_500_102.0, "c": "01JFCCCCCCCCCCCCCCCCCCCCCC"}},
            }}),
        ))
        .await;
        ha.send(event(id, json!({"c": {"valve.garden_sprinkler": orphan(3)}})))
            .await;
        ha.send(event(id, attic_reads(19.0, 4))).await;

        // Only the changes that could be applied come out, and the feed goes on.
        let change = next(&mut changes).await;
        assert_eq!(change.entity, PORCH.id());
        assert_eq!(temperatures(&mut changes, 1).await, [19.0]);
        assert!(states.get(PORCH).is_and(crabode_runtime::state::LightState::is_on));
        assert!(!states.is_stale());
        assert_eq!(states.end_reason(), None);
        assert_eq!(client.close_reason(), None);

        // Counted per change, and each entity named once, in the order they came up.
        assert_eq!(states.skipped_changes(), 3);
        assert_eq!(
            states.skipped_entities(),
            [
                EntityId::new("sensor.cellar_humidity"),
                EntityId::new("valve.garden_sprinkler")
            ]
        );
        assert!(
            states
                .get(Sensor::<f64>::new("sensor.cellar_humidity"))
                .is_missing()
        );
        assert_eq!(states.read(crabode_runtime::StateCache::len), 2);
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// Watch
// -----------------------------------------------------------------------------------------

/// A condition over a view: the porch light is on while the attic is below 20 degrees.
fn porch_on_and_attic_cold(states: &impl StateView) -> bool {
    states
        .get(PORCH)
        .is_and(crabode_runtime::state::LightState::is_on)
        && states
            .get(ATTIC_TEMPERATURE)
            .is_and(|attic| *attic.value() < 20.0)
}

/// The next change of a watch that must have one.
async fn step(watch: &mut Watch) -> Change {
    match watch.next().await {
        Some(Ok(change)) => change,
        Some(Err(lagged)) => panic!("the watch lagged: {lagged:?}"),
        None => panic!("the feed is live, but it ended: {:?}", watch.end_reason()),
    }
}

#[tokio::test]
async fn a_watch_starts_with_the_states_as_they_are() {
    within(async {
        let (states, mut ha, _client, id) = start().await;
        let mut seen = states.changes();
        ha.send(event(id, porch_turns("on", 1))).await;
        next(&mut seen).await;

        let watch = states.watch([PORCH.id(), ATTIC_TEMPERATURE.id()]);
        assert!(
            watch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        assert!(
            watch
                .view()
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 17.5)
        );
        assert_eq!(watch.view().len(), 2);
        assert!(porch_on_and_attic_cold(watch.view()));
        assert_eq!(watch.end_reason(), None);

        let everything = states.watch_all();
        assert_eq!(everything.view().len(), 2);
        assert_eq!(
            everything.view().get_raw(PORCH.id()),
            states.get_raw(PORCH.id()).as_ref()
        );
        // A watch on nothing sees nothing.
        let nothing = states.watch([]);
        assert!(nothing.view().is_empty());
    })
    .await;
}

#[tokio::test]
async fn a_watch_hears_only_about_its_entities() {
    within(async {
        let (states, mut ha, _client, id) = start().await;
        let mut porch = states.watch([PORCH.id()]);
        let mut all = states.watch_all();
        // The attic is not watched: not in the view, however it reads in the cache.
        assert!(porch.get(ATTIC_TEMPERATURE).is_missing());
        assert_eq!(porch.view().len(), 1);

        for n in 1..=3 {
            ha.send(event(id, attic_reads(18.0 + f64::from(n), n)))
                .await;
        }
        ha.send(event(id, porch_turns("on", 4))).await;
        ha.send(event(id, attic_reads(25.0, 5))).await;

        // `all` gets the five changes; `porch` only its own, first thing.
        for _ in 0..5 {
            step(&mut all).await;
        }
        let change = step(&mut porch).await;
        assert_eq!(change.entity, PORCH.id());
        assert!(change.state_changed());
        assert!(
            porch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        assert!(porch.get(ATTIC_TEMPERATURE).is_missing());
        assert_eq!(porch.view().len(), 1);
        assert!(
            all.get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 25.0)
        );

        // Nothing else is waiting for `porch`: the next thing it gets is the next porch
        // change, not one of the attic's.
        ha.send(event(id, attic_reads(26.0, 6))).await;
        ha.send(event(id, porch_turns("off", 7))).await;
        let change = step(&mut porch).await;
        assert_eq!(change.entity, PORCH.id());
        assert_eq!(change.new.expect("a new state").state, "off");
    })
    .await;
}

#[tokio::test]
async fn a_watch_follows_an_entity_that_comes_and_goes() {
    within(async {
        let (states, mut ha, _client, id) = start().await;
        let mut watch = states.watch([GARAGE.id()]);
        assert!(watch.get(GARAGE).is_missing());
        assert!(watch.view().is_empty());

        ha.send(event(
            id,
            json!({"a": {"light.garage": {"s": "on", "a": {"brightness": 40}, "c": "01JFEEEEEEEEEEEEEEEEEEEEEE", "lc": 1_797_500_200.0}}}),
        ))
        .await;
        let change = step(&mut watch).await;
        assert!(change.is_addition());
        assert!(watch.get(GARAGE).is_and(|garage| garage.brightness() == Some(40)));

        ha.send(event(id, json!({"r": ["light.garage"]}))).await;
        let change = step(&mut watch).await;
        assert!(change.is_removal());
        assert!(watch.get(GARAGE).is_missing());
        assert!(watch.view().is_empty());
    })
    .await;
}

#[tokio::test]
async fn a_pulse_in_one_frame_is_two_steps_with_a_consistent_view_at_each() {
    within(async {
        let (states, mut ha, _client, id) = start().await;
        let mut watch = states.watch([PORCH.id(), ATTIC_TEMPERATURE.id()]);
        let mut seen = states.changes();
        assert!(!porch_on_and_attic_cold(watch.view()));

        // On, the attic warms up, and off again: all in one frame.
        ha.send(json!([
            event(id, porch_turns("on", 1)),
            event(id, attic_reads(21.0, 2)),
            event(id, porch_turns("off", 3)),
        ]))
        .await;
        // The live cache is at the end of the frame before the watch has read a thing.
        for _ in 0..3 {
            next(&mut seen).await;
        }
        assert!(
            states
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off)
        );
        assert!(
            states
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 21.0)
        );
        // The watch has not moved.
        assert!(
            watch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off)
        );
        assert!(
            watch
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 17.5)
        );

        // Step one: the light is on, and the attic is as it was at that moment. The
        // condition holds here, and only here; the live cache never showed it.
        let change = step(&mut watch).await;
        assert!(
            change
                .transition(PORCH)
                .is_some_and(|(_, now)| now.is_and(crabode_runtime::state::LightState::is_on))
        );
        assert!(
            watch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        assert!(
            watch
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 17.5)
        );
        assert!(porch_on_and_attic_cold(watch.view()));
        assert!(!states.read(porch_on_and_attic_cold));
        assert_eq!(watch.view().get_raw(PORCH.id()), change.new.as_ref());

        // Step two: the attic.
        let change = step(&mut watch).await;
        assert_eq!(change.entity, ATTIC_TEMPERATURE.id());
        assert!(
            watch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        assert!(
            watch
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 21.0)
        );
        assert!(!porch_on_and_attic_cold(watch.view()));

        // Step three: off again, and now the view is where the live cache is.
        let change = step(&mut watch).await;
        assert!(change.transition(PORCH).is_some_and(|(before, now)| {
            before.is_and(crabode_runtime::state::LightState::is_on)
                && now.is_and(crabode_runtime::state::LightState::is_off)
        }));
        assert!(
            watch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off)
        );
        assert_eq!(
            watch.view().get_raw(PORCH.id()),
            states.get_raw(PORCH.id()).as_ref()
        );
    })
    .await;
}

#[tokio::test]
async fn a_watch_is_a_stream_that_moves_its_view() {
    within(async {
        let (states, mut ha, _client, id) = start().await;
        let mut watch = states.watch([ATTIC_TEMPERATURE.id()]);
        ha.send(event(id, attic_reads(18.0, 1))).await;
        ha.send(event(id, attic_reads(19.0, 2))).await;

        let change = StreamExt::next(&mut watch)
            .await
            .expect("a change")
            .expect("not lagged");
        assert_eq!(change.new.expect("a new state").state, "18");
        assert!(
            watch
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 18.0)
        );
        let change = StreamExt::next(&mut watch)
            .await
            .expect("a change")
            .expect("not lagged");
        assert_eq!(change.new.expect("a new state").state, "19");
        assert!(
            watch
                .get(ATTIC_TEMPERATURE)
                .is_and(|attic| *attic.value() == 19.0)
        );
    })
    .await;
}

#[tokio::test]
async fn a_watch_ends_with_the_feed_and_keeps_its_last_view() {
    within(async {
        let (states, mut ha, _client, id) = start().await;
        let mut watch = states.watch([PORCH.id()]);
        ha.send(event(id, porch_turns("on", 1))).await;
        ha.close().await;
        assert_eq!(
            states.ended().await,
            FeedEnd::Closed(CloseReason::PeerClosed)
        );

        // The end is known, and the change from before it is still handed out first.
        assert_eq!(
            watch.end_reason(),
            Some(FeedEnd::Closed(CloseReason::PeerClosed))
        );
        assert!(
            watch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off)
        );
        assert!(step(&mut watch).await.state_changed());
        assert!(
            watch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        assert_eq!(watch.next().await, None);
        assert_eq!(watch.next().await, None);
        assert!(
            watch
                .get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );

        // A watch made after the end has the last known states and ends at once.
        let mut late = states.watch_all();
        assert!(
            late.get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        assert_eq!(late.view().len(), 2);
        assert_eq!(late.next().await, None);
        assert_eq!(
            late.end_reason(),
            Some(FeedEnd::Closed(CloseReason::PeerClosed))
        );
    })
    .await;
}

#[tokio::test]
async fn a_watch_alone_keeps_the_feed_going() {
    within(async {
        let (states, mut ha, client, id) = start().await;
        let mut watch = states.watch([PORCH.id()]);
        drop(states);

        ha.send(event(id, porch_turns("on", 1))).await;
        assert!(step(&mut watch).await.state_changed());

        drop(watch);
        let unsubscribe = ha.receive().await;
        assert_eq!(unsubscribe["type"], "unsubscribe_events");
        assert_eq!(unsubscribe["subscription"], id);
        assert_eq!(client.close_reason(), None);
    })
    .await;
}

/// Watches made while events pour in, on several threads: each must start exactly where
/// its view is. The first change a watch hands out starts from the state in its view (no
/// change was lost in between) and every later one starts from the one before.
///
/// The server never gets further ahead of its readers than their queues hold, so no reader
/// can lag and the feed can only end because of a bug, never because of a slow machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_watch_is_seeded_and_registered_without_a_gap() {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU32;

    /// How far the server may be ahead of the reader of every change (its queue holds 4096).
    const AHEAD_OF_ALL: u32 = 64;
    /// How far the server may be ahead of the watch under test (its queue holds 4096).
    const AHEAD_OF_WATCH: u32 = 1000;

    fn behind(sent: u32, taken: &AtomicU32) -> u32 {
        sent.saturating_sub(taken.load(Ordering::Acquire))
    }

    within(async {
        const WATCHES: u32 = 200;
        let (states, mut ha, _client, id) = start().await;
        let attic = ATTIC_TEMPERATURE.id();
        let mut all = states.changes();

        let drained = Arc::new(AtomicU32::new(0));
        let watched = Arc::new(AtomicU32::new(0));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut drain = tokio::spawn({
            let (drained, seen) = (Arc::clone(&drained), Arc::clone(&seen));
            async move {
                loop {
                    let change = next(&mut all).await;
                    assert_eq!(change.entity, ATTIC_TEMPERATURE.id());
                    let state = &change.new.as_ref().expect("a new state").state;
                    seen.lock()
                        .unwrap()
                        .push(state.parse::<f64>().expect("a number"));
                    drained.fetch_add(1, Ordering::Release);
                }
            }
        });

        // The server sends until every watch is done.
        let stop = Arc::new(AtomicBool::new(false));
        let server = tokio::spawn({
            let stop = Arc::clone(&stop);
            let (drained, watched) = (Arc::clone(&drained), Arc::clone(&watched));
            async move {
                let mut sent = 0;
                while !stop.load(Ordering::Relaxed) {
                    if behind(sent, &drained) > AHEAD_OF_ALL
                        || behind(sent, &watched) > AHEAD_OF_WATCH
                    {
                        tokio::task::yield_now().await;
                        continue;
                    }
                    sent += 1;
                    ha.send(event(id, attic_reads(f64::from(sent), sent))).await;
                    if sent % 16 == 0 {
                        tokio::task::yield_now().await;
                    }
                }
                (ha, sent)
            }
        });

        let work = async {
            for watches in 0..WATCHES {
                let mut watch = if watches % 2 == 0 {
                    states.watch([attic])
                } else {
                    states.watch_all()
                };
                for _ in 0..3 {
                    let before = watch.view().get_raw(attic).cloned();
                    let change = step(&mut watch).await;
                    assert_eq!(change.entity, attic);
                    assert_eq!(change.old, before, "a watch missed or repeated a change");
                    assert_eq!(watch.view().get_raw(attic), change.new.as_ref());
                    let number: u32 = change
                        .new
                        .as_ref()
                        .expect("a new state")
                        .state
                        .parse()
                        .unwrap();
                    watched.fetch_max(number, Ordering::Release);
                }
            }
            stop.store(true, Ordering::Relaxed);

            let (_ha, sent) = server.await.expect("the server task");
            // The plain stream saw every change, in order.
            while drained.load(Ordering::Acquire) < sent {
                tokio::task::yield_now().await;
            }
            sent
        };
        // A panic of the drain task would stall every loop above: surface it at once.
        let sent = tokio::select! {
            sent = work => sent,
            ended = &mut drain => match ended {
                Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
                other => panic!("the drain task ended before the test did: {other:?}"),
            },
        };
        drain.abort();
        let expected: Vec<f64> = (1..=sent).map(f64::from).collect();
        assert_eq!(*seen.lock().unwrap(), expected);
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// The feed task stops without reaching its end
// -----------------------------------------------------------------------------------------

#[test]
fn readers_are_released_when_the_runtime_goes_away() {
    let runtime = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime")
    };
    let first = runtime();
    let (states, _ha, _client, _id) = first.block_on(within(start()));
    let mut changes = states.changes();
    let mut watch = states.watch_all();
    assert!(!states.is_stale());

    // The feed task goes down with its runtime, in the middle of waiting for an event.
    drop(first);

    assert!(states.is_stale());
    assert_eq!(states.end_reason(), Some(FeedEnd::Stopped));
    assert_eq!(changes.end_reason(), Some(FeedEnd::Stopped));
    assert_eq!(watch.end_reason(), Some(FeedEnd::Stopped));
    // Nobody waits for good, on any runtime.
    runtime().block_on(within(async {
        assert_eq!(states.ended().await, FeedEnd::Stopped);
        assert_eq!(changes.next().await, None);
        assert_eq!(watch.next().await, None);
        assert_eq!(states.changes().next().await, None);
        assert_eq!(states.watch([PORCH.id()]).next().await, None);
    }));
    // The last known states are still there.
    assert!(
        states
            .get(PORCH)
            .is_and(crabode_runtime::state::LightState::is_off)
    );
    assert!(
        watch
            .get(PORCH)
            .is_and(crabode_runtime::state::LightState::is_off)
    );
    assert_eq!(
        FeedEnd::Stopped.to_string(),
        "the task that feeds the states stopped"
    );
}

#[tokio::test]
async fn a_changes_stream_without_its_gaps_goes_on_with_the_changes_after_them() {
    within(async {
        let (states, mut ha, _client, id) = start_with(limited(1)).await;
        let mut changes = states.changes().skip_lagged("state changes");
        ha.send(event(id, both_change("on", 18.0, 1))).await;
        attic_at(&states, 18.0).await;

        assert_eq!(
            changes.next().await.map(|change| change.entity),
            Some(PORCH.id())
        );
        // The gap is not handed out; the next change is.
        ha.send(event(id, attic_reads(19.0, 2))).await;
        assert_eq!(
            changes.next().await.map(|change| change.entity),
            Some(ATTIC_TEMPERATURE.id())
        );
    })
    .await;
}
