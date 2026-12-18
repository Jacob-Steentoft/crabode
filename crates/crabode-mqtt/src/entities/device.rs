//! Devices whose entities are announced together, in one config: Home Assistant's
//! [device discovery](https://www.home-assistant.io/integrations/mqtt/#device-discovery-payload).

use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::base::valid_name;
use super::{
    BinarySensorBuilder, ButtonBuilder, ClimateBuilder, DeclareError, Device, Entities,
    NumberBuilder, RawEntity, Registry, SelectBuilder, SensorBuilder, SwitchBuilder, TextBuilder,
};
use crate::{PublishError, topic};

/// What Home Assistant takes on an old topic as "this entity moves to a device".
const MIGRATE: &[u8] = br#"{"migrate_discovery":true}"#;

/// The device that the components declared through a [`DeviceEntities`] belong to.
#[derive(Debug)]
pub(crate) struct Target {
    pub(crate) object_id: String,
    /// `<prefix>/device/<object_id>/config`.
    pub(crate) topic: String,
    /// `device` and `origin`: what the components share.
    root: Map<String, Value>,
    /// Components get the ids and topics they have as entities of their own.
    pub(crate) flat_ids: bool,
}

impl Target {
    /// The key of a component in the registry: the device's topic and the component's id.
    pub(crate) fn component_key(&self, object_id: &str) -> String {
        format!("{} {object_id}", self.topic)
    }

    fn component_id<'a>(&self, key: &'a str) -> Option<&'a str> {
        key.strip_prefix(self.topic.as_str())?.strip_prefix(' ')
    }

    /// The components of the device that are declared now.
    fn components(&self, registry: &Registry) -> Map<String, Value> {
        let start = self.component_key("");
        registry
            .entries
            .range(start.clone()..)
            .take_while(|(key, _)| key.starts_with(&start))
            .filter(|(_, entry)| entry.device.as_deref() == Some(self.topic.as_str()))
            .filter_map(|(key, entry)| {
                let config = serde_json::from_slice(entry.config.as_deref()?).ok()?;
                Some((self.component_id(key)?.to_owned(), config))
            })
            .collect()
    }

    /// The device's config with these components. `None` without any: then the device is
    /// removed.
    fn config(&self, components: Map<String, Value>) -> Option<Vec<u8>> {
        if components.is_empty() {
            return None;
        }
        let mut config = self.root.clone();
        config.insert("components".into(), Value::Object(components));
        serde_json::to_vec(&Value::Object(config)).ok()
    }
}

fn platform_of(config: &[u8]) -> Option<String> {
    let config: Value = serde_json::from_slice(config).ok()?;
    config.get("platform")?.as_str().map(str::to_owned)
}

/// A component's part of the device's config: its own config with the platform, and without
/// what the device has once for all.
pub(crate) fn component_config(
    component: &str,
    mut config: Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    for key in ["device", "dev", "origin", "o", "platform", "p"] {
        if config.contains_key(key) {
            return Err(format!(
                "a component of a device has no {key:?} of its own: the device's config has it"
            ));
        }
    }
    if !config.contains_key("unique_id")
        && !config.contains_key("uniq_id")
        && !matches!(component, "device_automation" | "tag")
    {
        return Err(format!(
            "a {component} that is a component of a device needs a unique id"
        ));
    }
    config.insert("platform".into(), Value::String(component.to_owned()));
    Ok(config)
}

/// The retained config on the entity's old topic, if it is this entity's: it was announced on
/// its own before it became a component.
async fn announced_alone(
    entities: &Entities,
    old_topic: &str,
    unique_id: &str,
) -> Result<Option<Map<String, Value>>, DeclareError> {
    let mut subscription = entities.shared.client.subscribe(old_topic).await?;
    let found = subscription.retained().await.into_iter().next_back();
    Ok(found.and_then(|message| {
        let config = serde_json::from_slice::<Map<String, Value>>(&message.payload).ok()?;
        let id = config.get("unique_id").or_else(|| config.get("uniq_id"))?;
        (id.as_str()? == unique_id).then_some(config)
    }))
}

impl Target {
    /// The old config with the device's mapping, for an entity that had none: Home Assistant
    /// moves only an entity that belongs to a device.
    fn with_device(&self, mut old: Map<String, Value>) -> Option<Vec<u8>> {
        if old.contains_key("device") || old.contains_key("dev") {
            return None;
        }
        old.insert("device".into(), self.root.get("device")?.clone());
        serde_json::to_vec(&Value::Object(old)).ok()
    }
}

