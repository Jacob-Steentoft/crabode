# Generating your home

Home Assistant knows which entities, areas and services your home has. crabode asks it once, and writes Rust for the answer. When you have read this page you will be able to run the two commands that do this, tell what is in the generated code, and keep that code up to date.

It takes two steps, and they are separate on purpose:

1. **`fetch`** asks a running Home Assistant and writes a _snapshot_: one JSON file with the names and ids of everything it has. It only reads. The snapshot holds the schema of your home and no live values: no states, no locations.
2. **`generate`** turns the snapshot into Rust. It does not need Home Assistant, and the same snapshot always gives the same bytes.

## Fetch a snapshot

Give `fetch` the address of Home Assistant and a token (see [Installation](installation.md) for where the token lives), and say where the snapshot goes:

```console
$ export HA_URL=http://homeassistant.local:8123
$ export HA_TOKEN=...
$ crabode-codegen fetch --out snapshot.json
```

If the token is in a file, name the file instead of setting `HA_TOKEN`: `crabode-codegen fetch --token-file ~/.ha-token --out snapshot.json`. The address can also be given with `--url`. `fetch` gives up after 30 seconds; `--timeout <SECONDS>` changes that.

It prints what it found, and writes the snapshot:

```console
Home Assistant 2026.12.0
34 entities in 17 domains
  binary_sensor      4
  light              6
  sensor             8
  ...
wrote snapshot.json
```

