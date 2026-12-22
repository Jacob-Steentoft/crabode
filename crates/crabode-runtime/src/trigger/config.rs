//! The trigger configurations, one builder per platform of Home Assistant.

use std::marker::PhantomData;
use std::time::Duration;

use jiff::civil;
use serde::{Serialize, Serializer};
use serde_json::{Map, Value, json};

use crate::Timestamp;
use crate::entity::{
    AlarmControlPanel, Calendar, Climate, Cover, Entity, InputDatetime, LawnMower, Lock,
    MediaPlayer, Sensor, Timer, Vacuum, WaterHeater, Zone,
};
use crate::state::{
    AlarmControlPanelStatus, CoverStatus, HvacMode, LawnMowerActivity, LockStatus, MediaStatus,
    TimerStatus, VacuumStatus, WaterHeaterMode,
};

/// One trigger of any platform, for a list of triggers of different platforms:
/// `ha.triggers([Trigger::from(doorbell), Trigger::from(motion)])`.
///
/// [`Trigger::json`] takes a configuration written by hand, such as a device trigger.
#[derive(Debug, Clone, PartialEq)]
pub struct Trigger(Value);

impl Trigger {
    /// A trigger configuration as it is written in a Home Assistant automation.
    #[must_use]
    pub fn json(config: Value) -> Self {
        Self(config)
    }

    /// The configuration as JSON.
    #[must_use]
    pub fn as_json(&self) -> &Value {
        &self.0
    }
}

impl Serialize for Trigger {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// A state an `E` can have, for a [`StateTrigger`].
///
/// Text such as `"on"` fits any entity; the status of a domain that has one fits its handle:
/// `AlarmControlPanelStatus::Triggered` an alarm control panel, `HvacMode::Heat` a climate
/// entity.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a state of a `{E}`",
    label = "neither text nor the status type of a `{E}`",
    note = "text fits any entity, as Home Assistant writes the state: `\"on\"`, `\"21.5\"`"
)]
pub trait StateWord<E> {
    /// The state as Home Assistant writes it.
    fn into_word(self) -> String;
}

impl<E: Entity> StateWord<E> for &str {
    fn into_word(self) -> String {
        self.to_owned()
    }
}

impl<E: Entity> StateWord<E> for String {
    fn into_word(self) -> String {
        self
    }
}

macro_rules! status_words {
    ($($handle:ty => $status:ty,)+) => {
        $(
            impl StateWord<$handle> for $status {
                fn into_word(self) -> String {
                    self.as_str().to_owned()
                }
            }
        )+
    };
}

status_words! {
    AlarmControlPanel => AlarmControlPanelStatus,
    Climate => HvacMode,
    Cover => CoverStatus,
    LawnMower => LawnMowerActivity,
    Lock => LockStatus,
    MediaPlayer => MediaStatus,
    Timer => TimerStatus,
    Vacuum => VacuumStatus,
    WaterHeater => WaterHeaterMode,
}

/// A duration as Home Assistant reads `for` and `offset`, to the millisecond.
fn period(duration: Duration, sign: i64) -> Value {
    let seconds = i64::try_from(duration.as_secs()).unwrap_or(i64::MAX);
    let millis = i64::from(duration.subsec_millis());
    let mut fields = Map::new();
    fields.insert("seconds".to_owned(), json!(sign * seconds));
    if millis != 0 {
        fields.insert("milliseconds".to_owned(), json!(sign * millis));
    }
    Value::Object(fields)
}

fn list(items: Vec<Value>) -> Value {
    match <[Value; 1]>::try_from(items) {
        Ok([one]) => one,
        Err(items) => Value::Array(items),
    }
}

/// Appends `item` to the field `key`, which becomes a list once it has two items.
fn push(fields: &mut Map<String, Value>, key: &str, item: Value) {
    let items = match fields.remove(key) {
        Some(Value::Array(mut items)) => {
            items.push(item);
            items
        }
        Some(one) => vec![one, item],
        None => vec![item],
    };
    fields.insert(key.to_owned(), list(items));
}

fn words<E, W: StateWord<E>>(words: impl IntoIterator<Item = W>) -> Value {
    Value::Array(
        words
            .into_iter()
            .map(|word| Value::String(word.into_word()))
            .collect(),
    )
}

