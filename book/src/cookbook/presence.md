# Presence

When nobody has been home for ten minutes, switch the lights off and set the house to *Away*. When the first
one comes home, set it back to *Home* and turn the hall light on.

```rust
{{#rustdoc_include ../../listings/src/cookbook/presence.rs:presence}}
```

## How it works

- The house has two people, Alex and Sam, and Alex's phone as a device tracker. `person::ALEX` is a [`Person`] and its
  state is `home`, `not_home` or the name of a zone; `home()` and `not_home()` are conditions of the handle.
  A device tracker has the same two. The conditions are in the table of [Conditions](../concepts/conditions.md).
- `somebody_is_home` and `nobody_is_home` are plain functions that return a [`Condition`]: a value that can be
  waited for, checked and combined. [`any`] is true when one of the conditions is, [`all`]
  when every one is.
- `wait_until(nobody_is_home()).for_at_least(NOBODY_HOME_FOR)` waits for ten minutes of nobody at home. Somebody
  who comes back after nine minutes starts the wait over.
- On the way out: `light::ALL` is every light of the house as a slice of handles, and a slice is a target
  like one light is, so a single `light.turn_off` call switches them all off. The house mode is set with the
  `select_option` method of the `input_select`.
- On the way in: `wait_until(somebody_is_home())` is a level. The house is away, so it returns at the first person
  who is home. Then the mode goes back and the hall light goes on, and the loop starts again.

> **Note:** A condition about a value is false while the entity is `unavailable` or `unknown`. `not_home()` only
> matches the text `not_home`, so a person in a named zone (`Work`) would never count as away. `nobody_is_home` is therefore a
> [`when`] closure over the three readings: each one must have a value, and that value must not be home. A phone that went offline has
> no value, so it does not send the house away, and a person at work does not keep it awake. Where you want unknown to count as away, use [`not`] on `home()`:
> `not(person::ALEX.home())` is true whenever `home()` is not. [Conditions](../concepts/conditions.md) lists what is true
> when.

## The tests

The first test sends both people away with [`set_all`] (one update) and the phone with [`set`], and moves the clock to
the tenth minute.

```rust
{{#rustdoc_include ../../listings/src/cookbook/presence.rs:presence_test}}
```

[`expect_calls`] takes the calls in the order they were sent. The second test is the other way: somebody
is back after nine minutes, and nothing at all happens.

## Variations

- **A guest.** `input_boolean::GUEST_MODE` is a switch of the house: wait for `nobody_is_home().and(input_boolean::GUEST_MODE.off())`
  instead, so that the house does not go away while guests are in.
- **Only after dark.** Put `if ha.holds(&sun::SUN.below_horizon())` around the call of the hall light only, so that the house is still set back to *Home* in daylight.
- **A zone.** `person::ALEX.in_zone(zone::HOME)` asks whether the person is in a zone (it needs Home Assistant 2026.5: [supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)), and [`ZoneTrigger`] is the Home Assistant trigger for entering one.

[`Person`]: https://docs.rs/crabode/latest/crabode/entity/struct.Person.html
[`Condition`]: https://docs.rs/crabode/latest/crabode/condition/struct.Condition.html
[`any`]: https://docs.rs/crabode/latest/crabode/condition/fn.any.html
[`all`]: https://docs.rs/crabode/latest/crabode/condition/fn.all.html
[`not`]: https://docs.rs/crabode/latest/crabode/condition/fn.not.html
[`set_all`]: https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.set_all
[`set`]: https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.set
[`expect_calls`]: https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_calls
[`ZoneTrigger`]: https://docs.rs/crabode/latest/crabode/trigger/struct.ZoneTrigger.html
[`when`]: https://docs.rs/crabode/latest/crabode/condition/fn.when.html
