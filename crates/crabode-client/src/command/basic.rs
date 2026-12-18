//! The commands of the core: configuration, states, services, events, scripts, conditions,
//! integrations.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Acts, Command, Context, ReadOnly, TargetSelector, null_is_default};

// ---- get_config ----

/// `get_config`: the configuration of Home Assistant. Read with [`Config`].
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_client::command::GetConfig;
/// use crabode_runtime::testing::FakeHa;
///
/// let ha = FakeHa::new();
/// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
/// let client = ha.connect().await?;
///
/// let config = client.send(&GetConfig).await?;
/// assert_eq!(config.state.as_deref(), Some("RUNNING"));
/// println!("Home Assistant {}", config.version.unwrap_or_default());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct GetConfig;

command!(GetConfig, "get_config", Config, ReadOnly);

/// The result of [`GetConfig`]: `hass.config.as_dict()`. A user that may only reach Home
/// Assistant on the local network does not get `external_url`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct Config {
    /// The state of the core: `NOT_RUNNING`, `STARTING`, `RUNNING`, `STOPPING`, `FINAL_WRITE`.
    #[serde(default)]
    pub state: Option<String>,
    /// The version, such as `2026.12.2`.
    #[serde(default)]
    pub version: Option<String>,
    /// The name of the home.
    #[serde(default)]
    pub location_name: Option<String>,
    /// The time zone, such as `Europe/Berlin`.
    #[serde(default)]
    pub time_zone: Option<String>,
    /// Latitude of the home, in degrees.
    #[serde(default)]
    pub latitude: Option<f64>,
    /// Longitude of the home, in degrees.
    #[serde(default)]
    pub longitude: Option<f64>,
    /// Elevation of the home, in metres.
    #[serde(default)]
    pub elevation: Option<f64>,
    /// The radius of the home zone, in metres.
    #[serde(default)]
    pub radius: Option<f64>,
    /// The units, by quantity (`temperature`: `°C`, `length`: `km`, …).
    #[serde(default, deserialize_with = "null_is_default")]
    pub unit_system: BTreeMap<String, String>,
    /// The integrations that are loaded, with their platforms (`light.hue`).
    #[serde(default, deserialize_with = "null_is_default")]
    pub components: Vec<String>,
    /// The language, such as `en`.
    #[serde(default)]
    pub language: Option<String>,
    /// The country, such as `DE`.
    #[serde(default)]
    pub country: Option<String>,
    /// The currency, such as `EUR`.
    #[serde(default)]
    pub currency: Option<String>,
    /// The URL Home Assistant has on the internet.
    #[serde(default)]
    pub external_url: Option<String>,
    /// The URL Home Assistant has on the local network.
    #[serde(default)]
    pub internal_url: Option<String>,
    /// Whether Home Assistant runs in recovery mode.
    #[serde(default)]
    pub recovery_mode: bool,
    /// Whether Home Assistant runs in safe mode.
    #[serde(default)]
    pub safe_mode: bool,
    /// The keys this type does not name, as they came.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

// ---- get_states ----

/// `get_states`: the state of every entity the user may read. Read with [`EntityState`].
///
/// # Examples
///
/// ```
/// use crabode_client::command::{GetStates, read_result};
/// use serde_json::json;
/// // What Home Assistant answers is read as a list of `EntityState`.
/// let states = read_result::<GetStates>(json!([
///     {"entity_id": "light.porch", "state": "on", "attributes": {"brightness": 128}},
/// ]))?;
/// assert_eq!(states[0].entity_id, "light.porch");
/// assert_eq!(states[0].attributes["brightness"], 128);
/// # Ok::<(), crabode_client::CallError>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct GetStates;

command!(GetStates, "get_states", Vec<EntityState>, ReadOnly);

