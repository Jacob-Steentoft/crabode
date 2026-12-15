//! The client against a scripted Home Assistant: a real WebSocket server inside the test,
//! over an in-memory pipe or a local TCP socket. Every entity and value is made up.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use ha_client::{CallError, Client, ClientOptions, CloseReason, ConnectError, Subscription};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream};
use tokio::net::TcpListener;
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

const TOKEN: &str = "test-token";
const VERSION: &str = "2026.12.0";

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

    /// Waits until the client has closed the connection.
    async fn expect_end(&mut self) {
        while let Some(Ok(frame)) = self.ws.next().await {
            if frame.is_close() {
                return;
            }
        }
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
    let (client_end, server_end) = tokio::io::duplex(64 * 1024);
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
    // `authenticate` checks the token and the `supported_features` command.
    let (client, _ha) = connect().await;
    assert_eq!(client.ha_version(), VERSION);
    assert_eq!(client.clone().ha_version(), VERSION);
}

#[tokio::test]
async fn an_invalid_token_is_reported() {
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
}

#[tokio::test]
async fn a_peer_that_is_not_home_assistant_is_a_protocol_error() {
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
}

#[tokio::test]
async fn a_connection_that_closes_during_authentication_is_reported() {
    let (client_end, server_end) = tokio::io::duplex(64 * 1024);
    let server = async {
        let mut ha = FakeHa::accept(server_end).await;
        ha.ws.close(None).await.expect("closing");
    };
    let (client, ()) = tokio::join!(Client::connect_over(client_end, TOKEN), server);
    assert!(matches!(client, Err(ConnectError::Closed)), "{client:?}");
}

#[tokio::test]
async fn call_returns_the_result() {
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
}

#[tokio::test]
async fn a_refused_call_carries_code_and_message() {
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
        Err(CallError::Refused {
            code: "not_found".to_owned(),
            message: "Service light.levitate not found.".to_owned(),
        })
    );
    assert_still_works(&client, &mut ha).await;
}

#[tokio::test]
async fn fields_must_be_an_object_or_null() {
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
}

#[tokio::test]
async fn concurrent_calls_are_matched_by_id() {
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
}

#[tokio::test]
async fn a_subscription_delivers_events_in_order() {
    let (client, mut ha) = connect().await;

    let fields = json!({"event_type": "state_changed"});
    let (subscription, ()) = tokio::join!(client.subscribe("subscribe_events", fields), async {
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
        Some(json!({"n": 1, "entity_id": "sensor.attic_temperature"}))
    );
    assert_eq!(
        subscription.next().await,
        Some(json!({"n": 2, "entity_id": "light.porch"}))
    );
    // Through the `Stream` implementation as well.
    for n in 3..=5 {
        assert_eq!(
            StreamExt::next(&mut subscription).await,
            Some(json!({"n": n}))
        );
    }
}

#[tokio::test]
async fn a_refused_subscribe_is_an_error_and_leaves_nothing_behind() {
    let (client, mut ha) = connect().await;
    let (subscription, ()) =
        tokio::join!(client.subscribe("subscribe_trigger", Value::Null), async {
            ha.receive().await;
            ha.send(refusal(2, "unauthorized", "Unauthorized")).await;
        });
    assert_eq!(
        subscription.err(),
        Some(CallError::Refused {
            code: "unauthorized".to_owned(),
            message: "Unauthorized".to_owned(),
        })
    );
    // No `unsubscribe_events` was sent for it: the next command is the next call.
    let (_, ()) = tokio::join!(client.call("get_config", Value::Null), async {
        assert_eq!(ha.receive().await, json!({"id": 3, "type": "get_config"}));
        ha.send(success(3, Value::Null)).await;
    });
}

#[tokio::test]
async fn dropping_a_subscription_unsubscribes() {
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
}

#[tokio::test]
async fn an_abandoned_subscribe_is_unsubscribed() {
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
}

#[tokio::test]
async fn a_coalesced_frame_can_mix_results_and_events() {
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
        Err(CallError::Refused {
            code: "unknown_error".to_owned(),
            message: "Unknown error".to_owned(),
        })
    );
    assert_eq!(config, Ok(json!({"state": "RUNNING"})));
    for n in 1..=3 {
        assert_eq!(subscription.next().await, Some(json!({"n": n})));
    }
}

#[tokio::test]
async fn unknown_messages_are_ignored() {
    let (client, mut ha) = connect().await;
    let (mut subscription, id) = subscribe(&client, &mut ha).await;

    ha.send(json!({"type": "something_new", "payload": 1}))
        .await;
    ha.send(json!({"id": 2, "type": "something_new"})).await;
    ha.send(success(999, json!("for nobody"))).await;
    ha.send(event(999, json!("for nobody"))).await;
    ha.send(json!({"id": 999, "type": "pong"})).await;
    ha.send(json!({"id": "seven", "type": "result"})).await;
    ha.send(json!([1, "two", null, [], {}, event(id, json!("kept"))]))
        .await;
    ha.send(json!("a string")).await;
    ha.ws
        .send(Message::binary(vec![1, 2, 3]))
        .await
        .expect("sending");

    assert_eq!(subscription.next().await, Some(json!("kept")));
    assert_still_works(&client, &mut ha).await;
}

