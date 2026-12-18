# crabode-codegen

Turns one Home Assistant into typed Rust: a constant per entity (grouped by domain and by area), a type per
service, and the services as methods of the handles, so `light::PORCH.turn_on().brightness_pct(50)` is checked
by the compiler and a misspelled entity or a wrong service field does not build.

This is a tool first: install the command, and depend on [`crabode`](https://github.com/Jacob-Steentoft/crabode)
for the code it writes. The generated code names `::crabode`; a program that depends on `crabode-runtime` and
not on `crabode` generates with `--runtime-crate ::crabode_runtime`. The library, further down, is for a tool
of your own that takes the same steps (a `cargo xtask`). The repository is private for now, so `--git` needs
access to it.

```text
# Until it is published; after that: cargo install crabode-codegen
cargo install --git https://github.com/Jacob-Steentoft/crabode crabode-codegen

# Ask a running Home Assistant for its schema (read-only; no states are stored) and commit the file.
HA_URL=http://homeassistant.local:8123 HA_TOKEN=... crabode-codegen fetch --out snapshot.json

# Write the Rust. No Home Assistant is needed, and the same snapshot always gives the same bytes.
crabode-codegen generate --snapshot snapshot.json --out-dir src/generated
```

The library does the same from Rust: a `Snapshot` of the schema, `generate::generate` from it, and
`generate::write` to put the files in a folder (only the ones that changed are written; `WriteMode::Check`
writes nothing and says what would change):

```rust
use crabode_codegen::generate::{Options, generate};
use crabode_codegen::schema::{Entity, EntityId, Snapshot};

let mut snapshot = Snapshot::new("2026.1.0");
snapshot
    .entities
    .insert(EntityId::new("light.porch").unwrap(), Entity::default());

let generated = generate(&snapshot, &Options::default())?;
let entities = &generated.files["entities.rs"];
assert!(entities.contains("pub const PORCH: Light = Light::new(\"light.porch\");"));
assert!(entities.contains("use ::crabode::entity::Light;"));
# Ok::<(), crabode_codegen::generate::GenerateError>(())
```

A tool that wraps the library (a `cargo xtask`, say) takes the same steps as the command: [`fetch_snapshot`]
asks a running Home Assistant and refuses a snapshot that holds the access token, [`Snapshot::read`] and
[`Snapshot::write`] keep the file, [`write`] fills the folder, and [`Options::regenerate_command`] puts the
tool's own command in the header of the files.

## Map

| Item | What it is |
|---|---|
| [`fetch`] | Asks a running Home Assistant: [`fetch_snapshot`] for a [`Snapshot`], [`fetch_raw`] for the answers as they came. Needs the `fetch` feature. |
| [`raw`] | [`RawDump`]: the nine answers of Home Assistant, read from and written to a folder. They hold live values; never commit them. |
| [`schema`] | [`Snapshot`]: the schema of one home, with no live values, as JSON. Build it from a dump, merge it with the last one, [`Snapshot::read`] and [`Snapshot::write`] it. |
| [`generate`] | [`generate::generate`] turns a snapshot into Rust files; [`write`] puts them in a folder; [`Options`] says which runtime crate they name and which command regenerates them. |
| [`error`] | [`Error`], and the [`Warning`]s about what was skipped while a snapshot was built. |

## Cargo features

| Feature | On by default | What it adds |
|---|---|---|
| `cli` | yes | The `crabode-codegen` command (needs `clap`). Without it the crate is a library only. |
| `fetch` | yes | The [`fetch`] module and, with `cli`, the `fetch` subcommand. Without it the crate is the snapshot model and the generator, without tokio or the WebSocket client. |
| `rustls` | no | `https://` and `wss://` addresses for `fetch`. |

## More

- What the generated code looks like, how names are made, and which lints it excuses: [`generate`].
- How the generator works and why: [docs/design.md](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/design.md);
  what it follows: [docs/compliance.md](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md).
- Changes: [CHANGELOG](https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md).

[`fetch`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/fetch/index.html
[`fetch_snapshot`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/fetch/fn.fetch_snapshot.html
[`fetch_raw`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/fetch/fn.fetch_raw.html
[`raw`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/raw/index.html
[`RawDump`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/raw/struct.RawDump.html
[`schema`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/schema/index.html
[`Snapshot`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/schema/struct.Snapshot.html
[`Snapshot::read`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/schema/struct.Snapshot.html#method.read
[`Snapshot::write`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/schema/struct.Snapshot.html#method.write
[`generate`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/generate/index.html
[`generate::generate`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/generate/fn.generate.html
[`write`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/generate/fn.write.html
[`Options`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/generate/struct.Options.html
[`Options::regenerate_command`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/generate/struct.Options.html#structfield.regenerate_command
[`error`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/error/index.html
[`Error`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/error/enum.Error.html
[`Warning`]: https://docs.rs/crabode-codegen/latest/crabode_codegen/error/struct.Warning.html