/// One state of [`GetStates`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct EntityState {
    /// The entity, such as `light.porch`.
    pub entity_id: String,
    /// The state.
    pub state: String,
    /// The attributes.
    #[serde(default, deserialize_with = "null_is_default")]
    pub attributes: Map<String, Value>,
    /// When the state last changed, ISO 8601.
    #[serde(default)]
    pub last_changed: Option<String>,
    /// When the state or the attributes last changed, ISO 8601.
    #[serde(default)]
    pub last_updated: Option<String>,
    /// When the entity last reported its state, ISO 8601.
    #[serde(default)]
    pub last_reported: Option<String>,
    /// The context of the last change.
    #[serde(default)]
    pub context: Option<Context>,
}

// ---- get_services ----

/// `get_services`: every service, by domain and name. Read with [`ServiceDescription`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct GetServices;

command!(
    GetServices,
    "get_services",
    BTreeMap<String, BTreeMap<String, ServiceDescription>>,
    ReadOnly
);

/// One service of [`GetServices`], as its `services.yaml` describes it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct ServiceDescription {
    /// The name, in English.
    #[serde(default)]
    pub name: Option<String>,
    /// The description, in English.
    #[serde(default)]
    pub description: Option<String>,
    /// The fields by key, each with its selector, as JSON.
    #[serde(default, deserialize_with = "null_is_default")]
    pub fields: Map<String, Value>,
    /// What the service may be aimed at, as JSON; `None` for a service without a target.
    #[serde(default)]
    pub target: Option<Value>,
    /// Whether it answers with data: `{"optional": bool}`; `None` if it never does.
    #[serde(default)]
    pub response: Option<Value>,
}

// ---- get_panels ----

/// `get_panels`: the panels of the frontend the user may see, by URL path. Read with [`Panel`].
///
/// The documentation shows the result as a list; Home Assistant (`frontend/__init__.py`,
/// 2026.12) sends an object keyed by URL path, which is what this reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct GetPanels;

command!(GetPanels, "get_panels", BTreeMap<String, Panel>, ReadOnly);

/// One panel of [`GetPanels`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct Panel {
    /// The web component, such as `lovelace` or `config`.
    #[serde(default)]
    pub component_name: Option<String>,
    /// The icon in the sidebar.
    #[serde(default)]
    pub icon: Option<String>,
    /// The title in the sidebar.
    #[serde(default)]
    pub title: Option<String>,
    /// The URL path.
    #[serde(default)]
    pub url_path: Option<String>,
    /// Whether only administrators see it.
    #[serde(default)]
    pub require_admin: bool,
    /// The panel's configuration, as JSON.
    #[serde(default)]
    pub config: Option<Value>,
    /// The keys this type does not name, as they came.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

// ---- auth/current_user ----

/// `auth/current_user`: the user of the token. Read with [`User`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CurrentUser;

command!(CurrentUser, "auth/current_user", User, ReadOnly);

/// The result of [`CurrentUser`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct User {
    /// The id of the user.
    pub id: String,
    /// The name.
    #[serde(default)]
    pub name: Option<String>,
    /// Whether the user owns the installation.
    #[serde(default)]
    pub is_owner: bool,
    /// Whether the user is an administrator: what the admin-only commands need.
    #[serde(default)]
    pub is_admin: bool,
    /// How the user logs in.
    #[serde(default, deserialize_with = "null_is_default")]
    pub credentials: Vec<Credential>,
    /// The multi-factor modules of the installation, and whether this user has each on.
    #[serde(default, deserialize_with = "null_is_default")]
    pub mfa_modules: Vec<MfaModule>,
}

/// One way a [`User`] logs in.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Credential {
    /// The kind of provider, such as `homeassistant`.
    #[serde(default)]
    pub auth_provider_type: Option<String>,
    /// The id of the provider, `None` for the default one.
    #[serde(default)]
    pub auth_provider_id: Option<String>,
}

/// One multi-factor module of a [`User`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct MfaModule {
    /// The id, such as `totp`.
    pub id: String,
    /// The name.
    #[serde(default)]
    pub name: Option<String>,
    /// Whether the user has it on.
    #[serde(default)]
    pub enabled: bool,
}

// ---- call_service ----

