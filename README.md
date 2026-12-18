# crabode

Write Home Assistant automations in Rust.

- **Codegen**: reads your Home Assistant's entities, areas and services and generates typed Rust,
  so a misspelled entity or a wrong service field is a compile error.
- **Runtime**: keeps a local copy of all states and provides waits ("off for at least 30 s"),
  timers and service calls, and restarts automations cleanly when Home Assistant reconnects.

## Goals

crabode follows Home Assistant's official APIs and the MQTT specification, and keeps up with them as they
change. In order of priority:

1. **Compliance.** It talks to Home Assistant and to an MQTT broker the way their documentation and the
   specification say, and only that way. Each rule is listed, with its source and the version read, in
   [docs/compliance.md](docs/compliance.md).
2. **Ease of use.** The compiler catches mistakes: an unknown entity, a service field of the wrong type
   or a feature the device lacks fails to compile, or is refused before anything is sent. The common case
   is short.
3. **Performance.** Few resources: memory, CPU, dependencies and binary size.

When two goals conflict, the earlier one wins.

**Supported Home Assistant releases:** the last 12 monthly releases, the same window as Home Assistant's
deprecation period for developers. CI runs the tests against a real Home Assistant and a real Mosquitto,
for the oldest and the newest release in the window. Every monthly release gets the
[checklist](docs/compliance.md#keeping-up): what changed in the APIs crabode uses, the sources updated, the
recordings of the real servers made again, and the window moved on. A feature that needs a newer release
than the oldest says which one in its documentation.

## Start here

[docs/getting-started.md](docs/getting-started.md) goes from an empty project to a tested automation
that runs in dry-run mode. Most programs depend on one crate, [`crabode`](crates/crabode/README.md):

```rust,ignore
async fn porch_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(PORCH_MOTION.on()).await;
        ha.call(&PORCH.turn_on().brightness_pct(80)).await?;
        ha.wait_until(PORCH_MOTION.off()).for_at_least(Duration::from_secs(120)).await;
        ha.call(&PORCH.turn_off()).await?;
    }
}
```

and tests it with `crabode-testkit`, on a paused clock and a fake Home Assistant. Runnable
[examples](crates/crabode/examples) show a motion light, a morning routine on the wall clock, a select
that the program owns over MQTT, and the connection setup.

## Crates

| Crate | What it is |
|---|---|
| [`crabode`](crates/crabode/README.md) | The crate to depend on: the runtime, a `prelude`, and the features `mqtt`, `testing` and `rustls`. |
| [`crabode-codegen`](crates/crabode-codegen/README.md) | The command that reads your Home Assistant and writes the typed Rust. A tool to install. |
| [`crabode-testkit`](crates/crabode-testkit/README.md) | A dev-dependency for testing automations. |
| [`crabode-runtime`](crates/crabode-runtime/README.md) | The runtime: states, conditions and waits, service calls, the supervisor, the clock, the store. |
| [`crabode-client`](crates/crabode-client/README.md) | The WebSocket API client. |
| [`crabode-mqtt`](crates/crabode-mqtt/README.md) | An MQTT connection, and the entities that a program owns. |
| [`crabode-queue`](crates/crabode-queue/README.md) | The queue behind every stream, and its `Lagged`. Used by the others. |

How the parts work and why: [docs/design.md](docs/design.md).

## Status

Before its first release: not on crates.io yet, and the API may still change in any 0.x release.
Everything above is tested against the test kit's fakes and, in CI, against real Home Assistant releases
and Mosquitto. Not yet tried: running as a Home Assistant add-on under a real Supervisor.

## Minimum supported Rust version

Rust 1.89. The MSRV may rise in a minor 0.x release, never in a patch release.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the checks, the rules and how changes are made.

## Licence

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the
work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any
additional terms or conditions.
