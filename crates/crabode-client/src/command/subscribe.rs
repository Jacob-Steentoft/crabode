//! The commands that subscribe: events, triggers, states, templates, conditions.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Context, FromEvent, Observes, SubscribeCommand, null_is_default};

macro_rules! subscribe {
    ($command:ty, $type:literal, $event:ty) => {
        impl SubscribeCommand for $command {
            const TYPE: &'static str = $type;
            type Event = $event;
        }
        impl Observes for $command {}
    };
}

// ---- subscribe_events ----

/// `subscribe_events`: the events of one type, or of every type. Read with [`HaEvent`].
///
/// A user who is not an administrator may only subscribe to the types in Home Assistant's
/// `SUBSCRIBE_ALLOWLIST` (`state_changed`, the `*_registry_updated` events, `component_loaded`,
/// `core_config_updated`, `service_registered`, …); any other type, and all types at once, are
/// refused with [`ErrorCode::Unauthorized`](crate::ErrorCode::Unauthorized).
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_client::command::SubscribeEvents;
/// use serde_json::json;
/// use crabode_runtime::testing::FakeHa;
///
/// let ha = FakeHa::new();
/// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
/// let client = ha.connect().await?;
///
/// let mut events = client.subscribe_to(&SubscribeEvents::of("doorbell_pressed")).await?;
/// ha.fire_event("doorbell_pressed", json!({"button": "front"}));
/// let event = events.next().await.expect("the connection is open")?;
/// assert_eq!(event.event_type, "doorbell_pressed");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SubscribeEvents {
    #[serde(skip_serializing_if = "Option::is_none")]
    event_type: Option<String>,
}

impl SubscribeEvents {
    /// The events of `event_type`, such as `state_changed`.
    pub fn of(event_type: impl Into<String>) -> Self {
        Self {
            event_type: Some(event_type.into()),
        }
    }

    /// Every event. Needs an **admin** token.
    #[must_use]
    pub fn all() -> Self {
        Self::default()
    }
}

subscribe!(SubscribeEvents, "subscribe_events", HaEvent);

/// One event of [`SubscribeEvents`]: an event of Home Assistant's event bus.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct HaEvent {
    /// The type, such as `state_changed`. Empty for an event that is not of the usual shape,
    /// whose whole JSON is then in `data`.
    #[serde(default)]
    pub event_type: String,
    /// The data of the event.
    #[serde(default)]
    pub data: Value,
    /// `LOCAL` or `REMOTE`.
    #[serde(default)]
    pub origin: Option<String>,
    /// When it was fired, ISO 8601.
    #[serde(default)]
    pub time_fired: Option<String>,
    /// The context it was fired in.
    #[serde(default)]
    pub context: Option<Context>,
}

impl FromEvent for HaEvent {
    fn from_event(event: Value) -> Self {
        let mut fields = match event {
            Value::Object(fields) if fields.get("event_type").is_none_or(Value::is_string) => {
                fields
            }
            other => {
                return Self {
                    event_type: String::new(),
                    data: other,
                    origin: None,
                    time_fired: None,
                    context: None,
                };
            }
        };
        let mut text = |key: &str| match fields.remove(key) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        };
        Self {
            event_type: text("event_type").unwrap_or_default(),
            origin: text("origin"),
            time_fired: text("time_fired"),
            data: fields.remove("data").unwrap_or(Value::Null),
            context: fields
                .remove("context")
                .and_then(|context| serde_json::from_value(context).ok()),
        }
    }
}

// ---- subscribe_trigger ----

/// `subscribe_trigger`: fires each time one of the triggers fires. Read with [`TriggerEvent`].
///
/// Needs an **admin** token. The runtime has this as `Ha::triggers`.
///
/// # Examples
///
/// ```
/// use crabode_client::command::SubscribeTrigger;
/// use serde_json::json;
/// let trigger = SubscribeTrigger::new(
///     json!({"trigger": "state", "entity_id": "binary_sensor.porch_motion", "to": "on"}),
/// );
/// assert_eq!(
///     serde_json::to_value(&trigger)?["trigger"]["entity_id"],
///     "binary_sensor.porch_motion",
/// );
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SubscribeTrigger {
    trigger: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    variables: Option<Map<String, Value>>,
}

