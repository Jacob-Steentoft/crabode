# ha-rust (working name)

Write Home Assistant automations in Rust.

- **Codegen**: reads your Home Assistant's entities, areas and services and generates typed Rust,
  so a misspelled entity or a wrong service field is a compile error.
- **Runtime**: keeps a local copy of all states and provides triggers, waits ("off for at least 30 s"),
  timers and service calls, and restarts automations cleanly when Home Assistant reconnects.

Status: just started, nothing works yet.
