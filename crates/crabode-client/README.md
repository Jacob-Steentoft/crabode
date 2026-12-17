# crabode-client

The Home Assistant WebSocket API client: connect, authenticate, send commands, subscribe.

Most programs want [`crabode`](https://github.com/Jacob-Steentoft/crabode) instead: it re-exports this
crate as `crabode::client` and adds the runtime, which reconnects, keeps the states and runs your
automations. Use this crate on its own only for a program that needs nothing but the protocol.

This crate is the protocol and nothing else. It does not reconnect and keeps no state. Each
command of the WebSocket API has a type in `command` (sent with `send` and `subscribe_to`);
any command can also be sent as JSON (`call` and `subscribe`). A refusal carries Home
Assistant's code, message and translation (`Refusal`). A program that runs as a Home
Assistant app connects with `Client::connect_to_supervisor()`.

```no_run
use crabode_client::Client;
use serde_json::json;

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let client = Client::connect("http://homeassistant.local:8123", "long-lived token").await?;
println!("Home Assistant {}", client.ha_version());

// A typed command and its result.
let config = client.send(&crabode_client::command::GetConfig).await?;
println!("{:?}", config.location_name);

// A command as JSON.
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
    match event {
        Ok(event) => println!("{event}"),
        // This reader fell so far behind that events were dropped: say how many.
        Err(lagged) => println!("{lagged}"),
    }
}

// The stream ended, so the connection did.
println!("closed: {}", client.closed().await);
# Ok(())
# }
```
