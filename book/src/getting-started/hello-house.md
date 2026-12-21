# Hello, house

This page runs your first program against your real Home Assistant. When you have read it you will be able to write a program that only reads, run it, and read what its log says. The program calls no service, so it cannot change anything in your house. That makes it a safe first contact.

The program logs the outdoor temperature each time the front door opens:

```rust
{{#rustdoc_include ../../listings/examples/hello_house.rs:hello_house}}
```

Put it in `src/main.rs` of the project from [Installation](installation.md), with `mod generated;` above it. The names `FRONT_DOOR` and `OUTDOOR` are entities of the book's house. In your project, use two entities that your own generated code has: any binary sensor that changes now and then, and any sensor with a number. Look in `src/generated/entities.rs` for them.

## What the program does

The two constants name the entities, and say what kind they are: `FRONT_DOOR` is a [`BinarySensor`](https://docs.rs/crabode/latest/crabode/entity/struct.BinarySensor.html), and `OUTDOOR` is a [`Sensor<f64>`](https://docs.rs/crabode/latest/crabode/entity/struct.Sensor.html), a sensor that reports a number.

`hello_house` is an _automation_: an `async` function that takes an [`Ha`](https://docs.rs/crabode/latest/crabode/struct.Ha.html) and returns an [`AutomationResult`](https://docs.rs/crabode/latest/crabode/runtime/type.AutomationResult.html). The `Ha` is how the automation sees the house. The function is a `loop`, because an automation is a thing that waits for the next time something happens, and then waits again.

[`ha.wait_until_next(FRONT_DOOR.on())`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.wait_until_next) waits for the next time the door _becomes_ open. [`FRONT_DOOR.on()`](https://docs.rs/crabode/latest/crabode/entity/struct.BinarySensor.html#method.on) is a condition ("the sensor is on"), and `wait_until_next` asks for the moment that it goes from false to true. A door that is open when the program starts is ignored until it has been shut and opened again. [Waiting](../concepts/waiting.md) explains this, and the other kind of wait that returns at once when the condition already holds.

[`ha.get(OUTDOOR)`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.get) reads the sensor as it is right now, from the copy of the states that the runtime keeps. It does not ask Home Assistant. What it returns is a [`Reading`](https://docs.rs/crabode/latest/crabode/enum.Reading.html), because a sensor does not always have a number: it can be `unavailable` or `unknown`, or missing from Home Assistant altogether. [`.value()`](https://docs.rs/crabode/latest/crabode/enum.Reading.html#method.value) turns the reading into an `Option`, and `if let Some(outdoor)` logs only when there is a number. [Entities and states](../concepts/entities-and-states.md) is about readings.

`tracing::info!` writes a line to the log with a message and a field, `celsius`. Fields are what makes a log easy to search and, as the test below shows, easy to test.

`main` builds the runtime and runs it:

- `tracing_subscriber::fmt::init()` prints the log lines, at the level info and above.
- [`Runtime::builder()`](https://docs.rs/crabode/latest/crabode/struct.Runtime.html#method.builder) starts a builder, and [`.connect_from_env()?`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.connect_from_env) tells it where Home Assistant is, from the environment: the address in `HASS_SERVER` and the token in `HASS_TOKEN`, or in the file that `HASS_TOKEN_FILE` names. It fails here, before anything is started, if they are not set.
- [`.automation("hello_house", hello_house)`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.automation) adds the automation under a name. The name shows up in the log, and it is how you tell the runtime which automations may act for real, in [the tutorial](../tutorial.md).
- [`.build()?`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.build) checks the setup, and [`.run().await?`](https://docs.rs/crabode/latest/crabode/struct.Runtime.html#method.run) connects and runs the automations until you press Ctrl-C or the process gets SIGTERM. If Home Assistant restarts or the connection breaks, the runtime connects again and starts the automations again by itself.

> **Note:** `?` and `.await` are the two small pieces of Rust that this page leans on. If they are new to you, [The Rust and the Home Assistant you need](primers.md) explains them in a few lines.

## A test for it

Even a program that only reads can be tested. The test uses the [test kit](https://docs.rs/crabode/latest/crabode/testkit/index.html), which runs the automation against a fake Home Assistant:

```rust
{{#rustdoc_include ../../listings/examples/hello_house.rs:hello_house_test}}
```

The [`Scenario`](https://docs.rs/crabode/latest/crabode/testkit/struct.Scenario.html) sets the two entities to start with (the door shut, the temperature 4.5), adds the automation and starts it. The test then opens the door, with [`run.set`](https://docs.rs/crabode/latest/crabode/testkit/struct.Run.html#method.set), and checks that the automation logged its line, with `celsius=4.5` in it. [`run.finish()`](https://docs.rs/crabode/latest/crabode/testkit/struct.Run.html#method.finish) stops the program and fails the test if the automation called a service that nobody expected. The test does not list any call, so it says as much as "this program only reads". Run it with `cargo test`.

[The tutorial](../tutorial.md) writes a test for every step, and [Testing](../testing.md) has a chapter of its own.

## Run it

Tell the program where Home Assistant is, and run it. With a shell like bash or zsh:

```console
$ export HASS_SERVER=http://homeassistant.local:8123
$ export HASS_TOKEN=...
$ cargo run
```

In PowerShell:

```console
> $env:HASS_SERVER = "http://homeassistant.local:8123"
> $env:HASS_TOKEN = "..."
> cargo run
```

(Use `HASS_TOKEN_FILE` with the path of a file if you would rather not have the token in a variable.) It should print something like this, with the date and time at the start of each line, which is left out here:

```console
INFO crabode_runtime::runtime: connecting to the server the environment names source="HASS_SERVER" server=http://homeassistant.local:8123
INFO crabode_runtime::runtime: generation started generation=1 ha_version="2026.12.0" entities=34 automations=1 dry_run=false dry_run_automations=[]
INFO crabode_runtime::runtime: automation started automation=hello_house generation=1 start=1 dry_run=false
```

What the lines say:

- **connecting to the server…** says which address the program uses and where it came from. It never prints the token, and of the address only the scheme, the host and the port (never a user name, a path or a query).
- **generation started** says the program is connected. A _generation_ is one connection to Home Assistant. `ha_version` is your Home Assistant's version, and `entities` is how many entities the program has the state of. `dry_run=false` means that a service call would be sent for real; this program has none. In [the tutorial](../tutorial.md) you will meet the dry run.
- **automation started** says that `hello_house` is running.

Now open your front door (or whichever binary sensor you chose). A line like this follows, with the name of your project where it says `porch_automations`:

```console
INFO automation{name=hello_house generation=1}: porch_automations: the front door opened celsius=4.5
```

The part in braces says which automation logged the line. Stop the program with Ctrl-C; it writes a line that says it is shutting down.

> **Note:** If the program stops at once with `Error: Missing { name: "HASS_SERVER" }` (or `HASS_TOKEN`), that variable is not set in the terminal that runs it. If it cannot log in, the token is wrong or has been deleted: make a new one, as in [Installation](installation.md).

## Summary

- An automation is an `async` function that is given an `Ha`, usually a `loop` around a wait.
- `wait_until_next` waits for the next time a condition becomes true; `ha.get` reads a state as it is now, as a `Reading` that may have no value.
- `Runtime::builder().connect_from_env()?.automation(name, function).build()?.run().await?` is the whole `main` of a program. The address and token come from `HASS_SERVER` and `HASS_TOKEN`.
- The log is how a program tells you what it does. A test can read it, too.
- A program that calls no service cannot change your house.

Next: [The Rust and the Home Assistant you need](primers.md), or, if you have read enough of those, [the tutorial](../tutorial.md).
