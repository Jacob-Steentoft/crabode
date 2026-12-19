//! Entities that the program owns, announced to Home Assistant by MQTT discovery.
//!
//! Home Assistant lets an outside program own real entities only through
//! [MQTT discovery](https://www.home-assistant.io/integrations/mqtt/#mqtt-discovery): the
//! program publishes a retained *config* message that describes an entity, publishes its
//! *state* to a topic, and listens to a *command* topic. This module is that, on top of
//! [`Client`]: an [`Entities`] owner and a typed builder per kind of entity ([`Sensor`],
//! [`BinarySensor`], [`Switch`], [`Select`], [`Number`], [`Button`], [`Text`], [`Climate`],
//! [`Light`], [`Cover`], [`Fan`], [`Lock`], [`Valve`], [`Event`], [`DeviceTrigger`], [`Siren`],
//! [`AlarmControlPanel`]).
//!
//! ```
//! use crabode_mqtt::testing::FakeBroker;
//! use crabode_mqtt::entities::{Device, Entities};
//! use crabode_mqtt::Options;
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! # let broker = FakeBroker::new();
//! // In a program: `Entities::builder("porch-automations").start(Tcp::new("localhost:1883"), options)`.
//! let entities = Entities::builder("porch-automations")
//!     .start(broker.connector(), Options::new("porch-automations"))?;
//!
//! let device = Device::new("porch-automations").name("Porch automations");
//! let mode = entities
//!     .select("porch_mode", ["auto", "on", "off"])
//!     .name("Porch mode")
//!     .device(device)
//!     .declare()
//!     .await?;
//!
//! // What Home Assistant sent the last time, if the broker kept it.
//! let current = mode.restored().unwrap_or_else(|| "auto".to_string());
//! mode.set(&current).await?;
//!
//! // A choice made in Home Assistant arrives as a command; the program decides what it means
//! // and then says what the state is.
//! let commands = mode.commands();
//! broker.publish(crabode_mqtt::Publish::text("porch-automations/porch_mode/set", "on"));
//! let command = commands.next().await.expect("a command")?;
//! assert_eq!(command, "on");
//! mode.set(&command).await?;
//! assert_eq!(broker.retained("porch-automations/porch_mode/state").unwrap().payload, b"on");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! # }).unwrap();
//! ```
//!
//! # What this module does for you
//!
//! - **Availability.** One topic for the whole program (`<base>/status`, `online` and
//!   `offline`). The last will says `offline`, so the entities show as *unavailable* when the
//!   program is down; [`EntitiesOwner::shutdown`] says it on a clean end. The will has to be given
//!   when the connection is made, so [`EntitiesBuilder::start`] makes the client itself, with
//!   the will added to the options ([`EntitiesBuilder::options`] and
//!   [`EntitiesBuilder::attach`] are the two halves of it for a client that is made elsewhere).
//! - **Everything again after a reconnect.** On every connection (the first and each
//!   reconnect) it publishes `online`, then the discovery config of every declared entity and
//!   the last state of each. A broker without persistence forgets its retained messages when
//!   it restarts; this puts them back.
//! - **Home Assistant restarting.** From its first entity that is not dry-run on, the program follows Home Assistant's birth message on
//!   `<discovery prefix>/status` (`homeassistant/status` by default, with the payload `online`;
//!   [`EntitiesBuilder::birth_message`] if the installation changed it). When that message
//!   arrives (a new one, not a retained one left on the topic), the connection runs what it runs
//!   on every connect again, in order: `online`, every config and every state, read from the
//!   registry at that moment, so a state set or an entity removed meanwhile is not overwritten.
//!   Messages that wait together make one run. Home Assistant's `offline` (its will) is ignored.
//!   Dry-run entities are not published. There is no random delay between the messages.
//! - **State is not repeated.** `set` with the value that was published last sends nothing
//!   (a loop that sets the same state does not flood the broker); `set_forced` sends anyway.
//!   State is published retained at QoS 1.
//! - **Commands are typed streams** ([`Commands`]). A payload that cannot be read as a
//!   command is logged at warn level and skipped; the stream goes on. Nothing is echoed: the
//!   program decides what a command means and then sets the state (or, for the plain "accept
//!   it" case, calls `accept_commands()`). Commands that arrive as retained messages are
//!   leftovers, not news, and are ignored.
//! - **Restoring after a restart.** The retained state on the broker is the program's
//!   memory: [`declare`](SelectBuilder::declare) reads what was retained on the state topic
//!   before this declaration, and `restored()` of the handle returns it. It needs a broker
//!   that kept its retained messages (Mosquitto with persistence, which is the default of
//!   Home Assistant's add-on); after a broker that forgot them, `restored()` is `None`.
//! - **Removing.** `remove().await` publishes the empty retained config (and clears the
//!   retained state and attributes, so a later declaration does not bring back an old state), and Home Assistant
//!   deletes the entity. Dropping a handle removes nothing.
//!
//! # Devices
//!
//! Each entity above has a config of its own, with the [`Device`] it belongs to in it. Home
//! Assistant also takes one config for a whole device, with its entities as *components*
//! ([device discovery](https://www.home-assistant.io/integrations/mqtt/#device-discovery-payload)):
//! [`Entities::device`] gives a [`DeviceEntities`] with the same builders, and what is declared
//! through it goes into the config on `<prefix>/device/<object_id>/config`. The device mapping
//! and the origin are in it once.
//!
//! - The device's config is published again whenever a component is declared, changed or
//!   removed, and after every reconnect and restart of Home Assistant, like the configs of
//!   entities of their own.
//! - The defaults of a component have the device's object id in them, so that two devices can
//!   both have a `mode`: unique id `<base>_<device>_<object_id>`, entity id
//!   `<platform>.<device>_<object_id>`, topics `<base>/<device>/<object_id>/...`. Each can be
//!   set, as for any entity. [`Entities::device_flat`] leaves the device's object id out of
//!   all three, for entities that move onto a device and keep what they had.
//! - **Removing** a component publishes the device's config with only the component's platform
//!   (which is what makes Home Assistant remove an entity of a device), then the config without
//!   it. Leaving it out alone would not remove it. Removing the last component, or
//!   [`DeviceEntities::remove`], publishes the empty config, and Home Assistant removes the
//!   device and all its entities.
//! - **Moving into a device.** An entity that an earlier version of the program announced on
//!   its own keeps its entity id, its settings and its history if it is declared on the device
//!   with the same unique id. On declaring a component, the program looks at the component's
//!   old topic (`<prefix>/<platform>/[<node_id>/]<object_id>/config`; on a device, `node_id`
//!   only says where to look); if the config there has the same unique id, it publishes
//!   that config again with the device's mapping if it had none (Home Assistant moves only an
//!   entity that belongs to a device), Home Assistant's `{"migrate_discovery": true}` there, then the device's config, then the
//!   empty config on the old topic. Without that, Home Assistant would keep the old entity and
//!   refuse the new one. So a component keeps the object id it had as an entity of its own.
//!   The old topic is also only found when the client can read retained messages to the end
//!   (see [`Subscription::retained`](crate::Subscription::retained)).
//! - A component that is no longer declared stays in Home Assistant until it is removed, as an
//!   entity of its own does: declare it and `remove()` it, or remove the device.
//! - Not supported: child devices in a device's config (`child_devices`), and options that the
//!   components share at the top of the config (each component has its own).
//!
//! # Discovery keys
//!
//! The configs use the **full key names** of Home Assistant's documentation (`availability_topic`,
//! `unique_id`, `sw_version`), not the abbreviations (`avty_t`, `uniq_id`, `sw`) that Home Assistant also
//! accepts. [`Origin`] adds the version and support URL of the program, [`Device`] the whole device
//! mapping (identifiers, connections, versions, serial number, configuration URL, a
//! [`ChildDevice`]), and `availability_sources` several availability topics with an
//! [`AvailabilityMode`]. A URL that Home Assistant would refuse or an empty list of availability topics
//! makes `declare` fail with [`DeclareError::Invalid`], and a bad [`Origin`] is refused when it is
//! given to [`EntitiesBuilder::origin`]. Configs written by
//! hand (`.config`, [`Entities::declare_raw`]) may use abbreviations; the program then does not read them.
//!
//! # Declaring twice
//!
//! Two live handles for one entity (the same discovery topic) are a mistake, because each
//! would publish its own idea of the state, and the second `declare` returns
//! [`DeclareError::AlreadyDeclared`]. A handle (with every clone of it and every
//! [`Commands`]) that has been dropped lets go of the entity: declaring it again, as an
//! automation does when the supervisor restarts it, simply works. The program remembers the
//! last state, so the config is not published again if it has not changed, and the new handle
//! gets the commands (the old stream is gone with the old handle).
//!
//! # Cancel safety of declaring
//!
//! Dropping a `declare` future before it completes lets go of the entity, so that it can be
//! declared again, and loses nothing that was sent. The config is handed to the connection
//! when the future gets to publish it, and from then on it is sent even if the future is
//! dropped, and published again after every reconnect. Before that, a drop leaves the program's
//! memory as it was (for a component of a device the registry is put back), so declaring again
//! publishes what the dropped call did not. The messages of a move onto a device (see
//! [Devices](self#devices)) that were sent before the drop stay on the broker: the retained
//! `migrate_discovery` on the old topic is found by the next `declare` of the entity, which
//! goes on from there and clears the old topic at the end.
//!
//! `declare` waits for what it needs: for the connection (before the first one, and while the
//! program reconnects) and for the broker's answers. It does not fail because the broker is not
//! there yet, so a program calls it once, with `?`, and needs no loop of its own around it. It
//! fails for what waiting does not mend: a setting that is wrong ([`DeclareError::Invalid`]), a
//! live handle that exists already (or a live entity of the platform with the same unique id,
//! which Home Assistant would ignore), a subscription the broker refuses, and a client that is
//! closed. A connection that ends while the config is on its way is not a failure either: the
//! config is remembered and sent again on the next connection, and `declare` returns when that
//! connection is up; if the client closes instead, it fails with [`PublishError::Closed`].
//!
//! # Settings you can fix
//!
//! The defaults (topics `<base>/<object_id>/state`, `/set`, `/attributes`, unique id
//! `<base>_<object_id>`, discovery topic `<prefix>/<component>/<object_id>/config`) are only
//! defaults. An installation that already has entities must keep their unique ids and topics
//! so that Home Assistant keeps their history, so every one of them can be set: the object id
//! and node id of the discovery topic, the unique id, the state, command and availability
//! topics (and for [`Climate`] every one of its topics). For what the typed builder does not
//! cover, `.config("key", json)` adds a raw key to the config (it wins over the typed one) and
//! [`Entities::declare_raw`] publishes any config as it is. The values are published as plain
//! values: no `value_template`, unless you set one with `.config`.
//!
//! # Dry run
//!
//! [`Entities::with_dry_run`] gives a handle on which **every publish of an entity** (its
//! config, its state, its attributes, its removal) is logged at info level, with the topic
//! and the payload, and **not sent**. Subscriptions still work, so commands still arrive and
//! the restored state is still read, which is how a new automation runs next to the thing it
//! replaces without fighting it over the same topics. `set` behaves as if it had worked
//! (and, like in live mode, logs only a changed value). The dry-run entities are kept apart
//! from the live ones: they are not republished after a reconnect.
//!
//! The **availability** of the program (`online`, the last will, `offline`) is exempt: it
//! belongs to the connection, not to an automation, and a program that is in dry run as a
//! whole needs a base topic and a client id of its own, like a second copy of the store needs
//! a file of its own.
//!
//! # No limit on publishing
//!
//! Unlike service calls in `crabode-runtime`, publishing here has no rate limit. What protects the
//! broker is that an unchanged state is not sent again.