/// What every builder has: the `id` and `alias` of the trigger, the JSON, and the conversion
/// to [`Trigger`].
macro_rules! builder {
    ($name:ident $(<$entity:ident>)?) => {
        impl$(<$entity>)? $name$(<$entity>)? {
            /// The `id` of the trigger, which its firings carry ([`Firing::id`](super::Firing::id)).
            /// Without one, Home Assistant uses the trigger's position in the list.
            pub fn id(mut self, id: impl Into<String>) -> Self {
                self.fields.insert("id".to_owned(), Value::String(id.into()));
                self
            }

            /// A name for the trigger, which its firings carry as `alias`.
            pub fn alias(mut self, alias: impl Into<String>) -> Self {
                self.fields
                    .insert("alias".to_owned(), Value::String(alias.into()));
                self
            }

            /// The configuration as JSON, as Home Assistant reads it.
            #[must_use]
            pub fn to_json(&self) -> Value {
                Value::Object(self.fields.clone())
            }
        }

        impl$(<$entity>)? Serialize for $name$(<$entity>)? {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.fields.serialize(serializer)
            }
        }

        impl$(<$entity>)? From<$name$(<$entity>)?> for Trigger {
            fn from(trigger: $name$(<$entity>)?) -> Self {
                Self(Value::Object(trigger.fields))
            }
        }
    };
}

fn fields(platform: &str) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("trigger".to_owned(), Value::String(platform.to_owned()));
    fields
}

// ---- state ----

/// A `state` trigger: an entity's state changes, optionally to or from given states, and
/// optionally stays so for a while.
///
/// ```
/// use std::time::Duration;
/// use crabode_runtime::entity::{AlarmControlPanel, BinarySensor};
/// use crabode_runtime::state::AlarmControlPanelStatus;
/// use crabode_runtime::trigger::StateTrigger;
///
/// const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
/// const ALARM: AlarmControlPanel = AlarmControlPanel::new("alarm_control_panel.house");
///
/// let still = StateTrigger::of(PORCH_MOTION)
///     .to("off")
///     .for_at_least(Duration::from_mins(2));
/// let ringing = StateTrigger::of(ALARM).to(AlarmControlPanelStatus::Triggered);
/// # let _ = (still, ringing);
/// ```
///
/// Without `to`, `from` or [`state_changes_only`](Self::state_changes_only) it also fires when
/// only an attribute changes, as in Home Assistant.
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct StateTrigger<E> {
    fields: Map<String, Value>,
    entity: PhantomData<fn() -> E>,
}

builder!(StateTrigger<E>);

impl<E: Entity> StateTrigger<E> {
    /// A change of `entity`'s state.
    pub fn of(entity: E) -> Self {
        let mut fields = fields("state");
        fields.insert(
            "entity_id".to_owned(),
            Value::String(entity.id().as_str().to_owned()),
        );
        Self {
            fields,
            entity: PhantomData,
        }
    }

    /// Also a change of `entity`'s state. Each entity fires on its own.
    pub fn or(mut self, entity: E) -> Self {
        push(
            &mut self.fields,
            "entity_id",
            Value::String(entity.id().as_str().to_owned()),
        );
        self
    }

    fn set(mut self, key: &str, value: Value, instead_of: &str) -> Self {
        self.fields.remove(instead_of);
        self.fields.insert(key.to_owned(), value);
        self
    }

    /// Only a change to this state. Replaces [`not_to`](Self::not_to).
    pub fn to(self, state: impl StateWord<E>) -> Self {
        let state = Value::String(state.into_word());
        self.set("to", state, "not_to")
    }

    /// Only a change to one of these states.
    pub fn to_any<W: StateWord<E>>(self, states: impl IntoIterator<Item = W>) -> Self {
        self.set("to", words(states), "not_to")
    }

    /// Only a change to a state other than this one (`not_to`). Replaces [`to`](Self::to).
    pub fn not_to(self, state: impl StateWord<E>) -> Self {
        let state = Value::String(state.into_word());
        self.set("not_to", state, "to")
    }

    /// Only a change to a state that is none of these, such as
    /// `not_to_any(["unavailable", "unknown"])`.
    pub fn not_to_any<W: StateWord<E>>(self, states: impl IntoIterator<Item = W>) -> Self {
        self.set("not_to", words(states), "to")
    }

    /// Only a change from this state. Replaces [`not_from`](Self::not_from).
    pub fn from(self, state: impl StateWord<E>) -> Self {
        let state = Value::String(state.into_word());
        self.set("from", state, "not_from")
    }

    /// Only a change from one of these states.
    pub fn from_any<W: StateWord<E>>(self, states: impl IntoIterator<Item = W>) -> Self {
        self.set("from", words(states), "not_from")
    }

    /// Only a change from a state other than this one (`not_from`). Replaces
    /// [`from`](Self::from).
    pub fn not_from(self, state: impl StateWord<E>) -> Self {
        let state = Value::String(state.into_word());
        self.set("not_from", state, "from")
    }

    /// Only a change from a state that is none of these.
    pub fn not_from_any<W: StateWord<E>>(self, states: impl IntoIterator<Item = W>) -> Self {
        self.set("not_from", words(states), "from")
    }

