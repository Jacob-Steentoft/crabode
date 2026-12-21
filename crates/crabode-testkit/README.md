# crabode-testkit

A test kit for automations written with [`crabode`](https://docs.rs/crabode/latest/crabode/): a
test reads like the story it tells. Given these entity states, when this happens or this long
passes, then exactly these service calls, and nothing else.

The automation under test runs through the real runtime, client and state cache; only Home
Assistant and the MQTT broker are fakes ([`FakeHa`] and [`FakeBroker`]), on Tokio's paused clock.
The kit adds what every test file would otherwise write again: starting and stopping the program,
one way to move time and let everything react, typed expectations on service calls, the log as
data, and failure messages that say what happened.

It comes with the `testing` feature of `crabode`, as `crabode::testkit`, so a project adds no other
crate for its tests. With `crabode`'s `mqtt` feature on, the kit's MQTT side is on too. The kit
switches on the Tokio features `macros` and `test-util` for your own tests, so
`#[tokio::test(start_paused = true)]` works without asking for the `test-util` feature yourself.
(`tokio` itself is still a dependency of the project that writes the test.)
[Getting started](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/getting-started.md)
shows a first test in a project of its own.

```toml
[dependencies]
crabode = "0.1"

[dev-dependencies]
crabode = { version = "0.1", features = ["testing"] }
```

## Writing your first test

The automation: the hall lights go on with motion, and off after two minutes without it.

```rust
use crabode::prelude::*;
use crabode::testkit::{Scenario, off, on};

const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
const HALL: Light = Light::new("light.hall");

async fn hall_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(MOTION.on()).await;
        ha.call(&ServiceCall::new("light", "turn_on").target(HALL)).await?;
        ha.wait_until(MOTION.off()).for_at_least(Duration::from_secs(120)).await;
        ha.call(&ServiceCall::new("light", "turn_off").target(HALL)).await?;
    }
}

// In a test file this is `#[tokio::test(start_paused = true)] async fn ...`.
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
// 1. Given: the entities, and the automation.
let run = Scenario::new()
    .state(MOTION, off())
    .state(HALL, off())
    .automation("hall_light", hall_light)
    .start()
    .await;

// 2. When: something happens. `set` changes an entity and lets everything react.
run.set(MOTION, on()).await;

// 3. Then: exactly this call, and nothing else that was not checked.
run.expect_call(&ServiceCall::new("light", "turn_on").target(HALL));

// 4. Time passes. `advance` is the only way time moves.
run.set(MOTION, off()).await;
run.expect_nothing_for(Duration::from_secs(119)).await;
run.advance(Duration::from_secs(2)).await;
run.expect_call(&ServiceCall::new("light", "turn_off").target(HALL));

// 5. And nothing else for an hour. `finish` stops the program and checks the end.
run.expect_nothing_for(Duration::from_secs(3600)).await;
run.finish().await;
# });
# }
```

In a real project the calls are typed: `ha.call(&HALL.turn_on().brightness_pct(50))` in the
automation, and `run.expect_call(&HALL.turn_on().brightness_pct(50))` in the test. The
expectation is built with the same generated builder, so a misspelled field or a renamed
entity is a compile error in the test too.

## Map

Every item is also at the root of the crate. The modules say how the parts fit; read them in this
order.

| Module | What it covers |
|---|---|
| [`scenario`] | [`Scenario`]: the home and the program before the start (states, devices that obey, services, the answers of calendars, to-do lists and weather forecasts, the store, dry run, MQTT), and the fakes behind it. |
| [`run`] | [`Run`]: the program while it runs; starting, stopping, restarting, and what [`finish`] is strict about. |
| [`time`] | The paused clock: [`advance`], the one [`settle`], and the timeline of what happened. |
| [`home`] | What a test does to the home: states, devices, the connection, restarts, triggers (the fake fires state, event and time triggers by itself; `webhook`, `mqtt_message` and `fire_trigger` for the rest), events, refused calls, templates. |
| [`expect`] | Typed expectations on calls, fired events, dry-run calls and log lines. |
| [`show`] | The typed words for what an entity shows: `on()`, `reading(21.5)`, `thermostat("heat")`, `playing()`, `water_heater(WaterHeaterMode::Eco)`, a status such as `AlarmControlPanelStatus::ArmedAway`, a `jiff` date or time for the date and time entities, a number for a counter, ... |
| [`log`] | The log as data, and [`capture_log`] for a test without a scenario. |
| [`mqtt`] | The program's own entities over MQTT, from the test's side (feature `mqtt`). |

## Cargo features

| Feature | Default | What it adds |
|---|---|---|
| `mqtt` | no | [`Scenario::with_mqtt`], [`Run::mqtt`] and the [`mqtt`] module: the program's own entities on a fake broker. Through `crabode`, its `mqtt` feature turns this on. |

## More

- [Getting started](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/getting-started.md),
  for a first test in a project of its own.
- The tests of the `crabode` crate, [`crates/crabode/tests`](https://github.com/Jacob-Steentoft/crabode/tree/main/crates/crabode/tests),
  and its [examples](https://github.com/Jacob-Steentoft/crabode/tree/main/crates/crabode/examples).
- [Moving an older test onto the kit](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/migrating-tests.md).
- The [CHANGELOG](https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md).

[`FakeHa`]: https://docs.rs/crabode/latest/crabode/testing/struct.FakeHa.html
[`FakeBroker`]: https://docs.rs/crabode/latest/crabode/mqtt/testing/struct.FakeBroker.html
[`Scenario`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html
[`Scenario::with_mqtt`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.with_mqtt
[`Run`]: https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html
[`Run::mqtt`]: https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.mqtt
[`capture_log`]: https://docs.rs/crabode/latest/crabode/testkit/log/fn.capture_log.html
[`scenario`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/index.html
[`run`]: https://docs.rs/crabode/latest/crabode/testkit/run/index.html
[`time`]: https://docs.rs/crabode/latest/crabode/testkit/time/index.html
[`home`]: https://docs.rs/crabode/latest/crabode/testkit/home/index.html
[`expect`]: https://docs.rs/crabode/latest/crabode/testkit/expect/index.html
[`show`]: https://docs.rs/crabode/latest/crabode/testkit/show/index.html
[`log`]: https://docs.rs/crabode/latest/crabode/testkit/log/index.html
[`mqtt`]: https://docs.rs/crabode/latest/crabode/testkit/mqtt/index.html
[`finish`]: https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.finish
[`advance`]: https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.advance
[`settle`]: https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.settle
