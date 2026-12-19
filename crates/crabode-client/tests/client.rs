//! The client against a scripted Home Assistant: a real WebSocket server inside the test,
//! over an in-memory pipe or a local TCP socket. Every entity and value is made up.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    clippy::large_futures
)]

use std::collections::HashSet;
use std::future::{Future, poll_fn};
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use crabode_client::{
    CallError, Client, ClientOptions, CloseReason, ConnectError, ErrorCode, Lagged, Refusal,
    Subscription,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

const TOKEN: &str = "test-token";
const VERSION: &str = "2026.12.0";

/// The time a test gets on the real clock.
const REAL: Duration = Duration::from_secs(20);
/// The time a test gets on the paused clock. A test that is stuck gets there at once.
const VIRTUAL: Duration = Duration::from_secs(60 * 60);
const YEAR: Duration = Duration::from_secs(60 * 60 * 24 * 365);

/// Runs a test with a time limit, so that a regression fails instead of hanging.
async fn within<T>(limit: Duration, test: impl Future<Output = T>) -> T {
    tokio::time::timeout(limit, test)
        .await
        .expect("the test did not finish in time")
}

/// Polls a future once: `None` if it is not ready.
async fn poll_once<F: Future + Unpin>(future: &mut F) -> Option<F::Output> {
    poll_fn(|cx| {
        Poll::Ready(match Pin::new(&mut *future).poll(cx) {
            Poll::Ready(output) => Some(output),
            Poll::Pending => None,
        })
    })
    .await
}

/// The server side of one connection. The test says what it sends and checks what arrives.
struct FakeHa<S> {
    ws: WebSocketStream<S>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> FakeHa<S> {
    async fn accept(stream: S) -> Self {
        let ws = tokio_tungstenite::accept_async(stream)
            .await
            .expect("the WebSocket handshake");
        Self { ws }
    }

    /// Sends one frame: an object, or an array of coalesced messages.
    async fn send(&mut self, frame: Value) {
        self.send_text(&frame.to_string()).await;
    }

    async fn send_text(&mut self, text: &str) {
        self.ws
            .send(Message::text(text))
            .await
            .expect("sending to the client");
    }

    /// The next message from the client.
    async fn receive(&mut self) -> Value {
        loop {
            let frame = self.ws.next().await.expect("the client hung up");
            if let Message::Text(text) = frame.expect("reading from the client") {
                return serde_json::from_str(text.as_str()).expect("JSON from the client");
            }
        }
    }

    /// The next WebSocket frame of any kind. Fails if the connection just drops.
    async fn next_frame(&mut self) -> Message {
        self.ws
            .next()
            .await
            .expect("the client dropped the connection without a close frame")
            .expect("reading from the client")
    }

    /// Waits for the client's WebSocket close frame, past any command sent before it.
    /// A connection that drops without one fails the test.
    async fn expect_close_frame(&mut self) {
        while !self.next_frame().await.is_close() {}
    }

    /// Plays `auth_required` → `auth` → `auth_ok` and answers `supported_features`.
    async fn authenticate(&mut self) {
        self.send(json!({"type": "auth_required", "ha_version": VERSION}))
            .await;
        assert_eq!(
            self.receive().await,
            json!({"type": "auth", "access_token": TOKEN})
        );
        self.send(json!({"type": "auth_ok", "ha_version": VERSION}))
            .await;
        assert_eq!(
            self.receive().await,
            json!({"id": 1, "type": "supported_features", "features": {"coalesce_messages": 1}})
        );
        self.send(success(1, Value::Null)).await;
    }
}

fn success(id: u64, result: Value) -> Value {
    json!({"id": id, "type": "result", "success": true, "result": result})
}

fn refusal(id: u64, code: &str, message: &str) -> Value {
    json!({
        "id": id,
        "type": "result",
        "success": false,
        "error": {"code": code, "message": message},
    })
}

fn event(id: u64, payload: Value) -> Value {
    json!({"id": id, "type": "event", "event": payload})
}

/// A client and its server, authenticated, over an in-memory pipe.
async fn connect() -> (Client, FakeHa<DuplexStream>) {
    connect_with(ClientOptions::default()).await
}

async fn connect_with(options: ClientOptions) -> (Client, FakeHa<DuplexStream>) {
    connect_piped(options, 64 * 1024).await
}

/// `pipe_size`: how many bytes fit in the pipe, each way, before a write has to wait.
async fn connect_piped(options: ClientOptions, pipe_size: usize) -> (Client, FakeHa<DuplexStream>) {
    let (client_end, server_end) = tokio::io::duplex(pipe_size);
    let server = async {
        let mut ha = FakeHa::accept(server_end).await;
        ha.authenticate().await;
        ha
    };
    let (client, ha) = tokio::join!(
        Client::connect_over_with(client_end, TOKEN, options),
        server
    );
    (client.expect("connecting"), ha)
}

/// A scripted server on a local TCP port: its `http://` URL, and a task that resolves, once
/// a client has connected and authenticated, to the server side and the path that the
/// client asked for.
async fn listen() -> (String, JoinHandle<(FakeHa<TcpStream>, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binding");
    let port = listener.local_addr().expect("an address").port();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accepting");
        let mut path = String::new();
        let ws =
            tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response: Response| {
                request.uri().path().clone_into(&mut path);
                Ok(response)
            })
            .await
            .expect("the WebSocket handshake");
        let mut ha = FakeHa { ws };
        ha.authenticate().await;
        (ha, path)
    });
    (format!("http://127.0.0.1:{port}"), server)
}

/// Subscribes to `subscribe_events`; the server answers with success.
async fn subscribe(client: &Client, ha: &mut FakeHa<DuplexStream>) -> (Subscription, u64) {
    let (subscription, id) =
        tokio::join!(client.subscribe("subscribe_events", Value::Null), async {
            let command = ha.receive().await;
            assert_eq!(command["type"], "subscribe_events");
            let id = command["id"].as_u64().expect("an id");
            ha.send(success(id, Value::Null)).await;
            id
        });
    (subscription.expect("subscribing"), id)
}