    /// Only a change of the state itself, to any state: a change of an attribute alone does
    /// not fire (`to: null`). Replaces [`to`](Self::to) and [`not_to`](Self::not_to).
    pub fn state_changes_only(self) -> Self {
        self.set("to", Value::Null, "not_to")
    }

    /// Fires only once the new state has held for `duration`, to the millisecond.
    pub fn for_at_least(mut self, duration: Duration) -> Self {
        self.fields.insert("for".to_owned(), period(duration, 1));
        self
    }

    /// A change of one attribute instead of the state.
    pub fn attribute(self, attribute: impl Into<String>) -> AttributeTrigger<E> {
        let mut fields = self.fields;
        for key in ["to", "not_to", "from", "not_from"] {
            fields.remove(key);
        }
        fields.insert("attribute".to_owned(), Value::String(attribute.into()));
        AttributeTrigger {
            fields,
            entity: PhantomData,
        }
    }
}

/// A `state` trigger on one attribute, from [`StateTrigger::attribute`]: the attribute
/// changes, optionally to or from given values.
///
/// ```
/// use crabode_runtime::entity::Climate;
/// use crabode_runtime::trigger::StateTrigger;
///
/// const HALL: Climate = Climate::new("climate.hall");
///
/// let heating = StateTrigger::of(HALL).attribute("hvac_action").to("heating");
/// # let _ = heating;
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct AttributeTrigger<E> {
    fields: Map<String, Value>,
    entity: PhantomData<fn() -> E>,
}

builder!(AttributeTrigger<E>);

impl<E: Entity> AttributeTrigger<E> {
    /// Only a change to this value.
    pub fn to(mut self, value: impl Into<Value>) -> Self {
        self.fields.remove("not_to");
        self.fields.insert("to".to_owned(), value.into());
        self
    }

    /// Only a change from this value.
    pub fn from(mut self, value: impl Into<Value>) -> Self {
        self.fields.remove("not_from");
        self.fields.insert("from".to_owned(), value.into());
        self
    }

    /// Fires only once the new value has held for `duration`, to the millisecond.
    pub fn for_at_least(mut self, duration: Duration) -> Self {
        self.fields.insert("for".to_owned(), period(duration, 1));
        self
    }
}

// ---- numeric_state ----

/// A limit of a [`NumericStateTrigger`]: a number, or the state of another entity (an
/// `input_number`, a `number` or a `sensor`).
#[derive(Debug, Clone, PartialEq)]
pub struct Limit(Value);

impl Limit {
    /// The state of `entity`, read when the trigger is checked.
    #[must_use]
    pub fn entity(entity: impl Entity) -> Self {
        Self(Value::String(entity.id().as_str().to_owned()))
    }
}

impl From<f64> for Limit {
    fn from(limit: f64) -> Self {
        Self(json!(limit))
    }
}

impl From<i32> for Limit {
    fn from(limit: i32) -> Self {
        Self(json!(limit))
    }
}

/// A `numeric_state` trigger: an entity's state, or one of its attributes, crosses into a
/// range. It fires when the number enters the range, not again while it stays in it.
///
/// ```
/// use std::time::Duration;
/// use crabode_runtime::entity::{InputNumber, Sensor};
/// use crabode_runtime::trigger::{Limit, NumericStateTrigger};
///
/// const ATTIC: Sensor<f64> = Sensor::new("sensor.attic_temperature");
/// const SET_POINT: InputNumber = InputNumber::new("input_number.attic_limit");
///
/// let hot = NumericStateTrigger::above(ATTIC, 28.0).for_at_least(Duration::from_mins(10));
/// let past_the_set_point = NumericStateTrigger::above(ATTIC, Limit::entity(SET_POINT));
/// let comfortable = NumericStateTrigger::between(ATTIC, 18, 24);
/// # let _ = (hot, past_the_set_point, comfortable);
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct NumericStateTrigger<E> {
    fields: Map<String, Value>,
    entity: PhantomData<fn() -> E>,
}

builder!(NumericStateTrigger<E>);

impl<E: Entity> NumericStateTrigger<E> {
    fn new(entity: &E) -> Self {
        let mut fields = fields("numeric_state");
        fields.insert(
            "entity_id".to_owned(),
            Value::String(entity.id().as_str().to_owned()),
        );
        Self {
            fields,
            entity: PhantomData,
        }
    }

    /// `entity` rises above `limit`.
    pub fn above(entity: E, limit: impl Into<Limit>) -> Self {
        Self::new(&entity).and_above(limit)
    }

    /// `entity` falls below `limit`.
    pub fn below(entity: E, limit: impl Into<Limit>) -> Self {
        Self::new(&entity).and_below(limit)
    }

