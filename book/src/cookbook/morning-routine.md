# A morning routine from a calendar

Every morning the kitchen light and the coffee machine come on at seven. When the family calendar has an event that
starts early, the routine starts 90 minutes before it. On a day with an all-day event called *Day off*, there is no routine.

```rust
{{#rustdoc_include ../../listings/src/cookbook/morning_routine.rs:morning_routine}}
```

## How it works

- At 05:00 the automation asks for the events of today. [`Ha::calendar_events`] takes the calendar and two points in time,
  asks Home Assistant (`calendar.get_events`) and reads the answer into a list of typed [`CalendarEvent`]s. It only reads, so it
  is sent in dry-run mode too, and the program can decide what to do even when it does not act.
- The day is from the start of today to the start of tomorrow **on the wall clock of the house**: `start_of_day`
  and `tomorrow` are [`jiff`] methods that know the day of the clock change has 23 or 25 hours.
- [`CalendarEvent::start`] is a [`DayOrTime`]: `Day` for an all-day event and `Time` for an event with a time. `wake_up_at` is a
  plain function of the time now, the usual wake-up time and the events, which is why it can be read, and tested, without Home Assistant:
  no routine for a *Day off*, otherwise the earlier of seven o'clock and the start of the first event that has not started yet, minus 90 minutes.
- `continue` goes round the loop: a day without routine ends at the next 05:00.
- [`sleep_until`] waits for the moment, and returns at once if it has passed (an event at 06:00 gives 04:30, and the
  routine starts at 05:00).
- The routine is two service calls.
- A reconnect between 05:00 and the wake-up time starts the automation again from the top, and it waits for tomorrow's 05:00: that day's routine is lost.
  Keep the date of the last run in the [store](../concepts/remembering.md) and compare it with `ha.now()` at the start if that matters.

> **Note:** The events are those that overlap the time asked for, as Home Assistant gives them, so an event
> that began last night and goes on is in the list. `wake_up_at` only looks at events that start after now, and the
> fourth test checks it. An all-day event has a `Day`, not a time, and a longer one spans several days.

## The tests

The calendar is given its events with [`Scenario::calendar`], and the fake answers with the events of the time asked for.
The tests expect the question too: a query is a service call, like any other, and the test kit records it.

```rust
{{#rustdoc_include ../../listings/src/cookbook/morning_routine.rs:morning_routine_test}}
```

The clock starts at 04:50 in Berlin on 22 December, so the question comes at 05:00. The first test has no events
and the routine starts at seven. In the second a flight at 07:30 moves it to 06:00. In the third an event began last night: it is ignored. The fourth has a day off: no
call for twenty hours.

## Variations

- **Only for events of one kind.** Filter on `event.summary()`, `event.location()` or `event.description()`, which are the
  fields of the calendar event, or read any other field with `event.field::<T>("name")`.
- **When the event starts, not when the day does.** The Home Assistant `calendar` trigger fires at the start or end of
  an event: [`CalendarTrigger`] through [`Ha::triggers`].
- **The calendar's own state.** `calendar::FAMILY.event_active()` is a condition that is true while an event is going on, with no query.

[`Ha::calendar_events`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.calendar_events
[`CalendarEvent`]: https://docs.rs/crabode/latest/crabode/answer/struct.CalendarEvent.html
[`CalendarEvent::start`]: https://docs.rs/crabode/latest/crabode/answer/struct.CalendarEvent.html#method.start
[`DayOrTime`]: https://docs.rs/crabode/latest/crabode/answer/enum.DayOrTime.html
[`jiff`]: https://docs.rs/jiff/latest/jiff/
[`sleep_until`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.sleep_until
[`Scenario::calendar`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.calendar
[`CalendarTrigger`]: https://docs.rs/crabode/latest/crabode/trigger/struct.CalendarTrigger.html
[`Ha::triggers`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.triggers