/// `call_service`: calls a service and waits until it has run. Read with [`ServiceCalled`].
///
/// The runtime has a typed way to call services (`crabode_runtime::service`); this is the
/// command itself.
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_client::command::{CallService, TargetSelector};
/// use crabode_runtime::testing::FakeHa;
///
/// let ha = FakeHa::new();
/// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
/// let client = ha.connect().await?;
///
/// let turn_on = CallService::new("light", "turn_on")
///     .target(TargetSelector::new().entity("light.porch"))
///     .data(serde_json::json!({"brightness_pct": 80}).as_object().cloned().unwrap_or_default());
/// let called = client.send(&turn_on).await?;
/// assert!(called.context.id.is_some());
/// assert_eq!(ha.calls()[0].service, "turn_on");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CallService {
    domain: String,
    service: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_data: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<TargetSelector>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    return_response: bool,
}

impl CallService {
    /// Calls `domain.service`, such as `light`, `turn_on`.
    pub fn new(domain: impl Into<String>, service: impl Into<String>) -> Self {
        Self {
            domain: domain.into(),
            service: service.into(),
            service_data: None,
            target: None,
            return_response: false,
        }
    }

    /// The data of the call (`service_data`).
    #[must_use]
    pub fn data(mut self, data: Map<String, Value>) -> Self {
        self.service_data = Some(data);
        self
    }

    /// What the call is aimed at.
    #[must_use]
    pub fn target(mut self, target: TargetSelector) -> Self {
        self.target = Some(target);
        self
    }

    /// Asks for the data the service answers with (`return_response`). Home Assistant refuses the
    /// call if the service never answers, and requires it for a service that always does.
    #[must_use]
    pub fn return_response(mut self) -> Self {
        self.return_response = true;
        self
    }
}

command!(CallService, "call_service", ServiceCalled);

impl Acts for CallService {
    fn context(output: &ServiceCalled) -> Option<&Context> {
        Some(&output.context)
    }
}

/// The result of [`CallService`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct ServiceCalled {
    /// The context of the call.
    pub context: Context,
    /// The answer of the service, when it was asked for. The documentation says that `response`
    /// is always there; Home Assistant (2026.12) sends it only with `return_response`.
    #[serde(default)]
    pub response: Option<Value>,
}

// ---- fire_event ----

/// `fire_event`: fires an event on Home Assistant's event bus. Read with [`EventFired`].
///
/// Needs an **admin** token.
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_client::command::FireEvent;
/// use crabode_runtime::testing::FakeHa;
///
/// let ha = FakeHa::new();
/// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
/// let client = ha.connect().await?;
///
/// client.send(&FireEvent::new("doorbell_pressed")).await?;
/// assert_eq!(ha.received("fire_event"), 1);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FireEvent {
    event_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    event_data: Option<Map<String, Value>>,
}

impl FireEvent {
    /// An event of this type, such as `doorbell_pressed`, without data.
    pub fn new(event_type: impl Into<String>) -> Self {
        Self {
            event_type: event_type.into(),
            event_data: None,
        }
    }

    /// The data of the event.
    #[must_use]
    pub fn data(mut self, data: Map<String, Value>) -> Self {
        self.event_data = Some(data);
        self
    }

    /// The type of the event.
    #[must_use]
    pub fn event_type(&self) -> &str {
        &self.event_type
    }

    /// The data of the event, if it has any.
    #[must_use]
    pub fn event_data(&self) -> Option<&Map<String, Value>> {
        self.event_data.as_ref()
    }
}

command!(FireEvent, "fire_event", EventFired);

impl Acts for FireEvent {
    fn context(output: &EventFired) -> Option<&Context> {
        Some(&output.context)
    }
}

/// The result of [`FireEvent`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct EventFired {
    /// The context the event was fired in.
    pub context: Context,
}

// ---- execute_script ----

/// `execute_script`: runs a sequence of actions, as a script would, and waits until it has run.
/// Read with [`ScriptRun`].
///
/// Needs an **admin** token.
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_client::command::ExecuteScript;
/// use serde_json::json;
/// use crabode_runtime::testing::FakeHa;
///
/// let ha = FakeHa::new();
/// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
/// let client = ha.connect().await?;
///
/// let run = client
///     .send(&ExecuteScript::new(json!([{"action": "light.turn_off", "target": {"entity_id": "light.porch"}}])))
///     .await?;
/// assert!(run.context.id.is_some());
/// assert_eq!(ha.calls()[0].service, "turn_off");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExecuteScript {
    sequence: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    variables: Option<Map<String, Value>>,
}