#[tokio::test]
async fn a_slow_subscriber_does_not_hold_up_the_rest() {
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

    assert_eq!(quick.next().await, Some(json!("quick")));
    assert_still_works(&client, &mut ha).await;
    for n in 0..500 {
        assert_eq!(slow.next().await.expect("an event")["n"], n);
    }
}

#[tokio::test]
async fn a_dropped_connection_leaves_the_outcome_unknown() {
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
}

#[tokio::test]
async fn a_closing_handshake_from_the_server_ends_the_connection() {
    let (client, mut ha) = connect().await;
    let (result, ()) = tokio::join!(client.call("get_config", Value::Null), async {
        ha.receive().await;
        ha.ws.close(None).await.expect("closing");
    });
    assert_eq!(result, Err(CallError::OutcomeUnknown));
    assert_eq!(client.closed().await, CloseReason::PeerClosed);
}

#[tokio::test]
async fn calls_after_close_are_not_sent() {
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
    ha.expect_end().await;
}

#[tokio::test]
async fn closing_fails_the_calls_that_wait() {
    let (client, mut ha) = connect().await;
    let (result, ()) = tokio::join!(client.call("get_config", Value::Null), async {
        ha.receive().await;
        client.close();
    });
    assert_eq!(result, Err(CallError::OutcomeUnknown));
    assert_eq!(client.closed().await, CloseReason::Requested);
}

#[tokio::test]
async fn subscriptions_end_when_the_connection_ends() {
    // The server goes away: the events that arrived are still delivered, then the end.
    let (client, mut ha) = connect().await;
    let (mut subscription, id) = subscribe(&client, &mut ha).await;
    ha.send(event(id, json!("last words"))).await;
    drop(ha);
    assert_eq!(client.closed().await, CloseReason::PeerClosed);
    assert_eq!(subscription.next().await, Some(json!("last words")));
    assert_eq!(subscription.next().await, None);
    assert_eq!(subscription.next().await, None);

    // The client closes.
    let (client, mut ha) = connect().await;
    let (mut first, _) = subscribe(&client, &mut ha).await;
    let (mut second, _) = subscribe(&client, &mut ha).await;
    client.close();
    assert_eq!(first.next().await, None);
    assert_eq!(second.next().await, None);
}

#[tokio::test]
async fn invalid_json_is_a_protocol_error() {
    let (client, mut ha) = connect().await;
    ha.send_text("{\"id\": 2, \"type\": ").await;
    assert!(matches!(
        client.closed().await,
        CloseReason::Protocol(reason) if reason.contains("JSON")
    ));
    ha.expect_end().await;
}

#[tokio::test]
async fn dropping_every_handle_closes_the_socket() {
    let (client, mut ha) = connect().await;
    let (mut subscription, id) = subscribe(&client, &mut ha).await;

    // A subscription keeps the connection open without any `Client`.
    drop(client);
    ha.send(event(id, json!("still here"))).await;
    assert_eq!(subscription.next().await, Some(json!("still here")));

    drop(subscription);
    ha.expect_end().await;
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_ping_closes_the_connection() {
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
}

#[tokio::test(start_paused = true)]
async fn a_ping_timeout_fails_calls_and_ends_subscriptions() {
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
}

#[tokio::test(start_paused = true)]
async fn answered_pings_keep_the_connection_open() {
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
}

#[tokio::test]
async fn connects_over_tcp_from_an_http_url() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binding");
    let port = listener.local_addr().expect("an address").port();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accepting");
        let mut path = String::new();
        let ws =
            tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response: Response| {
                path = request.uri().path().to_owned();
                Ok(response)
            })
            .await
            .expect("the WebSocket handshake");
        let mut ha = FakeHa { ws };
        ha.authenticate().await;

        assert_eq!(ha.receive().await, json!({"id": 2, "type": "get_config"}));
        ha.send(success(2, json!({"version": VERSION}))).await;
        ha.expect_end().await;
        path
    });

    let client = Client::connect(&format!("http://127.0.0.1:{port}"), TOKEN)
        .await
        .expect("connecting");
    assert_eq!(client.ha_version(), VERSION);
    assert_eq!(
        client.call("get_config", Value::Null).await,
        Ok(json!({"version": VERSION}))
    );
    client.close();
    assert_eq!(client.closed().await, CloseReason::Requested);

    assert_eq!(server.await.expect("the server task"), "/api/websocket");
}

#[tokio::test]
async fn a_url_that_is_not_http_or_websocket_is_rejected() {
    let result = Client::connect("mqtt://127.0.0.1:1883", TOKEN).await;
    assert!(
        matches!(result, Err(ConnectError::InvalidUrl { .. })),
        "{result:?}"
    );
}

#[cfg(not(feature = "rustls"))]
#[tokio::test]
async fn tls_urls_need_the_rustls_feature() {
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
}

/// No TLS server here: this only shows that a TLS URL reaches the TLS handshake (the TLS
/// stack is set up and fails on a peer that hangs up) instead of being refused up front.
#[cfg(feature = "rustls")]
#[tokio::test]
async fn tls_urls_start_a_tls_handshake() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binding");
    let port = listener.local_addr().expect("an address").port();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accepting");
        drop(stream);
    });

    let result = Client::connect(&format!("https://127.0.0.1:{port}"), TOKEN).await;
    assert!(
        matches!(result, Err(ConnectError::Transport(_))),
        "{result:?}"
    );
    server.await.expect("the server task");
}