impl SubscribeTrigger {
    /// `trigger`: one trigger or a list, as in an automation
    /// (`{"trigger": "state", "entity_id": "binary_sensor.porch_motion", "to": "on"}`).
    #[must_use]
    pub fn new(trigger: Value) -> Self {
        Self {
            trigger,
            variables: None,
        }
    }

    /// Variables the triggers' templates can use.
    #[must_use]
    pub fn variables(mut self, variables: Map<String, Value>) -> Self {
        self.variables = Some(variables);
        self
    }
}

subscribe!(SubscribeTrigger, "subscribe_trigger", TriggerEvent);

/// One firing of [`SubscribeTrigger`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TriggerEvent {
    /// The variables an automation would get, with `trigger` (what fired) in them.
    pub variables: Value,
    /// The context of what made it fire, if Home Assistant sent one.
    pub context: Option<Context>,
}

impl FromEvent for TriggerEvent {
    fn from_event(mut event: Value) -> Self {
        let context = event
            .get("context")
            .and_then(|context| Context::deserialize(context).ok());
        let variables = event.get_mut("variables").map_or(Value::Null, Value::take);
        Self { variables, context }
    }
}

// ---- subscribe_entities ----

/// Which entities a subscription or list is about: Home Assistant's include / exclude filter.
///
/// Used by [`SubscribeEntities`] and [`ListEntitiesForDisplay`](super::ListEntitiesForDisplay),
/// as `helpers/entityfilter.py` in Core. Without any part it lets every entity through.
///
/// How the parts combine is Home Assistant's: with includes only, an entity must match one; with
/// excludes only, it must match none; with both, an entity listed in `include.entities` is in, one
/// in `exclude.entities` out, then the globs and the domains decide.
///
/// # Examples
///
/// ```
/// use crabode_client::command::EntityFilter;
/// let filter = EntityFilter::new()
///     .include_domain("sensor")
///     .exclude_glob("sensor.*_battery");
/// assert!(filter.matches("sensor.porch_temperature"));
/// assert!(!filter.matches("sensor.porch_battery"));
/// assert!(!filter.matches("light.porch"));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct EntityFilter {
    /// What is let through.
    #[serde(skip_serializing_if = "FilterPart::is_empty")]
    pub include: FilterPart,
    /// What is kept out.
    #[serde(skip_serializing_if = "FilterPart::is_empty")]
    pub exclude: FilterPart,
}

impl EntityFilter {
    /// A filter that lets everything through, until parts are added.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Lets the entities of a domain through, such as `light`.
    #[must_use]
    pub fn include_domain(mut self, domain: impl Into<String>) -> Self {
        self.include.domains.push(domain.into());
        self
    }

    /// Lets an entity through.
    #[must_use]
    pub fn include_entity(mut self, entity_id: impl Into<String>) -> Self {
        self.include.entities.push(entity_id.into());
        self
    }

    /// Lets the entities that match a glob through, such as `sensor.*_battery`.
    #[must_use]
    pub fn include_glob(mut self, glob: impl Into<String>) -> Self {
        self.include.entity_globs.push(glob.into());
        self
    }

    /// Keeps the entities of a domain out.
    #[must_use]
    pub fn exclude_domain(mut self, domain: impl Into<String>) -> Self {
        self.exclude.domains.push(domain.into());
        self
    }

    /// Keeps an entity out.
    #[must_use]
    pub fn exclude_entity(mut self, entity_id: impl Into<String>) -> Self {
        self.exclude.entities.push(entity_id.into());
        self
    }

    /// Keeps the entities that match a glob out.
    #[must_use]
    pub fn exclude_glob(mut self, glob: impl Into<String>) -> Self {
        self.exclude.entity_globs.push(glob.into());
        self
    }

