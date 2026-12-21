//! The trigger platforms the fake plays by itself, as Core 2026.12.3 does
//! (`homeassistant/triggers/state.py`, `numeric_state.py`, `event.py`, `time.py`,
//! `time_pattern.py`, `tag/trigger.py`, `webhook/trigger.py`, `mqtt/trigger.py`).
//!
//! Each subscription is armed when it is made: its configuration is read into rules, and the
//! fake checks them against every change of state, every event, every webhook and MQTT message
//! a test sends, and the clock. A platform it does not play fires only when a test says so.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use jiff::civil::{self, Weekday};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Map, Value, json};

use super::{State, context_object, event_message, full_state};
use crate::entity::EntityId;
use crate::state::{Context, RawState};

/// The rules of one trigger of a subscription, with what it needs to remember.
pub(super) struct Armed {
    /// `id`, `idx` and `alias`, which every firing carries.
    data: Map<String, Value>,
    rule: Rule,
}

enum Rule {
    State(StateRule),
    Numeric(NumericRule),
    Event(EventRule),
    Tag(TagRule),
    Time(TimeRule),
    Pattern(PatternRule),
    Webhook(WebhookRule),
    Mqtt(MqttRule),
    ByHand,
}

/// A firing that waits for its `for`.
struct Pending {
    due: Timestamp,
    trigger: Value,
    context: Context,
    /// The value that has to hold; `None` for a numeric range, which is checked again.
    holds: Option<Value>,
    /// The state trigger has `from` and no `to`: the value must stay away from `from`'s.
    away_from: Option<Value>,
}

enum Match {
    All,
    Any(Vec<Value>),
    NoneOf(Vec<Value>),
}

impl Match {
    fn read(config: &Value, key: &str, not_key: &str) -> Self {
        let values = |value: &Value| match value {
            Value::Array(values) => values.clone(),
            one => vec![one.clone()],
        };
        match (config.get(key), config.get(not_key)) {
            (Some(value), _) if !value.is_null() => Self::Any(values(value)),
            (_, Some(value)) if !value.is_null() => Self::NoneOf(values(value)),
            _ => Self::All,
        }
    }

    fn matches(&self, value: &Value) -> bool {
        match self {
            Self::All => true,
            Self::Any(values) => values.iter().any(|wanted| same(wanted, value)),
            Self::NoneOf(values) => !values.iter().any(|unwanted| same(unwanted, value)),
        }
    }
}

struct StateRule {
    entities: Vec<String>,
    attribute: Option<String>,
    from: Match,
    to: Match,
    from_given: bool,
    to_given: bool,
    match_all: bool,
    held_for: Option<Duration>,
    pending: BTreeMap<String, Pending>,
}

struct NumericRule {
    entities: Vec<String>,
    above: Option<Value>,
    below: Option<Value>,
    attribute: Option<String>,
    held_for: Option<Duration>,
    armed: BTreeSet<String>,
    pending: BTreeMap<String, Pending>,
}

struct EventRule {
    types: Vec<String>,
    data: Option<Map<String, Value>>,
    context: Option<Map<String, Value>>,
}

struct TagRule {
    tags: Vec<String>,
    devices: Option<Vec<String>>,
}

enum At {
    Time(civil::Time),
    Entity {
        entity: String,
        offset: SignedDuration,
    },
}

struct TimeRule {
    at: Vec<At>,
    weekdays: Option<Vec<Weekday>>,
    /// When each `at` fires next, by its position.
    next: BTreeMap<usize, Timestamp>,
}

#[derive(Clone, Copy)]
enum Field {
    Any,
    At(u8),
    Every(u8),
}

impl Field {
    fn read(value: Option<&Value>) -> Option<Self> {
        match value? {
            Value::Number(number) => number
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .map(Self::At),
            Value::String(text) if text == "*" => Some(Self::Any),
            Value::String(text) => match text.strip_prefix('/') {
                Some(every) => every.parse().ok().map(Self::Every),
                None => text.parse().ok().map(Self::At),
            },
            _ => None,
        }
    }

    fn matches(self, value: i8) -> bool {
        let Ok(value) = u8::try_from(value) else {
            return false;
        };
        match self {
            Self::Any => true,
            Self::At(at) => value == at,
            Self::Every(every) => every != 0 && value % every == 0,
        }
    }
}

struct PatternRule {
    hours: Field,
    minutes: Field,
    seconds: Field,
    next: Option<Timestamp>,
}

