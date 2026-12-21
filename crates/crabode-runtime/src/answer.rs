//! Typed answers of the services that answer with data.
//!
//! They are the events of a calendar (`calendar.get_events`), the items of a to-do list
//! (`todo.get_items`) and the forecasts of a weather entity (`weather.get_forecasts`).
//!
//! [`Ha::calendar_events`](crate::Ha::calendar_events), [`Ha::todo_items`](crate::Ha::todo_items)
//! and [`Ha::forecasts`](crate::Ha::forecasts) ask and read in one step. They only read, so they
//! are sent in dry-run mode too, as [`Caller::query`] is. A program that calls a service itself
//! (a generated `get_events` with fields of its own) reads its answer with
//! [`CalendarEvent::list_from`], [`TodoItem::list_from`] and [`Forecast::list_from`].
//!
//! ```
//! use crabode::answer::{CalendarEvent, DayOrTime};
//! use crabode::entity::Calendar;
//! use crabode::jiff::civil::date;
//! use serde_json::json;
//!
//! const BINS: Calendar = Calendar::new("calendar.bin_collection");
//!
//! let answer = json!({"calendar.bin_collection": {"events": [
//!     {"start": "2026-12-28", "end": "2026-12-29", "summary": "Paper"},
//! ]}});
//! let events = CalendarEvent::list_from(&answer, BINS)?;
//! assert_eq!(events[0].summary(), "Paper");
//! assert_eq!(events[0].start(), DayOrTime::Day(date(2026, 12, 28)));
//! assert!(events[0].is_all_day());
//! # Ok::<(), crabode::answer::Unreadable>(())
//! ```
//!
//! Like a typed state, an answer keeps every field Home Assistant sent: `field` reads any of
//! them as any type.

use std::fmt;

use jiff::Timestamp;
use jiff::civil::Date;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::call::{Caller, ServiceError, ServiceErrorKind};
use crate::entity::{Calendar, EntityId, Todo, Weather};
use crate::ha::Ha;
use crate::service::ServiceCall;

/// A whole day or a point in time: when a calendar event starts and ends, when a to-do item is
/// due.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DayOrTime {
    /// A whole day (`2026-12-24`) in Home Assistant's time zone: an all-day event.
    Day(Date),
    /// A point in time (`2026-12-24T18:00:00+01:00`).
    Time(Timestamp),
}

impl DayOrTime {
    /// Reads `2026-12-24` as a day, and a date and time with an offset as a point in time.
    fn parse(text: &str) -> Option<Self> {
        if let Ok(day) = Date::strptime("%Y-%m-%d", text) {
            return Some(Self::Day(day));
        }
        text.parse().ok().map(Self::Time)
    }

    /// As Home Assistant writes it; a point in time in UTC.
    fn written(self) -> String {
        match self {
            Self::Day(day) => day.strftime("%Y-%m-%d").to_string(),
            Self::Time(at) => iso(at),
        }
    }
}

impl From<Date> for DayOrTime {
    fn from(day: Date) -> Self {
        Self::Day(day)
    }
}

impl From<Timestamp> for DayOrTime {
    fn from(at: Timestamp) -> Self {
        Self::Time(at)
    }
}

/// A point in time as Home Assistant's services take it: ISO 8601 in UTC, to the second.
fn iso(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

/// An answer that is not in the shape Home Assistant gives its service.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the answer of {service} for {entity} cannot be read: {reason}")]
pub struct Unreadable {
    service: &'static str,
    entity: EntityId,
    reason: String,
}

impl Unreadable {
    /// The service, such as `calendar.get_events`.
    #[must_use]
    pub fn service(&self) -> &'static str {
        self.service
    }

    /// The entity whose part of the answer could not be read.
    #[must_use]
    pub fn entity(&self) -> EntityId {
        self.entity
    }

    /// What is wrong with it.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

/// The list under `key` of the entity's part of an answer, each entry an object.
fn entries<'a>(
    answer: &'a Value,
    service: &'static str,
    entity: EntityId,
    key: &str,
) -> Result<Vec<&'a Map<String, Value>>, Unreadable> {
    let unreadable = |reason: String| Unreadable {
        service,
        entity,
        reason,
    };
    let list = answer
        .get(entity.as_str())
        .ok_or_else(|| unreadable(format!("it has no `{entity}`")))?
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| unreadable(format!("it has no list `{key}`")))?;
    list.iter()
        .enumerate()
        .map(|(index, entry)| {
            entry
                .as_object()
                .ok_or_else(|| unreadable(format!("`{key}` {index} is not an object")))
        })
        .collect()
}

