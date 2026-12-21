# The life of a program

After this page you can read the log of a running crabode program and know why it says what it says. You
can start a new automation in dry run next to ones that are live, and stop the program cleanly. You will
know what happens when the connection drops, when Home Assistant restarts, and when an automation fails.

## The program

```rust
{{#rustdoc_include ../../listings/examples/house_program.rs:house_program}}
```

A crabode program is an ordinary Rust program with a [`Runtime`](https://docs.rs/crabode/latest/crabode/struct.Runtime.html)
in `main`. You make it with
[`Runtime::builder()`](https://docs.rs/crabode/latest/crabode/runtime/struct.Runtime.html#method.builder)
and tell the builder what you need:

- **How to connect.** [`connect_from_env`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.connect_from_env)
  reads the address and the token from the environment, or from the Supervisor when the program runs as a
  Home Assistant app ([Environment variables](../appendices/environment-variables.md) has them all, and
  [Running it](../running.md) the ways to run). `connect_to(url, token)` takes them as values, and
  `connect_to_supervisor()` is for an app.
- **Where to keep state.** [`store`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.store)
  takes a [`Store`](https://docs.rs/crabode/latest/crabode/struct.Store.html), as [Remembering](remembering.md)
  shows.
- **The automations.** [`automation(name, function)`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.automation)
  registers a function that is called with a fresh `Ha` each time the automation starts. The name is for the
  logs, for dry run and for the keys of the automation's store, so keep it.
- **What is live.** `dry_run_except`, in a moment.

[`build`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.build) checks the
settings and connects to nothing. It refuses two automations with the same name, a setting that makes no
sense, a name in a dry-run setting that no automation has, and not being told how to connect. All of these
are a [`BuildError`](https://docs.rs/crabode/latest/crabode/runtime/enum.BuildError.html). `run().await`
then runs until you stop it.

`program` is a function of its own, and `main` hands it a builder that is connected to a real Home Assistant.
A test hands it one that is connected to a fake:

```rust
{{#rustdoc_include ../../listings/examples/house_program.rs:test_program}}
```

## What happens when it connects

The runtime makes a connection and does this, in order:

1. It connects and authenticates. An attempt that takes more than 30 seconds counts as failed.
   (A URL that cannot be used, malformed or `https` without TLS support, or a token that Home Assistant
   refuses, stops the run: [`run`](https://docs.rs/crabode/latest/crabode/struct.Runtime.html#method.run) returns a
   [`RunError`](https://docs.rs/crabode/latest/crabode/runtime/enum.RunError.html), because the answer would be the same. Home Assistant counts failed logins, and bans the
   address they come from when `http: login_attempts_threshold` is set. A host that cannot be reached is tried
   again.)
2. It waits until Home Assistant says it is running. While Home Assistant is still starting it asks every
   five seconds, and with an administrator's token it also listens for the event that Home Assistant fires
   when it has started.
3. It takes a snapshot of all the states, and from then on follows every change, with no gap.
4. It starts every automation, each with a fresh [`Ha`](https://docs.rs/crabode/latest/crabode/struct.Ha.html).

That is a **generation**: the lifetime of one connection. The log says when it starts, with what Home
Assistant it is, how many entities there are, and which automations are in dry run.

## Generations and reconnects

A generation ends when the feed of states ends, for whatever reason: the connection is lost, Home Assistant
closes it or restarts, a heartbeat gets no answer. Then:

1. Every automation, and every task that it spawned, is cancelled.
2. The runtime waits until they are all gone, and closes the connection.
3. After a wait, it connects again, and starts the next generation.

The wait is one second after the first failure, and doubles after each one up to a minute. It starts again
from one second when a generation has lasted a minute. Two generations never overlap: no task of the old
one is still running when the new one starts. You can set the waits with
[`reconnect_backoff`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.reconnect_backoff)
and a [`Backoff`](https://docs.rs/crabode/latest/crabode/runtime/struct.Backoff.html).

So an automation never has to notice a reconnect. It is started again from the top, with the states as
they are now:

```rust
{{#rustdoc_include ../../listings/src/concepts/life_of_a_program.rs:porch_light}}
```

The waits here are levels: `wait_until(PORCH_MOTION.on())` returns at once if there is motion now. After a
reconnect during motion the automation turns the light on again. That is harmless, and it is why the book
asks you to make actions safe to repeat.

```rust
{{#rustdoc_include ../../listings/src/concepts/life_of_a_program.rs:test_reconnect}}
```

`ha.generation()` is the number of the generation, and every log line of an automation carries it.

> **Note:** An action that is not safe to repeat, such as a notification, needs a mark that survives: a
> value in the [store](remembering.md), or a [`Cooldown`](https://docs.rs/crabode/latest/crabode/struct.Cooldown.html).
> What an automation was in the middle of is not remembered. A wait for "two minutes without motion" starts
> over.

## Home Assistant restarting

A restart of Home Assistant looks like any lost connection to the runtime, with one difference: when it
connects again, Home Assistant may still be starting. The runtime logs that it is waiting, and does not start
the automations until Home Assistant says it is running.

Even then some entities are only restored from Home Assistant's registry, and shown as unavailable, until
their integration has loaded. Crabode treats such an entity as *not loaded*, and not as unavailable: every
condition on it is false (`on()` and `off()` too), so a restart does not look like all your devices dropping
off together.

```rust
{{#rustdoc_include ../../listings/src/concepts/life_of_a_program.rs:test_home_assistant_restart}}
```

## An automation that fails

An automation that returns an error, or panics, is logged, and started again from its first line after a
wait. The tasks that it spawned are cancelled first. The other automations are not disturbed.

```rust
{{#rustdoc_include ../../listings/src/concepts/life_of_a_program.rs:flaky}}
```

This one fails on its first start, panics on its second, and runs on its third, and it counts its starts in
its [store](remembering.md) to do it.

```rust
{{#rustdoc_include ../../listings/src/concepts/life_of_a_program.rs:test_flaky}}
```

The wait before a restart is one second after the first failure of an automation, and doubles each time, up
to five minutes. An automation that ran for five minutes before it failed starts over at one second. Each
automation has its own count, and a new generation sets it to zero again. You can change this with
[`restart_backoff`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.restart_backoff).

An automation that returns `Ok(())` is finished for this generation. The runtime logs `automation finished`
and starts it again in the next generation.

A failure that you will meet more often is a service call that Home Assistant refuses. With `?` it ends the
run, and the automation starts again:

```rust
{{#rustdoc_include ../../listings/src/concepts/life_of_a_program.rs:test_restart_after_error}}
```

> **Note:** `?` is a decision. An error ends the automation and starts it again from the top. If you want
> to carry on after an error, handle it where it happens: log it, and go on.

> **Note:** Crabode catches a panic only with the default `panic = "unwind"`. With `panic = "abort"` in
> `Cargo.toml`, a panic in an automation ends the program.

An error that comes while the connection is ending is not a failure of the automation. The runtime sees
that the generation is over, and the next generation starts it as usual.

## Dry run

A new automation that you do not trust yet can run for real, read the real states and wait for the real
changes, and send nothing. This is dry-run mode, and each automation has its own:

- `dry_run(true)` puts every automation in dry run.
- [`dry_run_except(["goodnight"])`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.dry_run_except)
  puts every automation in dry run but the ones named. That is the safe way to add an automation to a
  program that is live: it is in dry run until you add its name.
- [`dry_run_for("porch_light", true)`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.dry_run_for)
  decides for one automation, whatever the others do. It has the last word.

The order of the calls does not matter, except between `dry_run` and `dry_run_except`, where the last one
counts. A name that no automation has is an error from `build`, and it lists the names there are:

```rust
{{#rustdoc_include ../../listings/src/concepts/life_of_a_program.rs:test_unknown_name}}
```

In dry run, every call that goes through `ha.call` is written to the log, and not sent. Here is the log of
the program above when the porch has motion, with `porch_light` in dry run and `goodnight` live. It comes
from a run against the fake Home Assistant of the test kit:

```text
2026-12-21T19:07:49.152692Z  INFO crabode_runtime::runtime: generation started generation=1 ha_version="2026.12.0" entities=2 automations=2 dry_run=false dry_run_automations=["porch_light"]
2026-12-21T19:07:49.152906Z  INFO crabode_runtime::runtime: automation started automation=porch_light generation=1 start=1 dry_run=true
2026-12-21T19:07:49.152996Z  INFO crabode_runtime::runtime: automation started automation=goodnight generation=1 start=1 dry_run=false
2026-12-21T19:07:49.153604Z  INFO automation{name=porch_light generation=1}: crabode_runtime::call: dry run: service call not sent domain="light" service="turn_on" target={"entity_id":["light.porch"]} data={"brightness_pct":30} return_response=false
2026-12-21T19:07:49.154167Z  INFO crabode_runtime::runtime: generation ended: shutting down generation=1 lasted=2ms
```

In `generation started`, `dry_run` is true only when every automation is in dry run, and `dry_run_automations`
lists the ones that are.

The line `dry run: service call not sent` has what the call would have been: `domain`, `service`, the `target`
(left out for a call without one) and the `data`, both as JSON, and `return_response`. Put it next to what the
automation that you are replacing did. `ha.is_dry_run()` tells an automation which mode it is in.

Some things are different in dry run, and cannot be helped:

- `ha.call` returns `Outcome::DryRun`. [`call_for_response`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.call_for_response)
  cannot answer without sending, and fails with `ServiceErrorKind::DryRun`.
  [`query`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.query) is for a service that only
  reads, such as a forecast, and is sent in dry run as well. That it changes nothing is your promise.
- `fire_event` and `execute_script` are only logged. Subscribing to triggers works as usual.
- Writes to the store are real, because the store is the program's own state.
- Nothing that was not sent has a context, so no change is the program's own (`is_own` is always `false`),
  and an automation that waits for the effect of its own call waits for the effect of the live automation
  next to it, or for nothing.
- The call limit applies. Each automation may make a burst of 100 calls and then one a second, by default,
  and a call over the limit fails with `RateLimited` in dry run too.

## Stopping

[`run`](https://docs.rs/crabode/latest/crabode/struct.Runtime.html#method.run) runs until the process is told
to stop: SIGTERM or SIGINT (Ctrl-C) on Unix, and Ctrl-C elsewhere. A service manager or a container sends
SIGTERM. The runtime logs `shutting down` with the name of the signal, cancels every automation and task,
closes the connection, and returns `Ok(())`.

[`run_until(future)`](https://docs.rs/crabode/latest/crabode/struct.Runtime.html#method.run_until) is the same
with a stop signal of your own: it stops when `future` completes. Dropping the future that `run` or
`run_until` returned stops everything too, without waiting for it.

A task that never waits for anything cannot be cancelled, and holds up the stop as it holds up a
reconnect. The runtime warns every ten seconds that it is waiting for such tasks.

## Logging

Crabode logs through [`tracing`](https://docs.rs/tracing), and the program picks what happens to the log.
`tracing_subscriber::fmt::init()` in `main`, above, prints it to the terminal. It reads the level from
`RUST_LOG`, with or without the `env-filter` feature of `tracing-subscriber`. With `env-filter`, an unset
`RUST_LOG` means errors only, so set `RUST_LOG=info` or you will see nothing of the lines below but the
errors. [Running it](../running.md) has the details.

What the runtime says:

| Level | What |
|---|---|
| `INFO` | `generation started`, `generation ended: shutting down`, `automation started` (with `dry_run`), `automation finished`, `connecting to Home Assistant again after a wait` (with `retry_in`), `automation will be started again after a wait` (with `retry_in`), the dry-run calls, `shutting down` |
| `WARN` | `generation ended`, with the reason and how long it lasted; a connection that could not be made, or took too long |
| `ERROR` | `automation failed` and `automation panicked`, with the error or the message of the panic, and `cannot connect to Home Assistant; giving up`, when the token or the address cannot work (the run ends with a `RunError`) |

For example, from the same kind of run, with an automation that always fails:

```text
2026-12-21T19:04:38.393047Z ERROR crabode_runtime::runtime: automation failed automation=bad generation=1 error=the lamp does not answer
2026-12-21T19:04:38.393057Z  INFO crabode_runtime::runtime: automation will be started again after a wait automation=bad generation=1 retry_in=1s
2026-12-21T19:04:38.393622Z  INFO crabode_runtime::runtime: automation started automation=bad generation=1 start=2 dry_run=false
2026-12-21T19:04:38.393633Z ERROR crabode_runtime::runtime: automation failed automation=bad generation=1 error=the lamp does not answer
2026-12-21T19:04:38.393639Z  INFO crabode_runtime::runtime: automation will be started again after a wait automation=bad generation=1 retry_in=2s
```

An automation and its tasks run inside a span called `automation`, with the fields `name` and `generation`.
What you log with `tracing::info!` in an automation, as the `heartbeat` of [Doing several things](several-things.md)
does, carries both. The access token is never logged.

## Summary

- A generation is the life of one connection. When it ends, everything of it is cancelled, and the next one
  starts every automation again after a backoff, with the states as they are.
- Waiting is level-based, so make actions safe to repeat, and keep a mark in the store for the ones that
  are not.
- An automation that fails or panics is logged and started again after a growing wait. `Ok(())` finishes it
  until the next generation.
- `dry_run_except` and `dry_run_for` give each automation its own mode. In dry run each call is logged with
  what it would have been, and nothing is sent.
- `run` stops at SIGTERM or Ctrl-C and cancels everything. The log is `tracing`: pick your own subscriber.
