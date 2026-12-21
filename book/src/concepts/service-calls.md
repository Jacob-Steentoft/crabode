# Service calls

After this page you can change the house with typed calls, handle what goes wrong, ask a service for an answer, and send a call that has no generated type.

## A typed call

The code generator makes a type for each service of your Home Assistant, and, in `generated::prelude`, a method for it on the handles of its domain. `light::PORCH.turn_on()` is a call of `light.turn_on` aimed at the porch light. The fields of the service are methods of the call, and the fields that a service requires are the arguments of the method. [`Ha::call`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.call) sends it:

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:typed}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:typed_test}}
```

The second call is aimed at an array of two lights: a list of handles of one type has the same methods as one handle. You can also aim a call at an area, a floor or a label ([Areas, floors and labels](areas-floors-labels.md)).

The test says what it expects with the same typed calls, so a renamed entity or a misspelt field is a compile error in the test too.

A call is built by the methods of a handle (`light::PORCH.turn_on()`), passed by reference to `ha.call`, and sent when the future it returns is first polled, which is when you `.await` it. Nothing is sent before.

## Only what the service takes

Each service says which handle types it can be aimed at, with the trait [`Accepts`](https://docs.rs/crabode/latest/crabode/service/trait.Accepts.html). `light.turn_on` takes lights, so a switch does not compile:

```rust,compile_fail
{{#include ../../listings/compile_fail/switch_turn_on_light.rs:switch_turn_on_light}}
```

```console
error[E0277]: `TurnOn` cannot be aimed at `Switch`
```

A field has the type the service gives it, and a field the service does not have is not a method. See [the tutorial](../tutorial.md) for that one. When you really want to aim a service at another domain, pass `.id()`: an [`EntityId`](https://docs.rs/crabode/latest/crabode/struct.EntityId.html) is accepted by every service that has a target.

## What the device supports

A typed call is also checked against what the entity says it can do, before it is sent. `turn_on().transition(2.0)` needs a light that reports the `TRANSITION` feature. A light that reports its features without it gets no call, and `ha.call` fails with [`ServiceErrorKind::Unsupported`](https://docs.rs/crabode/latest/crabode/call/enum.ServiceErrorKind.html), which names the entity and what it lacks:

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:unsupported}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:unsupported_test}}
```

```text
light.turn_on: not sent: `light.porch` does not support the field `transition`: it needs TRANSITION and reports EFFECT
```

An entity that is not in the states, or that reports no features at all, is not refused: crabode refuses only what it knows. Only entities that the call *names* are checked. When you know better than the device, [`ServiceCall::unchecked`](https://docs.rs/crabode/latest/crabode/service/struct.ServiceCall.html#method.unchecked) sends the call as it is.

## Outcomes and errors

`ha.call` returns `Result<Outcome, ServiceError>`. An [`Outcome`](https://docs.rs/crabode/latest/crabode/enum.Outcome.html) is one of:

- `Sent`: Home Assistant carried the call out;
- `EmptyTarget`: the call was aimed at a list with nothing in it, so nothing was sent;
- [`DryRun`](https://docs.rs/crabode/latest/crabode/enum.Outcome.html#variant.DryRun): the program is in dry-run mode, and the call was only logged ([The life of a program](life-of-a-program.md)).

[`Outcome::was_sent`](https://docs.rs/crabode/latest/crabode/enum.Outcome.html#method.was_sent) says whether it was the first.

A [`ServiceError`](https://docs.rs/crabode/latest/crabode/struct.ServiceError.html) names the service and says what happened (`kind()`). Nothing is ever retried. What you need to know is whether sending again is safe, and the error says:

- [`not_sent()`](https://docs.rs/crabode/latest/crabode/struct.ServiceError.html#method.not_sent): Home Assistant did nothing. The fields were refused here, the device does not support the call, the connection had ended, the rate limit was used up, dry-run mode kept it back, or (for a call made for its answer) the target was empty.
- [`outcome_unknown()`](https://docs.rs/crabode/latest/crabode/struct.ServiceError.html#method.outcome_unknown): the connection ended before the reply, or Home Assistant answered `timeout`. Home Assistant may or may not have done it. Send it again only if doing it twice is harmless.
- A `Refused` kind: Home Assistant answered with an error. Mostly that means it did nothing, but not always: a service that fails half way reports the same.
- [`NoResponse`](https://docs.rs/crabode/latest/crabode/call/enum.ServiceErrorKind.html#variant.NoResponse) and [`Unreadable`](https://docs.rs/crabode/latest/crabode/call/enum.ServiceErrorKind.html#variant.Unreadable): Home Assistant did it, and the answer is missing or not in the shape crabode expects. Sending again does it twice.

[`ServiceError::delivery`](https://docs.rs/crabode/latest/crabode/struct.ServiceError.html#method.delivery) gives the same three answers as one value.

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:outcome}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:outcome_test}}
```

`good_night` waits for the house mode to become `Night`, and then turns three lights off. It treats the cases it has an answer for and passes the rest on with `?`: the automation then ends with that error, which the runtime logs, and starts it again after a pause (see [The life of a program](life-of-a-program.md)).

## The rate limit

An automation that goes round a loop without ever waiting would call services as fast as the connection takes them. So each automation has a *call limit*: a burst of 100 calls, and one more call allowed each second. A call over the limit is **not sent and not delayed**. It fails at once with [`ServiceErrorKind::RateLimited`](https://docs.rs/crabode/latest/crabode/call/enum.ServiceErrorKind.html#variant.RateLimited).

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:rate_limit}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:rate_limit_test}}
```

```text
light.toggle: not sent: too many service calls too fast (the call limit is used up)
```

`blink_forever` is a mistake: nothing in the loop waits for anything. The limit turns it into a hundred calls and an error. An automation that only does what it should never gets near it. The limit counts in dry-run mode too, and a restart of the automation does not refill it. The runtime has settings for it: [`call_limit`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.call_limit) for all automations and [`call_limit_for`](https://docs.rs/crabode/latest/crabode/runtime/struct.RuntimeBuilder.html#method.call_limit_for) for one.

## Asking for an answer

Some services answer with data: the events of a calendar, the items of a list, a forecast. There are several methods, and the difference is what they are for:

| Method | For | In dry-run mode |
|---|---|---|
| [`call`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.call) | a service that *does* something | logged, not sent |
| [`call_for_response`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.call_for_response) | a service that does something *and* answers | an error ([`DryRun`](https://docs.rs/crabode/latest/crabode/call/enum.ServiceErrorKind.html#variant.DryRun)), because there is no answer |
| [`query`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.query) | a service that only *reads* and answers | sent |
| [`command`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.command) | a WebSocket command that only reads or computes | sent |
| [`act`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.act) | a WebSocket command that does something | logged, not sent |

`query` is "`call_for_response` that is allowed to run in dry-run mode". Calling it is your promise that the service changes nothing: nothing checks it. A service that does act, called through `query`, acts in dry-run mode.

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:ask_and_do}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:ask_and_do_test}}
```

The program is in dry-run mode in the test. The first call is only logged (`sent=false`), `call_for_response` fails with [`DryRun`](https://docs.rs/crabode/latest/crabode/call/enum.ServiceErrorKind.html#variant.DryRun), and `query` is sent and answers.

A service that never answers cannot be asked for an answer. For a typed call that is checked when the program is *built* (`cargo build` or `cargo test`; `cargo check` stops before it). For a call by hand, Home Assistant refuses it.

The answer is JSON. [`TodoItem::list_from`](https://docs.rs/crabode/latest/crabode/answer/struct.TodoItem.html#method.list_from) reads it as typed items.

## Typed answers

For the three services that answer most often, `Ha` asks and reads in one step. All three only read, so they are sent in dry-run mode too:

- [`calendar_events`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.calendar_events) gives the [`CalendarEvent`](https://docs.rs/crabode/latest/crabode/answer/struct.CalendarEvent.html)s of a calendar between two moments;
- [`todo_items`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.todo_items) gives the [`TodoItem`](https://docs.rs/crabode/latest/crabode/answer/struct.TodoItem.html)s of a list;
- [`forecasts`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.forecasts) gives the [`Forecast`](https://docs.rs/crabode/latest/crabode/answer/struct.Forecast.html)s of a weather entity, of a [`ForecastKind`](https://docs.rs/crabode/latest/crabode/answer/enum.ForecastKind.html).

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:typed_answers}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:typed_answers_test}}
```

An answer that is not in the shape Home Assistant gives the service fails with [`ServiceErrorKind::Unreadable`](https://docs.rs/crabode/latest/crabode/call/enum.ServiceErrorKind.html#variant.Unreadable). Like a typed state, an answer keeps every field: `field("key")` reads any of them. In a test, [`Scenario::calendar`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.calendar), [`todo_list`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.todo_list) and [`forecast`](https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.forecast) say what the fake house answers.

## Scripts, templates, events and other commands

Home Assistant has more than services. These are methods of `Ha`. `fire_event` and `execute_script` need the token of an administrator:

- [`command`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.command) and [`act`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.act) send a typed WebSocket command from [`crabode::client::command`](https://docs.rs/crabode/latest/crabode/client/command/index.html). The compiler keeps the two apart: a command that only reads does not go through `act`, and the other way round.
- [`fire_event`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.fire_event) puts an event on the event bus. The data is anything that serialises to a JSON object, or `()`.
- [`execute_script`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.execute_script) runs a list of actions, as you would write them in a script, and returns when they are done. A `stop` action with `response_variable` gives back a response.
- [`render_template`](https://docs.rs/crabode/latest/crabode/struct.Ha.html#method.render_template) renders a Home Assistant template once. It reads, so it is sent in dry-run mode too.

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:commands}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:commands_test}}
```

`fire_event` and `execute_script` change things, so in dry-run mode they are only logged. `execute_script` returns a [`CommandOutcome`](https://docs.rs/crabode/latest/crabode/call/enum.CommandOutcome.html): `Sent` with the result, or `DryRun`.

## A call by hand

A service that has no generated type (it was added after you generated, or it is a custom integration's) is a [`ServiceCall`](https://docs.rs/crabode/latest/crabode/service/struct.ServiceCall.html) written by hand:

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:by_hand}}
```

```rust
{{#rustdoc_include ../../listings/src/concepts/service_calls.rs:by_hand_test}}
```

It is the same message as the typed call, so the test can expect it with the typed one. But by hand nothing is checked: not the domain of the target, not the field names, not the types, not the features. A mistake is Home Assistant's refusal at run time. Regenerate your home ([Generating your home](../getting-started/generating-your-home.md)) and use the typed call when you can.

## Summary

- `ha.call(&entity.service().field(..)).await` sends a typed call. The compiler checks the target and the fields.
- A service is aimed only at the handle types it `Accepts`; `.id()` is the way around.
- Calls are checked against `supported_features` before they are sent.
- `Outcome` says sent, empty or dry-run. `ServiceError` says whether sending again is safe.
- Each automation is limited to a burst of 100 calls and one a second. A call over the limit fails and is not delayed.
- `call` acts, and `query` and `command` only read and also run in dry-run mode. `call_for_response` fails in dry-run mode, and `act` is only logged.
- `calendar_events`, `todo_items` and `forecasts` are typed answers. `execute_script`, `render_template` and `fire_event` are the rest.
- `ServiceCall::new(..)` is the call by hand, without any check.
