# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

Nothing is published yet.

### Changed

- `crabode-codegen`: **breaking.** `generate::Options` is `#[non_exhaustive]`; make one with `Options::default()` and
  `with_runtime_crate` / `with_regenerate_command`. `generate::GenerateError` is `#[non_exhaustive]` and has a new variant,
  `RegenerateCommand`. `fetch::FetchError` has five new variants (`NotRunning`, `UnexpectedShape`, `TokenInAnswers`,
  `TokenInSnapshot`, `Unreadable`).
- `crabode-codegen`: the header of every generated file reads "Do not edit by hand; regenerate with
  `crabode-codegen generate`" (it said "Do not edit: run crabode-codegen generate", which read as if running the
  command were the way not to edit) and is written in one place. The generated `mod.rs` no longer names the
  command-line option for the runtime crate. Generated files change by that line.
- `crabode-codegen`: the command `fetch` reads the previous snapshot before it connects, so a snapshot that cannot
  be used no longer costs a fetch.
- `crabode-codegen`: a service field whose `filter` is not read whole (a feature that is not a number, an attribute
  whose values are not all text) is no longer checked with the half that was understood; the frontend shows such a
  field when either half matches, and Core checks no field.
- `crabode-codegen`: the selectors `app`, `automation_behavior`, `device_class`, `file`, `serial_port`,
  `state_class` and `unit_of_measurement` are text, and `choose`, `numeric_threshold` and `qr_code` are JSON, without
  a note: Home Assistant 2026.12 registers all of them.
- `crabode-codegen`: the crate documentation is the README, which has a map of the modules, a features table and
  links; every public async function has `# Cancel safety`, and the items a user reaches for first have examples that run.
- `crabode-runtime`: `spawn_each` aborts the other tasks on the first error and when its future is dropped;
  an empty iterator returns `Ok(())` at once.
- `crabode-runtime`: `connect_from_env` prefers an explicitly set `HASS_SERVER` (with its own token variables)
  over `SUPERVISOR_TOKEN`, and logs at info which source it chose. `mqtt_from_env` likewise prefers `MQTT_HOST`.
  A `SUPERVISOR_TOKEN` that is not UTF-8 is `BuildError::SupervisorTokenNotUtf8`.
- `crabode-runtime`: transient failures while fetching the Supervisor's MQTT service (I/O, timeout, 5xx,
  "Service not enabled") are retried with the reconnect backoff; the others are final. Under `MqttPolicy::Required`
  the automations wait for the setup. Under `MqttPolicy::Optional` they start at once and the setup goes on in the
  background; until it has succeeded `Ha::mqtt()` answers the new `MqttUnavailable::Starting`. An automation that
  failed with it is started again as soon as the setup ends (logged at info), and the new `Ha::mqtt_settled()`
  waits for the setup; `mqtt_opt()` can be `None` until then.
- `crabode-runtime`: a last-updated time of `0` in an added state, and a `lc`/`lu` of `0` in a change, count as
  absent, as in Home Assistant's JavaScript client.
- `crabode-runtime`: `RuntimeBuilder::caller_options` keeps the choice made with `dry_run`/`dry_run_except`; a `DryRun` mode in the options acts like `dry_run(true)` (an automation named by `dry_run_except` or `dry_run_for` still decides for itself), `Live` changes nothing.
- `crabode-runtime`: the documentation says a call is sent on its first poll; `# Panics` and `# Cancel safety`
  sections cover the public async items.
- `crabode-runtime`: `FakeHa::run_automation` panics when the fake refuses connections instead of waiting forever.
- `crabode-runtime`: `CRABODE_TESTKIT_REAL_TIME_LIMIT`: `0` and non-UTF-8 values panic naming the variable; a blank value is unset.
- `crabode-testkit`: `Scenario::starting_at` is `#[track_caller]`.
- `crabode-testkit`: depends on tokio with `macros` and `test-util`, so a project's tests need no `test-util` feature
  of their own for the paused clock (`tokio` itself is still a dependency of the project).
- `crabode-testkit`: the crate documentation is split by topic into the public modules `scenario`, `run`, `time`,
  `home`, `expect`, `show`, `log` and `mqtt`; the README keeps the first example, a map and the features. Every
  public async item has a `# Cancel safety` section. Everything is still re-exported at the crate root.
