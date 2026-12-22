# Entities of your own (MQTT)

By the end of this page you can give your program entities that live in Home Assistant, such as a select "Hall mode", a switch, a sensor or a thermostat. You can read what Home Assistant sends them, show what they show again after a restart, run them in dry run, and test all of it without a broker.

You need the `mqtt` feature of `crabode`:

```toml
[dependencies]
crabode = { version = "0.2", features = ["mqtt"] }

[dev-dependencies]
crabode = { version = "0.2", features = ["mqtt", "testing"] }
```

## Why a program would own entities

Until now your program has only *used* the entities of your home: it read their states and called their services. Sometimes the program needs entities of its own:

- **A mode you choose from the dashboard.** A select "Hall mode" with `Auto`, `On` and `Off`, that your program reads and acts on.
- **A status the dashboard can show.** A sensor with the number of times something happened, or a binary sensor that says whether the program thinks someone is home.
- **A switch** that turns a behaviour of the program on and off.
- **A thermostat** whose set point your program receives, and passes on to the real heating after it has checked it.

Home Assistant lets an outside program own real entities in one way: [MQTT discovery](https://www.home-assistant.io/integrations/mqtt/#mqtt-discovery). The program publishes a *config* message that describes an entity, publishes its *state*, and listens to a *command* topic. Home Assistant creates the entity from the config and keeps its history. crabode does that part for you. You describe the entity, and `declare` announces it.

You need three things in your home: an MQTT broker (the Mosquitto broker app is the usual one), Home Assistant's MQTT integration pointed at it, and a program that can reach the broker.

## A program with entities

The automation declares a select and a sensor, and acts on the choices:

```rust
{{#rustdoc_include ../listings/examples/hall_mode.rs:hall_mode}}
```

Step by step:

- [`ha.mqtt()`](https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.mqtt) gives the program's [`Entities`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Entities.html). It returns an error when the program has no MQTT, and `?` turns that into the automation's error. [`mqtt_opt`](https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.mqtt_opt) is for an automation that can do without.
- `select("hall_mode", [..])` starts a builder. The first argument is the *object id*, which becomes part of the entity id (`select.hall_mode`) and of its topics. `name` is what the dashboard shows. [`declare`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.SelectBuilder.html#method.declare) publishes the config and gives you the handle.
- `declare` waits for the connection, and for the broker's answers. It does not fail because the broker is not there yet, so you call it once, with `?`, and write no loop around it.
- The handle is how you say what the entity shows ([`set`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Select.html#method.set)) and how you read what Home Assistant sends ([`commands`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Select.html#method.commands)).

Every kind of entity is built the same way: `ha.mqtt()?.<kind>("object_id")`, then the settings of the kind, then `declare().await?`. The kinds with their own handle and commands include [`sensor`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Entities.html#method.sensor), [`binary_sensor`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Entities.html#method.binary_sensor), [`switch`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Entities.html#method.switch), [`select`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Entities.html#method.select), [`number`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Entities.html#method.number), [`button`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Entities.html#method.button), [`text`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Entities.html#method.text) and [`climate`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Entities.html#method.climate), and so do lights, covers, fans, locks, vacuums and the other platforms that Home Assistant discovers over MQTT. The [`entities`](https://docs.rs/crabode/latest/crabode/mqtt/entities/index.html) module lists them.

### Reading the commands

`mode.commands()` is a stream of what Home Assistant sends: for a select, the chosen option as a `String`; for a switch, a `bool`; for a number, an `f64`; for a button, `()`. `next().await` gives:

- `None` when the MQTT client has closed for good;
- `Some(Err(_))` when commands were dropped because the program did not read them in time (a [`Lagged`](https://docs.rs/crabode-queue/latest/crabode_queue/struct.Lagged.html));
- `Some(Ok(command))` otherwise.

A program that cannot do anything about a gap does not need the middle case. [`skip_lagged`](https://docs.rs/crabode/latest/crabode/mqtt/entities/struct.Commands.html#method.skip_lagged) logs a gap as a warning that says what was missed, and gives you the commands that follow, so the loop is `while let Some(chosen) = commands.next().await`, as in the listing above. (The next command is what counts after a gap, since a select shows one state.)

A payload that cannot be read as a command is logged at warn level and skipped; the stream goes on. Commands that arrive as retained messages are leftovers, not news, and are ignored.

> **Note:** Nothing is echoed. When Home Assistant sends "On", the select still shows what it showed. **Your program decides what a command means, and then says what the state is** with `set`. That is how a command can be refused, or acted on first and shown after, as the example does. For the plain "accept it" case, `accept_commands().await` takes every command as the new state until the client closes.

`set` with the value that was published last sends nothing, so a loop that sets the same state does not flood the broker. `set_forced` sends anyway. State is published retained, at QoS 1.

### A switch

A switch has commands that are a `bool`:

```rust
{{#rustdoc_include ../listings/src/mqtt.rs:night_switch}}
```

The loop ends when the commands end, which is when the MQTT client has closed for good. Under the default policy, [`MqttPolicy::Required`](https://docs.rs/crabode/latest/crabode/runtime/enum.MqttPolicy.html), `run` then ends with `RunError::Mqtt`. Under `MqttPolicy::Optional` the program runs on without MQTT, and an automation that returns an error here is started again after its backoff, when `ha.mqtt()` answers with `MqttUnavailable::Closed`. Returning `Ok` would mean the automation had *finished*, and it would not run again until the next connection of Home Assistant.

### A thermostat

A thermostat has a topic for each part (current temperature, target, mode, action, preset), so its handle has a method for each part, and its commands are a [`ClimateCommand`](https://docs.rs/crabode/latest/crabode/mqtt/entities/enum.ClimateCommand.html) that is a temperature, a mode or a preset:

```rust
{{#rustdoc_include ../listings/src/mqtt.rs:setpoint}}
```

The program shows the real thermostat's target at the start, and when Home Assistant asks for another one, it passes it on to the real thermostat and then shows it. A thermostat with a single mode (`modes([HvacMode::Heat])`) has no mode topics of its own.

## The broker

The program finds its broker when it starts, and logs at info level which way it used:

```rust
{{#rustdoc_include ../listings/examples/hall_mode.rs:main}}
```

[`mqtt_from_env`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.mqtt_from_env) takes the entity settings (`Entities::builder("hall-automations")`, where the name is the base of every topic) and the MQTT client id. One broker connection per client id.

- When `MQTT_HOST` is set, the broker comes from the `MQTT_*` variables: `MQTT_HOST`, `MQTT_PORT` (default 1883, or 8883 with TLS), `MQTT_TLS`, `MQTT_USER`, `MQTT_PASSWORD` and `MQTT_PASSWORD_FILE`. See [Running it](running.md) for the full list.
- Otherwise, in a Home Assistant app, the program asks the Supervisor for the broker. See [Running it](running.md).
- [`mqtt_from_supervisor`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.mqtt_from_supervisor) always asks the Supervisor.
- [`mqtt`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.mqtt) takes an owner that you made yourself with `Entities::builder(..).start(connector, options)`; that is what the tests do, with the fake broker.

If the program cannot get MQTT for good (the broker refuses its login, say), `run` ends with an error, like a rejected Home Assistant token: trying again would only fail again. A broker that is merely away is waited for. For a program that is worth running without MQTT, [`mqtt_policy(MqttPolicy::Optional)`](https://docs.rs/crabode/latest/crabode/runtime/enum.MqttPolicy.html) keeps the other automations running; an automation that asked for MQTT then gets an error from `ha.mqtt()` and is started again after its backoff.

If there is no way to find a broker at all (no `MQTT_HOST`, and the program is not an app of the Supervisor), `mqtt_from_env` is not an error of the builder: `run` ends with `RunError::MqttSetup`, whose message says that the environment does not describe a broker. Under `MqttPolicy::Optional` the setup is logged as an error and the program runs on without MQTT.

The program also tells Home Assistant when it is gone. Every entity shares one availability topic (`<base>/status`). The program publishes `online` when it connects, and the broker publishes `offline` for it (its last will) if the program dies. On a clean stop the runtime says `offline` itself. Your entities show as *unavailable* while the program is not there.

## State that survives a restart

Retained messages are the program's memory. State is published retained, so a restart of Home Assistant finds it on the broker. The same retained state is how your program remembers what it showed:

- `declare` reads what was retained on the state topic *before* this declaration, and `restored()` of the handle returns it. The example shows `restored()` or `"Auto"` the first time.
- After every reconnect, the program publishes `online`, then the config of every declared entity and the last state of each. A broker without persistence forgets its retained messages when it restarts; this puts them back.
- When Home Assistant restarts, it sends its birth message on `homeassistant/status`. The program follows it and publishes everything again, so a restarted Home Assistant never shows your entities as unknown.
- `restored()` needs a broker that kept its retained messages. Mosquitto with persistence does, which is the default of the Mosquitto broker app. After a broker that forgot them, `restored()` is `None`.

`remove().await` on a handle publishes the empty config, and Home Assistant deletes the entity. Dropping a handle removes nothing.

> **Note:** Keep the object ids once you have chosen them. Home Assistant knows an entity by its unique id, and its history and settings go with it. The defaults are `<base>_<object_id>` for the unique id and `<base>/<object_id>/state` and `/set` for the topics. Every one of them can be set when you must keep what an older version of the program had.

## Dry run

The mode of an automation decides whether what it publishes is sent. In dry run, every publish of an entity (its config, its state, its removal) is logged at info level, with the topic and the payload, and **not sent**. Subscriptions still work: commands still arrive, and `restored()` still reads the retained state. That is how a new automation runs next to the thing it replaces without fighting it over the same topics.

The program's availability (`online`, the last will, `offline`) is exempt: it belongs to the connection. A program that is in dry run as a whole needs a base topic and a client id of its own.

## Testing entities of your own

`Scenario::with_mqtt("hall-automations")` gives the scenario a fake broker and the same node name as the base topic. The test then plays Home Assistant: it sends commands and reads what the entities show, through [`run.mqtt()`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.mqtt).

```rust
{{#rustdoc_include ../listings/examples/hall_mode.rs:mode_test}}
```

- [`discovered`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.discovered) is the discovery config that Home Assistant would have read.
- [`command_by_id`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.command_by_id) and [`state_by_id`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.state_by_id) find the entity by its platform and object id, and use the topics from the config the program announced, so a test never writes `"{node}/{id}/set"` by hand. When a test has the handle (any [`Owned`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/trait.Owned.html)), [`command`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.command) and [`state_of`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.state_of) do the same.
- [`publish`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.publish) and [`retained`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.retained) work by topic, for what is not one entity's own topic, such as the parts of a thermostat.

```rust
{{#rustdoc_include ../listings/src/mqtt.rs:night_switch_test}}
```

```rust
{{#rustdoc_include ../listings/src/mqtt.rs:setpoint_test}}
```

A switch's state is the text `ON` or `OFF`, and a number is shown as text, as Home Assistant reads it. The test looks at what is on the broker, which is what Home Assistant sees.

### Restarts, dry run and the broker

```rust
{{#rustdoc_include ../listings/examples/hall_mode.rs:restore_test}}
```

[`restart_program`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.restart_program) keeps the broker and its retained messages, so the program finds its own state, as it does after a real restart.

```rust
{{#rustdoc_include ../listings/examples/hall_mode.rs:dry_run_test}}
```

```rust
{{#rustdoc_include ../listings/src/mqtt.rs:restart_of_home_assistant}}
```

[`Mqtt::restart_home_assistant`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.restart_home_assistant) plays Home Assistant's MQTT integration saying `offline` and then `online`. A program that owns entities publishes its configs and states again; the test reads them with [`take_published_json`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.take_published_json) and [`expect_published`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.expect_published). [`restart_broker`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.restart_broker) ends every connection and keeps or forgets the retained messages, as you choose.

### What `finish` checks here

The program's messages are collected. Only the ones that are **not retained** have to be mentioned with `expect_published`: they are events, not state. A retained message is state or announcement (a config, what an entity shows, its availability); you read it with `retained` when you care, and you never list the discovery payloads. [`expect_no_publish`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.expect_no_publish), [`expect_no_publish_under`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.expect_no_publish_under) and [`discard_published`](https://docs.rs/crabode/latest/crabode/testkit/mqtt/struct.Mqtt.html#method.discard_published) are there for the cases in between.

## Summary

- A program owns entities through MQTT discovery. `ha.mqtt()?.select(..).declare().await?` announces one and gives you its handle.
- `commands()` is a stream of what Home Assistant sends. Nothing is echoed: you `set` the state yourself, after you decided what the command means.
- `mqtt_from_env` finds the broker from `MQTT_*`, or from the Supervisor in an app.
- The retained state is the program's memory: `restored()` returns what was shown before the restart, and the program publishes everything again after a reconnect or a restart of Home Assistant.
- In dry run nothing of an entity is sent, but commands still arrive.
- Test with `with_mqtt`, and play Home Assistant with `run.mqtt()`.
