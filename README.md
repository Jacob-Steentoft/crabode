# ha-rust (working name)

Write Home Assistant automations in Rust.

- **Codegen**: reads your Home Assistant's entities, areas and services and generates typed Rust,
  so a misspelled entity or a wrong service field is a compile error.
- **Runtime**: keeps a local copy of all states and provides waits ("off for at least 30 s"),
  timers and service calls, and restarts automations cleanly when Home Assistant reconnects.

Status: early, nothing is published. What works: the WebSocket client; the read side of the runtime (state
cache, typed entity handles and states); and in the generator `fetch` (a schema snapshot of a running Home
Assistant) and `generate` (a constant per entity, grouped by domain and by area). Not yet: waits, timers,
service calls and the supervisor in the runtime, and typed service calls in the generator. See
[docs/design.md](docs/design.md).

## Checks

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --workspace
cargo deny check   # needs cargo-deny
```