- `crabode-testkit`, `crabode-runtime`, `crabode-mqtt`: `Run::settle`, `FakeHa::settle` and `FakeBroker::settle` make one
  documented promise (1 ms on the paused clock, ready tasks run, eight scheduler turns for what the tick woke).
  `FakeHa::settle` now also gives those eight turns; it used to be the sleep alone.
- `crabode`: the README has reference links, a table of the features, links to the examples and an example that
  runs; the prelude documents what it leaves out and why; `connect`, `motion_light`, `morning_routine` and
  `mode_select` read where Home Assistant is with `connect_from_env` (`HASS_SERVER`, `HASS_TOKEN`), and `connect`
  shows `dry_run_except` and the Supervisor.
- `docs/getting-started.md` uses `connect_from_env` and `dry_run_except` (`LIVE_AUTOMATIONS`), and needs no
  `tokio` dev-dependency; its Rust blocks are marked as covered by `crates/crabode/tests/getting_started.rs`.
  `docs/migrating-tests.md` holds the table that was in the kit's README.

### Added

- `crabode-codegen`: `generate::write(dir, &Generated, WriteMode)` puts the generated files in a folder: it knows
  which files are the generator's, writes only those that changed (a file that differs only by `\r\n` counts as
  unchanged), removes the ones no longer produced and the leftovers of a killed run, refuses a folder that holds
  anything else, and returns a `WriteReport` (`changed`, `removed` with the reason, `unchanged`).
  `WriteMode::Check` changes nothing. Errors are `WriteError`. The command line tool uses it.
- `crabode-codegen`: `Snapshot::read`, `Snapshot::write` (atomic), `Snapshot::summary`, `Snapshot::new`,
  `Generated::summary` and `Warning::summarize`, which the tool had as private code.
- `crabode-codegen`: `fetch::fetch_snapshot(&Client, token, previous)` fetches, converts and merges in one call, and
  `fetch::snapshot_from_dump` does the second half for a dump that was already taken. Both refuse, with
  `FetchError::TokenInAnswers` or `TokenInSnapshot`, a result that contains the access token, because a snapshot is
  meant to be committed.
- `crabode-codegen`: `Options::regenerate_command` names the command that the header of the generated files gives for
  making them again, for a tool of the user's own.
- `crabode-codegen`: `compile_fail` doctests on generated code (a misspelled entity, an entity of the wrong domain, a
  field of the wrong type, an unknown field, a choice that is not one, a required field left out), and doctests
  that compile the same home against `::crabode` and against `::crabode_runtime`.
- `crabode-testkit`: `Run::expect_dry_calls` and `Run::expect_only_dry_calls`; the second says that nothing was
  sent and that no other dry-run call is left.
- `crabode-testkit`: `Mqtt::command(&handle, payload)`, `Mqtt::state_of(&handle)`, `Mqtt::config_of(&handle)` and
  `Mqtt::discovered(component, object_id)`, with the trait `mqtt::Owned` for the handles of
  `crabode_mqtt::entities` except `RawEntity`, `DeviceTrigger` and `TagScanner` (no state or command topic to
  address; use `Mqtt::retained` and `Mqtt::publish`). A handle is found by its own `discovery_topic()`, so two
  devices that both have a `select` called `mode` are told apart; `Mqtt::discovered` panics when several configs
  match. The topics come from the discovery config the program announced.
- `crabode-mqtt`: `FakeBroker::discovered_at(key)` reads the discovery config at the `discovery_topic()` of a handle
  (for a component of a device: the device's topic, a space and the component's id), and `FakeBroker::discovered`
  panics when several configs match platform and object id instead of returning the first (breaking in behaviour).
- `crabode-testkit`: `Run::log_lines_with`, and `expect_log`, `expect_warning` and `log_count` take several words
  (`["lamp", "room=hall"]`) as well as one (`log::Words`; implemented for `&str`, `String`, and slices, arrays and
  `Vec`s of either; matching is case-sensitive, and an empty list panics); `capture_log()` returns a `LogCapture`
  that collects the log in a test without a `Scenario` until it is dropped. It panics while a `Run` is alive on the
  thread, and `Scenario::start` panics while a capture is.
- `crabode-testkit`: `Scenario::mqtt_policy(MqttPolicy)` chooses what the runtime does when MQTT is gone for good
  (default `Required`), so a test can show that a broker that refuses the program's login mid-run is an ERROR in the
  log under `Optional` while the other automations keep running (`start` panics when a policy was set without
  `with_mqtt`); `MqttPolicy` is re-exported at the crate root,
  and `Mqtt::fake_broker` returns a borrow that outlives the `Mqtt`.
