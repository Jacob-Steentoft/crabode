#![no_main]

use std::time::Duration;

use arbitrary::Arbitrary;
use crabode_client::{Client, ClientOptions};
use crabode_fuzz::run;
use futures_util::{SinkExt, StreamExt};
use libfuzzer_sys::fuzz_target;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Arbitrary)]
enum Kind {
    Result,
    Event,
    Pong,
    Other,
}

#[derive(Debug, Arbitrary)]
enum Frame {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Close,
    Typed {
        kind: Kind,
        id: u8,
        success: Option<bool>,
        payload: String,
    },
    Batch(Vec<Frame>),
}

#[derive(Debug, Arbitrary)]
struct Input {
    handshake: Option<(String, String)>,
    frames: Vec<Frame>,
}

fn json_of(frame: &Frame) -> Value {
    match frame {
        Frame::Text(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        Frame::Typed {
            kind,
            id,
            success,
            payload,
        } => {
            let payload: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
            let id = u64::from(*id % 6);
            match kind {
                Kind::Result => match success {
                    Some(success) => {
                        json!({"id": id, "type": "result", "success": success, "result": payload, "error": payload})
                    }
                    None => json!({"id": id, "type": "result", "result": payload}),
                },
                Kind::Event => json!({"id": id, "type": "event", "event": payload}),
                Kind::Pong => json!({"id": id, "type": "pong"}),
                Kind::Other => json!({"id": id, "type": payload}),
            }
        }
        Frame::Batch(frames) => Value::Array(frames.iter().map(json_of).collect()),
        _ => Value::Null,
    }
}

fn message(frame: &Frame) -> Message {
    match frame {
        Frame::Binary(bytes) => Message::binary(bytes.clone()),
        Frame::Ping(bytes) => Message::Ping(bytes.clone().into()),
        Frame::Close => Message::Close(None),
        Frame::Text(text) => Message::text(text.clone()),
        Frame::Typed { .. } | Frame::Batch(_) => Message::text(json_of(frame).to_string()),
    }
}

fuzz_target!(|input: Input| {
    run(async move {
        let (client_end, server_end) = tokio::io::duplex(1 << 16);
        let handshake = input.handshake.clone();
        let frames = input.frames;
        let server = async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(server_end).await else {
                return;
            };
            let (hello, reply) = match handshake {
                Some(pair) => pair,
                None => (
                    r#"{"type":"auth_required","ha_version":"2026.12.0"}"#.to_owned(),
                    r#"{"type":"auth_ok","ha_version":"2026.12.0"}"#.to_owned(),
                ),
            };
            if ws.send(Message::text(hello)).await.is_err() {
                return;
            }
            let _ = ws.next().await;
            if ws.send(Message::text(reply)).await.is_err() {
                return;
            }
            for frame in &frames {
                if ws.send(message(frame)).await.is_err() {
                    return;
                }
                tokio::task::yield_now().await;
            }
            while let Some(Ok(_)) = ws.next().await {}
        };
        let options = ClientOptions::default()
            .with_ping_interval(Duration::from_secs(30))
            .with_pong_timeout(Duration::from_secs(10));
        let client = async {
            let Ok(client) = Client::connect_over_with(client_end, "token", options).await else {
                return;
            };
            let calls = async {
                drop(client.call("get_config", Value::Null).await);
                drop(client.call("get_states", json!({"x": 1})).await);
            };
            let subscription = async {
                if let Ok(mut events) = client.subscribe("subscribe_events", Value::Null).await {
                    while let Some(event) = events.next().await {
                        drop(event);
                    }
                }
            };
            tokio::join!(calls, subscription, async {
                tokio::time::timeout(Duration::from_secs(3600), client.closed())
                    .await
                    .expect("the client noticed that the connection was dead");
            });
        };
        tokio::join!(server, client);
    });
});