    /// Whether the filter lets every entity through.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    /// Whether the filter lets `entity_id` through, as Home Assistant decides it
    /// (`helpers/entityfilter.py`, `_generate_filter_from_sets_and_pattern_lists`). The globs are
    /// Python's `fnmatch`: `*`, `?` and `[...]`, case-sensitive.
    #[must_use]
    pub fn matches(&self, entity_id: &str) -> bool {
        let (include, exclude) = (&self.include, &self.exclude);
        let domain = entity_id.split('.').next().unwrap_or_default();
        match (include.is_empty(), exclude.is_empty()) {
            (true, true) => true,
            (false, true) => include.names(entity_id, domain) || include.glob(entity_id),
            (true, false) => !(exclude.names(entity_id, domain) || exclude.glob(entity_id)),
            (false, false) if !include.domains.is_empty() || !include.entity_globs.is_empty() => {
                include.lists(entity_id)
                    || (!exclude.lists(entity_id)
                        && (include.glob(entity_id)
                            || (include.has_domain(domain) && !exclude.glob(entity_id))))
            }
            (false, false) if !exclude.domains.is_empty() || !exclude.entity_globs.is_empty() => {
                if exclude.has_domain(domain) || exclude.glob(entity_id) {
                    include.lists(entity_id)
                } else {
                    include.lists(entity_id) || !exclude.lists(entity_id)
                }
            }
            (false, false) => include.lists(entity_id),
        }
    }
}

/// One side of an [`EntityFilter`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct FilterPart {
    /// Domains, such as `light`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<String>,
    /// Globs on the entity id, such as `sensor.*_battery`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entity_globs: Vec<String>,
    /// Entity ids.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<String>,
}

impl FilterPart {
    /// Whether nothing is named.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.domains.is_empty() && self.entity_globs.is_empty() && self.entities.is_empty()
    }

    fn lists(&self, entity_id: &str) -> bool {
        self.entities.iter().any(|listed| listed == entity_id)
    }

    fn has_domain(&self, domain: &str) -> bool {
        self.domains.iter().any(|listed| listed == domain)
    }

    fn names(&self, entity_id: &str, domain: &str) -> bool {
        self.lists(entity_id) || self.has_domain(domain)
    }

    fn glob(&self, entity_id: &str) -> bool {
        self.entity_globs
            .iter()
            .any(|glob| glob_matches(glob, entity_id))
    }
}

/// `fnmatch` of Python, for entity ids: `*`, `?` and `[...]`.
pub(crate) fn glob_matches(glob: &str, text: &str) -> bool {
    enum Part {
        Star,
        Any,
        Literal(char),
        Set { set: Vec<char>, negated: bool },
    }

    impl Part {
        fn takes(&self, c: char) -> bool {
            match self {
                Self::Star => false,
                Self::Any => true,
                Self::Literal(literal) => *literal == c,
                Self::Set { set, negated } => {
                    let mut found = false;
                    let mut index = 0;
                    while index < set.len() {
                        if index + 2 < set.len() && set[index + 1] == '-' {
                            found |= (set[index]..=set[index + 2]).contains(&c);
                            index += 3;
                        } else {
                            found |= set[index] == c;
                            index += 1;
                        }
                    }
                    found != *negated
                }
            }
        }
    }

    let glob: Vec<char> = glob.chars().collect();
    let mut parts = Vec::new();
    let mut index = 0;
    while index < glob.len() {
        let part = match glob[index] {
            '*' => Part::Star,
            '?' => Part::Any,
            '[' => match glob[index + 1..].iter().position(|&c| c == ']') {
                Some(end) => {
                    let body = &glob[index + 1..index + 1 + end];
                    index += end + 1;
                    match body.split_first() {
                        Some(('!', set)) => Part::Set {
                            set: set.to_vec(),
                            negated: true,
                        },
                        _ => Part::Set {
                            set: body.to_vec(),
                            negated: false,
                        },
                    }
                }
                None => Part::Literal('['),
            },
            literal => Part::Literal(literal),
        };
        parts.push(part);
        index += 1;
    }

    // Backs up only to the last `*`: O(glob x text), whatever the number of stars.
    let text: Vec<char> = text.chars().collect();
    let (mut at_glob, mut at_text) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while at_text < text.len() {
        match parts.get(at_glob) {
            Some(Part::Star) => {
                star = Some((at_glob, at_text));
                at_glob += 1;
            }
            Some(part) if part.takes(text[at_text]) => {
                at_glob += 1;
                at_text += 1;
            }
            _ => match star {
                Some((star_glob, star_text)) => {
                    at_glob = star_glob + 1;
                    at_text = star_text + 1;
                    star = Some((star_glob, star_text + 1));
                }
                None => return false,
            },
        }
    }
    parts[at_glob..]
        .iter()
        .all(|part| matches!(part, Part::Star))
}

