//! What is sent and received ([`Publish`], [`Message`], [`QoS`]) and the settings of a
//! connection ([`Options`]).

use std::fmt;
use std::num::NonZeroUsize;
use std::time::Duration;

use crate::OptionsError;
use crate::topic;

/// The delivery guarantee of one message. QoS 2 is not supported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[non_exhaustive]
pub enum QoS {
    /// Fire and forget: sent once, no acknowledgement.
    #[default]
    AtMostOnce,
    /// Acknowledged by the receiver. A message may arrive more than once.
    AtLeastOnce,
}

/// A message to publish: also the shape of a last will.
///
/// ```
/// use crabode_mqtt::{Publish, QoS};
///
/// let state = Publish::text("porch/light/state", "ON")
///     .qos(QoS::AtLeastOnce)
///     .retain(true);
/// assert_eq!(state.payload, b"ON");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publish {
    /// The topic: no wildcards, not empty.
    pub topic: String,
    /// The payload. May be empty (a retained message with an empty payload deletes the
    /// retained message of the topic).
    pub payload: Vec<u8>,
    /// The delivery guarantee.
    pub qos: QoS,
    /// Whether the broker keeps the message for clients that subscribe later.
    pub retain: bool,
}

impl Publish {
    /// A message with a payload of bytes: QoS 0, not retained.
    #[must_use]
    pub fn new(topic: impl Into<String>, payload: impl Into<Vec<u8>>) -> Self {
        Self {
            topic: topic.into(),
            payload: payload.into(),
            qos: QoS::AtMostOnce,
            retain: false,
        }
    }

    /// A message with a text payload (UTF-8): QoS 0, not retained.
    #[must_use]
    pub fn text(topic: impl Into<String>, payload: impl AsRef<str>) -> Self {
        Self::new(topic, payload.as_ref().as_bytes())
    }

    /// Sets the [`qos`](Self::qos).
    #[must_use]
    pub fn qos(mut self, qos: QoS) -> Self {
        self.qos = qos;
        self
    }

    /// Sets the [`retain`](Self::retain) flag.
    #[must_use]
    pub fn retain(mut self, retain: bool) -> Self {
        self.retain = retain;
        self
    }
}

/// A message received on a subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The topic it was published to (never a filter).
    pub topic: String,
    /// The payload.
    pub payload: Vec<u8>,
    /// Whether this is a retained message that the broker delivered because the stream
    /// subscribed (or subscribed again after a reconnect), as opposed to a message that was
    /// published while the stream was subscribed.
    pub retain: bool,
}

impl Message {
    /// The payload as text, if it is valid UTF-8.
    #[must_use]
    pub fn payload_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.payload).ok()
    }
}

/// The settings of a connection. Start from [`Options::new`].
///
/// The password is never shown by `Debug`.
///
/// ```
/// use std::time::Duration;
/// use crabode_mqtt::{Options, Publish, QoS};
///
/// let options = Options::new("automations")
///     .credentials("user", "password")
///     .keep_alive(Duration::from_secs(20))
///     // What the broker publishes when the connection is lost without a goodbye.
///     .will(Publish::text("automations/availability", "offline").qos(QoS::AtLeastOnce).retain(true));
/// ```
#[derive(Clone)]
pub struct Options {
    pub(crate) client_id: String,
    pub(crate) credentials: Option<(String, String)>,
    pub(crate) keep_alive: Duration,
    pub(crate) will: Option<Publish>,
    pub(crate) connect_timeout: Duration,
    pub(crate) max_packet_size: usize,
    pub(crate) queue_limit: NonZeroUsize,
}

impl Options {
    /// Settings with a client id and the defaults: no credentials, no last will, a keep-alive
    /// of 30 seconds, 10 seconds to connect, packets up to 16 MiB, and 4096 messages waiting
    /// per stream.
    ///
    /// The id names the client to the broker. Two clients with the same id push each other
    /// off the broker, so it must be unique per program. (They do not fight in a tight loop:
    /// each one that is pushed off reconnects after its backoff, 1 s, 2 s, 4 s, ... up to a
    /// minute, because a connection that is taken over within a minute is not "good" enough
    /// to start the backoff over. It does go on for ever, and each round loses messages, so a
    /// log full of "the broker closed the connection" is the sign.)
    #[must_use]
    pub fn new(client_id: impl Into<String>) -> Self {
        Self {
            client_id: client_id.into(),
            credentials: None,
            keep_alive: Duration::from_secs(30),
            will: None,
            connect_timeout: Duration::from_secs(10),
            max_packet_size: 16 * 1024 * 1024,
            queue_limit: crabode_queue::DEFAULT_LIMIT,
        }
    }

    /// A user name and password.
    #[must_use]
    pub fn credentials(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        self.credentials = Some((username.into(), password.into()));
        self
    }

