# Design

Status: agreed starting design, December 2026. Nothing here is implemented until the README says so.

## Goal

Write Home Assistant automations as ordinary async Rust, with the compiler catching a renamed entity or a wrong
service field. Two parts: a **code generator** that turns one Home Assistant instance into typed Rust, and a
**runtime** that the automations run on.

```rust
async fn porch_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(binary_sensor::PORCH_MOTION.on()).await;
        ha.turn_on(light::PORCH).await?;
        ha.wait_until(binary_sensor::PORCH_MOTION.off())
            .for_at_least(Duration::from_secs(120))
            .await;
        ha.turn_off(light::PORCH).await?;
    }
}
```

## Crates

| Crate | Contents |
|---|---|
| `crabode` | The crate most programs depend on: re-exports `crabode-runtime` (and, with features, `crabode-mqtt`), a `prelude`, and forwards the features `mqtt`, `testing` and `rustls`. |
| `crabode-client` | The WebSocket protocol and nothing else: connect (also through the Supervisor proxy), authenticate, `call(type, json) -> Value`, `subscribe(type, json) -> stream`, a type per command (`command`: `send`, `subscribe_to`), coalesced frames, ping, typed errors with Home Assistant's code and translation. No reconnect policy. |
| `crabode-runtime` | Generations and supervisor, state cache, entity handles and per-domain state types, conditions and waits, timers, typed service calls, dry-run mode, a small persistent store. Feature `testing`: a fake Home Assistant with virtual time. Feature `mqtt`: `RuntimeBuilder::mqtt` and `Ha::mqtt`, the program's own entities (below). |
| `crabode-codegen` | Library and CLI. `fetch` writes a schema snapshot (JSON); `generate` turns a snapshot into Rust. |
| `crabode-queue` | The queue between a connection and its readers (below, "Queues"): bounded, never blocking the connection, with `Lagged` for what a slow reader missed. Used by the three crates above; programs only meet `Lagged`. |
| `crabode-mqtt` | An MQTT 3.1.1 connection that survives its own connections: publish, subscribe as streams, a last will, reconnect with backoff, a hook for every (re)connect, clean shutdown; and on top of it `entities`: discovery (of single entities and of devices), typed sensor / binary sensor / switch / select / number / button / text / climate builders and handles, state, typed commands, restored state, availability, dry run. Feature `testing`: a fake broker that speaks the protocol over an in-memory stream. |

## Client

- One task owns the socket. Commands get increasing ids; replies are matched by id.
- `call` returns the `result` as `serde_json::Value`, or an error. Errors say whether the command was **not sent**,
  was sent with the **outcome unknown** (the connection died before the reply), or was **refused** by Home
  Assistant (code and message). Nothing is retried.
- `subscribe` returns a stream of event payloads; dropping it unsubscribes. When the connection ends, every stream
  ends and every pending call fails.
- The client asks for `coalesce_messages` and accepts both a single message and an array of messages per frame.
- The client never reconnects. Reconnecting is the runtime's job, because it changes what automations may assume.

### Queues

What comes in (the events of a subscription, the changes of the state cache, trigger firings, MQTT messages, the
commands of an MQTT entity) waits for its reader in a queue of its own (`crabode-queue`).

- **The connection never waits for a reader.** One slow automation must not hold up the socket, and with it every
  call and every other stream.
- **Each queue has a limit,** `ClientOptions::queue_limit` and `Options::queue_limit` for MQTT, 4096 by default:
  the number of messages Home Assistant itself holds for a slow client before it disconnects it.
- **Past the limit the newest items are dropped and counted.** After the items it still has, the reader gets one
  `Err(Lagged { missed })`, then the items after the gap, in order; like Tokio's `broadcast`, except that the
  newest are dropped rather than the oldest, and nothing is allocated before it is sent. Every stream's item is
  `Result<T, Lagged>`, so a reader decides what a gap means for it.
- **The state feed is the exception.** A gap in `subscribe_entities` would leave the cache wrong for good, so the
  feed ends (`FeedEnd::Lagged`) and the runtime starts a new generation, which reads every state again: the
  resync loses nothing. A `Watch` that falls behind moves its view to the cache as it is at that moment, so a wait
  is judged on current states, not on a view with changes missing.
- Commands going out have no limit: a caller waits for its answer, so there is at most one per call in flight.

## MQTT

Home Assistant lets an outside program own real entities only through MQTT discovery, and entities outlive
any one connection, so `crabode-mqtt` is a connection that outlives connections (`Client::start(connector,
options)`; the task that owns the socket starts at once, `wait_connected` waits for it). The entities
(below) are written on top of its API.

- **No dependency for the protocol.** MQTT 3.1.1, QoS 0 and 1, plain TCP (`Tcp`) or any stream: a `Connect`
  opens the byte stream, and TLS is a `Connect` that wraps one (nothing built in, so the default build has
  no TLS stack). The eleven packets of the subset are encoded by hand (`packet.rs`), with tests for the
  remaining-length boundaries, strings, packets split across reads, several in one read, and malformed input
  (an error, never a panic; a test mutates every byte of every packet). Why not `rumqttc`: checked in its
  source (0.25.1): the event loop opens its own socket (`network_connect` takes a `Transport` of `Tcp`, `Tls`,
  `Unix`, `Ws`, `Wss`; the `Network` type that wraps a stream is private), so it cannot run over
  `tokio::io::duplex`, and the tests must run in memory on the paused clock. The codec crates: `mqttbytes` is
  unmaintained since 2021, `mqtt-protocol` is a blocking-style codec with a large API, `ntex-mqtt` brings a
  whole framework. The hand-written part is a few hundred lines and sits behind one module.
- **Reconnects by itself,** unlike the Home Assistant client, because the entities outlive a connection.
  Backoff 1 s doubling to 60 s, no random part, so exact on the paused clock; a connection that lasted a
  minute starts it over. The client always asks for a clean session; what survives is kept by the client.
  `ConnectionState` (`state()`, `watch_state()`, `wait_connected()`) is `Connecting`, `Connected {
  connections }` (numbered, so a missed reconnect is visible), `Reconnecting { cause, attempt, retry_in }`
  or `Closed(reason)`.
- **Subscriptions are streams** (`Subscription::next()`). Dropping the last stream of a filter unsubscribes.
  The client subscribes again to every live filter after a reconnect, and the streams do not end, only with
  the client. `subscribe` returns when the broker has accepted (or refused: `SubscribeError::Refused`).
  Retained messages go to the stream that asked: a stream added to a filter that is already subscribed gets
  the retained messages (the client subscribes again, which makes the broker resend them) and the older
  streams do not get them twice; the client knows where the retained messages end with a QoS 1 marker that it
  publishes to its own topic `<client id>/fence`, which the broker queues behind them (a ping would not do:
  Mosquitto answers it before the messages it holds back beyond 20 unacknowledged ones). Without access to
  that topic, it falls back to the ping and warns. After a reconnect every stream gets them once more, with
  `Message::retain` set, which is how to tell state from news. Each stream whose filter matches gets a message
  once; a broker may send an overlapping subscription twice, which is documented.
- **A publish while disconnected.** One rule that is easy to hold in the head: *retained QoS 1 publishes (state)
  wait for the connection and the latest per topic wins* (the older call returns `Superseded`, the queue holds
  one message per topic so it cannot grow); *every other publish fails at once with `NotConnected`*. State is
  where "the newest value, later" is right; an event delivered minutes late and out of order is a surprise,
  and the caller knows what a missed event means. A message that waits is sent even if its future was dropped.
  Errors are `NotConnected`, `Superseded`, `Closed`, `Invalid` (all certainly **not sent**) and
  `OutcomeUnknown` (written to the connection, which ended before the acknowledgement); `not_sent()` tells
  them apart. Nothing is retried by the client.
- **The hook for every connection** (`on_connect(|info| vec![messages])`) returns the messages to publish
  first on each connection (once now if already connected): the "online" availability message and the
  discovery configs. Order on a new connection: hooks, subscribe again, the publishes that waited. The hook
  returns messages instead of calling the client, because it runs on the client's own task.
- **Shutdown.** `shutdown(Some(farewell))` publishes the farewell (5 s to be acknowledged), sends `DISCONNECT`
  (the broker then discards the last will), and ends the session. Without a connection the farewell cannot go
  out (`NotConnected`) and the session ends anyway. Dropping every handle closes the connection without
  `DISCONNECT`, so the will is published, like a crash.
