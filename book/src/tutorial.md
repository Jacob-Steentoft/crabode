# Tutorial: the porch light

In this chapter you build one automation from the first line to a version that runs live in your house, the way the Rust Book builds its guessing game. When you have finished it you will be able to write an automation, see the compiler catch a mistake in it, test it without Home Assistant, run it in dry run and read what it says, switch it on for real, and improve it with a time of day, a rest and a manual override.

The automation is a light on a porch that follows a motion sensor. Each step has a listing, and each listing is code that crabode's own tests compile and run, so what you read here works.

This chapter assumes you have done [Getting started](getting-started/index.md): you have Rust, a project with the dependencies of [Installation](getting-started/installation.md), the generated code of [your home](getting-started/generating-your-home.md) in `src/generated/` and a token in the terminal. The porch, its light and its motion sensor are entities of the book's fictional house. Use the light and the motion sensor of your own home instead; look in `src/generated/entities.rs` for their constants.

## Step 1: write the motion light

The behaviour first, in words. When there is motion on the porch, turn the light on. When there has been no motion for two minutes, turn it off. Then wait for the next motion.

Replace the program of [Hello, house](getting-started/hello-house.md) in `src/main.rs` with this, and keep `mod generated;` at the top, so that there is only one `main`:

```rust
{{#rustdoc_include ../listings/examples/porch_light.rs:porch_light}}
```

Go through it from the top.

