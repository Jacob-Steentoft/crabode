//! The commands of [`FakeHa`] beyond the states, the service calls and the triggers.

use std::collections::{BTreeMap, BTreeSet};

use crabode_client::command::EntityFilter;
use crabode_client::{ErrorCode, Refusal, Translation};
use serde_json::{Map, Value, json};

use super::{
    CallReply, Context, FakeHa, RecordedCall, State, USER_ID, context_object, error_message,
    event_message, refusal_message, result_message,
};
use crate::entity::{Entity, EntityId};

/// The events that only an administrator may subscribe to are all but these
/// (`homeassistant/auth/permissions/events.py`).
const SUBSCRIBE_ALLOWLIST: [&str; 19] = [
    "area_registry_updated",
    "category_registry_updated",
    "component_loaded",
    "core_config_updated",
    "device_registry_updated",
    "entity_registry_updated",
    "floor_registry_updated",
    "label_registry_updated",
    "labs_updated",
    "lovelace_updated",
    "panels_updated",
    "recorder_5min_statistics_generated",
    "recorder_hourly_statistics_generated",
    "repairs_issue_registry_updated",
    "service_registered",
    "service_removed",
    "shopping_list_updated",
    "state_changed",
    "themes_updated",
];

/// The commands that need the token of an administrator.
const ADMIN_ONLY: [&str; 11] = [
    "subscribe_trigger",
    "test_condition",
    "execute_script",
    "fire_event",
    "integration/descriptions",
    "subscribe_system_state",
    "dismiss_system_state",
    "homeassistant/expose_entity",
    "homeassistant/expose_entity/list",
    "homeassistant/expose_new_entities/get",
    "homeassistant/expose_new_entities/set",
];

/// Commands that came after 2025.12, with the release that brought them.
const NEWER: [(&str, (u32, u32)); 3] = [
    ("subscribe_condition", (2026, 6)),
    ("slugify", (2026, 8)),
    ("explain_target", (2026, 11)),
];

const ASSISTANTS: [&str; 3] = ["cloud.alexa", "cloud.google_assistant", "conversation"];

/// The domains that are exposed to `conversation` until told otherwise
/// (`homeassistant/exposed_entities.py`, `DEFAULT_EXPOSED_DOMAINS`).
const EXPOSED_BY_DEFAULT: [&str; 11] = [
    "climate",
    "cover",
    "fan",
    "humidifier",
    "light",
    "media_player",
    "scene",
    "switch",
    "todo",
    "vacuum",
    "water_heater",
];

const TRIGGERS: [&str; 18] = [
    "calendar",
    "conversation",
    "device",
    "event",
    "geo_location",
    "homeassistant",
    "mqtt",
    "numeric_state",
    "persistent_notification",
    "state",
    "sun",
    "tag",
    "template",
    "time",
    "time_pattern",
    "webhook",
    "zone",
    "trigger_group",
];

const CONDITIONS: [&str; 11] = [
    "and",
    "device",
    "not",
    "numeric_state",
    "or",
    "state",
    "sun",
    "template",
    "time",
    "trigger",
    "zone",
];

const ACTIONS: [&str; 18] = [
    "action",
    "choose",
    "condition",
    "delay",
    "device_id",
    "event",
    "if",
    "parallel",
    "repeat",
    "scene",
    "sequence",
    "service",
    "set_conversation_response",
    "stop",
    "variables",
    "wait_for_trigger",
    "wait_template",
    "enabled",
];

/// An event that a client fired at a [`FakeHa`]: with `fire_event`
/// ([`Ha::fire_event`](crate::Ha::fire_event)), or from a script it ran with `execute_script`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FiredEvent {
    /// The type of the event, such as `doorbell_pressed`.
    pub event_type: String,
    /// The data of the event: an object, empty if none was given.
    pub data: Value,
    /// The id of the context it was fired in.
    pub context_id: String,
    /// When it arrived, on Tokio's clock.
    pub at: tokio::time::Instant,
}

impl FiredEvent {
    /// Whether this is an event of `event_type`.
    #[must_use]
    pub fn is(&self, event_type: &str) -> bool {
        self.event_type == event_type
    }
}

/// Which entities a `subscribe_entities` subscription (or `list_for_display`) gets: its
/// `entity_ids` and its filter, which [`EntityFilter::matches`] decides as Home Assistant does.
#[derive(Debug, Default)]
pub(super) struct Selection {
    only: Option<BTreeSet<String>>,
    filter: EntityFilter,
}

/// Reads one side of a filter into `filter`, through `add` (domain, glob, entity).
fn read_part(
    mut filter: EntityFilter,
    value: Option<&Value>,
    add: [fn(EntityFilter, String) -> EntityFilter; 3],
) -> Result<EntityFilter, String> {
    let Some(value) = value else {
        return Ok(filter);
    };
    let Some(part) = value.as_object() else {
        return Err("expected a dictionary".to_owned());
    };
    for (key, add) in ["domains", "entity_globs", "entities"].into_iter().zip(add) {
        let items = match part.get(key) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::String(one)) => vec![one.clone()],
            Some(Value::Array(many)) => many
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| format!("expected a list of strings at '{key}'"))
                })
                .collect::<Result<_, _>>()?,
            Some(_) => return Err(format!("expected a list at '{key}'")),
        };
        for item in items {
            filter = add(filter, item);
        }
    }
    Ok(filter)
}

impl Selection {
    /// Reads the fields of a `subscribe_entities` command.
    pub(super) fn read(message: &Value) -> Result<Self, String> {
        let only = match message.get("entity_ids") {
            None | Some(Value::Null) => None,
            Some(Value::String(one)) => Some(BTreeSet::from([one.clone()])),
            Some(Value::Array(ids)) => {
                let ids: Option<BTreeSet<String>> = ids
                    .iter()
                    .map(|id| id.as_str().map(str::to_owned))
                    .collect();
                let ids = ids.ok_or_else(|| "expected a list of entity ids".to_owned())?;
                // An empty list is no list, as for Home Assistant.
                (!ids.is_empty()).then_some(ids)
            }
            Some(_) => return Err("Entity ID is an invalid entity ID".to_owned()),
        };
        let filter = read_part(
            EntityFilter::new(),
            message.get("include"),
            [
                EntityFilter::include_domain,
                EntityFilter::include_glob,
                EntityFilter::include_entity,
            ],
        )?;
        let filter = read_part(
            filter,
            message.get("exclude"),
            [
                EntityFilter::exclude_domain,
                EntityFilter::exclude_glob,
                EntityFilter::exclude_entity,
            ],
        )?;
        Ok(Self { only, filter })
    }

    pub(super) fn includes(&self, entity: &str) -> bool {
        self.only.as_ref().is_none_or(|only| only.contains(entity)) && self.filter.matches(entity)
    }
}

/// A `render_template` subscription.
#[derive(Debug)]
pub(super) struct TemplateSubscription {
    template: String,
    variables: Map<String, Value>,
    report_errors: bool,
}

