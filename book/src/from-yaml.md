# Coming from YAML

A YAML automation has triggers, conditions, actions and a mode. A crabode automation is an `async fn`, and the same four things are
ordinary parts of it: a trigger is something you `await`, a condition is an `if` or something you wait for, an action is a
statement, and the mode is the shape of the loop around it. This chapter is a dictionary from one to the other, then three
automations written both ways.

The YAML here is plain Home Assistant syntax (`triggers:`, `conditions:`, `actions:` with `trigger:`, `condition:` and `action:`
inside). The Rust is code of the book's crate, compiled and tested, so the right-hand column of every table is code that builds. The
listings after the tables share these names:

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:names}}
```

What you get that YAML does not give you: the compiler checks every entity id and every service field before the program
runs, and an automation is tested on a paused clock without a Home Assistant. What you give up: a change is a build,
not a click in the editor, and a template is a closure ([below](#templates)).

## Triggers

A YAML trigger *fires*. In crabode you wait for the same thing: a `wait_until_next` returns the next time the
condition **becomes** true, which is what a state or `numeric_state` trigger does. [`wait_until`] returns at once if the
condition is already true, which is a level, and has no YAML trigger.

| YAML | crabode |
|---|---|
| `trigger: state`, `entity_id: binary_sensor.front_door`, `to: "on"` | `ha.wait_until_next(FRONT_DOOR.on()).await` |
| the same with `for: "00:05:00"` | `ha.wait_until_next(FRONT_DOOR.on()).for_at_least(Duration::from_secs(300)).await` |
| `trigger: numeric_state`, `above: 28` | `ha.wait_until_next(LIVING_ROOM_TEMPERATURE.above(28.0)).await` |
| `trigger: time`, `at: "07:00:00"` | `ha.wait_for_time(time(7, 0, 0, 0)).await` |
| `trigger: time` and a weekday condition | `let moment = ha.wait_for_time(...).await;` and `moment.weekday()` |
| `trigger: sun`, `event: sunset`, `offset: "-00:30:00"` | `ha.wait_for_sunset().offset_before(Duration::from_secs(1800)).await` |
| `trigger: sun`, `event: sunrise`, `offset: "+00:20:00"` | `ha.wait_for_sunrise().offset_after(Duration::from_secs(1200)).await` |
| `trigger: state` on a `person` that becomes `home`, or `trigger: zone` | `ha.wait_until_next(person::ALEX.home()).await` |
| `trigger: event`, `event_type: doorbell_pressed` | `ha.triggers(EventTrigger::of("doorbell_pressed")).await?`, then `fired.next().await?` |
| `trigger: webhook`, `webhook_id: garden-gate` | `ha.triggers(WebhookTrigger::new("garden-gate")).await?` |
| `trigger: device` (a button, a remote) | an `event` entity: `ha.watch([event::HALL_BUTTON.id()])` ([the recipe](cookbook/button-trigger.md)); else `ha.triggers(Trigger::json(config)).await?` |
| a state trigger with all of Home Assistant's options (`not_to`, lists of states, an attribute) | `ha.triggers(StateTrigger::of(FRONT_DOOR).to("on")).await?` |
| any other trigger | `ha.triggers(Trigger::json(config))`, with `config` the YAML of the trigger written as JSON |
| `trigger: homeassistant`, `event: start` | nothing: the function starts when the program does, and again after a reconnect |

All of them, compiled:

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:triggers}}
```

> **Note:** [`Ha::triggers`] hands the trigger to Home Assistant's own trigger engine, which only an **administrator's** token may
> do. It also sees only the firings after the subscription: what fired while the program was not connected is gone. The
> waits and `watch` read the states the runtime keeps, need no administrator, and see the same sensors. Use them first. The
> typed builders and the firings are in [Triggers and events](concepts/triggers-and-events.md).

## Conditions

A YAML condition is checked once, after a trigger fired. In crabode a [`Condition`] is a value with two uses: `ha.holds(&condition)`
asks it now (a gate), and `ha.wait_until(condition)` waits for it. Most conditions are a method of the entity's handle, and
a method that makes no sense for a domain does not exist ([Conditions](concepts/conditions.md)).