- **A refused login ends the client.** `BadCredentials`, `NotAuthorized`, a rejected client id and an unsupported
  protocol version are `LinkError::Refused(..)` with `is_fatal()`: the state becomes `Closed(Fatal(..))`,
  `wait_connected` returns the error, and nothing is tried again, because retrying a wrong password only
  fills the broker's log and can lock the account. Like a rejected token for `crabode-runtime`: the caller decides.
  `ServerUnavailable` (the broker is starting) is retried like any lost connection.
- **Keep-alive.** A ping after `keep_alive` of sending nothing (MQTT-3.1.2-23) or of hearing nothing (so a program
  that only publishes still learns that the broker is gone), and a connection whose ping is not answered, with
  nothing else heard, within `keep_alive`/2 is lost (`KeepAliveTimeout`): the broker itself waits 1.5 times the
  keep-alive, and the client is as patient. This finds a connection that died without a sound.
- **Queues.** Going out, no limit: what bounds it is the callers (calls wait for their answer), and the queue of
  waiting state is one per topic. Coming in, a stream and the commands of an entity hold up to `Options::queue_limit`
  messages and then report `Lagged`, as under "Queues" for the client.

**Entities of the program's own** (`crabode_mqtt::entities`, implemented). Home Assistant has no other way to
give an outside program real entities (a mode select per room, status sensors, the thermostats of a heating
bridge), and they must show as unavailable when the program is down.

- *The owner.* `Entities::builder("porch-automations")` (the base topic; options: discovery prefix, availability
  topic and payloads) `.start(connector, options)` makes the client **with the last will added to the options**
  (`<base>/status` = `offline`, retained, QoS 1), because a will can only be given when connecting; `.options(..)`
  plus `.attach(client)` are the two halves for a client made elsewhere. Both return an `EntitiesOwner`: it derefs to `Entities` (everything that declares entities) and alone has `shutdown()`. It is not `Clone`; what automations get is an `Entities`, which has no way to end the connection. A hook (`on_connect`, holding only a
  weak reference, so that the client does not keep itself alive) publishes, on every connection, `online`, then
  the config of every declared entity, then the last state of each: a broker without persistence forgets its
  retained messages when it restarts, and this puts them back. From its first live (not dry-run) entity, the session also subscribes to Home Assistant's birth message
  (`<discovery prefix>/status`, `online`, not a retained one) and runs the same hook again on the current
  connection when it arrives, as its documentation recommends: in order with every other publish, reading the
  registry when it runs, so a later `set` or `remove` cannot be overtaken. `birth_message(topic, payload)` is for
  an installation that changed it. `shutdown()` publishes `offline` and disconnects
  cleanly (so the will is dropped).
- *Kinds.* `sensor`, `binary_sensor`, `switch`, `select`, `number`, `button`, `text`, `climate`, each a builder
  with `declare().await` that returns a handle. All have name, unique id, icon, entity category, enabled by
  default, a `Device` (identifiers, name, manufacturer, model, sw version, suggested area, via device) and
  optional JSON attributes. The config keys were checked against Home Assistant's pages for MQTT discovery and
  for each platform (`sensor`, `binary_sensor`, `switch`, `select`, `number`, `button`, `text`, `climate`).
  Values are plain payloads (no `value_template`). The config is JSON with sorted keys, so it is the same
  bytes every time, which is how "unchanged" is decided. The entity id is suggested with `default_entity_id`
  (`select.porch_mode`), the object id of the discovery topic being only a topic.
- *Devices.* `entities.device(object_id, Device)` gives a `DeviceEntities` with the same builders; what is declared
  through it is a component of one config on `<prefix>/device/<object_id>/config` (Home Assistant's device discovery),
  with the device mapping and the origin once and each component's `platform`. The config is made from the registry and
  published again on every change, under one lock, so two declarations at once cannot leave an older config retained.
  The defaults of a component have the device's object id in them (unique id, entity id, topics). Removing a component
  publishes the config with only its platform, then without it: Home Assistant removes an entity of a device only on the
  first. An entity announced on its own before, with the same unique id, is moved: its old config again with the
  device's mapping if it had none (Home Assistant moves only an entity of a device), `migrate_discovery` on its old
  topic, the device's config, then the old topic cleared. Child devices (`child_devices`) and options shared at the
  top of the config are not supported.
- *State.* `set(value)` publishes retained at QoS 1 and **sends nothing if it is the value published last**
  (so a loop that sets the same state does not flood the broker); `set_forced` and `resend` send anyway. The last
  value is recorded before the publish (the reconnect hook republishes from the record) and rolled back if the
  message certainly did not go out. A state set while disconnected waits for the connection, the newest per
  topic winning, which is the rule of `crabode-mqtt` for retained QoS 1. NaN and infinities are refused.
- *Commands.* `commands()` is a `Commands<C>` of the kind's type (`bool` for a switch, the option for a select,
  `f64`, text, `()` for a button press, `ClimateCommand` for a thermostat). A payload that cannot be read (not
  text, not one of the options or modes, not a number) is logged at warn level and skipped; the stream never
  ends because of it. Retained commands (a leftover someone published with the retain flag) are ignored.
  Nothing is echoed: the program decides what a command means and calls `set`; `accept_commands().await` is
  the one-line "take whatever is commanded". Clones of `Commands` share one stream.
- *Restoring.* `declare` subscribes to the state topic and reads what was retained *before* the declaration
  (`Subscription::retained()`: the client tells where the retained messages end, with a marker of its own that
  the broker queues after them), and the handle's `restored()` returns it typed (`Option<String>` for a select, which is
  `None` if the option is gone from the list; `ClimateRestored` for a thermostat). The retained state is the
  program's memory, so this needs a broker that kept its retained messages. The restored value counts as the
  last published, so setting the same one sends nothing.
- *Full control.* Every topic (state, command, the eight of a thermostat, availability, attributes), the object
  id and node id of the discovery topic and the unique id can be set, so that an existing installation keeps its
  history; `.config(key, json)` adds or replaces a raw key, `.without_config(key)` leaves one out, `no_availability()`
  and `no_entity_id()` write none, and `declare_raw(component, object_id, config)` publishes a config exactly as given.
- *Discovery keys.* Always the full names, never the abbreviations (`availability_topic`, not `avty_t`): the
  program writes what it means and the log of Home Assistant shows the same words. `Origin` (name, `sw_version`,
  `support_url`), `Device` (identifiers, connections, name, manufacturer, model, `model_id`, `serial_number`,
  `hw_version`, `sw_version`, `configuration_url`, `suggested_area`, `via_device`, `ChildDevice`) and
  `availability_sources(AvailabilityMode, [..])` are typed: a device needs an identifier or a connection to be
  made, one availability setting replaces another so that `availability` and `availability_topic` never meet, and
  a URL Home Assistant would reject is refused when the entity is declared.
- *Removing and declaring again.* `remove()` publishes the empty retained config and then clears the retained state and attributes (found with the real
  Home Assistant: without that, an entity declared again came back with its old state). Dropping a handle removes
  nothing. A second `declare` of an entity whose handle (or a clone, or its `Commands`) is alive is
  `DeclareError::AlreadyDeclared`: two live handles would each publish their own idea of the state. After the
  handle is dropped it simply works (a restarted automation): the program remembers the last state and the
  config, so an unchanged config is not published again, and the new handle gets the commands.
- *Dry run.* `with_dry_run(true)` gives a view that logs every publish of an entity (config, state, attributes,
  removal) at info level with topic and payload, and sends nothing; subscriptions and restored state still work, and
  `set` behaves as if it had worked. Live and dry-run entities are kept apart (a dry-run entity is not republished
  after a reconnect, and an entity may be declared in both). Dry run is one way: `with_dry_run(false)` on a dry-run view stays dry, and `Ha::mqtt` does not hand out the client. The program's own availability is exempt: it belongs
  to the connection and not to an automation (so are the client's markers on its own `<client id>/fence`, which
  only it reads), so a program that is wholly a dry-run twin needs a base topic and a
  client id of its own.
- *No rate limit.* Unlike service calls, publishing has none. The protection is that an unchanged state is not
  sent again.

`crabode_mqtt::testing::FakeBroker` (feature `testing`) is a broker over `tokio::io::duplex`, so every test runs on
the paused clock: wrong password and "not authorized" (`require_credentials`, `refuse_logins_with`), refused
subscriptions, retained messages (an empty one deletes), wildcards with the `$` rule, QoS 0/1 with
acknowledgements, one copy per matching subscription at the lower QoS (so overlapping filters give two copies, as in Mosquitto), last wills (on a drop, not after `DISCONNECT`), the
broker's own keep-alive timeout, a second connection with the same client id replacing the first,
`drop_connection`, `refuse_connections`, `stop_answering`; and for the test `publish` (as another client, for
example Home Assistant sending a command), `retained`, `published` / `take_published` / `next_published`,
`delivered_wills`, `subscriptions`, `connects`, `wait_until_connected`, `wait_until_subscribed`. Like
`FakeHa`, `connector()` is what the client is built with. The broker itself is tested against a hand-written
raw client, so what it says on the wire is checked independently of the client. Against a real broker:
`crates/crabode-mqtt/tests/real_broker.rs` (ignored tests, run only when `CRABODE_TEST_MQTT_BROKER` names a throwaway
Mosquitto) found three places where the fake and the real broker differed: a wrong password is answered with
"not authorized" (5), not "bad credentials" (4); a message is sent once per matching subscription, not once per
client; and Mosquitto 2.1 closes the connection on a packet over 2 MiB. The first two are now what the fake does.

