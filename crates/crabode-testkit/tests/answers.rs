//! A calendar, a to-do list and a weather forecast in a fake home: what the fake answers, and
//! automations that decide on it. A fictional home.
#![allow(clippy::expect_used)]

use crabode_runtime::answer::{CalendarEvent, Forecast, ForecastKind, TodoItem};
use crabode_runtime::call::ServiceErrorKind;
use crabode_runtime::entity::{Calendar, Text, Todo, Weather};
use crabode_runtime::jiff::civil::date;
use crabode_runtime::runtime::AutomationResult;
use crabode_runtime::service::ServiceCall;
use crabode_runtime::{Ha, Timestamp};
use crabode_testkit::{Scenario, off, on};

const BINS: Calendar = Calendar::new("calendar.bin_collection");
const SHOPPING: Todo = Todo::new("todo.shopping");
const ROOFTOP: Weather = Weather::new("weather.rooftop_station");
const DISPLAY: Text = Text::new("text.hall_display");

fn at(text: &str) -> Timestamp {
    text.parse().expect("a point in time")
}

fn show(text: &str) -> ServiceCall {
    ServiceCall::new("text", "set_value")
        .target(DISPLAY)
        .field("value", text)
}

fn bins() -> [CalendarEvent; 3] {
    [
        CalendarEvent::new("Paper", date(2026, 12, 28), date(2026, 12, 29)),
        CalendarEvent::new("Glass", date(2026, 12, 29), date(2026, 12, 30)),
        CalendarEvent::new(
            "Bins out",
            at("2026-12-27T19:00:00Z"),
            at("2026-12-27T19:15:00Z"),
        ),
    ]
}

/// Says which bins go out on the 28th, a day in Berlin.
async fn tomorrows_bins(ha: Ha) -> AutomationResult {
    let from = date(2026, 12, 28).at(0, 0, 0, 0).in_tz("Europe/Berlin")?;
    let to = date(2026, 12, 29).at(0, 0, 0, 0).in_tz("Europe/Berlin")?;
    let events = ha
        .calendar_events(BINS, from.timestamp(), to.timestamp())
        .await?;
    let names: Vec<&str> = events.iter().map(CalendarEvent::summary).collect();
    ha.call(&show(&names.join(", "))).await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_calendar_answers_with_the_events_of_the_time_asked_for() {
    let run = Scenario::new()
        .starting_at(date(2026, 12, 27).at(18, 0, 0, 0), "Europe/Berlin")
        .state(BINS, off().attr("message", "Bins out"))
        .calendar(BINS, bins())
        .automation("tomorrows_bins", tomorrows_bins)
        .start()
        .await;
    // Paper is all of the 28th in Berlin; Glass starts at its end, and Bins out ends before it.
    run.expect_calls([
        ServiceCall::new("calendar", "get_events")
            .target(BINS)
            .field("start_date_time", "2026-12-27T23:00:00+00:00")
            .field("end_date_time", "2026-12-28T23:00:00+00:00"),
        show("Paper"),
    ]);
    run.finish().await;
}

async fn shopping(ha: Ha) -> AutomationResult {
    ha.wait_until(SHOPPING.above(1.0)).await;
    let items = ha.todo_items(SHOPPING).await?;
    let open: Vec<&str> = items
        .iter()
        .filter(|item| !item.is_completed())
        .filter_map(TodoItem::summary)
        .collect();
    ha.call(&show(&open.join(", "))).await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_to_do_list_answers_with_its_items_and_shows_how_many_need_doing() {
    let run = Scenario::new()
        .todo_list(
            SHOPPING,
            [
                TodoItem::new("Milk"),
                TodoItem::new("Bread").completed_at(at("2026-12-20T10:00:00Z")),
                TodoItem::new("Eggs"),
            ],
        )
        .automation("shopping", shopping)
        .start()
        .await;
    assert_eq!(run.state(SHOPPING), "2");
    run.expect_calls([
        ServiceCall::new("todo", "get_items").target(SHOPPING),
        show("Milk, Eggs"),
    ]);
    run.finish().await;
}

async fn only_open(ha: Ha) -> AutomationResult {
    let open = ha
        .query(
            &ServiceCall::new("todo", "get_items")
                .target(SHOPPING)
                .field("status", "needs_action"),
        )
        .await?;
    let items = TodoItem::list_from(&open, SHOPPING)?;
    ha.call(&show(&items.len().to_string())).await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_items_asked_for_by_status_are_those_of_that_status() {
    let run = Scenario::new()
        .todo_list(
            SHOPPING,
            [
                TodoItem::new("Milk"),
                TodoItem::new("Bread").completed_at(at("2026-12-20T10:00:00Z")),
            ],
        )
        .automation("only_open", only_open)
        .start()
        .await;
    run.expect_calls([
        ServiceCall::new("todo", "get_items")
            .target(SHOPPING)
            .field("status", "needs_action"),
        show("1"),
    ]);
    run.finish().await;
}

async fn umbrella(ha: Ha) -> AutomationResult {
    let daily = ha.forecasts(ROOFTOP, ForecastKind::Daily).await?;
    let wet = daily
        .first()
        .and_then(Forecast::precipitation)
        .is_some_and(|millimetres| millimetres > 1.0);
    ha.call(&show(if wet { "Umbrella" } else { "Sunglasses" }))
        .await?;
    let error = ha
        .forecasts(ROOFTOP, ForecastKind::Hourly)
        .await
        .expect_err("no hourly forecast");
    let ServiceErrorKind::Refused(refusal) = error.kind() else {
        return Err(error.into());
    };
    ha.call(&show(&refusal.message)).await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_forecast_is_given_by_kind_and_a_kind_it_has_not_is_refused() {
    let run = Scenario::new()
        .forecast(
            ROOFTOP,
            ForecastKind::Daily,
            [Forecast::new(at("2026-12-28T00:00:00Z"))
                .with_condition("rainy")
                .with_precipitation(4.5)],
        )
        .automation("umbrella", umbrella)
        .start()
        .await;
    run.expect_calls([
        ServiceCall::new("weather", "get_forecasts")
            .target(ROOFTOP)
            .field("type", "daily"),
        show("Umbrella"),
        ServiceCall::new("weather", "get_forecasts")
            .target(ROOFTOP)
            .field("type", "hourly"),
        show("Weather entity weather.rooftop_station does not support the hourly forecast type."),
    ]);
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn in_dry_run_mode_the_answers_are_still_asked_for() {
    let run = Scenario::new()
        .todo_list(SHOPPING, [TodoItem::new("Milk"), TodoItem::new("Eggs")])
        .automation("shopping", shopping)
        .dry_run()
        .start()
        .await;
    // The question is sent; the display call is only logged.
    run.expect_calls([ServiceCall::new("todo", "get_items").target(SHOPPING)]);
    run.expect_dry_call(&show("Milk, Eggs"));
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_calendar_with_an_event_going_on_is_on() {
    let run = Scenario::new().state(BINS, on()).start().await;
    assert_eq!(run.state(BINS), "on");
    run.finish().await;
}
