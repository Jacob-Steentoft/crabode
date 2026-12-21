# Entities and states

After this page you can read the state of any entity in the house, tell "off" from "gone", read an attribute, and ask what a device can do.

## Handles

Every entity in Home Assistant has an id such as `light.porch`. In crabode you do not write ids as text in your automations. The code generator (see [Generating your home](../getting-started/generating-your-home.md)) makes a constant for each entity, with a type that says which domain it is in:

- `light::PORCH` is a [`Light`](https://docs.rs/crabode/latest/crabode/entity/struct.Light.html),
- `binary_sensor::FRONT_DOOR` is a [`BinarySensor`](https://docs.rs/crabode/latest/crabode/entity/struct.BinarySensor.html),
- `sensor::OUTDOOR_TEMPERATURE` is a [`Sensor<f64>`](https://docs.rs/crabode/latest/crabode/entity/struct.Sensor.html): a sensor that is read as a number.

We call these constants *handles*. A handle is `Copy`, so you can pass it around freely. It does not hold a state. It only says *which* entity you mean, and the type decides what you can ask of it. A function that wants a `Light` does not accept a `Switch`.

The id behind a handle is an [`EntityId`](https://docs.rs/crabode/latest/crabode/struct.EntityId.html): a checked `domain.object_id`.

```rust
{{#rustdoc_include ../../listings/src/concepts/entities_and_states.rs:handles_test}}
```

An id that is made at run time, from a list in an attribute for instance, is made with [`EntityId::parse`](https://docs.rs/crabode/latest/crabode/struct.EntityId.html#method.parse), which returns an error for an id that is not well formed.

## Reading a state: `Reading`

[`Ha::get`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.get) gives the state of a handle. The answer is a [`Reading`](https://docs.rs/crabode/latest/crabode/enum.Reading.html), and not the state itself, because an entity does not always have a value:

| `Reading` | Meaning |
|---|---|
| `Value(state)` | There is a value, and it is read as the type of the handle. |
| `Unavailable` | The state is `unavailable`: Home Assistant cannot reach the device. |
| `Unknown` | The state is `unknown`: the entity is there but has no value yet. |
| `NotLoaded` | Home Assistant only restored the entity from its registry, and its integration has not loaded yet. |
| `Missing` | Home Assistant has no entity with this id. |
| `Malformed` | There is a state that cannot be read as the handle's type: a `Sensor<f64>` that says `n/a`. |

Only `Value` carries anything. That is deliberate: you cannot forget the case where the light is gone, because the compiler makes you say what happens then.

```rust
{{#rustdoc_include ../../listings/src/concepts/entities_and_states.rs:read_states}}
```

`porch_report` matches on the reading. A light that is on and has a value gets its brightness logged. An unavailable light is a warning. Every other reading is logged as it is, using the `Debug` form of `Reading`. The function returns `Ok(())` and so ends. An automation that does not loop is finished until the next connection (see [The life of a program](life-of-a-program.md)).

Its test shows three of the cases (the others are in the same file):

```rust
{{#rustdoc_include ../../listings/src/concepts/entities_and_states.rs:read_states_test}}
```

[`Reading`](https://docs.rs/crabode/latest/crabode/enum.Reading.html) has methods for the common cases: [`value`](https://docs.rs/crabode/latest/crabode/enum.Reading.html#method.value) gives an `Option<&T>`, [`is_unavailable`](https://docs.rs/crabode/latest/crabode/enum.Reading.html#method.is_unavailable) and its relatives answer one question, and [`is_and`](https://docs.rs/crabode/latest/crabode/enum.Reading.html#method.is_and) asks "is there a value, and does this hold for it?". The last one is how [conditions](conditions.md) read entities. That is why a condition about a value is **false** when there is no value: `is_and` is false for all five readings that are not `Value`.

> **Note:** "Not on" is not the same as "off". A light that is unavailable is not on, and it is not off. Ask for the one you mean: see [Conditions](conditions.md).

## Typed state views

The `T` in `Value(T)` is a typed view of the state, and each domain has its own. It reads the state string and the attributes that matter most, and gives them names and types:

| Handle | State view | Some of what it gives |
|---|---|---|
| `Light` | [`LightState`](https://docs.rs/crabode/latest/crabode/state/struct.LightState.html) | `is_on()`, `brightness_percent()`, `color_temp_kelvin()` |
| `Switch`, `BinarySensor`, `InputBoolean`, `Script` | [`OnOffState`](https://docs.rs/crabode/latest/crabode/state/struct.OnOffState.html) | `is_on()`, `is_off()`, `device_class()` |
| `Sensor<T>` | [`SensorState<T>`](https://docs.rs/crabode/latest/crabode/state/struct.SensorState.html) | `value()`, `unit()`, `device_class()` |
| `Cover` | [`CoverState`](https://docs.rs/crabode/latest/crabode/state/struct.CoverState.html) | `is_open()`, `is_closed()`, `position()` |
| `Person`, `DeviceTracker` | [`PresenceState`](https://docs.rs/crabode/latest/crabode/state/struct.PresenceState.html) | `is_home()`, `location()` |
| `Climate` | [`ClimateState`](https://docs.rs/crabode/latest/crabode/state/struct.ClimateState.html) | `current_temperature()`, `target_temperature()` |
| `Sun` | [`SunState`](https://docs.rs/crabode/latest/crabode/state/struct.SunState.html) | `is_above_horizon()`, `next_setting()` |

The [`state` module](https://docs.rs/crabode/latest/crabode/state/index.html) has the rest. A sensor is read as the type in its handle: the generator writes `Sensor<f64>` when Home Assistant describes the state as a number, `Sensor<Timestamp>` for a point in time and `Sensor<String>` for text. If the sensor holds something else, [`cast`](https://docs.rs/crabode/latest/crabode/entity/struct.Sensor.html#method.cast) gives the same sensor read as another type.

## Attributes

A typed view does not hide anything. Every view has [`attr`](https://docs.rs/crabode/latest/crabode/state/struct.LightState.html#method.attr), which reads any attribute as any type you ask for, and [`raw`](https://docs.rs/crabode/latest/crabode/state/struct.LightState.html#method.raw), which gives the whole [`RawState`](https://docs.rs/crabode/latest/crabode/struct.RawState.html) with every attribute, the times and the context:

```rust
{{#rustdoc_include ../../listings/src/concepts/entities_and_states.rs:attributes}}
```

`outdoor.value()` is the number, and `outdoor.unit()` is the unit of measurement that Home Assistant reports. `porch.attr("min_color_temp_kelvin")` reads that attribute as an `Option<u32>`: the type comes from the variable. It is `None` when the attribute is absent, when it is `null` and when it is not a number that fits. Reading never panics. The attributes that matter most have a method of their own (`LightState::effect()`, `brightness_percent()`), so use `attr` for the rest.

```rust
{{#rustdoc_include ../../listings/src/concepts/entities_and_states.rs:attributes_test}}
```

## What a device can do: `supported_features`

Home Assistant describes what an entity can do with the attribute `supported_features`, a number whose bits are flags. crabode gives each domain a type for its flags, in the [`features` module](https://docs.rs/crabode/latest/crabode/features/index.html), such as [`LightFeatures`](https://docs.rs/crabode/latest/crabode/features/struct.LightFeatures.html). [`Ha::supported_features`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.supported_features) reads them:

```rust
{{#rustdoc_include ../../listings/src/concepts/entities_and_states.rs:features}}
```

The answer is `None` when the entity is missing or reports no features, so `unwrap_or_default()` gives an empty set of flags. A set of flags keeps bits that crabode has no name for, so a newer Home Assistant does not lose anything.

```rust
{{#rustdoc_include ../../listings/src/concepts/entities_and_states.rs:features_test}}
```

The flags are typed by domain, and only some domains have any. A sensor has no features to ask for:

```rust,compile_fail
{{#include ../../listings/compile_fail/sensor_features.rs:sensor_features}}
```

```console
error[E0277]: the trait bound `Sensor<f64>: HasFeatures` is not satisfied
```

You rarely need to check features for a service call yourself: the typed calls are checked against them before they are sent. See [Service calls](service-calls.md).

## Summary

- A handle is a typed, `Copy` name for one entity. Its type is its domain.
- `ha.get(handle)` gives a `Reading`: a value, or the reason there is none.
- Without a `Value`, every condition about the state is false.
- Each domain has a typed state view. `attr` reads any attribute, and `raw` gives everything.
- `ha.supported_features(handle)` tells what a device can do, with flags typed by domain.