mod alarm;
mod base;
mod clock;
mod cover;
mod device;
mod device_tracker;
mod event;
mod fan;
mod humidifier;
mod infrared;
mod kinds;
mod lawn_mower;
mod light;
mod lock;
mod notify;
mod picture;
mod scene;
mod siren;
mod update;
mod vacuum;
mod water_heater;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use serde_json::{Map, Value};

use crate::topic;
use crate::{Client, Connect, Options, OptionsError, Publish, PublishError, QoS, SubscribeError};

pub use self::base::RawEntity;
pub use self::base::{
    AvailabilityMode, AvailabilitySource, AvailabilityTopic, ChildDevice, CommandStream, Commands,
    Device, EntityCategory, Origin,
};
pub use self::device::DeviceEntities;
pub use self::kinds::{
    BinarySensor, BinarySensorBuilder, Button, ButtonBuilder, Climate, ClimateBuilder,
    ClimateCommand, ClimateRestored, HvacAction, HvacMode, Number, NumberBuilder, NumberMode,
    Select, SelectBuilder, Sensor, SensorBuilder, StateClass, Switch, SwitchBuilder, Text,
    TextBuilder, TextMode,
};

pub use self::alarm::{
    AlarmAction, AlarmCode, AlarmCommand, AlarmControlPanel, AlarmControlPanelBuilder, AlarmState,
};
pub use self::clock::{Date, DateBuilder, DateTime, DateTimeBuilder, Time, TimeBuilder};
pub use self::cover::{
    Cover, CoverBuilder, CoverCommand, CoverRestored, CoverState, Valve, ValveBuilder,
    ValveCommand, ValveRestored, ValveState,
};
pub use self::device_tracker::{DeviceTracker, DeviceTrackerBuilder, SourceType, TrackerLocation};
pub use self::event::{
    DeviceTrigger, DeviceTriggerBuilder, Event, EventBuilder, TagScanner, TagScannerBuilder,
};
pub use self::fan::{Fan, FanBuilder, FanCommand, FanDirection, FanRestored};
pub use self::humidifier::{
    Humidifier, HumidifierAction, HumidifierBuilder, HumidifierClass, HumidifierCommand,
    HumidifierRestored,
};
pub use self::infrared::{
    InfraredCommand, InfraredEmitter, InfraredEmitterBuilder, InfraredReceiver,
    InfraredReceiverBuilder, InfraredSignal,
};
pub use self::lawn_mower::{LawnMower, LawnMowerActivity, LawnMowerBuilder, LawnMowerCommand};
pub use self::light::{ColorMode, Light, LightBuilder, LightColor, LightCommand, LightState};
pub use self::lock::{Lock, LockAction, LockBuilder, LockCommand, LockState};
pub use self::notify::{Notify, NotifyBuilder};
pub use self::picture::{Camera, CameraBuilder, Image, ImageBuilder};
pub use self::scene::{Scene, SceneBuilder};
pub use self::siren::{Siren, SirenBuilder, SirenCommand, SirenState};
pub use self::update::{Update, UpdateBuilder, UpdateState};
pub use self::vacuum::{
    Vacuum, VacuumAction, VacuumActivity, VacuumBuilder, VacuumCommand, VacuumState,
};
pub use self::water_heater::{
    WaterHeater, WaterHeaterBuilder, WaterHeaterCommand, WaterHeaterMode, WaterHeaterRestored,
};