The entities were also tried against a real Home Assistant 2026.12.2 with a real Mosquitto 2.1, both throwaway in
containers (`crates/crabode-runtime/tests/real_home_assistant.rs`, ignored tests, run only when `CRABODE_TEST_HA_URL` and the broker
are named; both addresses are refused unless they are on `127.0.0.1` and not on port 8123 or 1883). It covers every kind
(declare, name, device, state, attributes, the services, the typed command), availability (clean shutdown, last will after
a cut connection, coming back with the state), restoring, removing, dry run (also through the runtime) and the order of what
is sent after a reconnect (`online`, the configs, the states; Home Assistant was fine with it). Home Assistant logged no
warning about any config. What differed from the fake-based tests and from the documentation summaries: Home Assistant adds
the preset `none` to the list and sends it when someone picks it (the program now reads and sets `none`); `remove()` left
the retained state behind, so a declared-again entity came back with its old state (it now clears it); Home Assistant itself
refuses a number outside min/max, an option that is not in the list and a text that does not match the pattern, before the
program hears anything; `select_next` and `toggle` work from the state Home Assistant has (nothing is echoed); a sensor's
`set(19)` shows as `19`, and a climate with `precision` 0.1 rounds `20.25` to `20.2`.

## Runtime

**Generations.** A generation is the lifetime of one connection: connect, authenticate, wait until Home
Assistant reports `RUNNING`, `subscribe_entities` (full snapshot, then diffs with no gap), then start every
registered automation from its factory function. On any connection loss (a short drop or a Home Assistant
restart) every automation task, wait and timer is cancelled; the runtime reconnects with backoff and starts a new
generation. There is one rule for every case. Automations are therefore registered as functions that can be
called again, not as futures.

**Entity ids are kept until the program ends.** `EntityId::parse` keeps each distinct id for the life of the program, at most 131,072 of them, and an id of more than 255 characters is refused. Past the limit the cache leaves out an entity it has not seen before, counts it in `skipped_changes` and logs one error; a restart clears the ids.

**Conditions are levels.** `wait_until(cond)` returns at once if the condition already holds. Automations are
written against the current state, so a new generation re-evaluates the world instead of replaying events.
Actions should be safe to repeat (turning off a light that is off). Actions that are not (a notification) need a
persisted marker or a cooldown. This is the guarantee behind "no double-firing after a reconnect".

A condition (`crabode_runtime::condition`, implemented) is a value that names the entities it reads and can be
asked against any view of the states. Every handle makes its own, as methods of the handle type, so nothing
is imported for them:

| Handle types | Conditions |
|---|---|
| every one (the runtime's, the ones `define_handle!` makes, `Sensor<T>`, `GenericEntity`, `EntityId`) | `is(\|state\| ..)`, `state_is("text")`, `has_value()`, `unavailable()`, `unknown()`, `not_loaded()`, `missing()` |
| `Light`, `Switch`, `BinarySensor`, `InputBoolean`, `Fan`, `Script`, `Automation`, `Remote`, `Update`, `Humidifier`, `WaterHeater`, `Schedule` | `on()`, `off()` |
| `Sensor<f64>`, `Sensor<i64>`, `Number`, `InputNumber`, `Counter` | `above(x)`, `below(x)`, `between(low, high)` (both ends included) |
| `Select`, `InputSelect` | `option_is("text")` |
| `Person`, `DeviceTracker` | `home()`, `not_home()`, `in_zone(ZONE)`, `not_in_zone(ZONE)` |
| `Zone` | `occupied()`, `unoccupied()` |
| `Calendar` | `event_active()` |
| `Todo` | `all_completed()`; `above(x)`, `below(x)`, `between(low, high)` on how many items need doing |
| `MediaPlayer` | `playing()`, `off()` |
| `Cover` | `open()`, `closed()` |
| `Lock` | `locked()`, `unlocked()` |
| `Vacuum` | `cleaning()`, `docked()` |
| `AlarmControlPanel` | `armed()`, `armed_home()`, `armed_away()`, `armed_night()`, `armed_vacation()`, `armed_custom_bypass()`, `disarmed()`, `triggered()` |
| `WaterHeater` | `mode_is(WaterHeaterMode::Eco)` |
| `Humidifier` | `humidifying()`, `drying()`, `mode_is("text")` |
| `LawnMower` | `mowing()`, `paused()`, `docked()`, `returning()`, `idle()`, `error()` |
| `Sun` | `above_horizon()`, `below_horizon()` |
| `Timer` | `active()`, `idle()` |

The rule behind the table: each `is_x()` of a handle's state type is the condition `x()` of the handle. They
combine with `a.and(b)`, `a.or(b)`, `not(a)` (also `!a`), `all(list)` and `any(list)`; `all` of nothing is
true and `any` of nothing is false. `when((A, B), |(a, b)| ..)` is a closure over the readings of exactly the
entities it names (a tuple, an array, a `Vec` or a slice of handles), for what the rest cannot say, such as
comparing two sensors.

What is true when:

- A condition about a value is false without a value: unavailable, unknown, not loaded, missing, or a state
  that cannot be read as the handle's type (a `Sensor<f64>` that says `n/a`). `on()` and `off()` are both
  false for a light that has lost power.
- The only way to ask about a missing value is to ask for it: `unavailable()`, `unknown()`, `not_loaded()`,
  `missing()`, and `has_value()` for the opposite of all of them.
- `not` is plain negation: `not(light.on())` is true for a light that is unavailable. "It is off" is
  `light.off()`.

**Edges, when an automation wants one.** `wait_until_next(cond)` waits for the next step from false to true
and ignores that the condition may hold right now: the trigger for something that happens (a doorbell), where
"it is pressed right now" must not count again. Only what happens while the wait exists counts.

**Changes are edges, and only live ones.** `ha.changes(entities)` is a stream of `Change { entity, from, to }`
for changes observed during this generation. The first snapshot never produces a change.
Triggers of Home Assistant (`ha.triggers`, under Runtime) are edges of the same kind: live ones only, never replayed.

**Not loaded is not unavailable.** At startup Home Assistant shows entities it has only restored from its
registry as `unavailable` with the attribute `restored: true`, until their integration loads. The cache keeps
these as *not loaded*: neither on, off nor unavailable, and every condition on them is false, `unavailable()`
included; only `not_loaded()` is true. Together with waiting for `RUNNING`, a restart of Home Assistant does
not look like devices dropping off.

**Waits are futures.** `.for_at_least(duration)`, `any(..)` / `all(..)`, attribute and numeric conditions,
`sleep`, time-of-day waits in Home Assistant's time zone, sun times from `sun.sun`. Dropping a wait cancels it.
A hold in progress does not survive a reconnect: it starts over in the next generation.

Waiting for a condition is implemented (`crabode_runtime::wait`), on the state feed of one connection
(`LiveStates::wait_until`, `wait_until_next`); sun waits are not yet. Waits on the wall clock are described
below.

- A wait follows exactly the entities of its condition, from the moment it is made, and asks the condition
  again after every single change. Home Assistant sends changes in bundles; a button that went on and off
  within one bundle is two steps, and `wait_until(button.on())` is met by the first.
- `.for_at_least(duration)` is met once the wait has seen the condition true for that long without a break.
  The time starts when the wait sees the condition true (when it is made, if the condition holds then): how
  long it had been true before is not counted. Every step to false starts it over, also one that is undone
  in the same bundle. The time is Tokio's, so tests run on the paused clock.
- A wait is a plain future (`Wait`, `Unpin`): `tokio::time::timeout` gives it a time limit, `select!` races
  it, and `&mut wait` can be awaited again after an interruption without losing what it has seen.
- When the state feed ends, a wait resolves to `Err(FeedEnd)`, after the changes that came before the end.
  A hold that was running is not met, and a wait made after the end reports it even when the condition
  holds in the last known states. `.or_never()` turns a wait into one that resolves to `()` and stays
  pending at the end of the feed: that is what automations get, because their task is cancelled then.

**Run modes** come from ordinary async code: a loop handles one thing at a time; "restart on a new trigger" is a
`select!` over the next change; "in parallel" is a scoped `ha.spawn`, cancelled with the generation. A
`cooldown(duration)` helper ignores repeats: `Cooldown` (implemented) says yes once per period. It is a
handle whose clones share the period, so one that is made outside an automation and cloned into each start
keeps counting across a reconnect; it does not survive a restart of the program.

**Service calls.** A call is data before it is sent. The runtime has the model (`crabode_runtime::service`,
implemented): `Target` (entities, areas, floors, labels, devices) and `IntoTarget` for handles, lists of
handles and ids; the `Service` trait (domain, name, whether it answers, target, the fields that were set),
which the generated type of each service implements; `Accepts<K>`, by which a service says which handle
types it can be aimed at, so that `light.turn_on` on a switch does not compile, while an entity id, an area,
a floor, a label and a hand-built `Target` are always taken; and `ServiceCall`, the fields of a
`call_service` message, built from any `Service` or by hand for a service without a generated type
(`ServiceCall::new("notify", "mobile_app_x").data(json!({..}))`).

**Sending** (`crabode_runtime::call`, implemented). A `Caller` sends calls over one connection; it is cheap to
clone and shared by every automation of that connection. `call` takes a typed service or a `ServiceCall`
and returns what became of it: *sent* (with the context id Home Assistant gave the call), *skipped* (its
target was an empty list) or *only logged* (dry run). Errors are returned to the automation and never
retried. An error names the service and says which of three things is true: the call was certainly **not
sent**; it was sent and the **outcome is unknown** (the connection ended before the reply); or Home
Assistant **answered with an error** (code and message). The last does not prove that nothing changed: a
service that fails half-way reports its error the same way. `ServiceError::delivery()` (and `CommandError::delivery()`) say the same as the client's `Delivery`: `NotSent`, `Unknown`, `Refused` or `Done`; a refusal with the code `timeout` is `Unknown`, because Core sends it when a handler timed out after it started.

Two things a call can be are mistakes that only show at run time, and the sender refuses both instead of
sending them, in this order and the same in dry-run mode. A number field that was given a NaN or an infinity
is written as `null`, because JSON has no such number; `ServiceCall::null_fields()` names the fields, and
the sender returns an error with them. And a call that was aimed at a list with nothing in it
(`lights_that_are_on.turn_off()` when none is on) has no target left; Home Assistant refuses that for its
own services, and a custom service could read it as "everything". `ServiceCall::has_empty_target()` says
so, and the sender skips the call: there is nothing to do. (A call that was made for its answer cannot be
skipped quietly, since there is no answer to return: that one is an error.)

**What an entity supports** (implemented, `crabode_runtime::features`). Home Assistant writes `supported_features`
as the bits of a domain's `*EntityFeature` flags. Each domain has a type (`LightFeatures`, `CoverFeatures`, …,
the values of Core 2026.12.2), hand-written without a dependency: a `u64` that keeps every bit, the unknown ones
too, so a newer Home Assistant's flags survive and show as numbers. `HasFeatures` links a handle type to its
flags; typed states and `ha.supported_features(handle)` read them. A generated service knows what an entity
must support (`Service::requirements`): the `supported_features` of its target's filter, read as Core
reads `required_features` (every bit of one set), and the `filter` of each field that was set, read as the
frontend reads it (one bit, or an attribute such as `supported_color_modes` with one of the values). A
caller that knows the states (every automation's does) refuses a call before sending it when an entity
named in its target reports what it can do and that is not enough: `ServiceErrorKind::Unsupported` names
the entity, the field and what it lacks. Same in dry-run mode. Only named entities are checked, because Core
quietly leaves out the members of an area that cannot do it and refuses only a named one; an entity that
reports nothing about it is left to Home Assistant. `ServiceCall::of(&call).unchecked()` sends a call
anyway, and a `ServiceCall` built by hand checks only what was `require`d.

Responses: `call_for_response` asks for the data a service answers with and returns it. A service that only
works when asked is always asked, whichever method sends it. Asking a service that never answers does not
build: the method checks the service's `RESPONSE` in a constant, so generated code needs nothing new. That
check runs when the program is compiled to code (`cargo build`, `test`, `run`), not in `cargo check` or
`clippy`. For a call built by hand nothing is known, and Home Assistant's refusal comes back as the error.

Own changes: the sender remembers the context ids of the calls it sent (the last 4096, an hour each; both
can be set), and `is_own(&change)` says whether a change carries one, as the context of its new state or as
that context's parent. Home Assistant makes the id and replies when the service has finished, so the state
change a call causes can arrive *before* the reply to the call; both orders are normal. `is_own` answers
from what is known at that instant: it is complete for every call that has returned, and says `false` for a
change whose call is still in flight. `is_own_settled` waits, when it does not know the context, for the
calls that were in flight when it was asked, and answers then. A call is followed to its reply even if its
future is dropped. Not recognised: the changes of a call whose reply never came, and changes that arrive
after the id was forgotten. The context on a state is Home Assistant's attribution, not a proof: a state
that a device reports by itself shortly after a call gets the call's context, whoever caused it.

The ways around the type check are deliberate and few: an `EntityId` (`handle.id()`), a hand-built `Target`,
and for a service or a field the generator knows nothing about, `ServiceCall` by hand, which checks nothing
(data that is not an object is kept as it is and left for Home Assistant to refuse). `GenericEntity`, the
handle for an id of any domain, is not one of them: a service that is restricted to some domains does not
take it.

Generated code and the runtime are one revision: the user's tooling pins both (the generator that writes
the files and the runtime they are compiled against). That is what makes it safe for generated code to
implement the runtime's `Accepts` for its own types. A blanket implementation added to the runtime later
(`impl<S: Service> Accepts<…> for S`) would collide with the generated ones until the files are generated
again.

**The wall clock and the time of day** (`crabode_runtime::clock`, implemented). `ha.now()` is the time in Home
Assistant's time zone (`jiff::ZonedDateTime`; `ha.now_timestamp()` is the plain `Timestamp`). The zone is the
`time_zone` of `get_config` as of the start of the generation, looked up in the time zone database (jiff's
`tz-system` and `tzdb-zoneinfo`, with a bundled copy on platforms that have none); if Home Assistant gave none or
the database does not have it, it is UTC with one warning per generation. Never the machine's own time zone.
- `ha.sleep_until(timestamp_or_zoned)` ends at an absolute point in time, at once if it has passed. It is not one
  long Tokio sleep for the difference: it looks at the wall clock again at least every 60 s, so that a stepped
  system clock (NTP) or a suspended machine cannot make it end at the wrong time (it can end up to a minute
  late after a suspend, never early).