The three `use` lines bring in what the automation needs. [`crabode::prelude`](https://docs.rs/crabode/latest/crabode/prelude/index.html) has what nearly every automation imports: `Ha`, `Duration`, the handle types such as [`Light`](https://docs.rs/crabode/latest/crabode/entity/struct.Light.html) and [`BinarySensor`](https://docs.rs/crabode/latest/crabode/entity/struct.BinarySensor.html), and the result type. `generated::entities` has the constants of your home, and `generated::prelude::*` is what gives `PORCH` its `turn_on` and `turn_off` methods ([Generating your home](getting-started/generating-your-home.md) says why).

The two constants give the entities names that fit the automation. `PORCH` is the porch light, and `MOTION` is its motion sensor. They are `const`s because a handle is only an id with a type on it.

`porch_light` is the automation: an `async` function that takes an [`Ha`](https://docs.rs/crabode/latest/crabode/struct.Ha.html) and returns an [`AutomationResult`](https://docs.rs/crabode/latest/crabode/runtime/type.AutomationResult.html), which is a `Result` with a [`BoxError`](https://docs.rs/crabode/latest/crabode/runtime/type.BoxError.html) as its error. Its body is a `loop`, because the automation does not end: it waits for the next motion, again and again.

Inside the loop:

1. [`ha.wait_until(MOTION.on())`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.wait_until) waits until the condition "the motion sensor is on" holds. The automation sleeps here, and costs almost nothing, until Home Assistant reports motion. [`MOTION.on()`](https://docs.rs/crabode/latest/crabode/entity/struct.BinarySensor.html#method.on) builds a [`Condition`](https://docs.rs/crabode/latest/crabode/struct.Condition.html) from the handle.
2. [`ha.call(...)`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.call) sends a service call, and `.await?` waits for Home Assistant to take it and passes an error on if it does not. `PORCH.turn_on()` builds the call for `light.turn_on` aimed at the porch light, and `.brightness_pct(80)` sets one of its fields. The call is built by the generated code, so the compiler knows which fields `light.turn_on` has. You pass the call by reference, with `&`.
3. `ha.wait_until(MOTION.off())` ([`off()`](https://docs.rs/crabode/latest/crabode/entity/struct.BinarySensor.html#method.off)) waits for the motion sensor to turn off, and [`.for_at_least(Duration::from_secs(120))`](https://docs.rs/crabode/latest/crabode/struct.Wait.html#method.for_at_least) asks it to stay off for two minutes without a break. If the sensor sees motion again after a minute, the wait starts over.
4. The last call turns the light off, and the loop goes back to the top.

> **Note:** `wait_until` waits for a _level_: if there is motion already, it returns at once. That is what you want here, because it keeps the automation correct after a restart: if the program starts while someone is on the porch, the light goes on. The other kind of wait, [`wait_until_next`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.wait_until_next), waits for an _edge_, the next time a condition becomes true. [Waiting](concepts/waiting.md) has the difference in full.

The two minutes are a [`Duration`](https://doc.rust-lang.org/std/time/struct.Duration.html), not a bare number. A `120` there does not compile, so there is no doubt about whether the number is seconds or milliseconds.

## Step 2: let the compiler catch a mistake

Make a mistake on purpose. Change `brightness_pct` to `brightness_percent`, which is how you might well spell it from memory:

```rust,compile_fail
{{#include ../listings/compile_fail/brightness_percent.rs:brightness_percent}}
```

The program does not build. Cargo says (shortened; the real message also quotes your line of code):

```console
error[E0599]: no method named `brightness_percent` found for struct `services::light::TurnOn` in the current scope
help: there is a method `brightness_pct` with a similar name
```

The compiler knows that `light.turn_on` of your home has a field `brightness_pct` and none called `brightness_percent`, and it suggests the right one. In a YAML automation the same typo is found when the automation runs. A field of the wrong type, or a service that the entity's domain does not have, is caught the same way.

The same holds for the entities themselves. An entity that your home does not have has no constant:

```rust,compile_fail
{{#include ../listings/compile_fail/porch_lamp.rs:porch_lamp}}
```

```console
error[E0425]: cannot find value `PORCH_LAMP` in module `light`
```

This is also what happens a month from now, when someone renames `light.porch` in Home Assistant and you [generate the code again](getting-started/generating-your-home.md): the build fails at every automation that used the old name. Put the spelling back before you go on.

## Step 3: a `main` that starts out harmless

An automation does nothing until a program runs it. Add this under `porch_light`:

```rust
{{#rustdoc_include ../listings/examples/porch_light.rs:main}}
```

`tracing_subscriber::fmt::init()` prints the log. The builder, [`Runtime::builder()`](https://docs.rs/crabode/latest/crabode/struct.Runtime.html#method.builder), does the rest:

- [`connect_from_env()?`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.connect_from_env) reads where Home Assistant is from `HASS_SERVER` and `HASS_TOKEN`, as in [Hello, house](getting-started/hello-house.md).
- [`automation("porch_light", porch_light)`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.automation) adds the automation under a name.
- [`dry_run_except(...)`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.dry_run_except) makes every automation a _dry run_ except the ones it is given. Here those are the names in the environment variable `LIVE_AUTOMATIONS`, separated by commas. With nothing in it, no automation is live.

So the program is harmless when you first start it. A new automation has to be switched on by name, and that is a thing you do on purpose. Steps 5 and 6 use that. Spaces around the names are ignored, so `LIVE_AUTOMATIONS="a, b"` works.

## Step 4: test it

Before the automation touches your house, test it. A test needs no Home Assistant and takes no real time: the test kit runs the automation against a fake Home Assistant, on a clock that only moves when the test says so. Add this to the end of `src/main.rs`:

```rust
{{#rustdoc_include ../listings/examples/porch_light.rs:porch_light_test}}
```

`#[cfg(test)] mod tests` is code that is only built by `cargo test`. `#[tokio::test(start_paused = true)]` makes the test async, and starts it on a _paused clock_: time stands still until the test moves it.

The test has three parts.

**The set-up.** A [`Scenario`](https://docs.rs/crabode/latest/crabode/testkit/struct.Scenario.html) describes the fake home. [`.state(MOTION, off())`](https://docs.rs/crabode/latest/crabode/testkit/struct.Scenario.html#method.state) and `.state(PORCH, off())` say that both start off, and [`.automation("porch_light", porch_light)`](https://docs.rs/crabode/latest/crabode/testkit/struct.Scenario.html#method.automation) adds the automation under the name it has in the program. [`.start().await`](https://docs.rs/crabode/latest/crabode/testkit/struct.Scenario.html#method.start) starts it and gives you a `run`.

**The story.** [`run.set(MOTION, on()).await`](https://docs.rs/crabode/latest/crabode/testkit/struct.Run.html#method.set) makes the motion sensor turn on, and lets everything react. Then [`run.expect_call(&PORCH.turn_on().brightness_pct(80))`](https://docs.rs/crabode/latest/crabode/testkit/struct.Run.html#method.expect_call) says exactly which call must have happened. It is built with the same generated builder as the one in the automation, so the test cannot drift into a different spelling.

Then the motion stops. [`run.expect_nothing_for(Duration::from_secs(119)).await`](https://docs.rs/crabode/latest/crabode/testkit/struct.Run.html#method.expect_nothing_for) moves the clock forward 119 seconds and checks that nothing was called: the light is still on, a second short of the two minutes. [`run.advance(Duration::from_secs(2))`](https://docs.rs/crabode/latest/crabode/testkit/struct.Run.html#method.advance) moves two seconds more, and the light must now have been turned off. The two minutes took no real time.

**The check at the end.** [`run.finish().await`](https://docs.rs/crabode/latest/crabode/testkit/struct.Run.html#method.finish) stops the program and fails the test if anything is left over: a call that nobody expected, or a warning that nobody looked at. That is what makes the test strict. The automation may do exactly what the test says, and nothing else.

Run it:

```console
$ cargo test
running 1 test
test tests::the_porch_light_follows_motion ... ok
```

To see what a failing test says, change the `80` in the test to `70` and run it again:

```console
the calls are not what the scenario expected (+0.002s into the scenario)
  expected (in this order):
    1. light.turn_on  light.porch  {"brightness_pct":70}
  happened (calls not yet checked):
    1. light.turn_on  light.porch  {"brightness_pct":80}   (at +0.001s)
  difference in call 1: data.brightness_pct: expected 70, got 80
the scenario so far:
        +0s  start: porch_light
    +0.001s  set binary_sensor.porch_motion = on
    +0.001s  call  light.turn_on  light.porch  {"brightness_pct":80}
```

It says what was expected, what happened and where they differ, and it shows the story of the test so far. Put the `80` back.

> **Note:** The test uses a fake Home Assistant, so it proves what your automation does with the states it is told about. It does not prove that your real Home Assistant has the entity, or that the real light dims. The generated code checks the first, and the dry run in step 5 checks the second.

[Testing](testing.md) is the chapter on the test kit.

## Step 5: run it in dry run

Now run the program against your real Home Assistant. It starts in dry run, because `LIVE_AUTOMATIONS` is not set:

```console
$ export HASS_SERVER=http://homeassistant.local:8123
$ export HASS_TOKEN=...
$ cargo run
```

In PowerShell, set the variables with `$env:HASS_SERVER = "..."` and `$env:HASS_TOKEN = "..."` instead of `export`.

The automation connects, reads the states, and does everything it would do, except that a service call is only logged. The program starts the same way as in [Hello, house](getting-started/hello-house.md). The line for the automation says `dry_run=true`:

```console
INFO crabode_runtime::runtime: generation started generation=1 ha_version="2026.12.0" entities=34 automations=1 dry_run=true dry_run_automations=["porch_light"]
INFO crabode_runtime::runtime: automation started automation=porch_light generation=1 start=1 dry_run=true
```

Walk past the motion sensor, and look for this:

```console
INFO automation{name=porch_light generation=1}: crabode_runtime::call: dry run: service call not sent domain="light" service="turn_on" target={"entity_id":["light.porch"]} data={"brightness_pct":80} return_response=false
```

This line says what the automation would have done: it would have called `light.turn_on` on `light.porch` with `brightness_pct` 80. Nothing was sent, and the light did not move. Two minutes after the motion stops, there is a second line, for `turn_off`:

```console
INFO automation{name=porch_light generation=1}: crabode_runtime::call: dry run: service call not sent domain="light" service="turn_off" target={"entity_id":["light.porch"]} data={} return_response=false
```

Read the lines the way you would read a plan. Is it the right service, on the right entity, with the right data? Does it happen when you expect, and not when you do not? A dry run can run for days next to an automation that does the same thing in YAML, and you can compare what the two do before you switch one off.

The test kit can check the same line. In a scenario that is a dry run ([`.dry_run()`](https://docs.rs/crabode/latest/crabode/testkit/struct.Scenario.html#method.dry_run)), no call is sent, and the line is in the log:

```rust
{{#rustdoc_include ../listings/examples/porch_light.rs:porch_light_dry_run_test}}
```

[`run.expect_no_calls()`](https://docs.rs/crabode/latest/crabode/testkit/struct.Run.html#method.expect_no_calls) says that nothing was sent, and [`run.expect_log`](https://docs.rs/crabode/latest/crabode/testkit/struct.Run.html#method.expect_log) says that a line at level [`Level::INFO`](https://docs.rs/crabode/latest/crabode/testkit/struct.Level.html) was logged that has all of those words in it, which are the message and the parts of the call.

> **Note:** In a dry run a call that is not sent returns as if it had worked. The automation goes on as it would have, with one difference: nothing in the house changed. If your automation reads a state that its own call should have changed, it sees the old one.

## Step 6: switch it on

When the log says what you want, name the automation that may act for real:

```console
$ LIVE_AUTOMATIONS=porch_light cargo run
```

In PowerShell:

```console
> $env:LIVE_AUTOMATIONS = "porch_light"
> cargo run
```

To go back to dry run, unset the variable: `unset LIVE_AUTOMATIONS` in bash, `Remove-Item Env:LIVE_AUTOMATIONS` in PowerShell.

The line in the log now says `dry_run=false` for `porch_light`, and the light follows the sensor. A live call is logged at the level debug, so at the default level you see nothing in the log for it; you see the light.

To make more automations live, list them all, separated by commas: `LIVE_AUTOMATIONS=porch_light,morning_routine`. A name that no automation has is an error when the program starts, and the message lists the names there are, so a misspelled name cannot leave an automation in dry run without you noticing.

> **Note:** Never have the same automation live in two places. If a YAML automation in Home Assistant does the same job, switch it off before you make the crabode one live, or the light will be told twice.

The program stops cleanly on Ctrl-C or SIGTERM. If Home Assistant restarts or the connection drops, it connects again and starts the automations again by itself. [Running it](running.md) is about keeping it running for good.

## Step 7: improve it

The light works, and now you can make it better. Each improvement is a small change with a test of its own.

### Only after dark

A light on the porch at noon is a waste. Turn it on only when the sun is down. The condition for motion becomes "motion, and the sun is below the horizon":

```rust
{{#rustdoc_include ../listings/src/tutorial/after_dark.rs:porch_light}}
```

[`sun::SUN.below_horizon()`](https://docs.rs/crabode/latest/crabode/entity/struct.Sun.html#method.below_horizon) is a condition on the entity `sun.sun`, which Home Assistant has unless you have removed the sun integration. [`.and(...)`](https://docs.rs/crabode/latest/crabode/struct.Condition.html#method.and) joins two conditions. `wait_until` waits for both to be true at once. [Conditions](concepts/conditions.md) has [`all`, `any` and `not`](https://docs.rs/crabode/latest/crabode/condition/index.html) for more of them.

The test sets the sun to `above_horizon` and walks past the sensor. Nothing may happen, not even after an hour. Then the sun sets, and the next motion turns the light on:

```rust
{{#rustdoc_include ../listings/src/tutorial/after_dark.rs:test}}
```

[`raw_state`](https://docs.rs/crabode/latest/crabode/testkit/fn.raw_state.html) sets an entity to any state text, which is what the sun needs: its states are `above_horizon` and `below_horizon`.

> **Note:** A condition is false while its entity has no value. If `sun.sun` is missing from your Home Assistant, this light never turns on. That is the safe way for it to go wrong, but a quiet one: the dry run of step 5 would show no lines at all, so if it stays silent after dark, look here first.

### A rest after it goes off

Some motion sensors react to the light itself: the light goes off, the sensor sees the change, and the light comes straight back on. Give the light a rest of ten seconds after it has gone off. The simplest way is to sleep:

```rust
{{#rustdoc_include ../listings/src/tutorial/rest.rs:porch_light}}
```

[`ha.sleep(...)`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.sleep) waits for the time, like any other wait. Then the loop goes round. A motion that is still there when the rest is over turns the light on at once, because `wait_until` sees the condition holding; a motion that began and ended during the rest is let go.

```rust
{{#rustdoc_include ../listings/src/tutorial/rest.rs:test}}
```

The test turns the light on and off, and moves the motion sensor three seconds after the light went off. Nothing may happen for five seconds, and after three more, which is past the ten, the light goes on.

> **Note:** For an action that must not repeat too often, such as a notification, there is a [`Cooldown`](https://docs.rs/crabode/latest/crabode/struct.Cooldown.html) that you ask "may this happen now?". [Waiting](concepts/waiting.md) and the [cookbook](cookbook/index.md) use it.

### A manual override

Someone who switches the porch light on by hand wants it on. If the automation turns it off two minutes later, it is in the way. So when the motion comes and the light is already on, leave it alone:

```rust
{{#rustdoc_include ../listings/src/tutorial/by_hand.rs:porch_light}}
```

[`ha.holds(&PORCH.on())`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.holds) asks whether the condition is true right now, without waiting. If it is, the automation waits for the motion to end, and goes round. The ten-second rest after a turn-off is what keeps the light's own state from being mistaken for a hand: Home Assistant needs a moment to report it as off.

```rust
{{#rustdoc_include ../listings/src/tutorial/by_hand.rs:test}}
```

The test starts with the light on, as if someone had switched it on. [`.devices_obey()`](https://docs.rs/crabode/latest/crabode/testkit/struct.Scenario.html#method.devices_obey) makes the fake lights do as they are told, so the light is on after a `turn_on` and off after a `turn_off`, like a real one. Motion comes and goes, and nothing happens, not even ten minutes later. Then someone switches the light off by hand, and the next motion turns it on.

> **Note:** The line `ha.wait_until(MOTION.off()).await; continue;` is not decoration. Without the wait, the `continue` would go back to the top, where `wait_until` sees motion and returns at once, and the loop would spin without ever waiting. Every `continue` of an automation that waits on a level needs something in front of it that waits.

> **Note:** This override is only right within one run of the automation. It cannot tell a light that someone switched on from a light that this automation switched on earlier. If the program reconnects while the light is on, or the `turn_off` fails, the automation starts again from the top, sees its own light on, takes it for a hand, and leaves the porch on until someone switches it off. It also does not notice a light that someone switches on _during_ the two minutes. The [cookbook's motion light](cookbook/motion-light.md) tells the two apart by the context of each change, which Home Assistant keeps, and so does not have these gaps. [The life of a program](concepts/life-of-a-program.md) says what a restart does to an automation.

## What you built

Put the last version in place of `porch_light` in `src/main.rs`, with the `use` lines it needs, and you have a program that:

- turns the porch light on when there is motion after dark, and off after two minutes without it;
- gives the light a rest of ten seconds after it has gone off;
- leaves alone a light that someone has switched on by hand;
- starts in dry run, and acts for real only when `LIVE_AUTOMATIONS` names it;
- has a test for each of those, that takes a few milliseconds and needs no Home Assistant.

From here, [Concepts](concepts/index.md) explains the parts that you have used (conditions, waiting, service calls, time) and the ones that you have not. The [cookbook](cookbook/index.md) has more automations like this one.

## Summary

- An automation is an `async` function that loops around a wait: `wait_until` for a condition, then `call` for a service.
- The generated code makes a wrong field or a wrong entity a compile error.
- A test uses a `Scenario`, moves time with `advance`, says exactly which calls must happen with `expect_call`, and ends with `finish`.
- `dry_run_except` with `LIVE_AUTOMATIONS` starts every automation as a dry run; the log line `dry run: service call not sent` shows what it would have called.
- To switch an automation on, name it in `LIVE_AUTOMATIONS`.
- Conditions join with `.and(...)`, `ha.sleep` gives a rest, and `ha.holds` asks about a state right now. A `continue` needs a wait before it.
