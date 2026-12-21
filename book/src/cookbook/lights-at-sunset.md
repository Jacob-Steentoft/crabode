# Lights at sunset

The porch and hall lights go on half an hour before sunset and off at 23:00, every day.

```rust
{{#rustdoc_include ../../listings/src/cookbook/lights_at_sunset.rs:lights_at_sunset}}
```

## How it works

- [`wait_for_sunset`] waits for the next sunset, and [`offset_before`] moves the moment 30 minutes earlier.
  The times come from the attributes of `sun.sun` that the runtime already keeps, so nothing is calculated
  and nothing is asked of Home Assistant. [Time](../concepts/time.md) says what it does when the moment of
  today has passed already.
- `EVENING_LIGHTS` is an array of two lights. A service of the light domain is a method of an array,
  a slice or a `Vec` of light handles, so one call turns both on (`light.turn_on` with two entities).
- The two steps are two automations on purpose. An automation starts again from the top after a reconnect, so a single loop (sunset, then
  23:00) would lose the 23:00 whenever the connection dropped in between, and the lights would burn all night.
- [`wait_for_time`] waits for the next 23:00 *on the clock of the house*, which is Home Assistant's time
  zone. It is strictly after now, so the loop runs once a day.
- If the program was off at sunset, nothing is caught up: the
  lights come on at tomorrow's sunset. The documentation of [`wait_for_time`] shows how to keep the date of the last run
  in the store and catch up.

> **Note:** In summer, at high latitudes, sunset can be later than 23:00. Then the lights would go on after 23:00, and
> the next wait for 23:00 is the next day's, so they would burn all night. If your house has such evenings, read
> `ha.now().time()` after the sunset wait and skip the call when it is late.

## The test

`sun.sun` is a state like any other: the test gives it the attribute `next_setting`, and
[`starting_at`] sets the clock of the home and its time zone. The clock is paused, so a day takes no time.

```rust
{{#rustdoc_include ../../listings/src/cookbook/lights_at_sunset.rs:lights_at_sunset_test}}
```

It is noon, sunset is at 15:30, so the lights go on at 15:00, three hours later, not a second earlier. Then the program restarts, as it does
after a reconnect, and the lights still go off at 23:00.

## Variations

- **Sunrise.** [`wait_for_sunrise`] with [`offset_after`]: turn the lights off twenty minutes after sunrise instead of at a fixed time.
- **Only when somebody is home.** Check `ha.holds(&person::ALEX.home())` before the call (see [Presence](presence.md)).
- **The lights of an area.** `areas::porch::light::ALL` is the list of the lights that Home Assistant puts in the porch, so a lamp added to the area shows up when you generate again ([Areas, floors and labels](../concepts/areas-floors-labels.md)).

[`wait_for_sunset`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.wait_for_sunset
[`wait_for_sunrise`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.wait_for_sunrise
[`offset_before`]: https://docs.rs/crabode/latest/crabode/sun/struct.SunWait.html#method.offset_before
[`offset_after`]: https://docs.rs/crabode/latest/crabode/sun/struct.SunWait.html#method.offset_after
[`wait_for_time`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.wait_for_time
[`starting_at`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.starting_at