- `ha.wait_for_time(time)` waits for the **next** occurrence of a local time strictly after now and returns the
  moment it waited for, so `loop { ha.wait_for_time(nine).await; act(); }` acts once a day however fast `act`
  is. A time that does not exist that day (02:30 when the clocks go forward) is the same distance after the
  jump (03:30; jiff's "compatible" rule); a time that happens twice is waited for once, at the first.
  `clock::next_occurrence` is the same computation as a function.
- Nothing is caught up: if the program was not connected at 09:00 the next wait is for tomorrow's. An
  automation that must catch up keeps the date of its last run in `ha.store()` and compares it with `ha.now()`
  (an example is in the documentation of `wait_for_time`).
- Like the other waits, these do not return once the generation has ended.
- The clock is a `Clock`: the system's in production, and in a test a simulated one that starts at a chosen
  date-time and moves with Tokio's paused clock. `FakeHa` has one, stamps its states with it, and its connector
  carries it to the runtime (`Connector::clock`), so a test needs no extra code for `ha.now()` to read the
  fake's time; `RuntimeBuilder::clock` overrides it. A test chooses the date with `fake.set_time(timestamp)` or
  `fake.set_local_time(datetime)` (in the fake's time zone, set with `set_time_zone`).
- `jiff` is re-exported (`crabode_runtime::jiff`), so an automation names `crabode_runtime::jiff::civil::time(9, 0, 0, 0)`
  and the durations of these functions without a `jiff` dependency of its own that has to match.
- Counting a hold from an entity's `last_changed` is not part of this.

**Sunrise and sunset** (`crabode_runtime::sun`, implemented). `ha.wait_for_sunrise()` and `ha.wait_for_sunset()` return a
`SunWait`, a builder that is awaited (`IntoFuture`) and resolves to the moment waited for (a `Timestamp`);
`.offset_before(Duration)` and `.offset_after(Duration)` set the offset (the last call counts). The times are
the attributes `next_rising` and `next_setting` of `sun.sun` in the state cache (`SunState::next_rising`,
`next_setting`, `next_dawn`, `next_dusk`), and the wait is a wait on the clock of `wait_for_time` (so on the paused
clock in a test).
- It ends at the next `event + offset` that is in the future **when the wait is made**, never at once for a moment
  that has passed. Before-offset: at 18:00 with sunset at 18:30, `next_setting` still shows today's sunset, so the
  wait waits for Home Assistant to move it to tomorrow's and ends at tomorrow's sunset minus the offset.
- The attribute is followed: when it changes (every day at the event, after a restart of Home Assistant, a changed
  location) the wait recomputes. An event that happened while the wait was running is remembered, so that an
  offset after the event still ends at `event + offset` of that event although the attribute has moved on at the
  event; a value that was revised before it happened is replaced. Limit: a wait made after the event but inside
  the offset finds only tomorrow's event (Home Assistant no longer says when today's was), and waits for that.
- `sun.sun` missing, unavailable, or without a usable attribute: the wait waits until it has one, as `wait_until`
  does for any entity that is not there; there is no error. Dropping the wait cancels it, and it does not return
  once the generation has ended.

```rust
// Garden lights, half an hour before sunset; off at 23:00. (Fictional home; `GARDEN` is `Light::new("light.garden")`.)
loop {
    ha.wait_for_sunset().offset_before(Duration::from_secs(30 * 60)).await;
    ha.call(&ServiceCall::new("light", "turn_on").target(GARDEN)).await?;
    ha.wait_for_time(crabode_runtime::jiff::civil::time(23, 0, 0, 0)).await;
    ha.call(&ServiceCall::new("light", "turn_off").target(GARDEN)).await?;
}
```

**Dry-run mode.** Service calls are logged instead of sent, so an automation can run next to the one it
replaces. Each call is one log line at info level with the fields `domain`, `service`, `target` and `data`
(compact JSON) and `return_response`, to be compared with what the other automation did. A call that was
made for its answer fails with an error of its own, because there is no answer. For services that only read
(a weather forecast) there is `query`: the same call, sent in dry-run mode too; that it changes nothing is
the caller's promise. Nothing that was not sent has a context, so in dry-run mode no change is the
program's own.

*Per automation (implemented).* `RuntimeBuilder::dry_run(bool)` is the default for every automation;
`dry_run_for("porch_light", true)` overrides it for the one registered under that name, so a new automation
can run in dry-run next to live ones. `dry_run_except(["porch_light"])` is the same the other way round: every
automation but the ones named is in dry-run mode (it, and `dry_run`, set the default, and the last of the two counts).
`caller_options` leaves the choice alone. A name nobody registered, here or in `dry_run_for`, is an error from `build()`
(`BuildError::UnknownAutomation`, which lists the names there are), whatever the order
of the builder's calls. `Ha::is_dry_run`, `call`, `call_for_response`, `query` and `ha.caller()` all follow the
automation's own mode. The runtime keeps one `Caller` as the base and makes one clone per automation with
`Caller::with_mode`, so the memory of the program's own call contexts stays shared by all automations and across
reconnects. The log lines "generation started" (`dry_run`: all automations; `dry_run_automations`: the names that
are) and "automation started" (`dry_run`) show each automation's mode.

**Limit on calling services (implemented, `crabode_runtime::limit`).** A safety net against an automation that goes
round its loop without waiting (a real incident: a broken loop called services endlessly). A token bucket per
automation, `CallLimit::new(burst, refill_every)`; the default is a burst of 100 calls and one more per second,
`CallLimit::unlimited()` turns it off. `RuntimeBuilder::call_limit(..)` sets it for all, `call_limit_for(name,
..)` for one (an unknown name is a build error, like `dry_run_for`).

- The bucket belongs to the automation's name for the whole run of the program: restarts by the supervisor and
  new generations take from the same bucket, otherwise a restart would refill it.
- It counts every call an automation tries to send (`call`, `call_for_response`, `query`), in live and in dry-run
  mode. Not counted: a call refused for `null` fields or skipped for an empty target, because it would never
  have been sent.
- A call that finds the bucket empty is **not sent and not delayed**: it fails at once with
  `ServiceErrorKind::RateLimited`, which `ServiceError::not_sent()` reports as certainly not sent. With `?` the
  automation ends, and the supervisor restarts it after its backoff, which is what slows the loop down.
- A warning names the automation; for a flood it is one at the first refusal and then at most one every ten
  seconds, with the number refused in between.
- Time is Tokio's, so tests run on the paused clock. A `Caller` made with `Caller::new` has no limit unless it
  is given one (`CallerOptions::with_limit`, `Caller::with_limit`).

**Persistent store.** A small file-backed, typed key-value store for the little state that must survive a
restart of the program (`crabode_runtime::store`, implemented): `Store::open(path)`, `get::<T>(key)`,
`set(key, &value).await`, `remove(key).await`, a view per automation with `scoped("porch_light")`, and
`Store::in_memory()` for tests.

- One JSON object in one file, keys sorted, readable by hand: `"porch_light/armed": true`. The values are
  held in memory; reading never touches the disk.
- Every `set` writes the whole file anew and is on disk when it returns: a temporary file next to it is
  written and flushed, then renamed over the old one, then (on Unix) the directory is flushed. A crash
  leaves the old file or the new one. A temporary file that a crash left behind is overwritten by the next
  write.
- A flush takes milliseconds, so the write runs on Tokio's pool for blocking work and `set` is `async`;
  writes are done one after the other. `open` reads the small file once with plain blocking I/O.
- A file that cannot be parsed is an error at `open` that names it, and is never replaced. A missing file
  is an empty store; a missing directory is an error. A value that is not of the type asked for is an
  error for that key only. When a write fails, nothing changes: the file and what `get` returns keep the old value.
- One store per file: `open` takes a lock of the operating system on `<name>.lock`, and a second `open`
  fails, from this program or another. A dry-run twin of a program needs a file of its own.
- Written for Linux and Windows; it has only been run on Linux.

**Supervisor.** An automation that returns an error or panics is logged and restarted with backoff; the others
keep running. Structured logs through `tracing`. Clean shutdown on SIGTERM / Ctrl-C.

*As built (`crabode_runtime::runtime`, `Ha`).* `Runtime::builder().connect_to(url, token).automation(name, f)
.build()?.run().await` (or `run_until(future)`, or `.connector(..)` for another way of connecting, such as
`FakeHa::connector`). When the state feed ends for any reason, every automation task and every task it spawned is
cancelled, the runtime waits until each future has been dropped and the connection is closed, and only then
connects again: two generations never overlap. Reconnect backoff is 1 s doubling to 60 s with no random part, so
it is exact on the paused clock; it is retried forever, except for a rejected token and configuration errors
(`InvalidUrl`, `InvalidOptions`, `TlsNotEnabled`, and `NoSupervisorToken`), which end `run` with an error after one attempt. Where Home Assistant is can come from `connect_to(url, token)`, from the environment (`connect_from_env`: `HASS_SERVER` with `HASS_TOKEN` or `HASS_TOKEN_FILE` when `HASS_SERVER` is set, otherwise the Supervisor's proxy, over the app's socket in `SUPERVISOR_SOCKET` or with `SUPERVISOR_TOKEN`; an address that is set wins, and the choice is logged) or from `connect_to_supervisor`. A failed
automation restarts after 1 s doubling to 5 min, and a run that lasted as long as the longest wait starts the
count over; an error that is only the connection ending is not a failure, and `Ok(())` means finished until the
next generation. A panic in the function itself is caught like one in its future. `Ha::spawn` tasks belong to one
start of one automation; a panic in one is logged and ends only that task. `Ha::spawn_each(items, f)` starts one task per item: the first error is returned after the others have been cancelled, and dropping it cancels all of them. `Task::detach` says that a handle is let go (the task runs on until the generation ends). A task that never awaits cannot be
cancelled and holds up the reconnect (a warning is logged every 10 s).

**What an automation is given (implemented).** `Ha` puts the parts together: `ha.wait_until(cond)` and
`ha.wait_until_next(cond)` are the waits of `LiveStates` in the form that never returns once the generation has
ended (the automation is cancelled there, so a wait has no error); `ha.call(&service)`,
`ha.call_for_response` and `ha.query` go to the `Caller` of the generation; `ha.store()` is the part of the
runtime's store that belongs to this automation (its keys are under the automation's name) and
`ha.shared_store()` is the whole. `RuntimeBuilder::dry_run(true)` puts every call of every automation in dry-run
mode, and `RuntimeBuilder::store(Store::open(path)?)` gives the file; without it the store is in memory. There
is one base caller, made from the first with the new connection in every generation, so the program's own calls
are remembered across reconnects; each automation gets a clone of it in its own mode and under its own limit.

