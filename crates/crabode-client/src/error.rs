//! The error and close-reason types.

use tokio_tungstenite::tungstenite;

/// Why [`Client::connect`](crate::Client::connect) failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConnectError {
    /// The URL is not one this client understands.
    #[error("invalid Home Assistant URL `{url}`: {reason}")]
    InvalidUrl {
        /// The URL as it was given.
        url: String,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// A setting in [`ClientOptions`](crate::ClientOptions) makes no sense. Nothing was sent.
    #[error("invalid client options: {reason}")]
    InvalidOptions {
        /// What is wrong.
        reason: &'static str,
    },
    /// The URL needs TLS (`https://` or `wss://`), and this build has no TLS support.
    #[error("`{url}` needs TLS, but crabode-client was built without its `rustls` feature")]
    TlsNotEnabled {
        /// The URL as it was given.
        url: String,
    },
    /// The TCP connection, the TLS session or the WebSocket handshake failed.
    #[error("could not connect to Home Assistant: {0}")]
    Transport(#[source] TransportError),
    /// Home Assistant rejected the access token (`auth_invalid`).
    #[error("Home Assistant rejected the access token: {message}")]
    AuthInvalid {
        /// The message Home Assistant sent with the rejection.
        message: String,
    },
    /// The peer sent something other than the Home Assistant authentication messages.
    #[error("unexpected message during authentication: {0}")]
    Protocol(String),
    /// The connection closed before authentication finished.
    #[error("the connection closed during authentication")]
    Closed,
}

/// An error from the transport under the protocol: I/O, TLS or WebSocket framing.
///
/// Opaque, so that the WebSocket library is not part of this crate's API. Use `Display` or
/// [`std::error::Error::source`] to look inside.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct TransportError(Box<tungstenite::Error>);

impl From<tungstenite::Error> for TransportError {
    fn from(error: tungstenite::Error) -> Self {
        Self(Box::new(error))
    }
}

impl From<tungstenite::Error> for ConnectError {
    fn from(error: tungstenite::Error) -> Self {
        Self::Transport(error.into())
    }
}

/// Why a [`call`](crate::Client::call) or [`subscribe`](crate::Client::subscribe) failed.
///
/// The variants tell the caller what Home Assistant may have done, which decides whether
/// repeating the command is safe. The client itself never retries.
///
/// The enum may grow. Code that decides whether to repeat a command should treat a variant
/// it does not know like [`OutcomeUnknown`](Self::OutcomeUnknown).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CallError {
    /// The connection had already ended. Nothing was sent; Home Assistant did nothing.
    #[error("the command was not sent: the connection is closed")]
    NotSent,
    /// The command was handed to the socket, and the connection ended before the reply.
    /// Home Assistant may or may not have carried it out.
    #[error("the connection ended before the reply: the outcome of the command is unknown")]
    OutcomeUnknown,
    /// Home Assistant answered with `success: false`.
    #[error("Home Assistant refused the command: {message} ({code})")]
    Refused {
        /// The error code, such as `not_found` or `unauthorized`.
        code: String,
        /// The human-readable message.
        message: String,
    },
    /// The `fields` argument was neither a JSON object nor `null`. Nothing was sent.
    #[error("the command fields must be a JSON object or null")]
    InvalidFields,
}

/// Why the connection ended. See [`Client::closed`](crate::Client::closed).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CloseReason {
    /// [`Client::close`](crate::Client::close) was called, or every handle was dropped.
    #[error("the connection was closed on request")]
    Requested,
    /// Home Assistant closed the connection, with or without a closing handshake.
    #[error("Home Assistant closed the connection")]
    PeerClosed,
    /// Reading from or writing to the socket failed.
    #[error("connection lost: {0}")]
    Io(String),
    /// The peer sent something that is not valid WebSocket or not valid JSON.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// After a `ping`, nothing arrived from Home Assistant within
    /// [`ClientOptions::pong_timeout`](crate::ClientOptions).
    #[error("Home Assistant did not answer a ping in time")]
    HeartbeatTimeout,
}

impl From<tungstenite::Error> for CloseReason {
    fn from(error: tungstenite::Error) -> Self {
        use tungstenite::Error;
        use tungstenite::error::ProtocolError;
        match error {
            Error::ConnectionClosed
            | Error::AlreadyClosed
            | Error::Protocol(ProtocolError::ResetWithoutClosingHandshake) => Self::PeerClosed,
            Error::Io(error) => Self::Io(error.to_string()),
            other => Self::Protocol(other.to_string()),
        }
    }
}
