# Waiting

After this page you can write an automation that waits for the house: for a state, for something to happen, for something to hold for a while. You will also know what a wait can miss.

A wait is a future. While an automation waits, it uses no processor time, and the other automations run.

## A level: `wait_until`

[`Ha::wait_until`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.wait_until) takes a [condition](conditions.md) and returns when it is true. If it is true already, it returns at once. We call this a *level*.

[`Ha::wait_until_next`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.wait_until_next) returns the next time the condition *becomes* true. It does not matter that it is true now: the condition has to be false first. We call this an *edge*.

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:level_and_edge}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:level_and_edge_test}}
```

The front door is open when the program starts. `door_is_open` logs at once. `door_was_opened` logs only when the door is closed and then opened.

Which one do you want? Use a level when your automation should act on how things are. That is also what makes it safe after a reconnect: the automation starts again, looks at the world as it is, and goes on from there. Use an edge when something *happening* is the reason to act: a doorbell, a button.

> **Note:** "False" means anything that is not true. A light that is on, drops off and comes back on has *become* `on()` a second time.

A wait has no error to return. When the connection to Home Assistant ends, the wait does not return, and the runtime stops the automation (this is the end of a *generation*: see the [glossary](../appendices/glossary.md)) and starts it again after the reconnect (see [The life of a program](life-of-a-program.md)). That is also why there is no `?` after a wait.

> **Note:** A wait is given a condition, not a handle. `ha.wait_until(light::PORCH)` does not compile. You meant `light::PORCH.on()`.

```rust,compile_fail
{{#include ../../listings/compile_fail/wait_for_a_handle.rs:wait_for_a_handle}}
```

```console
error[E0308]: mismatched types
   expected `Condition`, found `Light`
```

## Holding for a time: `for_at_least`

[`for_at_least`](https://docs.rs/crabode/latest/crabode/wait/struct.Wait.html#method.for_at_least) makes the wait return only when the condition has been true for that long without a break. Every step that makes it false starts the time over.

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:hold}}
```

The light goes on with motion, and goes off after two minutes without it. The test moves the clock by hand, so it takes no real time:

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:hold_test}}
```

Motion at 100 seconds starts the two minutes over, so the light is still on after 119 seconds more and off after 121.

What counts is what the wait has seen. How long the condition was true *before* the wait was made does not count, and a hold in progress is lost with the connection. The `Duration` is `std::time::Duration`. A plain number does not compile.

## What a wait can miss

A wait follows the states from the moment it is made. What happens between two waits is not seen by the second. The loop below waits for the front door to open, announces it, and sleeps half a minute so as not to repeat itself:

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:missed}}
```

A second opening during those 30 seconds is lost, because no wait exists while the automation sleeps:

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:missed_test}}
```

If every opening must be seen, follow the entity with a watch.

## Following changes: `watch`, `watch_all` and `changes`

A [`Watch`](https://docs.rs/crabode/latest/crabode/live/struct.Watch.html) follows some entities. [`Ha::watch`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.watch) takes their ids, and [`Ha::watch_all`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.watch_all) follows every entity. It queues each change until you read it, one at a time, so a change that happens while you are busy is waiting for you:

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:queued}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:queued_test}}
```

A [`Change`](https://docs.rs/crabode/latest/crabode/struct.Change.html) holds the entity, the state before and the state after. [`new_as::<OnOffState>()`](https://docs.rs/crabode/latest/crabode/struct.Change.html#method.new_as) reads the new state as an on/off state: it is a `Reading`, as always. Only live changes arrive. The states that were there when the watch was made are in its view ([`Watch::view`](https://docs.rs/crabode/latest/crabode/live/struct.Watch.html#method.view)) and never come as a change.

A watch holds a limited number of changes. If you fall too far behind, you get a gap ([`Lagged`](https://docs.rs/crabode/latest/crabode/struct.Lagged.html)) in place of the dropped changes. [`skip_lagged("door changes")`](https://docs.rs/crabode/latest/crabode/live/struct.Watch.html#method.skip_lagged) logs a gap as a warning and goes on. A program that has to read the state again after a gap reads the `Result`s itself.

[`Ha::changes`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.changes) is the same for every entity, without a view of the states:

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:all_changes}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:all_changes_test}}
```

`lost_devices` reports each entity that goes from there to unavailable. Use a wait for what you can say as a condition, and a watch for what you can only see as a stream of changes.

## Not too often: `Cooldown`

A [`Cooldown`](https://docs.rs/crabode/latest/crabode/struct.Cooldown.html) lets something through, and then nothing for a period. [`ready()`](https://docs.rs/crabode/latest/crabode/struct.Cooldown.html#method.ready) answers "may this happen now?" and, when it says yes, starts the period. A `ready()` that says no does not extend the period.

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:cooldown}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/waiting.rs:cooldown_test}}
```

A `Cooldown` is a handle: its clones share one period. The test makes it outside the automation, and each start of the automation gets a clone. So the period goes on counting when the automation is started again after a reconnect. A `Cooldown` made inside the automation would start from nothing each time. It lives in memory, so a restart of the program forgets it. For a period that must outlive the program, use the store ([Remembering](remembering.md)).

## Cancelling a wait

Dropping a wait cancels it, and a wait takes nothing from the states when it is dropped. All the waits of this page are *cancel safe*, with these two things to know:

- a hold in progress is lost when the wait is dropped, and starts over in a new wait;
- a wait that is dropped and made again does not see what happened in between. To keep your place, await `&mut wait`: the wait is `Unpin`.

To put a time limit on a wait, or to race it against something else, use `tokio::time::timeout` and `tokio::select!`. In a test, give `select!` the `biased;` option: it otherwise picks a ready branch at random. The tasks of [Doing several things](several-things.md) are another way to do two things at once.

## Summary

- `wait_until(condition)` is a level: it returns at once if the condition holds. Use it for how things are.
- `wait_until_next(condition)` is an edge: it needs the condition to become true. Use it for something happening.
- `.for_at_least(duration)` holds the condition for a time. A break starts the time over.
- A wait sees only what happens while it exists. A `Watch` queues changes, and `changes` does it for every entity.
- `Cooldown` lets one thing through per period, and its clones share the period.
- Waits have no error and are cancel safe. A hold in progress is lost when the wait is dropped.
