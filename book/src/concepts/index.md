# Concepts

This chapter explains the parts of crabode one at a time, on the fictional house of this book. When you have read it you can say what a program does with the house, in what order, and which part of crabode does it. Read it in order the first time. Later, use it as a reference.

## The one picture

```text
                    state changes
Home Assistant ───────────────────▶ ┌───────────────────────────────┐
                                    │ the runtime                   │
                                    │ keeps a copy of every state   │
Home Assistant ◀─────────────────── │                               │
                    service calls   └───────────────┬───────────────┘
                                                    │ gives each automation an `Ha`
                                                    ▼
                                    async fn automation(ha: Ha)
                                    reads states, waits, calls services
```

A crabode program is a [`Runtime`](https://docs.rs/crabode/latest/crabode/struct.Runtime.html) with some automations in it. It does three things:

1. **It keeps a copy of every state.** The runtime connects to Home Assistant, reads all states once, and then applies each change it is sent. Reading a state is a look into this copy. It does not ask Home Assistant, so it is cheap and never waits.
2. **An automation is an `async fn`.** It gets one [`Ha`](https://docs.rs/crabode/latest/crabode/struct.Ha.html) and keeps it for its whole run. An automation is plain Rust code that runs from top to bottom, usually in a `loop`.
3. **An automation reads, waits and calls.** It *reads* states from the copy, it *waits* for the copy to look a certain way or for time to pass, and it *calls* services to change the house. Most of this chapter is these three verbs, in detail.

You have already seen the first two in [Hello, house](../getting-started/hello-house.md): it waited for the front door and read the outdoor temperature. The porch light of [the tutorial](../tutorial.md) adds the third: it calls services.

## The pages of this chapter

| Page | What you learn |
|---|---|
| [Entities and states](entities-and-states.md) | Handles, entity ids, `Reading`, typed state views, attributes and `supported_features` |
| [Conditions](conditions.md) | The questions you can ask about states, and what is true when a value is missing |
| [Waiting](waiting.md) | Levels and edges, holding for a time, following changes, `Cooldown` |
| [Service calls](service-calls.md) | Typed calls, what can go wrong, answers, scripts, templates and events |
| [Time](time.md) | The clock, sleeping, times of day, daylight saving time, sunrise and sunset |
| [Areas, floors and labels](areas-floors-labels.md) | Aiming at a room, a floor or a label instead of one entity |
| [Triggers and events](triggers-and-events.md) | What only Home Assistant's own trigger engine knows |
| [Remembering](remembering.md) | The store: values that outlive a restart |
| [Doing several things](several-things.md) | Tasks inside one automation, and several automations |
| [The life of a program](life-of-a-program.md) | Connections, restarts, dry-run mode and shutdown |

## Summary

- The runtime keeps a copy of all states; reading is a look into it.
- An automation is an `async fn` that is given an `Ha`.
- An automation reads, waits and calls. The other pages of this chapter explain each in turn.
