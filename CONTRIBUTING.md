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
RUSTDOCFLAGS="--cfg docsrs -Z unstable-options --generate-link-to-definition -D warnings" cargo +nightly-2026-11-26 doc --workspace --all-features --no-deps  # close to docs.rs
cargo +nightly-2026-11-26 test --workspace --all-features --doc  # checks the error codes of compile_fail doctests
cargo deny check                                           # cargo install cargo-deny
cargo hack clippy --workspace --each-feature --no-dev-deps -- -D warnings  # cargo install cargo-hack
cargo +<msrv> test --workspace --all-features --locked     # the toolchain named in rust-version
cargo +<msrv> clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo publish --dry-run --workspace --locked                      # packs and builds every crate as crates.io gets it; no upload
cargo install mdbook --version =0.5.4 --locked             # the version of the book job in .github/workflows/ci.yml
mdbook build book                                          # the book, into book/book/
cargo run -p crabode-codegen -- generate --snapshot book/home/snapshot.json --out-dir book/listings/src/generated --check  # the book's generated code is up to date
```

`bash scripts/lint.sh` runs the format and clippy lines on stable and on the MSRV, the two toolchains at the
same time. Run it before every push: clippy of the MSRV reports things that clippy of stable does not.

A change to the client, the runtime or MQTT, or to a test that needs a real server, also runs against a
throwaway Home Assistant before the push (see "Tests").

Each crate directory holds a plain copy of `LICENSE` so that the published packages carry it; CI fails
when a copy differs from the file at the root.

## What a package holds

A package holds `src`, the examples and the README, not `tests/`: the tests need the other crates of the
workspace (a dev-dependency without a version is dropped on publish, which is what lets `crabode-runtime` and
`crabode` use each other in tests), recordings of real servers and servers to run against. `crabode-codegen`
keeps `tests/fixtures/compile` because its `compile_fail` doctests mount it. The code in the root `README.md` is code of `book/listings/examples/porch_light.rs`, and a test in
`book/listings/tests/getting_started.rs` fails when the two differ.
The doctests of a published crate that name a crate outside its dependencies do not run from the package; they run
in the repository.

## Public API snapshots

`.github/public-api/<crate>.txt` lists the public API of each crate with all features on, one item per line, as
`cargo-public-api` prints it. `.github/public-api/crabode.txt` also lists the full API of `crabode-client`,
`crabode-runtime` and `crabode-mqtt` under it, so a change in one of them shows in the umbrella crate's
file too. CI fails when a snapshot differs from the code, so an API change is always a visible diff in
its pull request.

Any intended API change updates the snapshots in the same commit:

```sh
bash scripts/public-api.sh update   # rewrite .github/public-api/
bash scripts/public-api.sh check    # what CI runs; prints the diff and fails on a difference
```

The script needs `cargo install cargo-public-api --version =0.53.0 --locked` and
`rustup toolchain install nightly-2026-11-26 --profile minimal`. Both versions are pinned in the script
and in the `public-api` job of `.github/workflows/ci.yml`; change them together, then run `update`. The
`docs-rs` job and the fuzz jobs use the same nightly date.

The `semver` job compares each crate with its newest release on crates.io (`cargo semver-checks`, version
pinned in the job). It follows Cargo's rule for 0.x versions: 0.1.0 to 0.1.1 may add but not break, 0.1 to
0.2 may break. On a pull request it fails on a change that would break code written against that
release. A pull request that breaks on purpose gets the label `breaking`, which lets the job pass it as
the next 0.x minor release (0.1 to 0.2); its CHANGELOG entry says what breaks. On a release tag the
version being released decides, so 0.1.1 cannot carry a breaking change.

Features must stay additive: turning one on never removes or changes something that works without it.
That is what the `cargo hack` line checks.

The MSRV is `rust-version` in `Cargo.toml`, which the `msrv` job reads; the README and the book name it too.
It may rise in a minor 0.x release, never in a patch release.

## Rules for this repository

1. Priority: compliance, then ease of use, then performance. All three are wanted; in a conflict the
   earlier one wins. Compliance means following Home Assistant's documented APIs and the MQTT specification,
   and Home Assistant's source code where its documentation says nothing (`docs/compliance.md` names which).
2. Nothing about any real home: no real entity ids, names, addresses or tokens, in code, tests,
   fixtures, docs or commit messages. Fixtures describe a fictional home.
3. Public items are documented in full (see "Documentation"); comments inside code are sparse and never
   justify. Code and docs say what something does; the reasons go into commit messages and pull request
   descriptions. A comment in YAML or TOML is only for a line that cannot speak for itself (the version
   next to a pinned commit SHA, for example).
4. Few, well-known dependencies. `cargo deny check` must pass. The version of a dependency is written once, in
   `[workspace.dependencies]` of the root `Cargo.toml`; a crate adds only the features it needs.
   `book/listings` writes its own, because a test compares them with the installation page.
5. `cargo fmt --check`, `cargo clippy` and `cargo test` (the list above) pass on every commit.
6. The only file for AI coding assistants is the root `AGENTS.md`. No other instruction files, prompts,
   plans or notes for assistants are added.
7. Third-party GitHub Actions are pinned by full commit SHA, with the version in a trailing comment.

## Tests

- Unit tests sit next to the code; integration tests are in each crate's `tests/`.
- An automation is tested with the test kit (`crabode::testkit`, crate `crabode-testkit`): a `Scenario` with typed starting states, `advance`
  to move time, and exact expectations on the service calls. See
  [crates/crabode-testkit/README.md](crates/crabode-testkit/README.md).
- Tests run on Tokio's paused clock (`#[tokio::test(start_paused = true)]`) and need no network and no
  Home Assistant.
