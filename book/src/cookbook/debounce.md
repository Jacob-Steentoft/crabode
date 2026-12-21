# Debouncing a flappy sensor

The humidity of the living room hovers around its limit: 64 %, then 66 %, then 64 % again. The automation should
say something once when the air has been damp for a while, and not again until it has been dry for a while.

```rust
{{#rustdoc_include ../../listings/src/cookbook/debounce.rs:debounce}}
```

## How it works

- `HUMIDITY.above(TOO_DAMP)` is a condition about a number. [`for_at_least`] makes the wait return only when the
  condition has been true for ten minutes **without a break**. Each time the humidity falls to 65 % or lower, the
  count starts again.
- After the message the automation waits for the opposite, `below(DRY_AGAIN)` for ten minutes. Two limits, 65 and
  60, are a *hysteresis*: the values in between change nothing, so a sensor that wanders from 61 % to 64 % does not trigger anything.
- The loop is a small state machine in two lines: damp, say it, dry, damp again. There is no variable that
  remembers whether the message was sent, because the position in the code is the state.

> **Note:** `for_at_least` is lost when the wait is dropped, and the program does not remember it. After a reconnect or a restart
> of the program the ten minutes begin again. A wait that is dropped by a [`select!`](https://docs.rs/tokio/latest/tokio/macro.select.html) loses its
> hold in the same way ([Waiting](../concepts/waiting.md)).

## The tests

The first test moves the humidity above the limit for five minutes and below it for five, five times: no stretch is
long enough, so nothing is sent. Then it stays above the limit for ten minutes and the message goes out.

```rust
{{#rustdoc_include ../../listings/src/cookbook/debounce.rs:debounce_test}}
```

The second test shows the other half. After a message the automation is silent while the humidity moves between
61 % and 70 %. Only after ten minutes below 60 % and ten minutes above 65 % does it say it again.

## Variations

- **Debounce the actuator, not the sensor.** `Cooldown` lets one thing through per period: `if cooldown.ready() { ... }`
  limits a message to one an hour whatever the sensor does.
- **A binary sensor.** `ha.wait_until(DOOR.on()).for_at_least(Duration::from_secs(3))` ignores a contact that bounces.
- **A `numeric_state` trigger with `for`.** The Home Assistant trigger does this on Home Assistant's side:
  `NumericStateTrigger::above(HUMIDITY, 65.0).for_at_least(...)` through [`Ha::triggers`], which needs the token of an administrator
  ([Triggers and events](../concepts/triggers-and-events.md)).

[`for_at_least`]: https://docs.rs/crabode/latest/crabode/wait/struct.Wait.html#method.for_at_least
[`Ha::triggers`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.triggers
