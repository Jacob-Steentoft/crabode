//! Dates, times, counters, texts, schedules and zones in a fake home that obeys: their values
//! as state words, the conditions on them, and what their services do. A fictional home.

use std::sync::Arc;

use crabode_runtime::entity::{
    Counter, Date, Datetime, Entity, InputDatetime, InputText, Person, Schedule, Text, Time, Zone,
};
use crabode_runtime::jiff::civil::{date, time};
use crabode_runtime::runtime::AutomationResult;
use crabode_runtime::service::ServiceCall;
use crabode_runtime::state::{CounterState, InputDatetimeState, TypedState};
use crabode_runtime::{Ha, Timestamp};
use crabode_testkit::{Scenario, off, on, raw_state};

const VISITORS: Counter = Counter::new("counter.visitors");
const HOLIDAY: Date = Date::new("date.holiday_start");
const WAKE_UP: Time = Time::new("time.wake_up");
const SERVICE: Datetime = Datetime::new("datetime.next_service");
const ARRIVAL: InputDatetime = InputDatetime::new("input_datetime.guests_arrive");
const BEDTIME: InputDatetime = InputDatetime::new("input_datetime.bedtime");
const DISPLAY: Text = Text::new("text.hall_display");
const NOTE: InputText = InputText::new("input_text.door_note");
const QUIET_HOURS: Schedule = Schedule::new("schedule.quiet_hours");
const ALLOTMENT: Zone = Zone::new("zone.allotment");
const RESIDENT: Person = Person::new("person.resident_one");

fn call(domain: &str, service: &str, target: impl Entity) -> ServiceCall {
    ServiceCall::new(domain, service).target(target)
}

fn set_to(value: i64) -> ServiceCall {
    call("counter", "set_value", VISITORS).field("value", value)
}

