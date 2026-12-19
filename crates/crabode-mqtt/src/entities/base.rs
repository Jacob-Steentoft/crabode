//! What every entity kind shares: the settings, the declaration, publishing state, the
//! stream of commands.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};

use futures_core::Stream;
use serde_json::{Map, Value};
use tokio::sync::Mutex as AsyncMutex;

use super::{DeclareError, Entities, Shared, retained};
use crate::topic;
use crate::{Lagged, Message, Publish, PublishError, SkipLagged, SubscribeError, Subscription};

/// A device that entities belong to. Entities that give the same identifiers (or connections)
/// are shown together in Home Assistant.
///
/// A device is known by at least one identifier or one connection, which the two constructors
/// ([`new`](Self::new), [`from_connection`](Self::from_connection)) require: there is no
/// device without either.
///
/// ```compile_fail
/// use crabode_mqtt::entities::Device;
///
/// let nameless = Device::default();
/// ```
///
/// ```
/// use crabode_mqtt::entities::Device;
///
/// let known = Device::from_connection("mac", "00:00:5e:00:53:01");
/// ```
///
/// ```
/// use crabode_mqtt::entities::{ChildDevice, Device};
///
/// let device = Device::new("porch-automations")
///     .name("Porch automations")
///     .manufacturer("Example")
///     .model("Controller")
///     .model_id("PC-1")
///     .serial_number("0001")
///     .hw_version("rev B")
///     .sw_version("1.2.0")
///     .configuration_url("https://example.com/porch")
///     .connection("mac", "00:00:5e:00:53:01")
///     .suggested_area("Porch");
///
/// let outlet = Device::new("power-strip")
///     .name("Power strip")
///     .child_device(ChildDevice::new("power-strip-outlet-1").name("Outlet 1"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(clippy::struct_field_names)]
pub struct Device {
    identifiers: Vec<String>,
    connections: Vec<(String, String)>,
    name: Option<String>,
    manufacturer: Option<String>,
    model: Option<String>,
    model_id: Option<String>,
    serial_number: Option<String>,
    hw_version: Option<String>,
    sw_version: Option<String>,
    configuration_url: Option<String>,
    suggested_area: Option<String>,
    via_device: Option<String>,
    child_device: Option<ChildDevice>,
}

/// A part of a device, such as one outlet of a power strip, with a name and entities of its own.
///
/// It takes the area of its parent and goes with it. Set with [`Device::child_device`]; an
/// entity that has a child device needs a unique id, which every typed entity has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildDevice {
    identifiers: Vec<String>,
    name: Option<String>,
}

impl ChildDevice {
    /// A child device with one identifier (any text, unique among your devices).
    #[must_use]
    pub fn new(identifier: impl Into<String>) -> Self {
        Self {
            identifiers: vec![identifier.into()],
            name: None,
        }
    }

    /// Another identifier of the same child device.
    #[must_use]
    pub fn identifier(mut self, identifier: impl Into<String>) -> Self {
        self.identifiers.push(identifier.into());
        self
    }

    /// The name of the child device.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("identifiers".into(), strings(&self.identifiers));
        if let Some(name) = &self.name {
            map.insert("name".into(), Value::String(name.clone()));
        }
        Value::Object(map)
    }
}

fn strings(list: &[String]) -> Value {
    Value::Array(list.iter().cloned().map(Value::String).collect())
}

impl Device {
    fn empty() -> Self {
        Self {
            identifiers: Vec::new(),
            connections: Vec::new(),
            name: None,
            manufacturer: None,
            model: None,
            model_id: None,
            serial_number: None,
            hw_version: None,
            sw_version: None,
            configuration_url: None,
            suggested_area: None,
            via_device: None,
            child_device: None,
        }
    }

    /// A device with one identifier (any text, unique among your devices).
    #[must_use]
    pub fn new(identifier: impl Into<String>) -> Self {
        Self {
            identifiers: vec![identifier.into()],
            ..Self::empty()
        }
    }

