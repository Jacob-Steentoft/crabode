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

## Entities in a few lines

```
use crabode_mqtt::entities::Entities;
use crabode_mqtt::testing::FakeBroker;
use crabode_mqtt::Options;

# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
# let broker = FakeBroker::new();
// In a program: `.start(Tcp::new("localhost:1883"), options)`.
let entities = Entities::builder("porch-automations")
    .start(broker.connector(), Options::new("porch-automations"))?;

// Announced to Home Assistant by MQTT discovery. `declare` waits for the connection, so it is
// called once, with `?`.
let mode = entities.select("porch_mode", ["auto", "on", "off"]).declare().await?;
mode.set("auto").await?;
assert!(broker.discovered("select", "porch_mode").is_some());
# Ok::<(), Box<dyn std::error::Error>>(())
# }).unwrap();
```

## Modules

| Module | What is in it |
|---|---|
| crate root | [`Client`], [`Options`], [`Publish`], [`Message`], [`QoS`], [`Subscription`], [`ConnectionState`], the errors, and the transports [`Connect`] and [`Tcp`] (`Tls` with the feature `rustls`). |
| [`entities`] | [`Entities`][entities::Entities], a builder and a handle for each of the 29 platforms Home Assistant discovers over MQTT, [`Device`][entities::Device] and [`DeviceEntities`][entities::DeviceEntities] for device discovery. |
| [`env`] | [`Broker`][env::Broker]: the broker's address and login from environment variables. |
| [`supervisor`] | [`MqttService`][supervisor::MqttService]: the broker that the Supervisor gives an app (add-on). |
| [`testing`] | [`FakeBroker`][testing::FakeBroker], with the feature `testing`. |

## Cargo features

| Feature | Default | What it adds |
|---|---|---|
| `testing` | off | `testing::FakeBroker`, an MQTT broker that speaks the real protocol in memory, for tests on Tokio's paused clock. |
| `rustls` | off | `Tls`: MQTT over TLS through rustls with the `aws-lc-rs` crypto provider, and TLS for `supervisor::MqttService` and `env::Broker`. |

## More

- [CHANGELOG](https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md)
- [What is checked against which specification](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md) (sections 4 to 6)
- [How it works and why](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/design.md)
- The [`crabode`](https://github.com/Jacob-Steentoft/crabode) crate, which re-exports this one as `crabode::mqtt` and has the runnable examples.

[`Client`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/struct.Client.html
[`Options`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/struct.Options.html
[`Publish`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/struct.Publish.html
[`Message`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/struct.Message.html
[`QoS`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/enum.QoS.html
[`Subscription`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/struct.Subscription.html
[`ConnectionState`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/enum.ConnectionState.html
[`Connect`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/trait.Connect.html
[`Tcp`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/struct.Tcp.html
[`entities`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/entities/index.html
[`env`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/env/index.html
[`supervisor`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/supervisor/index.html
[`testing`]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/testing/index.html
[entities::Entities]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/entities/struct.Entities.html
[entities::Device]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/entities/struct.Device.html
[entities::DeviceEntities]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/entities/struct.DeviceEntities.html
[env::Broker]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/env/struct.Broker.html
[supervisor::MqttService]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/supervisor/struct.MqttService.html
[testing::FakeBroker]: https://docs.rs/crabode-mqtt/latest/crabode_mqtt/testing/struct.FakeBroker.html