async fn count(ha: Ha) -> AutomationResult {
    ha.call(&call("counter", "increment", VISITORS)).await?;
    ha.wait_until(VISITORS.above(8.0)).await;
    ha.call(&call("counter", "increment", VISITORS)).await?;
    ha.wait_until(VISITORS.between(10.0, 10.0)).await;
    ha.call(&call("counter", "decrement", VISITORS)).await?;
    ha.wait_until(VISITORS.between(8.0, 8.0)).await;
    ha.call(&set_to(2)).await?;
    ha.wait_until(VISITORS.between(2.0, 2.0)).await;
    // Refused as Home Assistant refuses it: off the step of 2, and above the maximum.
    for refused in [set_to(5), set_to(12)] {
        if ha.call(&refused).await.is_err() {
            ha.call(&call("counter", "reset", VISITORS)).await?;
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_counter_steps_within_its_limits() {
    let run = Scenario::new()
        .state(
            VISITORS,
            raw_state("7")
                .attr("initial", 3)
                .attr("step", 2)
                .attr("minimum", 0)
                .attr("maximum", 10),
        )
        .devices_obey()
        .automation("count", count)
        .start()
        .await;
    run.expect_calls([
        call("counter", "increment", VISITORS),
        call("counter", "increment", VISITORS),
        call("counter", "decrement", VISITORS),
        set_to(2),
        set_to(5),
        call("counter", "reset", VISITORS),
        set_to(12),
        call("counter", "reset", VISITORS),
    ]);
    assert_eq!(run.state(VISITORS), "3");
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_counter_is_a_whole_number() {
    let run = Scenario::new().state(VISITORS, 4).start().await;
    assert_eq!(run.state(VISITORS), "4");
    let visitors = CounterState::decode(&Arc::new(run.raw_state(VISITORS))).expect("a number");
    assert_eq!(visitors.value(), 4);
    run.finish().await;
}

fn new_values() -> [ServiceCall; 7] {
    [
        call("date", "set_value", HOLIDAY).field("date", "2027-07-01"),
        call("time", "set_value", WAKE_UP).field("time", "06:45:30"),
        call("datetime", "set_value", SERVICE).field("datetime", "2027-01-01T11:00:00+01:00"),
        call("input_datetime", "set_datetime", ARRIVAL).field("datetime", "2026-12-24 19:00:00"),
        call("input_datetime", "set_datetime", BEDTIME).field("time", "22:15:00"),
        call("text", "set_value", DISPLAY).field("value", "Welcome"),
        call("input_text", "set_value", NOTE).field("value", "Back at five"),
    ]
}

async fn set_values(ha: Ha) -> AutomationResult {
    for value in new_values() {
        ha.call(&value).await?;
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn dates_times_and_texts_take_their_values() {
    let at: Timestamp = "2026-12-24T18:00:00Z".parse().expect("a point in time");
    let arrival = date(2026, 12, 24)
        .at(18, 30, 0, 0)
        .in_tz("Europe/Berlin")
        .expect("a zoned time");
    let run = Scenario::new()
        .state(HOLIDAY, date(2026, 12, 24))
        .state(WAKE_UP, time(7, 30, 0, 250_000_000))
        .state(SERVICE, at)
        .state(ARRIVAL, arrival)
        .state(BEDTIME, time(22, 0, 0, 0))
        .state(DISPLAY, "Hello")
        .state(NOTE, "")
        .start()
        .await;
    assert_eq!(run.state(HOLIDAY), "2026-12-24");
    assert_eq!(run.state(WAKE_UP), "07:30:00.250000");
    assert_eq!(run.state(SERVICE), "2026-12-24T18:00:00+00:00");
    assert_eq!(run.state(ARRIVAL), "2026-12-24 18:30:00");
    assert_eq!(run.state(BEDTIME), "22:00:00");
    let arrival = InputDatetimeState::decode(&Arc::new(run.raw_state(ARRIVAL))).expect("a date");
    assert_eq!(
        arrival.timestamp(),
        Some("2026-12-24T17:30:00Z".parse().expect("a point in time"))
    );
    assert_eq!(run.state(DISPLAY), "Hello");
    run.finish().await;

    let run = Scenario::new()
        .state(HOLIDAY, date(2026, 12, 24))
        .state(WAKE_UP, time(7, 30, 0, 0))
        .state(SERVICE, at)
        .state(
            ARRIVAL,
            date(2026, 12, 24)
                .at(18, 30, 0, 0)
                .in_tz("UTC")
                .expect("UTC"),
        )
        .state(BEDTIME, time(22, 0, 0, 0))
        .state(DISPLAY, "Hello")
        .state(NOTE, "")
        .devices_obey()
        .automation("set_values", set_values)
        .start()
        .await;
    run.expect_calls(new_values());
    assert_eq!(run.state(HOLIDAY), "2027-07-01");
    assert_eq!(run.state(WAKE_UP), "06:45:30");
    assert_eq!(run.state(SERVICE), "2027-01-01T10:00:00+00:00");
    assert_eq!(run.state(ARRIVAL), "2026-12-24 19:00:00");
    assert_eq!(run.state(BEDTIME), "22:15:00");
    assert_eq!(run.state(DISPLAY), "Welcome");
    assert_eq!(run.state(NOTE), "Back at five");
    run.finish().await;
}

async fn quiet_while_away(ha: Ha) -> AutomationResult {
    ha.wait_until(ALLOTMENT.occupied().and(QUIET_HOURS.on()))
        .await;
    ha.wait_until(RESIDENT.in_zone(ALLOTMENT)).await;
    ha.call(&call("text", "set_value", DISPLAY).field("value", "Out on the allotment"))
        .await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn schedules_and_zones_are_waited_for() {
    let run = Scenario::new()
        .state(ALLOTMENT, 0)
        .state(QUIET_HOURS, off())
        .state(RESIDENT, raw_state("home").attr("in_zones", ["zone.home"]))
        .state(DISPLAY, "")
        .devices_obey()
        .automation("quiet_while_away", quiet_while_away)
        .start()
        .await;
    run.set(
        QUIET_HOURS,
        on().attr("next_event", "2026-12-24T22:00:00+00:00"),
    )
    .await;
    run.set(ALLOTMENT, 1).await;
    run.set(
        RESIDENT,
        raw_state("Allotment").attr("in_zones", ["zone.allotment"]),
    )
    .await;
    run.expect_calls([call("text", "set_value", DISPLAY).field("value", "Out on the allotment")]);
    assert_eq!(run.state(DISPLAY), "Out on the allotment");
    run.finish().await;
}
