# crabode-testkit

A test kit for automations written with `crabode`. A test reads like the story it tells:
given these entity states, when this happens or this long passes, then exactly these service
calls, and nothing else.

The kit sits on top of `FakeHa` and `FakeBroker`. The automation under test runs through the
real runtime, client and state cache; nothing about it is mocked. What the kit adds is the part
every test file would otherwise write again: starting and stopping the program, one way to move
time and let everything react, typed expectations on service calls, the log as data, and
messages that say what happened.

Add it as a dev-dependency (`crabode-testkit`; its feature `mqtt`, on by default, covers the
program's own MQTT entities), with tokio's feature `test-util` (`tokio = { version = "1", features = ["test-util"] }`
in `[dev-dependencies]`). Tests run with `#[tokio::test(start_paused = true)]`. [Getting started](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/getting-started.md)
shows a first test in a project of its own.

## Writing your first test

The automation: the hall lights go on with motion, and off after two minutes without it.

```rust
use crabode::prelude::*;
use crabode_testkit::{Scenario, off, on};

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
   `CRABODE_TESTKIT_REAL_TIME_LIMIT` to a number of seconds or to `off`.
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
- a refusal (`refuse_next_call`) that no call used;
- an event the program fired (`Ha::fire_event`, or a script it ran) that no
  `expect_fired_event` / `take_next_fired_event` took;
- a WARN or ERROR log line that no `expect_log`, `expect_warning` or `take_warnings` took (an automation that panics or fails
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
# use crabode::{Ha, runtime::BoxError};
# use crabode::entity::Light;
# use crabode::service::ServiceCall;
# use crabode_testkit::{Scenario, call};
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
# use crabode::{Ha, runtime::BoxError, entity::Light, service::ServiceCall};
# use crabode_testkit::{Scenario, off};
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
# use crabode::{Ha, runtime::BoxError, entity::BinarySensor};
# use crabode_testkit::{Scenario, off, unavailable};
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
# use crabode_testkit::Scenario;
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
`expect_no_publish()`, `expect_no_publish_under(prefix)`, `discard_published()`,
`restart_home_assistant()`, `take_published_json(topic)` and
`restart_broker(Retained::Keep | Retained::Forget)`. See the documentation of `Mqtt`.

Home Assistant itself restarts with `restart_home_assistant()`: its MQTT integration says
`offline` and then `online` on `homeassistant/status`, and a program that owns entities has to
publish its discovery configs and states again. `take_published_json(topic)` takes the config
it published (retained or not) as JSON:

```
# use crabode_runtime::{Ha, runtime::BoxError};
# use crabode_testkit::Scenario;
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
let run = Scenario::new()
    .with_mqtt("hall-automations")
    .automation("hall_mode", |ha: Ha| async move {
        let select = ha.mqtt()?.select("hall_mode", ["Auto", "Off"]).declare().await?;
        select.set("Auto").await?;
        Ok::<(), BoxError>(())
    })
    .start()
    .await;
run.mqtt().discard_published();

run.mqtt().restart_home_assistant().await;

let config = run.mqtt().take_published_json("homeassistant/select/hall_mode/config");
assert_eq!(config["options"][1], "Off");
run.mqtt().expect_published("hall-automations/hall_mode/state", "Auto");
run.finish().await;
# });
```

## More verbs (second round)

These came from porting real tests, which had to reach around the kit to the fakes. They
follow the same rules: a verb on `Scenario` or `Run`, everything settles by itself, and a
failure says what was expected and what happened, at the line of the test. The examples use a
made-up home with a porch, a hall and a "Living room TV".

**Firing a trigger or an event.** `run.fire_trigger(config, trigger).await` plays Home
Assistant firing a trigger at the automations that subscribed to `config` with `ha.triggers`
(`fire_trigger_at_all(trigger)` for any subscriber), and `run.fire_event("type", data).await`
an event for `subscribe_events`. Both settle. A trigger that reaches nobody fails the test and
lists what is subscribed (a test that fires at nothing checks nothing); an event nobody listens
to does not, because an event is a broadcast. Use `Scenario::waiting_for_triggers(n)` so that
the automations have subscribed before the test starts, and wait for the reconnect
(`restore_connection`) before firing again after a break: the old subscriptions end with the
connection.

```rust
# use crabode::{Ha, runtime::BoxError, entity::{Light, MediaPlayer}, service::ServiceCall};
# use crabode_testkit::{Scenario, standby};
use serde_json::json;
# const TV: MediaPlayer = MediaPlayer::new("media_player.living_room_tv");
# const LAMP: Light = Light::new("light.living_room_lamp");
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
let tv_turned_on = json!({"trigger": "device", "entity_id": "media_player.living_room_tv"});
let config = tv_turned_on.clone();
let run = Scenario::new()
    .state(TV, standby())
    .automation("tv_wakes_the_lamp", move |ha: Ha| {
        let config = config.clone();
        async move {
            ha.triggers(config).await?.next().await?;
            ha.call(&ServiceCall::new("light", "turn_on").target(LAMP)).await?;
            Ok::<(), BoxError>(())
        }
    })
    .waiting_for_triggers(1)
    .start()
    .await;
run.fire_trigger(tv_turned_on, json!({"platform": "device", "description": "turn on"})).await;
run.expect_call(&ServiceCall::new("light", "turn_on").target(LAMP));
run.fire_event("porch_doorbell", json!({"times": 2})).await;   // nobody listens: fine
run.finish().await;
# });
# }
```

**Refusing a call.** `run.refuse_next_call()` makes Home Assistant answer the next service
call, whichever it is, with an error (`home_assistant_error`); `refuse_next_call_with(code,
message)` picks the code and message; `refuse_next_service("light.turn_on")` and
`refuse_next_service_with(service, code, message)` refuse the next call of that service and let
others pass. Each refusal is used once, in the order made. The refused call **still counts as
a call**: the test must `expect_call` it, and nothing in the home changes because of it (a
light stays off even with `devices_obey`). A refusal that no call ever used is reported by
`finish` (not in a lenient scenario). The timeline shows `refused  light.turn_on  (code)`.

```rust
# use crabode::{Ha, runtime::BoxError, entity::{BinarySensor, Light}, service::ServiceCall};
# use crabode_testkit::{Scenario, off, on};
# const MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
# const PORCH: Light = Light::new("light.porch");
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
let run = Scenario::new()
    .state(MOTION, off())
    .state(PORCH, off())
    .devices_obey()
    .automation("porch", |ha: Ha| async move {
        ha.wait_until(MOTION.on()).await;
        if let Err(error) = ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await {
            tracing::warn!(%error, "the porch light did not turn on");
        }
        Ok::<(), BoxError>(())
    })
    .start()
    .await;
run.refuse_next_service_with("light.turn_on", "home_assistant_error", "the lamp is unplugged");
run.set(MOTION, on()).await;
run.expect_call(&ServiceCall::new("light", "turn_on").target(PORCH));  // it arrived, and failed
assert_eq!(run.state(PORCH), "off");
run.expect_warning("the lamp is unplugged");
run.finish().await;
# });
# }
```

**A connection that stays broken.** `lose_connection()` breaks the connection and waits for the
program to come back. For "Home Assistant is away for an hour" use the two halves:
`break_connection().await` drops it and refuses new connections, the test lets time pass with
`advance` (the program backs off and fails again and again, as it does for real), and
`restore_connection().await` accepts connections again and waits for the fresh start (the
automations started again, the trigger subscriptions made again). The runtime's own warnings
about the outage ("generation ended", "could not connect") are taken for the test, like those of
`lose_connection`; `finish` also works while the connection is still broken. What changed in
Home Assistant meanwhile (`run.set(..)` still works) is seen as the state of the world after
the restore, not as changes.

```rust
# use std::time::Duration;
# use crabode::{Ha, runtime::BoxError, entity::BinarySensor};
# use crabode_testkit::{Scenario, off};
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
run.break_connection().await;
run.advance(Duration::from_secs(3600)).await;   // away for an hour
run.restore_connection().await;                 // back; the automation has started again
run.expect_no_warnings();
run.finish().await;
# });
# }
```

**A media player and a timestamp sensor.** Next to `on()`, `reading(..)` and `thermostat(..)`:
`playing()`, `paused()`, `idle()`, `standby()` and `buffering()` fit a `MediaPlayer`
(`Media::on()` and `Media::off()` for the plain states), each with optional `.source("HDMI 1")`,
`.volume(0.35)`, `.muted(false)`, `.title("..")` and `.attr(key, value)`. `timestamp(at)` fits a
`Sensor<Timestamp>`: it takes a `jiff` `Timestamp` (written in UTC) or a zoned time (written with
its own offset), as an ISO 8601 text with offset like Home Assistant, and sets the device class
`timestamp`; `unknown()` and `unavailable()` fit as always.

```rust
# use crabode::Timestamp;
# use crabode::entity::{MediaPlayer, Sensor};
# use crabode::jiff::civil::date;
# use crabode_testkit::{Scenario, paused, playing, timestamp, unknown};
# const TV: MediaPlayer = MediaPlayer::new("media_player.living_room_tv");
# const WASHER_DONE: Sensor<Timestamp> = Sensor::new("sensor.washer_finish");
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
let done = date(2026, 3, 28).at(19, 30, 0, 0).in_tz("Europe/Berlin").unwrap();
let run = Scenario::new()
    .state(TV, playing().source("HDMI 1").volume(0.35))
    .state(WASHER_DONE, timestamp(&done))
    .start()
    .await;
run.set(TV, paused()).await;
run.set(WASHER_DONE, unknown()).await;
assert_eq!(run.state(TV), "paused");
run.finish().await;
# });
# }
```

**Many states in one step.** `Scenario::states_from(iter)` (at the start) and
`run.set_all(iter).await` (later) take `(entity, state)` pairs; inside `set_together` there is
`changes.set_all(iter)` next to `changes.set(..)`, which is how entities of different types are
changed in one step. The entities of one `set_all` are of one type and are shown with one kind of
state; `lamps.map(|lamp| (lamp, off()))` is the usual form. **When order and atomicity matter:**
everything in one `set_all` or `set_together` reaches the automation as **one update**, applied
in the order given. An automation waiting for "the hall is off" can then rely on the kitchen
lamp, set in the same step, being off too; with one `run.set(..)` per lamp it would see the
step in between. An entity listed twice ends with its last state, and one that goes on and off
again in the same step is a pulse the automation never sees as on. At the start of a scenario
the whole home is one snapshot, so the order does not matter there.

```rust
# use crabode::entity::Light;
# use crabode_testkit::{Scenario, off, on};
# const HALL: Light = Light::new("light.hall");
# const KITCHEN: Light = Light::new("light.kitchen");
# const PORCH: Light = Light::new("light.porch");
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
let lamps = [HALL, KITCHEN, PORCH];
let run = Scenario::new().states_from(lamps.map(|lamp| (lamp, on()))).start().await;
run.set_all(lamps.map(|lamp| (lamp, off()))).await;   // one update, all three
assert_eq!(run.state(PORCH), "off");
run.finish().await;
# });
# }
```

**Warnings in the middle of a test.** `finish` checks the WARN and ERROR lines at the end;
`run.expect_no_warnings()` is the same check at any point ("so far, nothing went wrong"); it
takes nothing. `run.expect_warning("text")` takes one WARN line that contains the text (the
same as `expect_log(Level::WARN, ..)`), and `run.take_warnings()` takes all the WARN and ERROR
lines not yet taken and returns them. `finish` then only complains about what was not taken.

```rust
# use std::time::Duration;
# use crabode::{Ha, runtime::BoxError};
# use crabode_testkit::Scenario;
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
let run = Scenario::new()
    .automation("slow_lamp", |ha: Ha| async move {
        ha.sleep(Duration::from_secs(60)).await;
        tracing::warn!("the lamp is slow");
        Ok::<(), BoxError>(())
    })
    .start()
    .await;
run.advance(Duration::from_secs(59)).await;
run.expect_no_warnings();
run.advance(Duration::from_secs(2)).await;
run.expect_warning("the lamp is slow");
run.expect_no_warnings();
run.finish().await;
# });
# }
```

**An automation that falls behind.** Every stream holds a limited number of items for its
reader (4096); past that the reader gets a `Lagged` with the number it missed.
`Scenario::queue_limit(n)` makes the limit small, so a test can show what the automation does
then.

```rust
# use std::num::NonZeroUsize;
# use std::time::Duration;
# use crabode::{Ha, runtime::BoxError};
# use crabode_testkit::Scenario;
# use serde_json::json;
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
let run = Scenario::new()
    .queue_limit(NonZeroUsize::new(2).unwrap())
    .automation("doorbell", |ha: Ha| async move {
        let mut rings = ha
            .client()
            .subscribe("subscribe_events", json!({"event_type": "doorbell"}))
            .await?;
        ha.sleep(Duration::from_secs(60)).await;
        while let Some(ring) = rings.next().await {
            if let Err(lagged) = ring {
                tracing::warn!(missed = lagged.missed, "rings missed");
            }
        }
        Ok::<(), BoxError>(())
    })
    .start()
    .await;
for _ in 0..5 {
    run.fire_event("doorbell", json!({})).await;
}
run.advance(Duration::from_secs(60)).await;
run.expect_warning("rings missed");
run.finish().await;
# });
# }
```

**Events and templates.** An event the program fires is checked like a call:
`run.expect_fired_event("type", data)` takes the oldest one not yet checked,
`take_next_fired_event()` hands it over whole, and `expect_no_fired_events()` says there are
none. In dry-run mode nothing is fired. What a template renders to is the test's to say:
`Scenario::renders(template, result)` before the start, `run.render_template_as(template,
result)` and `run.fail_template(template, error)` during the run (the fake renders plain text as
it is, and any other template it was not told about fails). `Scenario::not_admin()` makes the
token a non-administrator's, which Home Assistant does not let fire events.

```rust
# use crabode::{Ha, runtime::BoxError, entity::BinarySensor};
# use crabode_testkit::{Scenario, off, on};
# use serde_json::json;
# const GATE_BUTTON: BinarySensor = BinarySensor::new("binary_sensor.gate_button");
# fn main() {
# tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
const GREETING: &str = "{{ states('input_text.gate_greeting') }}";
let run = Scenario::new()
    .state(GATE_BUTTON, off())
    .renders(GREETING, json!("Welcome"))
    .automation("gate", |ha: Ha| async move {
        ha.wait_until(GATE_BUTTON.on()).await;
        let greeting = ha.render_template(GREETING).await?;
        ha.fire_event("gate_greeted", json!({"greeting": greeting})).await?;
        Ok::<(), BoxError>(())
    })
    .start()
    .await;
run.set(GATE_BUTTON, on()).await;
run.expect_fired_event("gate_greeted", json!({"greeting": "Welcome"}));
run.finish().await;
# });
# }
```

## Reaching the fakes

The kit does not hide `FakeHa` and `FakeBroker`: `run.fake_home_assistant()` and
`run.mqtt().fake_broker()` return them for anything the kit does not cover (a scripted response, a command that is
refused), and so do `Scenario::fake_home_assistant()` and
`Scenario::fake_broker()` before the start (a broker that refuses connections, a message left
retained by another program). Calls that go through the fakes' own recording (`take_calls`,
`expect_call` of `FakeHa`) bypass the kit's bookkeeping, so do not mix the two for the same
thing; what a test does through a fake directly does not settle by itself (`run.settle()`).
`Scenario::home_reacts(..)` is the supported way to script how the fake home answers a call:
the fakes' own `on_call` would replace the kit's handler. `FakeHa` answers the typed
commands of `crabode_client::command` as Home Assistant does; `add_service` gives it services
for `get_services`, `refuse_unknown_services` (or `Scenario::only_services`) makes it refuse a
call of any other as Home Assistant does (by default every service is accepted), and
`place_in_area` gives the target commands areas to expand.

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
| `fake.drop_connection(); sleep; settle` | `run.lose_connection().await` (stay away: `break_connection()` and `restore_connection()`) |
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