pub(crate) use self::base::{Common, Spec};

/// The builders of the platforms beyond the first eight, for [`Entities`] and [`DeviceEntities`]
/// (each has a `view` with the [`Entities`] to declare through).
macro_rules! platform_builders {
    () => {
        /// A light in Home Assistant's `json` schema.
        pub fn light(&self, object_id: impl Into<String>) -> $crate::entities::LightBuilder {
            $crate::entities::LightBuilder::new(self.view(), object_id.into())
        }

        /// A cover: a blind, a shutter, a garage door.
        pub fn cover(&self, object_id: impl Into<String>) -> $crate::entities::CoverBuilder {
            $crate::entities::CoverBuilder::new(self.view(), object_id.into())
        }

        /// A fan.
        pub fn fan(&self, object_id: impl Into<String>) -> $crate::entities::FanBuilder {
            $crate::entities::FanBuilder::new(self.view(), object_id.into())
        }

        /// A lock.
        pub fn lock(&self, object_id: impl Into<String>) -> $crate::entities::LockBuilder {
            $crate::entities::LockBuilder::new(self.view(), object_id.into())
        }

        /// A valve.
        pub fn valve(&self, object_id: impl Into<String>) -> $crate::entities::ValveBuilder {
            $crate::entities::ValveBuilder::new(self.view(), object_id.into())
        }

        /// A siren.
        pub fn siren(&self, object_id: impl Into<String>) -> $crate::entities::SirenBuilder {
            $crate::entities::SirenBuilder::new(self.view(), object_id.into())
        }

        /// A humidifier or dehumidifier.
        pub fn humidifier(
            &self,
            object_id: impl Into<String>,
        ) -> $crate::entities::HumidifierBuilder {
            $crate::entities::HumidifierBuilder::new(self.view(), object_id.into())
        }

        /// A water heater.
        pub fn water_heater(
            &self,
            object_id: impl Into<String>,
        ) -> $crate::entities::WaterHeaterBuilder {
            $crate::entities::WaterHeaterBuilder::new(self.view(), object_id.into())
        }

        /// A device tracker: where something is, by name or by GPS.
        pub fn device_tracker(
            &self,
            object_id: impl Into<String>,
        ) -> $crate::entities::DeviceTrackerBuilder {
            $crate::entities::DeviceTrackerBuilder::new(self.view(), object_id.into())
        }

        /// An infrared emitter: integrations of Home Assistant send infrared commands through it.
        ///
        /// Needs Home Assistant 2026.8 or later.
        pub fn infrared_emitter(
            &self,
            object_id: impl Into<String>,
        ) -> $crate::entities::InfraredEmitterBuilder {
            $crate::entities::InfraredEmitterBuilder::new(self.view(), object_id.into())
        }

        /// An infrared receiver: the program reports the signals it hears.
        ///
        /// Needs Home Assistant 2026.8 or later.
        pub fn infrared_receiver(
            &self,
            object_id: impl Into<String>,
        ) -> $crate::entities::InfraredReceiverBuilder {
            $crate::entities::InfraredReceiverBuilder::new(self.view(), object_id.into())
        }

        /// A lawn mower.
        pub fn lawn_mower(
            &self,
            object_id: impl Into<String>,
        ) -> $crate::entities::LawnMowerBuilder {
            $crate::entities::LawnMowerBuilder::new(self.view(), object_id.into())
        }

        /// A robot vacuum.
        pub fn vacuum(&self, object_id: impl Into<String>) -> $crate::entities::VacuumBuilder {
            $crate::entities::VacuumBuilder::new(self.view(), object_id.into())
        }

        /// A camera: pictures the program publishes.
        pub fn camera(&self, object_id: impl Into<String>) -> $crate::entities::CameraBuilder {
            $crate::entities::CameraBuilder::new(self.view(), object_id.into())
        }

        /// An image: a picture, or the address of one, that the program publishes.
        pub fn image(&self, object_id: impl Into<String>) -> $crate::entities::ImageBuilder {
            $crate::entities::ImageBuilder::new(self.view(), object_id.into())
        }

        /// A notify entity: Home Assistant sends it messages.
        pub fn notify(&self, object_id: impl Into<String>) -> $crate::entities::NotifyBuilder {
            $crate::entities::NotifyBuilder::new(self.view(), object_id.into())
        }

        /// A tag scanner: the tags the program reads become Home Assistant's `tag_scanned`.
        pub fn tag_scanner(
            &self,
            object_id: impl Into<String>,
        ) -> $crate::entities::TagScannerBuilder {
            $crate::entities::TagScannerBuilder::new(self.view(), object_id.into())
        }

        /// A date that the program sets and Home Assistant can change.
        ///
        /// Needs Home Assistant 2026.5 or later.
        pub fn date(&self, object_id: impl Into<String>) -> $crate::entities::DateBuilder {
            $crate::entities::DateBuilder::new(self.view(), object_id.into())
        }

        /// A time of day that the program sets and Home Assistant can change.
        ///
        /// Needs Home Assistant 2026.5 or later.
        pub fn time(&self, object_id: impl Into<String>) -> $crate::entities::TimeBuilder {
            $crate::entities::TimeBuilder::new(self.view(), object_id.into())
        }

        /// A date and time that the program sets and Home Assistant can change.
        ///
        /// Needs Home Assistant 2026.5 or later.
        pub fn datetime(&self, object_id: impl Into<String>) -> $crate::entities::DateTimeBuilder {
            $crate::entities::DateTimeBuilder::new(self.view(), object_id.into())
        }

        /// A scene that Home Assistant can activate.
        pub fn scene(&self, object_id: impl Into<String>) -> $crate::entities::SceneBuilder {
            $crate::entities::SceneBuilder::new(self.view(), object_id.into())
        }

        /// An update: the installed and the latest version of a piece of software.
        pub fn update(&self, object_id: impl Into<String>) -> $crate::entities::UpdateBuilder {
            $crate::entities::UpdateBuilder::new(self.view(), object_id.into())
        }

        /// An alarm control panel.
        pub fn alarm_control_panel(
            &self,
            object_id: impl Into<String>,
        ) -> $crate::entities::AlarmControlPanelBuilder {
            $crate::entities::AlarmControlPanelBuilder::new(self.view(), object_id.into())
        }

        /// An event entity with these event types (`press`, `double_press`, ...).
        pub fn event<I, S>(
            &self,
            object_id: impl Into<String>,
            event_types: I,
        ) -> $crate::entities::EventBuilder
        where
            I: IntoIterator<Item = S>,
            S: Into<String>,
        {
            $crate::entities::EventBuilder::new(
                self.view(),
                object_id.into(),
                event_types.into_iter().map(Into::into).collect(),
            )
        }

        /// A device trigger of this type and subtype (`button_short_press`, `button_1`), for
        /// automations in Home Assistant.
        pub fn device_trigger(
            &self,
            object_id: impl Into<String>,
            trigger_type: impl Into<String>,
            subtype: impl Into<String>,
        ) -> $crate::entities::DeviceTriggerBuilder {
            $crate::entities::DeviceTriggerBuilder::new(
                self.view(),
                object_id.into(),
                trigger_type.into(),
                subtype.into(),
            )
        }
    };
}
pub(crate) use platform_builders;