/// Sends `get_config` and answers it: proves the connection still works.
async fn assert_still_works(client: &Client, ha: &mut FakeHa<DuplexStream>) {
    let (result, ()) = tokio::join!(client.call("get_config", Value::Null), async {
        let command = ha.receive().await;
        assert_eq!(command["type"], "get_config");
        let id = command["id"].as_u64().expect("an id");
        ha.send(success(id, json!({"location_name": "Fictional House"})))
            .await;
    });
    assert_eq!(result, Ok(json!({"location_name": "Fictional House"})));
}

#[track_caller]
fn assert_seconds(elapsed: Duration, seconds: u64) {
    let expected = Duration::from_secs(seconds);
    assert!(
        elapsed >= expected && elapsed < expected + Duration::from_millis(100),
        "expected about {seconds} s, got {elapsed:?}"
    );
}

#[test]
fn handles_can_cross_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    fn assert_send<T: Send>() {}
    assert_send_sync::<Client>();
    assert_send::<Subscription>();
}

#[tokio::test]
async fn connects_and_authenticates() {
    within(REAL, async {
        // `authenticate` checks the token and the `supported_features` command.
        let (client, _ha) = connect().await;
        assert_eq!(client.ha_version(), VERSION);
        assert_eq!(client.clone().ha_version(), VERSION);
    })
    .await;
}

#[tokio::test]
async fn an_invalid_token_is_reported() {
    within(REAL, async {
        let (client_end, server_end) = tokio::io::duplex(64 * 1024);
        let server = async {
            let mut ha = FakeHa::accept(server_end).await;
            ha.send(json!({"type": "auth_required", "ha_version": VERSION}))
                .await;
            ha.receive().await;
            ha.send(json!({"type": "auth_invalid", "message": "Invalid access token or password"}))
                .await;
            ha
        };
        let (client, _ha) = tokio::join!(Client::connect_over(client_end, "wrong"), server);
        match client {
            Err(ConnectError::AuthInvalid { message }) => {
                assert_eq!(message, "Invalid access token or password");
            }
            other => panic!("expected AuthInvalid, got {other:?}"),
        }
    })
    .await;
}

#[tokio::test]
async fn a_peer_that_is_not_home_assistant_is_a_protocol_error() {
    within(REAL, async {
        let (client_end, server_end) = tokio::io::duplex(64 * 1024);
        let server = async {
            let mut ha = FakeHa::accept(server_end).await;
            ha.send(json!({"type": "welcome"})).await;
            ha
        };
        let (client, _ha) = tokio::join!(Client::connect_over(client_end, TOKEN), server);
        assert!(
            matches!(client, Err(ConnectError::Protocol(_))),
            "{client:?}"
        );
    })
    .await;
}

#[tokio::test]
async fn a_server_that_says_auth_ok_at_once_needs_no_token() {
    within(REAL, async {
        let (client_end, server_end) = tokio::io::duplex(64 * 1024);
        let server = async {
            let mut ha = FakeHa::accept(server_end).await;
            ha.send(json!({"type": "auth_ok", "ha_version": VERSION}))
                .await;
            let command = ha.receive().await;
            assert_eq!(command["type"], "supported_features");
            ha.send(success(1, Value::Null)).await;
            ha
        };
        let (client, _ha) = tokio::join!(Client::connect_over(client_end, ""), server);
        assert_eq!(client.expect("connecting").ha_version(), VERSION);
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn over_a_unix_socket_the_handshake_asks_for_the_urls_host_and_path() {
    within(REAL, async {
        let dir = std::env::temp_dir().join(format!("crabode-client-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder for the socket");
        let socket = dir.join("supervisor.sock");
        let _ = std::fs::remove_file(&socket);
        let listener = tokio::net::UnixListener::bind(&socket).expect("binding");
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accepting");
            let mut asked = (String::new(), String::new());
            let ws = tokio_tungstenite::accept_hdr_async(
                stream,
                |request: &Request, response: Response| {
                    request.uri().path().clone_into(&mut asked.0);
                    let host = request.headers().get("host").expect("a Host header");
                    host.to_str().expect("text").clone_into(&mut asked.1);
                    Ok(response)
                },
            )
            .await
            .expect("the WebSocket handshake");
            let mut ha = FakeHa { ws };
            ha.authenticate().await;
            (ha, asked)
        });

        let client = Client::connect_unix_with(
            &socket,
            crabode_client::SUPERVISOR_URL,
            TOKEN,
            ClientOptions::default(),
        )
        .await
        .expect("connecting");
        let (_ha, (path, host)) = server.await.expect("the server");
        assert_eq!(client.ha_version(), VERSION);
        assert_eq!(
            (path.as_str(), host.as_str()),
            ("/core/websocket", "supervisor")
        );
        std::fs::remove_dir_all(&dir).expect("cleaning up");
    })
    .await;
}

#[tokio::test]
async fn a_connection_that_closes_during_authentication_is_reported() {
    within(REAL, async {
        let (client_end, server_end) = tokio::io::duplex(64 * 1024);
        let server = async {
            let mut ha = FakeHa::accept(server_end).await;
            ha.ws.close(None).await.expect("closing");
        };
        let (client, ()) = tokio::join!(Client::connect_over(client_end, TOKEN), server);
        assert!(matches!(client, Err(ConnectError::Closed)), "{client:?}");
    })
    .await;
}

#[tokio::test]
async fn call_returns_the_result() {
    within(REAL, async {
        let (client, mut ha) = connect().await;

        let fields = json!({
            "domain": "light",
            "service": "turn_on",
            "service_data": {"brightness_pct": 40},
            "target": {"entity_id": "light.porch"},
        });
        let (result, ()) = tokio::join!(client.call("call_service", fields), async {
            assert_eq!(
                ha.receive().await,
                json!({
                    "id": 2,
                    "type": "call_service",
                    "domain": "light",
                    "service": "turn_on",
                    "service_data": {"brightness_pct": 40},
                    "target": {"entity_id": "light.porch"},
                })
            );
            ha.send(success(2, json!({"context": {"id": "01HZFICTIONAL"}})))
                .await;
        });
        assert_eq!(result, Ok(json!({"context": {"id": "01HZFICTIONAL"}})));

        // No fields at all: `null`.
        let (result, ()) = tokio::join!(client.call("get_config", Value::Null), async {
            assert_eq!(ha.receive().await, json!({"id": 3, "type": "get_config"}));
            ha.send(success(3, json!({"state": "RUNNING"}))).await;
        });
        assert_eq!(result, Ok(json!({"state": "RUNNING"})));
    })
    .await;
}

#[tokio::test]
async fn a_refused_call_carries_code_and_message() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let fields = json!({"domain": "light", "service": "levitate"});
        let (result, ()) = tokio::join!(client.call("call_service", fields), async {
            let command = ha.receive().await;
            assert_eq!(command["id"], 2);
            ha.send(refusal(2, "not_found", "Service light.levitate not found."))
                .await;
        });
        assert_eq!(
            result,
            Err(CallError::Refused(Refusal::new(
                ErrorCode::from("not_found"),
                "Service light.levitate not found."
            )))
        );
        assert_still_works(&client, &mut ha).await;
    })
    .await;
}