impl ExecuteScript {
    /// Runs `sequence`: one action, or a list of them, as in a script
    /// (`[{"action": "light.turn_on", "target": {"entity_id": "light.porch"}}]`).
    #[must_use]
    pub fn new(sequence: Value) -> Self {
        Self {
            sequence,
            variables: None,
        }
    }

    /// Variables the actions' templates can use.
    #[must_use]
    pub fn variables(mut self, variables: Map<String, Value>) -> Self {
        self.variables = Some(variables);
        self
    }

    /// The sequence.
    #[must_use]
    pub fn sequence(&self) -> &Value {
        &self.sequence
    }
}

command!(ExecuteScript, "execute_script", ScriptRun);

impl Acts for ExecuteScript {
    fn context(output: &ScriptRun) -> Option<&Context> {
        Some(&output.context)
    }
}

/// The result of [`ExecuteScript`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct ScriptRun {
    /// The context the actions ran in.
    pub context: Context,
    /// What a `stop` action with `response_variable` gave back; `None` otherwise.
    #[serde(default)]
    pub response: Option<Value>,
}

// ---- test_condition ----

/// `test_condition`: whether a condition holds now. Read with [`ConditionTested`].
///
/// Needs an **admin** token.
///
/// Home Assistant before 2026.6 never answers a condition that fails (its error handler breaks),
/// so the call then waits for good: give it a timeout when the condition can fail. See the
/// [recordings](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#conformance-recordings).
///
/// # Examples
///
/// ```
/// use crabode_client::command::TestCondition;
/// use serde_json::json;
/// let condition = TestCondition::new(json!({"condition": "state", "entity_id": "light.porch", "state": "on"}));
/// assert_eq!(
///     serde_json::to_value(&condition)?,
///     json!({"condition": {"condition": "state", "entity_id": "light.porch", "state": "on"}}),
/// );
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TestCondition {
    condition: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    variables: Option<Map<String, Value>>,
}

impl TestCondition {
    /// Tests `condition`, as written in an automation
    /// (`{"condition": "state", "entity_id": "light.porch", "state": "on"}`).
    #[must_use]
    pub fn new(condition: Value) -> Self {
        Self {
            condition,
            variables: None,
        }
    }

    /// Variables the condition's templates can use.
    #[must_use]
    pub fn variables(mut self, variables: Map<String, Value>) -> Self {
        self.variables = Some(variables);
        self
    }
}

command!(TestCondition, "test_condition", ConditionTested, ReadOnly);

/// The result of [`TestCondition`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct ConditionTested {
    /// Whether the condition holds.
    pub result: bool,
    /// Errors of templates in the condition, which Home Assistant reports instead of logging
    /// them. From Home Assistant 2026.6 ([supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)); empty before.
    #[serde(default, deserialize_with = "null_is_default")]
    pub template_errors: Vec<Value>,
}

// ---- validate_config ----

/// `validate_config`: checks triggers, conditions and actions as an automation would, without
/// running them. Read with [`ValidationResults`].
///
/// The documentation names the keys `trigger`, `condition` and `action`; Home Assistant
/// (`websocket_api/commands.py`, 2025.12 to 2026.12) accepts `triggers`, `conditions` and
/// `actions` and refuses the others with `invalid_format`. This sends the plural keys.
///
/// It is built from at least one part ([`triggers`](Self::triggers),
/// [`conditions`](Self::conditions) or [`actions`](Self::actions)); the others can be added.
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_client::command::ValidateConfig;
/// use serde_json::json;
/// use crabode_runtime::testing::FakeHa;
///
/// let ha = FakeHa::new();
/// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
/// let client = ha.connect().await?;
///
/// let results = client
///     .send(&ValidateConfig::actions(json!([{"action": "light.turn_on"}])))
///     .await?;
/// assert!(results.actions.is_some_and(|actions| actions.valid));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ValidateConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    triggers: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    conditions: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actions: Option<Value>,
}