/// Why an entity could not be declared.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DeclareError {
    /// A live handle for this entity exists already (the same discovery topic). Drop it
    /// first, or share it (handles can be cloned).
    #[error("the entity {topic} is already declared and its handle is still in use")]
    AlreadyDeclared {
        /// The discovery config topic of the entity. For a component of a device: the device's
        /// topic, a space and the component's object id.
        topic: String,
    },
    /// A setting is wrong (an object id with a space, an empty list of options, a topic with
    /// a wildcard). Nothing was published.
    #[error("invalid entity: {0}")]
    Invalid(String),
    /// A command topic or the retained state could not be subscribed to.
    #[error("could not subscribe: {0}")]
    Subscribe(#[from] SubscribeError),
    /// The discovery config could not be published.
    #[error("could not publish the discovery config: {0}")]
    Publish(#[from] PublishError),
}

impl DeclareError {
    /// Whether the call can be repeated, as a [`Delivery`](crate::Delivery): that of the
    /// subscription or the publish that failed, and [`Delivery::NotSent`](crate::Delivery::NotSent)
    /// for the others, which fail before anything is published.
    ///
    /// A config that was published before the failure (a later step failed) is not undone, and
    /// publishing it again is what a repeated `declare` does.
    #[must_use]
    pub fn delivery(&self) -> crate::Delivery {
        match self {
            Self::AlreadyDeclared { .. } | Self::Invalid(_) => crate::Delivery::NotSent,
            Self::Subscribe(error) => error.delivery(),
            Self::Publish(error) => error.delivery(),
        }
    }
}

/// What the program publishes for the entities of one mode (live or dry run).
#[derive(Default)]
pub(crate) struct Registry {
    pub(crate) entries: BTreeMap<String, Entry>,
    /// The platform and unique id of every entity that has a live handle, and its key.
    pub(crate) unique_ids: BTreeMap<(String, String), String>,
}

/// What is known about one entity (or one device), kept for as long as the program runs.
#[derive(Default)]
pub(crate) struct Entry {
    /// The config payload last declared. `None`: not declared yet, or removed. For a component
    /// of a device: its part of the device's config, which is published under the device.
    pub(crate) config: Option<Vec<u8>>,
    /// Whether a live handle has this entity.
    pub(crate) claimed: bool,
    /// The last payload per state topic (and attributes topic).
    pub(crate) states: BTreeMap<String, Vec<u8>>,
    /// For a component of a device: the device's discovery topic.
    pub(crate) device: Option<String>,
}

pub(crate) struct Shared {
    pub(crate) client: Client,
    pub(crate) prefix: String,
    pub(crate) base: String,
    pub(crate) availability_topic: String,
    pub(crate) online: String,
    pub(crate) offline: String,
    pub(crate) origin: Origin,
    /// Home Assistant's birth message, followed from the first live entity on.
    birth: Option<(String, Vec<u8>)>,
    birth_followed: AtomicBool,
    id: u64,
    /// `[live, dry run]`.
    registries: [Mutex<Registry>; 2],
    /// Held from making a device's config to publishing it.
    pub(crate) device_lock: tokio::sync::Mutex<()>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

impl Drop for Shared {
    fn drop(&mut self) {
        if self.birth_followed.load(Ordering::SeqCst) {
            self.client.stop_rerunning_hooks(self.id);
        }
    }
}

impl Shared {
    pub(crate) fn registry(&self, dry_run: bool) -> MutexGuard<'_, Registry> {
        self.registries[usize::from(dry_run)]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts following Home Assistant's birth message, once. Called when the first entity that
    /// is not dry-run is declared: a program with nothing live has nothing to publish again.
    pub(crate) fn follow_birth(&self) {
        if let Some((topic, payload)) = &self.birth
            && !self.birth_followed.swap(true, Ordering::SeqCst)
        {
            self.client
                .rerun_hooks_on(self.id, topic.clone(), payload.clone());
        }
    }

    fn availability(&self, payload: &str) -> Publish {
        Publish::text(&self.availability_topic, payload)
            .qos(QoS::AtLeastOnce)
            .retain(true)
    }

    /// What goes out on every connection: `online`, then every config, then every state.
    fn on_connect(&self) -> Vec<Publish> {
        let mut out = vec![self.availability(&self.online)];
        let registry = self.registry(false);
        for (topic, entry) in &registry.entries {
            if let Some(config) = &entry.config
                && entry.device.is_none()
            {
                out.push(retained(topic, config.clone()));
            }
        }
        for entry in registry.entries.values() {
            if entry.config.is_some() {
                for (topic, payload) in &entry.states {
                    out.push(retained(topic, payload.clone()));
                }
            }
        }
        out
    }
}

/// A retained QoS 1 message: how config and state are published.
pub(crate) fn retained(topic: &str, payload: Vec<u8>) -> Publish {
    Publish::new(topic, payload)
        .qos(QoS::AtLeastOnce)
        .retain(true)
}

/// Settings for [`Entities`]. From [`Entities::builder`].
#[derive(Debug, Clone)]
pub struct EntitiesBuilder {
    base: String,
    prefix: String,
    availability_topic: Option<String>,
    online: String,
    offline: String,
    origin: Option<Origin>,
    birth: Option<(String, String)>,
}

impl EntitiesBuilder {
    /// The discovery prefix Home Assistant listens to. Default: `homeassistant`.
    #[must_use]
    pub fn discovery_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    /// The availability topic of the whole program. Default: `<base>/status`.
    #[must_use]
    pub fn availability_topic(mut self, topic: impl Into<String>) -> Self {
        self.availability_topic = Some(topic.into());
        self
    }

    /// The payloads that mean available and not available. Default: `online` and `offline`
    /// (which are also Home Assistant's defaults, so they are not written into the configs
    /// unless changed).
    #[must_use]
    pub fn availability_payloads(
        mut self,
        online: impl Into<String>,
        offline: impl Into<String>,
    ) -> Self {
        self.online = online.into();
        self.offline = offline.into();
        self
    }

    /// What the program tells Home Assistant about itself, in the `origin` of every config.
    /// Default: the base topic as the name, nothing else.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] when the name is empty or the support URL is not one that Home
    /// Assistant accepts (`http://`, `https://` or `homeassistant://`, with a host).
    pub fn origin(mut self, origin: Origin) -> Result<Self, DeclareError> {
        origin.validate().map_err(DeclareError::Invalid)?;
        self.origin = Some(origin);
        Ok(self)
    }

    /// Home Assistant's birth message: the topic and the payload it publishes when it has
    /// started. Default: `<discovery prefix>/status` and `online`, which is what Home
    /// Assistant's MQTT integration sends unless the user changed its birth message; set this
    /// when they did. The payload must match exactly.
    #[must_use]
    pub fn birth_message(mut self, topic: impl Into<String>, payload: impl Into<String>) -> Self {
        self.birth = Some((topic.into(), payload.into()));
        self
    }

    fn availability_topic_value(&self) -> String {
        self.availability_topic
            .clone()
            .unwrap_or_else(|| format!("{}/status", self.base))
    }

    /// The last will: `offline` on the availability topic, retained, QoS 1. It must be
    /// given when the connection is made, so it belongs in the [`Options`] of the client
    /// ([`options`](Self::options) does that).
    #[must_use]
    pub fn will(&self) -> Publish {
        Publish::text(self.availability_topic_value(), &self.offline)
            .qos(QoS::AtLeastOnce)
            .retain(true)
    }

    /// `options` with the last will of this program added (and any will they had replaced).
    #[must_use]
    pub fn options(&self, options: Options) -> Options {
        options.will(self.will())
    }

    /// Starts the client with the will added to `options`, and returns the owner of the
    /// entities. This is the way that is hard to get wrong.
    ///
    /// Must be called from within a Tokio runtime.
    ///
    /// # Errors
    ///
    /// When the options make no sense, see [`Client::start`].
    pub fn start(
        self,
        connector: impl Connect,
        options: Options,
    ) -> Result<EntitiesOwner, OptionsError> {
        let client = Client::start(connector, self.options(options))?;
        Ok(self.attach(client))
    }

    /// Makes the owner of the entities for a client that was started elsewhere with
    /// [`options`](Self::options) (or with this will by hand). Without the will the entities
    /// would stay *available* when the program is killed.
    #[must_use]
    pub fn attach(self, client: Client) -> EntitiesOwner {
        let (birth_topic, birth_payload) = self
            .birth
            .clone()
            .unwrap_or_else(|| (format!("{}/status", self.prefix), "online".to_owned()));
        let shared = Arc::new(Shared {
            availability_topic: self.availability_topic_value(),
            client,
            prefix: self.prefix,
            birth: if topic::is_valid_topic(&birth_topic) {
                Some((birth_topic, birth_payload.into_bytes()))
            } else {
                tracing::warn!(topic = %birth_topic, "not a topic to follow: Home Assistant's birth message is not followed");
                None
            },
            birth_followed: AtomicBool::new(false),
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            origin: self
                .origin
                .unwrap_or_else(|| Origin::new(self.base.clone())),
            base: self.base,
            online: self.online,
            offline: self.offline,
            registries: [Mutex::default(), Mutex::default()],
            device_lock: tokio::sync::Mutex::new(()),
        });
        let weak: Weak<Shared> = Arc::downgrade(&shared);
        // A weak reference: the hook lives as long as the client, and a strong one would make
        // the client keep itself alive.
        shared.client.on_connect_and_rerun(move |_| {
            weak.upgrade()
                .map(|shared| shared.on_connect())
                .unwrap_or_default()
        });
        EntitiesOwner {
            entities: Entities {
                shared,
                dry_run: false,
                device: None,
            },
        }
    }
}

/// The owner of the connection and of the entities.
///
/// It is what [`start`](EntitiesBuilder::start) and [`attach`](EntitiesBuilder::attach) return.
/// It derefs to [`Entities`], so everything that declares entities works on it, and it adds
/// the one thing that must not be in the hands of an automation: [`shutdown`](Self::shutdown).
///
/// It is not `Clone`. A runtime takes it (`RuntimeBuilder::mqtt`) and hands the automations
/// an [`Entities`], which cannot end the connection:
///
/// ```compile_fail
/// # use crabode_mqtt::entities::Entities;
/// async fn automation(entities: &Entities) {
///     entities.shutdown().await.ok();
/// }
/// ```
pub struct EntitiesOwner {
    entities: Entities,
}

impl std::ops::Deref for EntitiesOwner {
    type Target = Entities;

    fn deref(&self) -> &Entities {
        &self.entities
    }
}

impl std::fmt::Debug for EntitiesOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("EntitiesOwner")
            .field(&self.entities)
            .finish()
    }
}