- `crabode`: the example `tested_automation`, a test of an automation with the kit, and a test for it.
- `crabode`: the crate that most programs depend on. It re-exports `crabode-runtime` under the same module
  names, adds `crabode::prelude` and `crabode::AutomationResult`, re-exports `crabode-client` as
  `crabode::client` and, with the feature `mqtt`, `crabode-mqtt` as `crabode::mqtt`. The features `mqtt`,
  `testing` and `rustls` are forwarded; none is on by default. Examples (a motion light, a morning routine,
  a select owned by the program, the connection setup) with a test for each.
- `docs/getting-started.md`, and a README for every crate, used as the crate documentation.
- `crabode-client`: the Home Assistant WebSocket API client: the protocol and nothing else; optional
  TLS through the `rustls` feature.
- `crabode-runtime`: the runtime for automations written as async tasks: the state cache, typed entity
  handles, conditions and waits, generations with a supervisor that restarts failing automations,
  service calls with dry-run mode and a rate limit, the wall clock in Home Assistant's time zone, a small
  persistent store, and the `testing` feature with `FakeHa`. The `mqtt` feature adds `Ha::mqtt()`.
- `crabode-codegen`: the generator and its command line tool: `fetch` takes a snapshot of a running
  Home Assistant and `generate` writes typed Rust for its entities, areas and services.
- `crabode-mqtt`: an MQTT 3.1.1 connection that survives reconnects, the program's own entities over MQTT
  discovery, and the `testing` feature with `FakeBroker`.
