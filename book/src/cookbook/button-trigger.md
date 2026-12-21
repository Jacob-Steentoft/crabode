# Acting on a button

The hall has a button that is an `event` entity. A press toggles the hall light, and a long press switches every light off.

```rust
{{#rustdoc_include ../../listings/src/cookbook/button_trigger.rs:button_trigger}}
```

## How it works

- An `event` entity (a button, a remote, a doorbell) has the time of its **last event** as its state and the type of that event
  in the attribute `event_type`. Each press changes the state, so each press is a change that a [`watch`] gives.
  A level such as `wait_until` would be the wrong tool: the state does not say "pressed", only "pressed at 07:00:05".
- `presses.next().await` waits for the next change. After it, `presses.get(event::HALL_BUTTON)` reads the entity from the
  view of the watch, which is the world right after that change, as a typed [`EventState`]. Its `event_type()` is the
  text Home Assistant sent (`press`, `long_press`; the names come from the device).
- The loop acts only when the state changed and the old state was a timestamp. Home Assistant's documentation advises the same (`not_from: [unavailable, unknown]`
  in YAML): a button that rejoins (`unavailable` to a time) and a change of attributes only are not presses. The price is the very first press of a button
  that has never fired (its old state is `unknown`), which is skipped.
- A change that is an error is a [`Lagged`]: the program fell behind and some presses are lost. The loop skips
  it and goes on.
- When the feed ends, `next` returns `None`, and the function returns `Ok(())`: the automation is finished for this
  generation and starts again in the next ([The life of a program](../concepts/life-of-a-program.md)).

> **Note:** The types an event entity can fire are in its attribute `event_types`, and they depend on the device. Read them
> in the entity's attributes in Home Assistant (Developer tools, States) before you write the `match`, and keep the arm `_ => {}`
> for the types you do not use.

## The test

The button has fired once before. The test makes the presses: each one changes the state to a new time and sets
the type, which is what the real entity does. It also plays a button that goes unavailable and comes back with a time: no call.

```rust
{{#rustdoc_include ../../listings/src/cookbook/button_trigger.rs:button_trigger_test}}
```

[`raw_state`] writes any state text and [`attr`] an attribute. Two presses of the same type are still two changes, because the time differs.

## Variations

- **A device trigger.** A button that Home Assistant only knows as a *device trigger* has no event entity. Subscribe to
  its trigger with [`Ha::triggers`] and [`Trigger::json`]: copy the trigger from the automation editor
  (`{"trigger": "device", ...}`) and read each firing with `triggers.next().await?`. This needs the token of an
  administrator, and [Triggers and events](../concepts/triggers-and-events.md) has the details.
- **A double press.** Keep the time of the last press in a variable and compare it with `press.last_event()`.
- **A button for several rooms.** Put the room in a table of `(Event, Light)` pairs and give each pair a task with
  [`spawn_each`].

[`watch`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.watch
[`EventState`]: https://docs.rs/crabode/latest/crabode/state/struct.EventState.html
[`Lagged`]: https://docs.rs/crabode/latest/crabode/struct.Lagged.html
[`raw_state`]: https://docs.rs/crabode/latest/crabode/testkit/show/fn.raw_state.html
[`attr`]: https://docs.rs/crabode/latest/crabode/testkit/show/struct.Raw.html#method.attr
[`Ha::triggers`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.triggers
[`Trigger::json`]: https://docs.rs/crabode/latest/crabode/trigger/struct.Trigger.html#method.json
[`spawn_each`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.spawn_each