impl EntitiesOwner {
    /// Says `offline`, disconnects cleanly (so the broker drops the will) and ends the
    /// connection. Exempt from dry run, see [Dry run](self#dry-run): this is the program's
    /// own availability and connection. Only the owner can do this: the runtime calls it
    /// when it shuts down, and the [`Entities`] that automations get have no such method
    /// (it would end the connection for every automation, in dry run or not). Every handle
    /// of an entity then fails with [`PublishError::Closed`].
    ///
    /// # Errors
    ///
    /// The `offline` message could not be published (not connected, for one); the session
    /// ends anyway.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe in the sense that the shutdown is not undone: the request is handed to the
    /// connection when the future first runs, and the session ends whether or not the future is
    /// awaited to the end. Dropping it loses only the result.
    pub async fn shutdown(&self) -> Result<(), PublishError> {
        let shared = &self.entities.shared;
        shared
            .client
            .shutdown(Some(shared.availability(&shared.offline)))
            .await
    }
}

/// The entities a program declares, made from a [`Client`] (by the [`EntitiesOwner`]).
///
/// Cloning is cheap and every clone is the same set of entities (in the same mode). It
/// cannot shut the connection down; the owner can. See the [module documentation](self).
#[derive(Clone)]
pub struct Entities {
    pub(crate) shared: Arc<Shared>,
    pub(crate) dry_run: bool,
    /// Set in the view of a [`DeviceEntities`]: what is declared through it is a component.
    pub(crate) device: Option<Arc<device::Target>>,
}