    /// A device known by a connection only, such as `("mac", "00:00:5e:00:53:01")`.
    #[must_use]
    pub fn from_connection(kind: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            connections: vec![(kind.into(), value.into())],
            ..Self::empty()
        }
    }

    /// Another identifier of the same device.
    #[must_use]
    pub fn identifier(mut self, identifier: impl Into<String>) -> Self {
        self.identifiers.push(identifier.into());
        self
    }

    /// A connection of the device to the outside world: a type (`mac`, `zigbee`, ...) and an
    /// identifier. Entities that share a connection share the device.
    #[must_use]
    pub fn connection(mut self, kind: impl Into<String>, value: impl Into<String>) -> Self {
        self.connections.push((kind.into(), value.into()));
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

    /// The model identifier.
    #[must_use]
    pub fn model_id(mut self, model_id: impl Into<String>) -> Self {
        self.model_id = Some(model_id.into());
        self
    }

    /// The serial number.
    #[must_use]
    pub fn serial_number(mut self, serial_number: impl Into<String>) -> Self {
        self.serial_number = Some(serial_number.into());
        self
    }

    /// The hardware version.
    #[must_use]
    pub fn hw_version(mut self, version: impl Into<String>) -> Self {
        self.hw_version = Some(version.into());
        self
    }

    /// The software (firmware) version.
    #[must_use]
    pub fn sw_version(mut self, version: impl Into<String>) -> Self {
        self.sw_version = Some(version.into());
        self
    }

    /// A link to the web page that manages the device: an `http://`, `https://` or internal
    /// `homeassistant://` URL with a host, as Home Assistant accepts it. Anything else is refused
    /// when an entity is declared.
    #[must_use]
    pub fn configuration_url(mut self, url: impl Into<String>) -> Self {
        self.configuration_url = Some(url.into());
        self
    }

    /// The area Home Assistant suggests for a new device (it does not move an existing one).
    #[must_use]
    pub fn suggested_area(mut self, area: impl Into<String>) -> Self {
        self.suggested_area = Some(area.into());
        self
    }

    /// An identifier of another device that routes messages between this one and Home
    /// Assistant, like a hub or a bridge. For a part of a physical device use
    /// [`child_device`](Self::child_device).
    #[must_use]
    pub fn via_device(mut self, identifier: impl Into<String>) -> Self {
        self.via_device = Some(identifier.into());
        self
    }

    /// Links the entity to a part of this device; this device is then its parent.
    #[must_use]
    pub fn child_device(mut self, child: ChildDevice) -> Self {
        self.child_device = Some(child);
        self
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        match &self.configuration_url {
            Some(url) => configuration_url("the configuration URL", url),
            None => Ok(()),
        }
    }

    pub(crate) fn has_child_device(&self) -> bool {
        self.child_device.is_some()
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut map = Map::new();
        if !self.identifiers.is_empty() {
            map.insert("identifiers".into(), strings(&self.identifiers));
        }
        if !self.connections.is_empty() {
            map.insert(
                "connections".into(),
                Value::Array(
                    self.connections
                        .iter()
                        .map(|(kind, value)| {
                            Value::Array(vec![
                                Value::String(kind.clone()),
                                Value::String(value.clone()),
                            ])
                        })
                        .collect(),
                ),
            );
        }
        for (key, value) in [
            ("name", &self.name),
            ("manufacturer", &self.manufacturer),
            ("model", &self.model),
            ("model_id", &self.model_id),
            ("serial_number", &self.serial_number),
            ("hw_version", &self.hw_version),
            ("sw_version", &self.sw_version),
            ("configuration_url", &self.configuration_url),
            ("suggested_area", &self.suggested_area),
            ("via_device", &self.via_device),
        ] {
            if let Some(value) = value {
                map.insert(key.into(), Value::String(value.clone()));
            }
        }
        if let Some(child) = &self.child_device {
            map.insert("child_device".into(), child.to_json());
        }
        Value::Object(map)
    }
}

