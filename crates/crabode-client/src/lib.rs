#![doc = include_str!("../README.md")]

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
