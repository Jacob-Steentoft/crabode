//! What every entity kind shares: the settings, the declaration, publishing state, the
//! stream of commands.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Map, Value};
use tokio::sync::{Mutex as AsyncMutex, mpsc};

use super::{DeclareError, Entities, Shared, retained};
use crate::topic;
use crate::{Message, PublishError, SubscribeError, Subscription};

/// A device that entities belong to. Entities that give the same identifiers are shown
/// together in Home Assistant.
///
/// ```
/// use crabode_mqtt::entities::Device;
///
/// let device = Device::new("porch-automations")
///     .name("Porch automations")
///     .manufacturer("Example")
///     .model("Controller")
///     .sw_version("1.2.0")
///     .suggested_area("Porch");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(clippy::struct_field_names)]
pub struct Device {
    identifiers: Vec<String>,
    name: Option<String>,
    manufacturer: Option<String>,
    model: Option<String>,
    sw_version: Option<String>,
    suggested_area: Option<String>,
    via_device: Option<String>,
}

impl Device {
    /// A device with one identifier (any text, unique among your devices).
    #[must_use]
    pub fn new(identifier: impl Into<String>) -> Self {
        Self {
            identifiers: vec![identifier.into()],
            name: None,
            manufacturer: None,
            model: None,
            sw_version: None,
            suggested_area: None,
            via_device: None,
        }
    }

    /// Another identifier of the same device.
    #[must_use]
    pub fn identifier(mut self, identifier: impl Into<String>) -> Self {
        self.identifiers.push(identifier.into());
        self
    }

    /// The name of the device.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The manufacturer.
    #[must_use]
    pub fn manufacturer(mut self, manufacturer: impl Into<String>) -> Self {
        self.manufacturer = Some(manufacturer.into());
        self
    }

    /// The model.
    #[must_use]
    pub fn model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// The software version.
    #[must_use]
    pub fn sw_version(mut self, version: impl Into<String>) -> Self {
        self.sw_version = Some(version.into());
        self
    }

    /// The area Home Assistant suggests for a new device (it does not move an existing one).
    #[must_use]
    pub fn suggested_area(mut self, area: impl Into<String>) -> Self {
        self.suggested_area = Some(area.into());
        self
    }