/// Puts a component into its device's config and publishes the config, unless it is the one
/// that is out there. An entity that was announced on its own before moves into the device:
/// its old config with the device's mapping if it had none, `migrate_discovery` on its old
/// topic, the device's config, then the old topic cleared. Home Assistant keeps the entity (its
/// id, its settings and its history).
pub(crate) async fn declare_component(
    entities: &Entities,
    target: &Target,
    key: &str,
    unique_id: &str,
    payload: Vec<u8>,
    old_topic: &str,
) -> Result<(), DeclareError> {
    let shared = &entities.shared;
    let dry_run = entities.dry_run;
    let known = shared
        .registry(dry_run)
        .entries
        .get(key)
        .is_some_and(|entry| entry.config.is_some());
    let old = if known {
        None
    } else {
        announced_alone(entities, old_topic, unique_id).await?
    };
    let migrate = old.is_some();

    let _order = shared.device_lock.lock().await;
    let (previous, device_config) = {
        let mut registry = shared.registry(dry_run);
        let Some(entry) = registry.entries.get_mut(key) else {
            return Err(DeclareError::Invalid("the entity was removed".into()));
        };
        let platform = platform_of(&payload);
        if let Some(before) = entry.config.as_deref().map(platform_of)
            && before != platform
        {
            return Err(DeclareError::Invalid(format!(
                "the device {} has a {} {:?} already: remove() it first",
                target.topic,
                before.unwrap_or_default(),
                target.component_id(key).unwrap_or_default(),
            )));
        }
        let previous_component = entry.config.replace(payload);
        let device_config = target.config(target.components(&registry));
        if let Some(config) = &device_config
            && config.len() + target.topic.len() + 9 > 16 * 1024 * 1024
        {
            if let Some(entry) = registry.entries.get_mut(key) {
                entry.config = previous_component;
            }
            return Err(DeclareError::Invalid(
                "the device's config is too large".into(),
            ));
        }
        let device_entry = registry.entries.entry(target.topic.clone()).or_default();
        if device_entry.config == device_config {
            (None, None)
        } else {
            let previous_device =
                std::mem::replace(&mut device_entry.config, device_config.clone());
            (Some((previous_component, previous_device)), device_config)
        }
    };

    if migrate {
        tracing::info!(entity = unique_id, from = old_topic, to = %target.topic, "moving an entity into its device");
        if let Some(with_device) = old.and_then(|old| target.with_device(old)) {
            entities.send(old_topic, with_device).await?;
        }
        entities.send(old_topic, MIGRATE.to_vec()).await?;
    }
    if let (Some((previous_component, previous_device)), Some(config)) = (previous, device_config)
        && let Err(error) = entities.send_config(&target.topic, config).await
    {
        // What the program remembers must be what it sent.
        if error.not_sent() {
            let mut registry = shared.registry(dry_run);
            if let Some(entry) = registry.entries.get_mut(key) {
                entry.config = previous_component;
            }
            if let Some(entry) = registry.entries.get_mut(&target.topic) {
                entry.config = previous_device;
            }
        }
        return Err(error.into());
    }
    if migrate {
        entities.send(old_topic, Vec::new()).await?;
    }
    Ok(())
}

/// Takes a component out of its device: first the device's config with only the platform of
/// the component (which makes Home Assistant remove the entity), then the config without it.
/// The last component removes the device. Then the retained states are cleared.
pub(crate) async fn remove_component(
    entities: &Entities,
    target: &Target,
    key: &str,
) -> Result<(), PublishError> {
    let shared = &entities.shared;
    let dry_run = entities.dry_run;
    let _order = shared.device_lock.lock().await;
    let (stub, rest, states) = {
        let mut registry = shared.registry(dry_run);
        let Some(entry) = registry.entries.get_mut(key) else {
            return Ok(());
        };
        let Some(config) = entry.config.take() else {
            return Ok(());
        };
        let states: Vec<String> = std::mem::take(&mut entry.states).into_keys().collect();
        let mut components = target.components(&registry);
        let rest = target.config(components.clone());
        let stub = match (&rest, target.component_id(key)) {
            (Some(_), Some(id)) => {
                components.insert(
                    id.to_owned(),
                    json!({"platform": platform_of(&config).unwrap_or_default()}),
                );
                target.config(components)
            }
            _ => None,
        };
        registry
            .entries
            .entry(target.topic.clone())
            .or_default()
            .config = stub.clone().or_else(|| rest.clone());
        (stub, rest, states)
    };
    if let Some(stub) = stub {
        entities.send(&target.topic, stub).await?;
        if let Some(entry) = shared.registry(dry_run).entries.get_mut(&target.topic) {
            entry.config.clone_from(&rest);
        }
    }
    entities
        .send(&target.topic, rest.unwrap_or_default())
        .await?;
    for topic in states {
        entities.send(&topic, Vec::new()).await?;
    }
    Ok(())
}

