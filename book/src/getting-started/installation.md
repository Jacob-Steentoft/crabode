# Installation

This page gets the tools onto your machine. When you have read it you will have Rust, a new project with the right dependencies, the `crabode-codegen` command, and a long-lived access token that is kept out of the project.

## Rust

crabode needs Rust 1.96 or newer. If you do not have Rust, install it with [rustup](https://rustup.rs). If you have it, check the version and update when it is older:

```console
$ rustc --version
$ rustup update
```

The first `cargo build` of a project downloads and builds crabode and its dependencies, which takes a minute or two. Later builds only build your own code.

## A project and its dependencies

Make a project for your automations. Cargo makes the folder and a `src/main.rs`:

```console
$ cargo new porch-automations
$ cd porch-automations
```

Then add these to `Cargo.toml`:

```toml
[dependencies]
crabode = "0.1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
tracing = "0.1"
tracing-subscriber = "0.3"

[dev-dependencies]
crabode = { version = "0.1", features = ["testing"] }
```

What each line is for:

- `crabode` is the only crate of the framework that your project names. It holds the runtime, a prelude of what nearly every automation imports, and the other parts behind features.
- The second `crabode` line, under `[dev-dependencies]`, turns on the feature `testing` for the tests only. It adds the test kit, [`crabode::testkit`](https://docs.rs/crabode/latest/crabode/testkit/index.html), and the fake Home Assistant under it, [`crabode::testing`](https://docs.rs/crabode/latest/crabode/testing/index.html). Your program is built without them.
- `tokio` is the async runtime. `macros` gives you `#[tokio::main]` and `#[tokio::test]`, and `rt-multi-thread` is the runtime that `#[tokio::main]` starts. The test kit turns on the `test-util` feature of Tokio by itself (the paused clock that your tests use), so your tests need no `tokio` line of their own.
- `tracing` is for the lines that your own code logs, and `tracing-subscriber` prints all log lines, crabode's included. The log is how a dry run tells you what it would have done.

> **Note:** While the version is 0.x, a minor release (0.1 to 0.2) may break the API. The requirement `"0.1"` stays on 0.1.x until you change it yourself, and a patch release (0.1.3 to 0.1.4) does not break anything. The [CHANGELOG](https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md) lists what changed in each release.

crabode has more features than `testing`; none is on by default. `mqtt` is for entities that the program owns, and `rustls` is for `https://` and `wss://` addresses of Home Assistant and for MQTT over TLS. [Appendix C](../appendices/cargo-features.md) lists them all.

## The generator

The command that writes the typed code of your home is a tool, not a dependency of your project. Install it with Cargo:

```console
$ cargo install crabode-codegen
```

If you would rather not compile it, take a ready-built program instead. The [releases](https://github.com/Jacob-Steentoft/crabode/releases) hold one for Linux (x86-64 and aarch64), macOS (Apple silicon and Intel) and Windows (x86-64), and `cargo binstall` finds the same files:

```console
$ cargo binstall crabode-codegen
```

([`cargo binstall`](https://github.com/cargo-bins/cargo-binstall) is a separate tool that you install once.) Check that it works:

```console
$ crabode-codegen --version
```

> **Note:** `cargo install crabode-codegen` builds the command without TLS, so its `fetch` works with `http://` addresses only. If your Home Assistant answers on `https://`, install it with `cargo install crabode-codegen --features rustls`. The ready-built programs have TLS.

## A long-lived access token

The generator and your program both log in to Home Assistant with a long-lived access token. You make one in Home Assistant: open your profile (your name at the bottom of the sidebar), choose the Security tab, and under "Long-lived access tokens" make a new one. Home Assistant shows it once, so copy it then. [Home Assistant's documentation](https://www.home-assistant.io/docs/authentication/) describes the page.

A token has the rights of the user that made it. Treat it like a password, and **keep it out of the project**. If it is in a file in the project, someone will one day commit it. Put it where only you can read it, and give it to the commands when you run them:

- in an environment variable, for the one command or the one terminal, or
- in a file in your home folder, such as `~/.ha-token`, that only you can read (`chmod 600 ~/.ha-token` on Linux and macOS).

The two commands name things differently, so here are both. The generator asks for `HA_URL` and `HA_TOKEN`, or a token file with `--token-file`. Your program asks for `HASS_SERVER` and `HASS_TOKEN`, or a token file named by `HASS_TOKEN_FILE`. These are the names that Home Assistant's own tools use.

| | The address of Home Assistant | The token |
|---|---|---|
| `crabode-codegen fetch` | `HA_URL`, or `--url` | `HA_TOKEN`, or `--token-file <PATH>` |
| Your program | `HASS_SERVER` | `HASS_TOKEN`, or `HASS_TOKEN_FILE` (the path of a file) |

There is no `--token` argument. Arguments show up in process lists and in the shell history, so the generator does not take the token that way.

If a token has been in a place it should not have been, delete it in the same Security tab and make another.

## Summary

- Install Rust 1.96 or newer, then `cargo new` a project and add the `[dependencies]` above. `testing` goes in `[dev-dependencies]`.
- Install the generator with `cargo install crabode-codegen`, with `cargo binstall`, or as a ready-built program from the releases. For an `https://` Home Assistant, build it with `--features rustls` or use the ready-built one.
- Make a long-lived access token in your profile, and keep it out of the project: in an environment variable or in a file in your home folder.
- The generator reads `HA_URL` and `HA_TOKEN`; your program reads `HASS_SERVER` and `HASS_TOKEN`.

Next: [Generating your home](generating-your-home.md).
