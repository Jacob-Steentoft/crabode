//! What the fake home answers to the services that answer with data: the events of a calendar,
//! the items of a to-do list and the forecasts of a weather entity that the test gave it.

use std::collections::BTreeMap;

use crabode_runtime::Timestamp;
use crabode_runtime::answer::{CalendarEvent, DayOrTime, Forecast, ForecastKind, TodoItem};
use crabode_runtime::entity::EntityId;
use crabode_runtime::jiff::Span;
use crabode_runtime::jiff::civil::DateTime;
use crabode_runtime::testing::{CallReply, RecordedCall};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Default)]
pub(crate) struct Answers {
    pub(crate) calendars: BTreeMap<EntityId, Vec<CalendarEvent>>,
    pub(crate) lists: BTreeMap<EntityId, Vec<TodoItem>>,
    pub(crate) forecasts: BTreeMap<EntityId, BTreeMap<ForecastKind, Vec<Forecast>>>,
}

impl Answers {
    /// The answer to `call`, as Home Assistant gives it: `None` for a call that is not one of
    /// these services or names no entity the test gave an answer for.
    ///
    /// - `calendar.get_events`: the events that overlap the time asked for, from
    ///   `start_date_time` (now without one) to `end_date_time` or for `duration`; an all-day
    ///   event lasts from midnight to midnight in `time_zone`.
    /// - `todo.get_items`: the items, only those of the `status` asked for if one is.
    /// - `weather.get_forecasts`: the forecasts of the `type` asked for, refused as Home
    ///   Assistant refuses a type the entity was given none of.
    pub(crate) fn reply(
        &self,
        call: &RecordedCall,
        now: Timestamp,
        time_zone: &str,
    ) -> Option<CallReply> {
        let data = &call.service_data;
        match (call.domain.as_str(), call.service.as_str()) {
            ("calendar", "get_events") => {
                let (from, to) = match window(data, now, time_zone) {
                    Ok(window) => window,
                    Err(message) => return Some(CallReply::refused("invalid_format", message)),
                };
                answer(call, &self.calendars, "events", |events| {
                    let instant = |when: DayOrTime| match when {
                        DayOrTime::Time(at) => Some(at),
                        DayOrTime::Day(day) => day
                            .at(0, 0, 0, 0)
                            .in_tz(time_zone)
                            .ok()
                            .map(|zoned| zoned.timestamp()),
                    };
                    events
                        .iter()
                        .filter(|event| {
                            instant(event.start()).is_some_and(|start| start < to)
                                && instant(event.end()).is_some_and(|end| end > from)
                        })
                        .map(CalendarEvent::to_json)
                        .collect()
                })
            }
            ("todo", "get_items") => {
                let statuses: Vec<&str> = match data.get("status") {
                    Some(Value::String(status)) => vec![status.as_str()],
                    Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
                    _ => Vec::new(),
                };
                answer(call, &self.lists, "items", |items| {
                    items
                        .iter()
                        .filter(|item| {
                            statuses.is_empty()
                                || item
                                    .status()
                                    .is_some_and(|status| statuses.contains(&status.as_str()))
                        })
                        .map(TodoItem::to_json)
                        .collect()
                })
            }
            ("weather", "get_forecasts") => {
                let kind = data.get("type").and_then(Value::as_str).unwrap_or_default();
                for entity in call.entity_ids() {
                    let Some(kinds) = self.forecasts.get(&entity) else {
                        continue;
                    };
                    if !kinds.keys().any(|known| known.as_str() == kind) {
                        return Some(CallReply::refused(
                            "service_validation_error",
                            format!(
                                "Weather entity {entity} does not support the {kind} forecast type."
                            ),
                        ));
                    }
                }
                answer(call, &self.forecasts, "forecast", |kinds| {
                    kinds
                        .iter()
                        .filter(|(known, _)| known.as_str() == kind)
                        .flat_map(|(_, forecasts)| forecasts.iter().map(Forecast::to_json))
                        .collect()
                })
            }
            _ => None,
        }
    }
}

/// `{entity: {key: [...]}}` for each entity of the call that `given` has.
fn answer<T>(
    call: &RecordedCall,
    given: &BTreeMap<EntityId, T>,
    key: &str,
    list: impl Fn(&T) -> Vec<Value>,
) -> Option<CallReply> {
    let mut answer = Map::new();
    for entity in call.entity_ids() {
        if let Some(of_entity) = given.get(&entity) {
            let mut inner = Map::new();
            inner.insert(key.to_owned(), Value::Array(list(of_entity)));
            answer.insert(entity.as_str().to_owned(), Value::Object(inner));
        }
    }
    (!answer.is_empty()).then_some(CallReply::Response(Value::Object(answer)))
}

/// The time a `calendar.get_events` asks for.
fn window(data: &Value, now: Timestamp, time_zone: &str) -> Result<(Timestamp, Timestamp), String> {
    let instant = |key: &str| -> Result<Option<Timestamp>, String> {
        let Some(text) = data.get(key).and_then(Value::as_str) else {
            return Ok(None);
        };
        if let Ok(at) = text.parse::<Timestamp>() {
            return Ok(Some(at));
        }
        text.parse::<DateTime>()
            .ok()
            .and_then(|local| local.in_tz(time_zone).ok())
            .map(|zoned| Some(zoned.timestamp()))
            .ok_or_else(|| format!("invalid datetime for dictionary value @ data['{key}']"))
    };
    let from = instant("start_date_time")?.unwrap_or(now);
    let to = match (instant("end_date_time")?, data.get("duration")) {
        (Some(to), None) => to,
        (None, Some(duration)) => {
            let span = duration_span(duration)
                .ok_or("invalid time period for dictionary value @ data['duration']")?;
            from.checked_add(span)
                .map_err(|error| format!("invalid duration: {error}"))?
        }
        _ => return Err("must contain exactly one of end_date_time, duration".to_owned()),
    };
    Ok((from, to))
}

/// A duration as Home Assistant takes it: `HH:MM:SS`, or `{days, hours, minutes, seconds}`.
fn duration_span(duration: &Value) -> Option<Span> {
    let seconds = match duration {
        Value::String(text) => {
            let parts: Vec<i64> = text
                .split(':')
                .map(|part| part.parse().ok())
                .collect::<Option<_>>()?;
            match parts.as_slice() {
                [hours, minutes, seconds] => hours * 3600 + minutes * 60 + seconds,
                [hours, minutes] => hours * 3600 + minutes * 60,
                _ => return None,
            }
        }
        Value::Object(parts) => {
            let part =
                |key: &str, scale: i64| parts.get(key).and_then(Value::as_i64).unwrap_or(0) * scale;
            part("days", 86_400) + part("hours", 3600) + part("minutes", 60) + part("seconds", 1)
        }
        _ => return None,
    };
    Span::new().try_seconds(seconds).ok()
}
