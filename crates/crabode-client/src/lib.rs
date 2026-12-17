//! Home Assistant WebSocket API client: connect, authenticate, send commands, subscribe.
//!
//! This crate is the protocol and nothing else. It does not reconnect, keeps no state, and
//! knows no command: commands and their results are JSON.
//!
//! ```no_run
//! use crabode_client::Client;
//! use serde_json::json;
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let client = Client::connect("http://homeassistant.local:8123", "long-lived token").await?;
//! println!("Home Assistant {}", client.ha_version());
//!
//! // A command and its result.
//! let fields = json!({
//!     "domain": "light",
//!     "service": "turn_on",
//!     "target": {"entity_id": "light.porch"},
//! });
//! client.call("call_service", fields).await?;
//!
//! // A subscription is a stream of event payloads; dropping it unsubscribes.
//! let mut changes = client
//!     .subscribe("subscribe_events", json!({"event_type": "state_changed"}))
//!     .await?;
//! while let Some(event) = changes.next().await {
//!     println!("{event}");
//! }
//!
//! // The stream ended, so the connection did.
//! println!("closed: {}", client.closed().await);
//! # Ok(())
//! # }
//! ```
//!
//! # What an error means
//!
//! A command that fails was either [not sent](CallError::NotSent), sent with the
//! [outcome unknown](CallError::OutcomeUnknown), or [refused](CallError::Refused) by Home
//! Assistant. The client never retries, because only the caller knows whether a command is
//! safe to repeat.
//!
//! # Cargo features
//!
//! - `rustls`: `https://` and `wss://` URLs, through rustls with the `aws-lc-rs` crypto provider
//!   and the certificate authorities of the operating system. Off by default, so the
//!   default build has no TLS stack.
//!
//! See `docs/design.md` in the repository root.

mod client;
mod connection;
mod error;
#[cfg(feature = "rustls")]
mod tls;
mod url;

pub use client::{Client, ClientOptions, Subscription};
pub use error::{CallError, CloseReason, ConnectError, TransportError};
