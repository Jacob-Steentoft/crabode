# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

Nothing is published yet.

### Added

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
- `crabode-testkit`: a test kit for automations: scenarios, time that moves only by `advance`, exact
  expectations on service calls.
- Licence `MIT OR Apache-2.0`, package metadata, a minimum supported Rust version (1.89), continuous
  integration, and `CONTRIBUTING.md`.

[Unreleased]: https://github.com/Jacob-Steentoft/crabode/commits/main
