#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(test(attr(deny(warnings), allow(dead_code, unused_variables))))]
#![doc = include_str!("../README.md")]

//! # What an error means
//!
//! A command that fails was either [not sent](CallError::NotSent), sent with the
//! [outcome unknown](CallError::OutcomeUnknown), or [refused](CallError::Refused) by Home
//! Assistant, or carried out with a result that could not be read. [`CallError::delivery`]
//! gives the four as a [`Delivery`]. The client never retries, because only the caller knows
//! whether a command is safe to repeat.
//!
//! A refusal carries Home Assistant's [`ErrorCode`] and, when it has them, the
//! [`Translation`] fields of the message.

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
pub use crabode_queue::{Lagged, SkipLagged};
pub use error::{
    CallError, CloseReason, ConnectError, Delivery, ErrorCode, Refusal, Translation, TransportError,
};
pub use url::{SUPERVISOR_SOCKET_VARIABLE, SUPERVISOR_TOKEN_VARIABLE, SUPERVISOR_URL};

#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzzing {
    pub use crate::url::websocket_url;
}
