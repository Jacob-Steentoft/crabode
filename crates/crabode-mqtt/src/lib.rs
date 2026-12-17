//! An MQTT connection that survives its own connections: the foundation for entities that
//! the program owns.
//!
//! Home Assistant lets an outside program own real entities only through MQTT discovery. That
//! needs a connection to the broker that outlives network breaks and broker restarts, because
//! the entities do. This crate is that connection: MQTT 3.1.1 over a byte stream, with
//! publish, subscribe, a last will and reconnects. On top of it, the [`entities`] module
//! owns the entities themselves: discovery messages, typed sensors, selects and thermostats,
//! their state and their commands.
//!
//! ```
//! use std::time::Duration;
//!
//! use crabode_mqtt::testing::FakeBroker;
//! use crabode_mqtt::{Client, Options, Publish, QoS};
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! // In a program: `Client::start(Tcp::new("localhost:1883"), options)`.
//! let broker = FakeBroker::new();
//! let options = Options::new("automations")
//!     .credentials("user", "password")
//!     // Published by the broker if this program vanishes without saying goodbye.
//!     .will(Publish::text("automations/availability", "offline").qos(QoS::AtLeastOnce).retain(true));
//! let client = Client::start(broker.connector(), options)?;
//!
//! // On every connection, the first one and every reconnect: say that we are here.
//! client.on_connect(|_| {
//!     vec![Publish::text("automations/availability", "online").qos(QoS::AtLeastOnce).retain(true)]
//! });
//! client.wait_connected().await?;
//!
//! // Commands arrive as a stream. It goes on across reconnects.
//! let mut commands = client.subscribe("porch/light/set").await?;
//! broker.publish(Publish::text("porch/light/set", "ON"));
//! let command = commands.next().await.expect("a command");
//! assert_eq!(command.payload_str(), Some("ON"));
//!
//! // State is retained, so that a restart of Home Assistant finds it.
//! client
//!     .publish(Publish::text("porch/light/state", "ON").qos(QoS::AtLeastOnce).retain(true))
//!     .await?;
//!
//! // A clean end: the farewell is published, and the broker forgets the last will.
//! client
//!     .shutdown(Some(Publish::text("automations/availability", "offline").qos(QoS::AtLeastOnce).retain(true)))
//!     .await?;
//! assert!(broker.delivered_wills().is_empty());
//! assert_eq!(broker.retained("automations/availability").unwrap().payload, b"offline");
//! # let _ = Duration::ZERO;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! # }).unwrap();
//! ```
//!
//! # The session
//!
//! [`Client::start`] returns at once; a task of its own connects, and keeps connecting.
//!
//! - **Reconnects.** When the connection ends for any reason, or a try fails, the client waits
//!   1 s, then 2 s, 4 s, ... up to 60 s between tries, with no random part, so the times are
//!   exact on Tokio's paused clock. A connection that lasted a minute starts the backoff over.
//!   It is retried for ever, except for a refusal that waiting does not fix (see below).
//! - **What survives.** Subscriptions: the client subscribes again to every filter that has a
//!   live [`Subscription`], and the streams do not end. The broker sends the retained messages
//!   of each filter again, so a stream sees retained state once more after a reconnect (the
//!   [`Message::retain`] flag is how to tell it from news). Everything else is per connection:
//!   the client always asks for a clean session, so the broker keeps nothing for it between
//!   connections, and no message is repeated by the client.
//! - **Hooks.** [`Client::on_connect`] registers a function that runs on every connection and
//!   returns messages to publish first: the "online" availability message and the discovery
//!   messages go there, so that they are repeated after each reconnect, in the right order
//!   and before anything else.
//! - **Observing.** [`Client::state`] and [`Client::watch_state`] give the
//!   [`ConnectionState`]: connecting, connected (numbered), reconnecting (with the
//!   [`LinkError`] that caused it, the number of failed tries and the wait), or closed (with
//!   the [`CloseReason`]).
//! - **The keep-alive.** The client pings when it has sent nothing for [`Options::keep_alive`],
//!   and treats a broker that has said nothing for one and a half times that as gone
//!   ([`LinkError::KeepAliveTimeout`]), which is what finds a connection that died silently.
//!
//! # A publish while there is no connection
//!
//! There are two cases and one rule for each:
//!
//! - A **retained message at QoS 1** waits for the connection, and is sent first after the
//!   reconnect. Per topic only the latest is kept: a newer one replaces it, and the older
//!   call fails with [`PublishError::Superseded`]. The call returns when the broker has
//!   acknowledged the message, however long that takes.
//! - **Every other publish fails at once** with [`PublishError::NotConnected`], which says
//!   the message was certainly not sent.
//!
//! Why: a retained message is state, and state is the one thing where "the latest wins" is
//! exactly right. An entity that changes while the network is down should show its newest
//! value when the network is back, and the older values are of no use to anyone; the queue is
//! at most one message per topic, so it cannot grow without bound. Everything else is an
//! event (a command, a notification, a reading that is only meaningful now), and sending it
//! minutes later, out of order, is a surprise; the caller knows what a missed event means
//! and gets to decide. The rule is the same for the time before the first connection.
//!
//! # What an error means
//!
//! A publish that fails was either certainly **not sent** or its **outcome is unknown** (it
//! was handed to the connection and the connection ended before the broker acknowledged it).
//! [`PublishError::not_sent`] tells which. Nothing is retried except what is described above.
//!
//! # A refused login
//!
//! When the broker refuses the connection with *bad user name or password* or *not
//! authorized* (and for a client id it rejects, or a protocol version it does not speak), the
//! client **gives up**: the state becomes [`Closed`](ConnectionState::Closed) with
//! [`CloseReason::Fatal`] and the [`LinkError::Refused`] inside, `wait_connected` returns it,
//! and every call fails with `Closed`. Trying again with the same settings can only fail
//! again, and a loop that retries a wrong password is how a broker's log fills up and an
//! account gets locked. Whoever starts the client decides what happens next (stop the
//! program, or start a new client with new settings), the way `crabode-runtime` ends on a rejected
//! token. "Server unavailable" is the one refusal that is retried like any lost connection:
//! the broker is starting up. (Mosquitto 2 answers a wrong password with "not authorized",
//! not with "bad user name or password" as the specification suggests; both end the client.)
//!
//! # Shutting down
//!
//! A clean `DISCONNECT` makes the broker discard the last will, so a program that wants to
//! be marked offline has to say it: [`Client::shutdown`] publishes a final message, sends
//! `DISCONNECT` and closes. A program that is killed, a client whose handles are all dropped,
//! and a connection that breaks end without `DISCONNECT`, and the broker publishes the will.
//!
//! # Transports and TLS
//!
//! The client talks over anything that is `AsyncRead + AsyncWrite`: a [`Connect`] opens the
//! stream. [`Tcp`] is a plain TCP connection. TLS is not built in, to keep the default build
//! free of a TLS stack, but nothing prevents it: implement [`Connect`] around the library of
//! your choice.
//!
//! # The protocol
//!
//! MQTT 3.1.1 with QoS 0 and 1 (QoS 2 is not supported and not needed for Home Assistant),
//! written for this crate: the packets are encoded by hand in `packet.rs` with tests of the
//! encoding. The repository's rule is few, well-known dependencies; `rumqttc` is the usual
//! choice, but it opens its own sockets and cannot run over an in-memory stream, which the
//! tests here need to run on Tokio's paused clock, and the codec crates are unmaintained or
//! pull in a whole framework. See `docs/design.md`.
//!
//! # Entities
//!
//! [`entities`] is the layer a program normally uses: [`entities::Entities`] declares typed
//! entities (a select, a sensor, a thermostat, ...) by MQTT discovery, publishes their state,
//! turns what Home Assistant sends into typed commands, and keeps the program's availability
//! (`online` / the last will / `offline`). It is built on [`Client::on_connect`],
//! [`Client::subscribe`] and [`Subscription::retained`], which are also the way to build
//! something of your own.
//!
//! # Cargo features
//!
//! - `testing`: [`testing::FakeBroker`], a broker that speaks the real protocol in memory.
//!
//! See `docs/design.md` in the repository root.

mod client;
pub mod entities;
mod error;
mod options;
mod packet;
mod session;
#[cfg(feature = "testing")]
pub mod testing;
mod topic;
mod transport;

pub use client::{Client, ConnectInfo, ConnectionState, Subscription};
pub use error::{CloseReason, LinkError, OptionsError, PublishError, Refusal, SubscribeError};
pub use options::{Message, Options, Publish, QoS};
pub use transport::{Connect, ConnectFuture, Stream, Tcp};