/// A `subscribe_condition` subscription: the condition and what it last came to.
#[derive(Debug)]
pub(super) struct ConditionSubscription {
    condition: Value,
    last: Option<Result<bool, String>>,
}

/// Whether `version` (`2026.12.0`) is `release` or later.
pub(super) fn at_least(version: &str, (year, month): (u32, u32)) -> bool {
    let mut parts = version
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0));
    let found = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    found >= (year, month)
}

/// Whether a release words its validation errors as `probatio` does (`at 'key'`, from 2026.10)
/// rather than as voluptuous does (`@ data['key']`).
pub(super) fn humanized(version: &str) -> bool {
    at_least(version, (2026, 10))
}

/// What Home Assistant says about a key that a command lacks.
pub(super) fn missing_key(version: &str, key: &str) -> String {
    if humanized(version) {
        format!("required key not provided at '{key}'. Got None")
    } else {
        format!("required key not provided @ data['{key}']. Got None")
    }
}

/// A JSON value as Python's `repr` writes the same value.
pub(super) fn python_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => {
            if text.contains('\'') && !text.contains('"') {
                format!("\"{text}\"")
            } else {
                format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
            }
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(python_repr).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(map) => {
            let items: Vec<String> = map
                .iter()
                .map(|(key, value)| format!("'{key}': {}", python_repr(value)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
    }
}

/// Why `subscribe_trigger` refuses a trigger configuration, worded as the release does.
pub(super) fn trigger_refusal(version: &str, message: &Value) -> Option<String> {
    let config = message.get("trigger").unwrap_or(&Value::Null);
    let list = match config {
        Value::Array(list) => list.clone(),
        Value::Object(_) => vec![config.clone()],
        Value::String(text) if !humanized(version) && !text.is_empty() => {
            let first = text.chars().next().map(String::from).unwrap_or_default();
            return Some(format!(
                "expected a dictionary @ data['trigger'][0]. Got {}",
                python_repr(&Value::String(first))
            ));
        }
        other if humanized(version) => {
            return Some(format!(
                "expected a mapping at 'trigger'. Got {}",
                python_repr(other)
            ));
        }
        _ => {
            return Some(
                "expected a dictionary or a list for dictionary value @ data['trigger']".to_owned(),
            );
        }
    };
    for (index, item) in list.iter().enumerate() {
        let Some(platform) = item
            .get("trigger")
            .or_else(|| item.get("platform"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        if TRIGGERS.contains(&platform) || platform.contains('.') {
            continue;
        }
        if humanized(version) {
            return Some(format!(
                "Invalid trigger '{platform}' specified at 'trigger[{index}]'"
            ));
        }
        let mut shown = message.clone();
        if let Some(map) = shown.as_object_mut() {
            map.insert("trigger".to_owned(), Value::Array(list.clone()));
        }
        return Some(format!(
            "Invalid trigger '{platform}' specified. Got {}",
            python_repr(&shown)
        ));
    }
    None
}

fn unauthorized(id: u64) -> Value {
    error_message(id, "unauthorized", "Unauthorized")
}

fn invalid_format(id: u64, message: &str) -> Value {
    error_message(id, "invalid_format", message)
}

fn ha_error(id: u64, message: &str) -> Value {
    error_message(id, "home_assistant_error", message)
}

/// What Home Assistant says about a service that does not exist.
fn service_not_found(code: ErrorCode, message: String, domain: &str, service: &str) -> Refusal {
    Refusal::new(code, message).with_translation(
        Translation::new("homeassistant", "service_not_found")
            .placeholder("domain", domain)
            .placeholder("service", service),
    )
}

/// The ids of one kind in a target: one or a list.
fn ids(target: &Value, key: &str) -> Vec<String> {
    match target.get(key) {
        Some(Value::String(one)) => vec![one.clone()],
        Some(Value::Array(many)) => many
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => matches!(
            text.trim().to_lowercase().as_str(),
            "true" | "on" | "yes" | "enable" | "1"
        ),
        _ => false,
    }
}

/// A template without `{{` or `{%` renders to itself, read as a number when it is one.
fn static_result(template: &str) -> Option<Value> {
    if template.contains("{{") || template.contains("{%") || template.contains("{#") {
        return None;
    }
    let trimmed = template.trim();
    if let Ok(number) = trimmed.parse::<i64>() {
        return Some(number.into());
    }
    if let Ok(number) = trimmed.parse::<f64>()
        && let Some(number) = serde_json::Number::from_f64(number)
    {
        return Some(Value::Number(number));
    }
    Some(Value::String(template.to_owned()))
}

/// A template of plain text and `{{ name }}` of variables, rendered; `None` for anything else.
fn substitute(template: &str, variables: &Map<String, Value>) -> Option<String> {
    if template.contains("{%") || template.contains("{#") {
        return None;
    }
    let mut text = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        text.push_str(&rest[..start]);
        let end = rest[start..].find("}}")? + start;
        let value = variables.get(rest[start + 2..end].trim())?;
        match value {
            Value::String(value) => text.push_str(value),
            other => text.push_str(&python_repr(other)),
        }
        rest = &rest[end + 2..];
    }
    text.push_str(rest);
    Some(text)
}

/// Home Assistant's `slugify` (`util/__init__.py`), for Latin text.
fn slugify(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut slug = String::new();
    let mut separate = false;
    for character in text.chars() {
        let folded = fold(character);
        for character in folded.chars() {
            if character.is_ascii_alphanumeric() {
                if separate && !slug.is_empty() {
                    slug.push('_');
                }
                separate = false;
                slug.push(character.to_ascii_lowercase());
            } else {
                separate = true;
            }
        }
    }
    if slug.is_empty() {
        "unknown".to_owned()
    } else {
        slug
    }
}

/// The ASCII that `unidecode` writes for a Latin letter.
fn fold(character: char) -> String {
    let folded = match character {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ą' => "a",
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' | 'Ą' => "A",
        'æ' => "ae",
        'Æ' => "AE",
        'ç' | 'ć' | 'č' => "c",
        'Ç' | 'Ć' | 'Č' => "C",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => "e",
        'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ę' | 'Ě' => "E",
        'ì' | 'í' | 'î' | 'ï' | 'ī' => "i",
        'Ì' | 'Í' | 'Î' | 'Ï' | 'Ī' => "I",
        'ñ' | 'ń' | 'ň' => "n",
        'Ñ' | 'Ń' | 'Ň' => "N",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => "o",
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' | 'Ő' => "O",
        'œ' => "oe",
        'Œ' => "OE",
        'ß' => "ss",
        'ś' | 'š' => "s",
        'Ś' | 'Š' => "S",
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => "u",
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ū' | 'Ů' | 'Ű' => "U",
        'ý' | 'ÿ' => "y",
        'Ý' | 'Ÿ' => "Y",
        'ź' | 'ż' | 'ž' => "z",
        'Ź' | 'Ż' | 'Ž' => "Z",
        'ł' => "l",
        'Ł' => "L",
        'đ' | 'ð' => "d",
        'Đ' | 'Ð' => "D",
        'þ' => "th",
        'Þ' => "Th",
        other => return other.to_string(),
    };
    folded.to_owned()
}

/// Where in a configuration something is: `[0].delay` for `[0, "delay"]`.
fn path_text(path: &[Value]) -> String {
    let mut text = String::new();
    for step in path {
        match step {
            Value::Number(index) => {
                text.push('[');
                text.push_str(&index.to_string());
                text.push(']');
            }
            Value::String(key) if text.is_empty() => text.push_str(key),
            Value::String(key) => {
                text.push('.');
                text.push_str(key);
            }
            _ => {}
        }
    }
    text
}

/// The items of a configuration that may be one item or a list, each with its path.
fn items(config: &Value) -> Vec<(Vec<Value>, &Value)> {
    match config {
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, item)| (vec![Value::from(index)], item))
            .collect(),
        item => vec![(Vec::new(), item)],
    }
}

/// What is wrong with one trigger, condition or action, if anything.
fn problem(kind: &str, item: &Value) -> Option<(Vec<Value>, String)> {
    match kind {
        "triggers" => {
            let Some(item) = item.as_object() else {
                return Some((Vec::new(), "expected a dictionary".to_owned()));
            };
            let platform = item
                .get("trigger")
                .or_else(|| item.get("platform"))
                .and_then(Value::as_str);
            match platform {
                Some(platform) if TRIGGERS.contains(&platform) => None,
                Some(platform) => Some((
                    Vec::new(),
                    format!("Invalid trigger '{platform}' specified"),
                )),
                None => Some((
                    vec![Value::from("trigger")],
                    "required key not provided".to_owned(),
                )),
            }
        }
        "conditions" => condition_problem(item).map(|message| (Vec::new(), message)),
        _ => {
            if item.is_string() {
                return None;
            }
            let Some(item) = item.as_object() else {
                return Some((Vec::new(), "expected a dictionary".to_owned()));
            };
            if item.keys().any(|key| ACTIONS.contains(&key.as_str())) {
                None
            } else {
                Some((Vec::new(), "Unable to determine action".to_owned()))
            }
        }
    }
}

fn condition_problem(condition: &Value) -> Option<String> {
    if condition.is_string() {
        return None;
    }
    let Some(condition) = condition.as_object() else {
        return Some("expected a dictionary".to_owned());
    };
    match condition.get("condition").and_then(Value::as_str) {
        Some(kind) if CONDITIONS.contains(&kind) => None,
        Some(kind) => Some(format!("Invalid condition \"{kind}\" specified")),
        None => Some("required key not provided at 'condition'".to_owned()),
    }
}

impl State {
    /// The answer to a command that only some users may send, or a newer one: `Some` if the
    /// command is refused here.
    pub(super) fn gate(&self, id: u64, command_type: &str, message: &Value) -> Option<Value> {
        if let Some((_, release)) = NEWER.iter().find(|(newer, _)| *newer == command_type)
            && !at_least(&self.ha_version, *release)
        {
            return Some(error_message(id, "unknown_command", "Unknown command."));
        }
        if self.admin {
            return None;
        }
        if ADMIN_ONLY.contains(&command_type) {
            return Some(unauthorized(id));
        }
        if command_type == "subscribe_events" {
            let event_type = message
                .get("event_type")
                .and_then(Value::as_str)
                .unwrap_or("*");
            if !SUBSCRIBE_ALLOWLIST.contains(&event_type) {
                return Some(unauthorized(id));
            }
        }
        None
    }

    /// Answers the commands of this module. False: the command is not one of them.
    pub(super) fn on_command(
        &mut self,
        connection: u64,
        id: u64,
        command_type: &str,
        message: &Value,
    ) -> bool {
        let reply = match command_type {
            "get_config" => result_message(id, &self.config()),
            "get_services" => result_message(id, &self.services_json()),
            "get_panels" => result_message(id, &self.panels()),
            "auth/current_user" => result_message(id, &self.current_user()),
            "entity/source" => result_message(id, &self.entity_source()),
            "manifest/list" => result_message(id, &self.manifest_list(message)),
            "manifest/get" => self.manifest_get(id, message),
            "integration/setup_info" => result_message(id, &self.setup_info()),
            "integration/wait" => {
                let domain = message.get("domain").and_then(Value::as_str);
                let loaded = domain.is_some_and(|domain| self.domains().contains(domain));
                result_message(id, &json!({"integration_loaded": loaded}))
            }
            "integration/descriptions" => result_message(id, &json!({"core": {}, "custom": {}})),
            "slugify" => match message.get("text").and_then(Value::as_str) {
                Some(text) => result_message(id, &json!({"slug": slugify(text)})),
                None => invalid_format(id, "required key not provided at 'text'"),
            },
            "validate_config" => result_message(id, &self.validate_config(message)),
            "test_condition" => match message.get("condition") {
                Some(condition) => match self.check_condition(condition) {
                    Ok(holds) => result_message(id, &json!({"result": holds})),
                    Err(error) => ha_error(id, &error),
                },
                None => invalid_format(id, "required key not provided at 'condition'"),
            },
            "subscribe_condition" => {
                self.subscribe_condition(connection, id, message);
                return true;
            }
            "fire_event" => self.fire_event_command(id, message),
            "execute_script" => self.execute_script(id, message),
            "render_template" => {
                self.render_template(connection, id, message);
                return true;
            }
            "extract_from_target" => match message.get("target") {
                Some(target) => result_message(id, &self.extract(target)),
                None => invalid_format(id, "required key not provided at 'target'"),
            },
            "explain_target" => match message.get("target") {
                Some(target) => result_message(id, &self.explain(target)),
                None => invalid_format(id, "required key not provided at 'target'"),
            },
            "get_services_for_target" => match message.get("target") {
                Some(target) => result_message(id, &self.services_for(target)),
                None => invalid_format(id, "required key not provided at 'target'"),
            },
            "get_triggers_for_target" | "get_conditions_for_target" => {
                result_message(id, &json!([]))
            }
            "config/entity_registry/list_for_display" => match Selection::read(message) {
                Ok(selection) => result_message(id, &self.list_for_display(&selection)),
                Err(error) => invalid_format(id, &error),
            },
            "homeassistant/expose_entity/list" => result_message(id, &self.exposed()),
            "homeassistant/expose_entity" => self.expose(id, message),
            _ => return false,
        };
        self.send(connection, reply);
        true
    }

    // ---- Reading ----

    fn config(&self) -> Value {
        let components: Vec<String> = self.domains().into_iter().collect();
        let mut config = json!({
            "allowlist_external_dirs": ["/config/www", "/media"],
            "allowlist_external_urls": [],
            "components": components,
            "config_dir": "/config",
            "config_source": "storage",
            "country": null,
            "currency": "EUR",
            "debug": false,
            "elevation": 0,
            "external_url": null,
            "internal_url": null,
            "language": "en",
            "latitude": 52.373_133_9,
            "location_name": "Fake home",
            "logging": {"log_file_disabled_reason": null},
            "longitude": 4.890_314_7,
            "radius": 100,
            "recovery_mode": false,
            "safe_mode": false,
            "state": self.core_state,
            "time_zone": self.time_zone,
            "unit_system": {
                "length": "km",
                "accumulated_precipitation": "mm",
                "area": "m²",
                "mass": "g",
                "pressure": "Pa",
                "temperature": "°C",
                "volume": "L",
                "wind_speed": "m/s",
            },
            "version": self.ha_version,
            "whitelist_external_dirs": ["/config/www", "/media"],
        });
        if !at_least(&self.ha_version, (2026, 8))
            && let Some(config) = config.as_object_mut()
        {
            config.remove("logging");
        }
        config
    }

    /// The integrations the fake has: those of its entities and services, and the core.
    fn domains(&self) -> BTreeSet<String> {
        let mut domains: BTreeSet<String> = self
            .entities
            .keys()
            .map(|entity| entity.domain().to_owned())
            .collect();
        domains.extend(self.services.keys().cloned());
        domains.insert("homeassistant".to_owned());
        domains
    }

    fn services_json(&self) -> Value {
        let mut domains = Map::new();
        for (domain, services) in &self.services {
            let services: Map<String, Value> = services
                .iter()
                .map(|service| (service.clone(), json!({"fields": {}})))
                .collect();
            domains.insert(domain.clone(), Value::Object(services));
        }
        Value::Object(domains)
    }

    /// Whether a call of this service is refused: only after
    /// [`refuse_unknown_services`](FakeHa::refuse_unknown_services), for one it does not have.
    pub(super) fn unknown_service(&self, domain: &str, service: &str) -> bool {
        self.refuse_unknown_services
            && !self
                .services
                .get(domain)
                .is_some_and(|services| services.contains(service))
    }

    fn panels(&self) -> Value {
        let panel = |name: &str, icon: Value, require_admin: bool, sidebar: bool| {
            json!({
                "component_name": name,
                "icon": icon,
                "title": if icon.is_null() { Value::Null } else { Value::from(name) },
                "default_visible": true,
                "config": null,
                "url_path": name,
                "require_admin": require_admin,
                "config_panel_domain": null,
                "show_in_sidebar": sidebar,
            })
        };
        let all = [
            ("lovelace", panel("lovelace", Value::Null, false, true)),
            (
                "map",
                panel("map", "mdi:tooltip-account".into(), false, true),
            ),
            ("config", panel("config", "mdi:cog".into(), true, true)),
            (
                "developer-tools",
                panel("developer-tools", "mdi:hammer".into(), true, true),
            ),
        ];
        let panels: Map<String, Value> = all
            .into_iter()
            .filter(|(_, panel)| self.admin || panel["require_admin"] != true)
            .map(|(key, panel)| (key.to_owned(), panel))
            .collect();
        Value::Object(panels)
    }

    fn current_user(&self) -> Value {
        json!({
            "id": USER_ID,
            "name": "Fake user",
            "is_owner": self.admin,
            "is_admin": self.admin,
            "credentials": [{"auth_provider_type": "homeassistant", "auth_provider_id": null}],
            "mfa_modules": [{"id": "totp", "name": "Authenticator app", "enabled": false}],
        })
    }

    fn entity_source(&self) -> Value {
        let sources: Map<String, Value> = self
            .entities
            .keys()
            .map(|entity| {
                (
                    entity.as_str().to_owned(),
                    json!({"domain": entity.domain()}),
                )
            })
            .collect();
        Value::Object(sources)
    }

    fn manifest(domain: &str) -> Value {
        json!({
            "domain": domain,
            "name": domain,
            "codeowners": [],
            "documentation": format!("https://www.home-assistant.io/integrations/{domain}"),
            "integration_type": "hub",
            "iot_class": "local_push",
            "is_built_in": true,
            "overwrites_built_in": false,
        })
    }

    fn manifest_list(&self, message: &Value) -> Value {
        let domains = self.domains();
        // An empty list is no list, as for Home Assistant.
        let wanted = message
            .get("integrations")
            .and_then(Value::as_array)
            .filter(|wanted| !wanted.is_empty());
        let manifests: Vec<Value> = match wanted {
            Some(wanted) => wanted
                .iter()
                .filter_map(Value::as_str)
                .filter(|domain| domains.contains(*domain))
                .map(Self::manifest)
                .collect(),
            None => domains
                .iter()
                .map(|domain| Self::manifest(domain))
                .collect(),
        };
        Value::Array(manifests)
    }

    fn manifest_get(&self, id: u64, message: &Value) -> Value {
        match message.get("integration").and_then(Value::as_str) {
            Some(domain) if self.domains().contains(domain) => {
                result_message(id, &Self::manifest(domain))
            }
            Some(_) => error_message(id, "not_found", "Integration not found"),
            None => invalid_format(id, "required key not provided at 'integration'"),
        }
    }

    fn setup_info(&self) -> Value {
        let setup: Vec<Value> = self
            .domains()
            .into_iter()
            .map(|domain| json!({"domain": domain, "seconds": 0.0}))
            .collect();
        Value::Array(setup)
    }

    fn validate_config(&self, message: &Value) -> Value {
        let with_errors = at_least(&self.ha_version, (2026, 12));
        let mut results = Map::new();
        for kind in ["triggers", "conditions", "actions"] {
            let Some(config) = message.get(kind) else {
                continue;
            };
            let problems: Vec<(Vec<Value>, String)> = items(config)
                .into_iter()
                .filter_map(|(mut path, item)| {
                    problem(kind, item).map(|(more, message)| {
                        path.extend(more);
                        (path, message)
                    })
                })
                .collect();
            let error = problems.first().map(|(path, message)| {
                if path.is_empty() {
                    message.clone()
                } else {
                    format!("{message} at '{}'", path_text(path))
                }
            });
            let mut result = json!({"valid": problems.is_empty(), "error": error});
            if with_errors {
                result["errors"] = problems
                    .into_iter()
                    .map(|(path, message)| {
                        json!({
                            "message": message,
                            "path": path,
                            "code": null,
                            "translation_key": null,
                            "translation_domain": null,
                            "translation_placeholders": {},
                        })
                    })
                    .collect();
            }
            results.insert(kind.to_owned(), result);
        }
        Value::Object(results)
    }

    // ---- Conditions ----

    /// `and` (`decides` false), `or` and `not` (true): the first sub-condition that comes to
    /// `decides` gives `decided`; otherwise the failures, worded as Home Assistant words them, or
    /// the opposite of `decided`.
    fn combine(
        &self,
        kind: &str,
        conditions: &[Value],
        decides: bool,
        decided: bool,
    ) -> Result<bool, String> {
        let mut failures = Vec::new();
        for (index, inner) in conditions.iter().enumerate() {
            match self.check_condition(inner) {
                Ok(holds) if holds == decides => return Ok(decided),
                Ok(_) => {}
                Err(error) => failures.push(format!(
                    "In '{kind}' (item {} of {}):\n  {}",
                    index + 1,
                    conditions.len(),
                    error.replace('\n', "\n  ")
                )),
            }
        }
        if failures.is_empty() {
            Ok(!decided)
        } else {
            Err(failures.join("\n"))
        }
    }

    /// Whether a condition holds, or why it cannot be said, as `test_condition` reports it.
    pub(super) fn check_condition(&self, condition: &Value) -> Result<bool, String> {
        if let Some(problem) = condition_problem(condition) {
            return Err(problem);
        }
        if let Some(template) = condition.as_str() {
            return self
                .render(template, &Map::new())
                .map(|value| truthy(&value));
        }
        let kind = condition["condition"].as_str().unwrap_or_default();
        let list = |key: &str| -> Vec<Value> {
            match condition.get(key) {
                Some(Value::Array(items)) => items.clone(),
                Some(item) => vec![item.clone()],
                None => Vec::new(),
            }
        };
        match kind {
            // As `helpers/condition`: a sub-condition that decides wins over one that fails;
            // the failures count only when none decided.
            "and" => self.combine("and", &list("conditions"), false, false),
            "or" => self.combine("or", &list("conditions"), true, true),
            "not" => self.combine("not", &list("conditions"), true, false),
            "template" => {
                let template = condition
                    .get("value_template")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.render(template, &Map::new())
                    .map(|value| truthy(&value))
            }
            "state" => {
                let wanted: Vec<String> = list("state")
                    .iter()
                    .map(|state| match state {
                        Value::String(state) => state.clone(),
                        other => other.to_string(),
                    })
                    .collect();
                for entity in ids(condition, "entity_id") {
                    let value = self.value_of(&entity, condition.get("attribute"), "state")?;
                    let value = match value {
                        Value::String(value) => value,
                        other => other.to_string(),
                    };
                    if !wanted.contains(&value) {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            "numeric_state" => {
                for entity in ids(condition, "entity_id") {
                    let value =
                        self.value_of(&entity, condition.get("attribute"), "numeric_state")?;
                    let number = match &value {
                        Value::Number(number) => number.as_f64(),
                        Value::String(text) => text.trim().parse::<f64>().ok(),
                        _ => None,
                    };
                    let Some(number) = number else {
                        let shown = value
                            .as_str()
                            .map_or_else(|| value.to_string(), str::to_owned);
                        return Err(format!(
                            "In 'numeric_state':\n  In 'numeric_state' condition: entity {entity} \
                             state '{shown}' cannot be processed as a number"
                        ));
                    };
                    let bound = |key: &str| condition.get(key).and_then(Value::as_f64);
                    if bound("above").is_some_and(|above| number <= above)
                        || bound("below").is_some_and(|below| number >= below)
                    {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            other => Err(format!(
                "FakeHa cannot evaluate the condition \"{other}\": use state, numeric_state, \
                 template, and, or or not"
            )),
        }
    }

    /// The state of an entity, or one of its attributes.
    fn value_of(
        &self,
        entity: &str,
        attribute: Option<&Value>,
        kind: &str,
    ) -> Result<Value, String> {
        let state = self
            .entities
            .iter()
            .find(|(id, _)| id.as_str() == entity)
            .map(|(_, entry)| entry.shown.clone())
            .ok_or_else(|| format!("In '{kind}' condition: unknown entity {entity}"))?;
        match attribute.and_then(Value::as_str) {
            Some(attribute) => Ok(state
                .attributes
                .get(attribute)
                .cloned()
                .unwrap_or(Value::Null)),
            None => Ok(Value::String(state.state)),
        }
    }

    fn subscribe_condition(&mut self, connection: u64, id: u64, message: &Value) {
        let Some(condition) = message.get("condition").cloned() else {
            let reply = invalid_format(id, "required key not provided at 'condition'");
            self.send(connection, reply);
            return;
        };
        if let Some(problem) = condition_problem(&condition) {
            self.send(connection, ha_error(id, &problem));
            return;
        }
        if let Some(entry) = self.connections.get_mut(&connection) {
            entry.condition_subscriptions.insert(
                id,
                ConditionSubscription {
                    condition,
                    last: None,
                },
            );
        }
        self.send(connection, result_message(id, &Value::Null));
        self.tell_condition_subscribers();
    }

    /// Evaluates every `subscribe_condition` subscription again, and tells those whose
    /// answer changed.
    pub(super) fn tell_condition_subscribers(&mut self) {
        let mut subscriptions: Vec<(u64, u64, Value)> = Vec::new();
        for (connection, entry) in &self.connections {
            for (id, subscription) in &entry.condition_subscriptions {
                subscriptions.push((*connection, *id, subscription.condition.clone()));
            }
        }
        for (connection, id, condition) in subscriptions {
            let now = self.check_condition(&condition);
            let Some(subscription) = self
                .connections
                .get_mut(&connection)
                .and_then(|entry| entry.condition_subscriptions.get_mut(&id))
            else {
                continue;
            };
            if subscription.last.as_ref() == Some(&now) {
                continue;
            }
            subscription.last = Some(now.clone());
            let event = match now {
                Ok(holds) => json!({"result": holds}),
                Err(error) => json!({"error": error}),
            };
            self.send(connection, event_message(id, &event));
        }
    }

    // ---- Templates ----

    /// What a template renders to: scripted with [`FakeHa::render_template_as`], a plain text, or
    /// `{{ name }}` of a variable.
    fn render(&self, template: &str, variables: &Map<String, Value>) -> Result<Value, String> {
        if let Some(scripted) = self.templates.get(template) {
            return scripted.clone();
        }
        if let Some(result) = static_result(template) {
            return Ok(result);
        }
        let inner = template
            .trim()
            .strip_prefix("{{")
            .and_then(|rest| rest.strip_suffix("}}"))
            .map(str::trim);
        if let Some(value) = inner.and_then(|name| variables.get(name)) {
            return Ok(value.clone());
        }
        if let Some(text) = substitute(template, variables) {
            return Ok(Value::String(text));
        }
        Err(format!(
            "UndefinedError: FakeHa has no rendering for the template {template:?}; give it one \
             with FakeHa::render_template_as"
        ))
    }

    fn template_event(result: Result<Value, String>, report_errors: bool) -> Option<Value> {
        let listeners = json!({"all": false, "entities": [], "domains": [], "time": false});
        match result {
            Ok(result) => Some(json!({"result": result, "listeners": listeners})),
            Err(error) if report_errors => Some(json!({"error": error, "level": "ERROR"})),
            Err(_) => None,
        }
    }

    fn render_template(&mut self, connection: u64, id: u64, message: &Value) {
        let Some(template) = message.get("template").and_then(Value::as_str) else {
            let reply = invalid_format(id, "required key not provided at 'template'");
            self.send(connection, reply);
            return;
        };
        let variables = match message.get("variables") {
            None => Map::new(),
            Some(Value::Object(variables)) => variables.clone(),
            Some(_) => {
                let reply = invalid_format(id, "expected dict at 'variables'");
                self.send(connection, reply);
                return;
            }
        };
        let report_errors = message
            .get("report_errors")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let result = self.render(template, &variables);
        if let Some(entry) = self.connections.get_mut(&connection) {
            entry.template_subscriptions.insert(
                id,
                TemplateSubscription {
                    template: template.to_owned(),
                    variables,
                    report_errors,
                },
            );
        }
        self.send(connection, result_message(id, &Value::Null));
        if let Some(event) = Self::template_event(result, report_errors) {
            self.send(connection, event_message(id, &event));
        }
    }

    /// Renders the subscriptions to `template` again, as after a change of what it reads.
    fn tell_template_subscribers(&mut self, template: &str) {
        let mut events = Vec::new();
        for (connection, entry) in &self.connections {
            for (id, subscription) in &entry.template_subscriptions {
                if subscription.template == template {
                    let result = self.render(template, &subscription.variables);
                    if let Some(event) = Self::template_event(result, subscription.report_errors) {
                        events.push((*connection, event_message(*id, &event)));
                    }
                }
            }
        }
        for (connection, event) in events {
            self.send(connection, event);
        }
    }

    // ---- Doing ----

    fn client_context(&mut self) -> Context {
        Context::new(self.new_context_id()).with_user(USER_ID)
    }

    /// Fires an event that a client asked for, and records it.
    fn fire_recorded(&mut self, event_type: &str, data: Value, context: &Context) {
        self.fire_event_in(event_type, &data, context);
        self.fired.push_back(FiredEvent {
            event_type: event_type.to_owned(),
            data,
            context_id: context.id.clone().unwrap_or_default(),
            at: tokio::time::Instant::now(),
        });
    }

    fn fire_event_command(&mut self, id: u64, message: &Value) -> Value {
        let Some(event_type) = message.get("event_type").and_then(Value::as_str) else {
            return invalid_format(id, "required key not provided at 'event_type'");
        };
        let data = match message.get("event_data") {
            None | Some(Value::Null) => Value::Object(Map::new()),
            Some(data @ Value::Object(_)) => data.clone(),
            Some(_) => return invalid_format(id, "expected dict at 'event_data'"),
        };
        let context = self.client_context();
        self.fire_recorded(event_type, data, &context);
        result_message(id, &json!({"context": context_object(&context)}))
    }

    fn execute_script(&mut self, id: u64, message: &Value) -> Value {
        let steps: Vec<Value> = match message.get("sequence") {
            Some(Value::Array(steps)) => steps.clone(),
            Some(step @ Value::Object(_)) => vec![step.clone()],
            Some(other) => {
                let shown = other
                    .as_str()
                    .map_or_else(|| other.to_string(), str::to_owned);
                return invalid_format(
                    id,
                    &format!("expected dictionary at 'sequence'. Got '{shown}'"),
                );
            }
            None => return invalid_format(id, "required key not provided at 'sequence'"),
        };
        let mut variables = match message.get("variables") {
            Some(Value::Object(variables)) => variables.clone(),
            _ => Map::new(),
        };
        let context = self.client_context();
        match self.run_steps(&steps, &mut variables, &context) {
            Ok(response) => result_message(
                id,
                &json!({"context": context_object(&context), "response": response}),
            ),
            Err(refusal) => refusal_message(id, &refusal),
        }
    }

    /// Runs the actions of a script. `Ok` with the response of a `stop`, if any.
    fn run_steps(
        &mut self,
        steps: &[Value],
        variables: &mut Map<String, Value>,
        context: &Context,
    ) -> Result<Value, Refusal> {
        for step in steps {
            let Some(step) = step.as_object() else {
                return Err(Refusal::new(
                    ErrorCode::InvalidFormat,
                    "expected a dictionary",
                ));
            };
            if step.get("enabled") == Some(&Value::Bool(false)) {
                continue;
            }
            if let Some(event_type) = step.get("event").and_then(Value::as_str) {
                let data = step
                    .get("event_data")
                    .cloned()
                    .unwrap_or_else(|| Value::Object(Map::new()));
                self.fire_recorded(event_type, data, context);
            } else if let Some(action) = step
                .get("action")
                .or_else(|| step.get("service"))
                .and_then(Value::as_str)
            {
                let response = self.script_call(action, step, context)?;
                if let Some(name) = step.get("response_variable").and_then(Value::as_str) {
                    variables.insert(name.to_owned(), response);
                }
            } else if step.contains_key("condition") {
                let condition = Value::Object(step.clone());
                match self.check_condition(&condition) {
                    Ok(true) => {}
                    Ok(false) => return Ok(Value::Null),
                    Err(error) => {
                        return Err(Refusal::new(ErrorCode::HomeAssistantError, error));
                    }
                }
            } else if let Some(Value::Object(more)) = step.get("variables") {
                for (name, value) in more {
                    variables.insert(name.clone(), value.clone());
                }
            } else if step.contains_key("stop") {
                let response = step
                    .get("response_variable")
                    .and_then(Value::as_str)
                    .and_then(|name| variables.get(name))
                    .cloned()
                    .unwrap_or(Value::Null);
                return Ok(response);
            } else {
                let keys: Vec<&str> = step.keys().map(String::as_str).collect();
                return Err(Refusal::new(
                    ErrorCode::HomeAssistantError,
                    format!(
                        "FakeHa cannot run the action {keys:?}: it runs event, action, condition, \
                         variables and stop"
                    ),
                ));
            }
        }
        Ok(Value::Null)
    }

    /// A service call of a script.
    fn script_call(
        &mut self,
        action: &str,
        step: &Map<String, Value>,
        context: &Context,
    ) -> Result<Value, Refusal> {
        let (domain, service) = action.split_once('.').unwrap_or((action, ""));
        if self.unknown_service(domain, service) {
            return Err(service_not_found(
                ErrorCode::ServiceValidationError,
                format!("Action {domain}.{service} not found"),
                domain,
                service,
            ));
        }
        let call = RecordedCall {
            domain: domain.to_owned(),
            service: service.to_owned(),
            service_data: step
                .get("data")
                .or_else(|| step.get("service_data"))
                .cloned()
                .unwrap_or(Value::Null),
            target: step.get("target").cloned().unwrap_or(Value::Null),
            return_response: step.contains_key("response_variable"),
            context_id: context.id.clone().unwrap_or_default(),
            at: tokio::time::Instant::now(),
        };
        match self.carry_out(call, context) {
            CallReply::Done => Ok(Value::Null),
            CallReply::Response(response) => Ok(response),
            CallReply::Refused(refusal) => Err(refusal),
        }
    }

    // ---- Targets ----

    /// The entities of a target, the areas and devices it names, and what the fake does not
    /// know, as `extract_from_target` answers.
    fn extract(&self, target: &Value) -> Value {
        let areas = ids(target, "area_id");
        let devices = ids(target, "device_id");
        let mut entities: Vec<String> = Vec::new();
        for entity in ids(target, "entity_id") {
            if !entities.contains(&entity) {
                entities.push(entity);
            }
        }
        for area in &areas {
            for entity in self.areas.get(area).into_iter().flatten() {
                let entity = entity.as_str().to_owned();
                if !entities.contains(&entity) {
                    entities.push(entity);
                }
            }
        }
        let missing_areas: Vec<String> = areas
            .iter()
            .filter(|area| !self.areas.contains_key(*area))
            .cloned()
            .collect();
        let missing_devices = devices.clone();
        let (mut areas, mut devices) = (areas, devices);
        // As `helpers/target.py` (2026.11 and later): what the exclusion comes to is taken out.
        if let Some(exclude) = target.get("exclude") {
            let excluded = self.extract(exclude);
            let gone = |key: &str| -> BTreeSet<String> {
                excluded[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            };
            let (no_entities, no_devices, no_areas) = (
                gone("referenced_entities"),
                gone("referenced_devices"),
                gone("referenced_areas"),
            );
            entities.retain(|entity| !no_entities.contains(entity));
            devices.retain(|device| !no_devices.contains(device));
            areas.retain(|area| !no_areas.contains(area));
        }
        json!({
            "referenced_entities": entities,
            "referenced_devices": devices,
            "referenced_areas": areas,
            "missing_devices": missing_devices,
            "missing_areas": missing_areas,
            "missing_floors": ids(target, "floor_id"),
            "missing_labels": ids(target, "label_id"),
        })
    }

    fn explain_items(&self, target: &Value) -> Vec<Value> {
        let mut items = Vec::new();
        for entity in ids(target, "entity_id") {
            items.push(json!({
                "type": "entity", "id": entity, "entities": [entity],
                "referenced_areas": [], "referenced_devices": [],
            }));
        }
        for device in ids(target, "device_id") {
            items.push(json!({
                "type": "device", "id": device, "entities": [],
                "referenced_areas": [], "referenced_devices": [device],
            }));
        }
        for area in ids(target, "area_id") {
            let entities: Vec<&str> = self
                .areas
                .get(&area)
                .into_iter()
                .flatten()
                .map(EntityId::as_str)
                .collect();
            items.push(json!({
                "type": "area", "id": area, "entities": entities,
                "referenced_areas": [area], "referenced_devices": [],
            }));
        }
        for (key, kind) in [("floor_id", "floor"), ("label_id", "label")] {
            for id in ids(target, key) {
                items.push(json!({
                    "type": kind, "id": id, "entities": [],
                    "referenced_areas": [], "referenced_devices": [],
                }));
            }
        }
        items
    }

    fn explain(&self, target: &Value) -> Value {
        let includes = self.explain_items(target);
        let excludes: Vec<Value> = target
            .get("exclude")
            .map(|exclude| self.explain_items(exclude))
            .unwrap_or_default()
            .into_iter()
            .map(|excluded| {
                let gone: BTreeSet<&str> = excluded["entities"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let removed: Vec<Value> = includes
                    .iter()
                    .filter_map(|included| {
                        let entities: Vec<&str> = included["entities"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .filter(|entity| gone.contains(entity))
                            .collect();
                        (!entities.is_empty()).then(|| {
                            json!({
                                "type": included["type"], "id": included["id"],
                                "entities": entities,
                            })
                        })
                    })
                    .collect();
                json!({"type": excluded["type"], "id": excluded["id"], "removed": removed})
            })
            .collect();
        json!({"includes": includes, "excludes": excludes})
    }

    fn services_for(&self, target: &Value) -> Value {
        let extracted = self.extract(target);
        let domains: BTreeSet<&str> = extracted["referenced_entities"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|entity| entity.split('.').next())
            .collect();
        let mut found: BTreeSet<String> = BTreeSet::new();
        for (domain, services) in &self.services {
            if domains.contains(domain.as_str()) {
                found.extend(services.iter().map(|service| format!("{domain}.{service}")));
            }
            if domain == "homeassistant" && !domains.is_empty() {
                found.extend(
                    services
                        .iter()
                        .filter(|service| {
                            ["turn_on", "turn_off", "toggle"].contains(&service.as_str())
                        })
                        .map(|service| format!("homeassistant.{service}")),
                );
            }
        }
        json!(found)
    }

    // ---- Registries ----

    fn list_for_display(&self, selection: &Selection) -> Value {
        let entities: Vec<Value> = self
            .entities
            .iter()
            .filter(|(entity, _)| selection.includes(entity.as_str()))
            .map(|(entity, entry)| {
                let mut shown = json!({"ei": entity.as_str(), "pl": entity.domain(), "lb": []});
                if let Some(name) = entry.shown.attributes.get("friendly_name") {
                    shown["en"] = name.clone();
                }
                if let Some(area) = self
                    .areas
                    .iter()
                    .find(|(_, entities)| entities.contains(entity))
                    .map(|(area, _)| area)
                {
                    shown["ai"] = Value::from(area.as_str());
                    shown["np"] = Value::from("area");
                }
                shown
            })
            .collect();
        json!({
            "entity_categories": {"0": "config", "1": "diagnostic"},
            "entities": entities,
        })
    }

    fn exposed(&self) -> Value {
        let exposed: Map<String, Value> = self
            .exposure
            .iter()
            .filter_map(|(entity, assistants)| {
                let shown: Map<String, Value> = assistants
                    .iter()
                    .filter(|(_, exposed)| **exposed)
                    .map(|(assistant, _)| (assistant.clone(), Value::Bool(true)))
                    .collect();
                (!shown.is_empty()).then(|| (entity.clone(), Value::Object(shown)))
            })
            .collect();
        json!({"exposed_entities": exposed})
    }

    fn expose(&mut self, id: u64, message: &Value) -> Value {
        let assistants = ids(message, "assistants");
        if let Some(unknown) = assistants
            .iter()
            .position(|assistant| !ASSISTANTS.contains(&assistant.as_str()))
        {
            return invalid_format(
                id,
                &format!(
                    "value must be one of ['cloud.alexa', 'cloud.google_assistant', \
                     'conversation'] at 'assistants[{unknown}]'. Got '{}'",
                    assistants[unknown]
                ),
            );
        }
        let Some(should_expose) = message.get("should_expose").and_then(Value::as_bool) else {
            return invalid_format(id, "required key not provided at 'should_expose'");
        };
        let mut changed = Vec::new();
        for entity in ids(message, "entity_ids") {
            let settings = self.exposure.entry(entity.clone()).or_default();
            let mut differs = false;
            for assistant in &assistants {
                let by_default = assistant == "conversation"
                    && entity
                        .split('.')
                        .next()
                        .is_some_and(|domain| EXPOSED_BY_DEFAULT.contains(&domain));
                let before = settings.insert(assistant.clone(), should_expose);
                differs |= before.unwrap_or(by_default) != should_expose;
            }
            if differs {
                changed.push(entity);
            }
        }
        if at_least(&self.ha_version, (2026, 11)) {
            result_message(id, &json!({"changed_entity_ids": changed}))
        } else {
            result_message(id, &Value::Null)
        }
    }
}

impl FakeHa {
    // ---- The user ----

    /// Whether the user of the token is an administrator. Default: yes.
    ///
    /// For anybody else the fake answers as Home Assistant does: the commands that need an
    /// administrator (`subscribe_trigger`, `fire_event`, `execute_script`, `test_condition`,
    /// `integration/descriptions`, the `homeassistant/expose_*` commands, ...) and
    /// `subscribe_events` for an event outside Home Assistant's short list (`state_changed`,
    /// the registry updates, ...) are refused with `unauthorized`; `get_panels` leaves out the
    /// administrator's panels; `auth/current_user` says so.
    pub fn set_admin(&self, admin: bool) {
        self.lock().admin = admin;
    }

    // ---- Services ----

    /// Gives the fake a service, for `get_services`, `get_services_for_target` and the
    /// integrations it reports. Whether a call of a service it does not have is refused is
    /// [`refuse_unknown_services`](Self::refuse_unknown_services); by default every call is
    /// accepted, whatever its name.
    pub fn add_service(&self, domain: &str, service: &str) {
        self.step(|state| {
            state
                .services
                .entry(domain.to_owned())
                .or_default()
                .insert(service.to_owned());
        });
    }

    /// Takes a service away again (see [`add_service`](Self::add_service)).
    pub fn remove_service(&self, domain: &str, service: &str) {
        self.step(|state| {
            let services = &mut state.services;
            if let Some(domain_services) = services.get_mut(domain) {
                domain_services.remove(service);
                if domain_services.is_empty() {
                    services.remove(domain);
                }
            }
        });
    }

    /// From now on, refuses a call of any service the fake does not have
    /// ([`add_service`](Self::add_service)), as Home Assistant does: with `not_found` and the
    /// translation `homeassistant.service_not_found` (from a script, with
    /// `service_validation_error`), and without recording it. A test that wants a misspelt
    /// service to fail opts in with this; by default every call is accepted.
    pub fn refuse_unknown_services(&self) {
        self.step(|state| state.refuse_unknown_services = true);
    }

    // ---- Events that clients fired ----

    /// Every event that a client fired (`fire_event`, or an `event` action of a script it ran
    /// with `execute_script`) and that was not taken yet, oldest first. Events that the test
    /// fired with [`fire_event`](Self::fire_event) are not among them.
    #[must_use]
    pub fn fired_events(&self) -> Vec<FiredEvent> {
        self.lock().fired.iter().cloned().collect()
    }

    /// Takes every event that a client fired: the next look sees only later ones.
    pub fn take_fired_events(&self) -> Vec<FiredEvent> {
        self.lock().fired.drain(..).collect()
    }

    /// Takes the oldest event that a client fired and was not taken yet, waiting for one if
    /// there is none. On the paused clock this skips ahead to it.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: an event is taken only when the future returns it.
    pub async fn next_fired_event(&self) -> FiredEvent {
        self.wait_for(|state| state.fired.pop_front()).await
    }

    /// [`next_fired_event`](Self::next_fired_event), which has to be of `event_type`.
    ///
    /// # Panics
    ///
    /// If the next event is of another type.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: an event is taken only when the future returns it.
    pub async fn expect_fired_event(&self, event_type: &str) -> FiredEvent {
        let event = self.next_fired_event().await;
        assert!(
            event.is(event_type),
            "expected the event {event_type} to be fired, got {}: {event:?}",
            event.event_type,
        );
        event
    }

    // ---- Templates ----

    /// What `template` renders to, from now on: clients that render it get `result`, and those
    /// that subscribed to it get it as an update. The fake renders a template without `{{` and
    /// `{%` as it is, and `{{ name }}` as the variable `name`; any other template needs this.
    pub fn render_template_as(&self, template: &str, result: Value) {
        self.step(|state| {
            state.templates.insert(template.to_owned(), Ok(result));
            state.tell_template_subscribers(template);
        });
    }

    /// `template` fails to render with `error`, from now on, as a template that reads what is
    /// not there does: a client that asked for errors gets an error event, any other client
    /// nothing at all, as from Home Assistant.
    pub fn fail_template(&self, template: &str, error: &str) {
        self.step(|state| {
            state
                .templates
                .insert(template.to_owned(), Err(error.to_owned()));
            state.tell_template_subscribers(template);
        });
    }

    // ---- Areas ----

    /// Puts an entity in an area, for the target commands (`extract_from_target`,
    /// `explain_target`, ...) and `config/entity_registry/list_for_display`. An area that has no entity
    /// is one the fake does not have.
    pub fn place_in_area(&self, entity: impl Entity, area: &str) {
        let entity = entity.id();
        self.step(|state| {
            for entities in state.areas.values_mut() {
                entities.remove(&entity);
            }
            state.areas.retain(|_, entities| !entities.is_empty());
            state
                .areas
                .entry(area.to_owned())
                .or_default()
                .insert(entity);
        });
    }

    /// The assistants an entity is exposed to, as `homeassistant/expose_entity` left them.
    #[must_use]
    pub fn exposure(&self, entity: impl Entity) -> BTreeMap<String, bool> {
        self.lock()
            .exposure
            .get(entity.id().as_str())
            .cloned()
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Selection, slugify};

    #[test]
    fn the_filter_follows_the_six_cases_of_home_assistant() {
        let selection = |fields| Selection::read(&fields).expect("a selection");
        let only_includes = selection(json!({"include": {"domains": ["light"]}}));
        assert!(only_includes.includes("light.porch"));
        assert!(!only_includes.includes("switch.porch"));
        let only_excludes = selection(json!({"exclude": {"entity_globs": ["*_battery"]}}));
        assert!(!only_excludes.includes("sensor.door_battery"));
        assert!(only_excludes.includes("sensor.door"));
        let both = selection(json!({
            "include": {"domains": ["light"], "entities": ["switch.fan"]},
            "exclude": {"entities": ["light.attic"], "entity_globs": ["light.cellar_*"]},
        }));
        assert!(both.includes("light.porch"));
        assert!(both.includes("switch.fan"));
        assert!(!both.includes("light.attic"));
        assert!(!both.includes("light.cellar_lamp"));
        assert!(!both.includes("switch.porch"));
        let exclude_domain = selection(json!({
            "include": {"entities": ["light.attic"]},
            "exclude": {"domains": ["light"], "entities": ["switch.porch"]},
        }));
        assert!(exclude_domain.includes("light.attic"));
        assert!(!exclude_domain.includes("light.porch"));
        assert!(exclude_domain.includes("switch.fan"));
        assert!(!exclude_domain.includes("switch.porch"));
        let entities_only = selection(json!({
            "include": {"entities": ["light.attic"]},
            "exclude": {"entities": ["light.porch"]},
        }));
        assert!(entities_only.includes("light.attic"));
        assert!(!entities_only.includes("switch.fan"));
        let listed = selection(json!({"entity_ids": "light.porch"}));
        assert!(listed.includes("light.porch"));
        assert!(!listed.includes("light.attic"));
        assert!(selection(json!({"entity_ids": []})).includes("light.attic"));
    }

    #[test]
    fn slugs_are_those_of_home_assistant() {
        assert_eq!(
            slugify("Porch Light: Ünïcode — 2!"),
            "porch_light_unicode_2"
        );
        assert_eq!(slugify("Smørrebrød"), "smorrebrod");
        assert_eq!(slugify(""), "");
        assert_eq!(slugify("!!!"), "unknown");
    }
}