(The numbers are those of the book's own house; yours will differ.)

The snapshot is merged with the one that is already there. What an entity reports depends on the moment: a light that is off has no brightness, and a device that is unavailable has no attributes. So the new snapshot keeps what the old one knew about an entity that is still there, and what Home Assistant says now replaces the rest. `--fresh` starts without the old snapshot, and `--previous <FILE>` merges with another file.

`fetch` refuses to write a snapshot that holds the access token. It never prints the token either.

> **Note:** `--save-raw <DIR>` also writes the nine raw answers of Home Assistant to a folder. They have live values in them: states, locations, serial numbers. Never commit that folder. You only need it to report a problem with the generator.

## Generate the Rust

```console
$ crabode-codegen generate --snapshot snapshot.json --out-dir src/generated
```

This writes a folder of modules. It prints a summary of the snapshot, then one line for each file, saying `wrote` or `unchanged`; a file whose content did not change is not written, so it keeps its modification time and Cargo does not rebuild because of it.

Then mount the folder in your program, at the top of `src/main.rs`:

```text
mod generated;
```

The folder belongs to the generator. It writes its files again on every run and removes the ones it no longer produces, so do not edit them, and do not put a file of your own in the folder. If there is anything in it that the generator did not write, it refuses to touch the folder rather than risk your work.

## What is in `generated/`

| File | What it holds |
|---|---|
| `entities.rs` | A constant for each entity, in a module for each domain: `entities::light::PORCH` is `light.porch`. Each domain also has an `ALL` with every entity of it. |
| `areas.rs` | A module for each area, with its id (`AREA`), its name (`NAME`) and its entities by domain: `areas::porch::light::PORCH`. |
| `floors.rs` | The id of every floor, as a constant. |
| `labels.rs` | The id of every label, as a constant. |
| `services.rs` | A type for each service, in a module for each domain: `services::light::TurnOn` is `light.turn_on`, with a method for each field of the service. |
| `prelude.rs` | The services as methods of the entity handles: with it in scope, `light::PORCH.turn_on()` builds a `services::light::TurnOn`. |
| `mod.rs` | The module that ties them together, and documents them. |

The names of the entities, areas and services come from their ids in Home Assistant, in upper case for constants. Here are the entities, areas, floors and labels of the book's house:

```rust
{{#rustdoc_include ../../listings/src/getting_started.rs:names}}
```

Each constant has the _handle_ type of its domain: `light::PORCH` is a [`Light`](https://docs.rs/crabode/latest/crabode/entity/struct.Light.html), and `binary_sensor::PORCH_MOTION` is a [`BinarySensor`](https://docs.rs/crabode/latest/crabode/entity/struct.BinarySensor.html). A handle is only the id with a type on it. It carries no state, so you can copy it, keep it in a `const`, and pass it around. A sensor also carries the type of its value, when the snapshot knows it: `sensor::OUTDOOR_TEMPERATURE` is a [`Sensor<f64>`](https://docs.rs/crabode/latest/crabode/entity/struct.Sensor.html), because that sensor reports numbers. [Entities and states](../concepts/entities-and-states.md) is about the handles and what reading one gives.

An entity that has no area is only in `entities`. An entity belongs to its own area or, if it has none, to the area of its device.

The services are methods of the handles, once you bring the prelude into scope with `use generated::prelude::*;`:

```rust
{{#rustdoc_include ../../listings/src/getting_started.rs:services}}
```

The fields that a service requires are the arguments of the method, and the others follow as methods of what it returns: `brightness_pct(80)` is a field of `light.turn_on`. A list of handles has the same methods as one handle, so `PORCH_LIGHTS.turn_off()` turns off every light in the list. A service can also be aimed at an area, a floor or a label, instead of at entities: `services::light::TurnOff::new(PORCH_AREA)`.

What each type holds is checked by the compiler, and so is where it goes. A field the service does not have, or an entity of another domain, does not compile. [The tutorial](../tutorial.md) shows what that looks like. [Areas, floors and labels](../concepts/areas-floors-labels.md) says more about aiming a call at a place.

The service types are built to be passed to [`Ha::call`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.call), which sends them. [Service calls](../concepts/service-calls.md) covers what comes back.

## Commit it

Commit both `snapshot.json` and `src/generated/`. The generated code is the same for the same snapshot, so a diff shows what changed in your home: a new device is a few new constants, and a renamed entity is a removed one and a new one.

Two small things keep that true everywhere:

- **Check it in CI.** `generate` with `--check` writes nothing; it lists the files that would change and fails if there are any. Put it in your CI so that nobody commits a snapshot without its generated code:

  ```console
  $ crabode-codegen generate --snapshot snapshot.json --out-dir src/generated --check
  ```

  When everything is in step, it ends with `src/generated is up to date`. When it is not, it lists the files and says to run `generate` without `--check`.

- **Keep the line ends the same.** The generated files have `\n` line ends. Git on Windows can check files out with `\r\n`; the generator counts such a file as unchanged and leaves it alone, but to have the same bytes on every machine, add a line to `.gitattributes`:

  ```text
  src/generated/*.rs text eol=lf
  ```

A new version of `crabode-codegen` may lay the same code out differently, so regenerating after you update it can change files even if your home did not change.

## When your home changes

Add a device, rename an entity, make a new area: fetch and generate again.

```console
$ crabode-codegen fetch --out snapshot.json
$ crabode-codegen generate --snapshot snapshot.json --out-dir src/generated
```

The new device's constants appear. An entity that was removed or renamed in Home Assistant is gone from the generated code, and the compiler then points at every automation that still names it. That is the point of generating the code: the program does not build until the automations are brought up to date, instead of failing at three in the morning.

## What the generator renamed

Now and then the generator writes a note instead of an item. The two in the book's house are typical. A service field whose name is a Rust keyword (`type`) becomes a raw identifier (`r#type`), and a field whose name a type has already (`data`) gets an underscore (`data_`). The note says which, so that you can find the name.

## Summary

- `crabode-codegen fetch` reads your Home Assistant and writes `snapshot.json`; it only reads, and the snapshot holds no states.
- `crabode-codegen generate` writes Rust from the snapshot: entities, areas, floors, labels, service types and a prelude that makes the services methods of the handles.
- Mount the folder with `mod generated;`, and `use generated::prelude::*;` where you call services.
- Commit the snapshot and the generated code, run `generate --check` in CI, and set `text eol=lf` in `.gitattributes`.
- After a new device or a rename, run `fetch` and `generate` again.

Next: [Hello, house](hello-house.md).
