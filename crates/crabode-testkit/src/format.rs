//! Words for failure messages.

use std::time::Duration;

use crabode_runtime::service::ServiceCall;
use crabode_runtime::testing::RecordedCall;
use serde_json::Value;

/// `+2m03s`, `+0.250s`, `+1h00m00s`: the time of the scenario.
pub(crate) fn elapsed(time: Duration) -> String {
    let millis = time.as_millis();
    let (hours, minutes, seconds) = (millis / 3_600_000, millis / 60_000 % 60, millis / 1000 % 60);
    if hours > 0 {
        format!("+{hours}h{minutes:02}m{seconds:02}s")
    } else if minutes > 0 {
        format!("+{minutes}m{seconds:02}s")
    } else if millis.is_multiple_of(1000) {
        format!("+{seconds}s")
    } else {
        format!("+{seconds}.{:03}s", millis % 1000)
    }
}

/// What a call is, in one line: `light.turn_off  light.porch  {"transition":1}`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shape {
    pub(crate) name: String,
    /// The entities, sorted.
    pub(crate) entities: Vec<String>,
    /// The rest of the target (areas and so on), normalised.
    pub(crate) other_target: Value,
    pub(crate) data: Value,
}

impl Shape {
    pub(crate) fn of_expected(call: &ServiceCall) -> Self {
        let command = call.to_command();
        Self::build(
            format!("{}.{}", call.domain(), call.service()),
            command.get("target").cloned().unwrap_or(Value::Null),
            command.get("service_data").cloned().unwrap_or(Value::Null),
        )
    }

    pub(crate) fn of_recorded(call: &RecordedCall) -> Self {
        Self::build(
            format!("{}.{}", call.domain, call.service),
            call.target.clone(),
            call.service_data.clone(),
        )
    }

    pub(crate) fn build(name: String, target: Value, data: Value) -> Self {
        let mut entities = Vec::new();
        let mut other = serde_json::Map::new();
        if let Value::Object(target) = target {
            for (key, value) in target {
                if key == "entity_id" {
                    match value {
                        Value::String(id) => entities.push(id),
                        Value::Array(ids) => {
                            entities
                                .extend(ids.iter().filter_map(Value::as_str).map(str::to_owned));
                        }
                        _ => {}
                    }
                } else {
                    // An empty list targets nothing, as a missing key does (and as an empty
                    // `entity_id` list does above).
                    match id_set(value) {
                        Value::Array(ids) if ids.is_empty() => {}
                        value => {
                            other.insert(key, value);
                        }
                    }
                }
            }
        }
        entities.sort();
        entities.dedup();
        let data = match data {
            Value::Object(map) if map.is_empty() => Value::Null,
            other => other,
        };
        Self {
            name,
            entities,
            other_target: if other.is_empty() {
                Value::Null
            } else {
                Value::Object(other)
            },
            data,
        }
    }

    pub(crate) fn matches(&self, other: &Shape) -> bool {
        self.name == other.name
            && self.entities == other.entities
            && same_json(&self.other_target, &other.other_target)
            && same_json(&self.data, &other.data)
    }

    /// Which parts differ, for the message.
    pub(crate) fn differences(&self, other: &Shape) -> Vec<String> {
        let mut out = Vec::new();
        if self.name != other.name {
            out.push(format!(
                "service: expected {}, got {}",
                self.name, other.name
            ));
        }
        if self.entities != other.entities {
            out.push(format!(
                "target: expected {}, got {}",
                list(&self.entities),
                list(&other.entities)
            ));
        }
        if !same_json(&self.other_target, &other.other_target) {
            out.push(format!(
                "target (areas, devices, ...): expected {}, got {}",
                self.other_target, other.other_target
            ));
        }
        if !same_json(&self.data, &other.data) {
            out.extend(data_differences(&self.data, &other.data));
        }
        out
    }
}

impl std::fmt::Display for Shape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}  {}", self.name, list(&self.entities))?;
        if !self.other_target.is_null() {
            write!(f, "  {}", self.other_target)?;
        }
        if !self.data.is_null() {
            write!(f, "  {}", self.data)?;
        }
        Ok(())
    }
}

/// A target key other than `entity_id` (`area_id`, `device_id`, `floor_id`, `label_id`) as
/// Home Assistant reads it: one id or a list of them, a set either way. Anything else is
/// kept as it is.
fn id_set(value: Value) -> Value {
    let mut ids: Vec<String> = match &value {
        Value::String(id) => vec![id.clone()],
        Value::Array(items) if items.iter().all(Value::is_string) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => return value,
    };
    ids.sort();
    ids.dedup();
    Value::Array(ids.into_iter().map(Value::String).collect())
}

fn list(entities: &[String]) -> String {
    if entities.is_empty() {
        "(no entity)".to_owned()
    } else {
        entities.join(", ")
    }
}

fn data_differences(expected: &Value, got: &Value) -> Vec<String> {
    let empty = serde_json::Map::new();
    let as_map = |value: &Value| match value {
        Value::Null => Some(empty.clone()),
        Value::Object(map) => Some(map.clone()),
        _ => None,
    };
    let (Some(expected_map), Some(got_map)) = (as_map(expected), as_map(got)) else {
        return vec![format!("data: expected {expected}, got {got}")];
    };
    let mut out = Vec::new();
    for (key, value) in &expected_map {
        match got_map.get(key) {
            None => out.push(format!("data.{key}: expected {value}, missing")),
            Some(other) if !same_json(value, other) => {
                out.push(format!("data.{key}: expected {value}, got {other}"));
            }
            Some(_) => {}
        }
    }
    for (key, value) in &got_map {
        if !expected_map.contains_key(key) {
            out.push(format!("data.{key}: not expected, got {value}"));
        }
    }
    out
}

/// JSON equality in which `1` and `1.0` are the same number.
pub(crate) fn same_json(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same_json(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(key, x)| y.get(key).is_some_and(|y| same_json(x, y)))
        }
        _ => a == b,
    }
}