struct WebhookRule {
    webhook_id: String,
    methods: Vec<String>,
}

struct MqttRule {
    topic: String,
    payload: Option<String>,
    /// A `value_template` the fake cannot render: the payload is never what is wanted.
    templated: bool,
    qos: u64,
}

/// Python's `==` for the values of a configuration and a state: numbers by value.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        _ => a == b,
    }
}

fn texts(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(one)) => vec![one.clone()],
        Some(Value::Array(many)) => many
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// A duration as Core's `cv.time_period` reads one: seconds, `HH:MM:SS`, or a dictionary.
fn period(value: &Value) -> Option<SignedDuration> {
    match value {
        Value::Number(seconds) => SignedDuration::try_from_secs_f64(seconds.as_f64()?).ok(),
        Value::String(text) => {
            let (negative, text) = match text.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, text.strip_prefix('+').unwrap_or(text)),
            };
            let parts: Vec<f64> = text
                .split(':')
                .map(|part| part.parse::<f64>().ok())
                .collect::<Option<_>>()?;
            let seconds = match parts.as_slice() {
                [hours, minutes] => hours * 3600.0 + minutes * 60.0,
                [hours, minutes, seconds] => hours * 3600.0 + minutes * 60.0 + seconds,
                _ => return None,
            };
            let duration = SignedDuration::try_from_secs_f64(seconds).ok()?;
            Some(if negative { -duration } else { duration })
        }
        Value::Object(fields) => {
            let unit = |key: &str, seconds: f64| {
                fields.get(key).and_then(Value::as_f64).unwrap_or(0.0) * seconds
            };
            let seconds = unit("days", 86_400.0)
                + unit("hours", 3600.0)
                + unit("minutes", 60.0)
                + unit("seconds", 1.0)
                + unit("milliseconds", 0.001);
            SignedDuration::try_from_secs_f64(seconds).ok()
        }
        _ => None,
    }
}

fn held_for(config: &Value) -> Option<Duration> {
    let held = period(config.get("for")?)?;
    Duration::try_from(held).ok().filter(|held| !held.is_zero())
}

/// A duration as the WebSocket API writes one in a firing.
fn timedelta(duration: Duration) -> Value {
    json!({"__type": "<class 'datetime.timedelta'>", "total_seconds": duration.as_secs_f64()})
}

fn weekday(text: &str) -> Option<Weekday> {
    Some(match text {
        "mon" => Weekday::Monday,
        "tue" => Weekday::Tuesday,
        "wed" => Weekday::Wednesday,
        "thu" => Weekday::Thursday,
        "fri" => Weekday::Friday,
        "sat" => Weekday::Saturday,
        "sun" => Weekday::Sunday,
        _ => return None,
    })
}

/// Whether an MQTT topic matches a subscription's filter, with `+` and `#`.
fn topic_matches(filter: &str, topic: &str) -> bool {
    let mut levels = topic.split('/');
    for part in filter.split('/') {
        if part == "#" {
            return true;
        }
        match levels.next() {
            Some(level) if part == "+" || part == level => {}
            _ => return false,
        }
    }
    levels.next().is_none()
}

/// Whether `actual` has everything of `wanted`, as an event trigger's `event_data` checks:
/// nested objects key by key, anything else equal.
fn has_all(actual: &Value, wanted: &Map<String, Value>) -> bool {
    wanted.iter().all(|(key, wanted)| {
        let Some(actual) = actual.get(key) else {
            return false;
        };
        match wanted {
            Value::Object(inner) => has_all(actual, inner),
            wanted => same(wanted, actual),
        }
    })
}

/// A local time as Python's `isoformat` writes it: microseconds when there are any, and the
/// offset.
fn local_iso(time: Timestamp, zone: &TimeZone) -> String {
    let zoned = time.to_zoned_datetime(zone.clone());
    let seconds = zoned.strftime("%Y-%m-%dT%H:%M:%S");
    let offset = zoned.strftime("%:z");
    match zoned.subsec_nanosecond() / 1000 {
        0 => format!("{seconds}{offset}"),
        micros => format!("{seconds}.{micros:06}{offset}"),
    }
}

/// The first moment after `after` whose local time of day is `time`.
fn next_time_of_day(after: Timestamp, zone: &TimeZone, time: civil::Time) -> Option<Timestamp> {
    let mut date = zone.to_datetime(after).date();
    for _ in 0..3 {
        let candidate = zone.to_timestamp(date.to_datetime(time)).ok()?;
        if candidate > after {
            return Some(candidate);
        }
        date = date.tomorrow().ok()?;
    }
    None
}

