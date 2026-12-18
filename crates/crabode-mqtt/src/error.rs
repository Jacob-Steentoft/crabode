//! The error types.

use std::fmt;

/// Why the broker refused a connection (the return code of its `CONNACK`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// The broker does not speak MQTT 3.1.1 (return code 1).
    #[error("the broker does not support MQTT 3.1.1")]
    UnacceptableProtocolVersion,
    /// The broker did not accept the client id (return code 2).
    #[error("the broker rejected the client id")]
    IdentifierRejected,
    /// The broker is there but cannot serve now (return code 3). The only refusal that
    /// is retried: the broker may be starting.
    #[error("the broker is not available")]
    ServerUnavailable,
    /// The user name or the password is wrong (return code 4).
    #[error("the user name or password was refused")]
    BadCredentials,
    /// The client is not allowed to connect (return code 5).
    #[error("the client is not authorized to connect")]
    NotAuthorized,
}

impl Refusal {
    /// The refusal for a return code of `CONNACK`, if it is a refusal.
    pub(crate) fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::UnacceptableProtocolVersion,
            2 => Self::IdentifierRejected,
            3 => Self::ServerUnavailable,
            4 => Self::BadCredentials,
            5 => Self::NotAuthorized,
            _ => return None,
        })
    }

    #[cfg(feature = "testing")]
    /// The return code of `CONNACK`.
    pub(crate) fn code(self) -> u8 {
        match self {
            Self::UnacceptableProtocolVersion => 1,
            Self::IdentifierRejected => 2,
            Self::ServerUnavailable => 3,
            Self::BadCredentials => 4,
            Self::NotAuthorized => 5,
        }
    }

    /// Whether trying again with the same settings is pointless. Everything but
    /// [`ServerUnavailable`](Self::ServerUnavailable).
    #[must_use]
    pub fn is_permanent(self) -> bool {
        self != Self::ServerUnavailable
    }
}

/// Why a connection to the broker could not be made or ended.
///
/// The enum may grow.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LinkError {
    /// Connecting, reading or writing failed.
    #[error("connection error: {0}")]
    Io(String),
    /// The broker closed the connection.
    #[error("the broker closed the connection")]
    PeerClosed,
    /// The broker said nothing for one and a half keep-alive periods (it answers a ping).
    #[error("the broker went silent: no answer within one and a half keep-alive periods")]
    KeepAliveTimeout,
    /// The connection or the `CONNECT` handshake took longer than
    /// [`Options::connect_timeout`](crate::Options::connect_timeout).
    #[error("the broker did not answer the connection request in time")]
    ConnectTimeout,
    /// The broker sent something that is not valid MQTT 3.1.1 (or that this client does not
    /// speak).
    #[error("protocol error: {0}")]
    Protocol(String),
    /// The broker refused the connection.
    #[error("the broker refused the connection: {0}")]
    Refused(Refusal),
}

impl LinkError {
    /// Whether the client gives up on this error instead of trying again: the broker
    /// refused the connection for a reason that waiting does not change (wrong user or
    /// password, not authorized, a client id it rejects, a protocol version it does not
    /// speak).
    #[must_use]
    pub fn is_fatal(&self) -> bool {
        matches!(self, Self::Refused(refusal) if refusal.is_permanent())
    }
}

impl From<std::io::Error> for LinkError {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset => {
                Self::PeerClosed
            }
            _ => Self::Io(error.to_string()),
        }
    }
}

/// Why the client is no longer connecting. See [`ConnectionState::Closed`](crate::ConnectionState).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CloseReason {
    /// [`Client::shutdown`](crate::Client::shutdown) was called.
    Requested,
    /// Every handle ([`Client`](crate::Client) and [`Subscription`](crate::Subscription))
    /// was dropped. The connection was closed without `DISCONNECT`, so the broker
    /// publishes the last will.
    Abandoned,
    /// The broker refused the connection in a way that waiting does not fix
    /// ([`LinkError::is_fatal`]). The client does not try again.
    Fatal(LinkError),
}

impl std::error::Error for CloseReason {}

impl fmt::Display for CloseReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Requested => f.write_str("the client was shut down"),
            Self::Abandoned => f.write_str("every handle of the client was dropped"),
            Self::Fatal(error) => write!(f, "giving up: {error}"),
        }
    }
}

