# ha-testkit

A test kit for automations written with `ha-runtime`. A test reads like the story it tells:
given these entity states, when this happens or this long passes, then exactly these service
calls, and nothing else.

The kit sits on top of `FakeHa` and `FakeBroker`. The automation under test runs through the
real runtime, client and state cache; nothing about it is mocked. What the kit adds is the part
every test file would otherwise write again: starting and stopping the program, one way to move
time and let everything react, typed expectations on service calls, the log as data, and
messages that say what happened.

Add it as a dev-dependency (`ha-testkit`; its feature `mqtt`, on by default, covers the
program's own MQTT entities). Tests run with `#[tokio::test(start_paused = true)]`.

## Writing your first test

The automation: the hall lights go on with motion, and off after two minutes without it.

```rust
use std::time::Duration;

use ha_runtime::entity::{BinarySensor, Light};
use ha_runtime::runtime::BoxError;
use ha_runtime::service::ServiceCall;
use ha_runtime::Ha;
use ha_testkit::{Scenario, off, on};

const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
const HALL: Light = Light::new("light.hall");

async fn hall_light(ha: Ha) -> Result<(), BoxError> {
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

## The rules that keep tests deterministic

1. **Only `advance` moves time.** The clock is Tokio's paused clock. Use no `sleep` in a
   test; `advance(d)` (or `expect_nothing_for(d)`) sleeps on the paused clock and then settles.
   The kit refuses to start on a clock that is not paused.
2. **One settle.** Every method that makes something happen (`set`, `advance`, `publish`,
   `lose_connection`, ...) ends by letting the fake Home Assistant, the fake broker and the
   automation react, in the order that works. A check that follows never races the automation.
   A test does not call the fakes' own `settle`. Each step costs one millisecond of virtual
   time, so times in messages read `+5.003s`; compare the times that `expect_call` returns
   when a test needs "30 s after the first call". Within one `advance`, timers go off in the
   order of their times and the automation reacts to each before the next one, so two timers
   a millisecond apart are seen in their order.
3. **Ordered delivery.** Calls are recorded in the order they arrive, with their time, and are
   checked in that order (or with `expect_calls_in_any_order`).
4. **`select!` needs `biased;`.** `tokio::select!` picks a ready branch at random, so an
   automation that uses it without `biased;` can behave differently from run to run and its
   test passes on some runs only. Write `tokio::select! { biased; ... }` and put the branch
   that must win first. The same goes for anything else in the automation that draws random
   numbers: the kit cannot seed what it does not control.
5. **No real sleeps, no real sockets** in tests of this kind. A test that needs a socket (a
   stand-in device) is a different kind of test and does not use the paused clock.
6. **A hang is a failure, with a report.** The kit arms a real-time watchdog (20 seconds; see
   `Scenario::real_time_limit`). An automation that loops without ever waiting cannot be
   interrupted on a paused clock; the watchdog ends the test process (exit code 101; the other
   tests of that binary report nothing) with a message that names the test and the automations
   and prints the last steps. Under a debugger, or for a scenario that is only slow, set
   `HA_TESTKIT_REAL_TIME_LIMIT` to a number of seconds or to `off`.
7. **One task thread.** The kit runs on Tokio's current-thread runtime (the default of
   `#[tokio::test]`; the paused clock needs it). The log is captured on the test's thread
   only: a line logged from `spawn_blocking` or from a thread of its own is not seen, and so
   not counted by `finish`. A test that installs its own `tracing` subscriber with
   `set_default` sees nothing while a `Run` is alive (the kit's capture is the inner one);
   tests of either kind can live in one test binary.

## What `finish` checks (strict mode)

`finish().await` stops the program and fails the test for anything that happened and that the
test did not mention:

- a service call that no `expect_call` / `expect_calls` / `expect_next_call` took;
- a dry-run call that no `expect_dry_call` took;
- a WARN or ERROR log line that no `expect_log` took (an automation that panics or fails
  logs an ERROR, so it shows up here with its message);
- an MQTT message the program published that is **not retained** and that no
  `Mqtt::expect_published` took. Retained messages are state (discovery, what an entity shows,
  availability): read them with `Mqtt::retained` when the test cares. Nothing makes a test list
  the discovery payloads.

It also fails if the program does not stop cleanly. A `Run` that is dropped without `finish`
fails the test with a clear message (unless the test is failing already): a silent pass would
mean nothing was checked at the end.

To relax it, per test: `Scenario::lenient()` turns the end check off for that scenario.
Warnings the kit causes on purpose (the runtime's "generation ended" when the test drops the
connection with `lose_connection`) are claimed for the test and never need mentioning; the
same warning at another time still does.

Calls are compared as they were sent: the service, the entities as a set (order and repeats do
not matter), areas, devices, floors and labels as sets too, and the data exactly, except that
`1` and `1.0` are the same number. A data key that is missing is not the same as one that is
`null`. Calls are checked as a whole: `expect_call(&a)` means "the unchecked calls are exactly `a`"; two
calls in a row are `expect_calls([call(&a), call(&b)])`, or `expect_next_call(&a)` followed by
`expect_next_call(&b)` when later calls should stay unchecked.

```rust
# use ha_runtime::{Ha, runtime::BoxError};
# use ha_runtime::entity::Light;
# use ha_runtime::service::ServiceCall;
# use ha_testkit::{Scenario, call};
# const HALL: Light = Light::new("light.hall");
# const KITCHEN: Light = Light::new("light.kitchen");
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
let run = Scenario::new()
    .automation("both", |ha: Ha| async move {
        ha.call(&ServiceCall::new("light", "turn_on").target(HALL)).await?;
        ha.call(&ServiceCall::new("light", "turn_on").target(KITCHEN)).await?;
        Ok::<(), BoxError>(())
    })
    .start()
    .await;
let turn_on = |lamp: Light| ServiceCall::new("light", "turn_on").target(lamp);
run.expect_next_call(&turn_on(HALL));      // the kitchen call stays unchecked
run.expect_call(&turn_on(KITCHEN));        // exactly this one is left
run.finish().await;
# });
# }
```

## One example per feature

**Entity states** are typed: `on()` and `off()` fit lights, switches, binary sensors and the
other on/off domains (the marker trait `Toggles`), a number fits a `Sensor<f64>`,
`thermostat("heat").current(20.6).target(21.0)` fits a climate entity, `unavailable()` and
`unknown()` fit everything, and `raw_state("x").attr(..)` is the way out for anything else.
`Scenario::state(..)` sets them at the start (`states([A, B], off())` for several),
`Run::set(..)` later (`set_together` for one
frame with several), `Run::state(..)` and `Run::attribute(..)` read what the fake home shows.

**Devices that obey.** With `devices_obey()` lights, switches, fans and input booleans do what
they are told and a thermostat shows the temperature it was given; an unavailable entity does
not. `stop_obeying(entity)` and `obey_again(entity)` play a lamp that is reachable but deaf.
What is the home's own (a group of lamps that follows its members) goes in `home_reacts(..)`.

```rust
# use std::time::Duration;
# use ha_runtime::{Ha, runtime::BoxError, entity::Light, service::ServiceCall};
# use ha_testkit::{Scenario, off};
# const HALL: Light = Light::new("light.hall");
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
let run = Scenario::new()
    .state(HALL, off())
    .devices_obey()
    .automation("one_call", |ha: Ha| async move {
        ha.call(&ServiceCall::new("light", "turn_on").target(HALL)).await?;
        Ok::<(), BoxError>(())
    })
    .start()
    .await;
run.expect_call(&ServiceCall::new("light", "turn_on").target(HALL));
assert_eq!(run.state(HALL), "on");
run.finish().await;
# });
# }
```

**Time of day.** `Scenario::starting_at(date(2026, 3, 28).at(18, 0, 0, 0), "Europe/Berlin")`
sets the clock of the home; `advance` moves it.

**Connection, restarts.** `lose_connection()` breaks the connection and returns when the
program is back. `restart_home_assistant([entities])`, `home_assistant_running()` and
`integration_loaded(entity)` play a restart in steps (the entities are shown as unavailable
until their integration loads). `restart_program()` stops the program cleanly and starts it
again against the same Home Assistant, store and broker.

```rust
# use std::time::Duration;
# use ha_runtime::{Ha, runtime::BoxError, entity::BinarySensor};
# use ha_testkit::{Scenario, off, unavailable};
# const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
let run = Scenario::new()
    .state(MOTION, off())
    .automation("watcher", |ha: Ha| async move {
        ha.wait_until(MOTION.on()).await;
        Ok::<(), BoxError>(())
    })
    .start()
    .await;
run.restart_home_assistant([MOTION]).await;   // the connection ends, MOTION is only restored
run.advance(Duration::from_secs(60)).await;
run.home_assistant_running().await;
run.integration_loaded(MOTION).await;         // it shows its real state again
run.lose_connection().await;
run.finish().await;
# });
# }
```

**The store.** `Scenario::remembers("name", "key", &value)` puts something in an
automation's store before it starts; `Run::remembered::<T>("name", "key")` reads it back.

**The log.** `expect_log(Level::WARN, "text")` takes one matching line (a second identical
line stays unchecked: that is how "said once" is written). `log_lines()` and `log_count(..)`
read without taking. Lines are structured: `line.field("room")`.

**Dry run.** With `Scenario::dry_run()` the automation logs what it would call;
`expect_dry_call(&call)` checks it, and `expect_no_calls()` that nothing was sent.

**The timeline.** `run.timeline()` is the list of steps so far (what the test did, the calls,
the warnings, with times); `run.timeline_text()` is the same as text, for printing or for a
snapshot test. A failure message prints its tail.

```rust
# use ha_testkit::Scenario;
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
let run = Scenario::new().start().await;
run.advance(std::time::Duration::from_secs(90)).await;
assert!(run.timeline_text().contains("advance 1m30s"));
run.finish().await;
# });
# }
```

**MQTT** (feature `mqtt`). `Scenario::with_mqtt("node")` adds a fake broker and gives the
program its own entities on it. `run.mqtt()` is the test's side of it: `publish(topic,
payload)` (a command from Home Assistant), `publish_retained(topic, payload)` (a status that
another program leaves), `retained(topic)` and `retained_json(topic)` (what
an entity shows, its discovery config), `expect_published(topic, payload)`,
`expect_no_publish()`, `expect_no_publish_under(prefix)`, `discard_published()` and
`restart_broker(Retained::Keep | Retained::Forget)`. See the documentation of `Mqtt`.

## Reaching the fakes

The kit does not hide `FakeHa` and `FakeBroker`: `run.fake_home_assistant()` and
`run.mqtt().fake_broker()` return them for anything the kit does not cover (a refused service
call, a scripted answer, `fire_trigger`), and so do `Scenario::fake_home_assistant()` and
`Scenario::fake_broker()` before the start (a broker that refuses connections, a message left
retained by another program). Calls that go through the fakes' own recording (`take_calls`,
`expect_call` of `FakeHa`) bypass the kit's bookkeeping, so do not mix the two for the same
thing; what a test does through a fake directly does not settle by itself (`run.settle()`).
`Scenario::home_reacts(..)` is the supported way to script how the fake home answers a call:
the fakes' own `on_call` would replace the kit's handler.

## Stability

The kit is new and is changed by what its first users need. The scenario verbs, the
`expect_*` checks and `finish` are the core; `timeline`, `Step`, `home_reacts` and the
`Show` types may still change shape.

## Migrating an old test

| In an old test | With the kit |
|---|---|
| `within(DAY, async { .. }).await` | gone: `start()` arms the watchdog |
| `let fake = FakeHa::new(); fake.set_state(E, "on", json!({}))` | `Scenario::new().state(E, on())` |
| `fake.on_call(..)` that makes lamps follow commands | `.devices_obey()` (own rules: `.home_reacts(..)`) |
| `start(&fake, NAME, run, false).await` | `.automation(NAME, run).start().await` |
| `running.shut_down().await` | `run.finish().await` |
| `tokio::time::sleep(d).await; fake.settle().await;` | `run.advance(d).await` |
| `fake.update_state(E, "off"); fake.settle().await;` | `run.set(E, off()).await` |
| `fake.batch(\|h\| ..); fake.settle().await;` | `run.set_together(\|h\| ..).await` |
| `assert_eq!(names(&fake.take_calls()), ["light.turn_on"]); assert_eq!(calls[0].target, json!(..))` | `run.expect_call(&LAMP.turn_on())` |
| `assert!(fake.calls().is_empty())` | `run.expect_no_calls()` |
| a `Log` / `capture()` helper and `log.count(&["text"])` | `run.expect_log(Level::WARN, "text")` |
| `fake.restart(); fake.mark_restored(E); ...` | `run.restart_home_assistant([E])`, `home_assistant_running()`, `integration_loaded(E)` |
| `fake.drop_connection(); sleep; settle` | `run.lose_connection().await` |
| `broker.publish(Publish::text(t, p)); broker.settle(); fake.settle()` | `run.mqtt().publish(t, p).await` |
| `broker.retained(t)` and a UTF-8 conversion | `run.mqtt().retained(t)` |

Old and new tests can live in one file; the fakes are the same. Move a test when you touch it,
and expect `finish` to point out the calls and warnings the old test never mentioned: that is
the strict mode doing its job (use `lenient()` for a test that is about something else).

## What a failure says

Every failure says what was expected, what happened, and the steps so far:

```text
the calls are not what the scenario expected (+23.012s into the scenario)
  expected: no call
  happened (calls not yet checked):
    1. climate.set_temperature  climate.studio  {"temperature":24}   (at +20.001s)
  0 call(s) expected, but 1 arrived: the extra ones were not expected
the scenario so far:
        +0s  start: studio_heating
    +0.001s  mqtt publish studio-automations/studio_target/set = 22
    +0.001s  call  climate.set_temperature  climate.studio  {"temperature":22}
   +13.006s  mqtt publish studio-automations/studio_target/set = 24
   +20.001s  call  climate.set_temperature  climate.studio  {"temperature":24}
```

If an automation panicked, failed or returned, a `note:` line says so, with its message.
