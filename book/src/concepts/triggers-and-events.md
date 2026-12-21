# Triggers and events

After this page you can react to what Home Assistant's own trigger engine sees: a button, a webhook, an
event on its bus. You can tell Home Assistant about something with an event of your own. And you can tell
when a change was made by your program and when by a person, which is what a manual override needs.

## A trigger or a state wait

Most automations wait for a state: the door is open, the room is warm. That is [a wait](waiting.md), and it
is the better tool whenever the answer can be read from the states. It looks at the world as it is, so it
works the same after a reconnect.

Some things never show in a state. A button was pressed. A request arrived at a webhook. Something fired an
event on the bus. A tag was scanned. Home Assistant knows these through its **triggers**, the same ones you
write under `trigger:` in a YAML automation, and crabode can subscribe to them with
[`Ha::triggers`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.triggers). You get a stream of
firings.

| You want to react to | Use |
|---|---|
| An entity being in a state, or reaching one | a wait (`wait_until`, `wait_until_next`) |
| A state that has held for some time | a wait with `for_at_least`, or a state trigger with `for_at_least` |
| A button, a device trigger, a webhook, a tag, an MQTT message | a trigger |
| An event on Home Assistant's bus | an event trigger |
| Something Home Assistant counts for you (a calendar event starting, a zone being entered) | a trigger |

A firing is an edge, and only a live one. What happened before you subscribed, or while the program was
disconnected, is never replayed. After a reconnect the automation starts again and subscribes again, and it
sees the firings from then on. State that matters has to be read as a state.