#[tokio::test]
async fn fields_must_be_an_object_or_null() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        assert_eq!(
            client.call("get_config", json!(["no"])).await,
            Err(CallError::InvalidFields)
        );
        assert!(matches!(
            client.subscribe("subscribe_events", json!(7)).await,
            Err(CallError::InvalidFields)
        ));
        // Nothing went out: the next command is the first one after `supported_features`.
        let (result, ()) = tokio::join!(client.call("get_config", Value::Null), async {
            assert_eq!(ha.receive().await, json!({"id": 2, "type": "get_config"}));
            ha.send(success(2, Value::Null)).await;
        });
        assert_eq!(result, Ok(Value::Null));
    })
    .await;
}

#[tokio::test]
async fn concurrent_calls_are_matched_by_id() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let (areas, floors, ()) = tokio::join!(
            client.call("config/area_registry/list", Value::Null),
            client.call("config/floor_registry/list", Value::Null),
            async {
                let first = ha.receive().await;
                let second = ha.receive().await;
                assert_eq!(first["type"], "config/area_registry/list");
                assert_eq!(second["type"], "config/floor_registry/list");
                // Answered in the opposite order.
                ha.send(success(
                    second["id"].as_u64().unwrap(),
                    json!(["ground", "attic"]),
                ))
                .await;
                ha.send(success(
                    first["id"].as_u64().unwrap(),
                    json!(["porch", "study"]),
                ))
                .await;
            }
        );
        assert_eq!(areas, Ok(json!(["porch", "study"])));
        assert_eq!(floors, Ok(json!(["ground", "attic"])));
    })
    .await;
}

#[tokio::test]
async fn a_subscription_delivers_events_in_order() {
    within(REAL, async {
        let (client, mut ha) = connect().await;

        let fields = json!({"event_type": "state_changed"});
        let (subscription, ()) =
            tokio::join!(client.subscribe("subscribe_events", fields), async {
                assert_eq!(
                    ha.receive().await,
                    json!({"id": 2, "type": "subscribe_events", "event_type": "state_changed"})
                );
                // The result and the first events share one coalesced frame…
                ha.send(json!([
                    success(2, Value::Null),
                    event(2, json!({"n": 1, "entity_id": "sensor.attic_temperature"})),
                    event(2, json!({"n": 2, "entity_id": "light.porch"})),
                ]))
                .await;
                // …and more follow before the caller has looked at the stream.
                ha.send(event(2, json!({"n": 3}))).await;
                ha.send(json!([
                    event(2, json!({"n": 4})),
                    event(2, json!({"n": 5}))
                ]))
                .await;
            });
        let mut subscription = subscription.expect("subscribing");

        assert_eq!(
            subscription.next().await,
            Some(Ok(json!({"n": 1, "entity_id": "sensor.attic_temperature"})))
        );
        assert_eq!(
            subscription.next().await,
            Some(Ok(json!({"n": 2, "entity_id": "light.porch"})))
        );
        // Through the `Stream` implementation as well.
        for n in 3..=5 {
            assert_eq!(
                StreamExt::next(&mut subscription).await,
                Some(Ok(json!({"n": n})))
            );
        }
    })
    .await;
}

#[tokio::test]
async fn a_refused_subscribe_is_an_error_and_leaves_nothing_behind() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let (subscription, ()) =
            tokio::join!(client.subscribe("subscribe_trigger", Value::Null), async {
                ha.receive().await;
                ha.send(refusal(2, "unauthorized", "Unauthorized")).await;
            });
        assert_eq!(
            subscription.err(),
            Some(CallError::Refused(Refusal::new(
                ErrorCode::from("unauthorized"),
                "Unauthorized"
            )))
        );
        // No `unsubscribe_events` was sent for it: the next command is the next call.
        let (_, ()) = tokio::join!(client.call("get_config", Value::Null), async {
            assert_eq!(ha.receive().await, json!({"id": 3, "type": "get_config"}));
            ha.send(success(3, Value::Null)).await;
        });
    })
    .await;
}

#[tokio::test]
async fn dropping_a_subscription_unsubscribes() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let (subscription, id) = subscribe(&client, &mut ha).await;

        drop(subscription);
        assert_eq!(
            ha.receive().await,
            json!({"id": 3, "type": "unsubscribe_events", "subscription": id})
        );

        // An event that was already on its way, and the answer, are ignored.
        ha.send(event(id, json!({"late": true}))).await;
        ha.send(success(3, Value::Null)).await;
        assert_still_works(&client, &mut ha).await;
    })
    .await;
}