impl ValidateConfig {
    const NOTHING: Self = Self {
        triggers: None,
        conditions: None,
        actions: None,
    };

    /// Checks triggers: one, or a list.
    #[must_use]
    pub fn triggers(triggers: Value) -> Self {
        Self::NOTHING.and_triggers(triggers)
    }

    /// Checks conditions: one, or a list.
    #[must_use]
    pub fn conditions(conditions: Value) -> Self {
        Self::NOTHING.and_conditions(conditions)
    }

    /// Checks actions: one, or a list.
    #[must_use]
    pub fn actions(actions: Value) -> Self {
        Self::NOTHING.and_actions(actions)
    }

    /// Checks triggers too.
    #[must_use]
    pub fn and_triggers(mut self, triggers: Value) -> Self {
        self.triggers = Some(triggers);
        self
    }

    /// Checks conditions too.
    #[must_use]
    pub fn and_conditions(mut self, conditions: Value) -> Self {
        self.conditions = Some(conditions);
        self
    }

    /// Checks actions too.
    #[must_use]
    pub fn and_actions(mut self, actions: Value) -> Self {
        self.actions = Some(actions);
        self
    }
}

command!(
    ValidateConfig,
    "validate_config",
    ValidationResults,
    ReadOnly
);

/// The result of [`ValidateConfig`]: a [`Validation`] for each part that was sent.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct ValidationResults {
    /// The triggers, if they were sent.
    #[serde(default)]
    pub triggers: Option<Validation>,
    /// The conditions, if they were sent.
    #[serde(default)]
    pub conditions: Option<Validation>,
    /// The actions, if they were sent.
    #[serde(default)]
    pub actions: Option<Validation>,
}

/// Whether one part of a [`ValidateConfig`] is valid.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct Validation {
    /// Whether it is valid.
    pub valid: bool,
    /// What is wrong, as one message; `None` when it is valid.
    #[serde(default)]
    pub error: Option<String>,
    /// Each thing that is wrong, with where it is. From Home Assistant 2026.12 ([supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)); empty before.
    #[serde(default, deserialize_with = "null_is_default")]
    pub errors: Vec<ValidationIssue>,
}

/// One thing that is wrong in a part of a [`ValidateConfig`] (Home Assistant 2026.12, see the [supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct ValidationIssue {
    /// What is wrong.
    #[serde(default)]
    pub message: String,
    /// Where: keys and list positions from the part that was sent.
    #[serde(default, deserialize_with = "null_is_default")]
    pub path: Vec<Value>,
    /// A code for the kind of error, if there is one.
    #[serde(default)]
    pub code: Option<String>,
    /// The translation key of the message, if there is one.
    #[serde(default)]
    pub translation_key: Option<String>,
    /// The domain of the translation key.
    #[serde(default)]
    pub translation_domain: Option<String>,
    /// The values to fill into the translated message.
    #[serde(default, deserialize_with = "null_is_default")]
    pub translation_placeholders: Map<String, Value>,
}

// ---- slugify ----

/// `slugify`: Home Assistant's slug of a text (`Living Room` → `living_room`), the way it makes
/// entity ids. Read with [`Slug`].
///
/// From Home Assistant **2026.8** ([supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases)).
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_client::command::Slugify;
/// use crabode_runtime::testing::FakeHa;
///
/// let ha = FakeHa::new();
/// // In a program: Client::connect("http://homeassistant.local:8123", "long-lived token").await?
/// let client = ha.connect().await?;
///
/// let slug = client.send(&Slugify::new("Living Room")).await?;
/// assert_eq!(slug.slug, "living_room");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Slugify {
    text: String,
}

impl Slugify {
    /// The slug of `text`.
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

command!(Slugify, "slugify", Slug, ReadOnly);

/// The result of [`Slugify`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Slug {
    /// The slug.
    pub slug: String,
}