    /// `entity` comes between `low` and `high` (both excluded).
    pub fn between(entity: E, low: impl Into<Limit>, high: impl Into<Limit>) -> Self {
        Self::new(&entity).and_above(low).and_below(high)
    }

    /// Also above `limit`.
    pub fn and_above(mut self, limit: impl Into<Limit>) -> Self {
        self.fields.insert("above".to_owned(), limit.into().0);
        self
    }

    /// Also below `limit`.
    pub fn and_below(mut self, limit: impl Into<Limit>) -> Self {
        self.fields.insert("below".to_owned(), limit.into().0);
        self
    }

    /// Also `entity`. Each entity fires on its own.
    pub fn or(mut self, entity: E) -> Self {
        push(
            &mut self.fields,
            "entity_id",
            Value::String(entity.id().as_str().to_owned()),
        );
        self
    }

    /// The number is this attribute instead of the state.
    pub fn attribute(mut self, attribute: impl Into<String>) -> Self {
        self.fields
            .insert("attribute".to_owned(), Value::String(attribute.into()));
        self
    }

    /// The number is what this template makes of the state (`state` in the template).
    pub fn value_template(mut self, template: impl Into<String>) -> Self {
        self.fields
            .insert("value_template".to_owned(), Value::String(template.into()));
        self
    }

    /// Fires only once the number has stayed in the range for `duration`, to the millisecond.
    pub fn for_at_least(mut self, duration: Duration) -> Self {
        self.fields.insert("for".to_owned(), period(duration, 1));
        self
    }
}

// ---- time ----

/// A moment of a [`TimeTrigger`]: a time of day, or the time an `input_datetime` or a
/// timestamp sensor shows, with an offset.
#[derive(Debug, Clone, PartialEq)]
pub struct At(AtKind);

#[derive(Debug, Clone, PartialEq)]
enum AtKind {
    Time(String),
    Entity {
        entity_id: String,
        offset: Option<Value>,
    },
}

impl At {
    fn entity(entity: &impl Entity) -> Self {
        Self(AtKind::Entity {
            entity_id: entity.id().as_str().to_owned(),
            offset: None,
        })
    }

    /// `offset` after the entity's time, to the millisecond. A time of day has no offset and
    /// stays as it is.
    #[must_use]
    pub fn offset_after(self, offset: Duration) -> Self {
        self.offset(period(offset, 1))
    }

    /// `offset` before the entity's time, to the millisecond. A time of day has no offset and
    /// stays as it is.
    #[must_use]
    pub fn offset_before(self, offset: Duration) -> Self {
        self.offset(period(offset, -1))
    }

    fn offset(self, offset: Value) -> Self {
        match self.0 {
            AtKind::Entity { entity_id, .. } => Self(AtKind::Entity {
                entity_id,
                offset: Some(offset),
            }),
            time @ AtKind::Time(_) => Self(time),
        }
    }

    fn json(self) -> Value {
        match self.0 {
            AtKind::Time(time) => Value::String(time),
            AtKind::Entity {
                entity_id,
                offset: None,
            } => Value::String(entity_id),
            AtKind::Entity {
                entity_id,
                offset: Some(offset),
            } => json!({"entity_id": entity_id, "offset": offset}),
        }
    }
}

impl From<civil::Time> for At {
    fn from(time: civil::Time) -> Self {
        Self(AtKind::Time(time.strftime("%H:%M:%S").to_string()))
    }
}

impl From<InputDatetime> for At {
    fn from(entity: InputDatetime) -> Self {
        Self::entity(&entity)
    }
}

impl From<Sensor<Timestamp>> for At {
    fn from(entity: Sensor<Timestamp>) -> Self {
        Self::entity(&entity)
    }
}

/// A `time` trigger: a time of day, or the time an entity shows, optionally on some
/// weekdays only. In Home Assistant's time zone, to the second.
///
/// ```
/// use std::time::Duration;
/// use crabode_runtime::entity::{InputDatetime, Sensor};
/// use crabode_runtime::jiff::civil::{Weekday, time};
/// use crabode_runtime::trigger::{At, TimeTrigger};
/// use crabode_runtime::Timestamp;
///
/// const WAKE_UP: InputDatetime = InputDatetime::new("input_datetime.wake_up");
/// const WASHER_DONE: Sensor<Timestamp> = Sensor::new("sensor.washer_finish");
///
/// let weekday_mornings = TimeTrigger::at(time(6, 30, 0, 0))
///     .on_weekdays([Weekday::Monday, Weekday::Tuesday, Weekday::Wednesday]);
/// let alarm = TimeTrigger::at(WAKE_UP);
/// let nearly_done = TimeTrigger::at(At::from(WASHER_DONE).offset_before(Duration::from_mins(5)));
/// # let _ = (weekday_mornings, alarm, nearly_done);
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct TimeTrigger {
    fields: Map<String, Value>,
}