    /// An identifier of another device that this one is connected through.
    #[must_use]
    pub fn via_device(mut self, identifier: impl Into<String>) -> Self {
        self.via_device = Some(identifier.into());
        self
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert(
            "identifiers".into(),
            Value::Array(
                self.identifiers
                    .iter()
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
        for (key, value) in [
            ("name", &self.name),
            ("manufacturer", &self.manufacturer),
            ("model", &self.model),
            ("sw_version", &self.sw_version),
            ("suggested_area", &self.suggested_area),
            ("via_device", &self.via_device),
        ] {
            if let Some(value) = value {
                map.insert(key.into(), Value::String(value.clone()));
            }
        }
        Value::Object(map)
    }
}

/// How Home Assistant files an entity: `config` for something that configures the device,
/// `diagnostic` for something that says how it is doing. (Home Assistant allows only some
/// categories for some platforms, for example only `diagnostic` for a sensor; it ignores or
/// refuses the rest.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityCategory {
    /// A setting of the device.
    Config,
    /// A status of the device.
    Diagnostic,
}

impl EntityCategory {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Diagnostic => "diagnostic",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) enum Name {
    #[default]
    Default,
    Unnamed,
    Text(String),
}

#[derive(Debug, Clone, Default)]
pub(crate) enum EntityId {
    #[default]
    Default,
    None,
    Text(String),
}

#[derive(Debug, Clone, Default)]
pub(crate) enum Availability {
    #[default]
    Program,
    Topic(String),
    Never,
}

/// The settings every kind has.
#[derive(Debug, Clone)]
pub(crate) struct Common {
    pub(crate) object_id: String,
    pub(crate) node_id: Option<String>,
    pub(crate) name: Name,
    pub(crate) unique_id: Option<String>,
    pub(crate) entity_id: EntityId,
    pub(crate) icon: Option<String>,
    pub(crate) category: Option<EntityCategory>,
    pub(crate) enabled_by_default: bool,
    pub(crate) device: Option<Device>,
    #[expect(clippy::option_option)]
    pub(crate) attributes: Option<Option<String>>,
    pub(crate) state_topic: Option<String>,
    pub(crate) command_topic: Option<String>,
    pub(crate) availability: Availability,
    /// `None` removes the key.
    pub(crate) extra: Vec<(String, Option<Value>)>,
    /// A raw entity: the config is published as given.
    pub(crate) raw: bool,
}

impl Common {
    pub(crate) fn new(object_id: String) -> Self {
        Self {
            object_id,
            node_id: None,
            name: Name::Default,
            unique_id: None,
            entity_id: EntityId::Default,
            icon: None,
            category: None,
            enabled_by_default: true,
            device: None,
            attributes: None,
            state_topic: None,
            command_topic: None,
            availability: Availability::Program,
            extra: Vec::new(),
            raw: false,
        }
    }
}

/// Adds the settings that every kind has to a builder with a field `common: Common`.
macro_rules! common_settings {
    () => {
        /// The name Home Assistant shows. Default: the object id, with spaces and a capital
        /// (`porch_mode` is "Porch mode").
        #[must_use]
        pub fn name(mut self, name: impl Into<String>) -> Self {
            self.common.name = $crate::entities::base::Name::Text(name.into());
            self
        }

        /// No name of its own (`"name": null`): Home Assistant shows only the device's name.
        #[must_use]
        pub fn unnamed(mut self) -> Self {
            self.common.name = $crate::entities::base::Name::Unnamed;
            self
        }

        /// The unique id, by which Home Assistant knows the entity across restarts. Default:
        /// `<base>_<object_id>` (slashes of the base become `_`). Keep it when an existing
        /// entity is taken over, or its history is lost.
        #[must_use]
        pub fn unique_id(mut self, unique_id: impl Into<String>) -> Self {
            self.common.unique_id = Some(unique_id.into());
            self
        }

        /// The node id of the discovery topic
        /// (`<prefix>/<component>/<node_id>/<object_id>/config`). Default: none. Letters,
        /// digits, `_` and `-` only.
        #[must_use]
        pub fn node_id(mut self, node_id: impl Into<String>) -> Self {
            self.common.node_id = Some(node_id.into());
            self
        }

        /// The entity id Home Assistant suggests (`default_entity_id`), with the domain
        /// (`select.porch_mode`). Default: the platform and the object id.
        #[must_use]
        pub fn entity_id(mut self, entity_id: impl Into<String>) -> Self {
            self.common.entity_id = $crate::entities::base::EntityId::Text(entity_id.into());
            self
        }

        /// Writes no `default_entity_id` at all, so that Home Assistant makes the entity id
        /// from the name.
        #[must_use]
        pub fn no_entity_id(mut self) -> Self {
            self.common.entity_id = $crate::entities::base::EntityId::None;
            self
        }

        /// An icon, such as `mdi:lightbulb`.
        #[must_use]
        pub fn icon(mut self, icon: impl Into<String>) -> Self {
            self.common.icon = Some(icon.into());
            self
        }

        /// The category of the entity.
        #[must_use]
        pub fn entity_category(mut self, category: $crate::entities::EntityCategory) -> Self {
            self.common.category = Some(category);
            self
        }

        /// Whether Home Assistant enables the entity when it is new. Default: yes.
        #[must_use]
        pub fn enabled_by_default(mut self, enabled: bool) -> Self {
            self.common.enabled_by_default = enabled;
            self
        }

        /// The device the entity belongs to.
        #[must_use]
        pub fn device(mut self, device: $crate::entities::Device) -> Self {
            self.common.device = Some(device);
            self
        }

        /// Gives the entity attributes: JSON that `set_attributes` publishes to
        /// `<base>/<object_id>/attributes` (`json_attributes_topic`).
        #[must_use]
        pub fn attributes(mut self) -> Self {
            self.common.attributes = Some(None);
            self
        }

        /// Like [`attributes`](Self::attributes) with a topic of your own.
        #[must_use]
        pub fn attributes_topic(mut self, topic: impl Into<String>) -> Self {
            self.common.attributes = Some(Some(topic.into()));
            self
        }

        /// A topic of its own for the availability of this entity, instead of the one of the
        /// program. The program does not publish to it.
        #[must_use]
        pub fn availability_topic(mut self, topic: impl Into<String>) -> Self {
            self.common.availability = $crate::entities::base::Availability::Topic(topic.into());
            self
        }

        /// No availability: the entity is shown as available whatever the program does.
        /// For taking over an entity that never had one.
        #[must_use]
        pub fn no_availability(mut self) -> Self {
            self.common.availability = $crate::entities::base::Availability::Never;
            self
        }

        /// Adds a key to the config that the builder has no method for, or replaces the one
        /// it wrote. The value is JSON.
        #[must_use]
        pub fn config(mut self, key: impl Into<String>, value: serde_json::Value) -> Self {
            self.common.extra.push((key.into(), Some(value)));
            self
        }

        /// Leaves a key out of the config, one that the builder would write.
        #[must_use]
        pub fn without_config(mut self, key: impl Into<String>) -> Self {
            self.common.extra.push((key.into(), None));
            self
        }
    };
}
pub(crate) use common_settings;

/// The topic of the state, for the kinds that have one.
macro_rules! state_topic_setting {
    () => {
        /// The topic of the state. Default: `<base>/<object_id>/state`.
        #[must_use]
        pub fn state_topic(mut self, topic: impl Into<String>) -> Self {
            self.common.state_topic = Some(topic.into());
            self
        }
    };
}
pub(crate) use state_topic_setting;

/// The topic Home Assistant sends commands to; for the kinds that have one.
macro_rules! command_topic_setting {
    () => {
        /// The topic Home Assistant sends commands to. Default: `<base>/<object_id>/set`.
        #[must_use]
        pub fn command_topic(mut self, topic: impl Into<String>) -> Self {
            self.common.command_topic = Some(topic.into());
            self
        }
    };
}
pub(crate) use command_topic_setting;

/// What a kind asks of the declaration.
pub(crate) struct Spec {
    pub(crate) component: String,
    pub(crate) common: Common,
    /// The keys of the kind (its topics and settings).
    pub(crate) config: Map<String, Value>,
    /// Every topic the program publishes state to (restored from the broker at declare).
    pub(crate) state_topics: Vec<String>,
    /// The topics commands arrive on; the position is the slot.
    pub(crate) commands: Vec<String>,
    pub(crate) attributes_topic: Option<String>,
}

pub(crate) type CommandReceiver = Arc<AsyncMutex<mpsc::UnboundedReceiver<(usize, Message)>>>;

pub(crate) struct Declared {
    pub(crate) core: Core,
    pub(crate) commands: CommandReceiver,
}

/// Lets go of the entity when the last handle that has it is dropped.
pub(crate) struct Claim {
    shared: Arc<Shared>,
    dry_run: bool,
    key: String,
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut registry = self.shared.registry(self.dry_run);
        if let Some(entry) = registry.entries.get_mut(&self.key) {
            entry.claimed = false;
            if entry.config.is_none() && entry.states.is_empty() {
                registry.entries.remove(&self.key);
            }
        }
    }
}