impl std::fmt::Debug for Entities {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = f.debug_struct("Entities");
        debug
            .field("base", &self.shared.base)
            .field("discovery_prefix", &self.shared.prefix)
            .field("dry_run", &self.dry_run);
        if let Some(device) = &self.device {
            debug.field("device", &device.topic);
        }
        debug.finish_non_exhaustive()
    }
}

impl Entities {
    /// Settings for the entities of the program whose topics start with `base_topic`
    /// (`porch-automations`): the defaults for state and command topics are
    /// `<base>/<object_id>/...` and the availability topic is `<base>/status`.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_mqtt::entities::Entities;
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::Options;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// let entities = Entities::builder("porch-automations")
    ///     .discovery_prefix("ha")
    ///     .start(broker.connector(), Options::new("porch-automations"))?;
    /// assert_eq!(entities.availability_topic(), "porch-automations/status");
    ///
    /// entities.button("ring").declare().await?;
    /// assert!(broker.retained("ha/button/ring/config").is_some());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    #[must_use]
    pub fn builder(base_topic: impl Into<String>) -> EntitiesBuilder {
        EntitiesBuilder {
            base: base_topic.into().trim_end_matches('/').to_string(),
            prefix: "homeassistant".to_string(),
            availability_topic: None,
            online: "online".to_string(),
            offline: "offline".to_string(),
            origin: None,
            birth: None,
        }
    }