builder!(TimeTrigger);

impl TimeTrigger {
    /// At this moment every day.
    pub fn at(at: impl Into<At>) -> Self {
        let mut fields = fields("time");
        fields.insert("at".to_owned(), at.into().json());
        Self { fields }
    }

    /// Also at this moment.
    pub fn or_at(mut self, at: impl Into<At>) -> Self {
        push(&mut self.fields, "at", at.into().json());
        self
    }

    /// Only on these days of the week.
    pub fn on_weekdays(mut self, days: impl IntoIterator<Item = civil::Weekday>) -> Self {
        let days = days
            .into_iter()
            .map(|day| {
                Value::String(
                    match day {
                        civil::Weekday::Monday => "mon",
                        civil::Weekday::Tuesday => "tue",
                        civil::Weekday::Wednesday => "wed",
                        civil::Weekday::Thursday => "thu",
                        civil::Weekday::Friday => "fri",
                        civil::Weekday::Saturday => "sat",
                        civil::Weekday::Sunday => "sun",
                    }
                    .to_owned(),
                )
            })
            .collect();
        self.fields.insert("weekday".to_owned(), Value::Array(days));
        self
    }
}

// ---- time_pattern ----

/// One field of a [`TimePatternTrigger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimePattern {
    /// This value (`5`).
    At(u8),
    /// Every value divisible by this (`/5`).
    Every(u8),
    /// Any value (`*`).
    Any,
}

impl TimePattern {
    fn json(self) -> Value {
        match self {
            Self::At(value) => json!(value),
            Self::Every(value) => Value::String(format!("/{value}")),
            Self::Any => Value::String("*".to_owned()),
        }
    }
}

/// A `time_pattern` trigger: when the clock's hours, minutes and seconds match, in Home
/// Assistant's time zone.
///
/// As in Home Assistant, a field that is not given is `*` if a larger one is not given either,
/// and `0` otherwise: [`minutes`](Self::minutes)`(TimePattern::Every(15))` alone fires at second
/// 0 of every quarter hour. Home Assistant refuses a pattern without any field.
///
/// ```
/// use crabode_runtime::trigger::{TimePattern, TimePatternTrigger};
///
/// let every_quarter_hour = TimePatternTrigger::new().minutes(TimePattern::Every(15));
/// let at_the_hour_at_night = TimePatternTrigger::new().hours(TimePattern::At(2)).minutes(TimePattern::At(0));
/// # let _ = (every_quarter_hour, at_the_hour_at_night);
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct TimePatternTrigger {
    fields: Map<String, Value>,
}

builder!(TimePatternTrigger);

impl Default for TimePatternTrigger {
    fn default() -> Self {
        Self::new()
    }
}

impl TimePatternTrigger {
    /// A pattern without fields yet.
    pub fn new() -> Self {
        Self {
            fields: fields("time_pattern"),
        }
    }

    /// The hours to match, 0 to 23.
    pub fn hours(mut self, hours: TimePattern) -> Self {
        self.fields.insert("hours".to_owned(), hours.json());
        self
    }

    /// The minutes to match, 0 to 59.
    pub fn minutes(mut self, minutes: TimePattern) -> Self {
        self.fields.insert("minutes".to_owned(), minutes.json());
        self
    }

    /// The seconds to match, 0 to 59.
    pub fn seconds(mut self, seconds: TimePattern) -> Self {
        self.fields.insert("seconds".to_owned(), seconds.json());
        self
    }
}

// ---- event ----

/// An `event` trigger: an event of a type is fired on Home Assistant's bus, optionally with
/// some data.
///
/// ```
/// use crabode_runtime::trigger::EventTrigger;
///
/// let front_door = EventTrigger::of("doorbell_pressed").data("button", "front");
/// # let _ = front_door;
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct EventTrigger {
    fields: Map<String, Value>,
}

builder!(EventTrigger);

impl EventTrigger {
    /// An event of this type.
    pub fn of(event_type: impl Into<String>) -> Self {
        let mut fields = fields("event");
        fields.insert("event_type".to_owned(), Value::String(event_type.into()));
        Self { fields }
    }

    /// Also an event of this type.
    pub fn or(mut self, event_type: impl Into<String>) -> Self {
        push(
            &mut self.fields,
            "event_type",
            Value::String(event_type.into()),
        );
        self
    }

    /// Only an event whose data has this value at `key`. The data may hold more.
    pub fn data(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        insert_into(&mut self.fields, "event_data", key.into(), value.into());
        self
    }

    /// Only an event fired by this user (the `user_id` of its context).
    pub fn by_user(mut self, user_id: impl Into<String>) -> Self {
        insert_into(
            &mut self.fields,
            "context",
            "user_id".to_owned(),
            Value::String(user_id.into()),
        );
        self
    }
}