#[tokio::test]
async fn an_abandoned_subscribe_is_unsubscribed() {
    within(REAL, async {
        let (client, mut ha) = connect().await;

        // The caller gives up after the command went out and before the answer.
        let command = tokio::select! {
            _ = client.subscribe("subscribe_events", Value::Null) => panic!("nobody answered yet"),
            command = ha.receive() => command,
        };
        assert_eq!(command, json!({"id": 2, "type": "subscribe_events"}));

        ha.send(success(2, Value::Null)).await;
        assert_eq!(
            ha.receive().await,
            json!({"id": 3, "type": "unsubscribe_events", "subscription": 2})
        );
    })
    .await;
}

#[tokio::test]
async fn a_coalesced_frame_can_mix_results_and_events() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let (mut subscription, subscription_id) = subscribe(&client, &mut ha).await;

        let (states, config, ()) = tokio::join!(
            client.call("get_states", Value::Null),
            client.call("get_config", Value::Null),
            async {
                let states_id = ha.receive().await["id"].as_u64().unwrap();
                let config_id = ha.receive().await["id"].as_u64().unwrap();
                ha.send(json!([
                    event(subscription_id, json!({"n": 1})),
                    success(config_id, json!({"state": "RUNNING"})),
                    event(subscription_id, json!({"n": 2})),
                    refusal(states_id, "unknown_error", "Unknown error"),
                    event(subscription_id, json!({"n": 3})),
                ]))
                .await;
            }
        );

        assert_eq!(
            states,
            Err(CallError::Refused(Refusal::new(
                ErrorCode::from("unknown_error"),
                "Unknown error"
            )))
        );
        assert_eq!(config, Ok(json!({"state": "RUNNING"})));
        for n in 1..=3 {
            assert_eq!(subscription.next().await, Some(Ok(json!({"n": n}))));
        }
    })
    .await;
}

#[tokio::test]
async fn unknown_messages_are_ignored() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let (mut subscription, id) = subscribe(&client, &mut ha).await;

        ha.send(json!({"type": "something_new", "payload": 1}))
            .await;
        ha.send(json!({"id": 2, "type": "something_new"})).await;
        ha.send(success(999, json!("for nobody"))).await;
        ha.send(event(999, json!("for nobody"))).await;
        ha.send(json!({"id": "seven", "type": "result"})).await;
        ha.send(json!([1, "two", null, [], {}, event(id, json!("kept"))]))
            .await;
        ha.send(json!("a string")).await;
        ha.ws
            .send(Message::binary(vec![1, 2, 3]))
            .await
            .expect("sending");

        assert_eq!(subscription.next().await, Some(Ok(json!("kept"))));
        assert_still_works(&client, &mut ha).await;
    })
    .await;
}

#[tokio::test]
async fn a_slow_subscriber_does_not_hold_up_the_rest() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let (mut slow, slow_id) = subscribe(&client, &mut ha).await;
        let (mut quick, quick_id) = subscribe(&client, &mut ha).await;

        // Far more than the pipe holds, and nobody reads `slow` meanwhile.
        let padding = "x".repeat(1024);
        for n in 0..500 {
            ha.send(event(slow_id, json!({"n": n, "padding": padding})))
                .await;
        }
        ha.send(event(quick_id, json!("quick"))).await;

        assert_eq!(quick.next().await, Some(Ok(json!("quick"))));
        assert_still_works(&client, &mut ha).await;
        for n in 0..500 {
            assert_eq!(
                slow.next().await.expect("an event").expect("not lagged")["n"],
                n
            );
        }
    })
    .await;
}

#[tokio::test]
async fn a_reader_behind_by_the_limit_is_told_how_many_events_it_missed() {
    within(REAL, async {
        let limit = NonZeroUsize::new(3).expect("not zero");
        let (client, mut ha) = connect_with(ClientOptions::default().with_queue_limit(limit)).await;
        assert_eq!(client.queue_limit(), limit);
        let (mut slow, slow_id) = subscribe(&client, &mut ha).await;
        let (mut quick, quick_id) = subscribe(&client, &mut ha).await;

        for n in 0..10 {
            ha.send(event(slow_id, json!(n))).await;
        }
        ha.send(event(quick_id, json!("quick"))).await;
        // The limit is per subscription: the other one is untouched.
        assert_eq!(quick.next().await, Some(Ok(json!("quick"))));
        assert_still_works(&client, &mut ha).await;

        assert_eq!(slow.next().await, Some(Ok(json!(0))));
        assert_eq!(slow.next().await, Some(Ok(json!(1))));
        assert_eq!(slow.next().await, Some(Ok(json!(2))));
        assert_eq!(slow.next().await, Some(Err(Lagged { missed: 7 })));
        ha.send(event(slow_id, json!(10))).await;
        assert_eq!(slow.next().await, Some(Ok(json!(10))), "it carries on");

        // The stream still ends with the connection, after what it holds.
        ha.send(event(slow_id, json!(11))).await;
        drop(ha);
        assert_eq!(slow.next().await, Some(Ok(json!(11))));
        assert_eq!(slow.next().await, None);
    })
    .await;
}

#[tokio::test]
async fn a_dropped_connection_leaves_the_outcome_unknown() {
    within(REAL, async {
        let (client, mut ha) = connect().await;

        let fields = json!({"domain": "cover", "service": "open_cover"});
        let (result, ()) = tokio::join!(client.call("call_service", fields), async move {
            // The command arrived; whether it ran, the client is never told.
            assert_eq!(ha.receive().await["type"], "call_service");
            drop(ha);
        });
        assert_eq!(result, Err(CallError::OutcomeUnknown));

        assert_eq!(client.closed().await, CloseReason::PeerClosed);
        assert_eq!(
            client.call("get_config", Value::Null).await,
            Err(CallError::NotSent)
        );
    })
    .await;
}

