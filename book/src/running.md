# Running it

By the end of this page you can run your program for real, and keep it running: you know which environment variables it reads, how to build it, and how to run it as a systemd service, in a container, or as a Home Assistant app. You can also turn on TLS, read the logs, and upgrade crabode and Home Assistant.

A crabode program is an ordinary executable. It needs to know where Home Assistant is, and it stops cleanly when it is told to. Everything else is the usual work of running a program.

## Where it connects: the environment

You have used `connect_from_env()` since [Hello, house](getting-started/hello-house.md). It reads these variables, in this order:

1. **An address that is set.** When `HASS_SERVER` is set, the program connects there with a token, also when the Supervisor's variables are set too: an address that someone wrote down is not to be ignored.
2. **An app of the Supervisor, over its socket.** Otherwise, on Unix, when `SUPERVISOR_SOCKET` is set (Supervisor 2026.11 and later set it for every app), the program connects through the Supervisor's proxy over that Unix socket, without a token.
3. **An app of the Supervisor, over TCP.** Otherwise, when `SUPERVISOR_TOKEN` is set, it connects through the Supervisor's proxy with that token. The Supervisor still accepts this, and says it will stop.

| Variable | Meaning |
|---|---|
| `HASS_SERVER` | Home Assistant's address, such as `http://homeassistant.local:8123`. `https://` and `wss://` need the `rustls` feature. |
| `HASS_TOKEN` | A long-lived access token. |
| `HASS_TOKEN_FILE` | The path of a file that holds the token (a Docker or Kubernetes secret). Not together with `HASS_TOKEN`. |
| `SUPERVISOR_SOCKET`, `SUPERVISOR_TOKEN` | Set by the Supervisor for an app. You do not set them. |

