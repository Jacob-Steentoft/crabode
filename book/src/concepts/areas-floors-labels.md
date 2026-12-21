# Areas, floors and labels

After this page you can aim a service call at a room, a floor or a label, instead of listing every
light by hand. You will also know what to do when you move a lamp to another room in Home Assistant.

## What Home Assistant has

Home Assistant groups things in three ways:

- An **area** is a room (or a part of the garden). An entity is in the area you gave it, or else in
  the area of its device.
- A **floor** is a group of areas.
- A **label** is a tag that you put on any entity, in any room. "Night lights" can be a label.

You manage all three in Home Assistant, and [`crabode-codegen`](../getting-started/generating-your-home.md)
reads them when it writes your home. It writes one module per area, and a constant per floor and per
label. For the house in this book, which has a hall, a porch, a garage, a kitchen, a living room and a
bedroom on two floors, you get:

- `areas::hall`, `areas::porch` and so on. Each has `AREA`, the id of the area, `NAME`, its name in
  Home Assistant, and a module for each domain that the area has entities of (`areas::hall::light`,
  `areas::hall::sensor`). Each of those has `ALL`, a list of the area's entities of that domain.
- `floors::GROUND_FLOOR` and `floors::UPSTAIRS`.
- `labels::NIGHT_LIGHTS` and `labels::OUTDOOR`.

`AREA`, the floors and the labels are an [`AreaId`](https://docs.rs/crabode/latest/crabode/ids/struct.AreaId.html),
a [`FloorId`](https://docs.rs/crabode/latest/crabode/ids/struct.FloorId.html) and a
[`LabelId`](https://docs.rs/crabode/latest/crabode/ids/struct.LabelId.html). Each is only the id as Home
Assistant writes it, with a type of its own, so that you cannot give a floor where an area is wanted.

## Two ways to say "the lights in the hall"

```rust
{{#rustdoc_include ../../listings/src/concepts/areas_floors_labels.rs:two_ways}}
```

The first call is aimed at a list. `areas::hall::light::ALL` is the lights that were in the hall when you
generated the code. The generated `turn_off` works on a list of lights just as on one light, and the
compiler checks that every item is a light. Crabode sends the entity ids.

The second call is aimed at the area. Crabode sends only the id of the hall, and Home Assistant looks up
what is in the hall when the call arrives. That has three effects:

- A light that you added to the hall yesterday is switched off too, without generating the code again.
- It works for any service that takes a target. Home Assistant picks the entities in the area that the
  service applies to, so `light.turn_off` leaves a hall sensor alone.
- The compiler cannot tell you what is in the hall. Every service that has a target accepts an area, a floor or a label, whatever its domain.

Use the list when you want the compiler to know exactly which entities you mean. Use the area when you mean
"whatever is there". A floor means every entity in the areas of that floor that the service applies to, and
a label means every entity that carries it, or whose device or area does.

Here is the test of the two calls:

```rust
{{#rustdoc_include ../../listings/src/concepts/areas_floors_labels.rs:test_two_ways}}
```

> **Note:** The test kit records a call as it was sent, with the area in its target. It does not work out
> which lights are in the area. So a test shows that the call was aimed at the hall, and not which lamps go
> out. See [Testing](../testing.md).

## Floors and labels together

A [`Target`](https://docs.rs/crabode/latest/crabode/service/struct.Target.html) holds any mix of
entities, areas, floors and labels, and the call applies to all of them together.

```rust
{{#rustdoc_include ../../listings/src/concepts/areas_floors_labels.rs:goodnight}}
```

When the `input_select` of the house mode becomes `night` (a [wait for the next time](waiting.md) that it
is true), this automation does two things. It switches off the lights on the whole ground floor and in the
bedroom. Then it switches on every light that has the label *Night lights*, dimmed to 10 %. The order
matters: the hall and the porch are on the ground floor and carry the label, and the bedroom light is
switched off with the bedroom, so all three go out first and come back dimmed.

`brightness_pct` is a field of `light.turn_on`. [Service calls](service-calls.md) says how the generated
services and their fields work.

```rust
{{#rustdoc_include ../../listings/src/concepts/areas_floors_labels.rs:test_goodnight}}
```

> **Note:** There is no list of "the night lights" in Rust. The generated code has the id of each label,
> and not what carries it. When you aim a call at `labels::NIGHT_LIGHTS`, Home Assistant is the one that
> knows which lights those are, and which will be those tomorrow.

## An area has the domains it has

An area only has a module for the domains that it has entities of. The hall has no covers, so this does not
compile:

```rust,compile_fail
{{#include ../../listings/compile_fail/hall_has_no_covers.rs:hall_has_no_covers}}
```

The compiler says:

```console
error[E0433]: cannot find `cover` in `hall`
```

The garage has a cover, and so this compiles:

```rust
{{#rustdoc_include ../../listings/compile_fail/garage_has_covers.rs:garage_has_covers}}
```

## When a room changes in Home Assistant

What you do depends on which of the two ways you used.

- **You aimed at an area, a floor or a label.** Nothing. Home Assistant resolves it at every call, so a
  lamp that you moved to another room, or a new light with the label, is in the next call.
- **You used a list or a constant.** Generate the code again, as in
  [Generating your home](../getting-started/generating-your-home.md), and look at what changed in
  `generated/` before you commit it. A new light is in the `ALL` of its area. An area, floor or label that
  you removed in Home Assistant is gone from the generated code, and the compiler points at every place that
  used it.

Crabode does not check that an id exists when you make it: `AreaId::new("hall")` is the text and nothing
more, and whether Home Assistant has that area is something only it knows. The generated constants are the
way to be sure, because they come from your Home Assistant.

## Summary

- `areas::<area>::AREA`, `floors::<FLOOR>` and `labels::<LABEL>` are typed ids. A service call accepts them
  as its target, and so does a `Target` that mixes them.
- `areas::<area>::<domain>::ALL` is a typed list of the area's entities, as they were when you generated
  the code.
- An area, a floor or a label is resolved by Home Assistant at the time of the call. A list is fixed until
  you generate again.
- There is no list of what a label carries in the generated code.
- An area has a module only for the domains it has entities of.
