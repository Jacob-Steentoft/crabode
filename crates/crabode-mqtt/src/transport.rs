//! How the client gets a byte stream to the broker: [`Connect`].

use std::future::Future;
use std::io;
use std::pin::Pin;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

/// A byte stream the client can speak MQTT over: a TCP connection, a TLS session over one,
/// or an in-memory pipe in a test.
pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin + 'static {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> Stream for T {}

/// The future [`Connect::connect`] returns.
pub type ConnectFuture<'a> = Pin<Box<dyn Future<Output = io::Result<Box<dyn Stream>>> + Send + 'a>>;

/// Opens a new byte stream to the broker. The client calls it for the first connection and
/// again for every reconnect.
///
/// This is the one place where the transport is chosen:
///
/// - [`Tcp`] is a plain TCP connection;
/// - `Tls` is a TLS connection through rustls;
/// - [`FakeBroker::connector`](crate::testing::FakeBroker::connector) is an in-memory pipe;
/// - anything else (another TLS library, a WebSocket, a proxy): implement `Connect` so that it
///   opens the connection and returns the stream.
///
/// A `Box<dyn Connect>` and an `Arc` of a connector are connectors too, for a program that
/// chooses at run time.
///
/// There is no timeout here; the client applies
/// [`Options::connect_timeout`](crate::Options::connect_timeout) to the whole attempt.
pub trait Connect: Send + Sync + 'static {
    /// Opens a connection. The MQTT handshake has not started.
    ///
    /// # Cancel safety
    ///
    /// The client drops the future when [`Options::connect_timeout`](crate::Options::connect_timeout)
    /// runs out, so an implementation must be cancel safe: dropping the future leaves nothing
    /// open and nothing half done.
    fn connect(&self) -> ConnectFuture<'_>;
}

/// A plain TCP connection to `host:port`. The address is resolved again for every
/// connection.
///
/// ```
/// use crabode_mqtt::{Connect, Tcp};
///
/// // Nothing is connected here: the client opens the connection when it starts.
/// // In a program: `Client::start(connector, options)`.
/// let connector: Box<dyn Connect> = Box::new(Tcp::new("broker.example:1883"));
/// ```
#[derive(Debug, Clone)]
pub struct Tcp {
    address: String,
}

impl Tcp {
    /// The address as `host:port`, for example `localhost:1883`.
    #[must_use]
    pub fn new(address: impl Into<String>) -> Self {
        Self {
            address: address.into(),
        }
    }
}

impl Connect for Tcp {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(async move {
            let stream = TcpStream::connect(&self.address).await?;
            // Small packets, and latency matters more than their count: no Nagle.
            stream.set_nodelay(true)?;
            Ok(Box::new(stream) as Box<dyn Stream>)
        })
    }
}

impl<C: Connect + ?Sized> Connect for Box<C> {
    fn connect(&self) -> ConnectFuture<'_> {
        (**self).connect()
    }
}

impl<C: Connect + ?Sized> Connect for std::sync::Arc<C> {
    fn connect(&self) -> ConnectFuture<'_> {
        (**self).connect()
    }
}
