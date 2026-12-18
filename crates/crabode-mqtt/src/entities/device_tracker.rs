//! A device tracker: where something is, by name or by GPS.

use serde_json::{Map, json};

use super::base::{Common, Core, common_settings, state_topic_setting};
use super::kinds::{handle_common, insert, lossy, state_topic, text_enum};
use super::{DeclareError, Entities};
use crate::PublishError;

text_enum! {
    /// How a tracker knows where something is.
    SourceType {
        /// GPS (Home Assistant's default).
        Gps = "gps",
        /// Seen by a router.
        Router = "router",
        /// Seen over Bluetooth.
        Bluetooth = "bluetooth",
        /// Seen over Bluetooth Low Energy.
        BluetoothLe = "bluetooth_le",
    }
}

/// Where a tracked thing is, by name. See [`DeviceTracker::set_location`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TrackerLocation {
    /// At home.
    Home,
    /// Away.
    NotHome,
    /// In a zone, by the zone's name.
    Zone(String),
}

/// Builder of a [`DeviceTracker`]. From [`Entities::device_tracker`].
///
/// A tracker publishes its location name on its state topic (default
/// `<base>/<object_id>/state`) and its GPS position as attributes (default
/// `<base>/<object_id>/attributes`).
#[derive(Debug, Clone)]
pub struct DeviceTrackerBuilder {
    entities: Entities,
    common: Common,
    source_type: Option<SourceType>,
}

impl DeviceTrackerBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            source_type: None,
        }
    }

    common_settings!();
    state_topic_setting!();

    /// How the tracker knows where it is. Default: Home Assistant's, GPS.
    #[must_use]
    pub fn source_type(mut self, source_type: SourceType) -> Self {
        self.source_type = Some(source_type);
        self
    }

    /// Announces the tracker to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(mut self) -> Result<DeviceTracker, DeclareError> {
        if self.common.attributes.is_none() {
            self.common.attributes = Some(None);
        }
        let state = state_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "state_topic", state.clone());
        if let Some(source_type) = self.source_type {
            insert(&mut config, "source_type", source_type.as_str());
        }
        let declared = self
            .entities
            .declare_kind(
                "device_tracker",
                self.common,
                config,
                vec![state.clone()],
                vec![],
            )
            .await?;
        Ok(DeviceTracker {
            core: declared.core,
            state_topic: state,
        })
    }
}

/// A device tracker. From [`DeviceTrackerBuilder::declare`].
#[derive(Debug, Clone)]
pub struct DeviceTracker {
    core: Core,
    state_topic: String,
}

impl DeviceTracker {
    handle_common!();

    /// Publishes where it is by name, or `None` to let the GPS position decide (Home Assistant
    /// then works out the zone itself).
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for an empty zone name; otherwise see [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_location(
        &self,
        location: Option<TrackerLocation>,
    ) -> Result<(), PublishError> {
        let payload = match &location {
            None => "None",
            Some(TrackerLocation::Home) => "home",
            Some(TrackerLocation::NotHome) => "not_home",
            Some(TrackerLocation::Zone(name)) if name.trim().is_empty() => {
                return Err(PublishError::Invalid("a zone name may not be empty"));
            }
            Some(TrackerLocation::Zone(name)) => name,
        };
        self.core
            .set(&self.state_topic, payload.as_bytes().to_vec(), false)
            .await
    }

    /// Publishes the GPS position, with its accuracy in metres, as the attributes (it replaces
    /// what [`set_attributes`](Self::set_attributes) published). It counts while the location
    /// is `None`.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a latitude outside ±90, a longitude outside ±180 or an
    /// accuracy that is negative or not finite; otherwise as
    /// [`set_attributes`](Self::set_attributes).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_position(
        &self,
        latitude: f64,
        longitude: f64,
        accuracy: f64,
    ) -> Result<(), PublishError> {
        if !(-90.0..=90.0).contains(&latitude)
            || !(-180.0..=180.0).contains(&longitude)
            || !accuracy.is_finite()
            || accuracy < 0.0
        {
            return Err(PublishError::Invalid("not a GPS position"));
        }
        self.core
            .set_attributes(&json!({
                "latitude": latitude,
                "longitude": longitude,
                "gps_accuracy": accuracy,
            }))
            .await
    }

    /// The location that was retained before this declaration, if the broker had one;
    /// `Some(None)` for a retained `None`.
    #[must_use]
    pub fn restored(&self) -> Option<Option<TrackerLocation>> {
        let text = lossy(self.core.restored(&self.state_topic)?);
        Some(match text.trim() {
            "" => return None,
            "None" => None,
            "home" => Some(TrackerLocation::Home),
            "not_home" => Some(TrackerLocation::NotHome),
            name => Some(TrackerLocation::Zone(name.to_owned())),
        })
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}