fn insert_into(fields: &mut Map<String, Value>, object: &str, key: String, value: Value) {
    if let Value::Object(inner) = fields
        .entry(object.to_owned())
        .or_insert_with(|| Value::Object(Map::new()))
    {
        inner.insert(key, value);
    }
}

// ---- homeassistant ----

/// A `homeassistant` trigger: Home Assistant starts or shuts down.
///
/// A program subscribes once Home Assistant is running, so a start never fires for it.
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct HomeAssistantTrigger {
    fields: Map<String, Value>,
}

builder!(HomeAssistantTrigger);

impl HomeAssistantTrigger {
    fn event(event: &str) -> Self {
        let mut fields = fields("homeassistant");
        fields.insert("event".to_owned(), Value::String(event.to_owned()));
        Self { fields }
    }

    /// Home Assistant starts.
    pub fn start() -> Self {
        Self::event("start")
    }

    /// Home Assistant shuts down.
    pub fn shutdown() -> Self {
        Self::event("shutdown")
    }
}

// ---- sun ----

/// A `sun` trigger: sunrise or sunset at Home Assistant's location, optionally with an
/// offset.
///
/// ```
/// use std::time::Duration;
/// use crabode_runtime::trigger::SunTrigger;
///
/// let dusk = SunTrigger::sunset().offset_before(Duration::from_mins(30));
/// # let _ = dusk;
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct SunTrigger {
    fields: Map<String, Value>,
}

builder!(SunTrigger);

impl SunTrigger {
    fn event(event: &str) -> Self {
        let mut fields = fields("sun");
        fields.insert("event".to_owned(), Value::String(event.to_owned()));
        Self { fields }
    }

    /// At sunrise.
    pub fn sunrise() -> Self {
        Self::event("sunrise")
    }

    /// At sunset.
    pub fn sunset() -> Self {
        Self::event("sunset")
    }

    /// `offset` before the event, to the millisecond. Replaces an offset given before.
    pub fn offset_before(mut self, offset: Duration) -> Self {
        self.fields.insert("offset".to_owned(), period(offset, -1));
        self
    }

    /// `offset` after the event, to the millisecond. Replaces an offset given before.
    pub fn offset_after(mut self, offset: Duration) -> Self {
        self.fields.insert("offset".to_owned(), period(offset, 1));
        self
    }
}

// ---- zone ----

/// A `zone` trigger: a person or a device tracker enters or leaves a zone. Home Assistant
/// reads the entity's `latitude` and `longitude`.
///
/// ```
/// use crabode_runtime::entity::{Person, Zone};
/// use crabode_runtime::trigger::ZoneTrigger;
///
/// const ALEX: Person = Person::new("person.alex");
/// const HOME: Zone = Zone::new("zone.home");
///
/// let home_again = ZoneTrigger::enter(ALEX, HOME);
/// # let _ = home_again;
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct ZoneTrigger<E> {
    fields: Map<String, Value>,
    entity: PhantomData<fn() -> E>,
}

builder!(ZoneTrigger<E>);

impl<E: Entity> ZoneTrigger<E> {
    fn new(entity: &E, zone: Zone, event: &str) -> Self {
        let mut fields = fields("zone");
        fields.insert(
            "entity_id".to_owned(),
            Value::String(entity.id().as_str().to_owned()),
        );
        fields.insert(
            "zone".to_owned(),
            Value::String(zone.id().as_str().to_owned()),
        );
        fields.insert("event".to_owned(), Value::String(event.to_owned()));
        Self {
            fields,
            entity: PhantomData,
        }
    }

    /// `entity` enters `zone`.
    pub fn enter(entity: E, zone: Zone) -> Self {
        Self::new(&entity, zone, "enter")
    }

    /// `entity` leaves `zone`.
    pub fn leave(entity: E, zone: Zone) -> Self {
        Self::new(&entity, zone, "leave")
    }

    /// Also `entity`. Each entity fires on its own.
    pub fn or(mut self, entity: E) -> Self {
        push(
            &mut self.fields,
            "entity_id",
            Value::String(entity.id().as_str().to_owned()),
        );
        self
    }
}

// ---- template ----

/// A `template` trigger: a template becomes true, optionally and stays so for a while.
///
/// ```
/// use crabode_runtime::trigger::TemplateTrigger;
///
/// let warmer_outside =
///     TemplateTrigger::new("{{ states('sensor.outside') | float(0) > states('sensor.hall') | float(0) }}");
/// # let _ = warmer_outside;
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct TemplateTrigger {
    fields: Map<String, Value>,
}

builder!(TemplateTrigger);