/// `subscribe_entities`: the states of the entities, as one snapshot and then as differences.
///
/// The form is the compressed one of `home-assistant-js-websocket`. Each event is JSON with the
/// keys `a` (added), `c` (changed) and `r` (removed); `crabode_runtime`'s state cache reads them.
///
/// Not on the documentation's page; Home Assistant has it from 2022.4, with `entity_ids` and the
/// [filter](EntityFilter).
///
/// # Examples
///
/// ```
/// use crabode_client::command::{EntityFilter, SubscribeEntities};
/// let lights = SubscribeEntities::all().filtered(EntityFilter::new().include_domain("light"));
/// assert!(lights.includes("light.porch"));
/// assert!(!lights.includes("sensor.porch_temperature"));
/// assert_eq!(
///     serde_json::to_value(&lights)?,
///     serde_json::json!({"include": {"domains": ["light"]}}),
/// );
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SubscribeEntities {
    #[serde(skip_serializing_if = "Option::is_none")]
    entity_ids: Option<Vec<String>>,
    #[serde(flatten)]
    filter: EntityFilter,
}

impl SubscribeEntities {
    /// Every entity the user may read.
    #[must_use]
    pub fn all() -> Self {
        Self::default()
    }

    /// Only these entities. An empty list means every entity, as for Home Assistant.
    pub fn only(entity_ids: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            entity_ids: Some(entity_ids.into_iter().map(Into::into).collect()),
            filter: EntityFilter::default(),
        }
    }

    /// Only the entities that `filter` lets through (and, with [`only`](Self::only), are listed).
    #[must_use]
    pub fn filtered(mut self, filter: EntityFilter) -> Self {
        self.filter = filter;
        self
    }

    /// Whether the subscription gets `entity_id`: it is listed (or nothing is), and the filter
    /// lets it through.
    #[must_use]
    pub fn includes(&self, entity_id: &str) -> bool {
        self.entity_ids
            .as_ref()
            .is_none_or(|ids| ids.is_empty() || ids.iter().any(|id| id == entity_id))
            && self.filter.matches(entity_id)
    }

    /// Lists `entity_id` too, if the subscription lists entities: what the runtime does for
    /// `sun.sun`, which its sun waits read.
    #[must_use]
    pub fn with(mut self, entity_id: impl Into<String>) -> Self {
        let entity_id = entity_id.into();
        if let Some(ids) = self.entity_ids.as_mut().filter(|ids| !ids.is_empty())
            && !ids.contains(&entity_id)
        {
            ids.push(entity_id.clone());
        }
        let filter = &mut self.filter;
        if !filter.matches(&entity_id) {
            if filter.include.is_empty()
                && filter.exclude.domains.is_empty()
                && filter.exclude.entity_globs.is_empty()
            {
                filter.exclude.entities.retain(|id| *id != entity_id);
            } else {
                filter.include.entities.push(entity_id);
            }
        }
        self
    }
}

subscribe!(SubscribeEntities, "subscribe_entities", Value);

// ---- render_template ----

/// `render_template`: renders a template, and again each time what it reads changes. Read with
/// [`TemplateEvent`].
///
/// The first event is the first rendering. A template that does not compile or fails while
/// rendering is not refused: it sends no event at all, unless
/// [`report_errors`](Self::report_errors) is set; then each error is a [`TemplateEvent::Error`],
/// which can come before the result of the command. Only a first rendering that would take longer
/// than the [`timeout`](Self::timeout) is refused, with
/// [`ErrorCode::TemplateError`](crate::ErrorCode::TemplateError).
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_client::command::{RenderTemplate, TemplateEvent};
/// use crabode_runtime::testing::FakeHa;
///
/// let ha = FakeHa::new();
/// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
/// let client = ha.connect().await?;
///
/// let mut rendered = client.subscribe_to(&RenderTemplate::new("Welcome home")).await?;
/// let Some(Ok(TemplateEvent::Rendered { result, .. })) = rendered.next().await else {
///     panic!("the first event is the first rendering");
/// };
/// assert_eq!(result, "Welcome home");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RenderTemplate {
    template: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    variables: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout: Option<f64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    strict: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    report_errors: bool,
}

impl RenderTemplate {
    /// Renders `template`, such as `{{ states('sensor.porch_temperature') }}`.
    pub fn new(template: impl Into<String>) -> Self {
        Self {
            template: template.into(),
            variables: None,
            timeout: None,
            strict: false,
            report_errors: false,
        }
    }