#[tokio::test]
async fn a_closing_handshake_from_the_server_ends_the_connection() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let (result, ()) = tokio::join!(client.call("get_config", Value::Null), async {
            ha.receive().await;
            ha.ws.close(None).await.expect("closing");
        });
        assert_eq!(result, Err(CallError::OutcomeUnknown));
        assert_eq!(client.closed().await, CloseReason::PeerClosed);
    })
    .await;
}

#[tokio::test]
async fn calls_after_close_are_not_sent() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let other_handle = client.clone();

        client.close();
        assert_eq!(client.closed().await, CloseReason::Requested);
        // Again, and from another handle: the same answer.
        assert_eq!(other_handle.closed().await, CloseReason::Requested);

        assert_eq!(
            client.call("get_config", Value::Null).await,
            Err(CallError::NotSent)
        );
        assert_eq!(
            other_handle
                .subscribe("subscribe_events", Value::Null)
                .await
                .err(),
            Some(CallError::NotSent)
        );
        client.close();
        ha.expect_close_frame().await;
    })
    .await;
}

#[tokio::test]
async fn closing_fails_the_calls_that_wait() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let (result, ()) = tokio::join!(client.call("get_config", Value::Null), async {
            ha.receive().await;
            client.close();
        });
        assert_eq!(result, Err(CallError::OutcomeUnknown));
        assert_eq!(client.closed().await, CloseReason::Requested);
    })
    .await;
}

#[tokio::test]
async fn shutdown_closes_the_connection_and_returns_once_the_close_frame_is_out() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let other = client.clone();
        let (mut subscription, _) = subscribe(&client, &mut ha).await;
        let (reason, ()) = tokio::join!(client.shutdown(), ha.expect_close_frame());
        assert_eq!(reason, CloseReason::Requested);
        assert_eq!(other.close_reason(), Some(CloseReason::Requested));
        assert_eq!(
            other.call("get_config", Value::Null).await,
            Err(CallError::NotSent)
        );
        assert_eq!(subscription.next().await, None);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn shutdown_does_not_wait_for_ever_for_a_peer_that_stopped_reading() {
    within(VIRTUAL, async {
        // A pipe so small that the close frame cannot be written while nobody reads.
        let (client, _ha) = connect_piped(ClientOptions::default(), 4).await;
        let started = Instant::now();
        assert_eq!(client.shutdown().await, CloseReason::Requested);
        assert_eq!(started.elapsed(), Duration::from_secs(5));
    })
    .await;
}

#[test]
fn the_handles_and_the_errors_can_be_shared_between_threads() {
    fn is_send_and_sync<T: Send + Sync>() {}
    is_send_and_sync::<Client>();
    is_send_and_sync::<Subscription>();
    is_send_and_sync::<crabode_client::command::TypedSubscription<crabode_client::command::HaEvent>>(
    );
    is_send_and_sync::<CallError>();
    is_send_and_sync::<ConnectError>();
    is_send_and_sync::<CloseReason>();
    is_send_and_sync::<ClientOptions>();
}

#[test]
fn a_failed_command_says_whether_it_may_be_sent_again() {
    use crabode_client::Delivery;
    let refusal = Refusal::new(ErrorCode::NotFound, "not found");
    for (error, delivery) in [
        (CallError::NotSent, Delivery::NotSent),
        (CallError::InvalidFields, Delivery::NotSent),
        (CallError::OutcomeUnknown, Delivery::Unknown),
        (CallError::Refused(refusal), Delivery::Refused),
        (
            CallError::Refused(Refusal::new(ErrorCode::Timeout, "Timeout")),
            Delivery::Unknown,
        ),
        (
            CallError::InvalidResult("a made-up reason".to_owned()),
            Delivery::Done,
        ),
    ] {
        assert_eq!(error.delivery(), delivery, "{error}");
        assert_eq!(error.not_sent(), delivery == Delivery::NotSent, "{error}");
        assert_eq!(
            error.outcome_unknown(),
            delivery == Delivery::Unknown,
            "{error}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn the_reason_is_there_as_soon_as_a_requested_close_has_ended_everything_else() {
    within(VIRTUAL, async {
        // A pipe so small that the close frame cannot be written while nobody reads.
        let (client, _ha) = connect_piped(ClientOptions::default(), 4).await;
        assert_eq!(client.close_reason(), None);
        client.close();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(client.close_reason(), Some(CloseReason::Requested));
        assert_eq!(
            client.call("get_config", Value::Null).await,
            Err(CallError::NotSent)
        );
        let mut closed = Box::pin(client.closed());
        assert_eq!(poll_once(&mut closed).await, None);
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(closed.await, CloseReason::Requested);
    })
    .await;
}

#[tokio::test]
async fn an_invalid_url_is_reported_without_its_password_and_query() {
    let error = Client::connect("http://admin:secret@127.0.0.1:1/?token=abc", TOKEN)
        .await
        .unwrap_err();
    let text = format!("{error} {error:?}");
    assert!(!text.contains("secret") && !text.contains("abc"), "{text}");
    assert!(text.contains("127.0.0.1:1"), "{text}");
}

#[tokio::test]
async fn subscriptions_end_when_the_connection_ends() {
    within(REAL, async {
        // The server goes away: the events that arrived are still delivered, then the end.
        let (client, mut ha) = connect().await;
        let (mut subscription, id) = subscribe(&client, &mut ha).await;
        ha.send(event(id, json!("last words"))).await;
        drop(ha);
        assert_eq!(client.closed().await, CloseReason::PeerClosed);
        assert_eq!(subscription.next().await, Some(Ok(json!("last words"))));
        assert_eq!(subscription.next().await, None);
        assert_eq!(subscription.next().await, None);

        // The client closes.
        let (client, mut ha) = connect().await;
        let (mut first, _) = subscribe(&client, &mut ha).await;
        let (mut second, _) = subscribe(&client, &mut ha).await;
        client.close();
        assert_eq!(first.next().await, None);
        assert_eq!(second.next().await, None);
    })
    .await;
}

#[tokio::test]
async fn invalid_json_is_a_protocol_error() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        ha.send_text("{\"id\": 2, \"type\": ").await;
        assert!(matches!(
            client.closed().await,
            CloseReason::Protocol(reason) if reason.contains("JSON")
        ));
        ha.expect_close_frame().await;
    })
    .await;
}

