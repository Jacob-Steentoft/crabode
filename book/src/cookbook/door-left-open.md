# A door left open

When the front door has been open for five minutes, send a notification. Send it again every ten minutes, and
send one more when the door is closed.

```rust
{{#rustdoc_include ../../listings/src/cookbook/door_left_open.rs:door_left_open}}
```

## How it works

- `wait_until(FRONT_DOOR.on()).for_at_least(OPEN_FOR)` returns when the door has been open without a break for five
  minutes. A door that closes after four minutes starts the wait over: [`for_at_least`] counts again from
  the next time the condition becomes true.
- `closed` is a wait that is made once and awaited later. It is `Unpin`, so `&mut closed` can be raced again and
  again in the loop without starting over. A wait keeps what it has seen ([Waiting](../concepts/waiting.md)).
- Each round of the inner loop sends a message, then races the closing of the door against ten minutes
  of [`sleep`]. If the door closes, the loop ends. If the sleep wins, the counter grows and the loop sends the next message.
- After the loop the automation says the door is closed, and the outer loop goes back to waiting for the next time it is open.
- `notify` is a [`ServiceCall`] written by hand, because the house has no `notify` service in its snapshot. The call is
  a function of its own so that the test can build the same call.

> **Note:** A wait follows its entities from the moment it is made, not from the moment it is awaited. `closed` is made
> before the first message is sent, so a door that closes while that message is on its way is not missed.

## The tests

The test kit moves the clock with [`advance`]. A door that is open for four minutes is not reported (second
test); a door that stays open is reported at five and at fifteen minutes, and a last time when it closes.

```rust
{{#rustdoc_include ../../listings/src/cookbook/door_left_open.rs:door_left_open_test}}
```

## Variations

- **Escalate.** Change the text after the third message, or call a second notifier (a different phone, a smart speaker).
- **Only at night.** Check `ha.now().time()` before each message, and keep the loop running.
- **A back door as well.** Make the function take the door as an argument and register it twice:
  `.automation("front_door", |ha| door_left_open(ha, FRONT_DOOR))`, and the same with the other door.
- **A time limit.** Stop after an hour with a counter: a door that is left open all day does not need 144 messages.

[`for_at_least`]: https://docs.rs/crabode/latest/crabode/wait/struct.Wait.html#method.for_at_least
[`sleep`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.sleep
[`ServiceCall`]: https://docs.rs/crabode/latest/crabode/service/struct.ServiceCall.html
[`advance`]: https://docs.rs/crabode/latest/crabode/testkit/run/struct.Run.html#method.advance