    /// Variables the template can use.
    #[must_use]
    pub fn variables(mut self, variables: Map<String, Value>) -> Self {
        self.variables = Some(variables);
        self
    }

    /// Refuses the template (with `template_error`) if its first rendering would take longer.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout.as_secs_f64());
        self
    }

    /// An undefined variable is an error instead of empty.
    #[must_use]
    pub fn strict(mut self) -> Self {
        self.strict = true;
        self
    }

    /// Errors and warnings while rendering come as [`TemplateEvent::Error`] events.
    #[must_use]
    pub fn report_errors(mut self) -> Self {
        self.report_errors = true;
        self
    }

    /// The template.
    #[must_use]
    pub fn template(&self) -> &str {
        &self.template
    }
}

impl From<&str> for RenderTemplate {
    fn from(template: &str) -> Self {
        Self::new(template)
    }
}

impl From<String> for RenderTemplate {
    fn from(template: String) -> Self {
        Self::new(template)
    }
}

subscribe!(RenderTemplate, "render_template", TemplateEvent);

/// One event of [`RenderTemplate`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum TemplateEvent {
    /// The template was rendered.
    Rendered {
        /// What it rendered to. Home Assistant turns a result that looks like a number, a list or
        /// an object into one; anything else is text.
        result: Value,
        /// What the rendering read, which decides when it is rendered again.
        listeners: Listeners,
    },
    /// An error or a warning while rendering (only with
    /// [`report_errors`](RenderTemplate::report_errors)).
    Error {
        /// The message.
        error: String,
        /// `ERROR` or `WARNING`.
        level: Option<String>,
    },
    /// An event of another shape, as it came.
    Unknown(Value),
}

impl FromEvent for TemplateEvent {
    fn from_event(mut event: Value) -> Self {
        if let Some(result) = event.get_mut("result") {
            let result = result.take();
            let listeners = event
                .get("listeners")
                .and_then(|listeners| Listeners::deserialize(listeners).ok())
                .unwrap_or_default();
            return Self::Rendered { result, listeners };
        }
        if let Some(error) = event.get("error").and_then(Value::as_str) {
            return Self::Error {
                error: error.to_owned(),
                level: event
                    .get("level")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            };
        }
        Self::Unknown(event)
    }
}

/// What a rendering of a template read (`RenderInfo` of Home Assistant).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Listeners {
    /// Whether it reads every state, so that any change renders it again.
    #[serde(default)]
    pub all: bool,
    /// The entities it reads.
    #[serde(default, deserialize_with = "null_is_default")]
    pub entities: Vec<String>,
    /// The domains it reads all of.
    #[serde(default, deserialize_with = "null_is_default")]
    pub domains: Vec<String>,
    /// Whether it reads the time (`now()`), so that it is rendered again every minute.
    #[serde(default)]
    pub time: bool,
}

// ---- subscribe_condition ----

/// `subscribe_condition`: whether a condition holds, now and each time that changes. Read with
/// [`ConditionEvent`].
///
/// From Home Assistant **2026.6** ([supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SubscribeCondition {
    condition: Value,
}

impl SubscribeCondition {
    /// Follows `condition`, as written in an automation.
    #[must_use]
    pub fn new(condition: Value) -> Self {
        Self { condition }
    }
}

subscribe!(SubscribeCondition, "subscribe_condition", ConditionEvent);

/// One event of [`SubscribeCondition`]: sent at once, and again whenever it changes.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ConditionEvent {
    /// Whether the condition holds.
    Result {
        /// It holds.
        holds: bool,
        /// Errors of templates in the condition.
        template_errors: Vec<Value>,
    },
    /// The condition could not be checked.
    Error {
        /// Why.
        error: String,
        /// Errors of templates in the condition.
        template_errors: Vec<Value>,
    },
    /// An event of another shape, as it came.
    Unknown(Value),
}

impl FromEvent for ConditionEvent {
    fn from_event(event: Value) -> Self {
        let template_errors = event
            .get("template_errors")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if let Some(holds) = event.get("result").and_then(Value::as_bool) {
            return Self::Result {
                holds,
                template_errors,
            };
        }
        if let Some(error) = event.get("error").and_then(Value::as_str) {
            return Self::Error {
                error: error.to_owned(),
                template_errors,
            };
        }
        Self::Unknown(event)
    }
}

#[cfg(test)]
mod tests {
    use super::{EntityFilter, SubscribeEntities, glob_matches};