/// What the program tells Home Assistant about itself, shown in the log when an entity is
/// discovered or changed (`origin` in the discovery config).
///
/// ```
/// use crabode_mqtt::entities::Origin;
///
/// let origin = Origin::new("porch-automations")
///     .sw_version("1.2.0")
///     .support_url("https://example.com/porch/support");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    name: String,
    sw_version: Option<String>,
    support_url: Option<String>,
}

impl Origin {
    /// An origin with the name of the program. Without an `Origin`, the name is the base
    /// topic.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            sw_version: None,
            support_url: None,
        }
    }

    /// The version of the program.
    #[must_use]
    pub fn sw_version(mut self, version: impl Into<String>) -> Self {
        self.sw_version = Some(version.into());
        self
    }

    /// A web page where the program is supported: an `http://`, `https://` or `homeassistant://`
    /// URL with a host, as Home Assistant accepts it. Anything else is refused when the origin
    /// is given to [`EntitiesBuilder::origin`](crate::entities::EntitiesBuilder::origin).
    #[must_use]
    pub fn support_url(mut self, url: impl Into<String>) -> Self {
        self.support_url = Some(url.into());
        self
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.name.is_empty() {
            return Err("the origin needs a name".into());
        }
        match &self.support_url {
            Some(url) => configuration_url("the support URL", url),
            None => Ok(()),
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("name".into(), Value::String(self.name.clone()));
        if let Some(version) = &self.sw_version {
            map.insert("sw_version".into(), Value::String(version.clone()));
        }
        if let Some(url) = &self.support_url {
            map.insert("support_url".into(), Value::String(url.clone()));
        }
        Value::Object(map)
    }
}

/// A URL as Home Assistant's `cv.configuration_url` accepts it (Core 2026.12.2): after trimming,
/// no control characters, the scheme `http`, `https` or `homeassistant` in any case, a host
/// without white space, and a port that is a number up to 65535.
pub(crate) fn configuration_url(what: &str, url: &str) -> Result<(), String> {
    let bad = || {
        format!("{what} {url:?} must be an http://, https:// or homeassistant:// URL with a host")
    };
    let url = url.trim();
    if url.chars().any(char::is_control) {
        return Err(bad());
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(bad());
    };
    if !["http", "https", "homeassistant"]
        .iter()
        .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
    {
        return Err(bad());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_and_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let (host, port) = match host_and_port.strip_prefix('[') {
        Some(inner) => match inner.split_once(']') {
            Some((host, after)) => (host, after.strip_prefix(':')),
            None => return Err(bad()),
        },
        None => match host_and_port.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_and_port, None),
        },
    };
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err(bad());
    }
    if let Some(port) = port
        && !port.is_empty()
        && !(port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok())
    {
        return Err(bad());
    }
    Ok(())
}

/// When an entity with several availability topics counts as available (`availability_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AvailabilityMode {
    /// Every topic must have said available.
    All,
    /// At least one topic must have said available.
    Any,
    /// The last thing any topic said decides. Home Assistant's default.
    Latest,
}

impl AvailabilityMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Any => "any",
            Self::Latest => "latest",
        }
    }
}

/// A topic that says whether an entity is available, with its own payloads and template.
/// Part of [`AvailabilitySource`]; see `availability_sources` on the entity builders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailabilityTopic {
    topic: String,
    payloads: Option<(String, String)>,
    value_template: Option<String>,
}

impl AvailabilityTopic {
    /// A topic with Home Assistant's payloads `online` and `offline`.
    #[must_use]
    pub fn new(topic: impl Into<String>) -> Self {
        Self {
            topic: topic.into(),
            payloads: None,
            value_template: None,
        }
    }