- `crabode-mqtt`: MQTT over TLS (`Tls`, cargo feature `rustls`, forwarded by `crabode`'s `rustls`): rustls with
  the `aws-lc-rs` provider, checked against the operating system's certificate authorities, your own
  (`Tls::with_ca_pem`) or a rustls `ClientConfig` (`Tls::with_config`; `rustls` is re-exported).
  `Box<dyn Connect>` and `Arc<C>` are connectors.
- `crabode-mqtt`: typed MQTT platforms beyond the first eight, each on its own and as a component of a
  device: `light` (Home Assistant's `json` schema), `cover`, `fan`, `lock`, `valve`,
  `event`, `device_trigger`, `siren`, `alarm_control_panel`, `humidifier`, `water_heater`,
  `scene`, `update`, `notify`, `tag` (`tag_scanner`), `date`, `time`, `datetime` (the last three
  with `jiff` values), `device_tracker`, `lawn_mower`, `vacuum`, `camera`, `image` (raw
  bytes) and `infrared` (emitter and receiver): every platform Home Assistant 2026.12 discovers
  over MQTT. The light's `basic` and `template` schemas stay raw, by decision.
- `crabode-mqtt`: `supervisor::MqttService`, the broker the Supervisor's Services API gives an app
  (`GET http://supervisor/services/mqtt`), with its connector (TLS when it says `ssl`) and `Options`.
- `crabode-runtime`: typed `supported_features` (`features`): a flags type per domain for the 24 domains that
  have `*EntityFeature` flags in Home Assistant 2026.12.2 (`LightFeatures`, `CoverFeatures`, …), which keeps bits
  it has no name for; `HasFeatures` for the handles of those domains; `supported_features()` on the typed states
  of lights, fans, thermostats, media players, covers, locks and vacuums, `RawState::supported_features`, and
  `StateCache`/`LiveStates`/`Ha::supported_features(handle)`. `LightState::supports_color_mode`,
  `supports_brightness`, `supports_color`, `supports_color_temp`. `define_handle!(.., features = ..)`.
- `crabode-runtime`: service calls are checked against what the entities support before they are sent.
  `Service::requirements` (a default method: nothing), `Requirement`, `ServiceCall::check_support`,
  `requirements`, `require` and `unchecked` (the way around), `Caller::with_states` (the runtime gives every
  automation's caller its states) and `ServiceErrorKind::Unsupported`, which names the entity, the field and what
  it lacks.
- `crabode-runtime`: `FakeHa::set_supported_features`, `set_supported_color_modes` and `set_capability`: kept
  in every state the entity is given. `crabode-testkit`: `Scenario::supports` and `Scenario::color_modes`.
- `crabode-codegen`: a generated service implements `requirements` from the `filter`s Home Assistant describes
  (`supported_features` of the target, `supported_features` and `attribute` of each field), and its doc comments
  name the features; a generated handle of a domain with flags gets `features = ..`.
- `crabode-testkit`: a test kit for automations: scenarios, time that moves only by `advance`, exact
  expectations on service calls.
- Licence `MIT OR Apache-2.0`, package metadata, a minimum supported Rust version (1.89), continuous
  integration, and `CONTRIBUTING.md`.
- Fuzzing: twelve `cargo-fuzz` targets in `fuzz/` for everything that parses bytes from a network or a file,
  built on every pull request and run weekly.
- `crabode-mqtt`: the owner of entities follows Home Assistant's birth message and publishes its configs and
  states again when Home Assistant starts (`EntitiesBuilder::birth_message` for a changed one).
- `crabode-mqtt`: `Origin` (`sw_version`, `support_url`), the full `Device` with `ChildDevice`, and
  `availability_sources` with `AvailabilityMode`.
- `crabode-testkit`: `Mqtt::restart_home_assistant` and `take_published_json`; `FakeBroker::home_assistant_restarts`,
  `pings` and `publishes_with_dup`.
- `crabode-client`: typed WebSocket commands in `command`, sent with `Client::send` and `Client::subscribe_to`.
- `crabode-client`: the markers `ReadOnly` (commands) and `Observes` (subscriptions) for what changes nothing.
- `crabode-client`: `Client::connect_to_supervisor`, which reads `SUPERVISOR_TOKEN`.
- `crabode-client`: `Refusal`, `ErrorCode` and `Translation`: Home Assistant's error code and translation fields.
- `crabode-runtime`: `Ha::command`, `act`, `fire_event`, `execute_script`, `render_template` and `subscribe_to`.
- `crabode-runtime`: `RuntimeBuilder::entities` and `LiveStates::start_with`, to follow only some entities.
- `crabode-runtime`: `FakeHa` answers the typed commands; `refuse_unknown_services`, `set_admin`, `place_in_area`.
- `crabode-testkit`: `expect_fired_event`, `render_template_as`, `fail_template`, `not_admin`, `only_services`.
- `crabode-queue`: the queue behind every stream that comes in, with `Lagged` for what a slow reader missed.
- `ClientOptions::queue_limit` (`crabode-client`), `Options::queue_limit` (`crabode-mqtt`) and
  `Scenario::queue_limit` (`crabode-testkit`); `Client::queue_limit`; `FeedEnd::Lagged`.
- `crabode-mqtt`: devices whose entities are announced together in one config (Home Assistant's device
  discovery): `Entities::device` and `DeviceEntities`, with the same builders. Removing a component, the whole
  device, and moving an entity that was announced on its own into its device, keeping its entity id and history.
- Conformance recordings: `FakeHa` is compared with answers recorded from Home Assistant 2025.12 and 2026.12,
  and `FakeBroker` with packets recorded from Mosquitto 2 (`tests/conformance.rs` and
  `tests/fixtures/conformance/` in `crabode-runtime` and `crabode-mqtt`). An ignored test in each records them
  again from a throwaway instance.
- `scripts/throwaway.sh`: a throwaway Home Assistant and Mosquitto in podman or docker, onboarded without a
  person, with a token and the MQTT integration; `scripts/real-world-tests.sh` runs every test that needs them.
  The CI workflow `Real world` runs both against the oldest and the newest supported Home Assistant.
- `crabode-mqtt`: the documentation of `Entities::date`, `time`, `datetime`, `infrared_emitter` and
  `infrared_receiver`, `LawnMowerCommand::Stop` and `VacuumBuilder::segments` says which Home Assistant they need;
  `docs/compliance.md` lists them under "Minimum versions".
- `crabode-client`: the example `long_lived_token`, which turns a short-lived access token into a long-lived one.
- `crabode-client`: `Client::shutdown`, which closes the connection and waits until it has ended (`close` and
  `closed` in one call), and `CallError::delivery` with the enum `Delivery` (`NotSent`, `Unknown`, `Refused`,
  `Done`): what is known of what Home Assistant did with a failed command, which decides whether sending it
  again is safe (a refusal with the code `timeout` is `Unknown`). `CallError::not_sent` and `CallError::outcome_unknown` are the same question as a `bool`.
- `crabode-client`: `Subscription::skip_lagged` and `TypedSubscription::skip_lagged`: the events alone, with each
  gap logged as a warning.
- `crabode-queue`: `SkipLagged` (re-exported by `crabode-client`, `crabode-runtime` and `crabode`; and `Receiver::skip_lagged`): a stream of `Result<T, Lagged>` read as a stream of
  `T`, with each gap logged once as a `tracing` warning; `Receiver` implements `Stream`.
- `crabode-client`, `crabode-queue`: the documentation of every public item has its `# Cancel safety`, the
  `connect*` functions their `# Panics`, and the items a user reaches for first an `# Examples` that runs
  (against `FakeHa` for the client). Every promise the compiler keeps has a `compile_fail` doctest with a twin
  that compiles. The READMEs are the crate documentation, with a map and a feature table.
- `crabode-mqtt`: `Entities::device_flat()`: the components of a device get the unique ids, entity ids and
  topics that the same entities have on their own, so an entity that moves onto a device keeps them. The choice
  is made for the whole device. `declare` refuses a second live entity of a platform with the same unique id,
  which Home Assistant would ignore.
- `crabode-mqtt`: `env::Broker`, `Broker::from_env(prefix)` and `from_lookup`: the broker's host, port, TLS flag,
  user and password (also `<prefix>_PASSWORD_FILE`) from environment variables (a value that is not UTF-8, an
  empty password file and a host with a port in it are refused), with `connector()` and `options()`.
- `crabode-mqtt`: `Delivery { NotSent, Unknown, Refused, Done }` (`#[non_exhaustive]`; an unknown variant is to be
  treated like `Unknown`) with `PublishError::delivery()`, `SubscribeError::delivery()` and
  `DeclareError::delivery()`, the same names and meaning as `crabode_client::Delivery`.
  `FakeBroker::withhold_acknowledgements(topic, bool)`.
- `crabode-mqtt`: `FakeBroker::discovered(component, object_id)`: an entity's discovery config as Home Assistant
  reads it, for entities of their own and for components of a device. `PublishError::outcome_unknown()`.
- `crabode-mqtt`: `# Cancel safety` on every public async function, `# Examples` on `Client::start`, `publish`,
  `subscribe`, `retained`, `shutdown`, `Entities` and its builders, `Tls` and `MqttService::fetch_from`, doctests
  that must not compile (typed state, typed mode, `#[non_exhaustive]` commands, a device without identifier, a
  `Subscription` that cannot be cloned) each with a twin that does, and a module map and feature table in the
  README, which is the crate documentation.
- `crabode-runtime`: the connection from the environment: `RuntimeBuilder::connect_to_supervisor`,
  `connect_from_env` (`SUPERVISOR_TOKEN` first, else `HASS_SERVER` with `HASS_TOKEN` or `HASS_TOKEN_FILE`) and
  `connect_from`, with the module `env` (`HomeAssistant`, `EnvError`); `BuildError::NoSupervisorToken`, which
  the supervisor does not retry.
- `crabode-runtime`: MQTT from the environment or the Supervisor (`RuntimeBuilder::mqtt_from_env`,
  `mqtt_from_supervisor`), and `MqttPolicy` (`mqtt_policy`): with `Optional` the program runs on without MQTT
  and says so in the log. `Ha::mqtt_opt()` is `mqtt()` as an `Option`; `RuntimeBuilder::mqtt` and `store`
  accept an `Option`.
- `crabode-runtime`: `RuntimeBuilder::dry_run_except(names)`: only the named automations are live. An unknown
  name fails `build()` with `BuildError::UnknownAutomation`, which lists the known names.
- `crabode-runtime`: `Ha::spawn_each` (one task per item; the first error ends the automation) and
  `Task::detach`.
- `crabode-runtime`: `ServiceError::delivery()` and `CommandError::delivery()` give the client's `Delivery`
  (re-exported as `crabode_runtime::Delivery` and `crabode::Delivery`).
- `crabode-runtime`: `Changes::skip_lagged` and `Triggers::skip_lagged`; `render_template` no longer drops a
  lag silently.
- `crabode-runtime`: `AutomationResult` is defined in the runtime (`crabode::AutomationResult` re-exports it).
- `crabode-runtime`: `testing::real_time_limit` and `REAL_TIME_LIMIT_VARIABLE`; `within`, `within_real` and
  `HangGuard` honour `CRABODE_TESTKIT_REAL_TIME_LIMIT`. `FakeHa::run_automation`, which runs one automation
  on the fake and returns its output, and `FakeHa::set_time_zone_unchecked`.
- `crabode-runtime`: `# Errors`, `# Cancel safety` and examples on `Ha`, `Caller`, `Store`, `Clock`, `Triggers`,
  `Condition`, `Cooldown`, `RuntimeBuilder` and `FakeHa`; `compile_fail` examples for `Ha::command` and
  `Ha::act`; the README is the crate documentation, with a module map and a table of features.

### Changed

- `crabode-runtime` (breaking in behaviour): a call of a generated service that needs a feature or a colour mode
  an entity named in it does not report is no longer sent: it fails with `ServiceErrorKind::Unsupported`, in
  dry-run mode too. Before, it went to Home Assistant, which refused a missing service feature itself and
  dropped most missing field features without a word. `ServiceCall::of(&call).unchecked()` sends it as before.
  Code generated by this version needs a runtime of this version (`define_handle!` with `features`,
  `Service::requirements`). `ServiceCall` compares equal on the message alone, as before.
- Every stream that comes in holds at most 4096 items for its reader (breaking): the events of a `Subscription`
  and a `TypedSubscription`, `Changes`, `Watch`, `Triggers`, an MQTT `Subscription` and the `Commands` of an
  entity. Their items are `Result<T, Lagged>`: past the limit the newest are dropped, and the reader gets one
  `Lagged` with their number. A `Watch` that falls behind moves its view to the current states. The state feed
  instead ends with `FeedEnd::Lagged`, and the runtime reconnects and reads every state again.
- `crabode-runtime`: `EntityId::parse` refuses ids longer than 255 characters (`TooLong`) and new ids once
  131,072 are kept (`TooMany`); the state cache skips such an entity and logs the limit once.
- `crabode-mqtt`: an MQTT command that cannot be read is logged as a short, escaped excerpt.
- `crabode-client`, `crabode-runtime` (breaking): the `Refused` variants hold a `Refusal` instead of a code and a message.
- `crabode-runtime` (breaking): `state::Context` is the client's `Context`, whose `id` is an `Option<String>`.
- `crabode-client` (breaking): a URL ending in `/api` gets `/websocket` added; other paths are kept as given.
- `crabode-runtime` (breaking): `FakeHa` refuses id 0, checks for an administrator and sends the full `get_config`.
- `crabode-runtime` (breaking): `FakeHa` answers as the recordings of Home Assistant do: it sends a `state_changed`
  event for every change of state; refuses a call that asks for a response with `service_validation_error` when
  the test gives none (`respond_to_next_call`, `CallReply::Response`); refuses a trigger of a platform it does
  not know; words a missing key and a refused trigger as the release set with `set_ha_version` does; renders text
  with `{{ name }}` of variables; and its `get_config` has `logging` from 2026.8.
- `crabode-mqtt`: `FakeBroker` sends the copies for overlapping filters of one client in Mosquitto's order
  (`+` before `#`), not in the order of the filters' names.
- `crabode-codegen`: the generated code names `::crabode` by default (it was `::crabode_runtime`), so a
  program that depends on `crabode` alone compiles it. `--runtime-crate ::crabode_runtime` (or
  `Options::runtime_crate`) gives the old output for a program that depends on the runtime directly.
- `crabode-mqtt`: a thermostat with a single mode (a heating-only thermostat) has no default `mode_state_topic`
  and `mode_command_topic`, which Home Assistant allows; mode topics that were set are kept. `Climate::set_mode`
  with that mode sends nothing without a mode state topic, and `ClimateRestored::mode` is `None` then. Behaviour
  change for a program that declared `modes([HvacMode::Heat])` and read the default mode topics. A program that
  goes from `[Off, Heat]` (last state `off`) to `[Heat]` leaves Home Assistant showing `off` until Home Assistant
  restarts, because the retained mode is no longer sent or read.
- `crabode-mqtt`: `declare()` waits for the next connection when the connection ends before the broker
  acknowledges the config (it is remembered and published again there), and fails with `PublishError::Closed` if
  the client closes instead. It used to return `DeclareError::Publish(OutcomeUnknown)`, and a program had to
  retry. A declare that is dropped, or that fails, during a move onto a device puts the program's memory back, and
  the next `declare` finishes the move. `declare()` was already waiting for the
  connection, also before the first one.
- `crabode-mqtt`: `FakeBroker::settle` also runs the tasks that the clock tick woke (eight turns of the scheduler),
  like the test kit's `settle`.
- `crabode-mqtt`: 29 of the declarations of the typed builders go through one `declare_kind` helper (internal).
- `crabode-client`: after a close that says goodbye (`close`, `shutdown`, or the peer's close frame) `closed` and
  `shutdown` resolve once the WebSocket close frame has been sent (after five seconds at the latest), so that a
  program that exits right after `shutdown` has said goodbye. `close_reason` has the reason from the moment calls
  fail and streams end.
- `crabode-client`: `ConnectError::InvalidUrl` and `TlsNotEnabled` show a user and password as `***` (everything up to
  the last `@`) and leave the query and the fragment out of the URL they show, so that a token in a URL does not end up in a log.
- `crabode-client`: `EntityFilter::matches` matches globs in time proportional to the glob times the id (it was
  exponential in the number of `*`).
- `crabode-queue` depends on `futures-core` and `tracing`, both already in the build of every other crate.
- `crabode-client` (breaking): `ClientOptions::max_message_size` and `with_max_message_size` take a
  `NonZeroUsize`, like `queue_limit`, so a limit of zero no longer compiles.
- `crabode-runtime` (breaking): `Ha::mqtt()` returns `Result<&Entities, MqttUnavailable>` (`NotConfigured`,
  `SetupFailed`, `Closed`) in place of `MqttNotConfigured`, which is removed.
- `crabode-runtime` (breaking): `BuildError::UnknownAutomation` has a field `known`; `RunError` has a variant
  `MqttSetup`; `RuntimeBuilder::mqtt` and `store` take `impl Into<Option<_>>`.
- `crabode-runtime`: `ServiceError::outcome_unknown()` and `CommandError::outcome_unknown()` are also true for a
  refusal with the code `timeout`, as `Delivery::Unknown` says.
- `crabode-runtime`: `FakeHa::set_time_zone` panics, naming the zone, for a name that is not in the time zone
  database.
- `crabode-runtime`: the examples of the documentation name `crabode::` instead of `crabode_runtime::`.
- `crabode`: `AutomationResult` comes from `crabode-runtime`; `crabode::env` and `crabode::Delivery` are new.
- `crabode-testkit`: the real-time limit is read by `crabode_runtime::testing::real_time_limit`.
- `crabode-codegen`: `Snapshot::to_json_string` says in `# Panics` why its `expect` cannot fail.

### Fixed

- `crabode-codegen`: telling apart ids that become the same Rust name took time in proportion to the square of how
  many there were (eight thousand entities with long common names took eleven seconds); it is linear now.
- `crabode-runtime` (test only): `a_watch_is_seeded_and_registered_without_a_gap` could fail with "the feed is live"
  when the server outran the feed task and the feed ended with `FeedEnd::Lagged`, as documented. The server now
  stays within what every reader's queue holds, and the helpers say why a feed ended.
- `crabode-mqtt`: moving an entity that had no device into a device deleted it in Home Assistant, which
  refuses `migrate_discovery` for an entity without a device; the empty config on the old topic then removed
  it. The old config is now published once more with the device's mapping first.
- `crabode-mqtt`: `Subscription::retained` missed retained messages behind a full queue: Mosquitto sends a client
  at most 20 QoS 1 messages before their acknowledgements and answers a ping at once, so a ping did not mark
  their end (20 of 200 came). The client now marks it with a marker on its own topic `<client id>/fence`, and
  falls back to the ping, with a warning, when it may not use that topic. This also made the move of an entity
  into its device miss the old config when many retained messages were on their way.
- `crabode-mqtt`: `FakeBroker::limit_in_flight` holds QoS 1 messages back as Mosquitto does, and
  `swallow_publishes_to` drops a publish after acknowledging it.
- `crabode-mqtt`: a client that only published was disconnected every 1.5 × keep-alive; it now pings after a
  keep-alive of sending or hearing nothing (MQTT-3.1.2-23).
- `crabode-client`: the Supervisor's proxy URL `ws://supervisor/core/websocket` is kept as given; `/api/websocket`
  was appended to it.

[Unreleased]: https://github.com/Jacob-Steentoft/crabode/commits/main