    /// The keep-alive: the client pings the broker when it has sent nothing, or has heard
    /// nothing, for this long (so it also pings while it only publishes at QoS 0), and gives up
    /// on a broker that has not answered a ping within half as long again. Rounded up to whole
    /// seconds; at most 65535 s; zero turns the keep-alive off (a connection that dies silently
    /// is then not noticed). Default: 30 seconds.
    #[must_use]
    pub fn keep_alive(mut self, keep_alive: Duration) -> Self {
        self.keep_alive = keep_alive;
        self
    }

    /// The last will: the message the broker publishes if the connection ends without a
    /// `DISCONNECT` (the program crashed, the network broke, the keep-alive ran out).
    /// [`Client::shutdown`](crate::Client::shutdown) makes the broker discard it.
    #[must_use]
    pub fn will(mut self, will: Publish) -> Self {
        self.will = Some(will);
        self
    }

    /// How long one attempt to connect (the transport and the `CONNECT` handshake together)
    /// may take. Default: 10 seconds.
    #[must_use]
    pub fn connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.connect_timeout = connect_timeout;
        self
    }

    /// The largest packet, in bytes, that is sent or accepted. A larger one from the broker
    /// ends the connection. Default: 16 MiB.
    #[must_use]
    pub fn max_packet_size(mut self, max_packet_size: usize) -> Self {
        self.max_packet_size = max_packet_size;
        self
    }

    /// How many messages a [`Subscription`](crate::Subscription), and the commands of an
    /// entity, hold for a reader that has not taken them yet. When a reader is that far
    /// behind, newer messages are dropped and the reader gets one [`Lagged`](crate::Lagged)
    /// with their number in their place. Default: 4096.
    #[must_use]
    pub fn queue_limit(mut self, queue_limit: NonZeroUsize) -> Self {
        self.queue_limit = queue_limit;
        self
    }

    /// The keep-alive as the protocol carries it, in seconds.
    pub(crate) fn keep_alive_secs(&self) -> u16 {
        u16::try_from(self.keep_alive.as_secs() + u64::from(self.keep_alive.subsec_nanos() > 0))
            .unwrap_or(u16::MAX)
    }

    pub(crate) fn validate(&self) -> Result<(), OptionsError> {
        let reason = if self.client_id.len() > 65_535 || self.client_id.contains('\0') {
            "the client id is too long or contains a NUL"
        } else if self.credentials.as_ref().is_some_and(|(user, password)| {
            user.len() > 65_535 || password.len() > 65_535 || user.contains('\0')
        }) {
            "the user name or the password is too long (or the user name contains a NUL)"
        } else if self.keep_alive > Duration::from_secs(65_535) {
            "the keep-alive must be at most 65535 seconds"
        } else if self.connect_timeout.is_zero() {
            "the connect timeout must not be zero"
        } else if self.max_packet_size < 64 {
            "the largest packet must be at least 64 bytes"
        } else if self.max_packet_size > 268_435_455 {
            "the largest packet must be at most 268435455 bytes (the protocol's limit)"
        } else if let Some(will) = &self.will {
            if !topic::is_valid_topic(&will.topic) {
                "the topic of the last will is not a valid topic"
            } else if will.payload.len() > 65_535 {
                "the payload of the last will must be at most 65535 bytes"
            } else {
                return Ok(());
            }
        } else {
            return Ok(());
        };
        Err(OptionsError { reason })
    }
}

impl fmt::Debug for Options {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Options")
            .field("client_id", &self.client_id)
            .field("username", &self.credentials.as_ref().map(|(user, _)| user))
            .field("keep_alive", &self.keep_alive)
            .field("will", &self.will)
            .field("connect_timeout", &self.connect_timeout)
            .field("max_packet_size", &self.max_packet_size)
            .field("queue_limit", &self.queue_limit)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_is_not_in_debug_output() {
        let options = Options::new("me").credentials("user", "hunter2");
        let shown = format!("{options:?}");
        assert!(shown.contains("user"));
        assert!(!shown.contains("hunter2"));
    }

    #[test]
    fn keep_alive_rounds_up_to_seconds() {
        let secs = |ms| {
            Options::new("x")
                .keep_alive(Duration::from_millis(ms))
                .keep_alive_secs()
        };
        assert_eq!(secs(0), 0);
        assert_eq!(secs(1), 1);
        assert_eq!(secs(1000), 1);
        assert_eq!(secs(1001), 2);
    }

    #[test]
    fn nonsense_is_refused() {
        let bad = [
            Options::new("x").keep_alive(Duration::from_secs(70_000)),
            Options::new("x").connect_timeout(Duration::ZERO),
            Options::new("x").max_packet_size(3),
            Options::new("x").will(Publish::new("a/+", "x")),
            Options::new("x").will(Publish::new("a", vec![0; 70_000])),
            Options::new("a\0b"),
        ];
        for options in bad {
            assert!(options.validate().is_err(), "{options:?}");
        }
        assert!(Options::new("").validate().is_ok());
    }
}