/// The part of every handle that publishes.
#[derive(Clone)]
pub(crate) struct Core {
    pub(crate) entities: Entities,
    pub(crate) key: String,
    pub(crate) object_id: String,
    pub(crate) unique_id: String,
    pub(crate) attributes_topic: Option<String>,
    pub(crate) restored: Arc<BTreeMap<String, Vec<u8>>>,
    pub(crate) claim: Arc<Claim>,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Core")
            .field("topic", &self.key)
            .field("dry_run", &self.entities.dry_run)
            .finish_non_exhaustive()
    }
}

fn show(payload: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(payload)
}

const EXCERPT_CHARS: usize = 200;

/// The start of `text`, for a log line: whatever a peer sends must not make one without end.
fn excerpt(text: &str) -> String {
    match text.char_indices().nth(EXCERPT_CHARS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

impl Core {
    fn shared(&self) -> &Shared {
        &self.entities.shared
    }

    /// Publishes a state (retained, QoS 1), unless it is the one published last.
    pub(crate) async fn set(
        &self,
        topic: &str,
        payload: Vec<u8>,
        force: bool,
    ) -> Result<(), PublishError> {
        let dry_run = self.entities.dry_run;
        let previous = {
            let mut registry = self.shared().registry(dry_run);
            let Some(entry) = registry.entries.get_mut(&self.key) else {
                return Err(PublishError::Invalid("the entity was removed"));
            };
            if entry.config.is_none() {
                return Err(PublishError::Invalid("the entity was removed"));
            }
            let previous = entry.states.get(topic).cloned();
            if !force && previous.as_deref() == Some(payload.as_slice()) {
                return Ok(());
            }
            entry.states.insert(topic.to_string(), payload.clone());
            previous
        };
        if dry_run {
            tracing::info!(topic, payload = %show(&payload), retain = true, "dry run: MQTT message not published");
            return Ok(());
        }
        match self
            .shared()
            .client
            .publish(retained(topic, payload.clone()))
            .await
        {
            // A newer state took its place on its way: the broker will get that one.
            Ok(()) | Err(PublishError::Superseded) => Ok(()),
            Err(error) => {
                if error.not_sent() {
                    // What the program remembers must be what it sent. Unless a newer
                    // state has been set in the meantime.
                    let mut registry = self.shared().registry(dry_run);
                    if let Some(entry) = registry.entries.get_mut(&self.key)
                        && entry.states.get(topic) == Some(&payload)
                    {
                        match previous {
                            Some(previous) => entry.states.insert(topic.to_string(), previous),
                            None => entry.states.remove(topic),
                        };
                    }
                }
                Err(error)
            }
        }
    }

    pub(crate) async fn set_attributes(&self, attributes: &Value) -> Result<(), PublishError> {
        let Some(topic) = &self.attributes_topic else {
            return Err(PublishError::Invalid(
                "the entity was declared without attributes",
            ));
        };
        let payload = serde_json::to_vec(attributes)
            .map_err(|_| PublishError::Invalid("the attributes are not JSON"))?;
        self.set(topic, payload, false).await
    }

    /// Publishes the empty retained config, and then clears the retained state and attributes
    /// that were published (an entity that is gone must not come back with an old state if it
    /// is declared again).
    pub(crate) async fn remove(&self) -> Result<(), PublishError> {
        let dry_run = self.entities.dry_run;
        let topics: Vec<String> = {
            let mut registry = self.shared().registry(dry_run);
            match registry.entries.get_mut(&self.key) {
                Some(entry) => {
                    entry.config = None;
                    std::mem::take(&mut entry.states).into_keys().collect()
                }
                None => Vec::new(),
            }
        };
        for topic in std::iter::once(&self.key).chain(&topics) {
            if dry_run {
                tracing::info!(%topic, payload = "", retain = true, "dry run: MQTT message not published");
                continue;
            }
            match self
                .shared()
                .client
                .publish(retained(topic, Vec::new()))
                .await
            {
                Ok(()) | Err(PublishError::Superseded) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Publishes the last state of every topic again, whatever it was.
    pub(crate) async fn resend(&self) -> Result<(), PublishError> {
        let states = self
            .shared()
            .registry(self.entities.dry_run)
            .entries
            .get(&self.key)
            .map(|entry| entry.states.clone())
            .unwrap_or_default();
        for (topic, payload) in states {
            self.set(&topic, payload, true).await?;
        }
        Ok(())
    }

    pub(crate) fn restored(&self, topic: &str) -> Option<&[u8]> {
        self.restored.get(topic).map(Vec::as_slice)
    }
}

type Parse<C> = Arc<dyn Fn(usize, &Message) -> Result<C, String> + Send + Sync>;

/// The commands Home Assistant sends to an entity, as a stream of the kind's command type.
///
/// - [`next`](Self::next) waits for the next command. A message that cannot be read as a
///   command (a payload that is not text, not one of the options, not a number) is logged at
///   warn level and skipped: the stream never ends because of it.
/// - Clones share the stream: each command goes to one of them, whichever asks first.
/// - Commands are only read when someone calls `next`; unread ones wait in memory, so a
///   program that declares an entity that can be commanded and never reads its commands
///   keeps them (one small message per command).
/// - Holds the entity like a handle does: the entity can be declared again once the handle
///   and all its commands are gone.
pub struct Commands<C> {
    receiver: CommandReceiver,
    parse: Parse<C>,
    entity: Arc<str>,
    claim: Arc<Claim>,
}

impl<C> Clone for Commands<C> {
    fn clone(&self) -> Self {
        Self {
            receiver: Arc::clone(&self.receiver),
            parse: Arc::clone(&self.parse),
            entity: Arc::clone(&self.entity),
            claim: Arc::clone(&self.claim),
        }
    }
}

impl<C> std::fmt::Debug for Commands<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Commands")
            .field("entity", &self.entity)
            .finish_non_exhaustive()
    }
}

impl<C> Commands<C> {
    pub(crate) fn new(
        core: &Core,
        receiver: CommandReceiver,
        parse: impl Fn(usize, &Message) -> Result<C, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            receiver,
            parse: Arc::new(parse),
            entity: core.key.as_str().into(),
            claim: Arc::clone(&core.claim),
        }
    }

    /// The next command. `None` when the connection has been closed for good (the client was
    /// shut down or gave up).
    ///
    /// Cancel-safe.
    pub async fn next(&self) -> Option<C> {
        let mut receiver = self.receiver.lock().await;
        loop {
            let (slot, message) = receiver.recv().await?;
            match (self.parse)(slot, &message) {
                Ok(command) => return Some(command),
                Err(reason) => tracing::warn!(
                    entity = %self.entity,
                    topic = %message.topic,
                    payload = ?excerpt(&show(&message.payload)),
                    reason = %excerpt(&reason),
                    "skipping an MQTT command that cannot be read"
                ),
            }
        }
    }
}

/// Reads commands and applies each with `apply` until the stream ends or the client is
/// closed. A state that could not be published is logged and the next command is still taken.
pub(crate) async fn accept<C, F, Fut>(commands: &Commands<C>, apply: F)
where
    F: Fn(C) -> Fut,
    Fut: Future<Output = Result<(), PublishError>>,
{
    while let Some(command) = commands.next().await {
        match apply(command).await {
            Ok(()) => {}
            Err(PublishError::Closed) => return,
            Err(error) => {
                tracing::warn!(%error, "could not publish the state after a command");
            }
        }
    }
}

/// The payload of a command as trimmed text.
pub(crate) fn text(message: &Message) -> Result<&str, String> {
    message
        .payload_str()
        .map(str::trim)
        .ok_or_else(|| "the payload is not text".to_string())
}

/// Reads a finite number.
pub(crate) fn number(text: &str) -> Result<f64, String> {
    match text.parse::<f64>() {
        Ok(value) if value.is_finite() => Ok(value),
        _ => Err(format!("{text:?} is not a number")),
    }
}

/// A number as the plain text Home Assistant reads (`21`, `21.5`); not NaN or infinite.
pub(crate) fn number_payload(value: f64) -> Result<Vec<u8>, PublishError> {
    if value.is_finite() {
        Ok(value.to_string().into_bytes())
    } else {
        Err(PublishError::Invalid(
            "a number must not be NaN or infinite",
        ))
    }
}

fn valid_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl Entities {
    /// The declaration every kind goes through.
    pub(crate) async fn declare_spec(&self, spec: Spec) -> Result<Declared, DeclareError> {
        let shared = &self.shared;
        let common = &spec.common;
        let invalid = |text: String| Err(DeclareError::Invalid(text));
        if !valid_name(&spec.component) || !valid_name(&common.object_id) {
            return invalid(format!(
                "the component {:?} and the object id {:?} may only have letters, digits, _ and -",
                spec.component, common.object_id
            ));
        }
        if let Some(node) = &common.node_id
            && !valid_name(node)
        {
            return invalid(format!(
                "the node id {node:?} may only have letters, digits, _ and -"
            ));
        }
        for topic in spec.state_topics.iter().chain(spec.attributes_topic.iter()) {
            if !topic::is_valid_topic(topic) {
                return invalid(format!("{topic:?} is not a topic to publish to"));
            }
        }
        for topic in &spec.commands {
            // Home Assistant publishes to it: no wildcards.
            if !topic::is_valid_topic(topic) {
                return invalid(format!("{topic:?} is not a topic for commands"));
            }
        }

        let key = match &common.node_id {
            Some(node) => format!(
                "{}/{}/{node}/{}/config",
                shared.prefix, spec.component, common.object_id
            ),
            None => format!(
                "{}/{}/{}/config",
                shared.prefix, spec.component, common.object_id
            ),
        };
        if !topic::is_valid_topic(&key) {
            return invalid(format!("{key:?} is not a valid discovery topic"));
        }

        // The config.
        let config = if common.raw {
            spec.config.clone()
        } else {
            let mut config = self.common_config(common, &spec.component);
            config.extend(spec.config.clone());
            if let Some(topic) = &spec.attributes_topic {
                config.insert("json_attributes_topic".into(), Value::String(topic.clone()));
            }
            for (name, value) in &common.extra {
                match value {
                    Some(value) => config.insert(name.clone(), value.clone()),
                    None => config.remove(name),
                };
            }
            config
        };
        let unique_id = config
            .get("unique_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let payload = serde_json::to_vec(&Value::Object(config))
            .map_err(|error| DeclareError::Invalid(error.to_string()))?;
        if payload.len() + key.len() + 9 > 16 * 1024 * 1024 {
            return invalid("the config is too large".into());
        }

        // Taking the entity: only one live handle at a time.
        {
            let mut registry = shared.registry(self.dry_run);
            let entry = registry.entries.entry(key.clone()).or_default();
            if entry.claimed {
                return Err(DeclareError::AlreadyDeclared { topic: key });
            }
            entry.claimed = true;
        }
        let claim = Arc::new(Claim {
            shared: Arc::clone(shared),
            dry_run: self.dry_run,
            key: key.clone(),
        });

        // Commands: one stream per topic, merged. Subscribed before the config is published
        // so that no command is missed.
        let (sender, receiver) = mpsc::unbounded_channel();
        for (slot, topic) in spec.commands.iter().enumerate() {
            let subscription = shared.client.subscribe(topic.clone()).await?;
            tokio::spawn(forward(slot, subscription, sender.clone()));
        }
        drop(sender);

        // What was retained before: the program's own memory.
        let known = shared
            .registry(self.dry_run)
            .entries
            .get(&key)
            .map(|entry| entry.states.clone())
            .unwrap_or_default();
        let mut restored = BTreeMap::new();
        for topic in &spec.state_topics {
            if let Some(payload) = known.get(topic) {
                restored.insert(topic.clone(), payload.clone());
                continue;
            }
            let mut subscription = shared.client.subscribe(topic.clone()).await?;
            let batch = subscription.retained().await;
            if let Some(message) = batch.into_iter().next_back()
                && !message.payload.is_empty()
            {
                restored.insert(topic.clone(), message.payload);
            }
        }
        {
            let mut registry = shared.registry(self.dry_run);
            if let Some(entry) = registry.entries.get_mut(&key) {
                for (topic, payload) in &restored {
                    entry
                        .states
                        .entry(topic.clone())
                        .or_insert_with(|| payload.clone());
                }
            }
        }

        // The config, unless this is the same one that is out there.
        let previous = {
            let mut registry = shared.registry(self.dry_run);
            let entry = registry.entries.entry(key.clone()).or_default();
            if entry.config.as_deref() == Some(payload.as_slice()) {
                None
            } else {
                Some(entry.config.replace(payload.clone()))
            }
        };
        if let Some(previous) = previous {
            if self.dry_run {
                tracing::info!(topic = %key, payload = %show(&payload), retain = true, "dry run: MQTT message not published");
            } else {
                match shared.client.publish(retained(&key, payload)).await {
                    Ok(()) | Err(PublishError::Superseded) => {}
                    Err(error) => {
                        // What the program remembers must be what it sent.
                        if error.not_sent()
                            && let Some(entry) = shared.registry(false).entries.get_mut(&key)
                        {
                            entry.config = previous;
                        }
                        return Err(error.into());
                    }
                }
            }
        }

        Ok(Declared {
            core: Core {
                entities: self.clone(),
                key,
                object_id: common.object_id.clone(),
                unique_id,
                attributes_topic: spec.attributes_topic,
                restored: Arc::new(restored),
                claim,
            },
            commands: Arc::new(AsyncMutex::new(receiver)),
        })
    }
}

/// Moves what a subscription receives into the merged stream, until either end is gone.
async fn forward(
    slot: usize,
    mut subscription: Subscription,
    sender: mpsc::UnboundedSender<(usize, Message)>,
) {
    loop {
        tokio::select! {
            () = sender.closed() => return,
            message = subscription.next() => {
                let Some(message) = message else { return };
                // A retained command is what somebody left on the topic, not an order.
                if message.retain {
                    tracing::debug!(topic = %message.topic, "ignoring a retained MQTT command");
                    continue;
                }
                if sender.send((slot, message)).is_err() {
                    return;
                }
            }
        }
    }
}

/// An entity declared with [`Entities::declare_raw`]: publishes to any topic.
#[derive(Clone)]
pub struct RawEntity {
    core: Core,
}

impl std::fmt::Debug for RawEntity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawEntity")
            .field("topic", &self.core.key)
            .finish()
    }
}

impl RawEntity {
    pub(crate) fn new(core: Core) -> Self {
        Self { core }
    }

    /// The discovery topic of the entity.
    #[must_use]
    pub fn discovery_topic(&self) -> &str {
        &self.core.key
    }

    /// Publishes a payload to a topic, retained at QoS 1, unless it is what was published
    /// to that topic last.
    ///
    /// # Errors
    ///
    /// See [`PublishError`].
    pub async fn publish_state(
        &self,
        topic: &str,
        payload: impl Into<Vec<u8>>,
    ) -> Result<(), PublishError> {
        self.core.set(topic, payload.into(), false).await
    }

    /// Like [`publish_state`](Self::publish_state) and sends it even if it is the same.
    ///
    /// # Errors
    ///
    /// See [`PublishError`].
    pub async fn publish_state_forced(
        &self,
        topic: &str,
        payload: impl Into<Vec<u8>>,
    ) -> Result<(), PublishError> {
        self.core.set(topic, payload.into(), true).await
    }

    /// Subscribes to a topic of the entity. Not tied to the entity: dropping the stream
    /// unsubscribes.
    ///
    /// # Errors
    ///
    /// See [`SubscribeError`].
    pub async fn subscribe(&self, filter: &str) -> Result<Subscription, SubscribeError> {
        self.core.entities.shared.client.subscribe(filter).await
    }

    /// Removes the entity: publishes the empty retained config.
    ///
    /// # Errors
    ///
    /// See [`PublishError`].
    pub async fn remove(&self) -> Result<(), PublishError> {
        self.core.remove().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_excerpt_is_short() {
        assert_eq!(excerpt("on"), "on");
        let long = "é".repeat(1_000_000);
        let shown = excerpt(&long);
        assert_eq!(shown.chars().count(), EXCERPT_CHARS + 1);
        assert!(shown.starts_with("éé") && shown.ends_with('…'));
        assert_eq!(
            excerpt(&"a".repeat(EXCERPT_CHARS)).chars().count(),
            EXCERPT_CHARS
        );
    }
}