/// A text field: `None` when it is absent, not text, or empty.
fn text<'a>(fields: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn number(fields: &Map<String, Value>, key: &str) -> Option<f64> {
    fields
        .get(key)
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
}

fn field<A: DeserializeOwned>(fields: &Map<String, Value>, key: &str) -> Option<A> {
    fields
        .get(key)
        .filter(|value| !value.is_null())
        .and_then(|value| A::deserialize(value).ok())
}

/// A status of an event or an item: the texts Home Assistant knows, and the others as they
/// are.
macro_rules! status {
    ($(#[$doc:meta])* $name:ident { $($variant:ident = $text:literal,)+ }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $(
                #[doc = concat!("`", $text, "`")]
                $variant,
            )+
            /// A status this crate does not know, as it was sent.
            Other(String),
        }

        impl $name {
            fn from_text(text: &str) -> Self {
                match text {
                    $( $text => Self::$variant, )+
                    other => Self::Other(other.to_owned()),
                }
            }

            /// The status as Home Assistant writes it.
            #[must_use]
            pub fn as_str(&self) -> &str {
                match self {
                    $( Self::$variant => $text, )+
                    Self::Other(text) => text,
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

status! {
    /// The status of a calendar event. A calendar does not list cancelled events.
    EventStatus {
        Confirmed = "confirmed",
        Tentative = "tentative",
    }
}

status! {
    /// The status of a to-do item.
    TodoStatus {
        NeedsAction = "needs_action",
        Completed = "completed",
    }
}

// ---------------------------------------------------------------------------------------
// Calendar
// ---------------------------------------------------------------------------------------

const GET_EVENTS: &str = "calendar.get_events";

/// An event of a calendar, from `calendar.get_events`.
#[derive(Debug, Clone, PartialEq)]
pub struct CalendarEvent {
    start: DayOrTime,
    end: DayOrTime,
    fields: Map<String, Value>,
}

impl CalendarEvent {
    /// An event, for a test: what a fake calendar answers with.
    #[must_use]
    pub fn new(
        summary: impl Into<String>,
        start: impl Into<DayOrTime>,
        end: impl Into<DayOrTime>,
    ) -> Self {
        let (start, end) = (start.into(), end.into());
        let mut fields = Map::new();
        fields.insert("start".to_owned(), json!(start.written()));
        fields.insert("end".to_owned(), json!(end.written()));
        fields.insert("summary".to_owned(), json!(summary.into()));
        Self { start, end, fields }
    }

    /// The same event with a description.
    #[must_use]
    pub fn with_description(self, description: impl Into<String>) -> Self {
        self.with_field("description", description.into())
    }

    /// The same event with a location.
    #[must_use]
    pub fn with_location(self, location: impl Into<String>) -> Self {
        self.with_field("location", location.into())
    }

    /// The same event with a status.
    #[must_use]
    pub fn with_status(self, status: &EventStatus) -> Self {
        self.with_field("status", status.as_str())
    }

    /// The same event with any other field.
    #[must_use]
    pub fn with_field(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.fields.insert(key.to_owned(), value.into());
        self
    }

    /// The events of `calendar` in an answer of `calendar.get_events`.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] if the answer has no events for `calendar`, or an event has no
    /// `summary` or no `start` or `end` that is a day or a point in time with an offset.
    pub fn list_from(answer: &Value, calendar: Calendar) -> Result<Vec<Self>, Unreadable> {
        let entity = calendar.id();
        entries(answer, GET_EVENTS, entity, "events")?
            .into_iter()
            .enumerate()
            .map(|(index, fields)| {
                let unreadable = |what: &str| Unreadable {
                    service: GET_EVENTS,
                    entity,
                    reason: format!("event {index} has no {what}"),
                };
                let when = |key: &str| {
                    fields
                        .get(key)
                        .and_then(Value::as_str)
                        .and_then(DayOrTime::parse)
                };
                if !fields.get("summary").is_some_and(Value::is_string) {
                    return Err(unreadable("summary"));
                }
                Ok(Self {
                    start: when("start").ok_or_else(|| unreadable("readable start"))?,
                    end: when("end").ok_or_else(|| unreadable("readable end"))?,
                    fields: fields.clone(),
                })
            })
            .collect()
    }

    /// An event with a `summary`, and a `start` and `end` that are each a day or a point in
    /// time with an offset.
    pub(crate) fn from_fields(fields: &Map<String, Value>) -> Option<Self> {
        let when = |key: &str| {
            fields
                .get(key)
                .and_then(Value::as_str)
                .and_then(DayOrTime::parse)
        };
        fields
            .get("summary")
            .is_some_and(Value::is_string)
            .then_some(())?;
        Some(Self {
            start: when("start")?,
            end: when("end")?,
            fields: fields.clone(),
        })
    }

    /// What the event is called.
    #[must_use]
    pub fn summary(&self) -> &str {
        self.fields
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// When it starts: a day for an all-day event.
    #[must_use]
    pub fn start(&self) -> DayOrTime {
        self.start
    }

    /// When it ends, not included: the day after the last day of an all-day event.
    #[must_use]
    pub fn end(&self) -> DayOrTime {
        self.end
    }

    /// Whether it lasts whole days.
    #[must_use]
    pub fn is_all_day(&self) -> bool {
        matches!(self.start, DayOrTime::Day(_))
    }

    /// Its description.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        text(&self.fields, "description")
    }

    /// Where it is.
    #[must_use]
    pub fn location(&self) -> Option<&str> {
        text(&self.fields, "location")
    }

    /// Whether it is confirmed or tentative. From Home Assistant 2026.10, and only from a
    /// calendar that reports it.
    #[must_use]
    pub fn status(&self) -> Option<EventStatus> {
        text(&self.fields, "status").map(EventStatus::from_text)
    }

    /// Reads any field as an `A`. `None` if it is absent, `null`, or not an `A`.
    #[must_use]
    pub fn field<A: DeserializeOwned>(&self, key: &str) -> Option<A> {
        field(&self.fields, key)
    }

    /// The event as Home Assistant writes it in the answer.
    #[must_use]
    pub fn to_json(&self) -> Value {
        Value::Object(self.fields.clone())
    }
}

// ---------------------------------------------------------------------------------------
// To-do list
// ---------------------------------------------------------------------------------------

const GET_ITEMS: &str = "todo.get_items";

/// An item of a to-do list, from `todo.get_items`.
#[derive(Debug, Clone, PartialEq)]
pub struct TodoItem {
    fields: Map<String, Value>,
}

impl TodoItem {
    /// An item that needs doing, for a test: what a fake to-do list answers with.
    #[must_use]
    pub fn new(summary: impl Into<String>) -> Self {
        let mut fields = Map::new();
        fields.insert("summary".to_owned(), json!(summary.into()));
        fields.insert("status".to_owned(), json!(TodoStatus::NeedsAction.as_str()));
        Self { fields }
    }

    /// The same item, done at `at`.
    #[must_use]
    pub fn completed_at(self, at: Timestamp) -> Self {
        self.with_field("status", TodoStatus::Completed.as_str())
            .with_field("completed", iso(at))
    }

    /// The same item with a due day or time.
    #[must_use]
    pub fn with_due(self, due: impl Into<DayOrTime>) -> Self {
        self.with_field("due", due.into().written())
    }

    /// The same item with a description.
    #[must_use]
    pub fn with_description(self, description: impl Into<String>) -> Self {
        self.with_field("description", description.into())
    }

    /// The same item with an id.
    #[must_use]
    pub fn with_uid(self, uid: impl Into<String>) -> Self {
        self.with_field("uid", uid.into())
    }

    /// The same item with any other field.
    #[must_use]
    pub fn with_field(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.fields.insert(key.to_owned(), value.into());
        self
    }

    /// The items of `list` in an answer of `todo.get_items`.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] if the answer has no items for `list`, or an item is not an object.
    pub fn list_from(answer: &Value, list: Todo) -> Result<Vec<Self>, Unreadable> {
        Ok(entries(answer, GET_ITEMS, list.id(), "items")?
            .into_iter()
            .map(|fields| Self {
                fields: fields.clone(),
            })
            .collect())
    }

    /// What the item says.
    #[must_use]
    pub fn summary(&self) -> Option<&str> {
        text(&self.fields, "summary")
    }

    /// Its id in the list.
    #[must_use]
    pub fn uid(&self) -> Option<&str> {
        text(&self.fields, "uid")
    }

    /// Whether it needs doing or is done.
    #[must_use]
    pub fn status(&self) -> Option<TodoStatus> {
        text(&self.fields, "status").map(TodoStatus::from_text)
    }

    /// Whether it is done.
    #[must_use]
    pub fn is_completed(&self) -> bool {
        self.status() == Some(TodoStatus::Completed)
    }

    /// When it is due. `None` without a due date, or with one that is not a day or a point
    /// in time with an offset.
    #[must_use]
    pub fn due(&self) -> Option<DayOrTime> {
        text(&self.fields, "due").and_then(DayOrTime::parse)
    }

    /// When it was done.
    #[must_use]
    pub fn completed(&self) -> Option<Timestamp> {
        text(&self.fields, "completed").and_then(|text| text.parse().ok())
    }

    /// Its description.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        text(&self.fields, "description")
    }

    /// Reads any field as an `A`. `None` if it is absent, `null`, or not an `A`.
    #[must_use]
    pub fn field<A: DeserializeOwned>(&self, key: &str) -> Option<A> {
        field(&self.fields, key)
    }

    /// The item as Home Assistant writes it in the answer.
    #[must_use]
    pub fn to_json(&self) -> Value {
        Value::Object(self.fields.clone())
    }
}

// ---------------------------------------------------------------------------------------
// Weather
// ---------------------------------------------------------------------------------------

const GET_FORECASTS: &str = "weather.get_forecasts";

/// Which forecast `weather.get_forecasts` gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ForecastKind {
    /// One forecast per day.
    Daily,
    /// One forecast per hour.
    Hourly,
    /// One forecast per day and one per night (`is_daytime`).
    TwiceDaily,
}

impl ForecastKind {
    /// The kind as the service takes it: `daily`, `hourly` or `twice_daily`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Hourly => "hourly",
            Self::TwiceDaily => "twice_daily",
        }
    }
}