**The program's own entities (implemented, cargo feature `mqtt`).** `RuntimeBuilder::mqtt(owner)` takes the `EntitiesOwner`
described under MQTT and keeps it: only the runtime can shut the connection down. `ha.mqtt()` returns an `Entities` (a view, without `shutdown`) for this automation, in **this automation's** dry-run mode (the
runtime keeps one view per automation, made with `Entities::with_dry_run`, the same way it makes a `Caller` per
automation), so an automation in dry run has no way to publish through it. The MQTT connection belongs to the
runtime, not to a generation: a reconnect to Home Assistant restarts the automations and leaves the session
alone, and an automation that starts again (new generation, or restarted by the supervisor) declares its
entities again, which sends nothing new and keeps delivering commands. When the runtime shuts down it
publishes `offline` and disconnects cleanly. The owner can also come from the environment when the run starts
(`mqtt_from_env`: the `MQTT_*` variables when `MQTT_HOST` is set, otherwise the Supervisor's broker when `SUPERVISOR_SOCKET`
or `SUPERVISOR_TOKEN` is set; `mqtt_from_supervisor`: always the Supervisor's). The Supervisor is asked again, after the reconnect backoff,
while the answer can change (not reachable, slow, 5xx, 400 "Service not enabled" because the broker app has not started);
a missing token, a 403, an unreadable answer, TLS this build lacks and a wrong environment end the setup at once. The
automations start after the setup under `Required` (a broker that is not there yet is waited for); under `Optional` they start at once as soon as the first answer is one that waiting can change, the setup goes on beside them with the same backoff, and until it has succeeded `ha.mqtt()` says `MqttUnavailable::Starting` (an automation that returns it is restarted by the supervisor as usual and then gets the entities); the restart does not wait for its backoff once the setup has ended, and `ha.mqtt_settled().await` waits for the setup (`mqtt_opt()` can be `None` until then). If the client ends while the runtime runs (the broker refused the
credentials, which is fatal for `crabode-mqtt`), or the setup ended at once, what happens is the `MqttPolicy`: with `Required`
(the default) `run` ends with `RunError::Mqtt` (or `RunError::MqttSetup`), like a rejected token; with `Optional` the runtime
logs an error and runs on without MQTT, `ha.mqtt()` says why not, and an automation that was running and then sees its command
stream end has to return an error to be started again. A broker that is only away is waited for. Without `.mqtt(..)` the call `ha.mqtt()` is an `Err(MqttUnavailable::NotConfigured)` (and `Ha::mqtt_opt()` is an `Option` for an automation that can do without), not a
panic: it is a mistake in the program's setup, and `?` puts it into the log like any failure of an automation. Without
the feature the method does not exist. There is no call limit for MQTT.

**WebSocket commands.** `ha.command(..)` sends a typed command that only reads (also in dry-run mode),
`ha.act(..)` one that does something (only logged in dry-run mode; its context counts as the program's own),
`ha.subscribe_to(..)` a typed subscription that only watches (`Observes`); `fire_event`, `execute_script` and
`render_template` are shortcuts. They count against the call limit, except subscriptions. `RuntimeBuilder::entities`
limits the states to some entities or a filter; `sun.sun` is always kept, and a read of an entity left out warns once.
The client's `Context` is the runtime's `state::Context`; its `TargetSelector` is the wire form that the runtime's
typed `service::Target` converts into.

**Escape hatches.** Raw `call` and `subscribe` (`ha.client()`).

**Triggers of Home Assistant as a stream (implemented).** What only Home Assistant's own trigger engine knows (a
device trigger such as `samsungtv.turn_on`, a `webhook`, an `event`, a `zone`, an `mqtt` trigger) is reached with
`subscribe_trigger`. `ha.triggers(config).await` takes anything that serialises to the trigger configuration (one
trigger or a list, as in an automation; `ha.triggers_with_variables` adds `variables`) and returns a `Triggers`
once Home Assistant has accepted the subscription. `triggers.next().await` is the next `Firing` (or a `Lagged` where
firings were dropped, see "Queues" under Client): the `variables`
Home Assistant sends (with `trigger`: `platform`, `entity_id`, `description`, `id` have accessors, `get` reads any
other field) and the context if there is one. Tried against a real Home Assistant (2026.12, `crates/crabode-runtime/tests/real_home_assistant.rs`):
a `state` trigger gives `platform: "state"`, `entity_id`, `description: "state of input_boolean.test_flag"`, `from_state` and
`to_state` (whole states), `for`, `attribute`, `alias` (null) and an `id` that is the position as text (`"0"`) when the
configuration has none; the context is the one of the change of state. Like the waits, `next` never returns once the generation has ended;
`next_or_end` and the `Stream` impl return `None` instead. Dropping the stream unsubscribes. A firing is an edge,
and only a live one, like a `Change`: what fired while the program was not subscribed (before the subscription,
or while it was disconnected) is never replayed, so an automation reads what matters as a state. The command needs
an **admin** token; `TriggerError` says whether it was not allowed (`unauthorized`, with the hint to use an admin
token), the configuration was refused (Home Assistant's code and message, `invalid_format` for a trigger that does
not validate), or the connection ended.

**Typed triggers.** A builder per platform writes the configuration (`StateTrigger::of(PORCH_MOTION).to("on")
.for_at_least(..)`, `NumericStateTrigger::above(ATTIC, 28.0)`, `TimeTrigger::at(..)`, `EventTrigger::of(..)`, and the
others), in the legacy form `trigger: <platform>` that every supported release takes; `Trigger` holds any of them, or
JSON, for a list of different platforms. A state trigger's `to` and `from` take text, or the status of the handle's
domain (`AlarmControlPanelStatus::Triggered` only for an alarm panel). Conditions are not trigger words: a `Condition`
is evaluated by the program, a trigger by Home Assistant. A firing has a view per platform (`firing.state_change()`,
`event()`, `time()`, `zone()`, `calendar()`, `mqtt()`, …) that reads what Home Assistant sends, recorded from both
supported releases; `trigger()` and `get` stay for the rest. `FakeHa` fires the triggers whose source it has (states,
events, its clock) by itself, in the shapes recorded from Home Assistant; a webhook and an MQTT message come from the
test (`run.webhook`, `run.mqtt_message`), and any other trigger is fired by hand (`fire_trigger`).

## Generator

**Two steps.** `fetch` reads the states, the entity, device, area, floor and label registries, `get_services`
and the English service translations (`frontend/get_translations`, category `services`: Home Assistant sends
the names and descriptions of most services there and not with `get_services`), and writes a snapshot file.
`generate` reads only that file: it is offline and deterministic (sorted, stable formatting), so a diff of the
generated file shows exactly what changed in Home Assistant. Both files are meant to be committed next to the
automations; builds need neither Home Assistant nor a token. A fetch while Home Assistant is still starting is
refused: entities whose integration has not loaded yet have no states.

**The library does what the command does.** The command is a thin layer: `fetch::fetch_snapshot` (fetch, convert,
merge with the previous snapshot), `Snapshot::read`/`write` (the file, written whole or not at all),
`generate::generate` and `generate::write` (the folder: which files are the generator's, what changes, the
writing; `WriteMode::Check` changes nothing), and the summaries (`Snapshot::summary`, `Generated::summary`,
`Warning::summarize`). A tool of a user's own (a `cargo xtask`) takes the same steps and does not copy them.
`fetch_snapshot` takes the access token only to look for it: a snapshot is meant to be committed, so it is
refused (`FetchError::TokenInAnswers`, `TokenInSnapshot`) when the answers or the merged result contain the token.

**The snapshot holds schema, never live values.** Entity ids, names, areas, device classes, units, supported
features and the *keys* of attributes with the JSON type of their value. State values and attribute values
(which can contain locations, network names and the like) are never written, with one exception: attributes
that describe what an entity accepts, such as option lists, min/max/step and supported modes. These are a
fixed table **by domain** (`CAPABILITY_ATTRIBUTES` in `crabode-codegen`), because the same name means different
things elsewhere: `mode` is how a `number` is entered and what a `humidifier` is doing right now. Further:

- The state is not looked at. Whether an entity's state is a number, a time or text is derived from its
  domain, device class, unit and state class.
- Attribute keys are kept only when they are plain identifiers (`[a-z][a-z0-9_]*`). Some integrations use
  dates, names or addresses as keys.
- Devices are not stored. An entity keeps the id of its device, and the area of the device is resolved onto
  the entity.
- Service descriptions are kept: names, descriptions, defaults, selectors, targets and filters, including the
  texts a user wrote for their own scripts. Examples of field values are not.
- Everything is sorted by key, the fields of a service too.

**A snapshot is merged with the one before it.** What an entity reports depends on the moment: a light that is
off has no brightness, an unavailable device has almost nothing, an integration that failed to load has no
state at all. So that the committed file does not flap, a new snapshot is merged with the previous one
(`--previous`, by default the file that is about to be overwritten; `--fresh` starts over). For an entity that
is in both with the same integration: attribute keys are the union; a known type is not replaced by `null`, and
two different types become `mixed`; a capability that is missing now is kept; an option list with the same
values keeps its order; an entity without a state keeps what its state said last time. An entity that no longer
exists is gone. The merge depends only on the two snapshots.

**Output.** A folder of modules that belongs to the generator, mounted with `mod generated;` anywhere in a
crate (paths inside it are relative, and the runtime is named `::crabode`, the umbrella crate, unless `--runtime-crate` says
otherwise). Entities, areas, floors, labels and services are implemented.

```rust
// entities.rs
pub mod light {
    use ::crabode::entity::Light;

    /// Porch · `light.porch` · area: Porch
    pub const PORCH: Light = Light::new("light.porch");

    /// Every entity of the `light` domain, in the order of this file.
    pub const ALL: &[Light] = &[PORCH];
}
pub mod sensor {
    /// Attic temperature · `sensor.attic_temperature` · area: Attic · temperature, °C
    pub const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");
    pub const ALL: &[EntityId] = &[ATTIC_TEMPERATURE.id()];
}

// areas.rs
/// Porch · area `porch` · floor: Street level
pub mod porch {
    pub const AREA: AreaId = AreaId::new("porch");
    pub const NAME: &str = "Porch";
    pub mod light {
        pub use super::super::super::entities::light::PORCH;
        pub const ALL: &[Light] = &[PORCH];
    }
}

// floors.rs, labels.rs (when the home has any)
pub const STREET_LEVEL: FloorId = FloorId::new("street_level");

// entities.rs, a domain the runtime has no handle type for: it gets its own, in one line
pub mod camera {
    ::crabode::define_handle!(pub Camera, "camera");

    /// Porch camera · `camera.porch` · area: Porch
    pub const PORCH: Camera = Camera::new("camera.porch");
    pub const ALL: &[Camera] = &[PORCH];
}

// services.rs: a struct per service is the whole call, its target and its fields
pub mod light {
    /// Turn on light · `light.turn_on`
    pub struct TurnOn { /* the target, and an Option<T> per optional field */ }
    impl TurnOn {
        /// `target`: entities of the domain `light`, or areas, floors and labels.
        pub fn new(target: impl service::TargetFor<Self>) -> Self;
        /// Brightness · 0–100 %
        pub fn brightness_pct(mut self, value: impl Into<f64>) -> Self;
        pub fn flash(mut self, value: TurnOnFlash) -> Self;
    }
    impl service::Service for TurnOn { /* DOMAIN, SERVICE, RESPONSE, target(), data() */ }
    impl service::Accepts<entity::Light> for TurnOn {}
    impl service::Accepts<entity::EntityId> for TurnOn {}
    pub enum TurnOnFlash { Long, Short }
}
pub mod camera {
    impl service::Accepts<super::super::entities::camera::Camera> for Snapshot {}
}

// prelude.rs: `use generated::prelude::*;` makes a service a method of its handles
pub trait LightExt: service::AsTarget<Kind = entity::Light> {
    fn turn_on(&self) -> super::services::light::TurnOn { .. }
}
impl<__T: service::AsTarget<Kind = entity::Light> + ?Sized> LightExt for __T {}
pub trait CameraExt: service::AsTarget<Kind = super::entities::camera::Camera> { .. }

// in an automation
light::PORCH.turn_on().brightness_pct(50).transition(0.5);
[light::PORCH, light::STUDIO_CEILING].turn_off();
self.lights.turn_off();                       // a `Vec<Light>` field, behind `&self`
camera::PORCH.snapshot("/config/www/porch.jpg");
```

- `mod.rs` declares the modules, marks them `#[rustfmt::skip]` and excuses generated code from the lints of
  the crate it is mounted in. Only `mod.rs` names the Home Assistant version, so an update of Home Assistant
  alone changes one small file. No file has a time or a path in it.
- `generate` writes a file only when its content changed (a file that differs only by `\r\n` line ends counts
  as unchanged; `text eol=lf` in `.gitattributes` keeps the bytes the same everywhere), removes generated files
  it no longer produces, and refuses a folder that holds anything it did not write. A generated file is a
  `.rs` file that starts with the generator's header, whatever its name. `--check` writes nothing and fails
  when a file would change. The header of every file says "Do not edit by hand; regenerate with
  `crabode-codegen generate`", or with the command of `Options::regenerate_command` for a tool of the user's own.
- The lints `mod.rs` allows are the ones generated code can set off: `dead_code`, `unreachable_pub`,
  `non_snake_case`, `clippy::module_inception`, `clippy::used_underscore_items`, `clippy::doc_markdown`,
  `rustdoc::bare_urls`, and for the services `clippy::too_many_arguments`, `clippy::wrong_self_convention`,
  `clippy::should_implement_trait`, `clippy::self_named_constructors` and `clippy::enum_variant_names`. An
  `allow` cannot override a `forbid` in the user's crate.
- The layout comes from one exact version of `prettyplease`: a new version of the generator may reflow the
  files.
- Handle types (`Light`, `Switch`, `Climate`, `MediaPlayer`, `Sensor`, `BinarySensor`, `Select`, …) with typed
  state and attributes are hand-written in the runtime for the common domains. Every other domain gets a
  handle type of its own in its `entities` module, made by the runtime's `define_handle!` macro (one line
  per domain): `Copy`, checked against its domain when a constant is evaluated, with the state read as
  text. Its name is the domain in upper camel case (with a number when a constant next to it has that
  name). A domain that a service is aimed at has its module and its type also when no entity is in it. So
  every domain is checked: a service for water heaters does not take a humidifier, and every domain's own
  services are methods of its handles. `GenericEntity` remains in the runtime as the handle for an id of
  any domain, known only at run time; generated code does not use it. Entities and services are generated.