> **Note:** Subscribing to triggers needs the token of an **administrator**. With any other token Home
> Assistant refuses, and [`Ha::triggers`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.triggers)
> returns [`TriggerError::NotAllowed`](https://docs.rs/crabode/latest/crabode/trigger/enum.TriggerError.html).
> Waits and ordinary service calls do not need one.

## A webhook

```rust
{{#rustdoc_include ../../listings/src/concepts/triggers_and_events.rs:garage_webhook}}
```

[`WebhookTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.WebhookTrigger.html) is the builder
for a `webhook` trigger: a request to `/api/webhook/garage-door-7c1e` on Home Assistant. Each platform of
Home Assistant has a builder like it, and `ha.triggers(...)` takes it as it is. It takes a list of triggers
too, and anything else that turns into the configuration that you would write in YAML, such as
`serde_json::json!`.

`ha.triggers(...)` returns once Home Assistant has accepted the subscription. What it gives you is a
[`Triggers`](https://docs.rs/crabode/latest/crabode/struct.Triggers.html): a stream of
[`Firing`](https://docs.rs/crabode/latest/crabode/struct.Firing.html)s. You read it with
[`next`](https://docs.rs/crabode/latest/crabode/struct.Triggers.html#method.next), which returns
`Err(Lagged)` where firings were dropped because your automation fell far behind. Most programs cannot do
anything about that, and so [`skip_lagged`](https://docs.rs/crabode/latest/crabode/struct.Triggers.html#method.skip_lagged)
logs it as a warning and goes on. That is what the listing does. Dropping the `Triggers` unsubscribes.

A firing has a view for each platform. `firing.webhook()` is `Some` for a webhook firing and `None` for
any other, and its `json()` is the body of the request.

> **Note:** Anyone who knows the id of a webhook can fire it, so make it hard to guess. By default
> a `WebhookTrigger` takes `POST` and `PUT` from the local network only, and the listing narrows it to `POST`
> with [`methods`](https://docs.rs/crabode/latest/crabode/trigger/struct.WebhookTrigger.html#method.methods).
> Home Assistant needs its `webhook` integration, which `default_config` includes.

The test kit has `run.webhook(id, body)` for a request, and the fake Home Assistant delivers it to the
automation that subscribed:

```rust
{{#rustdoc_include ../../listings/src/concepts/triggers_and_events.rs:test_webhook}}
```

## Several triggers, and what fired

```rust
{{#rustdoc_include ../../listings/src/concepts/triggers_and_events.rs:front_door}}
```

One subscription can hold a list of triggers of different platforms. `Trigger::from(...)` turns each
builder into a [`Trigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.Trigger.html), so that
they fit in one list. The `id` of each trigger comes back in the firing as
[`firing.id()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.id), and that is how the
automation knows which one fired.

The two triggers here are:

- an `event` trigger: an event of type `doorbell_pressed` whose data has `"button": "front"`. The event
  data may hold more, and only the keys you name must match.
- a `state` trigger with `for_at_least`: the front door has been `on` for a full minute. Home Assistant does
  the counting. For a firing like this one, `firing.state_change()` has the entity and its states
  before and after, and
  [`held_for`](https://docs.rs/crabode/latest/crabode/trigger/struct.StateChange.html#method.held_for) is
  how long the state had held.

These are the builders, and the view of a firing that reads each:

| Builder | Firing view |
|---|---|
| [`StateTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.StateTrigger.html), [`NumericStateTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.NumericStateTrigger.html), [`TemplateTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.TemplateTrigger.html) | [`state_change()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.state_change) |
| [`TimeTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.TimeTrigger.html), [`TimePatternTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.TimePatternTrigger.html) | [`time()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.time) |
| [`EventTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.EventTrigger.html), [`HomeAssistantTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.HomeAssistantTrigger.html) | [`event()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.event) |
| [`WebhookTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.WebhookTrigger.html) | [`webhook()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.webhook) |
| [`MqttTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.MqttTrigger.html) | [`mqtt()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.mqtt) |
| [`TagTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.TagTrigger.html) | [`tag()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.tag) |
| [`ZoneTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.ZoneTrigger.html) | [`zone()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.zone) |
| [`SunTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.SunTrigger.html) | [`sun()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.sun) |
| [`CalendarTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.CalendarTrigger.html) | [`calendar()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.calendar) |
| [`ConversationTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.ConversationTrigger.html) | [`conversation()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.conversation) |
| [`NotificationTrigger`](https://docs.rs/crabode/latest/crabode/trigger/struct.NotificationTrigger.html) | [`notification()`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.notification) |

A view is `None` for a firing of another platform. For a trigger that has no builder, such as a device
trigger, write the configuration with
[`Trigger::json`](https://docs.rs/crabode/latest/crabode/trigger/struct.Trigger.html#method.json). Read
what a firing has beyond the views with
[`Firing::get`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.get), or all of it with
[`Firing::variables`](https://docs.rs/crabode/latest/crabode/struct.Firing.html#method.variables). Values for
the templates of a trigger go in with
[`Ha::triggers_with_variables`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.triggers_with_variables).

The builders write the form that every supported release of Home Assistant takes.

The test, with the event of a doorbell, a door that stays open and the event that the automation fires:

```rust
{{#rustdoc_include ../../listings/src/concepts/triggers_and_events.rs:test_front_door}}
```

The fake Home Assistant of the test kit plays the `state`, `numeric_state`, `event`, `tag`, `time`,
`time_pattern`, `webhook` and `mqtt` triggers by itself, as Home Assistant does: `run.set(...)` and
`run.advance(...)` fire them. Every other platform fires only when the test says so, with
`run.fire_trigger(config, firing)`.

The scenario waits at the start until one subscription to triggers exists (`waiting_for_triggers(1)`), so the test
does not fire before the automation has subscribed.

The same automation with a token that is not an administrator's fails at once, and says why:

```rust
{{#rustdoc_include ../../listings/src/concepts/triggers_and_events.rs:test_not_admin}}
```

`not_admin()` makes the fake refuse what Home Assistant refuses a user that is not an administrator.

The automation is started again after a wait, like any that fails ([The life of a program](life-of-a-program.md)),
and fails again until the token is the right one.

## Telling Home Assistant: `fire_event`

The `front_door` automation ends a firing with
[`Ha::fire_event`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.fire_event). It puts an event
of your own on Home Assistant's bus, with some data, and any automation in Home Assistant can trigger on it:

```yaml
trigger:
  - trigger: event
    event_type: front_door_left_open
```

That is the way to hand something to the part of your home that is still YAML. `fire_event` needs an
administrator's token too. In [dry-run mode](life-of-a-program.md#dry-run) it is only logged. The test kit
checks it with `run.expect_fired_event`.

## Whose change was it?

A light was switched off. By your program, or by someone at the wall? A motion light has to know, because a
person who changed the light does not want the program to change it back.

Home Assistant puts a *context* on every state that a service call changes. Crabode remembers the contexts
of the calls your program made, and
[`is_own`](https://docs.rs/crabode/latest/crabode/call/struct.Caller.html#method.is_own) says whether a
[`Change`](https://docs.rs/crabode/latest/crabode/struct.Change.html) has one of them, or a child of one (the
entities that a script or an automation changed because your call started it).

```rust
{{#rustdoc_include ../../listings/src/concepts/triggers_and_events.rs:porch_light}}
```

`porch_light` turns the light on at 30 %, and then waits for two things at once: two minutes without motion,
or a change by hand. In the first case it turns the light off. In the second it logs that the light was
switched by hand, leaves it as the person made it, and waits for the room to be quiet before it starts over.

The race between the two waits is `tokio::select!`. Each branch is `pattern = future => code`: the first future
to finish wins, the others are dropped, and the code of the winner runs. Our waits finish with `()`, so the
pattern is `()`. [Doing several things](several-things.md) explains it further.
`switched_by_hand` follows the light with a
[`Watch`](https://docs.rs/crabode/latest/crabode/live/struct.Watch.html), which is made after the call that
turned the light on has returned. It looks only at changes of the state (`state_changed()`, so a change of
brightness alone does not count), and it returns for the first one that is not the program's own. If the
watch ends, because the connection did, it does not return: the automation is cancelled and started again
with the generation, and does not mistake the end of the feed for a hand. The cookbook has the same pattern
in [A motion light with a manual override](../cookbook/motion-light.md).

Why the check is
[`is_own_settled`](https://docs.rs/crabode/latest/crabode/call/struct.Caller.html#method.is_own_settled) and
not `is_own`: Home Assistant answers a call when the service has finished, and the change that the service
made can reach you before the answer does. Once a call has returned, `is_own` recognises every change that
it caused, whenever it arrived, so it is enough when your watch is made after the call returned, as here.
But `is_own` answers from what it knows at that instant, and says `false` for a change of a call that is
still on its way: one made by another task, or by another branch of a `select!`. `is_own_settled` waits until
the calls that were in flight have been answered, and then says. It costs nothing when no call is in flight,
and so the book uses it as the safe default.

The first test has a second automation that turns the light off in the middle of it, while the watch is
running, and checks that the program does not take that for a hand. The second has a person switch it off:

```rust
{{#rustdoc_include ../../listings/src/concepts/triggers_and_events.rs:test_override}}
```

> **Note:** Three things `is_own` cannot do. In dry-run mode nothing is sent and nothing has a context, so no
> change is the program's own. The memory is bounded: it holds the last calls of the program, for a limited
> time (see [`CallerOptions`](https://docs.rs/crabode/latest/crabode/call/struct.CallerOptions.html)), and a
> change that comes later is not recognised. And a context is Home Assistant's attribution and not a proof:
> a slow device's own report, a few seconds after a call, may come without the call's context, and someone
> pressing the switch within those seconds gets it.

## Summary

- Use a wait when the answer is in a state, and a trigger for what only Home Assistant's trigger engine
  knows: buttons, webhooks, events, tags, device triggers.
- `Ha::triggers` takes a typed builder, a list of them, or JSON, and returns a stream of `Firing`s. Each
  firing has a view for its platform.
- Firings are live ones only. Subscribing needs an administrator's token, and `fire_event` does too.
- `fire_event` puts an event of your own on Home Assistant's bus.
- `is_own_settled` tells your program's changes from other people's. In dry-run mode there are none that
  are its own.
