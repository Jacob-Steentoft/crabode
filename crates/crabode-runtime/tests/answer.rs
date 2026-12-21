//! The typed answers of `calendar.get_events`, `todo.get_items` and `weather.get_forecasts`:
//! what is sent, what is read, and what cannot be read. Every entity and value is made up.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::float_cmp
)]

use crabode_runtime::answer::{
    CalendarEvent, DayOrTime, EventStatus, Forecast, ForecastKind, TodoItem, TodoStatus,
};
use crabode_runtime::call::{Caller, Mode, ServiceErrorKind};
use crabode_runtime::entity::{Calendar, Todo, Weather};
use crabode_runtime::testing::{CallReply, FakeHa};
use crabode_runtime::{Delivery, Timestamp};
use jiff::civil::date;
use serde_json::{Value, json};

const BINS: Calendar = Calendar::new("calendar.bin_collection");
const SHOPPING: Todo = Todo::new("todo.shopping");
const ROOFTOP: Weather = Weather::new("weather.rooftop_station");

fn at(text: &str) -> Timestamp {
    text.parse().expect("a point in time")
}

/// A caller whose every call is answered with `answer`.
async fn answering(mode: Mode, answer: Value) -> (FakeHa, Caller) {
    let fake = FakeHa::new();
    fake.on_call(move |_, _| CallReply::Response(answer.clone()));
    let caller = Caller::new(fake.connect().await.expect("connected"), mode);
    (fake, caller)
}

#[tokio::test]
async fn the_events_of_a_calendar_are_read_as_home_assistant_writes_them() {
    let answer = json!({"calendar.bin_collection": {"events": [
        {"start": "2026-12-28", "end": "2026-12-29", "summary": "Paper", "description": "Blue bin"},
        {"start": "2026-12-28T07:00:00+01:00", "end": "2026-12-28T07:30:00+01:00",
         "summary": "Bins out", "location": "Kerb", "status": "tentative"},
    ]}});
    let (fake, caller) = answering(Mode::Live, answer).await;
    let events = caller
        .calendar_events(BINS, at("2026-12-27T23:00:00Z"), at("2026-12-28T23:00:00Z"))
        .await
        .expect("events");

    let call = &fake.calls()[0];
    assert_eq!(
        (call.domain.as_str(), call.service.as_str()),
        ("calendar", "get_events")
    );
    assert!(call.return_response);
    assert_eq!(
        call.target,
        json!({"entity_id": ["calendar.bin_collection"]})
    );
    assert_eq!(
        call.service_data,
        json!({"start_date_time": "2026-12-27T23:00:00+00:00",
               "end_date_time": "2026-12-28T23:00:00+00:00"})
    );

    let [paper, out] = &events[..] else {
        panic!("two events: {events:?}")
    };
    assert_eq!(paper.summary(), "Paper");
    assert!(paper.is_all_day());
    assert_eq!(paper.start(), DayOrTime::Day(date(2026, 12, 28)));
    assert_eq!(paper.end(), DayOrTime::Day(date(2026, 12, 29)));
    assert_eq!(
        (paper.description(), paper.location(), paper.status()),
        (Some("Blue bin"), None, None)
    );
    assert!(!out.is_all_day());
    assert_eq!(out.start(), DayOrTime::Time(at("2026-12-28T06:00:00Z")));
    assert_eq!(out.location(), Some("Kerb"));
    assert_eq!(out.status(), Some(EventStatus::Tentative));
    assert_eq!(out.field::<String>("summary").as_deref(), Some("Bins out"));
}

#[tokio::test]
async fn the_items_of_a_to_do_list_are_read_whatever_their_status() {
    let answer = json!({"todo.shopping": {"items": [
        {"summary": "Milk", "uid": "a1", "status": "needs_action", "due": "2026-12-24",
         "description": "Oat"},
        {"summary": "Bread", "uid": "b2", "status": "completed",
         "completed": "2026-12-20T10:00:00+00:00", "due": "2026-12-20T09:00:00+01:00"},
    ]}});
    let (fake, caller) = answering(Mode::Live, answer).await;
    let items = caller.todo_items(SHOPPING).await.expect("items");
    let call = &fake.calls()[0];
    assert_eq!(
        (call.domain.as_str(), call.service.as_str()),
        ("todo", "get_items")
    );
    assert_eq!(call.service_data, Value::Null);

    let [milk, bread] = &items[..] else {
        panic!("two items: {items:?}")
    };
    assert_eq!((milk.summary(), milk.uid()), (Some("Milk"), Some("a1")));
    assert_eq!(milk.status(), Some(TodoStatus::NeedsAction));
    assert!(!milk.is_completed());
    assert_eq!(milk.due(), Some(DayOrTime::Day(date(2026, 12, 24))));
    assert_eq!((milk.description(), milk.completed()), (Some("Oat"), None));
    assert!(bread.is_completed());
    assert_eq!(bread.completed(), Some(at("2026-12-20T10:00:00Z")));
    assert_eq!(
        bread.due(),
        Some(DayOrTime::Time(at("2026-12-20T08:00:00Z")))
    );
}