- A sensor is a `Sensor<f64>` when the snapshot says its state is a number, a `Sensor<Timestamp>` with the
  device class `timestamp`, and a `Sensor<String>` otherwise. Because sensors are of several types, the `ALL`
  of a `sensor` module is a list of entity ids, always, so that its type does not change when a sensor is
  added.
- An entity belongs to an area module through its own area or its device's. Entities without an area are only
  under `entities`.
- A service is a struct that is the whole call. `new` takes the target and the required fields (in the
  order of their keys); every optional field is a method of its name. A service without a target has no
  target argument, and `Default` when it requires nothing. What is sent is always the key Home Assistant has
  for the field, whatever the method had to be called.
- Targets: a service gets `Accepts<Handle>` for every domain its target is restricted to (the runtime's
  handle type or the domain's own), and `Accepts<EntityId>` for everything untyped (entity ids, areas,
  floors, labels, a `Target`). No restriction by domain gives an `Accepts` for every `Entity`.
  Restrictions by integration and by device class cannot be checked and are mentioned in the doc
  comment. What an entity must support (the `supported_features` of the target's filter, and the
  `filter` of each field: features or colour modes) is `fn requirements` of the service, checked at run
  time against the states before the call is sent (see "Service calls"). A target is a handle, a list of handles of one type (array, slice or
  `Vec`, owned or by reference), an id or a `Target`; it names every entity once, in the order they came.
- A *field* that takes an entity takes one of any domain, also when its selector names a domain. That is
  a known gap; the doc comment of the field says which domain Home Assistant expects.
