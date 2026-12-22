# Testing

By the end of this page you can test an automation without a Home Assistant: you set up a home, start your program, make things happen, and say exactly which service calls, events and log lines you expect. You also know how to test restarts, lost connections, triggers and dry run, and how to move an older test onto the kit.

A test of an automation has three parts, the same three as a story:

1. **Given** a home: these entities show these states.
2. **When** something happens: a sensor changes, or some time passes.
3. **Then** the program did exactly this, and nothing else.

The test kit is built for that shape. It comes with the `testing` feature of `crabode`, as `crabode::testkit`, so a project adds no other crate for its tests:

```toml
[dependencies]
crabode = "0.2"

[dev-dependencies]
crabode = { version = "0.2", features = ["testing"] }
```

The program under test is not a copy of your automation. It runs through the real runtime, the real client and the real state cache. Only Home Assistant and the MQTT broker are fakes ([`FakeHa`](https://docs.rs/crabode/latest/crabode/testing/struct.FakeHa.html) and [`FakeBroker`](https://docs.rs/crabode/latest/crabode/mqtt/testing/struct.FakeBroker.html)), and they run on Tokio's paused clock. A test that waits for two hours takes a few milliseconds.

## A first test

The automation turns the hall light on with motion, and off after two minutes without it:

```rust
{{#rustdoc_include ../listings/src/testing.rs:hall_light}}
```

Its test:

```rust
{{#rustdoc_include ../listings/src/testing.rs:first_test}}
```

Read it from the top.

- `#[tokio::test(start_paused = true)]` makes the clock Tokio's paused clock. The kit refuses to start on a clock that is not paused, and says so.
- [`Scenario`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html) describes the home and the program. Every method of it only describes; nothing runs until [`start`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.start), which connects the program to the fake Home Assistant, waits until it has looked around, and gives you a [`Run`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html).
- [`on()`](https://docs.rs/crabode/latest/crabode/testkit/show/fn.on.html) and [`off()`](https://docs.rs/crabode/latest/crabode/testkit/show/fn.off.html) say what an entity shows.
- [`set`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.set) changes an entity. When it returns, the automation has reacted. You never write a `sleep` to wait for it.
- [`expect_call`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_call) says that the calls not yet checked are exactly this one. You build the expected call with the same generated builder the automation uses, so a misspelled field or a renamed entity is a compile error in the test too.
- [`expect_nothing_for`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_nothing_for) lets time pass and checks that nothing was called. [`advance`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.advance) lets time pass without the check.
- [`finish`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.finish) stops the program and fails the test for anything that happened and that you did not mention. It is the last line of every test. A `Run` that is dropped without it fails the test, because a silent pass would mean that nothing was checked at the end.

> **Note:** The test says "119 seconds, nothing" and then "2 more seconds, the call". That pair of lines is how you test a time limit: once just before it, once just after it. A test that only waits "long enough" cannot tell a limit of two minutes from a limit of one.

## The scenario

[`Scenario`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html) is where you build the world before the start.

```rust
{{#rustdoc_include ../listings/src/testing.rs:options}}
```

- [`state`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.state) gives one entity its state; [`states`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.states) gives several the same one; [`states_from`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.states_from) gives each its own, from pairs. The program gets the whole home as one snapshot at the start, so the order does not matter.
- [`starting_at`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.starting_at) sets the time of day and the time zone of the home. Use it for anything that depends on the clock.
- [`only_services`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.only_services) says which services the home has. A call of any other is refused as Home Assistant refuses it. Without it, every service is accepted.
- [`remembers`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.remembers) puts something in an automation's store, as if an earlier run had kept it. [`store`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.store) gives the whole store.
- [`supports`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.supports) and [`color_modes`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.color_modes) say what a device can do. A call that needs a feature the entity lacks fails in the automation before it is sent, as it would against Home Assistant.
- [`calendar`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.calendar), [`todo_list`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.todo_list) and [`forecast`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.forecast) give the fake the answers that Home Assistant gives to `calendar.get_events`, `todo.get_items` and `weather.get_forecasts`.
- [`renders`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.renders) says what a template renders to. The fake renders plain text as it is and `{{ name }}` as a variable; any other template needs this, or it fails.
- [`dry_run`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.dry_run), [`with_mqtt`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.with_mqtt), [`lenient`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.lenient) and [`waiting_for_triggers`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.waiting_for_triggers) have a section each below.

### What an entity shows

A state is typed by entity, the same way the generated handles are. `on()` fits a light, a switch or a binary sensor, and not a number sensor. A number sensor takes [`reading(4.5)`](https://docs.rs/crabode/latest/crabode/testkit/show/fn.reading.html), a thermostat takes [`thermostat("heat")`](https://docs.rs/crabode/latest/crabode/testkit/show/fn.thermostat.html) with `.current(20.6).target(21.0)`, a media player takes [`playing()`](https://docs.rs/crabode/latest/crabode/testkit/show/fn.playing.html), [`paused()`](https://docs.rs/crabode/latest/crabode/testkit/show/fn.paused.html) and the like. [`unavailable()`](https://docs.rs/crabode/latest/crabode/testkit/show/fn.unavailable.html) and [`unknown()`](https://docs.rs/crabode/latest/crabode/testkit/show/fn.unknown.html) fit every entity, and so does [`raw_state`](https://docs.rs/crabode/latest/crabode/testkit/show/fn.raw_state.html), the way out for anything the typed words do not cover. The [`show`](https://docs.rs/crabode/latest/crabode/testkit/show/index.html) module lists them all, including dates and times, counters, alarm panels and water heaters.

```rust
{{#rustdoc_include ../listings/src/testing.rs:values}}
```

Mix them up and the compiler stops you: `Scenario::new().state(Sensor::<f64>::new("sensor.attic_temperature"), on())` does not compile, because `on()` does not fit a number sensor.

To change *several* entities in the same instant, as when a bridge reports a whole room, use [`set_together`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.set_together) (`run.set_together(|home| { home.set(A, on()).set(B, off()); }).await`) or [`set_all`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.set_all) with pairs. Everything in one of them reaches the automation as one update, in the order given. An automation that waits for "all lamps off" then sees the moment the last one went off, and never a state with some still on; with one `set` per lamp it would see each step in between. Use one `set` per entity when the steps in between are the point of the test.

### Devices that obey, and rules of the home

A plain scenario has a home that answers every service call with "done" and changes nothing. That is the right default for a test that only looks at what the automation calls. When the test needs the home to react, say so:

- [`devices_obey`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.devices_obey): lights, switches, fans and input booleans do what they are told, and a thermostat shows the temperature it was given. An unavailable entity does not obey.

```rust
{{#rustdoc_include ../listings/src/testing.rs:obey}}
```

[`stop_obeying`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.stop_obeying) plays a lamp that is reachable but deaf. The call arrives, the state does not change, and the automation has to cope. `obey_again` ends it.

- [`home_reacts`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.home_reacts): what is your home's own. A group that follows its members, a script that does several things. It is a function from the call to a reply, and it changes states through the batch it is given.

```rust
{{#rustdoc_include ../listings/src/testing.rs:bedtime}}
```

```rust
{{#rustdoc_include ../listings/src/testing.rs:home_rule}}
```

The closure runs after the standard behaviour of `devices_obey`. The last handler you give is the one used.

> **Note:** Do not give the fake an `on_call` of its own through [`fake_home_assistant`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.fake_home_assistant). It replaces the handler of the kit, and `devices_obey` and `home_reacts` stop working. The fake is there for what the kit does not cover.

## Time

Only [`advance`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.advance) moves time. The clock is Tokio's paused clock, so do not use `sleep` in a test. `advance` lets a time pass and everything that was waiting for it happen: every timer that ends within it goes off in the order of its time, and the automations react to each one before the clock moves to the next. `advance(Duration::ZERO)` is a settle.

### Settling

Every method that makes something happen (`set`, `advance`, `publish`, ...) ends by *settling*: the fake Home Assistant, the broker and your automations have all reacted before it returns. That is why a check that follows never races the automation. One settle costs **one millisecond** of virtual time, so times in failure messages read `+5.003s` and not `+5s`. When a test needs "30 seconds after the first call", compare the times that `expect_call` returns, which are counted from the start.

[`timeline_text`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.timeline_text) is the list of steps so far, each with its time: what the test did, the calls that arrived, the warnings and errors. A failure prints its tail.

```rust
{{#rustdoc_include ../listings/src/testing.rs:timeline}}
```

### Rules that keep a test the same every time

- **No real sleeps and no real sockets.** A test that needs a socket is a different kind of test and does not use the paused clock.
- **`select!` needs `biased;`.** `tokio::select!` picks a ready branch at random. An automation that uses it without `biased;` can behave differently from run to run, and its test passes on some runs only. Put the branch that must win first.
- **One thread.** The kit runs on the current-thread runtime that `#[tokio::test]` gives you. The log is captured on the test's thread only, so a line logged from `spawn_blocking` is not seen.
- **One run at a time.** A test has one `Run` alive; a second one after `finish` is fine.
- **A hang is a failure with a report.** An automation that loops without ever waiting cannot be interrupted on a paused clock. A watchdog ends the test process after 20 real seconds (exit code 101) with a message that names the test and the automations and prints the last steps. [`real_time_limit`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.real_time_limit) changes the limit, and the variable `CRABODE_TESTKIT_REAL_TIME_LIMIT` (a number of seconds, or `off`) overrides it, for a debugger.

## Expecting things

The expectations do not settle; they look at what the last step caused. What was called and not yet checked is kept in order.

```rust
{{#rustdoc_include ../listings/src/testing.rs:back_door_open}}
```

```rust
{{#rustdoc_include ../listings/src/testing.rs:expectations}}
```

### Calls

- [`expect_call`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_call): the unchecked calls are exactly this one.
- [`expect_calls`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_calls) takes several, in order. Build the list with [`call`](https://docs.rs/crabode/latest/crabode/testkit/expect/fn.call.html): `run.expect_calls([call(&A.turn_on()), call(&B.turn_on())])`. [`expect_calls_in_any_order`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_calls_in_any_order) does not mind the order.
- [`expect_next_call`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_next_call): the oldest unchecked call is this one, and later calls stay unchecked.
- [`take_next_call`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.take_next_call) hands one over whole, for a test that wants to look at a field.
- [`expect_no_calls`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_no_calls) and `expect_nothing_for` say that nothing is waiting.

Calls are compared as they were sent. The entities of the target are a set (order and repeats do not matter), and so are areas, devices, floors and labels. The data must be the same, except that `1` and `1.0` are the same number. A key that is missing is not the same as one that is `null`.

All of them return when the call arrived, counted from the start of the scenario.

### Events the program fired

[`expect_fired_event`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_fired_event) takes the oldest event that the program fired and you have not checked. [`take_next_fired_event`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.take_next_fired_event) hands one over whole, and [`expect_no_fired_events`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_no_fired_events) says there are none.

### The log

The kit collects what your program logs, as data: level, message and fields, with the time of the scenario.

- [`expect_log`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_log) takes one line, by level and by words. Give one `&str`, or several in an array; all of them must be in the message or the fields. A second identical line stays unchecked, which is how you write "said once".
- [`log_lines`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.log_lines), [`log_lines_with`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.log_lines_with) and [`log_count`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.log_count) read without taking. A line's fields are `line.field("room")`.
- [`expect_warning`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_warning), [`take_warnings`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.take_warnings) and [`expect_no_warnings`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_no_warnings) are the same for the WARN and ERROR lines that `finish` is strict about. `expect_no_warnings` is that check at any point of the test: "so far, nothing went wrong".

A test of one plain function, with no scenario, can read its log with [`capture_log`](https://docs.rs/crabode/latest/crabode/testkit/log/fn.capture_log.html). It panics while a `Run` is alive, because the run collects the log itself.

### Dry run

[`dry_run`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.dry_run) puts the automations in dry-run mode: calls are logged and not sent. The call is not in the inbox of `expect_call`; you check it with [`expect_dry_call`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_dry_call), [`expect_dry_calls`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_dry_calls) (any order) or [`expect_only_dry_calls`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_only_dry_calls), which also says that nothing was sent.

```rust
{{#rustdoc_include ../listings/src/testing.rs:dry_run}}
```

Nothing is fired as an event in dry-run mode, so `expect_no_fired_events` holds.

### Refused calls

[`refuse_next_call`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.refuse_next_call) makes Home Assistant answer the next service call, whichever it is, with an error. [`refuse_next_service`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.refuse_next_service) refuses the next call of one service. The `_with` forms pick the error code and message.

```rust
{{#rustdoc_include ../listings/src/testing.rs:refused}}
```

A refused call **still counts as a call**: the test must `expect_call` it, and nothing in the home changes because of it. A refusal that no call used is reported by `finish`.

## Restarts and lost connections

Things go wrong in a real home, and a program that runs for months meets all of them. The kit plays them:

- [`lose_connection`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.lose_connection) breaks the connection and returns when the program is connected again. The paused clock runs through the backoff.
- [`break_connection`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.break_connection) also refuses new connections, so you can `advance` through an hour of outage and then [`restore_connection`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.restore_connection). What changed meanwhile is seen as the state of the world after the restore, not as changes.
- [`restart_home_assistant`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.restart_home_assistant), [`home_assistant_running`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.home_assistant_running) and [`integration_loaded`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.integration_loaded) play a restart in steps. The entities you name are shown as unavailable until their integration has loaded.
- [`restart_program`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.restart_program) stops the program cleanly and starts it again against the same Home Assistant, store and broker: a restart of the service.

```rust
{{#rustdoc_include ../listings/src/testing.rs:restarts}}
```

The runtime warns when a connection ends. When *you* ended it on purpose, the kit takes those warnings for the test. The same warning at another time still has to be mentioned.

## Triggers

Some automations subscribe to Home Assistant's own triggers (see [Triggers and events](concepts/triggers-and-events.md)). The fake fires the `state`, `numeric_state` (one without a `value_template`), `event`, `tag`, `time` and `time_pattern` triggers **by itself**: when your test sets a state or fires an event, and when the clock comes to their time. [`webhook`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.webhook) and [`mqtt_message`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.mqtt_message) play a request and a message from outside, for `webhook` and `mqtt` triggers.

```rust
{{#rustdoc_include ../listings/src/testing.rs:triggers}}
```

[`waiting_for_triggers(2)`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.waiting_for_triggers) holds the start until the automations have made two trigger subscriptions, so the test never fires before anyone listens.

Any other trigger (a `numeric_state` trigger with a `value_template`, a `template`, `sun`, `zone` or `calendar` trigger, a device trigger, ...) you fire yourself with [`fire_trigger`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.fire_trigger). You give the trigger as the automation subscribed to it, and what Home Assistant would put in the variable `trigger`.

```rust
{{#rustdoc_include ../listings/src/testing.rs:other_triggers}}
```

`fire_trigger_at_all` fires at every subscriber, and [`fire_event`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.fire_event) fires an event for `subscribe_events` and the event triggers.

> **Note:** A trigger that reaches nobody fails the test, and the message lists what *is* subscribed: a test that fires at nothing checks nothing. An event that nobody listens to does not fail, because an event is a broadcast. After a lost connection the automations subscribe again by themselves; wait for that (`lose_connection` and `restore_connection` do) before you fire again.

## Strict `finish`, and `lenient`

`finish` is strict. It fails the test for:

- a service call that no `expect_call` took;
- a dry-run call that no `expect_dry_call` took;
- a refusal that no call used;
- an event the program fired that no `expect_fired_event` took;
- a WARN or ERROR line that no `expect_log`, `expect_warning` or `take_warnings` took (an automation that panics or fails logs an ERROR, so it shows up here with its message);
- with MQTT, a message that is not retained and that no `expect_published` took (see [Entities of your own](mqtt.md));
- a program that does not stop cleanly.

That strictness is what makes a green test mean something. A new warning or an extra call that you did not think of turns the test red.

For a test that is about something else, [`lenient`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.lenient) turns off the end check for what you did not mention:

```rust
{{#rustdoc_include ../listings/src/testing.rs:lenient}}
```

`lenient` does not turn off the other checks. An `expect_call` that does not match still fails, and so does a program that does not stop cleanly.

### What a failure says

Every failure says what was expected, what happened and the steps so far, and points at the line of the test:

```text
the calls are not what the scenario expected (+2m00s into the scenario)
  expected (in this order):
    1. light.turn_off  light.kitchen
  happened (calls not yet checked):
    1. light.turn_on  light.hall  {"brightness_pct":60}   (at +0.001s)
    2. light.turn_off  light.hall   (at +2m00s)
  difference in call 1: service: expected light.turn_off, got light.turn_on; target: expected light.kitchen, got light.hall; data.brightness_pct: not expected, got 60
the scenario so far:
        +0s  start: hall_light
    +0.001s  set binary_sensor.hall_motion = on
    +0.001s  call  light.turn_on  light.hall  {"brightness_pct":60}
    +0.002s  set binary_sensor.hall_motion = off
    +0.003s  advance 2m00s
     +2m00s  call  light.turn_off  light.hall
```

If an automation panicked, failed or returned, a `note:` line says so, with its message.

## Patterns

**One scenario function, many tests.** Put the home in a function and start from it:

```rust
{{#rustdoc_include ../listings/src/testing.rs:table}}
```

The loop makes one `Run` after another, which is allowed; each one ends with `finish`. A table of cases is often clearer than a test each.

**A time limit, at both edges.** `expect_nothing_for(just before)`, then `advance(just after)`, as in the first test.

**A failure of the home.** `refuse_next_service`, `stop_obeying` and `unavailable()` are how you test the unhappy paths: the call that fails, the lamp that does not answer, the sensor that drops out. Every automation that has a `?` on a service call has a path like that.

**A mode that drives lights.** Move the mode with `set`, and after each step check the calls with `expect_call` and the state of the home with `run.state(ENTITY)`. The state of the home is the output of the state machine. A move that must do nothing (back to `Home`) gets an `expect_nothing_for`:

```rust
{{#rustdoc_include ../listings/src/testing.rs:house_mode_lights}}
```

## Moving an older test onto the kit

For tests of automations that were written against `FakeHa` and `FakeBroker` directly. Old and new tests can live in one file; the fakes are the same.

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
| a `Log` / `capture()` helper and `log.count(&["text"])` | `run.expect_log(Level::WARN, ["text", "more"])`, `run.log_lines_with([..])`; without a scenario `capture_log()` |
| `fake.restart(); fake.mark_restored(E); ...` | `run.restart_home_assistant([E])`, `home_assistant_running()`, `integration_loaded(E)` |
| `fake.drop_connection(); sleep; settle` | `run.lose_connection().await` (stay away: `break_connection()` and `restore_connection()`) |
| `broker.publish(Publish::text(t, p)); broker.settle(); fake.settle()` | `run.mqtt().publish(t, p).await` |
| `broker.retained(t)` and a UTF-8 conversion | `run.mqtt().retained(t)` |
| `for dry in report() { run.expect_dry_call(&dry) }` after `expect_no_calls()` | `run.expect_only_dry_calls(report())` |
| `"{node}/{id}/set"` and `"{node}/{id}/state"` written by hand | `run.mqtt().command(&handle, payload)` and `run.mqtt().state_of(&handle)` |
| a `tokio` feature line (`test-util`, `macros`) in `[dev-dependencies]` just for the kit | gone: the kit turns the features on |

Move a test when you touch it, and expect `finish` to point out the calls and warnings the old test never mentioned: that is the strict mode doing its job (use `lenient()` for a test that is about something else).

## Summary

- A test has three parts: a [`Scenario`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html) (given), `set` and `advance` on the [`Run`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html) (when), and `expect_*` (then). Use `#[tokio::test(start_paused = true)]`.
- Only `advance` moves time, and every step settles, so a check never races the automation.
- `devices_obey` makes lights, switches and thermostats follow commands; `home_reacts` adds your home's own rules.
- Expect calls, fired events, log lines and dry-run calls with typed builders. `finish` fails for anything you did not mention.
- Play the bad days: `lose_connection`, `break_connection`, `restart_home_assistant`, `restart_program`, `refuse_next_service`, `stop_obeying`.
- The fake fires state, event and time triggers itself; `webhook`, `mqtt_message` and `fire_trigger` cover the rest.
- `lenient` turns off the end check for a test about something else.