impl fmt::Display for ForecastKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A forecast for one period, from `weather.get_forecasts`, in the units Home Assistant is set
/// to.
#[derive(Debug, Clone, PartialEq)]
pub struct Forecast {
    at: Timestamp,
    fields: Map<String, Value>,
}

impl Forecast {
    /// A forecast for the period from `at`, for a test: what a fake weather entity answers
    /// with.
    #[must_use]
    pub fn new(at: Timestamp) -> Self {
        let mut fields = Map::new();
        fields.insert("datetime".to_owned(), json!(iso(at)));
        Self { at, fields }
    }

    /// The same forecast with a condition, such as `rainy`.
    #[must_use]
    pub fn with_condition(self, condition: impl Into<String>) -> Self {
        self.with_field("condition", condition.into())
    }

    /// The same forecast with a temperature.
    #[must_use]
    pub fn with_temperature(self, temperature: f64) -> Self {
        self.with_field("temperature", temperature)
    }

    /// The same forecast with a lowest temperature (`templow`).
    #[must_use]
    pub fn with_low_temperature(self, temperature: f64) -> Self {
        self.with_field("templow", temperature)
    }

    /// The same forecast with an amount of precipitation.
    #[must_use]
    pub fn with_precipitation(self, amount: f64) -> Self {
        self.with_field("precipitation", amount)
    }

