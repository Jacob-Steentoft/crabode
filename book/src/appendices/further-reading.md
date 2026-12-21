# Appendix F: Further reading

## The API documentation

Every public item of every crate is documented on docs.rs, with examples that run. The book links items there, always to the newest
release (`latest`).

| Crate | What it is |
|---|---|
| [`crabode`](https://docs.rs/crabode/latest/crabode/) | The crate a program depends on: the runtime, the prelude, and the other parts behind features (`crabode::mqtt`, `crabode::testkit`). |
| [`crabode-runtime`](https://docs.rs/crabode-runtime/latest/crabode_runtime/) | The runtime: `Ha`, conditions, waits, service calls, triggers, the store, the fake Home Assistant. `crabode` re-exports it. |
| [`crabode-testkit`](https://docs.rs/crabode-testkit/latest/crabode_testkit/) | The test kit: scenarios on a paused clock against a fake Home Assistant. |
| [`crabode-codegen`](https://docs.rs/crabode-codegen/latest/crabode_codegen/) | The code generator, as a program and as a library. |
| [`crabode-mqtt`](https://docs.rs/crabode-mqtt/latest/crabode_mqtt/) | An MQTT connection, and the entities that a program owns. |
| [`crabode-client`](https://docs.rs/crabode-client/latest/crabode_client/) | The WebSocket API client of Home Assistant. |
| [`crabode-queue`](https://docs.rs/crabode-queue/latest/crabode_queue/) | The queue behind every stream, and its `Lagged`. |

## In the repository

- [`docs/design.md`](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/design.md): how the parts work and why they are made so.
- [`docs/compliance.md`](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md): every rule that crabode follows from Home Assistant's and
  MQTT's specifications, with its source, the supported Home Assistant releases, and the checklist for a new one.
- [`CHANGELOG.md`](https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md): what changed in each release, and what breaks in a minor one.
- [`CONTRIBUTING.md`](https://github.com/Jacob-Steentoft/crabode/blob/main/CONTRIBUTING.md): how to build, the checks a change must pass, the rules of the repository
  and how a change gets into `main`.
- [`SECURITY.md`](https://github.com/Jacob-Steentoft/crabode/blob/main/SECURITY.md): how to report a vulnerability.
- [The examples](https://github.com/Jacob-Steentoft/crabode/tree/main/crates/crabode/examples): one small program each: `connect`, `motion_light`,
  `morning_routine`, `tested_automation` and `mode_select`.
- [The tests of the test kit](https://github.com/Jacob-Steentoft/crabode/tree/main/crates/crabode-testkit/tests): longer automations with their tests, such as a
  heating controller, an attic fan and state machines.

## A project to start from

[crabode-app-template](https://github.com/Jacob-Steentoft/crabode-app-template) is a template of a Home Assistant app that runs crabode
automations. Its CI installs the app under a real Supervisor. [Running it](../running.md) is the chapter about running a program as a service, a container or an app.

## Home Assistant

The book explains what a reader needs of Home Assistant in [The Rust and the Home Assistant you need](../getting-started/primers.md). The
Home Assistant documentation is where the rest is:

- [Automations](https://www.home-assistant.io/docs/automation/) and the pages on their [triggers](https://www.home-assistant.io/docs/automation/trigger/),
  [conditions](https://www.home-assistant.io/docs/scripts/conditions/) and [actions](https://www.home-assistant.io/docs/scripts/), which
  [Coming from YAML](../from-yaml.md) translates.
- [The WebSocket API](https://developers.home-assistant.io/docs/api/websocket/), which `crabode-client` speaks.
- [MQTT discovery](https://www.home-assistant.io/integrations/mqtt/#mqtt-discovery), which the entities of your own use.

## Rust

- [*The Rust Programming Language*](https://doc.rust-lang.org/book/), for the language, in particular its chapters on ownership and on error handling.
- [The Tokio tutorial](https://tokio.rs/tokio/tutorial), for async Rust and `select!`.
- [The `jiff` documentation](https://docs.rs/jiff/latest/jiff/), for dates, times and time zones, which crabode uses.