// ---- entity/source ----

/// `entity/source`: the integration of each entity the user may read. Read with
/// [`EntitySourceInfo`], by entity id.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct EntitySource;

command!(
    EntitySource,
    "entity/source",
    BTreeMap<String, EntitySourceInfo>,
    ReadOnly
);

/// Where one entity of [`EntitySource`] comes from.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct EntitySourceInfo {
    /// The integration that made the entity, such as `hue` or `input_boolean`.
    pub domain: String,
}

// ---- manifest/list, manifest/get ----

/// `manifest/list`: the manifests of the loaded integrations, or of the ones named. Read with
/// [`Manifest`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ManifestList {
    #[serde(skip_serializing_if = "Option::is_none")]
    integrations: Option<Vec<String>>,
}

impl ManifestList {
    /// The manifests of every loaded integration.
    #[must_use]
    pub fn loaded() -> Self {
        Self::default()
    }

    /// The manifests of these integrations, loaded or not. One that does not exist is left out. An
    /// empty list is no list: the manifests of every loaded integration, as from Home Assistant.
    pub fn of(integrations: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            integrations: Some(integrations.into_iter().map(Into::into).collect()),
        }
    }
}

command!(ManifestList, "manifest/list", Vec<Manifest>, ReadOnly);

/// `manifest/get`: the manifest of one integration. Read with [`Manifest`]; one that does not
/// exist is refused with [`ErrorCode::NotFound`](crate::ErrorCode::NotFound).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManifestGet {
    integration: String,
}

impl ManifestGet {
    /// The manifest of `integration`, such as `hue`.
    pub fn new(integration: impl Into<String>) -> Self {
        Self {
            integration: integration.into(),
        }
    }
}

command!(ManifestGet, "manifest/get", Manifest, ReadOnly);

/// The `manifest.json` of an integration.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct Manifest {
    /// The domain, such as `hue`.
    pub domain: String,
    /// The name.
    #[serde(default)]
    pub name: Option<String>,
    /// The version (custom integrations only).
    #[serde(default)]
    pub version: Option<String>,
    /// The documentation URL.
    #[serde(default)]
    pub documentation: Option<String>,
    /// How it gets its data, such as `local_push`.
    #[serde(default)]
    pub iot_class: Option<String>,
    /// Whether it is built into Home Assistant (`true`) or a custom integration.
    #[serde(default)]
    pub is_built_in: Option<bool>,
    /// The keys this type does not name, as they came.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

// ---- integration/setup_info, integration/wait, integration/descriptions ----

/// `integration/setup_info`: how long each integration took to set up. Read with [`SetupTime`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct IntegrationSetupInfo;

command!(
    IntegrationSetupInfo,
    "integration/setup_info",
    Vec<SetupTime>,
    ReadOnly
);

/// One integration of [`IntegrationSetupInfo`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct SetupTime {
    /// The integration.
    pub domain: String,
    /// The seconds its setup took.
    pub seconds: f64,
}

/// `integration/wait`: waits until an integration has been set up, or its setup has failed or
/// was never started. Read with [`IntegrationWaited`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IntegrationWait {
    domain: String,
}

impl IntegrationWait {
    /// Waits for `domain`, such as `mqtt`.
    pub fn new(domain: impl Into<String>) -> Self {
        Self {
            domain: domain.into(),
        }
    }
}

command!(
    IntegrationWait,
    "integration/wait",
    IntegrationWaited,
    ReadOnly
);

/// The result of [`IntegrationWait`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct IntegrationWaited {
    /// Whether the integration is loaded.
    pub integration_loaded: bool,
}

/// `integration/descriptions`: the brands and integrations Home Assistant knows.
///
/// They are as the frontend shows them when adding an integration. The result is large and its
/// shape belongs to the frontend, so it is JSON, by key (`core`, `custom`).
///
/// Needs an **admin** token.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct IntegrationDescriptions;

command!(
    IntegrationDescriptions,
    "integration/descriptions",
    Map<String, Value>,
    ReadOnly
);
