//! What the fake home does when it is told something: the rule that every test used to
//! write again, in one place, with the faults a test switches on.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use crabode_runtime::Timestamp;
use crabode_runtime::entity::EntityId;
use crabode_runtime::jiff::civil::{Date, DateTime, Time};
use crabode_runtime::testing::{Batch, RecordedCall};
use serde_json::{Map, Value, json};

use crate::show::iso_time;

/// The entities that hear nothing: reachable, but they do not do what they are told (a
/// bulb the bridge cannot deliver to).
#[derive(Debug, Clone, Default)]
pub(crate) struct Faults(Arc<Mutex<BTreeSet<EntityId>>>);

impl Faults {
    pub(crate) fn deafen(&self, entity: EntityId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(entity);
    }

    pub(crate) fn hear(&self, entity: EntityId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&entity);
    }

    fn is_deaf(&self, entity: EntityId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&entity)
    }
}

/// The standard behaviour, for an entity that is neither unavailable (no power) nor deaf:
///
/// - `turn_on`, `turn_off` and `toggle` of a light, switch, fan, input boolean or humidifier
///   change its state. A light's `brightness_pct` becomes its `brightness` attribute.
/// - `climate.set_temperature` sets the attribute `temperature`.
/// - An alarm control panel's `alarm_arm_*`, `alarm_disarm` and `alarm_trigger` set the state
///   they name, at once and without asking for the code.
/// - A lawn mower's `start_mowing`, `pause` and `dock` make it `mowing`, `paused` and
///   `docked`; it is in its dock at once, without `returning` first.
/// - A water heater's `set_operation_mode` sets the state, `set_temperature` the attribute
///   `temperature` (and the state with an `operation_mode`), `set_away_mode` the attribute
///   `away_mode`, and `turn_off` makes it `off`.
/// - A humidifier's `set_humidity` and `set_mode` set the attributes `humidity` and `mode`.
/// - `set_value` of a `date`, `time`, `datetime`, `text` or `input_text` sets the state; a
///   `datetime` is written in UTC.
/// - An `input_datetime`'s `set_datetime` with `date`, `time` or `datetime` sets those parts of
///   the state it has (not `timestamp`, which needs Home Assistant's time zone).
/// - A counter's `increment` and `decrement` move it by its `step` within its `minimum` and
///   `maximum`, `reset` sets its `initial`, and `set_value` sets the value. As Core, `set_value`
///   is refused (`unknown_error`) above the maximum, below the minimum, or off the step.
///
/// Anything else is accepted and changes nothing. The answer is the refusal, `(code, message)`, if
/// Home Assistant would refuse the call.
pub(crate) fn obey(
    faults: &Faults,
    call: &RecordedCall,
    home: &mut Batch<'_>,
) -> Option<(&'static str, String)> {
    for entity in call.entity_ids() {
        let Some(current) = home.state(entity) else {
            continue;
        };
        if current.is_unavailable() || faults.is_deaf(entity) {
            continue;
        }
        if let Some(message) = refused(call, entity, &current.attributes) {
            return Some(("unknown_error", message));
        }
        let mut attributes = current.attributes.clone();
        if let Some(state) = obeyed(call, &current.state, &mut attributes) {
            home.set_state(entity, &state, Value::Object(attributes));
        }
    }
    None
}

/// The state that `call` leaves an entity in, with its `attributes` changed in place. `None`
/// when the call changes nothing.
fn obeyed(call: &RecordedCall, state: &str, attributes: &mut Map<String, Value>) -> Option<String> {
    let data = &call.service_data;
    if let Some(value) = value_set(call, state, attributes) {
        return Some(value);
    }
    let mut set = |key: &str, value: Value| {
        attributes.insert(key.to_owned(), value);
    };
    let state = match (call.domain.as_str(), call.service.as_str()) {
        (
            "light" | "switch" | "fan" | "input_boolean" | "humidifier",
            service @ ("turn_on" | "turn_off" | "toggle"),
        ) => {
            let on = match service {
                "turn_on" => true,
                "turn_off" => false,
                _ => state != "on",
            };
            if on && let Some(percent) = data.get("brightness_pct").and_then(Value::as_f64) {
                set("brightness", json!((percent * 2.55).round()));
            }
            if on { "on" } else { "off" }
        }
        ("climate", "set_temperature") => {
            set("temperature", data.get("temperature")?.clone());
            state
        }
        ("alarm_control_panel", service) => match service {
            "alarm_disarm" => "disarmed",
            "alarm_arm_home" => "armed_home",
            "alarm_arm_away" => "armed_away",
            "alarm_arm_night" => "armed_night",
            "alarm_arm_vacation" => "armed_vacation",
            "alarm_arm_custom_bypass" => "armed_custom_bypass",
            "alarm_trigger" => "triggered",
            _ => return None,
        },
        ("lawn_mower", "start_mowing") => "mowing",
        ("lawn_mower", "pause") => "paused",
        ("lawn_mower", "dock") => "docked",
        ("water_heater", "set_operation_mode") => data.get("operation_mode")?.as_str()?,
        ("water_heater", "set_temperature") => {
            set("temperature", data.get("temperature")?.clone());
            data.get("operation_mode")
                .and_then(Value::as_str)
                .unwrap_or(state)
        }
        ("water_heater", "set_away_mode") => {
            let away = data.get("away_mode")?.as_bool()?;
            set("away_mode", json!(if away { "on" } else { "off" }));
            state
        }
        ("water_heater", "turn_off") => "off",
        ("humidifier", "set_humidity") => {
            set("humidity", data.get("humidity")?.clone());
            state
        }
        ("humidifier", "set_mode") => {
            set("mode", data.get("mode")?.clone());
            state
        }
        _ => return None,
    };
    Some(state.to_owned())
}

