//! Things that happen rather than states: an event entity, and a device trigger.

use serde_json::{Map, Value, json};

use super::base::{Common, Core, Spec, common_settings};
use super::kinds::{handle_common, insert};
use super::{DeclareError, Device, Entities};
use crate::PublishError;

/// Builder of an [`Event`]. From [`Entities::event`].
///
/// An event entity shows the last thing that happened (a button pressed twice, a doorbell
/// rung) and when. The program publishes each one to the state topic as
/// `{"event_type": "...", ...}`, not retained: Home Assistant ignores a retained event.
#[derive(Debug, Clone)]
pub struct EventBuilder {
    entities: Entities,
    common: Common,
    event_types: Vec<String>,
    device_class: Option<String>,
}

impl EventBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String, event_types: Vec<String>) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            event_types,
            device_class: None,
        }
    }

    common_settings!();

    /// The topic the events are published to. Default: `<base>/<object_id>/event`.
    #[must_use]
    pub fn state_topic(mut self, topic: impl Into<String>) -> Self {
        self.common.state_topic = Some(topic.into());
        self
    }

    /// The device class (`button`, `doorbell` or `motion`).
    #[must_use]
    pub fn device_class(mut self, device_class: impl Into<String>) -> Self {
        self.device_class = Some(device_class.into());
        self
    }

    /// Announces the event entity to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] without event types, or for a `doorbell` without the event type
    /// `ring` (Home Assistant 2026.12 warns about one and says it stops working in 2027.4);
    /// otherwise see [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Event, DeclareError> {
        if self.event_types.is_empty() {
            return Err(DeclareError::Invalid(
                "an event entity needs at least one event type".into(),
            ));
        }
        if self.device_class.as_deref() == Some("doorbell")
            && !self.event_types.iter().any(|kind| kind == "ring")
        {
            return Err(DeclareError::Invalid(
                "a doorbell event entity needs the event type ring".into(),
            ));
        }
        let topic = self
            .common
            .state_topic
            .clone()
            .unwrap_or_else(|| self.entities.default_topic(&self.common.object_id, "event"));
        let mut config = Map::new();
        insert(&mut config, "state_topic", topic.clone());
        insert(&mut config, "event_types", json!(self.event_types));
        if let Some(value) = &self.device_class {
            insert(&mut config, "device_class", value.clone());
        }
        let declared = self
            .entities
            .declare_kind("event", self.common, config, vec![], vec![])
            .await?;
        Ok(Event {
            core: declared.core,
            topic,
            types: self.event_types,
        })
    }
}

/// An event entity. From [`EventBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Event {
    core: Core,
    topic: String,
    types: Vec<String>,
}

impl Event {
    handle_common!();

    /// Publishes that an event of this type happened, every time it is called (not retained,
    /// never left out as unchanged).
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a type the entity was not declared with; otherwise see
    /// [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The message is handed to the connection when the future first runs, so dropping
    /// it while it waits for the broker loses only the result: the message is still sent. It is not
    /// retained and not repeated after a reconnect.
    pub async fn trigger(&self, event_type: &str) -> Result<(), PublishError> {
        self.trigger_with(event_type, Map::new()).await
    }

    /// Like [`trigger`](Self::trigger), with attributes that Home Assistant shows with the
    /// event (`{"event_type": "press", "duration": 2}`). An `event_type` among them is
    /// replaced.
    ///
    /// # Errors
    ///
    /// See [`trigger`](Self::trigger).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The message is handed to the connection when the future first runs, so dropping
    /// it while it waits for the broker loses only the result: the message is still sent. It is not
    /// retained and not repeated after a reconnect.
    pub async fn trigger_with(
        &self,
        event_type: &str,
        mut attributes: Map<String, Value>,
    ) -> Result<(), PublishError> {
        if !self.types.iter().any(|known| known == event_type) {
            return Err(PublishError::Invalid(
                "not one of the event types of the entity",
            ));
        }
        attributes.insert("event_type".into(), Value::String(event_type.to_owned()));
        let payload = serde_json::to_vec(&Value::Object(attributes))
            .map_err(|_| PublishError::Invalid("the attributes are not JSON"))?;
        self.core.fire(&self.topic, payload).await
    }

    /// The event types.
    #[must_use]
    pub fn event_types(&self) -> &[String] {
        &self.types
    }

    /// The topic the events are published to.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.topic
    }
}

// ---------------------------------------------------------------------------------------
// Device trigger