#[tokio::test]
async fn dropping_every_handle_closes_the_socket() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let (mut subscription, id) = subscribe(&client, &mut ha).await;

        // A subscription keeps the connection open without any `Client`.
        drop(client);
        ha.send(event(id, json!("still here"))).await;
        assert_eq!(subscription.next().await, Some(Ok(json!("still here"))));

        drop(subscription);
        ha.expect_close_frame().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_ping_closes_the_connection() {
    within(VIRTUAL, async {
        let (client, mut ha) = connect().await;
        let connected = Instant::now();

        assert_eq!(ha.receive().await, json!({"id": 2, "type": "ping"}));
        assert_seconds(connected.elapsed(), 30);

        // No pong.
        assert_eq!(client.closed().await, CloseReason::HeartbeatTimeout);
        assert_seconds(connected.elapsed(), 40);
        assert_eq!(
            client.call("get_config", Value::Null).await,
            Err(CallError::NotSent)
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_ping_timeout_fails_calls_and_ends_subscriptions() {
    within(VIRTUAL, async {
        let options = ClientOptions::default()
            .with_ping_interval(Duration::from_secs(5))
            .with_pong_timeout(Duration::from_secs(1));
        let (client, mut ha) = connect_with(options).await;
        let connected = Instant::now();
        let (mut subscription, _) = subscribe(&client, &mut ha).await;

        // The server takes the command and then goes silent, with the socket still open.
        let (result, ()) = tokio::join!(client.call("get_config", Value::Null), async {
            assert_eq!(ha.receive().await["type"], "get_config");
        });
        assert_eq!(result, Err(CallError::OutcomeUnknown));
        assert_seconds(connected.elapsed(), 6);
        assert_eq!(client.closed().await, CloseReason::HeartbeatTimeout);
        assert_eq!(subscription.next().await, None);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn answered_pings_keep_the_connection_open() {
    within(VIRTUAL, async {
        let (client, mut ha) = connect().await;
        let connected = Instant::now();

        for round in 1..=3 {
            let ping = ha.receive().await;
            assert_eq!(ping["type"], "ping");
            assert_seconds(connected.elapsed(), 30 * round);
            ha.send(json!({"id": ping["id"], "type": "pong"})).await;
        }
        assert_still_works(&client, &mut ha).await;
        assert_seconds(connected.elapsed(), 90);
    })
    .await;
}

#[tokio::test]
async fn a_url_that_is_not_http_or_websocket_is_rejected() {
    within(REAL, async {
        let result = Client::connect("mqtt://127.0.0.1:1883", TOKEN).await;
        assert!(
            matches!(result, Err(ConnectError::InvalidUrl { .. })),
            "{result:?}"
        );
    })
    .await;
}

#[cfg(not(feature = "rustls"))]
#[tokio::test]
async fn tls_urls_need_the_rustls_feature() {
    within(REAL, async {
        for url in [
            "https://ha.example.org",
            "wss://ha.example.org/api/websocket",
        ] {
            let result = Client::connect(url, TOKEN).await;
            assert!(
                matches!(result, Err(ConnectError::TlsNotEnabled { .. })),
                "{result:?}"
            );
            let message = result.unwrap_err().to_string();
            assert!(message.contains("rustls"), "{message}");
        }
    })
    .await;
}

#[tokio::test]
async fn connects_over_tcp_from_an_http_url() {
    within(REAL, async {
        let (url, server) = listen().await;
        let client = Client::connect(&url, TOKEN).await.expect("connecting");
        let (mut ha, path) = server.await.expect("the server task");
        assert_eq!(path, "/api/websocket");
        assert_eq!(client.ha_version(), VERSION);

        let (result, ()) = tokio::join!(client.call("get_config", Value::Null), async {
            assert_eq!(ha.receive().await, json!({"id": 2, "type": "get_config"}));
            ha.send(success(2, json!({"version": VERSION}))).await;
        });
        assert_eq!(result, Ok(json!({"version": VERSION})));

        assert_eq!(client.close_reason(), None);
        client.close();
        ha.expect_close_frame().await;
        assert_eq!(client.closed().await, CloseReason::Requested);
        assert_eq!(client.close_reason(), Some(CloseReason::Requested));
    })
    .await;
}

/// No TLS server here. This shows that an `https://` URL makes the client open with a TLS
/// handshake (the TLS stack is set up and sends its first record), and that a peer which
/// then hangs up is a transport error. It does not show a TLS connection that works.
#[cfg(feature = "rustls")]
#[tokio::test]
async fn an_https_url_opens_with_a_tls_client_hello() {
    use tokio::io::AsyncReadExt;

    within(REAL, async {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binding");
        let port = listener.local_addr().expect("an address").port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accepting");
            let mut record = [0_u8; 6];
            stream.read_exact(&mut record).await.expect("reading");
            record
        });

        let result = Client::connect(&format!("https://127.0.0.1:{port}"), TOKEN).await;
        assert!(
            matches!(result, Err(ConnectError::Transport(_))),
            "{result:?}"
        );
        let record = server.await.expect("the server task");
        // A TLS handshake record (22), TLS 1.x, carrying a ClientHello (1).
        assert_eq!((record[0], record[1], record[5]), (22, 3, 1), "{record:?}");
    })
    .await;
}

#[tokio::test]
async fn a_subscribe_dropped_after_its_answer_is_unsubscribed() {
    within(REAL, async {
        let (client, mut ha) = connect().await;

        let mut subscribing = Box::pin(client.subscribe("subscribe_events", Value::Null));
        assert!(poll_once(&mut subscribing).await.is_none());
        assert_eq!(
            ha.receive().await,
            json!({"id": 2, "type": "subscribe_events"})
        );
        ha.send(success(2, Value::Null)).await;
        // The client has handled that answer once it has handled a later one…
        assert_still_works(&client, &mut ha).await;
        // …and the caller goes away without ever looking at it.
        drop(subscribing);

        assert_eq!(
            ha.receive().await,
            json!({"id": 4, "type": "unsubscribe_events", "subscription": 2})
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn aborted_subscribes_leave_no_subscription_behind() {
    const ROUNDS: usize = 2000;

    within(REAL, async {
        let (client, mut ha) = connect().await;
        let (answered, mut answers) = tokio::sync::mpsc::unbounded_channel();

        // Accepts every subscription and says when it has answered one. Finishes when,
        // after the last command of the test, every subscription has been unsubscribed.
        let server = tokio::spawn(async move {
            let mut open = HashSet::new();
            let mut finishing = false;
            while !(finishing && open.is_empty()) {
                let command = ha.receive().await;
                let id = command["id"].as_u64().expect("an id");
                ha.send(success(id, Value::Null)).await;
                match command["type"].as_str() {
                    Some("subscribe_events") => {
                        open.insert(id);
                        answered.send(()).expect("the test is gone");
                    }
                    Some("unsubscribe_events") => {
                        let subscription = command["subscription"].as_u64().expect("an id");
                        assert!(open.remove(&subscription), "unsubscribed twice");
                    }
                    Some("get_config") => finishing = true,
                    other => panic!("unexpected command {other:?}"),
                }
            }
        });

        for round in 0..ROUNDS {
            let subscriber = client.clone();
            let task = tokio::spawn(async move {
                let subscription = subscriber.subscribe("subscribe_events", Value::Null).await;
                tokio::task::yield_now().await;
                drop(subscription);
            });
            // Cut the caller off while the answer is on its way to it: before the client
            // has seen it, before the caller has, or after, depending on the round.
            answers.recv().await.expect("the server is gone");
            for _ in 0..round % 4 {
                tokio::task::yield_now().await;
            }
            task.abort();
            let _ = task.await;
        }
        assert_eq!(
            client.call("get_config", Value::Null).await,
            Ok(Value::Null)
        );

        // Hangs, and so fails, if a subscription was left behind.
        server.await.expect("the server task");
    })
    .await;
}

#[tokio::test]
async fn calls_queued_behind_a_close_are_not_sent() {
    within(REAL, async {
        let (client, mut ha) = connect().await;

        // The close is ahead of both calls in the queue.
        client.close();
        let (first, second) = tokio::join!(
            client.call("get_config", Value::Null),
            client.subscribe("subscribe_events", Value::Null),
        );
        assert_eq!(first, Err(CallError::NotSent));
        assert_eq!(second.err(), Some(CallError::NotSent));

        // Nothing but the close frame reached the server.
        assert!(ha.next_frame().await.is_close());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_stops_reading_does_not_stop_the_client() {
    within(VIRTUAL, async {
        // A pipe that holds one kilobyte: a write of any size waits for the reader.
        let (client, mut ha) = connect_piped(ClientOptions::default(), 1024).await;
        let connected = Instant::now();
        let (mut subscription, id) = subscribe(&client, &mut ha).await;

        let large = json!({"padding": "x".repeat(512 * 1024)});
        let (in_flight, stuck, queued, also_queued, ()) = tokio::join!(
            client.call("get_config", Value::Null),
            client.call("call_service", large),
            client.call("get_states", Value::Null),
            client.subscribe("subscribe_events", Value::Null),
            async {
                assert_eq!(ha.receive().await["type"], "get_config");
                // From here the server reads nothing. The client still hears it.
                ha.send(event(id, json!("still listening"))).await;
                assert_eq!(
                    subscription.next().await,
                    Some(Ok(json!("still listening")))
                );
            }
        );

        // The heartbeat ends it: the ping cannot get out either.
        assert_eq!(client.closed().await, CloseReason::HeartbeatTimeout);
        assert_seconds(connected.elapsed(), 40);

        // Received by the server, and written in part: either may have run.
        assert_eq!(in_flight, Err(CallError::OutcomeUnknown));
        assert_eq!(stuck, Err(CallError::OutcomeUnknown));
        // Never written.
        assert_eq!(queued, Err(CallError::NotSent));
        assert_eq!(also_queued.err(), Some(CallError::NotSent));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn any_frame_counts_as_a_sign_of_life() {
    within(VIRTUAL, async {
        let options = ClientOptions::default()
            .with_ping_interval(Duration::from_secs(5))
            .with_pong_timeout(Duration::from_secs(1));
        let (client, mut ha) = connect_with(options).await;
        let connected = Instant::now();
        let (_subscription, id) = subscribe(&client, &mut ha).await;

        let ping = ha.receive().await;
        assert_eq!(ping["type"], "ping");
        assert_seconds(connected.elapsed(), 5);

        // The pong is three seconds late, but events keep coming.
        for n in 0..30 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            ha.send(event(id, json!(n))).await;
        }
        assert_seconds(connected.elapsed(), 8);
        assert_eq!(client.close_reason(), None);
        ha.send(json!({"id": ping["id"], "type": "pong"})).await;

        // The next ping follows the pong; with nothing at all after it, the timeout.
        assert_eq!(ha.receive().await["type"], "ping");
        assert_seconds(connected.elapsed(), 13);
        assert_eq!(client.closed().await, CloseReason::HeartbeatTimeout);
        assert_seconds(connected.elapsed(), 14);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_pong_for_another_id_does_not_answer_the_ping() {
    within(VIRTUAL, async {
        let (client, mut ha) = connect().await;
        let connected = Instant::now();

        assert_eq!(ha.receive().await, json!({"id": 2, "type": "ping"}));
        tokio::time::sleep(Duration::from_secs(5)).await;
        ha.send(json!({"id": 999, "type": "pong"})).await;

        // It is a frame, so the silence is counted from it; the ping stays unanswered.
        assert_eq!(client.closed().await, CloseReason::HeartbeatTimeout);
        assert_seconds(connected.elapsed(), 45);
    })
    .await;
}

#[tokio::test]
async fn a_pong_with_the_id_of_a_call_does_not_fail_the_call() {
    within(REAL, async {
        let (client, mut ha) = connect().await;
        let (result, ()) = tokio::join!(client.call("get_config", Value::Null), async {
            assert_eq!(ha.receive().await, json!({"id": 2, "type": "get_config"}));
            ha.send(json!({"id": 2, "type": "pong"})).await;
            ha.send(success(2, json!("the real answer"))).await;
        });
        assert_eq!(result, Ok(json!("the real answer")));
    })
    .await;
}

#[tokio::test]
async fn a_result_that_does_not_say_whether_it_succeeded_is_a_protocol_error() {
    within(REAL, async {
        for broken in [
            json!({"id": 2, "type": "result", "result": null}),
            json!({"id": 2, "type": "result", "success": "yes", "result": null}),
        ] {
            let (client, mut ha) = connect().await;
            let fields = json!({"domain": "lock", "service": "unlock"});
            let (result, ()) = tokio::join!(client.call("call_service", fields), async {
                ha.receive().await;
                ha.send(broken).await;
            });
            // Not `Refused`: that would say that Home Assistant did nothing.
            assert_eq!(result, Err(CallError::OutcomeUnknown));
            assert!(matches!(
                client.closed().await,
                CloseReason::Protocol(reason) if reason.contains("success")
            ));
            ha.expect_close_frame().await;
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn without_a_ping_interval_there_is_no_heartbeat() {
    within(100 * YEAR, async {
        let options = ClientOptions::default().with_ping_interval(None);
        let (client, mut ha) = connect_with(options).await;

        // Nothing else waits for a time, so the clock jumps to whatever timer there is.
        tokio::select! {
            command = ha.receive() => panic!("the client sent {command}"),
            () = tokio::time::sleep(50 * YEAR) => {}
        }
        assert_eq!(client.close_reason(), None);
        assert_still_works(&client, &mut ha).await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn durations_too_long_to_end_set_no_timer() {
    within(100 * YEAR, async {
        // A ping that is never due.
        let options = ClientOptions::default().with_ping_interval(Duration::MAX);
        let (client, mut ha) = connect_with(options).await;
        tokio::select! {
            command = ha.receive() => panic!("the client sent {command}"),
            () = tokio::time::sleep(50 * YEAR) => {}
        }
        assert_still_works(&client, &mut ha).await;

        // A pong that is never late.
        let options = ClientOptions::default().with_pong_timeout(Duration::MAX);
        let (client, mut ha) = connect_with(options).await;
        assert_eq!(ha.receive().await["type"], "ping");
        tokio::select! {
            reason = client.closed() => panic!("closed: {reason}"),
            () = tokio::time::sleep(50 * YEAR) => {}
        }
        assert_eq!(client.close_reason(), None);
    })
    .await;
}

#[tokio::test]
async fn options_that_make_no_sense_are_refused_before_connecting() {
    within(REAL, async {
        for options in [
            ClientOptions::default().with_ping_interval(Duration::ZERO),
            ClientOptions::default().with_pong_timeout(Duration::ZERO),
        ] {
            // Nobody listens on either: the options are checked first.
            let (client_end, _server_end) = tokio::io::duplex(1024);
            let over = Client::connect_over_with(client_end, TOKEN, options.clone()).await;
            assert!(
                matches!(over, Err(ConnectError::InvalidOptions { .. })),
                "{over:?}"
            );
            let by_url = Client::connect_with("http://127.0.0.1:1", TOKEN, options).await;
            assert!(
                matches!(by_url, Err(ConnectError::InvalidOptions { .. })),
                "{by_url:?}"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn a_message_up_to_the_size_limit_is_accepted() {
    within(REAL, async {
        let options =
            ClientOptions::default().with_max_message_size(NonZeroUsize::new(4096).unwrap());
        let (client, mut ha) = connect_with(options).await;

        let fits = "x".repeat(3000);
        let (result, ()) = tokio::join!(client.call("get_states", Value::Null), async {
            ha.receive().await;
            ha.send(success(2, json!(fits))).await;
        });
        assert_eq!(result, Ok(json!(fits)));
        assert_still_works(&client, &mut ha).await;
    })
    .await;
}

#[tokio::test]
async fn a_message_over_the_size_limit_ends_the_connection() {
    within(REAL, async {
        let options =
            ClientOptions::default().with_max_message_size(NonZeroUsize::new(4096).unwrap());
        let (client, mut ha) = connect_with(options).await;

        let (result, ()) = tokio::join!(client.call("get_states", Value::Null), async {
            ha.receive().await;
            ha.send(success(2, json!("x".repeat(5000)))).await;
        });
        assert_eq!(result, Err(CallError::OutcomeUnknown));
        assert!(matches!(client.closed().await, CloseReason::Protocol(_)));
    })
    .await;
}

#[tokio::test]
async fn the_size_limit_applies_over_tcp_as_well() {
    within(REAL, async {
        let (url, server) = listen().await;
        let options =
            ClientOptions::default().with_max_message_size(NonZeroUsize::new(4096).unwrap());
        let client = Client::connect_with(&url, TOKEN, options)
            .await
            .expect("connecting");
        let (mut ha, _path) = server.await.expect("the server task");

        let fits = "x".repeat(3000);
        let (result, ()) = tokio::join!(client.call("get_states", Value::Null), async {
            ha.receive().await;
            ha.send(success(2, json!(fits))).await;
        });
        assert_eq!(result, Ok(json!(fits)));

        let (result, ()) = tokio::join!(client.call("get_states", Value::Null), async {
            ha.receive().await;
            ha.send(success(3, json!("x".repeat(5000)))).await;
        });
        assert_eq!(result, Err(CallError::OutcomeUnknown));
        assert!(matches!(client.closed().await, CloseReason::Protocol(_)));
    })
    .await;
}
