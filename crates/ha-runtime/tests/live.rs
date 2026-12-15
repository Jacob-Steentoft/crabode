//! `LiveStates` against a scripted Home Assistant: a real WebSocket server inside the test,
//! over an in-memory pipe. Every entity and value is made up.

use std::future::Future;
use std::time::Duration;

use futures_util::StreamExt;
use ha_client::{CallError, Client, CloseReason};
use ha_runtime::cache::{CacheError, Change, EntryProblem};
use ha_runtime::entity::{EntityId, Light, Sensor};
use ha_runtime::live::{Changes, FeedEnd};
use ha_runtime::{Error, LiveStates};
use serde_json::{Value, json};

use support::{FakeHa, event, refusal, success};

/// The scripted server: the idea of the helper in `ha-client`'s tests, cut down to what
/// these tests need.
mod support {
    use futures_util::{SinkExt, StreamExt};
    use ha_client::Client;
    use serde_json::{Value, json};
    use tokio::io::DuplexStream;
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::Message;

    const TOKEN: &str = "test-token";
    const VERSION: &str = "2026.12.0";

    /// The server side of one connection. The test says what it sends and checks what
    /// arrives.
    pub struct FakeHa {
        ws: WebSocketStream<DuplexStream>,
    }

    impl FakeHa {
        /// A client and its server, authenticated, over an in-memory pipe.
        pub async fn connect() -> (Client, FakeHa) {
            let (client_end, server_end) = tokio::io::duplex(64 * 1024);
            let server = async {
                let ws = tokio_tungstenite::accept_async(server_end)
                    .await
                    .expect("the WebSocket handshake");
                let mut ha = FakeHa { ws };
                ha.authenticate().await;
                ha
            };
            let (client, ha) = tokio::join!(Client::connect_over(client_end, TOKEN), server);
            (client.expect("connecting"), ha)
        }

        /// Sends one frame: an object, or an array of coalesced messages.
        pub async fn send(&mut self, frame: Value) {
            self.ws
                .send(Message::text(frame.to_string()))
                .await
                .expect("sending to the client");
        }

        /// The next command from the client.
        pub async fn receive(&mut self) -> Value {
            loop {
                let frame = self.ws.next().await.expect("the client hung up");
                if let Message::Text(text) = frame.expect("reading from the client") {
                    return serde_json::from_str(text.as_str()).expect("JSON from the client");
                }
            }
        }

        /// Waits for `subscribe_entities` and returns its id, without answering.
        pub async fn expect_subscribe_entities(&mut self) -> u64 {
            let command = self.receive().await;
            assert_eq!(command["type"], "subscribe_entities");
            // All entities: no filter.
            assert_eq!(command.as_object().expect("an object").len(), 2);
            command["id"].as_u64().expect("an id")
        }

        /// Closes the connection with a closing handshake.
        pub async fn close(mut self) {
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

    pub fn success(id: u64, result: Value) -> Value {
        json!({"id": id, "type": "result", "success": true, "result": result})
    }

    pub fn refusal(id: u64, code: &str, message: &str) -> Value {
        json!({
            "id": id,
            "type": "result",
            "success": false,
            "error": {"code": code, "message": message},
        })
    }

    pub fn event(id: u64, payload: Value) -> Value {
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
            "lc": 1797500000.0,
        },
        "sensor.attic_temperature": {
            "s": "17.5",
            "a": {"unit_of_measurement": "°C"},
            "c": "01JFBBBBBBBBBBBBBBBBBBBBBB",
            "lc": 1797500001.0,
        },
    }})
}

/// The porch light turns on or off at second `n`.
fn porch_turns(state: &str, n: u32) -> Value {
    json!({"c": {"light.porch": {"+": {
        "s": state, "lc": 1797500100.0 + f64::from(n), "c": "01JFCCCCCCCCCCCCCCCCCCCCCC",
    }}}})
}

/// The attic temperature at second `n`.
fn attic_reads(temperature: f64, n: u32) -> Value {
    json!({"c": {"sensor.attic_temperature": {"+": {
        "s": temperature.to_string(), "lc": 1797500100.0 + f64::from(n), "c": "01JFDDDDDDDDDDDDDDDDDDDDDD",
    }}}})
}

/// Starts `LiveStates` against a server that answers with [`snapshot`]. Returns the id of
/// the subscription too.
async fn start() -> (LiveStates, FakeHa, Client, u64) {
    let (client, mut ha) = FakeHa::connect().await;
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
    changes.next().await.expect("the feed is live")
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
        assert_eq!(states.read(|cache| cache.len()), 2);
        assert!(states.get(PORCH).is_and(|porch| porch.is_off()));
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
        assert!(states.get(PORCH).is_and(|porch| porch.is_on()));
        assert_eq!(states.get_raw(PORCH.id()), change.new);

        // An addition, an attribute change and a removal.
        ha.send(event(
            id,
            json!({"a": {"light.garage": {
                "s": "on", "a": {"brightness": 40}, "c": "01JFEEEEEEEEEEEEEEEEEEEEEE", "lc": 1797500200.0,
            }}}),
        ))
        .await;
        let change = next(&mut changes).await;
        assert_eq!(change.entity, GARAGE.id());
        assert!(change.is_addition());
        assert_eq!(states.read(|cache| cache.len()), 3);

        ha.send(event(
            id,
            json!({"c": {"light.garage": {"+": {"lu": 1797500201.0, "a": {"brightness": 80}}}}}),
        ))
        .await;
        let change = next(&mut changes).await;
        assert!(change.only_attributes_changed());
        assert_eq!(
            states.get(GARAGE).value().and_then(|garage| garage.brightness()),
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

        // A subscriber that comes later starts from here, and reads the state as it is.
        let (seen, mut third) = states.changes_with(|cache| {
            let attic = cache.get(ATTIC_TEMPERATURE);
            attic.into_value().map(|attic| attic.into_value())
        });
        assert_eq!(seen, Some(18.5));

        ha.send(event(id, attic_reads(19.0, 3))).await;
        ha.send(event(id, attic_reads(19.5, 4))).await;
        assert_eq!(temperatures(&mut third, 2).await, [19.0, 19.5]);
        assert_eq!(temperatures(&mut first, 2).await, [19.0, 19.5]);
        // The second was not read all along and has all four, in order.
        assert_eq!(temperatures(&mut second, 4).await, [18.0, 18.5, 19.0, 19.5]);

        // As a `Stream`.
        ha.send(event(id, attic_reads(20.0, 5))).await;
        let change = StreamExt::next(&mut second).await.expect("a change");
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
        assert_eq!(states.read(|cache| cache.len()), 2);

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
        assert!(states.get(PORCH).is_and(|porch| porch.is_off()));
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
        assert!(states.get(PORCH).is_and(|porch| porch.is_on()));
        assert_eq!(states.read(|cache| cache.len()), 2);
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
        assert!(states.get(PORCH).is_and(|porch| porch.is_off()));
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
                "a": {"light.garage": {"s": "on", "lc": 1797500300.0}},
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
        assert!(states.get(PORCH).is_and(|porch| porch.is_on()));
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
            Error::Subscribe(CallError::Refused {
                code: "unauthorized".to_owned(),
                message: "Not allowed".to_owned(),
            })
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
            reader.changes_with(|_| panic!("a reader's own bug"));
        })
        .await;
        assert!(panicked.is_err());

        ha.send(event(id, porch_turns("on", 1))).await;
        assert!(next(&mut changes).await.state_changed());
        assert!(states.get(PORCH).is_and(|porch| porch.is_on()));
    })
    .await;
}
