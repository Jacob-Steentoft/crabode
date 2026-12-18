#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(test(attr(deny(warnings), allow(dead_code, unused_variables))))]
#![doc = include_str!("../README.md")]

//! # What an error means
//!
//! A command that fails was either [not sent](CallError::NotSent), sent with the
//! [outcome unknown](CallError::OutcomeUnknown), or [refused](CallError::Refused) by Home
//! Assistant. The client never retries, because only the caller knows whether a command is
//! safe to repeat.
//!
//! A refusal carries Home Assistant's [`ErrorCode`] and, when it has them, the
//! [`Translation`] fields of the message.
//!
//! # Typed commands
//!
//! [`command`] has a type for each command of the WebSocket API, sent with [`Client::send`]
//! and [`Client::subscribe_to`]. [`Client::call`] and [`Client::subscribe`] send any command
//! as JSON.
//!
//! # As a Home Assistant app (add-on)
//!
//! [`Client::connect_to_supervisor`] connects through the Supervisor's proxy
//! ([`SUPERVISOR_URL`]) with the token in `SUPERVISOR_TOKEN`.
//!
//! # Cargo features
//!
//! - `rustls`: `https://` and `wss://` URLs, through rustls with the `aws-lc-rs` crypto provider
//!   and the certificate authorities of the operating system. Off by default, so the
//!   default build has no TLS stack.
//!
//! See `docs/design.md` in the repository root.

mod client;
pub mod command;
mod connection;
mod error;
#[cfg(feature = "rustls")]
mod tls;
#[cfg_attr(not(fuzzing), allow(unreachable_pub))]
#[cfg_attr(fuzzing, allow(missing_docs))]
mod url;

pub use client::{Client, ClientOptions, Subscription};
pub use crabode_queue::Lagged;
pub use error::{
    CallError, CloseReason, ConnectError, ErrorCode, Refusal, Translation, TransportError,
};
pub use url::{SUPERVISOR_TOKEN_VARIABLE, SUPERVISOR_URL};

#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzzing {
    pub use crate::url::websocket_url;
}