    /// The payloads that mean available and not available.
    #[must_use]
    pub fn payloads(
        mut self,
        available: impl Into<String>,
        not_available: impl Into<String>,
    ) -> Self {
        self.payloads = Some((available.into(), not_available.into()));
        self
    }

    /// A template that extracts the availability from the payload.
    #[must_use]
    pub fn value_template(mut self, template: impl Into<String>) -> Self {
        self.value_template = Some(template.into());
        self
    }
}

/// One entry of an entity's availability list: the availability topic of the program itself
/// ([`program`](Self::program)), or a topic of your own ([`AvailabilityTopic`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailabilitySource(SourceKind);

#[derive(Debug, Clone, PartialEq, Eq)]
enum SourceKind {
    Program,
    Topic(AvailabilityTopic),
}

impl AvailabilitySource {
    /// The availability of the program (`<base>/status` unless set otherwise, with the
    /// payloads of the program).
    #[must_use]
    pub fn program() -> Self {
        Self(SourceKind::Program)
    }
}

impl From<AvailabilityTopic> for AvailabilitySource {
    fn from(topic: AvailabilityTopic) -> Self {
        Self(SourceKind::Topic(topic))
    }
}

impl AvailabilitySource {
    pub(crate) fn to_json(&self, shared: &Shared) -> Value {
        let mut map = Map::new();
        match &self.0 {
            SourceKind::Program => {
                map.insert(
                    "topic".into(),
                    Value::String(shared.availability_topic.clone()),
                );
                if shared.online != "online" {
                    map.insert(
                        "payload_available".into(),
                        Value::String(shared.online.clone()),
                    );
                }
                if shared.offline != "offline" {
                    map.insert(
                        "payload_not_available".into(),
                        Value::String(shared.offline.clone()),
                    );
                }
            }
            SourceKind::Topic(source) => {
                map.insert("topic".into(), Value::String(source.topic.clone()));
                if let Some((available, not_available)) = &source.payloads {
                    map.insert("payload_available".into(), Value::String(available.clone()));
                    map.insert(
                        "payload_not_available".into(),
                        Value::String(not_available.clone()),
                    );
                }
                if let Some(template) = &source.value_template {
                    map.insert("value_template".into(), Value::String(template.clone()));
                }
            }
        }
        Value::Object(map)
    }

    pub(crate) fn topic<'a>(&'a self, shared: &'a Shared) -> &'a str {
        match &self.0 {
            SourceKind::Program => &shared.availability_topic,
            SourceKind::Topic(source) => &source.topic,
        }
    }
}

