# crabode

Write Home Assistant automations in Rust.

- **Codegen**: reads your Home Assistant's entities, areas and services and generates typed Rust,
  so a misspelled entity or a wrong service field is a compile error.
- **Runtime**: keeps a local copy of all states and provides waits ("off for at least 30 s"),
  timers and service calls, and restarts automations cleanly when Home Assistant reconnects.

## Status

Early, and not yet published: not on crates.io, and the repository is private for now. What works:

- the WebSocket client;
- the read side of the runtime: state cache, typed entity handles and states, live changes;
- conditions and waits on the live states (`states.wait_until(PORCH_MOTION.off()).for_at_least(two_minutes)`),
  with `all`, `any`, `not`, numbers, availability, the next edge (`wait_until_next`) and a cooldown;
- the runtime itself: generations (connect, wait for `RUNNING`, snapshot, start the automations; any end of the
  feed cancels everything and starts again after a backoff), the supervisor (a failing or panicking automation
  is restarted with backoff, the others are left alone), `Ha::spawn`, clean shutdown on SIGTERM / Ctrl-C;
- `FakeHa` (cargo feature `testing`): a fake Home Assistant for testing automations on tokio's paused clock,
  and `within`, which fails a test that would hang;
- `crabode-testkit`: the kit for tests of automations, on top of those fakes. A `Scenario` (typed starting states, lights and
  thermostats that obey, faults) is started into a `Run`: `advance` is the only way time moves and every action
  settles; service calls are checked exactly and in order, with typed builders, and a failure says what was
  expected, what happened and the steps so far; the log, the store, dry-run calls, restarts of the program, of
  Home Assistant and of the broker, and the MQTT side are covered; `finish` fails for anything nobody
  expected. See `crates/crabode-testkit/README.md`;
- the generator: `fetch` (a schema snapshot of a running Home Assistant) and `generate` (a constant per entity
  grouped by domain and by area, a type per service, and the services as methods of the handles:
  `light::PORCH.turn_on().brightness_pct(50)`);
- service calls: the generated types build the exact `call_service` message, and the runtime sends it and
  says what became of it (sent, skipped, refused, outcome unknown), returns the data of services that
  answer, and tells the program's own changes from someone else's;
- dry-run mode, for all automations or one: calls are logged instead of sent; and a limit on how fast an
  automation may call services (a loop that never waits cannot flood Home Assistant);
- the wall clock: `ha.now()` in Home Assistant's time zone, `ha.sleep_until(..)` and
  `ha.wait_for_time(time(9, 0, 0, 0))` (daylight saving handled), all testable on a clock the test sets;
- a small persistent store: typed values by key in one JSON file that survives a crash;
- `crabode-mqtt`: an MQTT 3.1.1 connection that reconnects by itself (publish, subscriptions as streams that
  survive reconnects, a last will, a hook for every connection, clean shutdown), `FakeBroker` (feature
  `testing`) for tests on the paused clock, and the entities of the program's own on top of it (MQTT
  discovery: typed sensors, switches, selects, numbers, buttons, texts and thermostats, state that is not
  repeated, typed commands, state restored after a restart, availability, dry run);
- `Ha::mqtt()` (feature `mqtt` of `crabode-runtime`): those entities in each automation's own dry-run mode, on a
  connection that the generations do not touch, with `offline` published at shutdown.

An automation is an async function that is given an `Ha`:

```rust
async fn porch_light(ha: Ha) -> Result<(), BoxError> {
    loop {
        ha.wait_until(PORCH_MOTION.on()).await;
        ha.call(&PORCH.turn_on().brightness_pct(80)).await?;
        ha.wait_until(PORCH_MOTION.off()).for_at_least(Duration::from_secs(120)).await;
        ha.call(&PORCH.turn_off()).await?;
    }
}
```

An automation can own entities too, here a select that Home Assistant can set and that remembers its
option across restarts (needs the feature `mqtt`):

```rust
async fn porch_mode(ha: Ha) -> Result<(), BoxError> {
    let mode = ha.mqtt()?.select("porch_mode", ["auto", "on", "off"]).name("Porch mode").declare().await?;
    mode.set(&mode.restored().unwrap_or_else(|| "auto".into())).await?;
    loop {
        // The program decides what a command means, then says what the state is.
        let chosen = mode.commands().next().await.ok_or("MQTT closed")?;
        mode.set(&chosen).await?;
    }
}
```

Not yet: sun waits. Nothing has run against a real Home Assistant for longer than a test. See
[docs/design.md](docs/design.md).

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