#[tokio::test]
async fn forecasts_are_read_with_their_values_and_asked_for_by_kind() {
    let answer = json!({"weather.rooftop_station": {"forecast": [
        {"datetime": "2026-12-24T00:00:00+00:00", "condition": "snowy", "temperature": 1.5,
         "templow": -2.0, "precipitation": 3.2, "precipitation_probability": 70,
         "wind_bearing": "NW", "wind_speed": 12.5, "humidity": 90, "is_daytime": true},
    ]}});
    let (fake, caller) = answering(Mode::Live, answer).await;
    let forecasts = caller
        .forecasts(ROOFTOP, ForecastKind::TwiceDaily)
        .await
        .expect("forecasts");
    assert_eq!(fake.calls()[0].service_data, json!({"type": "twice_daily"}));
    let snow = &forecasts[0];
    assert_eq!(snow.at(), at("2026-12-24T00:00:00Z"));
    assert_eq!(snow.condition(), Some("snowy"));
    assert_eq!(
        (snow.temperature(), snow.low_temperature()),
        (Some(1.5), Some(-2.0))
    );
    assert_eq!(snow.precipitation(), Some(3.2));
    assert_eq!(snow.precipitation_probability(), Some(70.0));
    assert_eq!(
        (snow.wind_speed(), snow.humidity()),
        (Some(12.5), Some(90.0))
    );
    // A bearing written as text is not a number of degrees.
    assert_eq!(snow.wind_bearing(), None);
    assert_eq!(snow.field::<String>("wind_bearing").as_deref(), Some("NW"));
    assert_eq!(snow.is_daytime(), Some(true));
    assert_eq!((snow.pressure(), snow.uv_index()), (None, None));
    assert_eq!(ForecastKind::Daily.to_string(), "daily");
    assert_eq!(ForecastKind::Hourly.as_str(), "hourly");
}

#[tokio::test]
async fn they_only_read_so_they_are_asked_in_dry_run_mode_too() {
    let (fake, caller) = answering(Mode::DryRun, json!({"todo.shopping": {"items": []}})).await;
    assert_eq!(caller.todo_items(SHOPPING).await.expect("items"), []);
    assert_eq!(fake.calls().len(), 1);
}

#[tokio::test]
async fn an_answer_in_another_shape_is_an_error_that_names_what_is_wrong() {
    for (answer, reason) in [
        (json!({}), "it has no `calendar.bin_collection`"),
        (
            json!({"calendar.bin_collection": {}}),
            "it has no list `events`",
        ),
        (
            json!({"calendar.bin_collection": {"events": [1]}}),
            "`events` 0 is not an object",
        ),
        (
            json!({"calendar.bin_collection": {"events": [{"start": "2026-12-28", "end": "2026-12-29"}]}}),
            "event 0 has no summary",
        ),
        (
            json!({"calendar.bin_collection": {"events": [
                {"start": "2026-12-28T07:00:00", "end": "2026-12-29", "summary": "Paper"}]}}),
            "event 0 has no readable start",
        ),
    ] {
        let (_fake, caller) = answering(Mode::Live, answer).await;
        let error = caller
            .calendar_events(BINS, at("2026-12-27T23:00:00Z"), at("2026-12-28T23:00:00Z"))
            .await
            .expect_err("unreadable");
        let ServiceErrorKind::Unreadable(unreadable) = error.kind() else {
            panic!("{error}")
        };
        assert_eq!(unreadable.reason(), reason);
        assert_eq!(unreadable.service(), "calendar.get_events");
        assert_eq!(unreadable.entity(), BINS.id());
        // Home Assistant did carry it out: asking again is safe, it only reads.
        assert_eq!(error.delivery(), Delivery::Done);
        assert!(error.to_string().contains(reason), "{error}");
    }
    let (_fake, caller) = answering(
        Mode::Live,
        json!({"weather.rooftop_station": {"forecast": [{}]}}),
    )
    .await;
    let error = caller
        .forecasts(ROOFTOP, ForecastKind::Daily)
        .await
        .expect_err("unreadable");
    assert!(
        error
            .to_string()
            .contains("forecast 0 has no readable `datetime`"),
        "{error}"
    );
}

#[test]
fn what_a_test_builds_is_what_home_assistant_writes() {
    let event = CalendarEvent::new("Paper", date(2026, 12, 28), date(2026, 12, 29))
        .with_description("Blue bin")
        .with_location("Kerb")
        .with_status(&EventStatus::Confirmed);
    assert_eq!(
        event.to_json(),
        json!({"start": "2026-12-28", "end": "2026-12-29", "summary": "Paper",
               "description": "Blue bin", "location": "Kerb", "status": "confirmed"})
    );
    let timed = CalendarEvent::new(
        "Bins out",
        at("2026-12-28T06:00:00Z"),
        at("2026-12-28T06:30:00Z"),
    );
    assert_eq!(timed.to_json()["start"], "2026-12-28T06:00:00+00:00");
    let answer = json!({"calendar.bin_collection": {"events": [event.to_json(), timed.to_json()]}});
    assert_eq!(
        CalendarEvent::list_from(&answer, BINS).unwrap(),
        [event, timed]
    );

    let item = TodoItem::new("Bread")
        .with_uid("b2")
        .with_due(date(2026, 12, 20))
        .with_description("Rye")
        .completed_at(at("2026-12-20T10:00:00Z"));
    assert_eq!(
        item.to_json(),
        json!({"summary": "Bread", "uid": "b2", "status": "completed", "due": "2026-12-20",
               "description": "Rye", "completed": "2026-12-20T10:00:00+00:00"})
    );
    assert_eq!(
        TodoItem::new("Milk").status(),
        Some(TodoStatus::NeedsAction)
    );

    let forecast = Forecast::new(at("2026-12-24T00:00:00Z"))
        .with_condition("rainy")
        .with_temperature(6.0)
        .with_low_temperature(2.5)
        .with_precipitation(4.0)
        .with_field("wind_speed", 20.0);
    let answer = json!({"weather.rooftop_station": {"forecast": [forecast.to_json()]}});
    assert_eq!(Forecast::list_from(&answer, ROOFTOP).unwrap(), [forecast]);
    assert_eq!(TodoStatus::Other("waiting".into()).to_string(), "waiting");
}