impl TemplateTrigger {
    /// Fires when `template` renders to true after it rendered to false.
    pub fn new(template: impl Into<String>) -> Self {
        let mut fields = fields("template");
        fields.insert("value_template".to_owned(), Value::String(template.into()));
        Self { fields }
    }

    /// Fires only once the template has stayed true for `duration`, to the millisecond.
    pub fn for_at_least(mut self, duration: Duration) -> Self {
        self.fields.insert("for".to_owned(), period(duration, 1));
        self
    }
}

// ---- webhook ----

/// An HTTP method a [`WebhookTrigger`] accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookMethod {
    /// `GET`.
    Get,
    /// `HEAD`.
    Head,
    /// `POST`.
    Post,
    /// `PUT`.
    Put,
}

impl WebhookMethod {
    fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
            Self::Put => "PUT",
        }
    }
}

/// A `webhook` trigger: a request to `/api/webhook/<webhook_id>` on Home Assistant. Home
/// Assistant needs its `webhook` integration (in `default_config`).
///
/// By default it takes `POST` and `PUT`, from the local network only.
///
/// ```
/// use crabode_runtime::trigger::{WebhookMethod, WebhookTrigger};
///
/// let from_the_garden_gate = WebhookTrigger::new("garden-gate-7c1e")
///     .methods([WebhookMethod::Post])
///     .local_only(true);
/// # let _ = from_the_garden_gate;
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct WebhookTrigger {
    fields: Map<String, Value>,
}

builder!(WebhookTrigger);

impl WebhookTrigger {
    /// Requests to this webhook. Anyone who knows the id can fire it: make it hard to guess.
    pub fn new(webhook_id: impl Into<String>) -> Self {
        let mut fields = fields("webhook");
        fields.insert("webhook_id".to_owned(), Value::String(webhook_id.into()));
        Self { fields }
    }

    /// The methods it accepts.
    pub fn methods(mut self, methods: impl IntoIterator<Item = WebhookMethod>) -> Self {
        let methods = methods
            .into_iter()
            .map(|method| Value::String(method.as_str().to_owned()))
            .collect();
        self.fields
            .insert("allowed_methods".to_owned(), Value::Array(methods));
        self
    }

    /// Whether only requests from the local network are taken.
    pub fn local_only(mut self, local_only: bool) -> Self {
        self.fields
            .insert("local_only".to_owned(), Value::Bool(local_only));
        self
    }
}

// ---- mqtt ----

/// An `mqtt` trigger: a message arrives on a topic, through Home Assistant's MQTT
/// integration.
///
/// ```
/// use crabode_runtime::trigger::MqttTrigger;
///
/// let pressed = MqttTrigger::topic("zigbee2mqtt/hall_button/action").payload("single");
/// # let _ = pressed;
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct MqttTrigger {
    fields: Map<String, Value>,
}

builder!(MqttTrigger);

impl MqttTrigger {
    /// A message on `topic`, which may have the wildcards `+` and `#`.
    pub fn topic(topic: impl Into<String>) -> Self {
        let mut fields = fields("mqtt");
        fields.insert("topic".to_owned(), Value::String(topic.into()));
        Self { fields }
    }

    /// Only a message with this payload (after [`value_template`](Self::value_template), if
    /// there is one).
    pub fn payload(mut self, payload: impl Into<String>) -> Self {
        self.fields
            .insert("payload".to_owned(), Value::String(payload.into()));
        self
    }

    /// A template that the payload goes through before it is compared (`value` and
    /// `value_json` in the template).
    pub fn value_template(mut self, template: impl Into<String>) -> Self {
        self.fields
            .insert("value_template".to_owned(), Value::String(template.into()));
        self
    }

    /// The quality of service of the subscription: 0, 1 or 2. Home Assistant's default is 0.
    pub fn qos(mut self, qos: u8) -> Self {
        self.fields.insert("qos".to_owned(), json!(qos));
        self
    }
}

// ---- tag ----

/// A `tag` trigger: an NFC tag or a QR code is scanned.
///
/// ```
/// use crabode_runtime::trigger::TagTrigger;
///
/// let front_door_tag = TagTrigger::of("8a3d01c2-front");
/// # let _ = front_door_tag;
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct TagTrigger {
    fields: Map<String, Value>,
}

builder!(TagTrigger);

impl TagTrigger {
    /// This tag is scanned.
    pub fn of(tag_id: impl Into<String>) -> Self {
        let mut fields = fields("tag");
        fields.insert("tag_id".to_owned(), Value::String(tag_id.into()));
        Self { fields }
    }

    /// Also this tag.
    pub fn or(mut self, tag_id: impl Into<String>) -> Self {
        push(&mut self.fields, "tag_id", Value::String(tag_id.into()));
        self
    }

