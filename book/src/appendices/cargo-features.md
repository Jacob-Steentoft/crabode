# Appendix C: Cargo features

Every feature is additive: turning one on never removes or changes something that works without it. The default build of
`crabode` has no feature, no TLS stack and no test code.

## `crabode`

```toml
[dependencies]
crabode = "0.1"

[dev-dependencies]
crabode = { version = "0.1", features = ["testing"] }
```

| Feature | Default | What it adds |
|---|---|---|
| `mqtt` | no | `crabode::mqtt` and [`Ha::mqtt`]: entities of the program's own (selects, switches, sensors, thermostats) over MQTT discovery, with the availability and the shutdown handled by the runtime. [Entities of your own (MQTT)](../mqtt.md). |
| `testing` | no | `crabode::testkit` (scenarios that test automations) and `crabode::testing` (the fake Home Assistant under them, [`FakeHa`]), on Tokio's paused clock. For `[dev-dependencies]`. With `mqtt` also on, the test kit's MQTT side is on too. [Testing](../testing.md). |
| `rustls` | no | `https://` and `wss://` addresses for Home Assistant, and MQTT over TLS (`crabode::mqtt::Tls`), with rustls, the `aws-lc-rs` crypto provider and the certificate authorities of the operating system. Without it, an `https://` address is refused. [Running it](../running.md). |

`mqtt` and `testing` are for the crate that needs them: a program has `mqtt` in `[dependencies]` if it owns entities, and `testing` in
`[dev-dependencies]` so that the test kit is not in the program you run.

## `crabode-codegen`

The code generator is a program (`cargo install crabode-codegen`) and a library.

| Feature | Default | What it adds |
|---|---|---|
| `cli` | yes | The `crabode-codegen` command line tool, with `clap`. Without it the crate is a library only. |
| `fetch` | yes | The network step: the `fetch` subcommand and `fetch::fetch_raw`, which read a running Home Assistant. Without it the crate is the snapshot model and the generator, and needs neither Tokio nor the WebSocket client. |
| `rustls` | no | `https://` and `wss://` addresses for `fetch`. It turns `fetch` on. |

[Generating your home](../getting-started/generating-your-home.md) shows the two commands; [`crabode-codegen` on docs.rs](https://docs.rs/crabode-codegen/latest/crabode_codegen/)
has the library.

## The other crates

`crabode` brings the others in. If you depend on one of them directly, these are their features.

| Crate | Feature | What it adds |
|---|---|---|
| `crabode-runtime` | `mqtt` | `RuntimeBuilder::mqtt` and `Ha::mqtt`. |
| `crabode-runtime` | `testing` | `crabode_runtime::testing`, the fake Home Assistant. |
| `crabode-client` | `rustls` | `https://` and `wss://` addresses. |
| `crabode-mqtt` | `testing` | `crabode_mqtt::testing`, `FakeBroker`, a broker that speaks the real protocol over an in-memory connection. |
| `crabode-mqtt` | `rustls` | MQTT over TLS (`Tls`). |
| `crabode-testkit` | `mqtt` | `Scenario::with_mqtt`, `Run::mqtt` and the `mqtt` module of the kit. |

`crabode`'s features switch these on: `rustls` turns on `rustls` of the client and, with `mqtt`, of the MQTT crate; `mqtt` turns on `mqtt` of the runtime and the
test kit; `testing` turns on `testing` of the runtime and, with `mqtt`, of the MQTT crate.

[`Ha::mqtt`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.mqtt
[`FakeHa`]: https://docs.rs/crabode/latest/crabode/testing/struct.FakeHa.html
