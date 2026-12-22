# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2026-12-22

A higher minimum Rust and a faster MQTT client. No API changes: code written for 0.1.4 compiles as it is with
Rust 1.96 or newer. Supports Home Assistant 2025.12 to 2026.12, as 0.1.4 does.

### Changed

- All crates need **Rust 1.96 or newer** (1.89 before).
- `crabode-runtime`: the compiler says what to use instead when something that is not a `Connector`, an
  `AsTimestamp`, a `StateWord` or `Entities` is given where one is needed: `.connector("http://…")` points to
  `connect_to`, and `ha.sleep_until("07:00")` to `wait_for_time`.
- The documentation and the book write whole minutes and hours as `Duration::from_mins` and `from_hours`.

### Fixed

- `crabode-mqtt`: a burst of messages from the broker, such as the retained ones after a subscription, is read in
  time proportional to its size. Every message used to move all that came behind it, so the time grew with the
  square of the burst.

## [0.1.4] - 2026-12-21

The crabode book, a user guide from an empty project to a tested automation running live, published at
https://jacob-steentoft.github.io/crabode/. The code of the crates is that of 0.1.3; their READMEs now lead to the
book. Supports Home Assistant 2025.12 to 2026.12, as 0.1.3 does.

### Added

- `crabode`: the crabode book, a user guide with tested listings (`book/`, built with mdBook and published with each
  release at https://jacob-steentoft.github.io/crabode/): a tutorial, one chapter per part of the runtime, the test kit, MQTT entities, running a program, a
  cookbook of eleven recipes, a chapter for people who come from YAML automations, and appendices (glossary,
  compiler errors, cargo features, environment variables, supported versions, further reading). Every Rust
  listing is code of the crate `crabode-book-listings` (not published), compiled and tested with the workspace.

### Changed

- `crabode`: `docs/getting-started.md`, `docs/running-as-an-app.md` and `docs/migrating-tests.md` moved into the
  book, and the links to them lead there.

## [0.1.3] - 2026-12-21

Calendars and to-do lists are typed, and the answers of `calendar.get_events`, `todo.get_items` and
`weather.get_forecasts` are read into types. Triggers are typed too: a builder for each of the 15 core platforms and a
view of each kind of firing, recorded from real Home Assistant. The fake Home Assistant fires state, event and time
triggers by itself (see Changed for what that means for a test that fired them by hand). Supports Home Assistant
2025.12 to 2026.12, as 0.1.2 does.

### Added

- `crabode-runtime`: typed answers in a new module `answer`: `ha.calendar_events(CALENDAR, from, to)`,
  `ha.todo_items(LIST)` and `ha.forecasts(WEATHER, ForecastKind::Daily)` ask Home Assistant and read the
  answer into `CalendarEvent`, `TodoItem` and `Forecast` (also on `Caller`). They only read, so they are sent
  in dry-run mode too. `CalendarEvent::list_from`, `TodoItem::list_from` and `Forecast::list_from` read the
  answer of a call built by hand; an answer in another shape is `ServiceErrorKind::Unreadable`.
- `crabode-runtime`: typed handles and states for calendars and to-do lists: `Calendar` (`CalendarState`:
  whether an event is going on, and the current or next one) and `Todo` (`TodoState`: how many items need
  doing), with Home Assistant's conditions: `BINS.event_active()`, `SHOPPING.all_completed()`,
  `SHOPPING.above(3.0)`.
- `crabode-testkit`: `Scenario::calendar`, `todo_list` and `forecast` give the fake home its events, items and
  forecasts, which it answers with as Home Assistant does (the events of the time asked for, the items of a
  status, a refusal for a forecast kind it has not). A number is a to-do list's state word.
- `crabode-runtime`: typed triggers (`trigger`). A builder per platform: `StateTrigger` (and `AttributeTrigger`),
  `NumericStateTrigger`, `TimeTrigger`, `TimePatternTrigger`, `EventTrigger`, `HomeAssistantTrigger`,
  `SunTrigger`, `ZoneTrigger`, `TemplateTrigger`, `WebhookTrigger`, `MqttTrigger`, `TagTrigger`,
  `CalendarTrigger`, `ConversationTrigger` and `NotificationTrigger`, and `Trigger` for a list of different
  ones or a configuration in JSON. A state trigger's `to` and `from` take text or the domain's status
  (`StateWord`). Every builder and option is accepted by Home Assistant 2025.12 and 2026.12.
- `crabode-runtime`: a view per platform of a `Firing`: `state_change()` (the states before and after, read
  as any typed state), `time()`, `event()`, `tag()`, `zone()`, `sun()`, `calendar()` (the event as a
  `CalendarEvent`), `webhook()`, `mqtt()`, `conversation()` and `notification()`; `alias()` and `index()`;
  and `Firing::new` for tests.
- `crabode-runtime`: `FakeHa` fires subscribed triggers by itself, as Home Assistant does: `state` (with `for`),
  `numeric_state` (armed outside its range, with `for`), `event`, `tag`, `time` (a time of day, an
  `input_datetime` or a timestamp sensor, with an offset and weekdays) and `time_pattern`, in its own time zone
  and with the firings Home Assistant sends. `FakeHa::receive_webhook` and `receive_mqtt` play a request and a
  message for `webhook` and `mqtt` triggers.
- `crabode-testkit`: `run.webhook(id, json)` and `run.mqtt_message(topic, payload)`; `run.mqtt().publish`
  reaches Home Assistant's `mqtt` triggers too.

### Changed

- `crabode-codegen`: entities of `calendar` and `todo` get the runtime's handles, as the domains of 0.1.2 did:
  a calendar's state becomes `CalendarState`, a to-do list's `TodoState`.
- `crabode-runtime`: a test whose automation subscribes to a `state`, `numeric_state`, `event`, `tag`, `time` or
  `time_pattern` trigger now gets its firings from the fake itself; one that also fires them by hand gets them
  twice. `FakeHa::fire_trigger` takes any configuration that serialises, such as a builder.
- `crabode-testkit`: `fire_trigger` takes any configuration that serialises. An `input_datetime` shows the
  attributes Home Assistant gives it: `year`, `month`, `day`, `hour`, `minute`, `second`, `editable`, and
  `timestamp` for a time of day.

## [0.1.2] - 2026-12-21

Twelve more domains are typed: alarm control panels, water heaters, humidifiers and lawn mowers, and the values
`date`, `time`, `datetime`, `text`, `input_datetime`, `counter`, `schedule` and `zone`, each with Home
Assistant's own conditions and test-kit support. The crates only gain API; code generated again gets the
typed states for these domains (see Changed). Supports Home Assistant 2025.12 to 2026.12, as 0.1.1 does.

### Added

- `crabode-runtime`: typed handles and states for alarm control panels, water heaters, humidifiers and lawn
  mowers: `AlarmControlPanel`, `WaterHeater`, `Humidifier` and `LawnMower`, with `AlarmControlPanelState`,
  `WaterHeaterState`, `HumidifierState` and `LawnMowerState` and their statuses, attributes and feature flags.
  Their conditions follow Home Assistant's own: `ALARM.armed_away()`, `armed()`, `disarmed()`,
  `triggered()`; `BOILER.on()`, `mode_is(WaterHeaterMode::Eco)`; `DRYER.drying()`, `mode_is("boost")`;
  `MOWER.mowing()`, `docked()`, `error()`, and the others.
- `crabode-testkit`: the statuses as state words (`AlarmControlPanelStatus::ArmedAway`,
  `LawnMowerActivity::Docked`), `water_heater(mode)` with `.current()` and `.target()`, and with
  `devices_obey` the fake home carries out these domains' services.
- `crabode-runtime`: typed handles and states for values: `Date`, `Time`, `Datetime` (`DateState`,
  `TimeState`, `DatetimeState`, read as `jiff` dates, times of day and timestamps), `Text` (`TextState`), and
  the helpers `InputDatetime` (`InputDatetimeState`: its date, time or both), `Counter` (`CounterState`),
  `Schedule` (`ScheduleState`, with `next_event()`) and `Zone` (`ZoneState`: who is in it). Conditions as Home
  Assistant's: `VISITORS.above(5.0)`, `QUIET_HOURS.on()`, `ALLOTMENT.occupied()`, `unoccupied()`.
- `crabode-runtime`: `PresenceState::in_zones()` and `is_in_zone(zone)`, and the conditions
  `PERSON.in_zone(ZONE)` and `not_in_zone(ZONE)`, from the attribute `in_zones` (Home Assistant 2026.5 and
  later).
- `crabode-testkit`: values as state words (a `jiff` date for a `Date`, a time of day, a `Timestamp` for a
  `Datetime`, a number for a `Counter` or a `Zone`, text for a `Text` or an `InputText`; an `InputDatetime`
  takes a date, a time or a zoned date and time), a schedule is `on()` or `off()`, and with `devices_obey` the
  fake home carries out `set_value`, `set_datetime` and a counter's `increment`, `decrement` and `reset`.

### Changed

- `crabode-codegen`: entities of these twelve domains get the runtime's handles. After generating again, their
  state is the typed one: `ha.state(BOILER)` gives a `WaterHeaterState`, so a `.state()` text becomes
  `.mode()`, and likewise `.status()` and `.activity()`; `.raw().state` is the text. The old path
  `entities::water_heater::WaterHeater` still names the handle: every domain module now re-exports its
  runtime handle type (`pub use`). A `schedule`, `zone`, `counter`, `input_datetime`, `date`, `time`,
  `datetime` or `text` that was read as text gets its typed state the same way: `.state()` becomes
  `.value()`, `.date()` and the like, and `.raw().state` is the text.

## [0.1.1] - 2026-12-20

A Home Assistant app now reaches the Supervisor over the Unix socket the Supervisor gives it, in place of
the token over TCP that the Supervisor has deprecated. There are also streams without gaps, and small
additions to the test kit and the generator. Nothing breaks 0.1.0 code. Supports Home Assistant 2025.12
to 2026.12, as 0.1.0 does.

### Added

- `crabode`: `crabode::serde_json`, so a program that reads attributes or builds service data needs no
  `serde_json` dependency of its own.
- `crabode-mqtt`: `Subscription` is a `Stream`, and `Subscription::skip_lagged` reads it without its gaps.
- `crabode-mqtt`: `Commands::into_stream` (a `CommandStream`) and `Commands::skip_lagged`.
- `crabode-runtime`: `Watch::skip_lagged`; the view is read through `SkipLagged::get_ref`.
- `crabode-queue`: `SkipLagged::get_ref` and `SkipLagged::get_mut`, to reach the stream underneath.
- `crabode-testkit`: `Run::log_lines_at` and `LogCapture::lines_at`, the lines at one level.
- `crabode-testkit`: `Mqtt::command_by_id` and `Mqtt::state_by_id`, for an entity the automation makes
  for itself and the test has no handle for.
- `crabode-codegen`: `WriteError::NoParent`, when the output folder and its parent are both missing.
- `crabode-client`: `Client::connect_unix_with`, the WebSocket API over a Unix socket, and
  `Client::connect_to_supervisor_with`. A server that says `auth_ok` without asking for a token, as Home
  Assistant does on its Unix sockets, is accepted.
- `crabode-client`, `crabode-runtime`: `SUPERVISOR_SOCKET_VARIABLE`, and `env::HomeAssistant::SupervisorSocket`
  (Unix).
- `crabode-mqtt`: `MqttService::fetch_from_socket`.

### Changed

- `crabode-mqtt`: `supervisor::ServiceError` is renamed `supervisor::SupervisorError`, so it is not taken
  for the runtime's `ServiceError` of a failed service call. The old name stays as a deprecated alias.
- `crabode-codegen`: `generate::write` reports a missing parent folder as `WriteError::NoParent`, naming
  that folder, instead of an `Io` error about the output folder.
- An app reaches the Supervisor over its Unix socket in `SUPERVISOR_SOCKET` when it has one (Supervisor
  2026.11 and later), instead of over TCP with `SUPERVISOR_TOKEN`, which the Supervisor has deprecated:
  `Client::connect_to_supervisor`, `RuntimeBuilder::connect_to_supervisor`, `connect_from_env`,
  `mqtt_from_env`, `mqtt_from_supervisor` and `MqttService::fetch`. The token stays the way where there
  is no socket.
- `crabode-runtime`: Home Assistant's time zone `UTC` needs no time zone database, and the warning for a
  missing one says that a container may lack its `tzdata` package.

## [0.1.0] - 2026-12-19

The first release. Write Home Assistant automations in Rust: typed entities and services, waits and timers,
a runtime that keeps them running, tests on a paused clock, and entities of the program's own over MQTT.

Needs **Home Assistant 2025.12 or newer** (a year of monthly releases: the newest and the 12 before it; CI
runs against the oldest and the newest) and **Rust 1.89 or newer**. The crates are 0.x: a minor release may
break the API and says so here.

### `crabode`

- The crate to depend on: re-exports the runtime, the client and, with features, MQTT and the test kit,
  and has a `prelude` and runnable examples.
- Features: `mqtt` (entities of the program's own), `testing` (the test kit `crabode::testkit` and
  `FakeHa`, for `[dev-dependencies]`), `rustls` (`https://`, `wss://` and MQTT over TLS). None is on by
  default.

### `crabode-runtime`

- A local copy of all states, kept current over one subscription; typed entity handles per domain and typed
  states.
- Conditions and waits ("off for at least two minutes"), Home Assistant's own triggers, a cooldown, the wall
  clock in Home Assistant's time zone, sunrise and sunset.
- Service calls as data, a dry-run mode, a rate limit, a check of the features a device supports, and what is
  known about delivery when a call fails.
- A supervisor that restarts an automation that fails and starts them all again when Home Assistant
  reconnects; a small file store for what must survive a restart.
- `testing::FakeHa`: a fake Home Assistant that speaks the WebSocket protocol in memory.

### `crabode-client`

- The WebSocket API client and nothing else: connect, authenticate, send typed commands, subscribe. It does
  not reconnect and keeps no state. Connects to the Supervisor's proxy when run as an app.
- Failures say what Home Assistant may have done, so the caller can decide whether repeating a command is safe.
- Optional TLS with rustls (`rustls`).

### `crabode-mqtt`

- An MQTT 3.1.1 client that survives reconnects and broker restarts, with a last will, retained messages
  and QoS 0 and 1.
- Typed entities announced by MQTT discovery, each on its own or as components of one device: sensors,
  switches, selects, numbers, buttons, texts, thermostats, lights, covers, fans, locks, valves, sirens, alarm
  panels, humidifiers, water heaters, vacuums, lawn mowers, update, notify, device trackers, cameras, images,
  scenes, events, device triggers, tags, and date and time entities.
- `testing::FakeBroker`, a broker that speaks the real protocol in memory; optional TLS (`rustls`).

### `crabode-testkit`

- Scenarios for automations: set up states, move the paused clock, say exactly which service calls must have
  happened (and nothing else), read the log as data, with failure messages that say what happened.
- Fakes for Home Assistant and, with the feature `mqtt`, for the MQTT broker.
- Reached as `crabode::testkit` through the feature `testing` of `crabode`, which also turns on the kit's
  `mqtt` when `crabode`'s `mqtt` is on.

### `crabode-codegen`

- The `crabode-codegen` command and library: `fetch` a snapshot of your Home Assistant (read-only; it refuses
  to store the access token), `generate` typed Rust from it. The same snapshot always gives the same bytes.
- One constant per entity, grouped by domain and by area; a type per service with its fields checked by the
  compiler; the services as methods of the handles.

### `crabode-queue`

- The bounded queue behind every stream: a send never blocks the connection, and a slow reader is told how
  much it missed (`Lagged`). Programs meet it through the other crates.

[Unreleased]: https://github.com/Jacob-Steentoft/crabode/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/Jacob-Steentoft/crabode/compare/v0.1.4...v0.2.0
[0.1.4]: https://github.com/Jacob-Steentoft/crabode/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/Jacob-Steentoft/crabode/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/Jacob-Steentoft/crabode/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/Jacob-Steentoft/crabode/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/Jacob-Steentoft/crabode/releases/tag/v0.1.0