| YAML | crabode |
|---|---|
| `condition: state`, `state: "on"` | `PORCH.on()` or `PORCH.off()`; `FRONT_DOOR.state_is("on")` for any text |
| a state of an `input_select` | `input_select::HOUSE_MODE.option_is("Away")` |
| `condition: numeric_state`, `above: 20`, `below: 30` | `LIVING_ROOM_TEMPERATURE.above(20.0)`, `.below(30.0)`, `.between(20.0, 30.0)` |
| `condition: time`, `after: "18:00:00"` | `ha.now().time() >= time(18, 0, 0, 0)` |
| `condition: time`, `weekday: [sat, sun]` | `ha.now().weekday()`, compared with a `jiff` `Weekday` |
| `condition: state`, `entity_id: sun.sun`, `state: below_horizon` | `sun::SUN.below_horizon()` |
| `condition: sun`, `after: sunset` | `sun::SUN.below_horizon()` and `ha.now().time()` before midnight: the YAML condition is true from sunset to midnight, and `below_horizon` goes on until sunrise |
| `condition: zone`, or a `person` state | `person::ALEX.home()`, `person::ALEX.in_zone(zone::HOME)` (`in_zone` needs Home Assistant 2026.5, see [Supported versions](appendices/supported-versions.md)) |
| `condition: and` | `all([PORCH.on(), FRONT_DOOR.off()])` or `PORCH.on().and(FRONT_DOOR.off())` |
| `condition: or` | `any([PORCH.on(), FRONT_DOOR.on()])` or `.or(...)` |
| `condition: not` | `not(PORCH.on())` |
| `condition: template` | a closure: `when((A, B), closure)` or `HANDLE.is(closure)` ([below](#templates)) |

A time of day is not a [`Condition`], because a condition is a question about states. `ha.now()` is the time and day on the
wall of the house, as a [`jiff`] value, and you compare it with `>=`, `<` and `matches!` like any other value.

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:conditions}}
```

> **Note:** A condition about a value is false while the entity is unavailable or unknown, and `not` is plain negation, so
> `not(PORCH.on())` is true for a lamp that has lost power, and `PORCH.off()` is not. YAML's `condition: state, state: "off"` is
> `PORCH.off()`. [Conditions](concepts/conditions.md) has the full list of what is true when.

### Templates

A template that compares or combines states is a closure over the states that it names. The closure gets a reading of each: a
value, or the reason there is none (unavailable, unknown, missing), so the code decides what a missing value means, and the compiler
knows the type of each.

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:template_condition}}
```

The Jinja of Home Assistant is still there when you need it: [`Ha::render_template`] sends a template to Home Assistant and gives the
result as JSON. It costs a round trip, so use it for what only Home Assistant's template engine knows.

## Actions

| YAML | crabode |
|---|---|
| `action: light.turn_on`, `brightness_pct: 50` | `ha.call(&PORCH.turn_on().brightness_pct(50)).await?` |
| a service the snapshot does not know | `ha.call(&ServiceCall::new("notify", "mobile_app_alex_phone").field("message", "Hello")).await?` |
| `action: script.turn_on` | `ha.call(&script::GOODNIGHT.turn_on()).await?` |
| `delay: "00:05:00"` | `ha.sleep(Duration::from_secs(300)).await` |
| `wait_template: "{{ is_state(...) }}"` | `ha.wait_until(FRONT_DOOR.off()).await` |
| `wait_template` with `timeout` and `continue_on_timeout: true` | `tokio::select!` with `ha.wait_until(...)` and `ha.sleep(...)` as the two branches |
| `wait_for_trigger` | `ha.wait_until_next(...)`, or `ha.triggers(...)` and `fired.next().await?` |
| `choose` | `if ha.holds(&condition) { ... } else if ... { ... }`, or a `match` |
| `repeat`, `count: 3` | `for _ in 0..3 { ... }` |
| `repeat`, `while:` | `while ha.holds(&condition) { ... }` |
| `repeat`, `until:` | `loop { ...; if ha.holds(&condition) { break; } }` |
| `variables:` | `let brightness = 40;` |
| `event: porch_done` | `ha.fire_event("porch_done", json!({"by": "crabode"})).await?` |
| `stop:` | `continue`, back to the top of the loop, for a run that ends and leaves the automation running |
| `stop:` with `error: true` | `return Err("why".into())`: the automation is logged and started again after a backoff |

`return Ok(())` is not `stop:`: it ends the automation until the next generation ([The life of a program](concepts/life-of-a-program.md)).

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:actions}}
```

Every call has a `?` after the `await`: a refused call is an error value, and `?` ends the automation with it. The runtime logs it and
starts the automation again after a backoff. [Service calls](concepts/service-calls.md) says which errors there are.

## Modes

`mode:` says what happens when the trigger fires while a run is still going. In crabode there is no setting: it is the shape of the
code, and each of the four shapes is a few lines. The listings below all react to the porch motion sensor and run the same
small body, `porch_run`: light on, wait a minute, light off.

| `mode:` | What it does | The shape in crabode |
|---|---|---|
| `single` (the default) | The new trigger is dropped. | A plain `loop`: wait for the trigger, run the body, go round. While the body runs nobody is waiting. |
| `restart` | The run in progress is stopped, and a new one starts. | `tokio::select!` between the body and the next trigger; the body is dropped when the trigger wins. |
| `queued` | The new run waits for the one in progress. | A `watch`: its changes are kept until the loop reads them, so the loop runs the body once for each. |
| `parallel` | Both run at the same time. | `ha.spawn` a task for every trigger. |

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:mode_single}}
```

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:mode_restart}}
```

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:mode_queued}}
```

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:mode_parallel}}
```

The four tests send the same two motions, thirty seconds apart, and show who does what. `single` runs once; `restart` turns the light on a
second time and turns it off a minute after the second motion; `queued` runs the second one after the first; `parallel` runs both, so there
are two `turn_off` calls, thirty seconds apart.

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:modes_test}}
```

