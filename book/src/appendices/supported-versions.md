# Appendix E: Supported versions

| What | Supported |
|---|---|
| Home Assistant | 2025.12 to 2026.12: the newest monthly release and the 12 before it |
| Rust | 1.96 or newer (the `rust-version` of the crates) |
| MQTT | MQTT 3.1.1; CI runs against Mosquitto 2 |
| crabode | 0.2 |

## Home Assistant

crabode supports a year of Home Assistant's monthly releases, which is Home Assistant's own deprecation period for developers. CI
runs every test that needs a real Home Assistant, with a real Mosquitto, against the **oldest and the newest** release of the window
(2025.12.5 and 2026.12.2 at the time of writing), and compares the fakes of the test kit with recordings of both.

When a new Home Assistant release has its first patch release, the window moves by one month: the newest release is added, and the oldest
drops out, after a checklist that reads what changed and brings the crates up to date. Moving the window comes in a minor release of the 0.x series (0.2 to 0.3), and it can break code: something that only the dropped release needed is removed
in the same release of crabode, and the CHANGELOG entry says which Home Assistant releases it supports.

A feature that needs a newer release than the oldest supported one says which in its documentation. Some examples (also `in_zone` and `not_in_zone`, 2026.5): a vacuum's `clean_area` and
the MQTT `date`, `time` and `datetime` entities (2026.5), MQTT infrared entities (2026.8) and a calendar event's status (2026.10). The full table, with
the source of each, is in [docs/compliance.md](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases).
Used against an older release, a typed command that did not exist then is answered with `unknown_command`.

An app of the Supervisor reaches Home Assistant through the Supervisor: `SUPERVISOR_SOCKET` is set for every app by
the Supervisor from 2026.11, and the older way, `SUPERVISOR_TOKEN` over TCP, still works ([Appendix D](environment-variables.md)).

## Rust

The minimum is Rust 1.96. It may rise in a minor release of the 0.x series (0.2 to 0.3), never in a patch release (0.2.0 to 0.2.1). CI builds and tests with the
minimum on every pull request.

## The 0.x policy

Until 1.0, a **minor** release (0.2 to 0.3) may break the API, and says so in the
[CHANGELOG](https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md). A **patch** release (0.2.0 to 0.2.1) may add, and does not break:
CI compares each crate with its newest release on crates.io and fails a patch release that would break code written against the one before.
Features are additive: turning one on never removes or changes something that works without it.

All the crates share one version and are released together, so use the same version of `crabode` and `crabode-codegen`.
`crabode-codegen generate --check` in CI tells when a snapshot and its generated code no longer agree ([Generating your home](../getting-started/generating-your-home.md)).

[Running it](../running.md) says how to upgrade crabode and Home Assistant.
