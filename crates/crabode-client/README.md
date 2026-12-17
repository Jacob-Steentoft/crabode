# crabode-client

The Home Assistant WebSocket API client: connect, authenticate, send commands, subscribe.

Most programs want [`crabode`](https://github.com/Jacob-Steentoft/crabode) instead: it re-exports this
crate as `crabode::client` and adds the runtime, which reconnects, keeps the states and runs your
automations. Use this crate on its own only for a program that needs nothing but the protocol.

This crate is the protocol and nothing else. It does not reconnect, keeps no state, and
knows no command: commands and their results are JSON.

```no_run
use crabode_client::Client;
use serde_json::json;

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let client = Client::connect("http://homeassistant.local:8123", "long-lived token").await?;
println!("Home Assistant {}", client.ha_version());

// A command and its result.
let fields = json!({
    "domain": "light",
    "service": "turn_on",
    "target": {"entity_id": "light.porch"},
});
client.call("call_service", fields).await?;

// A subscription is a stream of event payloads; dropping it unsubscribes.
let mut changes = client
    .subscribe("subscribe_events", json!({"event_type": "state_changed"}))
    .await?;
while let Some(event) = changes.next().await {
    println!("{event}");
}

// The stream ended, so the connection did.
println!("closed: {}", client.closed().await);
# Ok(())
# }
```