> **Note:** `queued` has a queue of limited length. A watch that falls so far behind that its queue overflows gets an `Err` with the
> number of changes it missed, which the listing skips, and goes on with the changes after the gap. A `parallel` run
> that fails only logs: nothing waits for it. `spawn` gives you the [`Task`] when you want to wait for it, or stop it.
> [Doing several things](concepts/several-things.md) has the rest.

## Three automations, both ways

### A porch light, `mode: restart`

```yaml
alias: Porch light
mode: restart
triggers:
  - trigger: state
    entity_id: binary_sensor.porch_motion
    to: "on"
actions:
  - action: light.turn_on
    target:
      entity_id: light.porch
  - wait_for_trigger:
      - trigger: state
        entity_id: binary_sensor.porch_motion
        to: "off"
        for: "00:02:00"
  - action: light.turn_off
    target:
      entity_id: light.porch
```

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:porch_light}}
```

`mode: restart` is the `select!`: a second motion drops the run that waits for the two quiet minutes, and starts a new one.
The Rust waits for the level "no motion", `wait_until(...off())`, where the YAML waits for the edge `to: "off"`, on purpose: the motion that restarted the run can already have stopped by the time this wait is made, and the level still returns after two quiet minutes, where an edge would wait for a motion that never comes again. The test sends motion, quiet for 90 seconds, motion again, and checks that the light goes off two minutes after the **second** quiet,
not the first.

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:porch_light_test}}
```

### A warning when it is hot, `mode: single`

```yaml
alias: Hot living room
mode: single
triggers:
  - trigger: numeric_state
    entity_id: sensor.living_room_temperature
    above: 28
    for: "00:10:00"
conditions:
  - condition: time
    after: "08:00:00"
    before: "22:00:00"
actions:
  - action: notify.mobile_app_alex_phone
    data:
      message: "The living room is hot"
```

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:hot_living_room}}
```

The trigger is `wait_until_next(...above(28.0)).for_at_least(...)`, the time condition is an `if` on `ha.now().time()`, and the
action is a call. The default mode, `single`, is the plain `loop`. The test is a hot afternoon, which is reported, and a hot night,
which is not.

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:hot_living_room_test}}
```

### Goodnight on weekdays

```yaml
alias: Goodnight on weekdays
mode: single
triggers:
  - trigger: time
    at: "22:30:00"
conditions:
  - condition: time
    weekday: [mon, tue, wed, thu, fri]
  - condition: state
    entity_id: input_boolean.guest_mode
    state: "off"
actions:
  - action: light.turn_off
    target:
      entity_id: all
  - choose:
      - conditions:
          - condition: state
            entity_id: cover.garage_door
            state: "open"
        sequence:
          - action: cover.close_cover
            target:
              entity_id: cover.garage_door
  - action: script.turn_on
    target:
      entity_id: script.goodnight
```

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:goodnight}}
```

Two conditions become one `if` that `continue`s the loop, so the day is skipped and the next 22:30 is waited for. `entity_id: all` is
`light::ALL`, the list of every light of the house. The `choose` with one branch is an `if`. The tests run the automation on a Monday
with the garage door open, and then on a day with guests and on a Saturday, where nothing happens.

```rust
{{#rustdoc_include ../listings/src/from_yaml.rs:goodnight_test}}
```

## If you come from AppDaemon or NetDaemon

The ideas are the same ones: your code is a program next to Home Assistant, in a real language, with its own tests. What differs is the way
an automation is written.

- **Callbacks or one function.** In AppDaemon you register callbacks (`listen_state`, `run_daily`, `run_at_sunset`) that Python calls
  when something happens, and the state of the automation lives in fields of an object. In crabode an automation is *one* `async fn` that is
  started once and runs from the top: `wait_for_sunset().await`, the call, `wait_for_time(...).await`, and the position in the function is the state.
  A timer you would cancel in AppDaemon is a wait that you drop in a `select!`.
- **Reactive streams or waits.** NetDaemon's rx-style subscriptions on a state, with `.Where(...)` and `.Throttle(...)`, are a `loop` over
  [`wait_until_next`] with a [`Condition`], and `for_at_least` is the debounce.
- **Entities.** In both you write the entity id as text. Here `crabode-codegen` writes a constant for each entity, area and service
  of your own house, and a typo is a compile error ([Generating your home](getting-started/generating-your-home.md)).
- **Time in tests.** There is a paused clock and a fake Home Assistant, so a test of "after two quiet minutes" takes no time
  ([Testing](testing.md)).
- **Restarts.** When the connection to Home Assistant is lost and comes back, the runtime starts every automation again from the top, with a
  fresh view of all the states, so an automation does not keep a stale subscription ([The life of a program](concepts/life-of-a-program.md)).

[`wait_until`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.wait_until
[`wait_until_next`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.wait_until_next
[`Ha::triggers`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.triggers
[`Ha::render_template`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.render_template
[`Condition`]: https://docs.rs/crabode/latest/crabode/condition/struct.Condition.html
[`Task`]: https://docs.rs/crabode/latest/crabode/ha/struct.Task.html
[`jiff`]: https://docs.rs/jiff/latest/jiff/
