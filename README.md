# ha-rust (working name)

Write Home Assistant automations in Rust.

- **Codegen**: reads your Home Assistant's entities, areas and services and generates typed Rust,
  so a misspelled entity or a wrong service field is a compile error.
- **Runtime**: keeps a local copy of all states and provides waits ("off for at least 30 s"),
  timers and service calls, and restarts automations cleanly when Home Assistant reconnects.

Status: early, nothing is published. What works:

- the WebSocket client;
- the read side of the runtime: state cache, typed entity handles and states, live changes;
- conditions and waits on the live states (`states.wait_until(PORCH_MOTION.off()).for_at_least(two_minutes)`),
  with `all`, `any`, `not`, numbers, availability, the next edge (`wait_until_next`) and a cooldown;
- the generator: `fetch` (a schema snapshot of a running Home Assistant) and `generate` (a constant per entity
  grouped by domain and by area, a type per service, and the services as methods of the handles:
  `light::PORCH.turn_on().brightness_pct(50)`);
- service calls: the generated types build the exact `call_service` message, and the runtime sends it and
  says what became of it (sent, skipped, refused, outcome unknown), returns the data of services that
  answer, and tells the program's own changes from someone else's;
- dry-run mode: calls are logged instead of sent;
- a small persistent store: typed values by key in one JSON file that survives a crash.

Not yet: time-of-day and sun waits, the supervisor and the handle an automation is given (`ha.wait_until(..)`,
`ha.call(..)`) in the runtime. See [docs/design.md](docs/design.md).

## Checks

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --workspace
cargo deny check   # needs cargo-deny
```