/// Why Core refuses `call` for `entity`, in its words: a counter's `set_value` outside its limits
/// or off its step (`counter/entity.py`).
fn refused(
    call: &RecordedCall,
    entity: EntityId,
    attributes: &Map<String, Value>,
) -> Option<String> {
    if !call.is("counter", "set_value") {
        return None;
    }
    let value = call.service_data.get("value")?.as_i64()?;
    let number = |key: &str| attributes.get(key).and_then(Value::as_i64);
    if let Some(maximum) = number("maximum").filter(|maximum| value > *maximum) {
        return Some(format!(
            "Value {value} for {entity} exceeding the maximum value of {maximum}"
        ));
    }
    if let Some(minimum) = number("minimum").filter(|minimum| value < *minimum) {
        return Some(format!(
            "Value {value} for {entity} exceeding the minimum value of {minimum}"
        ));
    }
    let step = number("step").filter(|step| *step != 0 && value.rem_euclid(*step) != 0)?;
    Some(format!(
        "Value {value} for {entity} is not a multiple of the step size {step}"
    ))
}

/// The state that a call of a value domain leaves an entity in. `None` for any other call, and
/// for one this fake cannot read.
fn value_set(call: &RecordedCall, state: &str, attributes: &Map<String, Value>) -> Option<String> {
    let data = &call.service_data;
    let text = |key: &str| data.get(key).and_then(Value::as_str);
    match (call.domain.as_str(), call.service.as_str()) {
        ("date", "set_value") => Some(text("date")?.parse::<Date>().ok()?.to_string()),
        ("time", "set_value") => Some(iso_time(text("time")?.parse().ok()?)),
        ("datetime", "set_value") => Some(
            text("datetime")?
                .parse::<Timestamp>()
                .ok()?
                .strftime("%Y-%m-%dT%H:%M:%S+00:00")
                .to_string(),
        ),
        ("text" | "input_text", "set_value") => Some(text("value")?.to_owned()),
        ("input_datetime", "set_datetime") => {
            let (mut date, mut time) = match state.split_once(' ') {
                Some((date, time)) => (Some(date.parse::<Date>().ok()?), Some(time.parse().ok()?)),
                None if state.contains(':') => (None, Some(state.parse::<Time>().ok()?)),
                None => (Some(state.parse::<Date>().ok()?), None),
            };
            if let Some(both) = text("datetime") {
                let both: DateTime = both.parse().ok()?;
                date = date.map(|_| both.date());
                time = time.map(|_| both.time());
            }
            if let Some(new) = text("date") {
                date = date.and(Some(new.parse().ok()?));
            }
            if let Some(new) = text("time") {
                time = time.and(Some(new.parse().ok()?));
            }
            Some(match (date, time) {
                (Some(date), Some(time)) => format!("{date} {}", iso_time(time)),
                (Some(date), None) => date.to_string(),
                (None, Some(time)) => iso_time(time),
                (None, None) => return None,
            })
        }
        ("counter", service) => {
            let number = |key: &str| attributes.get(key).and_then(Value::as_i64);
            let current: i64 = state.parse().ok()?;
            let step = number("step").unwrap_or(1);
            let value = match service {
                "increment" => current.saturating_add(step),
                "decrement" => current.saturating_sub(step),
                "reset" => number("initial").unwrap_or(0),
                "set_value" => data.get("value")?.as_i64()?,
                _ => return None,
            };
            let value = number("maximum").map_or(value, |maximum| value.min(maximum));
            let value = number("minimum").map_or(value, |minimum| value.max(minimum));
            Some(value.to_string())
        }
        _ => None,
    }
}

/// What the test said Home Assistant will refuse: calls that are to be answered with an error,
/// in order, each for any call or for one service.
#[derive(Debug, Clone, Default)]
pub(crate) struct Refusals(Arc<Mutex<Vec<Refusal>>>);

#[derive(Debug, Clone)]
struct Refusal {
    /// `domain.service`, or any call.
    service: Option<String>,
    code: String,
    message: String,
}

impl Refusals {
    pub(crate) fn add(&self, service: Option<&str>, code: &str, message: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Refusal {
                service: service.map(str::to_owned),
                code: code.to_owned(),
                message: message.to_owned(),
            });
    }

    /// The first refusal that fits this call, taken out of the list: `(code, message)`.
    pub(crate) fn take_for(&self, call: &RecordedCall) -> Option<(String, String)> {
        let mut refusals = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let at = refusals.iter().position(|refusal| {
            refusal.service.as_ref().is_none_or(|service| {
                service
                    .split_once('.')
                    .is_some_and(|(domain, name)| call.is(domain, name))
            })
        })?;
        let refusal = refusals.remove(at);
        Some((refusal.code, refusal.message))
    }

    /// The refusals nobody used, in words.
    pub(crate) fn unused(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|refusal| match &refusal.service {
                Some(service) => format!(
                    "the next call of {service} was to be refused ({})",
                    refusal.code
                ),
                None => format!("the next call was to be refused ({})", refusal.code),
            })
            .collect()
    }
}
