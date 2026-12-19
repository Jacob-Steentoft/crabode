# Running as a Home Assistant app

A crabode program can run as a Home Assistant app (add-on), next to Home Assistant on Home Assistant OS or a
supervised installation. It then needs no address and no token: the Supervisor gives it both.

The quickest start is [crabode-app-template](https://github.com/Jacob-Steentoft/crabode-app-template): copy
it, write your automations, push, and add your copy in Home Assistant's app store. Its README has the
steps. This page says what such an app needs, for one of your own.

## The app's `config.yaml`

```yaml
homeassistant_api: true
services:
  - mqtt:want
```

- `homeassistant_api: true` lets the app use Home Assistant's WebSocket API through the Supervisor.
- `services: [mqtt:want]` lets it ask the Supervisor for the MQTT broker, for entities of the program's own.
  `mqtt:need` makes the broker a condition of installing the app.

## The program

```rust,ignore
Runtime::builder()
    .connect_from_env()?
    .mqtt_from_env(Entities::builder("automations"), "automations")
    .automation("porch_light", porch_light)
    .build()?
    .run()
    .await?;
```

- `connect_from_env` finds the Supervisor by itself: over the app's Unix socket in `SUPERVISOR_SOCKET`
  (Supervisor 2026.11 and later), otherwise with the token in `SUPERVISOR_TOKEN`. The same program runs
  outside an app with `HASS_SERVER` and `HASS_TOKEN`. See `crabode::env`.
- `mqtt_from_env` asks the Supervisor for the broker inside an app, and reads `MQTT_HOST` and the variables
  beside it anywhere else.
- `run` stops cleanly on `SIGTERM`, which the Supervisor sends when it stops the app.

An app's options are in `/data/options.json`, which the Supervisor writes from the app's Configuration tab.
The template reads the names of the automations that may act for real from there, so that dry run and live
are switched in Home Assistant, with no new image.

## The image

- **A time zone database.** The program uses Home Assistant's time zone from the system's database. A small
  image may lack it: on Alpine, install `tzdata`. Without it the program falls back to UTC and says so in its
  log.
- **No TLS needed.** The Supervisor and the Mosquitto broker app are reached without TLS, so the `rustls`
  feature is only for a broker or a Home Assistant elsewhere.
- **amd64 and aarch64.** Home Assistant's builder actions build one image per architecture and publish them
  together; the template's Builder workflow uses them.

## Tested

The template's CI installs its app under a real Supervisor, in Home Assistant's app devcontainer, with the
Mosquitto broker app: on every pull request and every week. See
[compliance.md](compliance.md#a-real-supervisor) for what it checks and what it found.