/// Builder of a [`DeviceTrigger`]. From [`Entities::device_trigger`].
///
/// A device trigger is not an entity: it is something a device can do (`button_short_press` of
/// `button_1`) that an automation in Home Assistant can trigger on, chosen in the device's page.
/// It needs a device: [`device`](Self::device) for one of its own, or none on a
/// [`DeviceEntities`](super::DeviceEntities). When it happens, the program publishes the payload
/// to the topic (not retained). Several triggers may share a topic with different payloads.
#[derive(Debug, Clone)]
pub struct DeviceTriggerBuilder {
    entities: Entities,
    object_id: String,
    node_id: Option<String>,
    trigger_type: String,
    subtype: String,
    topic: Option<String>,
    payload: Option<String>,
    device: Option<Device>,
}

impl DeviceTriggerBuilder {
    pub(crate) fn new(
        entities: &Entities,
        object_id: String,
        trigger_type: String,
        subtype: String,
    ) -> Self {
        Self {
            entities: entities.clone(),
            object_id,
            node_id: None,
            trigger_type,
            subtype,
            topic: None,
            payload: None,
            device: None,
        }
    }

    /// The device the trigger belongs to, for a trigger of its own (one on a
    /// [`DeviceEntities`](super::DeviceEntities) has the device's).
    #[must_use]
    pub fn device(mut self, device: Device) -> Self {
        self.device = Some(device);
        self
    }

    /// The node id of the discovery topic, as for an entity.
    #[must_use]
    pub fn node_id(mut self, node_id: impl Into<String>) -> Self {
        self.node_id = Some(node_id.into());
        self
    }

    /// The topic the program publishes to when it happens. Default:
    /// `<base>/<object_id>/action`.
    #[must_use]
    pub fn topic(mut self, topic: impl Into<String>) -> Self {
        self.topic = Some(topic.into());
        self
    }

    /// The payload that means this trigger. Default: `<type>_<subtype>`.
    #[must_use]
    pub fn payload(mut self, payload: impl Into<String>) -> Self {
        self.payload = Some(payload.into());
        self
    }

    /// Announces the trigger to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for a trigger of its own without a device, a type or subtype
    /// that is empty, or an empty payload; otherwise see [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<DeviceTrigger, DeclareError> {
        let invalid = |text: &str| Err(DeclareError::Invalid(text.into()));
        if self.trigger_type.is_empty() || self.subtype.is_empty() {
            return invalid("a device trigger needs a type and a subtype");
        }
        let on_device = self.entities.device.is_some();
        if !on_device && self.device.is_none() {
            return invalid("a device trigger needs a device: give it .device(...)");
        }
        if let Some(device) = &self.device
            && let Err(reason) = device.validate()
        {
            return Err(DeclareError::Invalid(reason));
        }
        let topic = self
            .topic
            .clone()
            .unwrap_or_else(|| self.entities.default_topic(&self.object_id, "action"));
        let payload = self
            .payload
            .clone()
            .unwrap_or_else(|| format!("{}_{}", self.trigger_type, self.subtype));
        if payload.is_empty() {
            return invalid("the payload of a device trigger may not be empty");
        }
        if !crate::topic::is_valid_topic(&topic) {
            return Err(DeclareError::Invalid(format!(
                "{topic:?} is not a topic to publish to"
            )));
        }
        let mut config = Map::new();
        insert(&mut config, "automation_type", "trigger");
        insert(&mut config, "topic", topic.clone());
        insert(&mut config, "type", self.trigger_type.clone());
        insert(&mut config, "subtype", self.subtype.clone());
        insert(&mut config, "payload", payload.clone());
        if let Some(device) = &self.device {
            insert(&mut config, "device", device.to_json());
        }
        if !on_device {
            insert(&mut config, "origin", self.entities.shared.origin.to_json());
        }
        let mut common = Common::new(self.object_id);
        common.node_id = self.node_id;
        common.device = self.device;
        common.raw = true;
        let declared = self
            .entities
            .declare_spec(Spec {
                component: "device_automation".into(),
                common,
                config,
                state_topics: vec![],
                commands: vec![],
                attributes_topic: None,
            })
            .await?;
        Ok(DeviceTrigger {
            core: declared.core,
            topic,
            payload,
        })
    }
}

/// A device trigger. From [`DeviceTriggerBuilder::declare`].
#[derive(Debug, Clone)]
pub struct DeviceTrigger {
    core: Core,
    topic: String,
    payload: String,
}

impl DeviceTrigger {
    /// The object id of the discovery topic.
    #[must_use]
    pub fn object_id(&self) -> &str {
        &self.core.object_id
    }

    /// The topic the discovery config is published to.
    #[must_use]
    pub fn discovery_topic(&self) -> &str {
        &self.core.key
    }