/// Whether a failed call can be repeated: what is known about what happened on the other side.
///
/// From [`PublishError::delivery`], [`SubscribeError::delivery`] and
/// [`DeclareError::delivery`](crate::entities::DeclareError::delivery). The enum may grow: treat a
/// variant that is not known like [`Unknown`](Self::Unknown).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Delivery {
    /// It certainly never left, so sending it again is safe.
    NotSent,
    /// It may have happened: the broker may or may not have it.
    Unknown,
    /// The other side answered that it failed (a subscription the broker refused).
    Refused,
    /// It happened, and the failure is on our side.
    Done,
}

/// Why a [`publish`](crate::Client::publish) failed.
///
/// The variants say what the broker may have done, which decides whether repeating the
/// publish is safe. Only [`OutcomeUnknown`](Self::OutcomeUnknown) leaves that open; see
/// [`not_sent`](Self::not_sent). The client never repeats a publish by itself, except the
/// one thing it says it queues (retained QoS 1 publishes while disconnected).
///
/// The enum may grow. Code that decides whether to repeat a publish should treat a variant it
/// does not know like `OutcomeUnknown`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PublishError {
    /// There was no connection to the broker, and this publish is not one of those that wait
    /// for it. Nothing was sent.
    #[error("the message was not sent: not connected to the broker")]
    NotConnected,
    /// The publish was queued during a disconnection, and a newer publish to the same topic
    /// took its place before the connection came back. It was never sent, on purpose.
    #[error("the message was not sent: a newer message to the same topic replaced it")]
    Superseded,
    /// The client has been shut down or has given up. Nothing was sent.
    #[error("the message was not sent: the client is closed")]
    Closed,
    /// The message cannot be sent as it is (an invalid topic, a payload that is too large).
    /// Nothing was sent.
    #[error("the message was not sent: {0}")]
    Invalid(&'static str),
    /// The message was handed to the connection and the connection ended before the broker
    /// acknowledged it (QoS 1), or while it was being written. The broker may or may not have
    /// it.
    #[error(
        "the connection ended before the broker acknowledged the message: the outcome is unknown"
    )]
    OutcomeUnknown,
}

impl PublishError {
    /// Whether the message was certainly not sent. Everything but
    /// [`OutcomeUnknown`](Self::OutcomeUnknown).
    #[must_use]
    pub fn not_sent(&self) -> bool {
        !matches!(self, Self::OutcomeUnknown)
    }

    /// Whether the broker may or may not have the message: the connection ended before it
    /// acknowledged it. The opposite of [`not_sent`](Self::not_sent), and the one case where
    /// publishing again can deliver the message twice.
    #[must_use]
    pub fn outcome_unknown(&self) -> bool {
        !self.not_sent()
    }

    /// Whether the call can be repeated: [`Delivery::NotSent`] for everything but
    /// [`OutcomeUnknown`](Self::OutcomeUnknown), which is [`Delivery::Unknown`].
    #[must_use]
    pub fn delivery(&self) -> Delivery {
        if self.not_sent() {
            Delivery::NotSent
        } else {
            Delivery::Unknown
        }
    }
}

/// Why a [`subscribe`](crate::Client::subscribe) failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SubscribeError {
    /// The topic filter is not valid (`#` that is not the last level, `+` inside a level, empty).
    #[error("invalid topic filter")]
    InvalidFilter,
    /// The broker refused the subscription (it answered `0x80`), for example because the
    /// client may not read that topic.
    #[error("the broker refused the subscription")]
    Refused,
    /// The client has been shut down or has given up.
    #[error("the client is closed")]
    Closed,
}

impl SubscribeError {
    /// Whether the call can be repeated: [`Delivery::Refused`] when the broker refused the
    /// subscription, [`Delivery::NotSent`] for the others (nothing was asked of the broker).
    #[must_use]
    pub fn delivery(&self) -> Delivery {
        match self {
            Self::Refused => Delivery::Refused,
            Self::InvalidFilter | Self::Closed => Delivery::NotSent,
        }
    }
}

/// A setting in [`Options`](crate::Options) that makes no sense. Returned by
/// [`Client::start`](crate::Client::start); nothing was started.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid MQTT options: {reason}")]
pub struct OptionsError {
    pub(crate) reason: &'static str,
}

impl OptionsError {
    /// What is wrong.
    #[must_use]
    pub fn reason(&self) -> &'static str {
        self.reason
    }
}