    /// The same owner in dry-run or in live mode; see [Dry run](self#dry-run). The two
    /// modes share the connection and keep their entities apart. Declare through the one
    /// you want, and keep each handle with the mode it was made in.
    ///
    /// Dry run is **one way**: `with_dry_run(false)` on a dry-run view stays a dry-run view, so
    /// that code which was only given a dry-run `Entities` (an automation in dry-run mode) cannot
    /// make itself live. Only the [`EntitiesOwner`] that [`start`](EntitiesBuilder::start) or
    /// [`attach`](EntitiesBuilder::attach) returned can.
    #[must_use]
    pub fn with_dry_run(&self, dry_run: bool) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
            dry_run: self.dry_run || dry_run,
            device: self.device.clone(),
        }
    }

    /// Whether this handle only logs what it would publish.
    #[must_use]
    pub fn is_dry_run(&self) -> bool {
        self.dry_run
    }

    /// The state of the connection underneath. (The client itself is not handed out: through
    /// it a dry-run view could publish.)
    #[must_use]
    pub fn state(&self) -> crate::ConnectionState {
        self.shared.client.state()
    }

    /// Follows the state of the connection, see [`Client::watch_state`].
    #[must_use]
    pub fn watch_state(&self) -> tokio::sync::watch::Receiver<crate::ConnectionState> {
        self.shared.client.watch_state()
    }

    /// Waits until the connection to the broker is up, see [`Client::wait_connected`].
    ///
    /// # Errors
    ///
    /// The client has given up (a refused login) or has been shut down.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Nothing is changed by waiting.
    pub async fn wait_connected(&self) -> Result<(), crate::CloseReason> {
        self.shared.client.wait_connected().await
    }

    /// The availability topic of the program.
    #[must_use]
    pub fn availability_topic(&self) -> &str {
        &self.shared.availability_topic
    }

    /// The base topic.
    #[must_use]
    pub fn base_topic(&self) -> &str {
        &self.shared.base
    }

    /// A device whose entities are announced together, in one config: see [Devices](self#devices).
    /// `object_id` names the device's discovery topic, `<prefix>/device/<object_id>/config`.
    /// The device mapping goes into that config once; the entities declared through the
    /// returned [`DeviceEntities`] are its components.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] when the object id has a character other than letters, digits,
    /// `_` and `-`, or the device has a bad configuration URL or a [`ChildDevice`] (Home
    /// Assistant does not take one in a device's config). Nothing is published until an entity
    /// is declared.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_mqtt::entities::{Device, Entities};
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::Options;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// # let entities = Entities::builder("porch-automations")
    /// #     .start(broker.connector(), Options::new("porch-automations"))?;
    /// let porch = entities.device("porch", Device::new("porch-automations-porch").name("Porch"))?;
    /// porch.sensor("light").unit_of_measurement("lx").declare().await?;
    ///
    /// assert_eq!(porch.discovery_topic(), "homeassistant/device/porch/config");
    ///
    /// // A device with a bad object id is refused.
    /// assert!(entities.device("no spaces", Device::new("x")).is_err());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    #[expect(clippy::needless_pass_by_value)]
    pub fn device(
        &self,
        object_id: impl Into<String>,
        device: Device,
    ) -> Result<DeviceEntities, DeclareError> {
        DeviceEntities::new(self, object_id.into(), &device, false)
    }

    /// Like [`device`](Self::device), and the components get the unique ids, entity ids and
    /// topics that the same entities have when they are declared on their own: without the
    /// device's object id in them.
    ///
    /// By default a component `mode` of the device `porch` gets the unique id `<base>_porch_mode`,
    /// the entity id `select.porch_mode` and the topics `<base>/porch/mode/...`, so that two
    /// devices can both have a `mode`. Here it gets `<base>_mode`, `select.mode` and
    /// `<base>/mode/...`: what an entity of its own had. Home Assistant keeps the history of an
    /// entity that moves onto a device when it keeps its unique id, and the program keeps
    /// listening to the topics it had. Settings made on a builder (`unique_id`, `state_topic`,
    /// ...) still win.
    ///
    /// The choice is made for the whole device, so that the ids of its components cannot be
    /// mixed. The object ids of the components must be different across the entities of the
    /// program that have a flat id, and across the standalone entities of the same platform:
    /// Home Assistant keeps only the first entity with a unique id and ignores the next, so
    /// `declare` refuses a second live entity of a platform with the same unique id
    /// ([`DeclareError::Invalid`]).
    ///
    /// # Errors
    ///
    /// As for [`device`](Self::device).
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_mqtt::entities::{Device, Entities};
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::Options;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// # let entities = Entities::builder("porch-automations")
    /// #     .start(broker.connector(), Options::new("porch-automations"))?;
    /// let porch = entities.device_flat("porch", Device::new("porch-automations-porch"))?;
    /// let mode = porch.select("mode", ["auto", "on"]).declare().await?;
    /// assert_eq!(mode.unique_id(), "porch-automations_mode");
    /// mode.set("auto").await?;
    /// assert!(broker.retained("porch-automations/mode/state").is_some());
    ///
    /// // The same unique id twice is refused.
    /// let hall = entities.device_flat("hall", Device::new("porch-automations-hall"))?;
    /// assert!(hall.select("mode", ["auto"]).declare().await.is_err());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    ///
    #[expect(clippy::needless_pass_by_value)]
    pub fn device_flat(
        &self,
        object_id: impl Into<String>,
        device: Device,
    ) -> Result<DeviceEntities, DeclareError> {
        DeviceEntities::new(self, object_id.into(), &device, true)
    }

    /// A sensor: a text or a number that the program reports.
    ///
    /// ```
    /// use crabode_mqtt::entities::Entities;
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::Options;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// # let entities = Entities::builder("porch-automations")
    /// #     .start(broker.connector(), Options::new("porch-automations"))?;
    /// let temperature = entities
    ///     .sensor("porch_temperature")
    ///     .device_class("temperature")
    ///     .unit_of_measurement("°C")
    ///     .declare()
    ///     .await?;
    /// temperature.set(21.5).await?;
    /// assert_eq!(broker.retained("porch-automations/porch_temperature/state").unwrap().payload, b"21.5");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    pub fn sensor(&self, object_id: impl Into<String>) -> SensorBuilder {
        SensorBuilder::new(self, object_id.into())
    }

    /// A binary sensor: on or off, reported by the program.
    pub fn binary_sensor(&self, object_id: impl Into<String>) -> BinarySensorBuilder {
        BinarySensorBuilder::new(self, object_id.into())
    }

    /// A switch that Home Assistant can turn on and off.
    ///
    /// ```
    /// use crabode_mqtt::entities::Entities;
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::Options;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// # let entities = Entities::builder("porch-automations")
    /// #     .start(broker.connector(), Options::new("porch-automations"))?;
    /// let heater = entities.switch("porch_heater").declare().await?;
    /// let commands = heater.commands();
    ///
    /// // Home Assistant turns it on: the program does it, and then says what the state is.
    /// broker.publish(crabode_mqtt::Publish::text("porch-automations/porch_heater/set", "ON"));
    /// assert_eq!(commands.next().await.expect("a command")?, true);
    /// heater.set(true).await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    pub fn switch(&self, object_id: impl Into<String>) -> SwitchBuilder {
        SwitchBuilder::new(self, object_id.into())
    }

    /// A select with a fixed list of options.
    ///
    /// ```
    /// use crabode_mqtt::entities::Entities;
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::Options;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// # let entities = Entities::builder("porch-automations")
    /// #     .start(broker.connector(), Options::new("porch-automations"))?;
    /// let mode = entities.select("porch_mode", ["auto", "on", "off"]).declare().await?;
    /// mode.set("auto").await?;
    ///
    /// // A value that is not one of the options is refused before anything is sent.
    /// assert!(mode.set("blink").await.is_err());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    pub fn select<I, S>(&self, object_id: impl Into<String>, options: I) -> SelectBuilder
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        SelectBuilder::new(
            self,
            object_id.into(),
            options.into_iter().map(Into::into).collect(),
        )
    }

    /// A number that Home Assistant can set.
    pub fn number(&self, object_id: impl Into<String>) -> NumberBuilder {
        NumberBuilder::new(self, object_id.into())
    }

    /// A button that Home Assistant can press.
    pub fn button(&self, object_id: impl Into<String>) -> ButtonBuilder {
        ButtonBuilder::new(self, object_id.into())
    }

    /// A text that Home Assistant can set.
    pub fn text(&self, object_id: impl Into<String>) -> TextBuilder {
        TextBuilder::new(self, object_id.into())
    }

    /// A thermostat (a `climate` entity).
    ///
    /// With a single mode (a heating-only thermostat) it has no mode topics, see
    /// [`ClimateBuilder`].
    ///
    /// ```
    /// use crabode_mqtt::entities::Entities;
    /// use crabode_mqtt::testing::FakeBroker;
    /// use crabode_mqtt::Options;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # let broker = FakeBroker::new();
    /// # let entities = Entities::builder("porch-automations")
    /// #     .start(broker.connector(), Options::new("porch-automations"))?;
    /// use crabode_mqtt::entities::HvacMode;
    ///
    /// let floor = entities
    ///     .climate("floor_heating")
    ///     .modes([HvacMode::Heat])
    ///     .min_temp(5.0)
    ///     .max_temp(30.0)
    ///     .declare()
    ///     .await?;
    /// floor.set_current_temperature(20.5).await?;
    /// floor.set_target_temperature(22.0).await?;
    /// assert!(broker.discovered("climate", "floor_heating").unwrap().get("mode_command_topic").is_none());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    pub fn climate(&self, object_id: impl Into<String>) -> ClimateBuilder {
        ClimateBuilder::new(self, object_id.into())
    }

    platform_builders!();

    fn view(&self) -> &Self {
        self
    }

    /// Declares an entity of any platform with a config exactly as given: nothing is added
    /// (no name, no unique id, no availability: they are yours to write). The config is
    /// published to `<prefix>/<component>/<object_id>/config`.
    ///
    /// The handle can publish to any topic and listen to any topic. Use it for what the
    /// typed builders do not cover (a vacuum, a camera, a light in the `template` schema).
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](self#cancel-safety-of-declaring).
    pub async fn declare_raw(
        &self,
        component: &str,
        object_id: &str,
        config: Value,
    ) -> Result<RawEntity, DeclareError> {
        let mut common = Common::new(object_id.to_string());
        common.raw = true;
        let spec = Spec {
            component: component.to_string(),
            common,
            config: match config {
                Value::Object(map) => map,
                _ => {
                    return Err(DeclareError::Invalid(
                        "the config must be a JSON object".into(),
                    ));
                }
            },
            state_topics: Vec::new(),
            commands: Vec::new(),
            attributes_topic: None,
        };
        let declared = self.declare_spec(spec).await?;
        Ok(RawEntity::new(declared.core))
    }

    /// The default topic `<base>/<object_id>/<suffix>`, or `<base>/<device>/<object_id>/<suffix>`
    /// for a component of a device.
    pub(crate) fn default_topic(&self, object_id: &str, suffix: &str) -> String {
        match self.device.as_deref().filter(|device| !device.flat_ids) {
            Some(device) => format!(
                "{}/{}/{object_id}/{suffix}",
                self.shared.base, device.object_id
            ),
            None => format!("{}/{object_id}/{suffix}", self.shared.base),
        }
    }

    /// The object id, after the device's for a component of a device (`<device>_<object_id>`):
    /// components of two devices may have the same object id.
    fn scoped_id(&self, object_id: &str) -> String {
        match self.device.as_deref().filter(|device| !device.flat_ids) {
            Some(device) => format!("{}_{object_id}", device.object_id),
            None => object_id.to_owned(),
        }
    }

    /// An object that nobody has to hold: the config with the settings every kind has.
    pub(crate) fn common_config(&self, common: &Common, component: &str) -> Map<String, Value> {
        let shared = &self.shared;
        let mut map = Map::new();
        match &common.name {
            base::Name::Default => {
                map.insert("name".into(), Value::String(title(&common.object_id)));
            }
            base::Name::Unnamed => {
                map.insert("name".into(), Value::Null);
            }
            base::Name::Text(name) => {
                map.insert("name".into(), Value::String(name.clone()));
            }
        }
        let scoped = self.scoped_id(&common.object_id);
        let unique_id = common
            .unique_id
            .clone()
            .unwrap_or_else(|| format!("{}_{scoped}", shared.base.replace('/', "_")));
        map.insert("unique_id".into(), Value::String(unique_id));
        match &common.entity_id {
            base::EntityId::Default => {
                map.insert(
                    "default_entity_id".into(),
                    Value::String(format!("{component}.{scoped}")),
                );
            }
            base::EntityId::None => {}
            base::EntityId::Text(id) => {
                map.insert("default_entity_id".into(), Value::String(id.clone()));
            }
        }
        // A device's config has the origin once, for all its components.
        if self.device.is_none() {
            map.insert("origin".into(), shared.origin.to_json());
        }
        match &common.availability {
            base::Availability::Program => {
                map.insert(
                    "availability_topic".into(),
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
            base::Availability::Topic(topic) => {
                map.insert("availability_topic".into(), Value::String(topic.clone()));
            }
            base::Availability::Sources(mode, sources) => {
                map.insert(
                    "availability".into(),
                    Value::Array(
                        sources
                            .iter()
                            .map(|source| source.to_json(shared))
                            .collect(),
                    ),
                );
                if *mode != AvailabilityMode::Latest {
                    map.insert(
                        "availability_mode".into(),
                        Value::String(mode.as_str().into()),
                    );
                }
            }
            base::Availability::Never => {}
        }
        if let Some(device) = &common.device {
            map.insert("device".into(), device.to_json());
        }
        if let Some(icon) = &common.icon {
            map.insert("icon".into(), Value::String(icon.clone()));
        }
        if let Some(category) = common.category {
            map.insert(
                "entity_category".into(),
                Value::String(category.as_str().into()),
            );
        }
        if !common.enabled_by_default {
            map.insert("enabled_by_default".into(), Value::Bool(false));
        }
        map
    }
}

/// "porch_mode" as "Porch mode".
#[expect(clippy::doc_markdown)]
fn title(object_id: &str) -> String {
    let text = object_id.replace(['_', '-'], " ");
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}
