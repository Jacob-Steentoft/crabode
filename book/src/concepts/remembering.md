# Remembering

After this page you can keep a little state across a restart of your program: a flag, a time, a count. You
will know what survives a reconnect and what does not, and where the file is.

## What is lost, and when

An automation is a function that the runtime calls again whenever it has to start it afresh (see
[The life of a program](life-of-a-program.md)). Whatever lived in the function, in local variables and in
the waits it was in the middle of, is gone then. That is by design: the automation reads the states as they
are and goes on from there.

For most automations that is all they need. A few have to remember something that is not in any state,
such as "I already sent this reminder". This is what survives what:

| | A reconnect, or Home Assistant restarting | An automation that failed and starts again | The program restarting |
|---|---|---|---|
| Variables and waits of the automation | lost | lost | lost |
| A [`Cooldown`](https://docs.rs/crabode/latest/crabode/struct.Cooldown.html) made outside the automation | kept | kept | lost |
| The [`Store`](https://docs.rs/crabode/latest/crabode/struct.Store.html), in memory (the default) | kept | kept | lost |
| The `Store`, in a file | kept | kept | kept |

The [`Store`](https://docs.rs/crabode/latest/crabode/struct.Store.html) is the tool for the last row.

## Typed values by key

A store holds values by key, and the type of a value is whatever you give it, as long as it can be turned
into JSON and back: numbers, text, lists, a `Timestamp`, a type of your own that derives `Serialize` and
`Deserialize`.

```rust
{{#rustdoc_include ../../listings/src/concepts/remembering.rs:garage_reminder}}
```

This automation tells you once that the garage door has been open for half an hour. Look at what it keeps:

- `ha.store().get::<Timestamp>("told_at")?` reads the value, as a `Timestamp`. It returns `Ok(None)` when
  there is nothing under that key, and an error when there is something that is not a `Timestamp`.
- `set` and `remove` are `async`: the value is on disk when they return.
- The value is a time, not a flag, so that the file says when the reminder went out.

Why the automation needs the store: after the program restarts, the door may still be open. The wait for
"open for half an hour" starts over, since a hold in progress does not survive. Half an hour later the
automation reaches the `if` again, finds `told_at`, and does not send a second message. When the door closes
the key is removed, so that the next time it is left open you are told again. The key is also removed at the top of the loop when the door is closed. If the program stops with `told_at` set and the door closes before it is back, the mark would otherwise stay, and the next time the door is left open you would get no reminder.

The test restarts the program in the middle of it:

```rust
{{#rustdoc_include ../../listings/src/concepts/remembering.rs:test_garage}}
```

A scenario of the [test kit](../testing.md) has a store in memory. `Scenario::remembers` puts a value in it
before the program starts, as if an earlier run had kept it, `run.remembered` reads it, and
`run.restart_program()` stops the program and starts a new one that keeps the same store.

> **Note:** A value that is not the type you ask for is an
> [error](https://docs.rs/crabode/latest/crabode/enum.StoreError.html), not `None`: `get::<bool>` on a key that
> holds a time says so. The value stays as it was, and so does every other key.

The compiler keeps non-JSON types out. A type that does not implement `Serialize` cannot be stored:

```rust,compile_fail
{{#include ../../listings/compile_fail/store_needs_serde.rs:store_needs_serde}}
```

```console
error[E0277]: the trait bound `Visit: serde::Serialize` is not satisfied
```

A type that does implement it can. (You need `serde` with its `derive` feature in your `Cargo.toml` for your own types.)

```rust
{{#rustdoc_include ../../listings/compile_fail/store_takes_serde.rs:store_takes_serde}}
```

## Your own store and the shared one

`ha.store()` is a view of the store that belongs to this automation: its keys are prefixed with the name
the automation was registered with. Two automations can both use the key `told_at` and not meet.
[`ha.shared_store()`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.shared_store) is the store
of the whole program, for state that several automations share.

```rust
{{#rustdoc_include ../../listings/src/concepts/remembering.rs:shared}}
```

`note_the_night` writes the time that the night began, and `report_the_night` reads it in the morning and
logs how long it was. Neither knows the other, and the key is the contract between them.

```rust
{{#rustdoc_include ../../listings/src/concepts/remembering.rs:test_shared}}
```

> **Note:** The name of an automation is part of every key of its own store. If you rename the automation
> in `Runtime::builder().automation("garage_reminder", ...)`, it no longer finds what it kept under the old
> name. Keys in the shared store are yours to keep apart.

## Where the file is

By default the runtime's store is in memory, and it is empty when the program starts. To keep it, open a
file and give it to the runtime:

```rust
{{#rustdoc_include ../../listings/examples/house_program.rs:main}}
```

This is the `main` of the program in [The life of a program](life-of-a-program.md). The two lines that matter here are
`Store::open("crabode-state.json")?` and `.store(store)`. [`Store::open`](https://docs.rs/crabode/latest/crabode/struct.Store.html#method.open)
takes any path, which it makes absolute when it opens the file, so that the store does not move if the
working directory does. A file that does not exist is an empty store, and the first write creates it. The
directory has to exist.

Put the file in a folder that is not thrown away when the program is updated. In a container, that is a
folder you have mounted, and not the image.

```rust
{{#rustdoc_include ../../listings/src/concepts/remembering.rs:file}}
```

The file is one JSON object with a key for each value, sorted and indented. You can read it, and edit it
when the program is not running. The key of a value in your own store is the name of the automation, a `/`,
and the key:

```json
{
  "garage_reminder/told_at": "1970-01-01T00:00:00Z",
  "guests": [
    "Alex",
    "Sam"
  ]
}
```

That is the file that the function above writes, and the test checks it:

```rust
{{#rustdoc_include ../../listings/src/concepts/remembering.rs:test_file}}
```

### Writes

- `get` reads from memory and never touches the file, which `open` reads once.
- Every `set` and `remove` writes the whole file anew: the content goes to `<name>.tmp`, which is flushed
  to disk and renamed over the old file. A crash or a power cut leaves the old file or the new one, never
  half of one. That is why the store is for little state: a flag, a time, a count. It is not a database.
- When a write fails, the error comes back from the `set` that asked for it, and nothing changed.

> **Note:** One program per file. `Store::open` takes a lock on `<name>.lock`, and a second `open` of the same
> file fails with `StoreError::Locked` until every handle of the first store is dropped. A second program on the
> same file (say, a new version tried in dry run beside the live one) needs a file of its own.

> **Note:** There is no read-modify-write in one step. Two tasks that each `get` a counter and `set` it one
> higher can count once. Writing to the store is real in dry-run mode too, because it is the program's own
> state.

## Summary

- Variables and waits are lost whenever an automation starts again. A [`Store`](https://docs.rs/crabode/latest/crabode/struct.Store.html)
  keeps typed values by key, in memory or in a file.
- `ha.store()` is the automation's own, and `ha.shared_store()` is shared by the whole program.
- `Store::open(path)` and `Runtime::builder().store(...)` keep it across a restart of the program. The file
  is one JSON object, replaced atomically on every write.
- Keep little state in it, and one program per file.