/// The entities of one device, announced to Home Assistant together in one config on
/// `<prefix>/device/<object_id>/config`. From [`Entities::device`]; see
/// [Devices](super#devices).
///
/// It has the builders of [`Entities`]. What is declared through it is a component of the
/// device: its config goes into the device's, and the device's is published again whenever a
/// component is declared, changed or removed. Cloning is cheap; the clones are the same device.
///
/// ```
/// use crabode_mqtt::entities::{Device, Entities};
/// use crabode_mqtt::testing::FakeBroker;
/// use crabode_mqtt::Options;
///
/// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
/// # let broker = FakeBroker::new();
/// let entities = Entities::builder("porch-automations")
///     .start(broker.connector(), Options::new("porch-automations"))?;
/// let porch = entities.device("porch", Device::new("porch-automations-porch").name("Porch"))?;
/// let mode = porch.select("mode", ["auto", "on", "off"]).declare().await?;
/// let light = porch.sensor("light").unit_of_measurement("lx").declare().await?;
/// mode.set("auto").await?;
/// light.set(120.0).await?;
///
/// let config = broker.retained_json("homeassistant/device/porch/config").unwrap();
/// assert_eq!(config["device"]["name"], "Porch");
/// assert_eq!(config["components"]["mode"]["platform"], "select");
/// assert_eq!(config["components"]["light"]["platform"], "sensor");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # }).unwrap();
/// ```
#[derive(Clone, Debug)]
pub struct DeviceEntities {
    entities: Entities,
}

impl DeviceEntities {
    pub(crate) fn new(
        entities: &Entities,
        object_id: String,
        device: &Device,
    ) -> Result<Self, DeclareError> {
        let invalid = |text: String| Err(DeclareError::Invalid(text));
        if !valid_name(&object_id) {
            return invalid(format!(
                "the device's object id {object_id:?} may only have letters, digits, _ and -"
            ));
        }
        if let Err(reason) = device.validate() {
            return invalid(reason);
        }
        if device.has_child_device() {
            return invalid(
                "a device's config has no child device: declare the child's entities on a device of their own"
                    .into(),
            );
        }
        let shared = &entities.shared;
        let topic = format!("{}/device/{object_id}/config", shared.prefix);
        if !topic::is_valid_topic(&topic) {
            return invalid(format!("{topic:?} is not a valid discovery topic"));
        }
        let mut root = Map::new();
        root.insert("device".into(), device.to_json());
        root.insert("origin".into(), shared.origin.to_json());
        Ok(Self {
            entities: Entities {
                shared: Arc::clone(shared),
                dry_run: entities.dry_run,
                device: Some(Arc::new(Target {
                    object_id,
                    topic,
                    root,
                    flat_ids: false,
                })),
            },
        })
    }

    /// Gives the components the unique ids, entity ids and topics that the same entities have
    /// when they are declared on their own: without the device's object id in them.
    ///
    /// By default a component of the device `porch` with the object id `mode` gets the unique id
    /// `<base>_porch_mode`, the entity id `select.porch_mode` and the topics
    /// `<base>/porch/mode/...`, so that two devices can both have a `mode`. With `flat_ids` it
    /// gets `<base>_mode`, `select.mode` and `<base>/mode/...`, which is what an entity of its
    /// own had: Home Assistant keeps the history of an entity that moves onto a device when it
    /// keeps its unique id, and the program keeps listening to the topics it had. Settings
    /// made on the builder (`unique_id`, `state_topic`, ...) still win.
    ///
    /// The object ids of the components must then be different across the devices of the
    /// program, or two of them get the same unique id. Call it before declaring anything
    /// through the device.
    ///
    /// ```
    /// use crabode_mqtt::entities::{Device, Entities};
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::Options;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// let entities = Entities::builder("porch-automations")
    ///     .start(broker.connector(), Options::new("porch-automations"))?;
    /// let porch = entities
    ///     .device("porch", Device::new("porch-automations-porch"))?
    ///     .flat_ids();
    /// let mode = porch.select("mode", ["auto", "on"]).declare().await?;
    /// assert_eq!(mode.unique_id(), "porch-automations_mode");
    /// mode.set("auto").await?;
    /// assert!(broker.retained("porch-automations/mode/state").is_some());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    #[must_use]
    pub fn flat_ids(self) -> Self {
        let target = self.target();
        let flat = Target {
            object_id: target.object_id.clone(),
            topic: target.topic.clone(),
            root: target.root.clone(),
            flat_ids: true,
        };
        Self {
            entities: Entities {
                shared: Arc::clone(&self.entities.shared),
                dry_run: self.entities.dry_run,
                device: Some(Arc::new(flat)),
            },
        }
    }

