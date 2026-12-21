# Time

After this page you can read the time at home, wait for a time of day, wait for sunrise or sunset, and write a test that moves the date.

## What time is it: `now`

[`Ha::now`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.now) is the current time in the time zone that Home Assistant is set to. It is a [`jiff`](https://docs.rs/jiff) `ZonedDateTime`, so `now.hour()`, `now.date()` and the rest are there. crabode re-exports `jiff` as `crabode::jiff`, so your program needs no dependency of its own and cannot end up with another version.

```rust
{{#rustdoc_include ../../listings/src/concepts/time.rs:now}}
```

If Home Assistant does not report a time zone, or the time zone database does not have the one it reports, `now` is UTC, and one warning is logged when the program connects.

[`Ha::now_timestamp`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.now_timestamp) is the same moment as a [`Timestamp`](https://docs.rs/crabode/latest/crabode/struct.Timestamp.html), which is what you compare with the times in states (`now - last_changed`).

## Sleeping

[`Ha::sleep`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.sleep) waits for a `Duration`. [`Ha::sleep_until`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.sleep_until) waits until a `Timestamp` or a `ZonedDateTime`, and returns at once if it has passed.

```rust
{{#rustdoc_include ../../listings/src/concepts/time.rs:sleep}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/time.rs:sleep_test}}
```

`sleep_until` looks at the clock again at least every 60 seconds, instead of sleeping once for the difference. So it is right when the system clock is stepped and when the machine is suspended: it can end up to a minute late, never early. On the simulated clock of a test it is exact.

A sleep takes a `Duration`. A number does not compile:

```rust,compile_fail
{{#include ../../listings/compile_fail/sleep_seconds.rs:sleep_seconds}}
```

```console
error[E0308]: mismatched types
   expected `Duration`, found integer
```

> **Note:** A sleep is a wait like the others of [Waiting](waiting.md): it does not survive the connection. When the connection is lost, the automation is stopped, and a sleep in progress is gone. The automation starts from the top after the reconnect. What an automation does should be safe to do twice.

## A time of day: `wait_for_time`

[`Ha::wait_for_time`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.wait_for_time) waits for the **next** time the clock at home reads a time of day, and returns the moment it waited for.

```rust
{{#rustdoc_include ../../listings/src/concepts/time.rs:wait_for_time}}
```

- **Strictly after now.** A wait that is made at 02:30:00 exactly is for tomorrow. So a loop like this one runs once a day, even if the work in it takes no time.
- **Nothing is caught up.** If the program was not connected at the time (it was starting, or reconnecting), the next wait is for tomorrow. An automation that must catch up keeps the date of its last run in the store ([Remembering](remembering.md)) and compares it with `now` when it starts.

### Daylight saving time

The clocks change twice a year, and a time of day can then be wrong. crabode follows the rules of `jiff`:

- A time that **does not exist** that day (02:30 when the clocks go from 02:00 to 03:00) is the same distance after the jump: 03:30.
- A time that **happens twice** (the clocks go back) is waited for once, at the first.

The test starts on the evening before the clocks go forward in Berlin:

```rust
{{#rustdoc_include ../../listings/src/concepts/time.rs:wait_for_time_test}}
```

The first wait ends at 03:30 summer time, which is 8 hours and 30 minutes after the start (9 hours 30 minutes on the wall clock minus the hour that was skipped). The next one is the normal 02:30 of the next day.

And on the evening before the clocks go back, 02:30 happens twice. The wait ends at the first one, once, and the next one is the following night:

```rust
{{#rustdoc_include ../../listings/src/concepts/time.rs:twice_test}}
```

## Sunrise and sunset

[`Ha::wait_for_sunrise`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.wait_for_sunrise) and [`Ha::wait_for_sunset`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.wait_for_sunset) wait for the next one. Add [`offset_before`](https://docs.rs/crabode/latest/crabode/sun/struct.SunWait.html#method.offset_before) or [`offset_after`](https://docs.rs/crabode/latest/crabode/sun/struct.SunWait.html#method.offset_after) for a moment around it, and await it. It gives back the moment it waited for. The times come from the attributes `next_rising` and `next_setting` of `sun.sun`, which the runtime already has. Nothing is calculated and nothing is asked of Home Assistant.

```rust
{{#rustdoc_include ../../listings/src/concepts/time.rs:sun}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/time.rs:sun_test}}
```

It waits for the next moment *that is in the future when the wait is made*. Two things follow from that:

- With an offset **before**: at 18:00, with sunset at 18:30, "half an hour before sunset" is 18:00 and is not in the future. The wait is for tomorrow's.
- With an offset **after**: a wait that is made after the sunset, but before the sunset plus the offset, cannot know the moment it missed. It waits for tomorrow's.

If `sun.sun` is missing or unavailable, the wait does not fail. It waits until the entity has a usable value, like every wait on an entity that is not there. Without the `sun` integration in Home Assistant, it waits for good. See the [`sun` module](https://docs.rs/crabode/latest/crabode/sun/index.html).

## The clock in tests

A test does not wait. The clock of a test is Tokio's paused clock (`#[tokio::test(start_paused = true)]`), and time only moves when you say so: `run.advance(duration)` lets a time pass, and every timer that ends within it goes off, in order. `ha.sleep`, `wait_for_time`, `for_at_least` and the call limit all run on this clock, so a day takes no time in a test.

The *date* is chosen by the test. [`Scenario::starting_at`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.starting_at) sets the local time at the start and the time zone, and `ha.now()` reads it:

```rust
{{#rustdoc_include ../../listings/src/concepts/time.rs:now_test}}
```

Without `starting_at`, the clock of the test starts at a fixed moment in 2026, in UTC. It is not read from your computer, so a test gives the same answer on every day. See [Testing](../testing.md) for the rest of the test kit.

## Summary

- `ha.now()` is the time at home as a `jiff` `ZonedDateTime`. `ha.now_timestamp()` is the same moment as a `Timestamp`.
- `sleep` takes a `Duration`. `sleep_until` takes a `Timestamp` or a `ZonedDateTime`. Neither survives a reconnect.
- `wait_for_time(time)` is for the next time of day, strictly after now, and catches up nothing. A time that does not exist is moved after the jump, and one that happens twice is waited for at its first.
- `wait_for_sunrise()` and `wait_for_sunset()` wait for the next one, with an optional offset before or after, from the attributes of `sun.sun`.
- In a test the clock is paused. `starting_at` picks the date and the zone, and `advance` moves time.