    /// The same forecast with any other field, such as `wind_speed`.
    #[must_use]
    pub fn with_field(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.fields.insert(key.to_owned(), value.into());
        self
    }

    /// The forecasts of `weather` in an answer of `weather.get_forecasts`.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] if the answer has no forecast for `weather`, or a forecast has no
    /// `datetime` with an offset.
    pub fn list_from(answer: &Value, weather: Weather) -> Result<Vec<Self>, Unreadable> {
        let entity = weather.id();
        entries(answer, GET_FORECASTS, entity, "forecast")?
            .into_iter()
            .enumerate()
            .map(|(index, fields)| {
                let at = fields
                    .get("datetime")
                    .and_then(Value::as_str)
                    .and_then(|text| text.parse().ok())
                    .ok_or_else(|| Unreadable {
                        service: GET_FORECASTS,
                        entity,
                        reason: format!("forecast {index} has no readable `datetime`"),
                    })?;
                Ok(Self {
                    at,
                    fields: fields.clone(),
                })
            })
            .collect()
    }

    /// When the period starts.
    #[must_use]
    pub fn at(&self) -> Timestamp {
        self.at
    }

    /// The condition, such as `rainy` or `sunny`.
    #[must_use]
    pub fn condition(&self) -> Option<&str> {
        text(&self.fields, "condition")
    }