    fn target(&self) -> &Target {
        self.entities
            .device
            .as_deref()
            .unwrap_or_else(|| unreachable!("a DeviceEntities has a device"))
    }

    /// The device's discovery topic, `<prefix>/device/<object_id>/config`.
    #[must_use]
    pub fn discovery_topic(&self) -> &str {
        &self.target().topic
    }

    /// Whether this device only logs what it would publish (it was made from a dry-run
    /// [`Entities`]).
    #[must_use]
    pub fn is_dry_run(&self) -> bool {
        self.entities.dry_run
    }

    /// A sensor: a text or a number that the program reports.
    pub fn sensor(&self, object_id: impl Into<String>) -> SensorBuilder {
        SensorBuilder::new(&self.entities, object_id.into())
    }

    /// A binary sensor: on or off, reported by the program.
    pub fn binary_sensor(&self, object_id: impl Into<String>) -> BinarySensorBuilder {
        BinarySensorBuilder::new(&self.entities, object_id.into())
    }

    /// A switch that Home Assistant can turn on and off.
    pub fn switch(&self, object_id: impl Into<String>) -> SwitchBuilder {
        SwitchBuilder::new(&self.entities, object_id.into())
    }

    /// A select with a fixed list of options.
    pub fn select<I, S>(&self, object_id: impl Into<String>, options: I) -> SelectBuilder
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        SelectBuilder::new(
            &self.entities,
            object_id.into(),
            options.into_iter().map(Into::into).collect(),
        )
    }

    /// A number that Home Assistant can set.
    pub fn number(&self, object_id: impl Into<String>) -> NumberBuilder {
        NumberBuilder::new(&self.entities, object_id.into())
    }

    /// A button that Home Assistant can press.
    pub fn button(&self, object_id: impl Into<String>) -> ButtonBuilder {
        ButtonBuilder::new(&self.entities, object_id.into())
    }

    /// A text that Home Assistant can set.
    pub fn text(&self, object_id: impl Into<String>) -> TextBuilder {
        TextBuilder::new(&self.entities, object_id.into())
    }

    /// A thermostat (a `climate` entity).
    pub fn climate(&self, object_id: impl Into<String>) -> ClimateBuilder {
        ClimateBuilder::new(&self.entities, object_id.into())
    }

    super::platform_builders!();

    fn view(&self) -> &Entities {
        &self.entities
    }

    /// A component of any platform with a config exactly as given, plus its `platform`. Like
    /// [`Entities::declare_raw`], nothing else is added, so the availability is yours to write;
    /// the device mapping and the origin are the device's.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`]. The config may not have a `device`, `origin` or `platform` of its
    /// own, and needs a `unique_id` unless it is a device trigger (`device_automation`) or a
    /// `tag`.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare_raw(
        &self,
        component: &str,
        object_id: &str,
        config: Value,
    ) -> Result<RawEntity, DeclareError> {
        self.entities
            .declare_raw(component, object_id, config)
            .await
    }

    /// Removes the device and every one of its components from Home Assistant: the empty
    /// retained config, then the retained states of the components are cleared. Their handles
    /// then fail to set a state; declaring a component again brings the device back.
    ///
    /// The config is cleared also when nothing was declared in this run, so this removes a
    /// device that an earlier run of the program left behind.
    ///
    /// # Errors
    ///
    /// [`PublishError::Closed`] when the client is closed.
    ///
    /// # Cancel safety
    ///
    /// Not fully cancel safe. The config is cleared first and the retained states after it; dropped
    /// in between, the states stay on the broker, and calling it again does not clear them (the
    /// entity is already gone).
    pub async fn remove(&self) -> Result<(), PublishError> {
        let target = self.target();
        let shared = &self.entities.shared;
        let dry_run = self.entities.dry_run;
        let _order = shared.device_lock.lock().await;
        let states: Vec<String> = {
            let mut registry = shared.registry(dry_run);
            let start = target.component_key("");
            let mut states = Vec::new();
            for (key, entry) in registry.entries.range_mut(start.clone()..) {
                if !key.starts_with(&start) {
                    break;
                }
                if entry.device.as_deref() == Some(target.topic.as_str()) {
                    entry.config = None;
                    states.extend(std::mem::take(&mut entry.states).into_keys());
                }
            }
            if let Some(entry) = registry.entries.get_mut(&target.topic) {
                entry.config = None;
            }
            states
        };
        self.entities.send(&target.topic, Vec::new()).await?;
        for topic in states {
            self.entities.send(&topic, Vec::new()).await?;
        }
        Ok(())
    }
}
