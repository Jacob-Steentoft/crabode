# Doing several things

After this page you can run several things at once inside one automation, race two waits against each
other, and tell which futures you may safely drop half-way. You will know what `.await` means here, with no
async Rust assumed.

## An automation is one future

Every automation in this book is an `async fn`. Calling an `async fn` does not run it. It gives you a
*future*: a value that describes the work, and that does nothing until something polls it. The runtime polls
the future of each automation. Where the code says `.await`, the future says "I cannot go on yet" and the
runtime is free to run something else, on the same thread, until what it waits for has happened. A wait that
lasts three hours costs no thread and no CPU.

Rust's async code is run by an executor, and crabode uses [Tokio](https://tokio.rs/). The
[Tokio tutorial](https://tokio.rs/tokio/tutorial) is the place to learn all of it, and the
[primers](../getting-started/primers.md) have the short version. Three facts are enough for this page:

1. **An automation does one thing at a time.** While it waits at an `.await`, it does nothing else. A loop
   that waits for motion in the hall cannot, at the same moment, wait for motion on the porch.
2. **Dropping a future cancels it.** The future stops at the `.await` where it was, and the code after it
   never runs. That is how the runtime ends an automation when the connection is lost: it drops it. It is
   also what happens to every future that loses a `select!`, as you will see.
3. **Tasks are futures that run next to each other.** Starting one with `ha.spawn` gives you a second
   thing that waits and acts, while the automation goes on with its own.

## One task per room

Two rooms, each with its own motion sensor and its own lamp, each with its own timer. In one loop that would
not work: while it waited two minutes for the hall to be quiet, it would miss the porch. So each room gets a
task.

```rust
{{#rustdoc_include ../../listings/src/concepts/several_things.rs:motion_lights}}
```

`light_when_motion` is the whole behaviour of one room: wait for motion, turn the lamp on, wait for two quiet
minutes, turn it off. It knows nothing about the other rooms.

[`Ha::spawn_each`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.spawn_each) starts it once
for each item of a list, as a task, and waits for all of them. The closure gets a clone of `Ha` and one
item, and returns the future of the task. Here the tasks never end, so `spawn_each` never returns, until a
task fails. The first one that fails ends the call with its error (a panic counts as a failure, as
[`TaskLost`](https://docs.rs/crabode/latest/crabode/ha/struct.TaskLost.html)). All the other tasks are
cancelled, and the automation fails, and the runtime starts it again after a wait.

```rust
{{#rustdoc_include ../../listings/src/concepts/several_things.rs:test_motion_lights}}
```

In the test, the porch and the hall are on their own clocks: the porch light goes out two minutes after its
motion stopped, the hall light a minute later.

```rust
{{#rustdoc_include ../../listings/src/concepts/several_things.rs:test_one_failing}}
```

That is what the first failing room costs: the whole automation is restarted, and the rooms start over.
If a room should fail alone, handle its errors inside its task and log them.

## `spawn` and `Task`

[`Ha::spawn`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.spawn) runs a future as a task of
its own and returns a [`Task`](https://docs.rs/crabode/latest/crabode/ha/struct.Task.html). The future has
to be `Send` and `'static`, which in practice means that it takes what it needs by value: a clone of `ha`,
a copy of an entity. That is the `let ha = ha.clone();` before `async move`.

```rust
{{#rustdoc_include ../../listings/src/concepts/several_things.rs:garage_nagging}}
```

While the garage door is open, a task sends a reminder every ten minutes. When the door closes the
automation cancels it with [`abort`](https://docs.rs/crabode/latest/crabode/ha/struct.Task.html#method.abort).

```rust
{{#rustdoc_include ../../listings/src/concepts/several_things.rs:test_garage_nagging}}
```

A `Task` has three more things:

- [`join`](https://docs.rs/crabode/latest/crabode/ha/struct.Task.html#method.join) waits for the task to end
  and returns what its future returned, as `Some`. It returns `None` if the task was cancelled or panicked.
- [`detach`](https://docs.rs/crabode/latest/crabode/ha/struct.Task.html#method.detach) lets it run without a
  handle. Dropping the `Task` does the same: it does **not** cancel the task.
- [`is_finished`](https://docs.rs/crabode/latest/crabode/ha/struct.Task.html#method.is_finished) says whether
  it has ended.

`join` is how you do two things at the same time and wait for both:

```rust
{{#rustdoc_include ../../listings/src/concepts/several_things.rs:both_floors}}
```

And `detach` is for a task that has a life of its own:

```rust
{{#rustdoc_include ../../listings/src/concepts/several_things.rs:heartbeat}}
```

This automation returns `Ok(())` at once. That ends the automation for this generation, and not its tasks:
the heartbeat runs on until the connection is lost.

What decides when a task ends:

- It ends when its future ends.
- It is cancelled when the generation ends (the connection was lost), when the automation fails and is
  started again, and when the program shuts down. It is not cancelled when the automation returns
  `Ok(())`.
- A panic in a task is logged, and ends that task only.

> **Note:** Use `ha.spawn`, not `tokio::spawn`. A task from `tokio::spawn` is not cancelled with the
> generation: it can outlive it, still holding an `Ha` that can no longer send anything.

> **Note:** Cancelling takes effect when the task next waits for something. A task that never waits, such as a
> long computation or blocking I/O, cannot be cancelled, and holds up the reconnect. The runtime warns every
> ten seconds that it is still waiting for such a task.

## Racing two waits: `select!`

Often you do not want two things to happen. You want the first of two things to happen, and to stop
waiting for the other. A door that stays open for five minutes is told about, and one that is closed in time
is not:

```rust
{{#rustdoc_include ../../listings/src/concepts/several_things.rs:door_left_open}}
```

Each branch of `select!` is written `pattern = future => code`, and the pattern takes what the future returns.
The waits of crabode return `()`, so the pattern here is `()`.

[`tokio::select!`](https://docs.rs/tokio/latest/tokio/macro.select.html) polls its branches together. When
one finishes, it **drops the others**, and runs the code of the branch that won. Here the first branch is
"the door closed", which needs nothing more, and the second is "five minutes passed", which sends a message
and then waits for the door to close.

```rust
{{#rustdoc_include ../../listings/src/concepts/several_things.rs:test_door_left_open}}
```

The code of a branch runs after the other branches have been dropped. That is why the `.await` inside the
second branch is not in danger of being cancelled by the first.

`select!` needs the `macros` feature of `tokio` in your `Cargo.toml`.

### Cancel safety

Dropping a future in the middle is cancelling it, and a future is *cancel safe* when that loses nothing
that you needed. Every `async fn` of crabode has a `# Cancel safety` section in its documentation, which
says what is lost or kept. These are the ones you will race:

| Future | When it is dropped before it completes |
|---|---|
| [`Ha::wait_until`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.wait_until) | Nothing is lost, except a hold in progress (`for_at_least`), which starts over in a new wait. A wait is a level: made again, it looks at the states as they are. |
| [`Ha::wait_until_next`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.wait_until_next) | Safe, but only what happens *while the wait exists* counts. A wait that is dropped and made again does not see what happened in between. Keep it with `&mut wait`. |
| [`Ha::sleep`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.sleep), [`sleep_until`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.sleep_until), [`wait_for_time`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.wait_for_time), the sun waits | Safe: they only wait. A sleep that is made again starts over. |
| [`Triggers::next`](https://docs.rs/crabode/latest/crabode/struct.Triggers.html#method.next), [`Watch::next`](https://docs.rs/crabode/latest/crabode/live/struct.Watch.html#method.next), [`Changes::next`](https://docs.rs/crabode/latest/crabode/live/struct.Changes.html#method.next) | Safe: a call that is dropped has taken no firing or change. |
| [`Ha::triggers`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.triggers) | Safe: the subscription is cancelled. |
| [`Ha::call`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.call), [`fire_event`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.fire_event), [`execute_script`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.execute_script) | Safe, and **not undone**: the call is sent when the future is first polled. Dropped after that, you lose the answer only, and do not know whether Home Assistant carried it out. Dropped before the first poll, nothing is sent. |
| [`Store::set`](https://docs.rs/crabode/latest/crabode/struct.Store.html#method.set), [`remove`](https://docs.rs/crabode/latest/crabode/struct.Store.html#method.remove) | Safe, and not undone: polled once, the value is stored all the same. Dropped before the first poll, nothing is stored. |
| [`Task::join`](https://docs.rs/crabode/latest/crabode/ha/struct.Task.html#method.join) | Safe, but it consumes the `Task`: you lose the handle and the output. The task runs on. |
| [`Ha::spawn_each`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.spawn_each) | Dropping it cancels every task it started. |

Two rules come out of this table:

- A **level wait** (`wait_until`) is the easy one to race. It can be dropped and made again, in a loop, and
  the world it looks at is the same.
- An **edge wait** (`wait_until_next`) has to be kept alive in a loop. This is how:

```rust
{{#rustdoc_include ../../listings/src/concepts/several_things.rs:door_counter}}
```

`opened` is made once, before the loop. `&mut opened` is polled again on every pass without being made
again, and a wait sees every change from the moment it was made, also while it is not being polled. That
matters here: when ten quiet minutes pass, the other branch sends a message and then sleeps for 30 seconds,
and the door may open during that time. A wait that was made fresh on every pass would not have existed
then, and would miss it. The sleep, on the other hand, starts over on every pass, so "ten quiet minutes" means
ten minutes with no opening.

The test opens the door during that sleep, and the opening is counted. (With a fresh `wait_until_next` on
every pass, this test fails.)

## Summary

- An automation is one future, and does one thing at a time. A task is another future, run next to it.
- `ha.spawn` starts a task that is cancelled with the generation. `abort`, `join` and `detach` are on the
  `Task`, and dropping a `Task` does not cancel it.
- `ha.spawn_each` starts a task for every item and ends with the first error.
- `tokio::select!` runs the first branch to finish and drops the others, so what you race has to be cancel
  safe. Read the `# Cancel safety` section of a future before you race it.
- Races of level waits are free. An edge wait is kept with `&mut` in a loop.