impl Armed {
    /// Reads one trigger of a subscription, at position `index`.
    pub(super) fn arm(state: &State, index: usize, config: &Value) -> Self {
        let mut data = Map::new();
        let id = config
            .get("id")
            .and_then(Value::as_str)
            .map_or_else(|| index.to_string(), str::to_owned);
        data.insert("id".to_owned(), Value::String(id));
        data.insert("idx".to_owned(), Value::String(index.to_string()));
        data.insert(
            "alias".to_owned(),
            config.get("alias").cloned().unwrap_or(Value::Null),
        );
        let platform = config
            .get("trigger")
            .or_else(|| config.get("platform"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let rule = match platform {
            "state" => Rule::State(StateRule {
                entities: texts(config.get("entity_id")),
                attribute: config
                    .get("attribute")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                from: Match::read(config, "from", "not_from"),
                to: Match::read(config, "to", "not_to"),
                from_given: config.get("from").is_some_and(|from| !from.is_null()),
                to_given: config.get("to").is_some_and(|to| !to.is_null()),
                match_all: ["from", "not_from", "to", "not_to"]
                    .iter()
                    .all(|key| config.get(key).is_none()),
                held_for: held_for(config),
                pending: BTreeMap::new(),
            }),
            "numeric_state" if config.get("value_template").is_none() => {
                let mut rule = NumericRule {
                    entities: texts(config.get("entity_id")),
                    above: config.get("above").cloned(),
                    below: config.get("below").cloned(),
                    attribute: config
                        .get("attribute")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    held_for: held_for(config),
                    armed: BTreeSet::new(),
                    pending: BTreeMap::new(),
                };
                for entity in rule.entities.clone() {
                    let current = state.shown_by_str(&entity);
                    if state.in_range(&rule, current.as_ref()) == Some(false) {
                        rule.armed.insert(entity);
                    }
                }
                Rule::Numeric(rule)
            }
            "event" => Rule::Event(EventRule {
                types: texts(config.get("event_type")),
                data: config.get("event_data").and_then(Value::as_object).cloned(),
                context: config.get("context").and_then(Value::as_object).cloned(),
            }),
            "tag" => Rule::Tag(TagRule {
                tags: texts(config.get("tag_id")),
                devices: config.get("device_id").map(|devices| texts(Some(devices))),
            }),
            "time" => {
                let items = match config.get("at") {
                    Some(Value::Array(items)) => items.clone(),
                    Some(one) => vec![one.clone()],
                    None => Vec::new(),
                };
                let at = items
                    .iter()
                    .filter_map(|item| match item {
                        Value::String(text) if text.contains('.') => Some(At::Entity {
                            entity: text.clone(),
                            offset: SignedDuration::ZERO,
                        }),
                        Value::String(text) => civil::Time::strptime("%H:%M:%S", text)
                            .or_else(|_| civil::Time::strptime("%H:%M", text))
                            .ok()
                            .map(At::Time),
                        Value::Object(fields) => Some(At::Entity {
                            entity: fields.get("entity_id")?.as_str()?.to_owned(),
                            offset: fields.get("offset").and_then(period).unwrap_or_default(),
                        }),
                        _ => None,
                    })
                    .collect();
                let weekdays = config.get("weekday").map(|days| {
                    texts(Some(days))
                        .iter()
                        .filter_map(|day| weekday(day))
                        .collect()
                });
                let mut rule = TimeRule {
                    at,
                    weekdays,
                    next: BTreeMap::new(),
                };
                state.schedule_time(&mut rule);
                Rule::Time(rule)
            }
            "time_pattern" => {
                let hours = Field::read(config.get("hours"));
                let mut minutes = Field::read(config.get("minutes"));
                let mut seconds = Field::read(config.get("seconds"));
                if minutes.is_none() && hours.is_some() {
                    minutes = Some(Field::At(0));
                }
                if seconds.is_none() && minutes.is_some() {
                    seconds = Some(Field::At(0));
                }
                let mut rule = PatternRule {
                    hours: hours.unwrap_or(Field::Any),
                    minutes: minutes.unwrap_or(Field::Any),
                    seconds: seconds.unwrap_or(Field::Any),
                    next: None,
                };
                rule.next = state.next_pattern(&rule, state.clock.now());
                Rule::Pattern(rule)
            }
            "webhook" => {
                let mut methods: Vec<String> = texts(config.get("allowed_methods"))
                    .iter()
                    .map(|method| method.to_uppercase())
                    .collect();
                if methods.is_empty() {
                    methods = vec!["POST".to_owned(), "PUT".to_owned()];
                }
                Rule::Webhook(WebhookRule {
                    webhook_id: config
                        .get("webhook_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    methods,
                })
            }
            "mqtt" => Rule::Mqtt(MqttRule {
                topic: config
                    .get("topic")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                payload: config
                    .get("payload")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                templated: config.get("value_template").is_some(),
                qos: config.get("qos").and_then(Value::as_u64).unwrap_or(0),
            }),
            _ => Rule::ByHand,
        };
        Self { data, rule }
    }

    fn trigger(&self, fields: Value) -> Value {
        let mut trigger = self.data.clone();
        if let Value::Object(fields) = fields {
            trigger.extend(fields);
        }
        Value::Object(trigger)
    }

    /// The earliest moment this trigger waits for.
    fn due(&self) -> Option<Timestamp> {
        match &self.rule {
            Rule::State(rule) => rule.pending.values().map(|pending| pending.due).min(),
            Rule::Numeric(rule) => rule.pending.values().map(|pending| pending.due).min(),
            Rule::Time(rule) => rule.next.values().copied().min(),
            Rule::Pattern(rule) => rule.next,
            _ => None,
        }
    }
}

/// Where a firing goes: the connection, the subscription, and what to send.
type Firings = Vec<(u64, u64, Value, Option<Context>)>;

impl State {
    fn shown_by_str(&self, entity: &str) -> Option<RawState> {
        self.entities
            .iter()
            .find(|(id, _)| id.as_str() == entity)
            .map(|(_, entry)| entry.shown.clone())
    }

    fn zone(&self) -> TimeZone {
        TimeZone::get(&self.time_zone).unwrap_or(TimeZone::UTC)
    }

    /// Arms every trigger of a new subscription.
    pub(super) fn arm_triggers(&self, config: &Value) -> Vec<Armed> {
        match config {
            Value::Array(items) => items
                .iter()
                .enumerate()
                .map(|(index, item)| Armed::arm(self, index, item))
                .collect(),
            one => vec![Armed::arm(self, 0, one)],
        }
    }

    fn send_firings(&mut self, firings: Firings) {
        for (connection, subscription, trigger, context) in firings {
            let event = crate::trigger::event(&trigger, context.as_ref());
            self.send(connection, event_message(subscription, &event));
        }
    }

    /// Every armed trigger, with where its firings go.
    fn each_armed(&mut self, mut visit: impl FnMut(u64, u64, &mut Armed)) {
        for (connection, entry) in &mut self.connections {
            for (subscription, armed) in &mut entry.armed_triggers {
                for trigger in armed {
                    visit(*connection, *subscription, trigger);
                }
            }
        }
    }

    // ---- states ----

    /// Whether a numeric trigger's range holds for this state: `None` where Core raises a
    /// condition error (no entity, a value that is not a number, an unknown limit entity).
    fn in_range(&self, rule: &NumericRule, state: Option<&RawState>) -> Option<bool> {
        let state = state?;
        if let Some(attribute) = &rule.attribute
            && !state.attributes.contains_key(attribute)
        {
            return Some(false);
        }
        let value = match &rule.attribute {
            Some(attribute) => state
                .attributes
                .get(attribute)
                .cloned()
                .unwrap_or(Value::Null),
            None => Value::String(state.state.clone()),
        };
        if value.is_null() || value == "unavailable" || value == "unknown" {
            return Some(false);
        }
        let number = match &value {
            Value::Number(number) => number.as_f64()?,
            Value::String(text) => text.trim().parse::<f64>().ok()?,
            Value::Bool(flag) => f64::from(u8::from(*flag)),
            _ => return None,
        };
        let limit = |limit: &Value| -> Option<Option<f64>> {
            match limit {
                Value::String(entity) => {
                    let state = self.shown_by_str(entity)?;
                    if state.state == "unavailable" || state.state == "unknown" {
                        return Some(None);
                    }
                    state.state.trim().parse::<f64>().ok().map(Some)
                }
                other => other.as_f64().map(Some),
            }
        };
        if let Some(below) = &rule.below {
            match limit(below)? {
                None => return Some(false),
                Some(below) if number >= below => return Some(false),
                Some(_) => {}
            }
        }
        if let Some(above) = &rule.above {
            match limit(above)? {
                None => return Some(false),
                Some(above) if number <= above => return Some(false),
                Some(_) => {}
            }
        }
        Some(true)
    }

    /// Plays the triggers that watch states, after `entity` changed from `old` to `new`.
    pub(super) fn tell_triggers_of_change(
        &mut self,
        entity: EntityId,
        old: Option<&RawState>,
        new: Option<&RawState>,
    ) {
        let now = self.clock.now();
        let id = entity.as_str();
        let value = |state: Option<&RawState>, attribute: &Option<String>| match (state, attribute)
        {
            (None, _) => Value::Null,
            (Some(state), None) => Value::String(state.state.clone()),
            (Some(state), Some(attribute)) => state
                .attributes
                .get(attribute)
                .cloned()
                .unwrap_or(Value::Null),
        };
        let full =
            |state: Option<&RawState>| state.map_or(Value::Null, |state| full_state(entity, state));
        let context = new.or(old).map(|state| state.context.clone());
        let mut ranges: Vec<(u64, u64, usize, Option<bool>)> = Vec::new();
        {
            // The numeric ranges are read before anything is changed.
            let mut position = 0;
            for (connection, entry) in &self.connections {
                for (subscription, armed) in &entry.armed_triggers {
                    for trigger in armed {
                        if let Rule::Numeric(rule) = &trigger.rule
                            && rule.entities.iter().any(|watched| watched == id)
                        {
                            ranges.push((
                                *connection,
                                *subscription,
                                position,
                                self.in_range(rule, new),
                            ));
                        }
                        position += 1;
                    }
                }
            }
        }
        let mut firings: Firings = Vec::new();
        let mut reschedule = false;
        let mut position = 0;
        self.each_armed(|connection, subscription, trigger| {
            let here = position;
            position += 1;
            let data = trigger.data.clone();
            let with = |fields: Value| {
                let mut out = data.clone();
                if let Value::Object(fields) = fields {
                    out.extend(fields);
                }
                Value::Object(out)
            };
            match &mut trigger.rule {
                Rule::State(rule) if rule.entities.iter().any(|watched| watched == id) => {
                    if let Some(pending) = rule.pending.get(id) {
                        let current = value(new, &rule.attribute);
                        let still = new.is_some()
                            && match (&pending.away_from, &pending.holds) {
                                (Some(away), _) => !same(&current, away),
                                (None, Some(holds)) => same(&current, holds),
                                (None, None) => true,
                            };
                        if !still {
                            rule.pending.remove(id);
                        }
                    }
                    let (old_value, new_value) =
                        (value(old, &rule.attribute), value(new, &rule.attribute));
                    if rule.attribute.is_some() && same(&old_value, &new_value) {
                        return;
                    }
                    if !rule.from.matches(&old_value)
                        || !rule.to.matches(&new_value)
                        || (!rule.match_all && same(&old_value, &new_value))
                    {
                        return;
                    }
                    let fields = |held: Value| {
                        json!({
                            "platform": "state",
                            "entity_id": id,
                            "from_state": full(old),
                            "to_state": full(new),
                            "for": held,
                            "attribute": rule.attribute,
                            "description": format!("state of {id}"),
                        })
                    };
                    match rule.held_for {
                        None => firings.push((
                            connection,
                            subscription,
                            with(fields(Value::Null)),
                            context.clone(),
                        )),
                        Some(held) => {
                            let away_from =
                                (rule.from_given && !rule.to_given).then(|| old_value.clone());
                            rule.pending.insert(
                                id.to_owned(),
                                Pending {
                                    due: now + held,
                                    trigger: with(fields(timedelta(held))),
                                    context: context.clone().unwrap_or_default(),
                                    holds: Some(new_value),
                                    away_from,
                                },
                            );
                            reschedule = true;
                        }
                    }
                }
                Rule::Numeric(rule) if rule.entities.iter().any(|watched| watched == id) => {
                    let Some(&(_, _, _, matching)) = ranges
                        .iter()
                        .find(|(c, s, p, _)| *c == connection && *s == subscription && *p == here)
                    else {
                        return;
                    };
                    if matching != Some(true) {
                        rule.pending.remove(id);
                    }
                    let Some(new) = new else {
                        return;
                    };
                    match matching {
                        Some(false) => {
                            rule.armed.insert(id.to_owned());
                        }
                        Some(true) if rule.armed.remove(id) => {
                            let fields = |held: Value| {
                                json!({
                                    "platform": "numeric_state",
                                    "entity_id": id,
                                    "below": rule.below,
                                    "above": rule.above,
                                    "from_state": full(old),
                                    "to_state": full_state(entity, new),
                                    "for": held,
                                    "description": format!("numeric state of {id}"),
                                })
                            };
                            match rule.held_for {
                                None => firings.push((
                                    connection,
                                    subscription,
                                    with(fields(Value::Null)),
                                    Some(new.context.clone()),
                                )),
                                Some(held) => {
                                    rule.pending.insert(
                                        id.to_owned(),
                                        Pending {
                                            due: now + held,
                                            trigger: with(fields(timedelta(held))),
                                            context: new.context.clone(),
                                            holds: None,
                                            away_from: None,
                                        },
                                    );
                                    reschedule = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Rule::Time(rule)
                    if rule
                        .at
                        .iter()
                        .any(|at| matches!(at, At::Entity { entity, .. } if entity == id)) =>
                {
                    reschedule = true;
                }
                _ => {}
            }
        });
        self.send_firings(firings);
        if reschedule {
            self.reschedule_times();
        }
    }

    // ---- events ----

    /// Plays the triggers that watch events, for an event as a subscriber gets it.
    pub(super) fn tell_triggers_of_event(&mut self, event: &Value, context: &Context) {
        let event_type = event
            .get("event_type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let data = event.get("data").cloned().unwrap_or(Value::Null);
        let context_json = context_object(context);
        let mut firings: Firings = Vec::new();
        self.each_armed(|connection, subscription, trigger| {
            let fields = match &trigger.rule {
                Rule::Event(rule) => {
                    if !rule.types.iter().any(|wanted| wanted == event_type) {
                        return;
                    }
                    if rule
                        .data
                        .as_ref()
                        .is_some_and(|wanted| !has_all(&data, wanted))
                    {
                        return;
                    }
                    if let Some(wanted) = &rule.context {
                        let fits = wanted.iter().all(|(key, wanted)| {
                            let actual = context_json.get(key).unwrap_or(&Value::Null);
                            match wanted {
                                Value::Array(any) => any.iter().any(|one| same(one, actual)),
                                one => same(one, actual),
                            }
                        });
                        if !fits {
                            return;
                        }
                    }
                    json!({"platform": "event", "event": event,
                           "description": format!("event '{event_type}'")})
                }
                Rule::Tag(rule) => {
                    let tag = data.get("tag_id").and_then(Value::as_str);
                    let device = data.get("device_id").and_then(Value::as_str);
                    if event_type != "tag_scanned"
                        || !tag.is_some_and(|tag| rule.tags.iter().any(|wanted| wanted == tag))
                        || rule.devices.as_ref().is_some_and(|devices| {
                            !device
                                .is_some_and(|device| devices.iter().any(|wanted| wanted == device))
                        })
                    {
                        return;
                    }
                    json!({"platform": "tag", "event": event, "description": "Tag scanned"})
                }
                _ => return,
            };
            firings.push((
                connection,
                subscription,
                trigger.trigger(fields),
                Some(context.clone()),
            ));
        });
        self.send_firings(firings);
    }

    // ---- webhooks and MQTT ----

    /// Plays a request with a JSON body to a webhook. Returns how many triggers fired.
    pub(super) fn receive_webhook(
        &mut self,
        webhook_id: &str,
        method: &str,
        body: &Value,
    ) -> usize {
        let mut firings: Firings = Vec::new();
        self.each_armed(|connection, subscription, trigger| {
            if let Rule::Webhook(rule) = &trigger.rule
                && rule.webhook_id == webhook_id
                && rule.methods.iter().any(|allowed| allowed == method)
            {
                let fields = json!({
                    "platform": "webhook",
                    "webhook_id": webhook_id,
                    "json": body,
                    "query": {"__type": "<class 'multidict._multidict.MultiDictProxy'>",
                              "repr": "<MultiDictProxy()>"},
                    "description": "webhook",
                });
                firings.push((connection, subscription, trigger.trigger(fields), None));
            }
        });
        let count = firings.len();
        self.send_firings(firings);
        count
    }

    /// Plays a message on Home Assistant's MQTT broker. Returns how many triggers fired.
    pub(super) fn receive_mqtt(&mut self, topic: &str, payload: &str) -> usize {
        let mut firings: Firings = Vec::new();
        self.each_armed(|connection, subscription, trigger| {
            if let Rule::Mqtt(rule) = &trigger.rule
                && topic_matches(&rule.topic, topic)
                && match &rule.payload {
                    None => true,
                    Some(wanted) => !rule.templated && wanted == payload,
                }
            {
                let mut fields = json!({
                    "platform": "mqtt",
                    "topic": topic,
                    "payload": payload,
                    "qos": rule.qos,
                    "description": format!("mqtt topic {topic}"),
                });
                if let Ok(parsed) = serde_json::from_str::<Value>(payload) {
                    fields["payload_json"] = parsed;
                }
                firings.push((connection, subscription, trigger.trigger(fields), None));
            }
        });
        let count = firings.len();
        self.send_firings(firings);
        count
    }

    // ---- the clock ----

    /// When the time of an entity's `at` is, after `now`: an `input_datetime` or a timestamp
    /// sensor, as `time.py` reads them.
    fn entity_time(
        &self,
        entity: &str,
        offset: SignedDuration,
        now: Timestamp,
    ) -> Option<Timestamp> {
        let state = self.shown_by_str(entity)?;
        let zone = self.zone();
        if entity.starts_with("input_datetime.") {
            let attribute = |key: &str| state.attributes.get(key).and_then(Value::as_i64);
            let flag = |key: &str| {
                state
                    .attributes
                    .get(key)
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            };
            let (hour, minute, second) = if flag("has_time") {
                (
                    attribute("hour")?,
                    attribute("minute")?,
                    attribute("second")?,
                )
            } else {
                (0, 0, 0)
            };
            let time = civil::Time::new(
                i8::try_from(hour).ok()?,
                i8::try_from(minute).ok()?,
                i8::try_from(second).ok()?,
                0,
            )
            .ok()?;
            if flag("has_date") {
                let date = civil::Date::new(
                    i16::try_from(attribute("year")?).ok()?,
                    i8::try_from(attribute("month")?).ok()?,
                    i8::try_from(attribute("day")?).ok()?,
                )
                .ok()?;
                let at = zone
                    .to_timestamp(date.to_datetime(time))
                    .ok()?
                    .checked_add(offset)
                    .ok()?;
                return (at >= now).then_some(at);
            }
            if flag("has_time") {
                let today = zone.to_datetime(now).date().to_datetime(time);
                let shifted = zone.to_timestamp(today).ok()?.checked_add(offset).ok()?;
                let time = zone
                    .to_datetime(shifted)
                    .time()
                    .with()
                    .subsec_nanosecond(0)
                    .build()
                    .ok()?;
                return next_time_of_day(now, &zone, time);
            }
            return None;
        }
        if entity.starts_with("sensor.")
            && matches!(
                state.attributes.get("device_class").and_then(Value::as_str),
                Some("timestamp" | "uptime")
            )
            && state.state != "unavailable"
            && state.state != "unknown"
        {
            let at = state
                .state
                .parse::<Timestamp>()
                .ok()?
                .checked_add(offset)
                .ok()?;
            return (at > now).then_some(at);
        }
        None
    }

    fn schedule_time(&self, rule: &mut TimeRule) {
        let now = self.clock.now();
        let zone = self.zone();
        rule.next.clear();
        for (index, at) in rule.at.iter().enumerate() {
            let next = match at {
                At::Time(time) => next_time_of_day(now, &zone, *time),
                At::Entity { entity, offset } => self.entity_time(entity, *offset, now),
            };
            if let Some(next) = next {
                rule.next.insert(index, next);
            }
        }
    }

    fn next_pattern(&self, rule: &PatternRule, after: Timestamp) -> Option<Timestamp> {
        let zone = self.zone();
        let start = zone.to_datetime(after);
        let mut date = start.date();
        for _ in 0..3 {
            for hour in 0..24_i8 {
                if !rule.hours.matches(hour) {
                    continue;
                }
                for minute in 0..60_i8 {
                    if !rule.minutes.matches(minute) {
                        continue;
                    }
                    for second in 0..60_i8 {
                        if !rule.seconds.matches(second) {
                            continue;
                        }
                        let Ok(time) = civil::Time::new(hour, minute, second, 0) else {
                            continue;
                        };
                        let Ok(at) = zone.to_timestamp(date.to_datetime(time)) else {
                            continue;
                        };
                        if at > after {
                            return Some(at);
                        }
                    }
                }
            }
            date = date.tomorrow().ok()?;
        }
        None
    }

    /// Works out again when every time trigger fires next: after the clock was set, or an
    /// entity whose time a trigger follows changed.
    pub(super) fn reschedule_times(&mut self) {
        let mut rules: Vec<(u64, u64, usize)> = Vec::new();
        for (connection, entry) in &self.connections {
            for (subscription, armed) in &entry.armed_triggers {
                for (index, trigger) in armed.iter().enumerate() {
                    if matches!(trigger.rule, Rule::Time(_) | Rule::Pattern(_)) {
                        rules.push((*connection, *subscription, index));
                    }
                }
            }
        }
        let now = self.clock.now();
        for (connection, subscription, index) in rules {
            let mut taken = self
                .connections
                .get_mut(&connection)
                .and_then(|entry| entry.armed_triggers.get_mut(&subscription))
                .and_then(|armed| armed.get_mut(index))
                .map(|trigger| std::mem::replace(&mut trigger.rule, Rule::ByHand));
            match &mut taken {
                Some(Rule::Time(rule)) => self.schedule_time(rule),
                Some(Rule::Pattern(rule)) => rule.next = self.next_pattern(rule, now),
                _ => {}
            }
            if let (Some(rule), Some(trigger)) = (
                taken,
                self.connections
                    .get_mut(&connection)
                    .and_then(|entry| entry.armed_triggers.get_mut(&subscription))
                    .and_then(|armed| armed.get_mut(index)),
            ) {
                trigger.rule = rule;
            }
        }
    }

    /// The earliest moment any trigger waits for.
    pub(super) fn next_trigger_due(&self) -> Option<Timestamp> {
        self.connections
            .values()
            .flat_map(|entry| entry.armed_triggers.values().flatten())
            .filter_map(Armed::due)
            .min()
    }

    /// Fires what is due on the clock now: times, patterns, and `for`s that held.
    pub(super) fn fire_due_triggers(&mut self) {
        let now = self.clock.now();
        let zone = self.zone();
        let mut firings: Firings = Vec::new();
        let mut times = false;
        for (connection, entry) in &mut self.connections {
            for (subscription, armed) in &mut entry.armed_triggers {
                for trigger in armed.iter_mut() {
                    let data = trigger.data.clone();
                    let with = |fields: Value| {
                        let mut out = data.clone();
                        if let Value::Object(fields) = fields {
                            out.extend(fields);
                        }
                        Value::Object(out)
                    };
                    match &mut trigger.rule {
                        Rule::State(StateRule { pending, .. })
                        | Rule::Numeric(NumericRule { pending, .. }) => {
                            let due: Vec<String> = pending
                                .iter()
                                .filter(|(_, pending)| pending.due <= now)
                                .map(|(entity, _)| entity.clone())
                                .collect();
                            for entity in due {
                                if let Some(pending) = pending.remove(&entity) {
                                    firings.push((
                                        *connection,
                                        *subscription,
                                        pending.trigger,
                                        Some(pending.context),
                                    ));
                                }
                            }
                        }
                        Rule::Time(rule) => {
                            let due: Vec<usize> = rule
                                .next
                                .iter()
                                .filter(|(_, next)| **next <= now)
                                .map(|(index, _)| *index)
                                .collect();
                            for at_index in due {
                                let Some(at) = rule.next.remove(&at_index) else {
                                    continue;
                                };
                                let local_day = zone.to_datetime(at).date().weekday();
                                times = true;
                                if rule
                                    .weekdays
                                    .as_ref()
                                    .is_some_and(|days| !days.contains(&local_day))
                                {
                                    continue;
                                }
                                let (description, entity) = match rule.at.get(at_index) {
                                    Some(At::Entity { entity, .. }) => (
                                        format!("time set in {entity}"),
                                        Value::String(entity.clone()),
                                    ),
                                    _ => ("time".to_owned(), Value::Null),
                                };
                                firings.push((
                                    *connection,
                                    *subscription,
                                    with(json!({"platform": "time", "now": local_iso(at, &zone),
                                                "description": description, "entity_id": entity})),
                                    None,
                                ));
                            }
                        }
                        Rule::Pattern(rule) => {
                            if let Some(at) = rule.next
                                && at <= now
                            {
                                firings.push((
                                    *connection,
                                    *subscription,
                                    with(json!({"platform": "time_pattern", "now": local_iso(at, &zone),
                                                "description": "time pattern"})),
                                    None,
                                ));
                                times = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        self.send_firings(firings);
        if times {
            self.reschedule_times();
        }
    }
}