- A service that is aimed at exactly its own domain is also a method of the handle and of every list of
  such handles, through an extension trait per handle type in `prelude` (`LightExt`, `CameraExt`). The
  methods take `&self` (the runtime's `AsTarget` is implemented for a handle and for a slice of handles),
  so they work on a list that is only borrowed. Required fields are arguments of the method. A name that
  a handle or a list has already (`id`, `new`, `len`, `clear`, …) gets a trailing `_` and a note. The
  conditions count: `is`, `unavailable` and the others of every handle in every domain, and those of one
  domain's handle type in that domain only, so a service `light.on` would be `on_()` while `lock.open`
  stays `open()` (only a cover has `open()` as a condition). The generator has a copy of the runtime's
  table (`condition::DOMAIN_CONDITIONS`), and a test holds the two together.
- Selectors to Rust:

  | Selector | Type | Sent as |
  |---|---|---|
  | `boolean` | `bool` | |
  | `number` | `f64`, whatever the step (takes `impl Into<f64>`: `2` and `0.5`) | a whole number as an integer (`50`, not `50.0`), another as it is, NaN and the infinities as `null` |
  | `text`, `template`, `icon`, `theme`, `state`, `attribute`, `config_entry`, `device`, `conversation_agent`, `assist_pipeline`, `addon`, `app`, `automation_behavior`, `backup_location`, `device_class`, `file`, `language`, `country`, `serial_port`, `state_class`, `statistic`, `unit_of_measurement` | `String` (takes `impl Into<String>`) | |
  | `select` | a generated enum `<Service><Field>` | the value of the option |
  | `select` with `custom_value`, without options, or with options that are not text | `String` | |
  | `entity` | `EntityId` (takes `impl Entity`) | the id |
  | `area`, `floor`, `label` | `AreaId`, `FloorId`, `LabelId` | the id |
  | `target` (as a field) | `Target` (takes `impl IntoTarget`) | the target object |
  | `color_rgb` | `Rgb` (takes `[u8; 3]`, a tuple or an `Rgb`) | `[r, g, b]` |
  | `color_temp` | `u32`, unit in the doc comment | |
  | `duration` | `std::time::Duration` | `{hours, minutes, seconds, milliseconds}` |
  | `duration` with `allow_negative` | jiff's `SignedDuration` | the same object, every part negative for a negative duration |
  | `time`, `date`, `datetime` | jiff's civil `Time`, `Date`, `DateTime` | `06:30:00`, `2026-01-05`, `2026-01-05 06:30:00` |
  | `constant` | a method without an argument | the constant |
  | `object`, `action`, `condition`, `trigger`, `location`, `media`, no selector | `serde_json::Value` | as it is |
  | any other kind | `serde_json::Value`, and a note | as it is |

  With `multiple: true` the text kinds, `select`, `entity`, `area`, `floor` and `label` are a `Vec` and take
  any iterator. Ranges, units, the section and `advanced` are in the doc comment. Services of custom
  integrations go through the same path.

  The step of a `number` is not used: Home Assistant fills in a step of 1 on every number selector that
  has none, so it says how the field is shown, not what the service takes, and the type of a method must
  not change when an integration edits it. The negative form of a duration follows how Home Assistant's
  `time_period` validation reads the object (it adds the parts up); it has not been tried against a
  running Home Assistant.
- Names of services: the struct is the service id in upper camel case, a method is the field's key, an enum
  is `<Service><Field>`, a variant is the option's value in upper camel case. A keyword is a raw identifier
  (`r#type`); a method with a name the type has already (`new`, `target`, `data`, `clone`, …) and a type
  with a name the module uses itself (`Option`, `String`, …) get a trailing `_`; names that are then the
  same get a number. Every such change is reported.
- Names: a constant is the object id in upper case (`sensor.cellar__humidity` is `CELLAR__HUMIDITY`, so two
  ids are never one name). A leading digit gets `_` in front; an entity called `all` becomes `ALL_`, because
  `ALL` is the list of its module; a module named like a Rust keyword is a raw identifier (`areas::r#box`);
  characters that cannot be in a name become `_`; a name longer than 80 characters is cut off; names that are
  then the same get `_2`, `_3`, …, and an id that needed no change always keeps its plain name. Every such change is reported. Disabled entities are
  skipped, hidden ones are kept (and say so in their doc comment).
- Friendly names are free text. In a doc comment they are put on one line with Markdown escaped; the code is
  built as tokens, so a name cannot end a comment or a string.
- An entity that disappears from Home Assistant disappears from the next `generate`; the build then fails at
  every place that used it.

## Testing

- `crabode-client` is tested against a real WebSocket server running inside the test.
- `crabode-mqtt`'s `testing` feature provides `FakeBroker` (see MQTT), the same idea for the broker. For entities it
  also has `retained_json` (a retained config as JSON), `all_retained` and `forget_retained` (a restart of a broker
  without persistence: combine with `drop_connection`). The tests of the entities check the config of every kind
  byte for byte, availability, state that is not repeated, commands including malformed ones, restored state,
  republishing after a broker restart, custom topics, removal, declaring twice, and dry run. The runtime's tests
  (`tests/mqtt.rs`, feature `mqtt`) use `FakeHa` and `FakeBroker` together: one live and one dry-run automation,
  a new generation, an automation restarted by the supervisor, shutdown and a refused login.
- `crabode-runtime`'s `testing` feature provides `FakeHa`, which speaks the same protocol over an in-memory
  connection, so an automation under test runs through the real code path: `set_state` / `remove` (several in
  one frame with `batch`), restored-only entities, recorded `call_service` calls with a scriptable answer or a
  handler that changes states, `drop_connection`, `refuse_connections`, `stop_answering`, `restart` and
  `finish_startup`, on tokio's paused clock so "for two minutes" takes no time. The fake has a clock of its own
  that follows tokio's from a date the test chooses (`set_time`, `set_local_time`): it stamps the states, and
  automations read it through `ha.now()`, so "the sensor is 37 hours old" and "every day at 09:00 across the
  change to summer time" are set up exactly. What an entity can do is kept through every state it is given, as
  in Home Assistant (`set_supported_features`, `set_supported_color_modes`, `set_capability`; `Scenario::supports`
  and `color_modes` in the kit), so a test of a call the entity cannot do fails as it would at home. `FakeHa::settle` lets everything
  react (it moves the clock by 1 ms). It also plays `subscribe_trigger`: `trigger_subscriptions` shows what was
  subscribed, `fire_trigger` (by configuration), `fire_trigger_at_all` and `fire_trigger_with` (any selection, with
  a context) send firings, `refuse_next_trigger_subscription` plays "not an admin" and "invalid trigger", and
  `wait_until_subscribed_to_triggers` waits for the automation; subscriptions end with their
  connection. A property-style test checks that the real cache follows the fake's frames to exactly the states that
  were set.
- `testing::within(limit, future)` guards against hangs. On the paused clock a future that loops without ever
  really waiting keeps time from moving, so no `tokio::time::timeout` fires and the test hangs for good. `within`
  fails the test (naming the call site) if the future takes more than `limit` of virtual time, and a plain
  `std::thread` watches the real clock: after 20 real seconds (`within_real` sets another) it prints which `within`
  hung and ends the test process with exit code 101. The thread is disarmed when the future completes or is
  dropped. The tests of the call limit use it, and the `FakeHa` docs show it.
- `crabode-testkit` (`crabode::testkit` with the feature `testing`) is the layer above `FakeHa` and `FakeBroker` for tests of automations (its README is the guide). A
  `Scenario` (typed starting states, `devices_obey`, faults, the store, dry-run, MQTT) is started into a `Run`.
  The rules: the clock must be paused and only `advance` moves it; every action ends with one settle (a
  millisecond on the paused clock, then the tasks that tick woke); service calls are recorded with their time and checked in order
  and exactly against the typed builder (`expect_call` means "exactly these"; `expect_next_call` takes one);
  the log is captured per thread as data (a second `Run` on one thread is refused); `finish` fails for any
  call, WARN/ERROR line, dry-run call or non-retained MQTT message that nobody expected, and a `Run` dropped
  without `finish` fails loudly. Retained MQTT messages (discovery, state) are never listed. A failure prints
  what was expected, what happened, a note for an automation that panicked, failed or returned, and the
  timeline. A real-time watchdog (`HangGuard::arm_with_report` in `crabode-runtime`) ends a test whose automation
  never waits, with a report. Randomness inside an automation (`select!` without `biased;`) is outside what the
  kit can control and is documented as a rule. `Toggles` (in `crabode-runtime`, set by `define_handle!(.., toggles)`,
  which the generator uses for on/off domains) decides which handles accept `on()` and `off()`.
- The generator is tested with a fictional fixture home and snapshot tests; the generated fixture code must
  compile. A small home (`tests/fixtures/compile`, generated once naming `::crabode` and once
  `::crabode_runtime`) is mounted by `compile_fail` doctests of the crate: a misspelled entity, an entity of
  the wrong domain, a field of the wrong type, a choice that is not one, an unknown field and a required field
  left out do not compile, each next to a twin that does. Doctests, not `trybuild`: no dependency, no expected
  compiler output to keep in step with the Rust versions, and nightly checks the error code.
- Generation time grows in line with the size of the home (`tests/scale.rs`, ignored: about 0.1 s per thousand
  entities with a hundred services, in release); names that the generator has to tell apart are numbered in
  linear time.

## Rules for this repository

See [CONTRIBUTING.md](../CONTRIBUTING.md).

## Credits

The generation model (cancel everything on connection loss, start fresh) and the split between "not sent" and
"outcome unknown" follow ideas described by the `hauto` project (MIT). No code is copied from it.
