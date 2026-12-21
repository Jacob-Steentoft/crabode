# Appendix D: Environment variables

These are all the environment variables that a crabode program, the test kit and `crabode-codegen` read. A variable that is empty or only white space counts as not set.
crabode reads the environment of the process and no `.env` file: a container runtime, a service manager or your shell
loads the file. [Running it](../running.md) shows where the values come from in each way of running a program.

## Variables that crabode does not read

The book and its examples use two more, and neither is read by crabode itself. [Running it](../running.md) has the details.

| Variable | Meaning |
|---|---|
| `RUST_LOG` | Read by `tracing_subscriber::fmt::init()`, the logging that the examples start. Without the `env-filter` feature of `tracing-subscriber` the value is a list of targets and levels, such as `crabode_runtime=debug,info`, and unset means the default level (info). With `env-filter` the syntax is richer. A program that sets up its logging in another way does not read it. |
| `LIVE_AUTOMATIONS` | A name that a program of your own can choose to read, to decide which automations leave dry run. It is the program's code (`main`), not a variable of crabode. |

## Where Home Assistant is

Read by [`RuntimeBuilder::connect_from_env`] (and by [`HomeAssistant::from_env`]), in this order:

| Variable | Meaning | Default |
|---|---|---|
| `HASS_SERVER` | Home Assistant's address, such as `http://homeassistant.local:8123`. `https://` needs the cargo feature `rustls`. When it is set, the program connects there, also inside an app of the Supervisor. | none |
| `HASS_TOKEN` | A long-lived access token. Required next to `HASS_SERVER`, or `HASS_TOKEN_FILE`. | none |
| `HASS_TOKEN_FILE` | The path of a file that holds the token (a Docker or Kubernetes secret). Not together with `HASS_TOKEN`. | none |
| `SUPERVISOR_SOCKET` | The Unix socket of the Supervisor's proxy. Set by the Supervisor (2026.11 and later) for every app. Used when `HASS_SERVER` is not set; needs no token. Unix only. | none |
| `SUPERVISOR_TOKEN` | The token of an app of the Supervisor, for the proxy over TCP. Set by the Supervisor for an app whose `config.yaml` has `homeassistant_api: true`. Used when neither of the above is set. | none |

The token is never written to the log. A value that is not UTF-8, both token variables, an empty token file and a file that cannot be read are
refused with an error that names the variable.

## The MQTT broker

Read when the program owns entities ([`RuntimeBuilder::mqtt_from_env`], the cargo feature `mqtt`), through [`Broker::from_env`] with the prefix `MQTT`.
The Supervisor's broker is used instead when `SUPERVISOR_TOKEN` or `SUPERVISOR_SOCKET` is set and `MQTT_HOST` is not.
[Entities of your own (MQTT)](../mqtt.md).

| Variable | Meaning | Default |
|---|---|---|
| `MQTT_HOST` | The broker's host name or IP address. Required. | none |
| `MQTT_PORT` | Its port. | `1883`, or `8883` with `MQTT_TLS` |
| `MQTT_TLS` | `true`, `1`, `yes` or `on`, or `false`, `0`, `no` or `off`. TLS needs the cargo feature `rustls` and trusts the certificate authorities of the operating system. | `false` |
| `MQTT_USER` | The user name. | none |
| `MQTT_PASSWORD` | The password. Needs `MQTT_USER`. | none |
| `MQTT_PASSWORD_FILE` | A file that holds the password. One trailing line break is removed. Not together with `MQTT_PASSWORD`. | none |

A host that carries a port (`broker:1883`) is refused: the port has its own variable.

## `crabode-codegen`

Read by `crabode-codegen fetch`. The token has no argument on purpose, because arguments show up in process lists and in the shell history.

| Variable | Meaning | Default |
|---|---|---|
| `HA_URL` | Home Assistant's address, when `--url` is not given. | none: one of the two is required |
| `HA_TOKEN` | The long-lived access token, when `--token-file` is not given. | none: one of the two is required |

## The test kit

| Variable | Meaning | Default |
|---|---|---|
| `CRABODE_TESTKIT_REAL_TIME_LIMIT` | The number of seconds (at least 1) a test may take in real time before the test process is ended, or `off` for a debugger or a very slow machine. It overrides every real-time limit of the kit, also the one of [`Scenario::real_time_limit`]. A value that is neither a number nor `off` panics with a message that names the variable. | 20 seconds |

The variables of the repository's own tests against a real Home Assistant and broker (`CRABODE_TEST_*`) are for people who work on crabode:
[CONTRIBUTING.md](https://github.com/Jacob-Steentoft/crabode/blob/main/CONTRIBUTING.md) lists them.

[`RuntimeBuilder::connect_from_env`]: https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.connect_from_env
[`HomeAssistant::from_env`]: https://docs.rs/crabode/latest/crabode/env/enum.HomeAssistant.html#method.from_env
[`RuntimeBuilder::mqtt_from_env`]: https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.mqtt_from_env
[`Broker::from_env`]: https://docs.rs/crabode/latest/crabode/mqtt/env/struct.Broker.html#method.from_env
[`Scenario::real_time_limit`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.real_time_limit