One of `HASS_TOKEN` and `HASS_TOKEN_FILE` is required next to `HASS_SERVER`. A variable that is empty or only white space counts as not set. The token is never logged. The rules are in [`crabode::env`](https://docs.rs/crabode/latest/crabode/env/index.html), and you can try them without touching the environment:

```rust
{{#rustdoc_include ../listings/src/running.rs:home_assistant_env}}
```

[`HomeAssistant::from_lookup`](https://docs.rs/crabode/latest/crabode/env/enum.HomeAssistant.html#method.from_lookup) takes a function in place of the process's environment. That is also how you would read settings from a file of your own.

### The broker

For entities of your own ([Entities of your own](mqtt.md)), `mqtt_from_env` reads, when `MQTT_HOST` is set:

| Variable | Meaning |
|---|---|
| `MQTT_HOST` | The broker's host name or IP address. Required. |
| `MQTT_PORT` | Its port. Default 1883, or 8883 with `MQTT_TLS`. |
| `MQTT_TLS` | `true`/`1`/`yes`/`on` or `false`/`0`/`no`/`off`. Default `false`. Needs the `rustls` feature and trusts the certificate authorities of the operating system. |
| `MQTT_USER` | The user name. |
| `MQTT_PASSWORD` | The password. |
| `MQTT_PASSWORD_FILE` | A file that holds the password. One trailing line break is removed. Not together with `MQTT_PASSWORD`. |

A password needs a user name. When `MQTT_HOST` is not set and the Supervisor's variables are, the broker comes from the Supervisor. A host that is set wins, as `HASS_SERVER` does.

```rust
{{#rustdoc_include ../listings/src/running.rs:broker_env}}
```

[`Broker::from_lookup`](https://docs.rs/crabode/latest/crabode/mqtt/env/struct.Broker.html#method.from_lookup) is the same kind of function.

### Your own variables: `LIVE_AUTOMATIONS`

crabode reads the variables above and no others. The rest is yours. The programs of this book use one more, `LIVE_AUTOMATIONS`, to choose which automations act for real:

```rust
{{#rustdoc_include ../listings/examples/hall_mode.rs:main}}
```

[`dry_run_except`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.dry_run_except) makes every automation a dry run except the ones named. A name that no automation has is refused when the runtime is built, with the names there are, so a typo cannot leave an automation silently in dry run. Start with none: the log then shows every call the program would make.

> **Note:** The program above reads `LIVE_AUTOMATIONS` itself. A Home Assistant app reads the same list from its options instead; see [As a Home Assistant app](#as-a-home-assistant-app).

## A release build

```sh
cargo build --release
```

The result is one executable in `target/release/`. It needs no other file at run time, except what you give it: the environment, and the store file if you opened one with [`Store::open`](https://docs.rs/crabode/latest/crabode/store/struct.Store.html#method.open). Copy the executable to the machine that runs it; build for that machine's system, or build on it.

`Runtime::run` stops cleanly on `SIGTERM` and on Ctrl-C (`SIGINT`): it cancels the automations (at their next `.await`), publishes `offline` for your MQTT entities, and closes the connections. That is what the tools below send when they stop your program.

## A plain systemd service

On a Linux machine, a unit file is enough. Keep the token in a file that only root can read, and hand it to the service as a credential, so that it is not in the unit or the process list:

```text
# /etc/systemd/system/automations.service
[Unit]
Description=Home automations (crabode)
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/automations
Environment=HASS_SERVER=http://homeassistant.local:8123
LoadCredential=token:/etc/automations/token
Environment=HASS_TOKEN_FILE=%d/token
Environment=RUST_LOG=info
Environment=LIVE_AUTOMATIONS=
Restart=on-failure
RestartSec=10
DynamicUser=yes
StateDirectory=automations
WorkingDirectory=%S/automations

[Install]
WantedBy=multi-user.target
```

Then:

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now automations
journalctl -u automations -f
```

- `LoadCredential=` copies /etc/automations/token (owned by root, mode 0600) to a place only this service can read, and `%d` is that folder, so `HASS_TOKEN_FILE=%d/token` names it. This needs systemd 248 or newer, and is what makes `DynamicUser=yes` possible.
- `StateDirectory=automations` gives the service a folder of its own, `/var/lib/automations`, and `WorkingDirectory=%S/automations` makes it the current directory, so that `Store::open("crabode-state.json")` (a relative path, as [Remembering](concepts/remembering.md) writes it) lands there and survives restarts.
- `Restart=on-failure` restarts the program when it ends with an error, for example when Home Assistant rejects the token. Fix the cause: the program would only be rejected again. A lost connection is not an error that ends the program; it reconnects by itself, with a backoff.
- To let an automation act for real, put its name in `LIVE_AUTOMATIONS`, run `sudo systemctl daemon-reload` and `sudo systemctl restart automations`.

## A container

An image for a program that is built in one stage and run in a small one:

```text
FROM rust:1.100-alpine3.23 AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release --locked && rm -r src
COPY src src
RUN touch src/main.rs && cargo build --release --locked

FROM alpine:3.25
RUN apk add --no-cache tzdata
WORKDIR /data
ENV RUST_LOG=info
COPY --from=build /build/target/release/automations /usr/bin/automations
CMD ["/usr/bin/automations"]
```

(The first `cargo build` on a stub builds the dependencies, so that a change to your code does not build them again. The program is linked statically against musl, so it needs nothing from the build image and runs on a newer Alpine than the one it was built on; these are the releases the app template uses. The executable is called after the package: `name = "automations"` in `Cargo.toml` gives `automations`.)

> **Note:** **Do not leave out the time zone database.** The program uses Home Assistant's time zone, by its name (`Europe/Berlin`), from the system's database. A small image may have none: on Alpine, install `tzdata`. Without it the program falls back to UTC and says so in its log, and everything that depends on the time of day is hours off.

Run it with the same variables as anywhere else:

```sh
podman run --rm \
  -e HASS_SERVER=http://homeassistant.local:8123 \
  -e HASS_TOKEN_FILE=/run/secrets/token \
  -v ./token:/run/secrets/token:ro \
  -v automations-data:/data \
  -e RUST_LOG=info \
  automations
```

`podman` stops the container with `SIGTERM`, which the program handles. `WORKDIR /data` and the volume `automations-data` are where a relative `Store::open("crabode-state.json")` writes, so the store survives the container.

## As a Home Assistant app

On Home Assistant OS or a supervised installation, the program can run as an *app* (Home Assistant used to call it an add-on), next to Home Assistant. It then needs no address and no token: the Supervisor gives it both.

The quickest start is [crabode-app-template](https://github.com/Jacob-Steentoft/crabode-app-template). Copy it, write your automations, push, and add your copy in Home Assistant's app store. Its README has the steps. It has two automations, one that shows a notification when the app starts and one that adds a button over MQTT, each in dry run until you switch it on. This section says what such an app needs, for one of your own.

### The app's `config.yaml`

```yaml
homeassistant_api: true
services:
  - mqtt:want
options:
  live_automations: []
schema:
  live_automations:
    - str
```

(An app's `config.yaml` also has a name, a slug, a version, its architectures and its image; the template has them all.)

- `homeassistant_api: true` lets the app use Home Assistant's WebSocket API through the Supervisor.
- `services: [mqtt:want]` lets it ask the Supervisor for the MQTT broker, for entities of its own. `mqtt:need` makes the broker a condition of installing the app.
- `options` and `schema` give the app a list **Live automations** in its Configuration tab.

### The program

The program of an app is the program of the [broker section](#the-broker) above, built the same way: `Runtime::builder().connect_from_env()?.mqtt_from_env(..)`, your automations, `dry_run_except(..)`, `build()?.run().await?`. The template's `main` also sets `mqtt_policy(MqttPolicy::Optional)`, so that its other automations keep running when the broker app is not installed. Nothing in it is specific to apps.

- `connect_from_env` finds the Supervisor by itself: over the app's Unix socket in `SUPERVISOR_SOCKET`, otherwise with `SUPERVISOR_TOKEN`. The same program runs outside an app with `HASS_SERVER` and `HASS_TOKEN`.
- `mqtt_from_env` asks the Supervisor for the broker inside an app, and reads `MQTT_HOST` and the variables beside it anywhere else.
- `run` stops cleanly on `SIGTERM`, which the Supervisor sends when it stops the app.

An app's options are in `/data/options.json`, which the Supervisor writes from the Configuration tab. The template reads the names of the automations that may act for real from there, so that dry run and live are switched in Home Assistant, with no new image, and falls back to `LIVE_AUTOMATIONS` when the file is not there.

That is a small function, and a test of it:

```rust
{{#rustdoc_include ../listings/src/running.rs:app_options}}
```

```rust
{{#rustdoc_include ../listings/src/running.rs:app_options_test}}
```

Only `/data` survives an update of the app, so open a store there: `Store::open("/data/crabode-state.json")`.

### The image

- **A time zone database.** As above: on Alpine, `apk add tzdata`.
- **No TLS needed.** The Supervisor and the Mosquitto broker app are reached without TLS, so the `rustls` feature is only for a broker or a Home Assistant elsewhere.
- **amd64 and aarch64.** Home Assistant's builder actions build one image per architecture and publish them together; the template's Builder workflow uses them.

The template's CI installs its app under a real Supervisor, in Home Assistant's app devcontainer, with the Mosquitto broker app, on every pull request and every week. The section "A real Supervisor" of [Compliance](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#a-real-supervisor) says what that checks and what it found.

## TLS

If Home Assistant or your broker is reached over TLS, turn on the `rustls` feature:

```toml
[dependencies]
crabode = { version = "0.2", features = ["mqtt", "rustls"] }
```

- `HASS_SERVER=https://...` (and `wss://`) then work. The certificate is checked against the certificate authorities of the operating system.
- `MQTT_TLS=true` makes the broker connection TLS, with the same authorities.
- For a broker with a certificate of your own authority (Mosquitto's usual setup), build the connection yourself: [`Tls::with_ca_pem`](https://docs.rs/crabode/latest/crabode/mqtt/struct.Tls.html#method.with_ca_pem) trusts only the authorities you give it, and [`Tls::with_config`](https://docs.rs/crabode/latest/crabode/mqtt/struct.Tls.html#method.with_config) takes a rustls configuration of your own. Give the result to `Entities::builder(..).start(..)` and the runtime's [`mqtt`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.mqtt).

The TLS stack is rustls with the `aws-lc-rs` crypto provider. A build without the feature has no TLS stack at all, and refuses a TLS setting with an error that says so.

> **Note:** Do not turn TLS off to "make it work". A certificate error says the name in the certificate is not the name you connect to, or that its authority is not trusted. Fix that.

## Logs

crabode logs with [`tracing`](https://docs.rs/tracing). It does not choose where the log goes: your `main` installs a subscriber. The programs of this book use `tracing_subscriber::fmt::init()`, which writes lines to standard output. That is what `journalctl`, `podman logs` and an app's Log tab show.

`RUST_LOG` sets how much is written, if the subscriber reads it. `tracing_subscriber::fmt::init()` does, in both of its forms:

- **Without the `env-filter` feature** (the default of `tracing-subscriber`), it reads `RUST_LOG` as a list of levels and targets, such as `RUST_LOG=crabode_runtime=debug,info`. When the variable is not set, it writes info and above.
- **With the `env-filter` feature**, it reads `RUST_LOG` as a full filter, with more syntax. When the variable is not set, that filter lets only errors through, which hides the line `dry run: service call not sent`.

So set `RUST_LOG=info` where the program runs, as the unit, the container and the Dockerfile above do. If you turn on `env-filter`, you can also choose the default yourself, in `main`:

```toml
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
```

```rust
{{#rustdoc_include ../listings/src/running.rs:log_filter}}
```

What the log tells you:

- At the start, which way the program found Home Assistant and the broker (the scheme and host, never the token).
- Each service call that a dry-run automation *would* make, as `dry run: service call not sent`, with the call. This is how you check a new automation before it acts.
- A warning or an error when an automation fails or panics. The runtime starts it again after a backoff; the line says which automation and why.
- A warning when the connection to Home Assistant ends, and an info line when it is connected again.

## Upgrading

### crabode

crabode is versioned as one: all its crates have the same version and are released together. Until 1.0, a new minor version (0.2, 0.3, ...) can change an API. Read the [CHANGELOG](https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md) before you upgrade: every release lists what was added, what changed and what was removed, crate by crate. Then:

1. Raise the version of `crabode` in `Cargo.toml`, in both `[dependencies]` and `[dev-dependencies]`, and of `crabode-codegen` if you installed it.
2. Run your tests. A change that touches your code shows up as a compile error, which is the point.
3. **Regenerate your home** with the new `crabode-codegen`, as in [Generating your home](getting-started/generating-your-home.md). New releases of the generator can add services, features and typed states, and your generated code is only as new as the generator that wrote it.
4. Run the program in dry run, and read its log, before you let an automation act.

The oldest Rust that crabode supports is stated in its `Cargo.toml` (`rust-version`); a release that raises it says so in the CHANGELOG.

### Home Assistant

crabode supports a year of monthly Home Assistant releases: the newest and the 12 before it, now **2025.12 to 2026.12**. Its tests run against the oldest and the newest of them. A feature that needs a newer release than the oldest says which one in its documentation. See [Supported versions](appendices/supported-versions.md) and the [compliance notes](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md) for what is checked against what.

After you upgrade Home Assistant:

- **Regenerate your home.** Entities, services and their fields change between releases, and the generated code is a snapshot. A service that was renamed or a field that was removed is then a compile error, not a failure at three in the morning.
- Run the tests, and run in dry run first.
- A Home Assistant that is *older* than the window still works for the parts that did not change, but is not tested; a command that came later is answered with `unknown_command`.

Restarting Home Assistant does not need a restart of your program. The program notices the lost connection, connects again, and starts its automations again; the entities that need a moment to load are `unavailable` until they have. That is what [`restart_home_assistant`](https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.restart_home_assistant) tests ([Testing](testing.md)).

## Summary

- `connect_from_env` reads `HASS_SERVER` with `HASS_TOKEN` or `HASS_TOKEN_FILE`, and otherwise finds the Supervisor by itself; `mqtt_from_env` reads `MQTT_*`. Choosing the live automations is your own variable.
- A release build is one executable. It stops cleanly on `SIGTERM`.
- A systemd unit, a container, or a Home Assistant app all just set the environment and send `SIGTERM`. A container needs a time zone database; an app needs `homeassistant_api: true`.
- The `rustls` feature gives `https://`, `wss://` and MQTT over TLS.
- Logs go where your subscriber sends them; `RUST_LOG` works with the `env-filter` feature of `tracing-subscriber`.
- To upgrade crabode, read the CHANGELOG, test, regenerate your home, and dry-run. After a Home Assistant upgrade, regenerate your home too.
