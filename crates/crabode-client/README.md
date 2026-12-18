# crabode-client

The Home Assistant WebSocket API client: connect, authenticate, send commands, subscribe, and
nothing else. It needs Home Assistant 2025.12 or newer.

```rust
# #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
use crabode_client::command::{GetConfig, SubscribeEvents};
use crabode_runtime::testing::FakeHa;
use serde_json::json;

let ha = FakeHa::new();
// In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
let client = ha.connect().await?;
println!("Home Assistant {}", client.ha_version());

// A typed command and its typed result.
let config = client.send(&GetConfig).await?;
assert_eq!(config.state.as_deref(), Some("RUNNING"));

// Any command can also be sent as JSON.
let fields = json!({"domain": "light", "service": "turn_on", "target": {"entity_id": "light.porch"}});
client.call("call_service", fields).await?;

// A subscription is a stream of events; dropping it unsubscribes.
let mut presses = client.subscribe_to(&SubscribeEvents::of("doorbell_pressed")).await?;
ha.fire_event("doorbell_pressed", json!({"button": "front"}));
match presses.next().await {
    Some(Ok(press)) => assert_eq!(press.data["button"], "front"),
    // This reader fell so far behind that events were dropped: say how many.
    Some(Err(lagged)) => eprintln!("{lagged}"),
    None => eprintln!("the connection ended"),
}

// Closes the connection and waits until it is done.
client.shutdown().await;
# Ok(())
# }
```

Most programs want [`crabode`](https://github.com/Jacob-Steentoft/crabode) instead: it re-exports this
crate as `crabode::client` and adds the runtime, which reconnects, keeps the states and runs your
automations. Use this crate on its own only for a program that needs nothing but the protocol.

This crate does not reconnect and keeps no state. A refusal carries Home Assistant's code, message and
translation ([`Refusal`]); [`CallError::delivery`] says whether a failed command may be sent again. A
program that runs as a Home Assistant app connects with [`Client::connect_to_supervisor`].

## Map

| Item | What it is |
|---|---|
| [`Client`] | A handle to one connection: `connect*`, [`call`] and [`send`], [`subscribe`] and [`subscribe_to`], [`shutdown`]. |
| [`ClientOptions`] | The heartbeat, the largest message and the size of the event queues. |
| [`Subscription`] | The events of one subscription, as JSON; [`command::TypedSubscription`] reads them as types. |
| [`command`] | A type for each command of the API, with its result or events, and the traits to add your own. |
| [`CallError`], [`Delivery`] | Why a command failed, and what is known of what Home Assistant did. |
| [`Refusal`], [`ErrorCode`], [`Translation`] | Home Assistant's `success: false`. |
| [`ConnectError`], [`CloseReason`] | Why connecting failed, and why a connection ended. |
| [`Lagged`] | The gap in a stream that fell behind; `skip_lagged` on a stream logs it and goes on. |

## Cargo features

| Feature | Default | What it does |
|---|---|---|
| `rustls` | off | `https://` and `wss://` URLs, through rustls with the `aws-lc-rs` crypto provider and the certificate authorities of the operating system. Without it the build has no TLS stack. |

## More

- Example: [`long_lived_token`](https://github.com/Jacob-Steentoft/crabode/blob/main/crates/crabode-client/examples/long_lived_token.rs)
  makes a long-lived access token from a short-lived one.
- How the client works and why: [docs/design.md](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/design.md);
  what it follows: [docs/compliance.md](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md).
- Changes: [CHANGELOG](https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md).

[`Client`]: https://docs.rs/crabode-client/latest/crabode_client/struct.Client.html
[`call`]: https://docs.rs/crabode-client/latest/crabode_client/struct.Client.html#method.call
[`send`]: https://docs.rs/crabode-client/latest/crabode_client/struct.Client.html#method.send
[`subscribe`]: https://docs.rs/crabode-client/latest/crabode_client/struct.Client.html#method.subscribe
[`subscribe_to`]: https://docs.rs/crabode-client/latest/crabode_client/struct.Client.html#method.subscribe_to
[`shutdown`]: https://docs.rs/crabode-client/latest/crabode_client/struct.Client.html#method.shutdown
[`Client::connect_to_supervisor`]: https://docs.rs/crabode-client/latest/crabode_client/struct.Client.html#method.connect_to_supervisor
[`CallError::delivery`]: https://docs.rs/crabode-client/latest/crabode_client/enum.CallError.html#method.delivery
[`ClientOptions`]: https://docs.rs/crabode-client/latest/crabode_client/struct.ClientOptions.html
[`Subscription`]: https://docs.rs/crabode-client/latest/crabode_client/struct.Subscription.html
[`command`]: https://docs.rs/crabode-client/latest/crabode_client/command/index.html
[`command::TypedSubscription`]: https://docs.rs/crabode-client/latest/crabode_client/command/struct.TypedSubscription.html
[`CallError`]: https://docs.rs/crabode-client/latest/crabode_client/enum.CallError.html
[`Delivery`]: https://docs.rs/crabode-client/latest/crabode_client/enum.Delivery.html
[`Refusal`]: https://docs.rs/crabode-client/latest/crabode_client/struct.Refusal.html
[`ErrorCode`]: https://docs.rs/crabode-client/latest/crabode_client/enum.ErrorCode.html
[`Translation`]: https://docs.rs/crabode-client/latest/crabode_client/struct.Translation.html
[`ConnectError`]: https://docs.rs/crabode-client/latest/crabode_client/enum.ConnectError.html
[`CloseReason`]: https://docs.rs/crabode-client/latest/crabode_client/enum.CloseReason.html
[`Lagged`]: https://docs.rs/crabode-client/latest/crabode_client/struct.Lagged.html
