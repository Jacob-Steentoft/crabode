# crabode-runtime

The runtime for Home Assistant automations written as async tasks: a local copy of all states, typed
entity handles, conditions and waits ("off for at least two minutes"), service calls with a dry-run mode
and a rate limit, the wall clock in Home Assistant's time zone, a small persistent store, and a
supervisor that restarts an automation that fails and starts them all again when Home Assistant
reconnects.

Most programs want [`crabode`](https://github.com/Jacob-Steentoft/crabode) instead: it re-exports this crate under
the same module names, adds a `prelude`, and is the crate that the generated code names. Depend on this
crate directly only to keep the dependency to the runtime alone, and then generate with
`--runtime-crate ::crabode_runtime`.

```rust
# #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
use crabode::entity::{BinarySensor, Light};
use crabode::service::ServiceCall;
use crabode::testing::FakeHa;
use serde_json::json;

const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
const PORCH: Light = Light::new("light.porch");

// A fake Home Assistant, on which the porch has motion.
let fake = FakeHa::new();
fake.set_state(PORCH_MOTION, "on", json!({}));

// An automation is an async function of `Ha`. In a program it is given to
// `Runtime::builder().automation("porch", ...)`, and `.run().await` connects to Home Assistant.
fake.run_automation(|ha| async move {
    // A condition is a level: this returns at once when there is motion already.
    ha.wait_until(PORCH_MOTION.on()).await;
    ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await
})
.await
.expect("the fake accepts the call");
assert_eq!(fake.take_calls()[0].service, "turn_on");
# }
```

## Where to start

| Module | What it is for |
|---|---|
| [`runtime`](https://docs.rs/crabode-runtime/latest/crabode_runtime/runtime/) | [`Runtime`](https://docs.rs/crabode-runtime/latest/crabode_runtime/runtime/struct.Runtime.html) and its [builder](https://docs.rs/crabode-runtime/latest/crabode_runtime/runtime/struct.RuntimeBuilder.html): the connection ([`connect_to`](https://docs.rs/crabode-runtime/latest/crabode_runtime/runtime/struct.RuntimeBuilder.html#method.connect_to), [`connect_to_supervisor`](https://docs.rs/crabode-runtime/latest/crabode_runtime/runtime/struct.RuntimeBuilder.html#method.connect_to_supervisor), [`connect_from_env`](https://docs.rs/crabode-runtime/latest/crabode_runtime/runtime/struct.RuntimeBuilder.html#method.connect_from_env)), the automations, dry-run, the store, MQTT |
| [`ha`](https://docs.rs/crabode-runtime/latest/crabode_runtime/ha/) | [`Ha`](https://docs.rs/crabode-runtime/latest/crabode_runtime/ha/struct.Ha.html), what an automation is given: states, waits, calls, time, tasks |
| [`entity`](https://docs.rs/crabode-runtime/latest/crabode_runtime/entity/), [`state`](https://docs.rs/crabode-runtime/latest/crabode_runtime/state/), [`condition`](https://docs.rs/crabode-runtime/latest/crabode_runtime/condition/), [`wait`](https://docs.rs/crabode-runtime/latest/crabode_runtime/wait/) | Typed handles, readings, conditions and the waits for them |
| [`service`](https://docs.rs/crabode-runtime/latest/crabode_runtime/service/), [`call`](https://docs.rs/crabode-runtime/latest/crabode_runtime/call/), [`limit`](https://docs.rs/crabode-runtime/latest/crabode_runtime/limit/) | Service calls as data, sending them, dry-run mode and the call limit |
| [`clock`](https://docs.rs/crabode-runtime/latest/crabode_runtime/clock/), [`sun`](https://docs.rs/crabode-runtime/latest/crabode_runtime/sun/), [`cooldown`](https://docs.rs/crabode-runtime/latest/crabode_runtime/cooldown/), [`store`](https://docs.rs/crabode-runtime/latest/crabode_runtime/store/) | Time in Home Assistant's zone, sunrise and sunset, cooldowns, the persistent store |
| [`trigger`](https://docs.rs/crabode-runtime/latest/crabode_runtime/trigger/), [`live`](https://docs.rs/crabode-runtime/latest/crabode_runtime/live/), [`cache`](https://docs.rs/crabode-runtime/latest/crabode_runtime/cache/) | Home Assistant's own triggers, the live state cache and its watches |
| [`env`](https://docs.rs/crabode-runtime/latest/crabode_runtime/env/) | Where Home Assistant is, from the environment |
| `testing` | `FakeHa`, for tests on Tokio's paused clock (feature `testing`) |

The whole list of modules is below.

## Cargo features

None is on by default.

| Feature | Adds |
|---|---|
| `mqtt` | [`Ha::mqtt`](https://docs.rs/crabode-runtime/latest/crabode_runtime/ha/struct.Ha.html#method.mqtt), [`Ha::mqtt_opt`](https://docs.rs/crabode-runtime/latest/crabode_runtime/ha/struct.Ha.html#method.mqtt_opt) and [`RuntimeBuilder::mqtt`](https://docs.rs/crabode-runtime/latest/crabode_runtime/runtime/struct.RuntimeBuilder.html#method.mqtt) with the other `mqtt_*` methods: the program's own entities over MQTT discovery (depends on `crabode-mqtt`) |
| `testing` | [`testing::FakeHa`](https://docs.rs/crabode-runtime/latest/crabode_runtime/testing/struct.FakeHa.html), a fake Home Assistant for tests, and the test helpers [`within`](https://docs.rs/crabode-runtime/latest/crabode_runtime/testing/fn.within.html) and [`real_time_limit`](https://docs.rs/crabode-runtime/latest/crabode_runtime/testing/fn.real_time_limit.html) |

## More

- The behaviour of each part against Home Assistant's documentation: [`docs/compliance.md`](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md).
- How the parts fit together: [`docs/design.md`](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/design.md).
- What changed between versions: [`CHANGELOG.md`](https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md).
- Programs that use it, each with a test: the [examples of `crabode`](https://github.com/Jacob-Steentoft/crabode/tree/main/crates/crabode/examples) (a motion light, a morning routine, a select the program owns, the connection setup), and [`docs/getting-started.md`](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/getting-started.md).