    /// The temperature; the highest of a day.
    #[must_use]
    pub fn temperature(&self) -> Option<f64> {
        number(&self.fields, "temperature")
    }

    /// The lowest temperature (`templow`).
    #[must_use]
    pub fn low_temperature(&self) -> Option<f64> {
        number(&self.fields, "templow")
    }

    /// The temperature it feels like.
    #[must_use]
    pub fn apparent_temperature(&self) -> Option<f64> {
        number(&self.fields, "apparent_temperature")
    }

    /// The dew point.
    #[must_use]
    pub fn dew_point(&self) -> Option<f64> {
        number(&self.fields, "dew_point")
    }

    /// The relative humidity in percent.
    #[must_use]
    pub fn humidity(&self) -> Option<f64> {
        number(&self.fields, "humidity")
    }

    /// The amount of precipitation.
    #[must_use]
    pub fn precipitation(&self) -> Option<f64> {
        number(&self.fields, "precipitation")
    }

    /// The chance of precipitation in percent.
    #[must_use]
    pub fn precipitation_probability(&self) -> Option<f64> {
        number(&self.fields, "precipitation_probability")
    }

    /// The air pressure.
    #[must_use]
    pub fn pressure(&self) -> Option<f64> {
        number(&self.fields, "pressure")
    }

    /// The wind speed.
    #[must_use]
    pub fn wind_speed(&self) -> Option<f64> {
        number(&self.fields, "wind_speed")
    }

    /// The speed of the gusts.
    #[must_use]
    pub fn wind_gust_speed(&self) -> Option<f64> {
        number(&self.fields, "wind_gust_speed")
    }

    /// Where the wind comes from, in degrees. A bearing written as text (`NW`) is
    /// `field::<String>("wind_bearing")`.
    #[must_use]
    pub fn wind_bearing(&self) -> Option<f64> {
        number(&self.fields, "wind_bearing")
    }

    /// The cloud coverage in percent.
    #[must_use]
    pub fn cloud_coverage(&self) -> Option<f64> {
        number(&self.fields, "cloud_coverage")
    }

    /// The UV index.
    #[must_use]
    pub fn uv_index(&self) -> Option<f64> {
        number(&self.fields, "uv_index")
    }

    /// For a twice-daily forecast: whether the period is the day rather than the night.
    #[must_use]
    pub fn is_daytime(&self) -> Option<bool> {
        field(&self.fields, "is_daytime")
    }

    /// Reads any field as an `A`. `None` if it is absent, `null`, or not an `A`.
    #[must_use]
    pub fn field<A: DeserializeOwned>(&self, key: &str) -> Option<A> {
        field(&self.fields, key)
    }

    /// The forecast as Home Assistant writes it in the answer.
    #[must_use]
    pub fn to_json(&self) -> Value {
        Value::Object(self.fields.clone())
    }
}

// ---------------------------------------------------------------------------------------
// Asking
// ---------------------------------------------------------------------------------------

