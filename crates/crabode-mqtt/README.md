# crabode-mqtt

An MQTT 3.1.1 connection that survives its own connections, and on top of it the entities that a
program owns in Home Assistant: typed sensors, switches, selects, numbers, buttons, texts and
thermostats, announced by MQTT discovery: each on its own, or a whole device in one config.

Most programs want [`crabode`](https://github.com/Jacob-Steentoft/crabode) instead: with its feature `mqtt` it
re-exports this crate as `crabode::mqtt`, and `Ha::mqtt()` gives each automation its entities.
Use this crate on its own for an MQTT client that is not tied to the runtime.

Home Assistant lets an outside program own real entities only through MQTT discovery. That
needs a connection to the broker that outlives network breaks and broker restarts, because
the entities do. This crate is that connection: MQTT 3.1.1 over a byte stream, with
publish, subscribe, a last will and reconnects. On top of it, the `entities` module
owns the entities themselves: discovery messages, typed sensors, selects and thermostats,
their state and their commands.

```
use std::time::Duration;

use crabode_mqtt::testing::FakeBroker;
use crabode_mqtt::{Client, Options, Publish, QoS};

# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
// In a program: `Client::start(Tcp::new("localhost:1883"), options)`.
let broker = FakeBroker::new();
let options = Options::new("automations")
    .credentials("user", "password")
    // Published by the broker if this program vanishes without saying goodbye.
    .will(Publish::text("automations/availability", "offline").qos(QoS::AtLeastOnce).retain(true));
let client = Client::start(broker.connector(), options)?;

// On every connection, the first one and every reconnect: say that we are here.
client.on_connect(|_| {
    vec![Publish::text("automations/availability", "online").qos(QoS::AtLeastOnce).retain(true)]
});
client.wait_connected().await?;

// Commands arrive as a stream. It goes on across reconnects. An `Err` (the `?` here) would
// say that this reader fell so far behind that messages were dropped.
let mut commands = client.subscribe("porch/light/set").await?;
broker.publish(Publish::text("porch/light/set", "ON"));
let command = commands.next().await.expect("a command")?;
assert_eq!(command.payload_str(), Some("ON"));

// State is retained, so that a restart of Home Assistant finds it.
client
    .publish(Publish::text("porch/light/state", "ON").qos(QoS::AtLeastOnce).retain(true))
    .await?;

// A clean end: the farewell is published, and the broker forgets the last will.
client
    .shutdown(Some(Publish::text("automations/availability", "offline").qos(QoS::AtLeastOnce).retain(true)))
    .await?;
assert!(broker.delivered_wills().is_empty());
assert_eq!(broker.retained("automations/availability").unwrap().payload, b"offline");
# let _ = Duration::ZERO;
# Ok::<(), Box<dyn std::error::Error>>(())
# }).unwrap();
```
