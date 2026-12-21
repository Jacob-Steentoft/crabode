# A motion light with a manual override

The hall light follows the hall's motion sensor. When someone switches the light by hand, the automation leaves it
alone until the room has been quiet.

```rust
{{#rustdoc_include ../../listings/src/cookbook/motion_light.rs:motion_light}}
```

## How it works

- [`wait_until_next`] waits for motion to *start*: it returns when the sensor turns on, not at once because it is on
  now. [Waiting](../concepts/waiting.md) explains the difference between this edge and the level that
  [`wait_until`] waits for.
- The light goes on at 80 %. Then the automation follows the light itself with [`watch`], which gives every change
  of the entities you name, one at a time.
- [`tokio::select!`] runs two futures at once and goes on with the first one that finishes. One future is the end of the
  motion: [`wait_until`] with [`for_at_least`] returns once the sensor has been off for two minutes, and then the
  light goes off. The other is `switched_by_hand`. The future that lost is dropped, which is safe: the waits are cancel safe
  (see [Doing several things](../concepts/several-things.md)).
- `switched_by_hand` returns at the first change of the light's state that the program did not cause.
  [`Change::state_changed`] is true when the state text changed (`on` to `off`), and [`Caller::is_own_settled`] (through `ha.caller()`) is true when Home
  Assistant says the change came from a service call of this program. Unlike `is_own`, it waits for calls that are still on their way, so a change
  that arrives before the reply of the call is not taken for a hand. A change that is not ours is someone's hand.
- After an override the automation logs it, waits for the room to be quiet for two minutes, and goes
  back to waiting for motion. It never switches the light off on its own again that time.

> **Note:** "Ours" is Home Assistant's own bookkeeping: every service call has a *context*, and the state it
> changes carries it. `is_own_settled` knows the contexts of the calls this program made. The watch is made after the
> call has returned, so a change the call causes later is still recognised. A device that reports a state long after a
> call can look like someone else's change: [Triggers and events](../concepts/triggers-and-events.md) and the
> [module documentation](https://docs.rs/crabode/latest/crabode/call/index.html#whose-change-was-it)
> say what it can and cannot know.

## The tests

The tests use [`devices_obey`], so a light does what it is told and its new state carries the context of the call.
[`run.set`] plays someone else: a change with a context of its own.

```rust
{{#rustdoc_include ../../listings/src/cookbook/motion_light.rs:motion_light_test}}
```

The second test is the override. The light is switched off by hand, the automation says so in its log and
never calls the light again, not even after the two quiet minutes; a later motion starts it afresh.

```rust
{{#rustdoc_include ../../listings/src/cookbook/motion_light.rs:motion_light_override_test}}
```

## Variations

- **Dim at night.** Choose the brightness from [`Ha::now`] before the call: `brightness_pct(20)` after 22:00.
- **Another light as well.** A list of handles is a target too: `[HALL, KITCHEN].turn_on()`. Watch all of them with
  `ha.watch([HALL.id(), KITCHEN.id()])`.
- **An override that ends by itself.** Instead of waiting for the quiet period, wait with [`wait_for_time`] until a
  fixed time, or keep a [`Cooldown`] and let the automation act again when it is over.
- **A brightness change by hand** only changes an attribute, and `state_changed` does not see it. Compare
  `change.attributes_changed()` as well if you want that to count.

[`wait_until_next`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.wait_until_next
[`wait_until`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.wait_until
[`watch`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.watch
[`for_at_least`]: https://docs.rs/crabode/latest/crabode/wait/struct.Wait.html#method.for_at_least
[`tokio::select!`]: https://docs.rs/tokio/latest/tokio/macro.select.html
[`Change::state_changed`]: https://docs.rs/crabode/latest/crabode/cache/struct.Change.html#method.state_changed
[`Caller::is_own_settled`]: https://docs.rs/crabode/latest/crabode/call/struct.Caller.html#method.is_own_settled
[`Ha::now`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.now
[`wait_for_time`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.wait_for_time
[`Cooldown`]: https://docs.rs/crabode/latest/crabode/cooldown/struct.Cooldown.html
[`devices_obey`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.devices_obey
[`run.set`]: https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.set
