# House modes

The house follows `input_select.house_mode`, a helper with the options *Home*, *Away* and *Night*. Each option sets
the thermostat, and some switch lights or run a script.

```rust
{{#rustdoc_include ../../listings/src/cookbook/house_modes.rs:house_modes}}
```

## How it works

- `ha.watch([HOUSE_MODE.id()])` follows the helper. A [`Watch`] has a *view*: the watched entities exactly as they were
  right after the change that [`next`] returned last. `modes.get(HOUSE_MODE)` reads the helper from that view, as a typed
  [`SelectState`] whose `option()` is the chosen text.
- The loop applies the mode **first** and then waits for the next change. So the automation also does the right thing
  when it starts, or starts again after a reconnect, and not only when someone changes the mode.
- `apply` is a `match` on the option. Each arm is a few service calls: `set_temperature().temperature(21.0)` is the
  builder of `climate.set_temperature`, `light::ALL.turn_off()` switches every light, and `script::GOODNIGHT.turn_on()`
  runs the script of the house.
- The last arm is `other`: an option that this automation does not know logs a warning and does nothing, so adding
  an option to the helper in Home Assistant never stops anything.
- When the feed ends, `next` returns `None`, the function returns `Ok(())` and the runtime starts it again in the
  next generation ([The life of a program](../concepts/life-of-a-program.md)).

> **Note:** `climate.set_temperature` needs the thermostat to report the feature `TARGET_TEMPERATURE`, and a generated
> builder checks that before it sends the call. A thermostat that does not report it is refused in the automation, and nothing is
> sent to Home Assistant ([Service calls](../concepts/service-calls.md)). In the test,
> [`supports`] gives the fake thermostat the feature.

## The tests

```rust
{{#rustdoc_include ../../listings/src/cookbook/house_modes.rs:house_modes_test}}
```

The helper is set with [`raw_state`], which takes any state text, because the options of a select are text.
The first test goes through the three modes; the second shows that an unknown option logs a warning
([`expect_warning`]) and sends no call.

## Variations

- **A mode of the program's own.** A select that the program owns, and shows again after a restart, is the subject of
  [Entities of your own (MQTT)](../mqtt.md).
- **One function per mode.** Make `apply` a table of `(option, function)` if the arms grow long.
- **Mind attribute changes.** The watch also hands out a change of the helper's attributes only (its options), and the loop applies the mode again, so `goodnight` would run again. Check `change.state_changed()` if that matters.
- **Do something once on entering a mode,** not again at a restart: compare `change.old` with `change.new` instead of
  applying the mode at the top of the loop.

[`Watch`]: https://docs.rs/crabode/latest/crabode/live/struct.Watch.html
[`next`]: https://docs.rs/crabode/latest/crabode/live/struct.Watch.html#method.next
[`SelectState`]: https://docs.rs/crabode/latest/crabode/state/struct.SelectState.html
[`supports`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.supports
[`raw_state`]: https://docs.rs/crabode/latest/crabode/testkit/show/fn.raw_state.html
[`expect_warning`]: https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.expect_warning