    #[test]
    fn globs_match_as_in_python() {
        assert!(glob_matches("light.*", "light.porch"));
        assert!(glob_matches("sensor.?orch_*", "sensor.porch_temperature"));
        assert!(glob_matches("light.[pg]*", "light.garden"));
        assert!(glob_matches("light.[a-h]*", "light.garden"));
        assert!(!glob_matches("light.[!pg]*", "light.garden"));
        assert!(!glob_matches("light.*", "switch.light"));
        assert!(!glob_matches("Light.*", "light.porch"));
        assert!(glob_matches("a*b*c", "abxbc"));
        assert!(glob_matches("*", ""));
        assert!(glob_matches("a[", "a["));
        assert!(!glob_matches("a[", "ab"));
        assert!(!glob_matches("a[]b", "a[]b"));
        assert!(!glob_matches("light.?", "light."));
        assert!(!glob_matches("light.[a-z]", "light."));
    }

    #[test]
    fn many_stars_do_not_take_exponential_time() {
        let glob = format!("{}b", "*a".repeat(14));
        let text = "a".repeat(47);
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(glob_matches(&glob, &text));
        });
        let matched = result
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("matching took more than five seconds");
        assert!(!matched);
    }

    #[test]
    fn the_filter_follows_the_six_cases_of_home_assistant() {
        assert!(EntityFilter::new().matches("switch.porch"));
        let only_includes = EntityFilter::new().include_domain("light");
        assert!(only_includes.matches("light.porch"));
        assert!(!only_includes.matches("switch.porch"));
        let only_excludes = EntityFilter::new().exclude_glob("*_battery");
        assert!(!only_excludes.matches("sensor.door_battery"));
        assert!(only_excludes.matches("sensor.door"));
        let both = EntityFilter::new()
            .include_domain("light")
            .include_entity("switch.fan")
            .exclude_entity("light.attic")
            .exclude_glob("light.cellar_*");
        assert!(both.matches("light.porch"));
        assert!(both.matches("switch.fan"));
        assert!(!both.matches("light.attic"));
        assert!(!both.matches("light.cellar_lamp"));
        assert!(!both.matches("switch.porch"));
        let exclude_domain = EntityFilter::new()
            .include_entity("light.attic")
            .exclude_domain("light")
            .exclude_entity("switch.porch");
        assert!(exclude_domain.matches("light.attic"));
        assert!(!exclude_domain.matches("light.porch"));
        assert!(exclude_domain.matches("switch.fan"));
        assert!(!exclude_domain.matches("switch.porch"));
        let entities_only = EntityFilter::new()
            .include_entity("light.attic")
            .exclude_entity("light.porch");
        assert!(entities_only.matches("light.attic"));
        assert!(!entities_only.matches("switch.fan"));
    }

    #[test]
    fn an_entity_added_with_with_is_included_and_nothing_else_changes() {
        let listed = SubscribeEntities::only(["light.porch"]).with("sun.sun");
        assert!(listed.includes("sun.sun"));
        assert!(listed.includes("light.porch"));
        assert!(!listed.includes("light.attic"));
        assert_eq!(
            SubscribeEntities::all().with("sun.sun"),
            SubscribeEntities::all()
        );
        let lights = SubscribeEntities::all()
            .filtered(EntityFilter::new().include_domain("light"))
            .with("sun.sun");
        assert!(lights.includes("sun.sun"));
        assert!(lights.includes("light.attic"));
        assert!(!lights.includes("switch.fan"));
        let not_these = SubscribeEntities::all()
            .filtered(
                EntityFilter::new()
                    .exclude_entity("sun.sun")
                    .exclude_entity("switch.fan"),
            )
            .with("sun.sun");
        assert!(not_these.includes("sun.sun"));
        assert!(not_these.includes("light.attic"));
        assert!(!not_these.includes("switch.fan"));
        let no_sun = SubscribeEntities::all()
            .filtered(
                EntityFilter::new()
                    .exclude_domain("sun")
                    .exclude_domain("switch"),
            )
            .with("sun.sun");
        assert!(no_sun.includes("sun.sun"));
        assert!(no_sun.includes("light.attic"));
        assert!(!no_sun.includes("switch.fan"));
        assert!(!SubscribeEntities::only(["light.porch"]).includes("sun.sun"));
    }
}