/// Asks with [`Caller::query`] and reads the answer with `read`.
fn ask<T, R>(
    caller: &Caller,
    call: ServiceCall,
    read: R,
) -> impl Future<Output = Result<T, ServiceError>> + Send + use<T, R>
where
    R: FnOnce(&Value) -> Result<T, Unreadable> + Send + 'static,
{
    let asked = caller.query(&call);
    async move {
        let answer = asked.await?;
        read(&answer).map_err(|unreadable| {
            ServiceError::new(&call, ServiceErrorKind::Unreadable(unreadable))
        })
    }
}

impl Caller {
    /// The events of `calendar` from `from` to `to`: those that overlap that time, as
    /// `calendar.get_events` gives them. Sent in dry-run mode too, as [`query`](Self::query)
    /// is.
    ///
    /// # Errors
    ///
    /// As [`query`](Self::query), and [`ServiceErrorKind::Unreadable`] for an answer that is
    /// not in the shape Home Assistant gives.
    ///
    /// # Panics
    ///
    /// If the future is polled outside a Tokio runtime.
    pub fn calendar_events(
        &self,
        calendar: Calendar,
        from: Timestamp,
        to: Timestamp,
    ) -> impl Future<Output = Result<Vec<CalendarEvent>, ServiceError>> + Send + use<> {
        let call = ServiceCall::new("calendar", "get_events")
            .target(calendar)
            .field("start_date_time", iso(from))
            .field("end_date_time", iso(to));
        ask(self, call, move |answer| {
            CalendarEvent::list_from(answer, calendar)
        })
    }

    /// The items of the to-do list `list`, done or not, as `todo.get_items` gives them. Sent
    /// in dry-run mode too, as [`query`](Self::query) is.
    ///
    /// # Errors
    ///
    /// As [`calendar_events`](Self::calendar_events).
    ///
    /// # Panics
    ///
    /// If the future is polled outside a Tokio runtime.
    pub fn todo_items(
        &self,
        list: Todo,
    ) -> impl Future<Output = Result<Vec<TodoItem>, ServiceError>> + Send + use<> {
        let call = ServiceCall::new("todo", "get_items").target(list);
        ask(self, call, move |answer| TodoItem::list_from(answer, list))
    }

    /// The forecasts of `weather` of one kind, as `weather.get_forecasts` gives them. Sent in
    /// dry-run mode too, as [`query`](Self::query) is.
    ///
    /// # Errors
    ///
    /// As [`calendar_events`](Self::calendar_events). Home Assistant refuses a kind the
    /// entity does not forecast (`service_validation_error`).
    ///
    /// # Panics
    ///
    /// If the future is polled outside a Tokio runtime.
    pub fn forecasts(
        &self,
        weather: Weather,
        kind: ForecastKind,
    ) -> impl Future<Output = Result<Vec<Forecast>, ServiceError>> + Send + use<> {
        let call = ServiceCall::new("weather", "get_forecasts")
            .target(weather)
            .field("type", kind.as_str());
        ask(self, call, move |answer| {
            Forecast::list_from(answer, weather)
        })
    }
}

impl Ha {
    /// The events of `calendar` from `from` to `to`. See [`Caller::calendar_events`].
    ///
    /// # Errors
    ///
    /// See [`Caller::calendar_events`].
    pub fn calendar_events(
        &self,
        calendar: Calendar,
        from: Timestamp,
        to: Timestamp,
    ) -> impl Future<Output = Result<Vec<CalendarEvent>, ServiceError>> + Send + use<> {
        self.caller().calendar_events(calendar, from, to)
    }

    /// The items of the to-do list `list`. See [`Caller::todo_items`].
    ///
    /// # Errors
    ///
    /// See [`Caller::todo_items`].
    pub fn todo_items(
        &self,
        list: Todo,
    ) -> impl Future<Output = Result<Vec<TodoItem>, ServiceError>> + Send + use<> {
        self.caller().todo_items(list)
    }

    /// The forecasts of `weather` of one kind. See [`Caller::forecasts`].
    ///
    /// # Errors
    ///
    /// See [`Caller::forecasts`].
    pub fn forecasts(
        &self,
        weather: Weather,
        kind: ForecastKind,
    ) -> impl Future<Output = Result<Vec<Forecast>, ServiceError>> + Send + use<> {
        self.caller().forecasts(weather, kind)
    }
}