- Fixtures describe a fictional home (a porch, a hall, a studio). Never copy a snapshot of a real
  installation into a fixture; write the entities the test needs by hand.
- A bug fix comes with a test that fails without it.

### Tests against a real Home Assistant and broker

`crates/crabode-mqtt/tests/real_broker.rs`, `crates/crabode-runtime/tests/real_home_assistant.rs` and
`crates/crabode-runtime/tests/real_platforms.rs` check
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

`real_platforms` runs the same way, with `--test real_platforms`.
`scripts/throwaway.sh` makes both in podman or docker (Home Assistant on `127.0.0.1:28123`, Mosquitto on
`127.0.0.1:28883`, the release from `CRABODE_HA_VERSION`): it onboards Home Assistant, makes a token, adds the
MQTT integration and prints the variables. `scripts/real-world-tests.sh` then runs every ignored suite, records
the conformance cases afresh into a temporary folder and compares the fakes with them:

```sh
bash scripts/throwaway.sh up
eval "$(bash scripts/throwaway.sh env)"
bash scripts/real-world-tests.sh
bash scripts/throwaway.sh down
```

The CI workflow `Real world` does the same against the oldest and the newest supported Home Assistant
(`docs/compliance.md`). A new Home Assistant release follows the checklist in
[docs/compliance.md, "Keeping up"](docs/compliance.md#keeping-up). The ignored test `record` in
`crates/crabode-runtime/tests/conformance.rs` and `crates/crabode-mqtt/tests/conformance.rs` writes
`tests/fixtures/conformance/`, with ids, times, tokens and the address replaced.

## Fuzzing

Everything that parses bytes from a network or a file must never panic, hang or allocate without bound,
whatever it is given. The targets in `fuzz/` check that with [`cargo-fuzz`](https://github.com/rust-fuzz/cargo-fuzz)
(libFuzzer). `fuzz/` is a crate of its own, outside the workspace, so normal builds, `cargo deny` and the
API snapshots do not see it. It needs a nightly toolchain, a C++ compiler, and Linux or macOS (on Windows use WSL).

```sh
cargo install cargo-fuzz --version =0.13.2 --locked
cd fuzz
cargo +nightly-2026-11-26 fuzz list                    # the targets
cargo +nightly-2026-11-26 fuzz run mqtt_packet_decode corpus/mqtt_packet_decode seeds/mqtt_packet_decode \
  -- -max_total_time=600 -rss_limit_mb=2048 -timeout=30
```

| Target | What it feeds |
|---|---|
| `mqtt_packet_decode` | bytes to the MQTT packet decoder; a decoded packet must encode and decode again to itself |
| `mqtt_packet_roundtrip` | structured packets: encode, then decode gives the same packet |
| `mqtt_topic` | topic names and filters; the matcher against a second implementation |
| `mqtt_session_input` | bytes from a broker to a running client |
| `mqtt_entity_payloads` | payloads of commands and retained state, through the entities |
| `client_frames` | WebSocket frames and messages from Home Assistant to a running client, handshake included |
| `client_url` | the Home Assistant URL |
| `runtime_state` | state strings and attributes, read as every typed state |
| `runtime_cache` | `subscribe_entities` events applied to the state cache |
| `runtime_store` | a store file, opened, read, written and opened again |
| `codegen_raw` | the nine raw responses of Home Assistant, turned into a snapshot and into Rust |
| `codegen_snapshot` | a snapshot file, read, written and turned into Rust |

`fuzz/seeds/<target>/` holds a few small hand-made inputs. `corpus/` and `artifacts/` are generated and not
committed; a crash input is saved in `artifacts/<target>/`, and `cargo fuzz run <target> <that file>` replays it.
Run `cargo fuzz fmt <target> <file>` to see a structured input.

When a target finds a bug, fix it in the crate and add an ordinary test to that crate's own tests with the
minimised input, so that `cargo test` keeps it. Commit the input to `fuzz/seeds/<target>/` only when it is small.

A target reaches code through the public API. Where the code is private, the crate exposes it under
`#[cfg(fuzzing)]` (which `cargo fuzz` sets) in a hidden `fuzzing` module, so that the public API does not change.
For that, the items of `packet`, `topic` (`crabode-mqtt`) and `url` (`crabode-client`) are `pub` inside a private module, and
`#[cfg_attr(not(fuzzing), allow(unreachable_pub))]` sits on those three module declarations.

CI builds every target on each pull request (the `fuzz-build` job) and runs each for two minutes every
Monday (`.github/workflows/fuzz.yml`, also startable by hand). The toolchain date and the `cargo-fuzz` version
are written in both files.

## Reviewing a crate

A review goes through one crate in the order of the goals, and lists every finding with what was done
about it in the pull request's description.

1. **Compliance.** Every message, field and behaviour matches the source named in `docs/compliance.md`, for
   every supported Home Assistant release. The fakes do what the real servers do, or the difference is in
   the drift tables. A feature that needs a newer release than the oldest says which one.
2. **Compiles, therefore works.** No illegal state can be built. No string where a type could be checked.
   No panic outside of tests, except one that its `# Panics` section documents. The
   [Rust API guidelines](https://rust-lang.github.io/api-guidelines/checklist.html) are followed. Every
   future that is likely to sit in a `select!` is cancel safe, or says what is lost. Every promise the compiler
   keeps has a `compile_fail` doctest.
3. **Performance.** No needless allocation, clone or copy on a hot path. No task, lock or channel that a
   simpler structure could replace. No dependency or feature that is not needed.
4. **Repetition.** Code repeated within the crate, or in the programs that use it, becomes one helper when
   that makes the common case shorter or safer.
5. **Documentation.** The rules in "Documentation" below.

## Documentation

A user should understand the API from its documentation alone.

1. **Each crate's `README.md` is its crate documentation** (`#![doc = include_str!("../README.md")]`). It
   opens with one sentence on what the crate is and a quick example. Then it gives a map of the modules,
   a table of the cargo features, and links to the guides, the examples and the CHANGELOG. In a README,
   link items with reference links to docs.rs (`[`Ha`]: https://docs.rs/crabode/latest/crabode/struct.Ha.html`),
   so that the links work on GitHub too. In `//!` and `///`, use intra-doc links.
2. **Every public item has a doc.** The first paragraph is one or two lines: rustdoc shows it in lists
   and search results. After it comes what is true when, then these sections, in this order and with
   these headings, where they apply:
   - `# Errors`: on every function that returns a `Result`, also through a future. Give the cases, or link
     the error type and its methods.
   - `# Panics`: when it can panic, and the input that makes it panic.
   - `# Cancel safety`: on every public `async fn` and every method that returns a future. Say what is
     lost or kept when the future is dropped before it completes, as tokio's `mpsc::Receiver::recv` does.
   - `# Examples`: for the items a user reaches for first, and for any item whose use is not obvious from
     its signature.
3. **Every item named in prose is a link.** For long paths, put the link targets at the end of the doc
   comment (`[`close`]: Self::close`).
4. **Examples run.** `no_run` is only for code that needs a real server, and `ignore` is never used
   (use `text` or `console` for output that is not Rust). Code that would need a server runs against the
   fakes instead (`FakeHa`, `FakeBroker`), and one comment line shows what a program writes instead
   (`// In a program: .connect_to(url, token)`).
5. **Hide the setup, never the point.** Lines hidden with `# ` hold only imports, the runtime wrapper and
   the final `Ok(())`, and come only at the start and the end of a block.
6. **Every promise the compiler keeps has a `compile_fail` doctest,** next to a twin that compiles. The
   twin shows that it is the promised mistake that fails, not something else.
7. **Feature-gated items carry their feature on docs.rs** through `doc(cfg)`, not through prose.
8. **Examples in `examples/`:** one task each. Each starts with a `//!` that says what it shows and how
   to run it, and sets `required-features` in `Cargo.toml` when it needs a feature. The crate's README
   links them.
9. **Long explanations of one item go into a Markdown file** beside the code,
   `#[doc = include_str!("…/item.md")]`, instead of a long `///` block.
10. **A minimum Home Assistant release is stated:** an item that needs a newer release than the oldest
    supported one says which release, with a link to `docs/compliance.md`.
11. **CHANGELOG.md** follows [Keep a Changelog](https://keepachangelog.com/), with one file for the
    workspace. New entries go under `## [Unreleased]`, and each starts with the crate it is about.

## Branches and pull requests

- One short-lived branch per topic, based on the newest `main`.
- One pull request per topic; keep it small enough to review in one sitting.
- Rebase onto `main` before merging; do not merge `main` into the branch.
- A pull request is merged by rebase when CI is green. `main` is protected: changes come only through
  pull requests, merged by rebase, with "CI passed" and "Real world passed" green; history stays linear,
  and `main` cannot be force-pushed or deleted. Release tags (`v*`) cannot be moved or deleted.
- A commit message explains why the change is made first, then what it does, and says what was tested
  and what was not.

## Releasing

All crates share one version and are released together.

1. Under `## [Unreleased]` in `CHANGELOG.md`, every change of the release is written down.
2. `scripts/release.sh X.Y.Z` on a branch sets the version of the workspace and of the internal
   dependencies, updates `Cargo.lock`, and turns the `[Unreleased]` entries into a dated `[X.Y.Z]` section.
   For a new minor version it names the docs that show the old one. The result goes in through a pull
   request.
3. After the merge, the release commit on `main` is tagged:
   `git tag -a vX.Y.Z -m "crabode X.Y.Z" && git push origin vX.Y.Z`.

The tag starts `.github/workflows/release.yml`. It checks that the tag matches the workspace version, is
on `main` and has a dated CHANGELOG section; runs CI and the real-world tests on the tagged commit; builds
`crabode-codegen` for Linux (x86_64 and aarch64, musl), macOS (aarch64 and x86_64) and Windows; publishes
the crates to crates.io through trusted publishing (no token is stored); and makes the GitHub release with
the CHANGELOG section, the programs, a `.sha256` file for each and `SHA256SUMS`. `cargo binstall
crabode-codegen` finds the programs there.

When a step fails after some crates are published, fix the cause and run the workflow again for the same
tag (Actions, Release, Run workflow, with the tag): crates already on crates.io are skipped, and an existing
GitHub release is updated. A pull request that changes the workflow, `scripts/release.sh` or the manifest
of `crabode-codegen` runs it as a dry run: the checks and the programs, no publishing and no release.

## Licence

Contributions are licensed under the MIT licence, like the rest of the project.
