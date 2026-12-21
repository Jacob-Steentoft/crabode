# A low-battery report

Once a day, at nine in the morning, send one message that lists every battery below 20 %. Send nothing when all are fine.

```rust
{{#rustdoc_include ../../listings/src/cookbook/low_battery.rs:low_battery}}
```

## How it works

- `sensor::ALL` is a list that `crabode-codegen` writes: the id of every sensor of the house, in a fixed order. (Sensors
  of different types do not fit in one slice of handles, so the list holds [`EntityId`]s.) A new battery sensor is in the list after you
  generate again, and the report needs no change.
- `Sensor::<f64>::from_id(id)` makes a typed handle of an id at run time. It is an error for an id that is not
  a sensor, and `.ok()` drops those.
- `ha.get(battery).into_value()` reads the state from the cache of the runtime and gives a [`SensorState`] when the sensor
  has a number: `unavailable`, `unknown` and a state that is not a number read as no value, and drop out of the list as well.
- The filter keeps what has the device class `battery` and a value below `LOW`. The message uses the `friendly_name` of the
  state and the value as a whole percent.
- `wait_for_time(time(9, 0, 0, 0))` is once a day on the wall clock of the house. If the list is empty,
  nothing is sent.

> **Note:** A battery that is `unavailable` is not in the report. A sensor that has lost its connection is a
> different problem from a low battery. To report it as well, count `battery.unavailable()` for each battery sensor
> and add a second line to the message.

## The tests

The house has four battery sensors. The test gives them the attributes Home Assistant gives (`device_class`, the unit and a name), with
a helper that is only for the test.

```rust
{{#rustdoc_include ../../listings/src/cookbook/low_battery.rs:low_battery_test}}
```

The clock starts at 08:00. One hour later the report names the two batteries below 20 %, in the order of
`sensor::ALL`, and ignores the phone (unavailable), the hall sensor (55 %) and the outdoor temperature, which is
not a battery. The second test gives every battery a good value and sees nothing sent.

## Variations

- **A different limit for some.** Keep a table of `(EntityId, limit)` pairs next to the list.
- **Battery binary sensors.** Some batteries are `binary_sensor`s of the device class `battery`, where `on` means low: wait for `.on()` on those handles instead of comparing a number.
- **Not twice.** Keep the names already reported in the [store](../concepts/remembering.md) and report only new ones.
- **A to-do item instead of a message.** `todo::GROCERIES.add_item("Buy batteries")` is a method of the to-do handle.

[`EntityId`]: https://docs.rs/crabode/latest/crabode/entity/struct.EntityId.html
[`SensorState`]: https://docs.rs/crabode/latest/crabode/state/struct.SensorState.html
