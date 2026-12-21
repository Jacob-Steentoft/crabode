# A thermostat schedule

The living room thermostat follows a weekly schedule: warm in the morning and the evening, cool during the day
and at night, with other times on the weekend. It must keep its times on the wall clock when the clocks change.

```rust
{{#rustdoc_include ../../listings/src/cookbook/thermostat_schedule.rs:thermostat_schedule}}
```

## How it works

- The schedule is data: a `Step` is a time of day, the weekdays it applies to, and a temperature. `SCHEDULE` is a
  table of six of them, and `WEEKDAYS` and `WEEKEND` are the two groups of days. To change the schedule, change
  the table.
- [`spawn_each`] starts one task per step, each with its own clone of the [`Ha`], and waits for all of them. A task is
  `follow`: it waits for the next time its step says, and sets the temperature if that day is one of its days.
- [`wait_for_time`] waits for the **next** time the clock in Home Assistant's own time zone reads the time,
  strictly after now, and returns the moment it waited for. That moment is a [`ZonedDateTime`] from the [`jiff`] crate, so
  `moment.weekday()` is the weekday on the wall of the house, whatever the time zone of the machine the program
  runs on.
- **Summer time.** The time is the time on the wall. When the clocks go forward, a step at 02:30 happens at 03:30, the
  same distance after the jump, and a step at 08:00 is still at 08:00. When they go back, a time that happens
  twice is waited for once, at the first. [Time](../concepts/time.md) has the rules.
- If a task fails, `?` ends it, [`spawn_each`] returns its error, and the runtime starts the automation again after
  a backoff.

> **Note:** Nothing is caught up. If the program is not running at 06:30, the thermostat stays at the night temperature until the
> next step. To set the right temperature at the start, compute it from `ha.now()` and the table before the tasks start.

## The tests

The first test starts on a Monday at 06:00, a few minutes before the first step. The second starts on a Saturday
night, a few hours before the clocks in Berlin go forward, and checks that Sunday's 08:00 comes eight hours after Saturday's
23:00 and not nine.

```rust
{{#rustdoc_include ../../listings/src/cookbook/thermostat_schedule.rs:thermostat_schedule_test}}
```

[`starting_at`] sets the clock of the home and its time zone, and the thermostat is given the feature
`TARGET_TEMPERATURE` that `climate.set_temperature` requires, with [`supports`].

## Variations

- **By hand.** To leave a temperature that somebody changed by hand alone until the next step, keep the
  [`Watch`] of the thermostat and skip the call when the last change was not [`is_own`] (and look at `change.attributes_changed()` for a target set by hand), as in
  [A motion light with a manual override](motion-light.md).
- **Away mode.** Let [House modes](house-modes.md) set the temperature in *Away*, and make `follow` do nothing when
  `ha.holds(&input_select::HOUSE_MODE.option_is("Away"))`.
- **A preset instead of a number.** `THERMOSTAT.set_preset_mode("eco")` is a method of the thermostat's handle.

[`spawn_each`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.spawn_each
[`Ha`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html
[`wait_for_time`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.wait_for_time
[`ZonedDateTime`]: https://docs.rs/jiff/latest/jiff/struct.ZonedDateTime.html
[`jiff`]: https://docs.rs/jiff/latest/jiff/
[`starting_at`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.starting_at
[`supports`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.supports
[`Watch`]: https://docs.rs/crabode/latest/crabode/live/struct.Watch.html
[`is_own`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.is_own