    /// Publishes the payload to the topic: the trigger happened. Every call is sent.
    ///
    /// # Errors
    ///
    /// See [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The message is handed to the connection when the future first runs, so dropping
    /// it while it waits for the broker loses only the result: the message is still sent. It is not
    /// retained and not repeated after a reconnect.
    pub async fn fire(&self) -> Result<(), PublishError> {
        self.core
            .fire(&self.topic, self.payload.as_bytes().to_vec())
            .await
    }

    /// The topic the trigger is published to.
    #[must_use]
    pub fn topic(&self) -> &str {
        &self.topic
    }

    /// The payload that means this trigger.
    #[must_use]
    pub fn payload(&self) -> &str {
        &self.payload
    }

    /// Removes the trigger: publishes the empty retained config (or, on a device, takes it out
    /// of the device's config).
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
        self.core.remove().await
    }
}

/// Builder of a [`TagScanner`]. From [`Entities::tag_scanner`].
///
/// A tag scanner is not an entity: the program publishes the id of each tag it reads to the
/// scanner's topic (default `<base>/<object_id>/tag`), and Home Assistant fires `tag_scanned`
/// for it, with the scanner's device if it has one.
#[derive(Debug, Clone)]
pub struct TagScannerBuilder {
    entities: Entities,
    object_id: String,
    node_id: Option<String>,
    topic: Option<String>,
    device: Option<Device>,
}

impl TagScannerBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            object_id,
            node_id: None,
            topic: None,
            device: None,
        }
    }

    /// The device that reads the tags, for a scanner of its own (one on a
    /// [`DeviceEntities`](super::DeviceEntities) has the device's). Default: none.
    #[must_use]
    pub fn device(mut self, device: Device) -> Self {
        self.device = Some(device);
        self
    }

    /// The node id of the discovery topic, as for an entity.
    #[must_use]
    pub fn node_id(mut self, node_id: impl Into<String>) -> Self {
        self.node_id = Some(node_id.into());
        self
    }

    /// The topic the tag ids are published to. Default: `<base>/<object_id>/tag`.
    #[must_use]
    pub fn topic(mut self, topic: impl Into<String>) -> Self {
        self.topic = Some(topic.into());
        self
    }

    /// Announces the scanner to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for a topic that cannot be published to or a device that is
    /// not valid; otherwise see [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<TagScanner, DeclareError> {
        let on_device = self.entities.device.is_some();
        if let Some(device) = &self.device
            && let Err(reason) = device.validate()
        {
            return Err(DeclareError::Invalid(reason));
        }
        let topic = self
            .topic
            .clone()
            .unwrap_or_else(|| self.entities.default_topic(&self.object_id, "tag"));
        if !crate::topic::is_valid_topic(&topic) {
            return Err(DeclareError::Invalid(format!(
                "{topic:?} is not a topic to publish to"
            )));
        }
        let mut config = Map::new();
        insert(&mut config, "topic", topic.clone());
        if let Some(device) = &self.device {
            insert(&mut config, "device", device.to_json());
        }
        if !on_device {
            insert(&mut config, "origin", self.entities.shared.origin.to_json());
        }
        let mut common = Common::new(self.object_id);
        common.node_id = self.node_id;
        common.device = self.device;
        common.raw = true;
        let declared = self
            .entities
            .declare_spec(Spec {
                component: "tag".into(),
                common,
                config,
                state_topics: vec![],
                commands: vec![],
                attributes_topic: None,
            })
            .await?;
        Ok(TagScanner {
            core: declared.core,
            topic,
        })
    }
}

/// A tag scanner. From [`TagScannerBuilder::declare`].
#[derive(Debug, Clone)]
pub struct TagScanner {
    core: Core,
    topic: String,
}

impl TagScanner {
    /// The object id of the discovery topic.
    #[must_use]
    pub fn object_id(&self) -> &str {
        &self.core.object_id
    }

    /// The topic the discovery config is published to.
    #[must_use]
    pub fn discovery_topic(&self) -> &str {
        &self.core.key
    }

    /// Publishes the id of a tag that was read. Every call is sent.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for an empty id (Home Assistant ignores it); otherwise see
    /// [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The message is handed to the connection when the future first runs, so dropping
    /// it while it waits for the broker loses only the result: the message is still sent. It is not
    /// retained and not repeated after a reconnect.
    pub async fn scanned(&self, tag_id: &str) -> Result<(), PublishError> {
        if tag_id.trim().is_empty() {
            return Err(PublishError::Invalid("a tag id may not be empty"));
        }
        self.core
            .fire(&self.topic, tag_id.as_bytes().to_vec())
            .await
    }

    /// The topic the tag ids are published to.
    #[must_use]
    pub fn topic(&self) -> &str {
        &self.topic
    }

    /// Removes the scanner: publishes the empty retained config (or, on a device, takes it out
    /// of the device's config).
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
        self.core.remove().await
    }
}
