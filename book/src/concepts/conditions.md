# Conditions

After this page you can ask the house a question ("is the porch light on?", "is it below freezing?", "is nobody home?"), combine questions, and say what each answer is when a device has dropped off.

## A question is a value

A [`Condition`](https://docs.rs/crabode/latest/crabode/struct.Condition.html) is a question about states that is true or false at any moment. You make one with a method of a handle. Nothing is asked when you make it: a condition is a value that you can keep, clone, return from a function or put in a list. It becomes an answer when you wait for it ([Waiting](waiting.md)) or ask it now with [`Ha::holds`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.holds).

```rust
{{#rustdoc_include ../../listings/src/concepts/conditions.rs:questions}}
```

The questions a handle has follow its domain. `on()` and `off()` are there for a light, a switch and a binary sensor. `above()`, `below()` and `between()` are there for a sensor that is read as a number. `option_is()` is there for a select, and `home()` for a person. Every handle also has `is(|state| ..)`, which takes a closure over the typed state, as the last line of `questions` does. The [`condition` module](https://docs.rs/crabode/latest/crabode/condition/index.html) has the full table.

A question that makes no sense for a domain is not there. A switch has no number to compare:

```rust,compile_fail
{{#include ../../listings/compile_fail/switch_above.rs:switch_above}}
```

```console
error[E0599]: no method named `above` found for struct `Switch` in the current scope
```

## What is true when a value is missing

This is the rule to remember: **a condition about a value is false while there is no value.** `light::PORCH.on()` and `light::PORCH.off()` are both false while the porch light is unavailable, unknown, not loaded or missing. So an automation that waits for either does nothing until the light is back.

```rust
{{#rustdoc_include ../../listings/src/concepts/conditions.rs:porch_questions}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/conditions.rs:porch_questions_test}}
```

The light is neither on nor off, and the only question that is true is the one that asks for it. Every handle has these questions about the missing value:

| Condition | True while |
|---|---|
| [`has_value()`](https://docs.rs/crabode/latest/crabode/entity/struct.Light.html#method.has_value) | the entity has a state that reads as its type |
| [`unavailable()`](https://docs.rs/crabode/latest/crabode/entity/struct.Light.html#method.unavailable) | the state is `unavailable` and the entity is loaded |
| [`unknown()`](https://docs.rs/crabode/latest/crabode/entity/struct.Light.html#method.unknown) | the state is `unknown` |
| [`not_loaded()`](https://docs.rs/crabode/latest/crabode/entity/struct.Light.html#method.not_loaded) | Home Assistant has only restored the entity, and its integration has not loaded |
| [`missing()`](https://docs.rs/crabode/latest/crabode/entity/struct.Light.html#method.missing) | Home Assistant has no entity with this id |

`unavailable()` is false for an entity that is not loaded. While Home Assistant starts, nothing looks as if it had dropped off.

A state that cannot be read as the handle's type (`n/a` on a `Sensor<f64>`) is none of these. Ask about it with [`when`](https://docs.rs/crabode/latest/crabode/condition/fn.when.html) and [`Reading::is_malformed`](https://docs.rs/crabode/latest/crabode/enum.Reading.html#method.is_malformed).

> **Note:** [`not`](https://docs.rs/crabode/latest/crabode/condition/fn.not.html) is plain negation. `not(light::PORCH.on())` is true whenever `light::PORCH.on()` is false, and so also while the light is unavailable. For "the light is off", write `light::PORCH.off()`. For "nobody is home", ask each person `person.is(|p| !p.is_home())` and not `not(any([.. .home()]))`: the second is also true when a phone has lost its signal.

## Combining conditions

[`all`](https://docs.rs/crabode/latest/crabode/condition/fn.all.html), [`any`](https://docs.rs/crabode/latest/crabode/condition/fn.any.html) and `not` combine conditions into one. A condition also has [`and`](https://docs.rs/crabode/latest/crabode/struct.Condition.html#method.and) and [`or`](https://docs.rs/crabode/latest/crabode/struct.Condition.html#method.or), and `!condition` is `not(condition)`. The result is a `Condition` like any other.

```rust
{{#rustdoc_include ../../listings/src/concepts/conditions.rs:combine}}
```

`garage_watch` reads like the sentence it implements: when the garage door is open and nobody is home, and this has been so for ten minutes, log a warning. `ha.wait_until(..).for_at_least(..)` is explained in [Waiting](waiting.md). `left_open.clone()` is cheap: the clones of a condition share one description.

```rust
{{#rustdoc_include ../../listings/src/concepts/conditions.rs:garage_watch_test}}
```

A person whose phone is unavailable is not away. The question about them is false, so `garage_watch` does not report: it would rather stay quiet than guess. A person is not either "home" or "not_home": a zone name such as `work` is a third state. That is why the question is `!is_home()` and not [`not_home()`](https://docs.rs/crabode/latest/crabode/entity/struct.Person.html#method.not_home), which is false in a zone.

The combinators also take lists. Where you have a list of handles, `map` makes the list of conditions. `all` of nothing is true and `any` of nothing is false, as for `Iterator::all` and `Iterator::any`.

```rust
{{#rustdoc_include ../../listings/src/concepts/conditions.rs:lists}}
```

## A closure over several entities

When no ready-made question fits, [`when`](https://docs.rs/crabode/latest/crabode/condition/fn.when.html) takes the entities and a closure. The closure is given the [`Reading`](entities-and-states.md#reading-a-state-reading) of each entity, in the shape you gave them: a tuple for a tuple, and an array for an array.

```rust
{{#rustdoc_include ../../listings/src/concepts/conditions.rs:closure}}
```

`warmer_inside` is true when the living room is warmer than outdoors. `is_and` is how the closure says "there is a value, and ...". The closure is where you decide what a missing value means. Here it means false, which is also what the ready-made questions do.

```rust
{{#rustdoc_include ../../listings/src/concepts/conditions.rs:comparison}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/conditions.rs:comparison_test}}
```

A condition knows which entities it reads ([`Condition::entities`](https://docs.rs/crabode/latest/crabode/struct.Condition.html#method.entities)), and nothing else can change its answer. This is how a wait knows what to follow. A closure should therefore only look at the readings it is given.

## Summary

- A `Condition` is a value: a question about states. Handles make them (`on()`, `above(x)`, `home()` ...), and `all`, `any`, `not`, `and` and `or` combine them.
- Ask one now with `ha.holds(&condition)`, or wait for it ([Waiting](waiting.md)).
- A condition about a value is false without a value. Ask about the missing value with `unavailable()`, `unknown()`, `has_value()`, `not_loaded()` or `missing()`.
- `not` is plain negation, so it is also true for a missing value. Prefer the question you mean.
- `when(entities, |readings| ..)` is the way out for what no ready-made question covers.