    /// Only a scan by this device (its device id). Again for each device it may come from.
    pub fn scanned_by(mut self, device_id: impl Into<String>) -> Self {
        push(
            &mut self.fields,
            "device_id",
            Value::String(device_id.into()),
        );
        self
    }
}

// ---- calendar ----

/// A `calendar` trigger: an event of a calendar starts or ends, optionally with an offset.
///
/// ```
/// use std::time::Duration;
/// use crabode_runtime::entity::Calendar;
/// use crabode_runtime::trigger::CalendarTrigger;
///
/// const BINS: Calendar = Calendar::new("calendar.bins");
///
/// let evening_before = CalendarTrigger::start(BINS).offset_before(Duration::from_hours(5));
/// # let _ = evening_before;
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct CalendarTrigger {
    fields: Map<String, Value>,
}

builder!(CalendarTrigger);

impl CalendarTrigger {
    fn new(calendar: Calendar, event: &str) -> Self {
        let mut fields = fields("calendar");
        fields.insert(
            "entity_id".to_owned(),
            Value::String(calendar.id().as_str().to_owned()),
        );
        fields.insert("event".to_owned(), Value::String(event.to_owned()));
        Self { fields }
    }

    /// An event of `calendar` starts.
    pub fn start(calendar: Calendar) -> Self {
        Self::new(calendar, "start")
    }

    /// An event of `calendar` ends.
    pub fn end(calendar: Calendar) -> Self {
        Self::new(calendar, "end")
    }

    /// `offset` before the start or end, to the millisecond. Replaces an offset given before.
    pub fn offset_before(mut self, offset: Duration) -> Self {
        self.fields.insert("offset".to_owned(), period(offset, -1));
        self
    }

    /// `offset` after the start or end, to the millisecond. Replaces an offset given before.
    pub fn offset_after(mut self, offset: Duration) -> Self {
        self.fields.insert("offset".to_owned(), period(offset, 1));
        self
    }
}

// ---- conversation ----

/// A `conversation` trigger: someone says or types a sentence to Assist. Home Assistant needs
/// its `conversation` integration (in `default_config`).
///
/// A sentence is in Home Assistant's template syntax: `[optional words]`, `(one|or|other)`
/// and `{slot}` for a wildcard whose words the firing carries.
///
/// ```
/// use crabode_runtime::trigger::ConversationTrigger;
///
/// let movie_night = ConversationTrigger::new("[it's] movie (night|time)").or("start the {film}");
/// # let _ = movie_night;
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct ConversationTrigger {
    fields: Map<String, Value>,
}

builder!(ConversationTrigger);

impl ConversationTrigger {
    /// This sentence.
    pub fn new(sentence: impl Into<String>) -> Self {
        let mut fields = fields("conversation");
        fields.insert("command".to_owned(), Value::String(sentence.into()));
        Self { fields }
    }

    /// Also this sentence.
    pub fn or(mut self, sentence: impl Into<String>) -> Self {
        push(&mut self.fields, "command", Value::String(sentence.into()));
        self
    }
}

// ---- persistent_notification ----

/// What happened to a notification, for a [`NotificationTrigger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotificationUpdate {
    /// It was created.
    Added,
    /// It was dismissed.
    Removed,
    /// It was created again with the same id.
    Updated,
    /// It was there when the trigger was set up.
    Current,
}

impl NotificationUpdate {
    fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Removed => "removed",
            Self::Updated => "updated",
            Self::Current => "current",
        }
    }
}

/// A `persistent_notification` trigger: a notification in Home Assistant's sidebar is
/// created, changed or dismissed.
///
/// ```
/// use crabode_runtime::trigger::{NotificationTrigger, NotificationUpdate};
///
/// let any_new = NotificationTrigger::any().updates([NotificationUpdate::Added]);
/// let login_failed = NotificationTrigger::of("http-login");
/// # let _ = (any_new, login_failed);
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct NotificationTrigger {
    fields: Map<String, Value>,
}

builder!(NotificationTrigger);

impl NotificationTrigger {
    /// Every notification.
    pub fn any() -> Self {
        Self {
            fields: fields("persistent_notification"),
        }
    }

    /// The notification with this id.
    pub fn of(notification_id: impl Into<String>) -> Self {
        let mut trigger = Self::any();
        trigger.fields.insert(
            "notification_id".to_owned(),
            Value::String(notification_id.into()),
        );
        trigger
    }

    /// Only these kinds of update. Without this, every kind.
    pub fn updates(mut self, updates: impl IntoIterator<Item = NotificationUpdate>) -> Self {
        let updates = updates
            .into_iter()
            .map(|update| Value::String(update.as_str().to_owned()))
            .collect();
        self.fields
            .insert("update_type".to_owned(), Value::Array(updates));
        self
    }
}