/// How Home Assistant files an entity: `config` for something that configures the device,
/// `diagnostic` for something that says how it is doing.
///
/// Home Assistant allows only some categories for some platforms, for example only `diagnostic`
/// for a sensor; it ignores or refuses the rest.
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
    Sources(AvailabilityMode, Vec<AvailabilitySource>),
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

        /// Several availability topics (`availability` and `availability_mode`) instead of one:
        /// the availability of the program ([`crate::entities::AvailabilitySource::program`]) and/or topics of
        /// your own ([`crate::entities::AvailabilityTopic`]), and when the entity counts as available. Replaces
        /// [`availability_topic`](Self::availability_topic) and
        /// [`no_availability`](Self::no_availability); the last of the three called wins.
        #[must_use]
        pub fn availability_sources<I, S>(
            mut self,
            mode: $crate::entities::AvailabilityMode,
            sources: I,
        ) -> Self
        where
            I: IntoIterator<Item = S>,
            S: Into<$crate::entities::AvailabilitySource>,
        {
            self.common.availability = $crate::entities::base::Availability::Sources(
                mode,
                sources.into_iter().map(Into::into).collect(),
            );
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

/// The commands of one entity, merged from its command topics, with the gaps of each.
pub(crate) type CommandReceiver = Arc<AsyncMutex<crabode_queue::Receiver<Forwarded>>>;
type Forwarded = Result<(usize, Message), Lagged>;

pub(crate) struct Declared {
    pub(crate) core: Core,
    pub(crate) commands: CommandReceiver,
}

/// Lets go of the entity when the last handle that has it is dropped.
pub(crate) struct Claim {
    shared: Arc<Shared>,
    dry_run: bool,
    key: String,
    /// The platform and unique id that this entity holds, if it has a unique id.
    unique: Option<(String, String)>,
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut registry = self.shared.registry(self.dry_run);
        if let Some(unique) = &self.unique
            && registry.unique_ids.get(unique) == Some(&self.key)
        {
            registry.unique_ids.remove(unique);
        }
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

fn show(payload: &[u8]) -> Cow<'_, str> {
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
        if let Some(target) = &self.entities.device {
            return super::device::remove_component(&self.entities, target, &self.key).await;
        }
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

    /// Publishes a message that is news, not state: not retained (QoS 1), not remembered and
    /// not sent again after a reconnect.
    pub(crate) async fn fire(&self, topic: &str, payload: Vec<u8>) -> Result<(), PublishError> {
        let removed = self
            .shared()
            .registry(self.entities.dry_run)
            .entries
            .get(&self.key)
            .is_none_or(|entry| entry.config.is_none());
        if removed {
            return Err(PublishError::Invalid("the entity was removed"));
        }
        if self.entities.dry_run {
            tracing::info!(topic, payload = %show(&payload), retain = false, "dry run: MQTT message not published");
            return Ok(());
        }
        self.shared()
            .client
            .publish(Publish::new(topic, payload).qos(crate::QoS::AtLeastOnce))
            .await
    }

    /// The payload published last on a state topic, if any.
    pub(crate) fn last(&self, topic: &str) -> Option<Vec<u8>> {
        self.shared()
            .registry(self.entities.dry_run)
            .entries
            .get(&self.key)
            .and_then(|entry| entry.states.get(topic).cloned())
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
/// - Commands are only read when someone calls `next`; unread ones wait in memory, up to the
///   [`queue_limit`](crate::Options::queue_limit) of the client. A reader that is that far
///   behind gets one [`Lagged`] with the number of commands that were dropped, then the
///   commands after them.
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

    /// The next command, `Err` where commands were dropped because nobody read them in time,
    /// or `None` when the connection has been closed for good (the client was shut down or
    /// gave up).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: a command is taken from the stream only when the future returns it. Clones
    /// wait for each other: a dropped future gives up its place in the line.
    pub async fn next(&self) -> Option<Result<C, Lagged>> {
        let mut receiver = self.receiver.lock().await;
        loop {
            let (slot, message) = match receiver.recv().await? {
                Ok(Ok(command)) => command,
                Ok(Err(lagged)) | Err(lagged) => return Some(Err(lagged)),
            };
            match (self.parse)(slot, &message) {
                Ok(command) => return Some(Ok(command)),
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

impl<C: Send + 'static> Commands<C> {
    /// These commands as a [`Stream`], for the stream combinators and `select!` loops.
    /// Clones of the [`Commands`] still share the commands with it.
    pub fn into_stream(self) -> CommandStream<C> {
        CommandStream {
            commands: self,
            pending: None,
        }
    }

    /// These commands without the gaps: a [`Lagged`] is logged as a warning that says `what`
    /// was missed, and skipped. For a program that cannot do anything about a gap. See
    /// [`SkipLagged`].
    pub fn skip_lagged(self, what: impl Into<Cow<'static, str>>) -> SkipLagged<CommandStream<C>> {
        SkipLagged::new(self.into_stream(), what)
    }
}

type NextCommand<C> = Pin<Box<dyn Future<Output = Option<Result<C, Lagged>>> + Send>>;

/// [`Commands`] as a [`Stream`]: what [`Commands::into_stream`] returns.
///
/// Each item is what [`Commands::next`] returns. Dropping the stream while it waits loses no
/// command.
#[must_use = "streams do nothing unless polled"]
pub struct CommandStream<C> {
    commands: Commands<C>,
    pending: Option<NextCommand<C>>,
}

impl<C> CommandStream<C> {
    /// The commands this stream reads.
    pub fn commands(&self) -> &Commands<C> {
        &self.commands
    }
}

impl<C> std::fmt::Debug for CommandStream<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandStream")
            .field("entity", &self.commands.entity)
            .finish_non_exhaustive()
    }
}

impl<C: Send + 'static> Stream for CommandStream<C> {
    type Item = Result<C, Lagged>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        let pending = this.pending.get_or_insert_with(|| {
            let commands = this.commands.clone();
            Box::pin(async move { commands.next().await })
        });
        let item = ready!(pending.as_mut().poll(cx));
        this.pending = None;
        Poll::Ready(item)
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
        let command = match command {
            Ok(command) => command,
            Err(lagged) => {
                tracing::warn!(entity = %commands.entity, %lagged, "MQTT commands were dropped");
                continue;
            }
        };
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

pub(crate) fn valid_name(text: &str) -> bool {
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
        if let Some(target) = &self.device
            && common.device.is_some()
        {
            return invalid(format!(
                "{:?} is a component of the device {}, which has the device mapping: leave out .device()",
                common.object_id, target.topic
            ));
        }
        if !common.raw {
            if let Some(device) = &common.device
                && let Err(reason) = device.validate()
            {
                return invalid(reason);
            }
            if let Availability::Sources(_, sources) = &common.availability {
                if sources.is_empty() {
                    return invalid("the list of availability topics is empty".into());
                }
                for source in sources {
                    let topic = source.topic(shared);
                    if !topic::is_valid_topic(topic) {
                        return invalid(format!(
                            "{topic:?} is not an availability topic to subscribe to"
                        ));
                    }
                }
            }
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

        // For a component of a device: where its config was before it moved into the device.
        let single_topic = match &common.node_id {
            Some(node) => format!(
                "{}/{}/{node}/{}/config",
                shared.prefix, spec.component, common.object_id
            ),
            None => format!(
                "{}/{}/{}/config",
                shared.prefix, spec.component, common.object_id
            ),
        };
        if !topic::is_valid_topic(&single_topic) {
            return invalid(format!("{single_topic:?} is not a valid discovery topic"));
        }
        let key = match &self.device {
            Some(target) => target.component_key(&common.object_id),
            None => single_topic.clone(),
        };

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
        let config = match &self.device {
            Some(_) => super::device::component_config(&spec.component, config)
                .map_err(DeclareError::Invalid)?,
            None => config,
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

        // Taking the entity: only one live handle at a time, and one live entity per unique id
        // (Home Assistant ignores a second entity of the platform with a unique id in use).
        let unique = (!unique_id.is_empty()).then(|| (spec.component.clone(), unique_id.clone()));
        {
            let mut registry = shared.registry(self.dry_run);
            if registry
                .entries
                .get(&key)
                .is_some_and(|entry| entry.claimed)
            {
                return Err(DeclareError::AlreadyDeclared { topic: key });
            }
            if let Some(unique) = &unique
                && let Some(holder) = registry.unique_ids.get(unique)
            {
                return invalid(format!(
                    "the unique id {:?} of the {} {:?} is in use by {holder}: give one of them another \
                     object id or unique id",
                    unique.1, unique.0, common.object_id
                ));
            }
            if let Some(unique) = &unique {
                registry.unique_ids.insert(unique.clone(), key.clone());
            }
            let entry = registry.entries.entry(key.clone()).or_default();
            entry.claimed = true;
            entry.device = self.device.as_ref().map(|target| target.topic.clone());
        }
        if !self.dry_run {
            shared.follow_birth();
        }
        let claim = Arc::new(Claim {
            shared: Arc::clone(shared),
            dry_run: self.dry_run,
            key: key.clone(),
            unique,
        });

        // Commands: one stream per topic, merged. Subscribed before the config is published
        // so that no command is missed.
        let (sender, receiver) = crabode_queue::channel(shared.client.queue_limit());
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

        if let Some(target) = &self.device {
            super::device::declare_component(
                self,
                target,
                &key,
                &unique_id,
                payload,
                &single_topic,
            )
            .await?;
        } else {
            self.publish_config(&key, payload).await?;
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

    /// Publishes the config of an entity of its own, unless it is the one that is out there.
    async fn publish_config(&self, key: &str, payload: Vec<u8>) -> Result<(), DeclareError> {
        let shared = &self.shared;
        let previous = {
            let mut registry = shared.registry(self.dry_run);
            let entry = registry.entries.entry(key.to_owned()).or_default();
            if entry.config.as_deref() == Some(payload.as_slice()) {
                None
            } else {
                Some(entry.config.replace(payload.clone()))
            }
        };
        if let Some(previous) = previous
            && let Err(error) = self.send_config(key, payload).await
        {
            // What the program remembers must be what it sent.
            if error.not_sent()
                && let Some(entry) = shared.registry(self.dry_run).entries.get_mut(key)
            {
                entry.config = previous;
            }
            return Err(error.into());
        }
        Ok(())
    }

    /// Publishes a config. When the connection ends before the broker has answered, the
    /// config is in the registry, and the next connection publishes it again: this waits for
    /// that connection, and a declaration that gets it has worked. A client that closes
    /// instead publishes nothing again, so that is [`PublishError::Closed`].
    pub(crate) async fn send_config(
        &self,
        topic: &str,
        payload: Vec<u8>,
    ) -> Result<(), PublishError> {
        match self.send(topic, payload).await {
            Err(PublishError::OutcomeUnknown) => self
                .shared
                .client
                .wait_connected()
                .await
                .map_err(|_| PublishError::Closed),
            other => other,
        }
    }

    /// Publishes a retained QoS 1 message, or logs it in dry run. A message that a newer one on
    /// the same topic took the place of has done its job.
    pub(crate) async fn send(&self, topic: &str, payload: Vec<u8>) -> Result<(), PublishError> {
        if self.dry_run {
            tracing::info!(%topic, payload = %show(&payload), retain = true, "dry run: MQTT message not published");
            return Ok(());
        }
        match self.shared.client.publish(retained(topic, payload)).await {
            Ok(()) | Err(PublishError::Superseded) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// Moves what a subscription receives into the merged stream, until either end is gone.
async fn forward(
    slot: usize,
    mut subscription: Subscription,
    sender: crabode_queue::Sender<Forwarded>,
) {
    loop {
        let message = tokio::select! {
            // The entity is gone: dropping the subscription unsubscribes.
            () = sender.closed() => return,
            message = subscription.next() => message,
        };
        let Some(message) = message else {
            return;
        };
        let sent = match message {
            // A retained command is what somebody left on the topic, not an order.
            Ok(message) if message.retain => {
                tracing::debug!(topic = %message.topic, "ignoring a retained MQTT command");
                continue;
            }
            Ok(message) => sender.send(Ok((slot, message))),
            // Its own room: a gap upstream must reach the reader even when the merged queue
            // is full too.
            Err(lagged) => sender.send_unlimited(Err(lagged)),
        };
        if sent.is_err() {
            return;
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
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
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
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing, unless it is forced too.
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
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [`Client::subscribe`](crate::Client::subscribe).
    pub async fn subscribe(&self, filter: &str) -> Result<Subscription, SubscribeError> {
        self.core.entities.shared.client.subscribe(filter).await
    }

    /// Removes the entity: publishes the empty retained config.
    ///
    /// # Errors
    ///
    /// See [`PublishError`].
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
