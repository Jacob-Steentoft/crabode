# Contributing to crabode

Thank you for helping. This page says how to build the workspace, which checks a change must pass,
the rules of the repository, how tests are written and how a change gets to `main`.

## Build and check

The workspace is built with a stable Rust toolchain at or above the MSRV (`rust-version` in
`Cargo.toml`). Run these from the repository root; CI runs the same list, and every one must pass:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy --workspace --all-targets --no-default-features -- -D warnings
cargo test --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps
cargo deny check                                           # cargo install cargo-deny
cargo hack clippy --workspace --each-feature --no-dev-deps -- -D warnings  # cargo install cargo-hack
cargo +<msrv> test --workspace --all-features --locked     # the toolchain named in rust-version
cargo +<msrv> clippy --workspace --all-targets --all-features --locked -- -D warnings
```

Each crate directory holds plain copies of `LICENSE-MIT` and `LICENSE-APACHE` so that the published
packages carry them; CI fails when a copy differs from the file at the root.

## Public API snapshots

`public-api/<crate>.txt` lists the public API of each crate with all features on, one item per line, as
`cargo-public-api` prints it. `public-api/crabode.txt` also lists the full API of `crabode-client`,
`crabode-runtime` and `crabode-mqtt` under it, so a change in one of them shows in the umbrella crate's
file too. CI fails when a snapshot differs from the code, so an API change is always a visible diff in
its pull request.

Any intended API change updates the snapshots in the same commit:

```sh
bash scripts/public-api.sh update   # rewrite public-api/
bash scripts/public-api.sh check    # what CI runs; prints the diff and fails on a difference
```

The script needs `cargo install cargo-public-api --version =0.53.0 --locked` and
`rustup toolchain install nightly-2026-11-26 --profile minimal`. Both versions are pinned in the script
and in the `public-api` job of `.github/workflows/ci.yml`; change them together, then run `update`.

Features must stay additive: turning one on never removes or changes something that works without it.
That is what the `cargo hack` line checks.

The MSRV is written in `rust-version` and in the `msrv` job of `.github/workflows/ci.yml`; change both
together. It may rise in a minor 0.x release, never in a patch release.

## Rules for this repository

1. Priority: compliance, then ease of use, then performance. All three are wanted; in a conflict the
   earlier one wins. Compliance means following Home Assistant's documented APIs and the MQTT specification.
2. Nothing about any real home: no real entity ids, names, addresses or tokens, in code, tests,
   fixtures, docs or commit messages. Fixtures describe a fictional home.
3. Comments are sparse and never justify. Code and docs say what something does; the reasons go into
   commit messages and pull request descriptions. A comment in YAML or TOML is only for a line that
   cannot speak for itself (the version next to a pinned commit SHA, for example).
4. Few, well-known dependencies. `cargo deny check` must pass.
5. `cargo fmt --check`, `cargo clippy` and `cargo test` (the list above) pass on every commit.
6. The only file for AI coding assistants is the root `AGENTS.md`. No other instruction files, prompts,
   plans or notes for assistants are added.
7. Third-party GitHub Actions are pinned by full commit SHA, with the version in a trailing comment.

## Tests

- Unit tests sit next to the code; integration tests are in each crate's `tests/`.
- An automation is tested with `crabode-testkit`: a `Scenario` with typed starting states, `advance`
  to move time, and exact expectations on the service calls. See
  [crates/crabode-testkit/README.md](crates/crabode-testkit/README.md).
- Tests run on Tokio's paused clock (`#[tokio::test(start_paused = true)]`) and need no network and no
  Home Assistant.
- Fixtures describe a fictional home (a porch, a hall, a studio). Never copy a snapshot of a real
  installation into a fixture; write the entities the test needs by hand.
- A bug fix comes with a test that fails without it.

### Tests against a real Home Assistant and broker

`crates/crabode-mqtt/tests/real_broker.rs` and `crates/crabode-runtime/tests/real_home_assistant.rs` check
the code against Mosquitto and Home Assistant themselves. They are `#[ignore]`d and do nothing unless the
environment names a server, so a plain `cargo test` never touches a network.

Use a throwaway Mosquitto and a throwaway Home Assistant (with one `input_boolean.test_flag`, connected
to that broker), both listening only on `127.0.0.1`. The tests refuse port 1883 and port 8123, and
any address that is not `127.0.0.1`. They create and delete entities and retained messages.

| Variable | Meaning |
|---|---|
| `CRABODE_TEST_MQTT_BROKER` | broker address, `127.0.0.1:<port>` |
| `CRABODE_TEST_MQTT_USER`, `CRABODE_TEST_MQTT_PASSWORD` | the broker's login |
| `CRABODE_TEST_HA_URL` | Home Assistant's URL, `http://127.0.0.1:<port>` |
| `CRABODE_TEST_HA_TOKEN_FILE` | path of a file holding a long-lived access token |

```sh
CRABODE_TEST_MQTT_BROKER=127.0.0.1:18883 CRABODE_TEST_MQTT_USER=tester CRABODE_TEST_MQTT_PASSWORD=... \
  cargo test -p crabode-mqtt --all-features --test real_broker -- --ignored --test-threads=1

CRABODE_TEST_HA_URL=http://127.0.0.1:18123 CRABODE_TEST_HA_TOKEN_FILE=/path/to/token-file \
CRABODE_TEST_MQTT_BROKER=127.0.0.1:18883 CRABODE_TEST_MQTT_USER=tester CRABODE_TEST_MQTT_PASSWORD=... \
  cargo test -p crabode-runtime --all-features --test real_home_assistant -- --ignored --test-threads=1
```

## Branches and pull requests

- One short-lived branch per topic, based on the newest `main`.
- One pull request per topic; keep it small enough to review in one sitting.
- Rebase onto `main` before merging; do not merge `main` into the branch.
- A pull request is merged by rebase when CI is green.
- A commit message explains why the change is made first, then what it does, and says what was tested
  and what was not.

## Licence

Contributions are licensed under `MIT OR Apache-2.0`, like the rest of the project, unless you state
otherwise.
