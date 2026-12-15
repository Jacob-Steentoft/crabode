//! Service calls as data: what is called, on what, and with which fields.
//!
//! Nothing here sends anything. A call is described by a type that implements [`Service`]
//! (usually a generated one, a struct per Home Assistant service), and [`ServiceCall`] is the
//! form it has on the wire. The parts:
//!
//! - [`Target`]: the entities, areas, floors, labels and devices a call is aimed at, and
//!   [`IntoTarget`], which lets a handle, a list of handles or an area be written where a
//!   target is wanted.
//! - [`Service`]: the domain and the name of a service, whether it answers with data, and the
//!   target and the fields of one call.
//! - [`Accepts`]: which handle types a service can be aimed at. `light.turn_on` on a switch
//!   does not compile.
//! - [`ServiceCall`]: the fields of a `call_service` WebSocket message. Built from any
//!   [`Service`], or by hand for a service that has no generated type.
//! - [`FieldValue`]: how the value of a field is written as JSON, with the small value types
//!   generated code uses ([`Rgb`], and [`Date`], [`Time`] and [`DateTime`] from `jiff`).
//!
//! # Which targets a service accepts
//!
//! A service type says what it can be aimed at with [`Accepts`], and takes its target as
//! `impl TargetFor<Self>`. The example is what generated code looks like, cut down to one
//! field:
//!
//! ```
//! use ha_runtime::entity::{EntityId, Light, Switch};
//! use ha_runtime::service::{
//!     Accepts, IntoTarget, Map, ResponseKind, Service, ServiceCall, Target, TargetFor, Value,
//! };
//! use ha_runtime::AreaId;
//! use serde_json::json;
//!
//! pub struct TurnOn {
//!     target: Target,
//!     brightness_pct: Option<i64>,
//! }
//!
//! impl TurnOn {
//!     pub fn new(target: impl TargetFor<Self>) -> Self {
//!         Self { target: target.into_target(), brightness_pct: None }
//!     }
//!
//!     pub fn brightness_pct(mut self, value: i64) -> Self {
//!         self.brightness_pct = Some(value);
//!         self
//!     }
//! }
//!
//! impl Service for TurnOn {
//!     const DOMAIN: &'static str = "light";
//!     const SERVICE: &'static str = "turn_on";
//!     const RESPONSE: ResponseKind = ResponseKind::None;
//!
//!     fn target(&self) -> Option<&Target> {
//!         Some(&self.target)
//!     }
//!
//!     fn data(&self) -> Map<String, Value> {
//!         let mut data = Map::new();
//!         ha_runtime::service::put_some(&mut data, "brightness_pct", &self.brightness_pct);
//!         data
//!     }
//! }
//!
//! // Lights, and anything the compiler does not know the domain of.
//! impl Accepts<Light> for TurnOn {}
//! impl Accepts<EntityId> for TurnOn {}
//!
//! const PORCH: Light = Light::new("light.porch");
//! const STUDIO: Light = Light::new("light.studio");
//! const HEATER: Switch = Switch::new("switch.heater");
//!
//! // One light, several lights, an area, and an entity id as the way around the check.
//! let call = TurnOn::new(PORCH).brightness_pct(50);
//! let _ = TurnOn::new([PORCH, STUDIO]);
//! let _ = TurnOn::new(AreaId::new("porch"));
//! let _ = TurnOn::new(HEATER.id());
//! let _ = TurnOn::new(Target::new().entity(PORCH).area(AreaId::new("attic")));
//!
//! assert_eq!(
//!     ServiceCall::of(&call).to_command(),
//!     json!({
//!         "domain": "light",
//!         "service": "turn_on",
//!         "service_data": {"brightness_pct": 50},
//!         "target": {"entity_id": ["light.porch"]},
//!     })
//! );
//! ```
//!
//! The same service aimed at a switch is an error of the compiler (E0277: `TurnOn` does not
//! implement `Accepts<Switch>`):
//!
//! ```compile_fail,E0277
//! # use ha_runtime::entity::{EntityId, Light, Switch};
//! # use ha_runtime::service::{Accepts, IntoTarget, Target, TargetFor};
//! # pub struct TurnOn { target: Target }
//! # impl TurnOn {
//! #     pub fn new(target: impl TargetFor<Self>) -> Self {
//! #         Self { target: target.into_target() }
//! #     }
//! # }
//! # impl Accepts<Light> for TurnOn {}
//! # impl Accepts<EntityId> for TurnOn {}
//! const HEATER: Switch = Switch::new("switch.heater");
//! let _ = TurnOn::new(HEATER);
//! ```
//!
//! and so is a list of switches:
//!
//! ```compile_fail,E0277
//! # use ha_runtime::entity::{EntityId, Light, Switch};
//! # use ha_runtime::service::{Accepts, IntoTarget, Target, TargetFor};
//! # pub struct TurnOn { target: Target }
//! # impl TurnOn {
//! #     pub fn new(target: impl TargetFor<Self>) -> Self {
//! #         Self { target: target.into_target() }
//! #     }
//! # }
//! # impl Accepts<Light> for TurnOn {}
//! # impl Accepts<EntityId> for TurnOn {}
//! const HEATER: Switch = Switch::new("switch.heater");
//! let _ = TurnOn::new(vec![HEATER]);
//! ```
//!
//! The check is about the type of the handle and nothing more. An area, a floor, a label and
//! a [`Target`] built by hand are accepted by every service that has a target: Home Assistant
//! picks the entities in them that the service applies to. An [`EntityId`] is accepted by
//! every such service too. That is the deliberate way around the check, and the way to aim
//! one call at entities of several domains.

use std::time::Duration;

pub use jiff::civil::{Date, DateTime, Time};
use serde::{Serialize, Serializer};
pub use serde_json::{Map, Value};

use crate::entity::{Entity, EntityId};
use crate::ids::{AreaId, FloorId, LabelId};

// ---------------------------------------------------------------------------------------------
// Targets
// ---------------------------------------------------------------------------------------------

/// What a service call is aimed at: any number of entities, areas, floors, labels and devices.
///
/// ```
/// use ha_runtime::entity::Light;
/// use ha_runtime::service::Target;
/// use ha_runtime::AreaId;
/// use serde_json::json;
///
/// let target = Target::new()
///     .entity(Light::new("light.porch"))
///     .area(AreaId::new("attic"));
/// assert_eq!(
///     serde_json::to_value(&target).unwrap(),
///     json!({"entity_id": ["light.porch"], "area_id": ["attic"]})
/// );
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Target {
    entities: Vec<EntityId>,
    areas: Vec<AreaId>,
    floors: Vec<FloorId>,
    labels: Vec<LabelId>,
    devices: Vec<String>,
}

impl Target {
    /// A target with nothing in it.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entities: Vec::new(),
            areas: Vec::new(),
            floors: Vec::new(),
            labels: Vec::new(),
            devices: Vec::new(),
        }
    }

    /// Adds an entity.
    #[must_use]
    pub fn entity(mut self, entity: impl Entity) -> Self {
        self.entities.push(entity.id());
        self
    }

    /// Adds entities.
    #[must_use]
    pub fn entities<E: Entity>(mut self, entities: impl IntoIterator<Item = E>) -> Self {
        self.entities
            .extend(entities.into_iter().map(|entity| entity.id()));
        self
    }

    /// Adds an area: every entity in it that the service applies to.
    #[must_use]
    pub fn area(mut self, area: AreaId) -> Self {
        self.areas.push(area);
        self
    }

    /// Adds a floor: every entity in its areas that the service applies to.
    #[must_use]
    pub fn floor(mut self, floor: FloorId) -> Self {
        self.floors.push(floor);
        self
    }

    /// Adds a label: every entity with it that the service applies to.
    #[must_use]
    pub fn label(mut self, label: LabelId) -> Self {
        self.labels.push(label);
        self
    }

    /// Adds a device by its id: every entity of it that the service applies to.
    #[must_use]
    pub fn device(mut self, device_id: impl Into<String>) -> Self {
        self.devices.push(device_id.into());
        self
    }

    /// Adds everything of another target.
    #[must_use]
    pub fn and(mut self, other: impl IntoTarget) -> Self {
        let other = other.into_target();
        self.entities.extend(other.entities);
        self.areas.extend(other.areas);
        self.floors.extend(other.floors);
        self.labels.extend(other.labels);
        self.devices.extend(other.devices);
        self
    }

    /// The entities.
    #[must_use]
    pub fn entity_ids(&self) -> &[EntityId] {
        &self.entities
    }

    /// The areas.
    #[must_use]
    pub fn area_ids(&self) -> &[AreaId] {
        &self.areas
    }

    /// The floors.
    #[must_use]
    pub fn floor_ids(&self) -> &[FloorId] {
        &self.floors
    }

    /// The labels.
    #[must_use]
    pub fn label_ids(&self) -> &[LabelId] {
        &self.labels
    }

    /// The devices, by id.
    #[must_use]
    pub fn device_ids(&self) -> &[String] {
        &self.devices
    }

    /// Whether the target names nothing at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
            && self.areas.is_empty()
            && self.floors.is_empty()
            && self.labels.is_empty()
            && self.devices.is_empty()
    }

    /// The `target` object of a service call: `entity_id`, `area_id`, `floor_id`, `label_id`
    /// and `device_id`, each a list, without the ones that are empty.
    #[must_use]
    pub fn to_json(&self) -> Map<String, Value> {
        fn list<T>(
            target: &mut Map<String, Value>,
            key: &str,
            ids: &[T],
            text: impl Fn(&T) -> &str,
        ) {
            if !ids.is_empty() {
                let ids = ids.iter().map(|id| Value::from(text(id))).collect();
                target.insert(key.to_owned(), Value::Array(ids));
            }
        }
        let mut target = Map::new();
        list(&mut target, "entity_id", &self.entities, |id| id.as_str());
        list(&mut target, "area_id", &self.areas, |id| id.as_str());
        list(&mut target, "floor_id", &self.floors, |id| id.as_str());
        list(&mut target, "label_id", &self.labels, |id| id.as_str());
        list(&mut target, "device_id", &self.devices, |id| id.as_str());
        target
    }
}

impl Serialize for Target {
    /// Serializes as [`to_json`](Self::to_json).
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json().serialize(serializer)
    }
}

/// Something a service call can be aimed at: an entity handle, a list of handles of one type,
/// an area, a floor, a label, lists of those, or a [`Target`].
///
/// ```
/// use ha_runtime::entity::Light;
/// use ha_runtime::service::IntoTarget;
/// use ha_runtime::LabelId;
///
/// const PORCH: Light = Light::new("light.porch");
/// const STUDIO: Light = Light::new("light.studio");
/// assert_eq!([PORCH, STUDIO].into_target().entity_ids(), [PORCH.id(), STUDIO.id()]);
/// assert_eq!(LabelId::new("energy").into_target().label_ids().len(), 1);
/// ```
pub trait IntoTarget {
    /// What the compiler knows about the entities aimed at: the handle type for a handle and
    /// for a list of handles, and [`EntityId`] when it knows nothing (an entity id, an area,
    /// a floor, a label, a [`Target`]). A service says which kinds it takes with [`Accepts`].
    type Kind;

    /// The target.
    fn into_target(self) -> Target;
}

impl<E: Entity> IntoTarget for E {
    type Kind = E;

    fn into_target(self) -> Target {
        Target::new().entity(self)
    }
}

impl<E: Entity, const N: usize> IntoTarget for [E; N] {
    type Kind = E;

    fn into_target(self) -> Target {
        Target::new().entities(self)
    }
}

impl<E: Entity> IntoTarget for &[E] {
    type Kind = E;

    fn into_target(self) -> Target {
        Target::new().entities(self.iter().copied())
    }
}

impl<E: Entity> IntoTarget for Vec<E> {
    type Kind = E;

    fn into_target(self) -> Target {
        Target::new().entities(self)
    }
}

impl IntoTarget for Target {
    type Kind = EntityId;

    fn into_target(self) -> Target {
        self
    }
}

macro_rules! id_targets {
    ($( $id:ty, $list:ident; )+) => {
        $(
            impl IntoTarget for $id {
                type Kind = EntityId;

                fn into_target(self) -> Target {
                    Target { $list: vec![self], ..Target::new() }
                }
            }

            impl<const N: usize> IntoTarget for [$id; N] {
                type Kind = EntityId;

                fn into_target(self) -> Target {
                    Target { $list: self.into(), ..Target::new() }
                }
            }

            impl IntoTarget for &[$id] {
                type Kind = EntityId;

                fn into_target(self) -> Target {
                    Target { $list: self.to_vec(), ..Target::new() }
                }
            }

            impl IntoTarget for Vec<$id> {
                type Kind = EntityId;

                fn into_target(self) -> Target {
                    Target { $list: self, ..Target::new() }
                }
            }
        )+
    };
}

id_targets! {
    AreaId, areas;
    FloorId, floors;
    LabelId, labels;
}

/// Says that a service can be aimed at targets of the kind `K` (see [`IntoTarget::Kind`]):
/// `impl Accepts<Light> for TurnOn {}`.
///
/// Generated code implements it per service, from the target Home Assistant describes:
///
/// - for the handle type of every domain the service is restricted to
///   ([`GenericEntity`](crate::entity::GenericEntity) for the domains without a handle type
///   of their own);
/// - for [`EntityId`], always. That covers entity ids, areas, floors, labels and a
///   [`Target`]: everything the compiler does not know the domain of;
/// - for every `E: Entity` when the service takes entities of any domain.
///
/// See the [module documentation](self) for an example, and for what does not compile.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be aimed at `{K}`",
    label = "this service does not take a `{K}` as its target",
    note = "Home Assistant describes this service for other domains. To aim it at this entity \
            anyway, pass its entity id (`.id()`): an `EntityId` is accepted by every service \
            that has a target"
)]
pub trait Accepts<K> {}

/// A target that the service `S` accepts: any [`IntoTarget`] of a kind that `S` [`Accepts`].
///
/// This is what a generated constructor takes: `fn new(target: impl TargetFor<Self>)`. It is
/// implemented for everything it can be; there is nothing to implement by hand.
pub trait TargetFor<S: ?Sized>: IntoTarget {}

impl<S, T> TargetFor<S> for T
where
    S: ?Sized + Accepts<T::Kind>,
    T: IntoTarget,
{
}

// ---------------------------------------------------------------------------------------------
// Services
// ---------------------------------------------------------------------------------------------

/// Whether a service answers with data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResponseKind {
    /// The service never returns data.
    None,
    /// The service returns data when asked to.
    Optional,
    /// The service only works when asked for its data.
    Required,
}

/// One call of a Home Assistant service: which service, aimed at what, with which fields.
///
/// Generated code has a type per service that implements this. [`ServiceCall::of`] turns any
/// of them into the form that is sent.
pub trait Service {
    /// The domain of the service: `light` in `light.turn_on`.
    const DOMAIN: &'static str;
    /// The name of the service: `turn_on` in `light.turn_on`.
    const SERVICE: &'static str;
    /// Whether the service answers with data.
    const RESPONSE: ResponseKind;

    /// What the call is aimed at. `None` for a service that takes no target.
    fn target(&self) -> Option<&Target>;

    /// The fields of the call by their key in Home Assistant: the ones that were set, and no
    /// others.
    fn data(&self) -> Map<String, Value>;
}

/// A service call in the form it has on the wire: the fields of a `call_service` WebSocket
/// message.
///
/// It is built from a typed service with [`of`](Self::of), or by hand for a service that
/// has no generated type. By hand nothing is checked:
///
/// ```
/// use ha_runtime::entity::EntityId;
/// use ha_runtime::service::ServiceCall;
/// use serde_json::json;
///
/// let call = ServiceCall::new("notify", "mobile_app_tablet")
///     .data(json!({"message": "The washer is done"}))
///     .field("title", "Laundry");
/// assert_eq!(
///     call.to_command(),
///     json!({
///         "domain": "notify",
///         "service": "mobile_app_tablet",
///         "service_data": {"message": "The washer is done", "title": "Laundry"},
///     })
/// );
///
/// let call = ServiceCall::new("weather", "get_forecasts")
///     .target(EntityId::new("weather.home"))
///     .field("type", "daily")
///     .return_response(true);
/// assert_eq!(
///     call.to_command(),
///     json!({
///         "domain": "weather",
///         "service": "get_forecasts",
///         "service_data": {"type": "daily"},
///         "target": {"entity_id": ["weather.home"]},
///         "return_response": true,
///     })
/// );
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceCall {
    domain: String,
    service: String,
    service_data: Map<String, Value>,
    target: Option<Target>,
    return_response: bool,
}

impl ServiceCall {
    /// A call of `domain.service` with no fields and no target.
    #[must_use]
    pub fn new(domain: impl Into<String>, service: impl Into<String>) -> Self {
        Self {
            domain: domain.into(),
            service: service.into(),
            service_data: Map::new(),
            target: None,
            return_response: false,
        }
    }

    /// The call a typed service describes. The answer is asked for when the service only
    /// works that way ([`ResponseKind::Required`]); for a service that can answer
    /// ([`ResponseKind::Optional`]), ask with [`return_response`](Self::return_response).
    #[must_use]
    pub fn of<S: Service + ?Sized>(service: &S) -> Self {
        Self {
            domain: S::DOMAIN.to_owned(),
            service: S::SERVICE.to_owned(),
            service_data: service.data(),
            target: service.target().cloned(),
            return_response: S::RESPONSE == ResponseKind::Required,
        }
    }

    /// Adds fields: the entries of a JSON object, such as `json!({"message": "Hello"})`. A
    /// field that is there already gets the new value.
    ///
    /// # Panics
    ///
    /// If `data` is not a JSON object.
    #[must_use]
    pub fn data(mut self, data: Value) -> Self {
        match data {
            Value::Object(data) => self.service_data.extend(data),
            other => panic!(
                "the data of a service call is a JSON object, not {}",
                match other {
                    Value::Null => "null",
                    Value::Bool(_) => "a boolean",
                    Value::Number(_) => "a number",
                    Value::String(_) => "a string",
                    Value::Array(_) | Value::Object(_) => "an array",
                }
            ),
        }
        self
    }

    /// Sets one field.
    #[must_use]
    pub fn field(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.service_data.insert(key.into(), value.into());
        self
    }

    /// Aims the call. Anything is taken: nothing is known about what this service accepts.
    #[must_use]
    pub fn target(mut self, target: impl IntoTarget) -> Self {
        self.target = Some(target.into_target());
        self
    }

    /// Whether to ask for the data the service answers with.
    #[must_use]
    pub fn return_response(mut self, return_response: bool) -> Self {
        self.return_response = return_response;
        self
    }

    /// The domain: `light` in `light.turn_on`.
    #[must_use]
    pub fn domain(&self) -> &str {
        &self.domain
    }

    /// The name of the service: `turn_on` in `light.turn_on`.
    #[must_use]
    pub fn service(&self) -> &str {
        &self.service
    }

    /// The fields.
    #[must_use]
    pub fn service_data(&self) -> &Map<String, Value> {
        &self.service_data
    }

    /// What the call is aimed at, if anything.
    #[must_use]
    pub fn target_ref(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    /// Whether the answer of the service is asked for.
    #[must_use]
    pub fn returns_response(&self) -> bool {
        self.return_response
    }

    /// The fields of a `call_service` WebSocket message: `domain`, `service`, and
    /// `service_data`, `target` and `return_response` when there are fields, the target
    /// names something, and the answer is asked for. The `type` and the `id` of the
    /// message are the connection's to add.
    #[must_use]
    pub fn to_command(&self) -> Value {
        let mut command = Map::new();
        command.insert("domain".to_owned(), Value::from(self.domain.as_str()));
        command.insert("service".to_owned(), Value::from(self.service.as_str()));
        if !self.service_data.is_empty() {
            command.insert(
                "service_data".to_owned(),
                Value::Object(self.service_data.clone()),
            );
        }
        if let Some(target) = self.target.as_ref().filter(|target| !target.is_empty()) {
            command.insert("target".to_owned(), Value::Object(target.to_json()));
        }
        if self.return_response {
            command.insert("return_response".to_owned(), Value::Bool(true));
        }
        Value::Object(command)
    }
}

impl<S: Service + ?Sized> From<&S> for ServiceCall {
    fn from(service: &S) -> Self {
        Self::of(service)
    }
}

// ---------------------------------------------------------------------------------------------
// Field values
// ---------------------------------------------------------------------------------------------

/// A value of a service field, and how Home Assistant wants it written.
///
/// | Type | JSON |
/// |---|---|
/// | `bool`, `i64`, `u32`, `f64` | the value (a number that is not finite: `null`) |
/// | `String`, `str` | a string |
/// | [`EntityId`], [`AreaId`], [`FloorId`], [`LabelId`] | the id, a string |
/// | [`Target`] | `{"entity_id": [..], "area_id": [..], …}` |
/// | [`Rgb`] | `[red, green, blue]` |
/// | [`Duration`] | `{"hours": .., "minutes": .., "seconds": .., "milliseconds": ..}` |
/// | [`Date`] | `"2026-01-05"` |
/// | [`Time`] | `"06:30:00"` (whole seconds) |
/// | [`DateTime`] | `"2026-01-05 06:30:00"` (whole seconds, in Home Assistant's time zone) |
/// | `Vec<T>` | an array |
/// | [`Value`] | itself |
///
/// Generated code implements it for the enum of each `select` field.
pub trait FieldValue {
    /// The value as JSON.
    fn to_value(&self) -> Value;
}

/// Puts the field `key` into the data of a service call.
pub fn put<T: FieldValue + ?Sized>(data: &mut Map<String, Value>, key: &str, value: &T) {
    data.insert(key.to_owned(), value.to_value());
}

/// Puts the field `key` into the data of a service call, if it has a value.
pub fn put_some<T: FieldValue>(data: &mut Map<String, Value>, key: &str, value: &Option<T>) {
    if let Some(value) = value {
        put(data, key, value);
    }
}

macro_rules! plain_field_values {
    ($($type:ty),+) => {
        $(
            impl FieldValue for $type {
                fn to_value(&self) -> Value {
                    Value::from(*self)
                }
            }
        )+
    };
}

plain_field_values!(bool, i64, u32, f64);

macro_rules! id_field_values {
    ($($type:ty),+) => {
        $(
            impl FieldValue for $type {
                fn to_value(&self) -> Value {
                    Value::from(self.as_str())
                }
            }
        )+
    };
}

id_field_values!(String, EntityId, AreaId, FloorId, LabelId);

impl FieldValue for str {
    fn to_value(&self) -> Value {
        Value::from(self)
    }
}

impl FieldValue for Value {
    fn to_value(&self) -> Value {
        self.clone()
    }
}

impl FieldValue for Target {
    fn to_value(&self) -> Value {
        Value::Object(self.to_json())
    }
}

impl<T: FieldValue> FieldValue for Vec<T> {
    fn to_value(&self) -> Value {
        Value::Array(self.iter().map(FieldValue::to_value).collect())
    }
}

impl FieldValue for Duration {
    /// Hours, minutes, seconds and milliseconds, as Home Assistant's own duration fields
    /// write them. What is finer than a millisecond is dropped.
    fn to_value(&self) -> Value {
        let seconds = self.as_secs();
        let mut duration = Map::new();
        duration.insert("hours".to_owned(), Value::from(seconds / 3600));
        duration.insert("minutes".to_owned(), Value::from(seconds % 3600 / 60));
        duration.insert("seconds".to_owned(), Value::from(seconds % 60));
        duration.insert("milliseconds".to_owned(), Value::from(self.subsec_millis()));
        Value::Object(duration)
    }
}

impl FieldValue for Date {
    fn to_value(&self) -> Value {
        Value::from(self.to_string())
    }
}

/// `06:30:00`. Home Assistant reads whole seconds only.
fn time_text(time: Time) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        time.hour(),
        time.minute(),
        time.second()
    )
}

impl FieldValue for Time {
    fn to_value(&self) -> Value {
        Value::from(time_text(*self))
    }
}

impl FieldValue for DateTime {
    fn to_value(&self) -> Value {
        Value::from(format!("{} {}", self.date(), time_text(self.time())))
    }
}

/// A colour as red, green and blue, each from 0 to 255.
///
/// ```
/// use ha_runtime::service::Rgb;
///
/// assert_eq!(Rgb::from([255, 100, 0]), Rgb::new(255, 100, 0));
/// assert_eq!(Rgb::from((255, 100, 0)).green, 100);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    /// Red.
    pub red: u8,
    /// Green.
    pub green: u8,
    /// Blue.
    pub blue: u8,
}

impl Rgb {
    /// A colour from its three parts.
    #[must_use]
    pub const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }
}

impl From<[u8; 3]> for Rgb {
    fn from([red, green, blue]: [u8; 3]) -> Self {
        Self { red, green, blue }
    }
}

impl From<(u8, u8, u8)> for Rgb {
    fn from((red, green, blue): (u8, u8, u8)) -> Self {
        Self { red, green, blue }
    }
}

impl FieldValue for Rgb {
    fn to_value(&self) -> Value {
        Value::from(vec![self.red, self.green, self.blue])
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use jiff::civil::{date, time};
    use serde_json::json;

    use super::{
        Accepts, FieldValue, IntoTarget, Map, ResponseKind, Rgb, Service, ServiceCall, Target,
        TargetFor, Value, put, put_some,
    };
    use crate::entity::{Entity, EntityId, GenericEntity, Light, Sensor, Switch};
    use crate::ids::{AreaId, FloorId, LabelId};

    const PORCH: Light = Light::new("light.porch");
    const STUDIO: Light = Light::new("light.studio");
    const HEATER: Switch = Switch::new("switch.heater");
    const ATTIC: AreaId = AreaId::new("attic");
    const CELLAR: AreaId = AreaId::new("cellar");
    const UPSTAIRS: FloorId = FloorId::new("upstairs");
    const ENERGY: LabelId = LabelId::new("energy");

    fn json_of(target: impl IntoTarget) -> Value {
        Value::Object(target.into_target().to_json())
    }

    #[test]
    fn a_target_is_written_as_lists_without_the_empty_ones() {
        assert!(Target::new().is_empty());
        assert_eq!(Target::default(), Target::new());
        assert_eq!(json_of(Target::new()), json!({}));

        let target = Target::new()
            .entity(PORCH)
            .entities([HEATER])
            .area(ATTIC)
            .floor(UPSTAIRS)
            .label(ENERGY)
            .device("0123456789abcdef0123456789abcdef");
        assert!(!target.is_empty());
        assert_eq!(target.entity_ids(), [PORCH.id(), HEATER.id()]);
        assert_eq!(target.area_ids(), [ATTIC]);
        assert_eq!(target.floor_ids(), [UPSTAIRS]);
        assert_eq!(target.label_ids(), [ENERGY]);
        assert_eq!(target.device_ids(), ["0123456789abcdef0123456789abcdef"]);
        let expected = json!({
            "entity_id": ["light.porch", "switch.heater"],
            "area_id": ["attic"],
            "floor_id": ["upstairs"],
            "label_id": ["energy"],
            "device_id": ["0123456789abcdef0123456789abcdef"],
        });
        assert_eq!(json_of(target.clone()), expected);
        assert_eq!(serde_json::to_value(&target).unwrap(), expected);
        assert_eq!(target.to_value(), expected);

        // Each kind on its own makes the target non-empty.
        for target in [
            Target::new().entity(PORCH),
            Target::new().area(ATTIC),
            Target::new().floor(UPSTAIRS),
            Target::new().label(ENERGY),
            Target::new().device("d"),
        ] {
            assert!(!target.is_empty());
            assert_eq!(target.to_json().len(), 1);
        }
    }

    #[test]
    fn targets_add_up_in_order() {
        let target = Target::new()
            .area(ATTIC)
            .and(PORCH)
            .and([STUDIO])
            .and(Target::new().area(CELLAR).device("d"))
            .and(ENERGY);
        assert_eq!(
            json_of(target),
            json!({
                "entity_id": ["light.porch", "light.studio"],
                "area_id": ["attic", "cellar"],
                "label_id": ["energy"],
                "device_id": ["d"],
            })
        );
    }

    #[test]
    fn handles_lists_and_ids_are_targets() {
        let lights = json!({"entity_id": ["light.porch", "light.studio"]});
        assert_eq!(json_of(PORCH), json!({"entity_id": ["light.porch"]}));
        assert_eq!(json_of([PORCH, STUDIO]), lights);
        assert_eq!(json_of(&[PORCH, STUDIO][..]), lights);
        assert_eq!(json_of(vec![PORCH, STUDIO]), lights);
        assert_eq!(json_of(Vec::<Light>::new()), json!({}));
        // Entity ids, a sensor of any type and a generic handle are entities like the others.
        assert_eq!(
            json_of([PORCH.id(), HEATER.id()]),
            json!({"entity_id": ["light.porch", "switch.heater"]})
        );
        assert_eq!(
            json_of(Sensor::<f64>::new("sensor.attic_temperature")),
            json!({"entity_id": ["sensor.attic_temperature"]})
        );
        assert_eq!(
            json_of(GenericEntity::new("camera.porch")),
            json!({"entity_id": ["camera.porch"]})
        );

        let areas = json!({"area_id": ["attic", "cellar"]});
        assert_eq!(json_of(ATTIC), json!({"area_id": ["attic"]}));
        assert_eq!(json_of([ATTIC, CELLAR]), areas);
        assert_eq!(json_of(&[ATTIC, CELLAR][..]), areas);
        assert_eq!(json_of(vec![ATTIC, CELLAR]), areas);
        assert_eq!(json_of(UPSTAIRS), json!({"floor_id": ["upstairs"]}));
        assert_eq!(json_of([UPSTAIRS]), json!({"floor_id": ["upstairs"]}));
        assert_eq!(json_of(vec![UPSTAIRS]), json!({"floor_id": ["upstairs"]}));
        assert_eq!(json_of(ENERGY), json!({"label_id": ["energy"]}));
        assert_eq!(json_of(&[ENERGY][..]), json!({"label_id": ["energy"]}));

        let target = Target::new().entity(PORCH);
        assert_eq!(target.clone().into_target(), target);
    }

    /// `light.turn_on`, as generated code would write it.
    #[derive(Debug, Clone, PartialEq)]
    struct TurnOn {
        target: Target,
        transition: Option<f64>,
        brightness_pct: Option<i64>,
    }

    impl TurnOn {
        fn new(target: impl TargetFor<Self>) -> Self {
            Self {
                target: target.into_target(),
                transition: None,
                brightness_pct: None,
            }
        }
    }

    impl Service for TurnOn {
        const DOMAIN: &'static str = "light";
        const SERVICE: &'static str = "turn_on";
        const RESPONSE: ResponseKind = ResponseKind::None;

        fn target(&self) -> Option<&Target> {
            Some(&self.target)
        }

        fn data(&self) -> Map<String, Value> {
            let mut data = Map::new();
            put_some(&mut data, "transition", &self.transition);
            put_some(&mut data, "brightness_pct", &self.brightness_pct);
            data
        }
    }

    impl Accepts<Light> for TurnOn {}
    impl Accepts<EntityId> for TurnOn {}

    /// A service without a target that only works when asked for its answer.
    struct GetEvents {
        calendar: EntityId,
    }

    impl Service for GetEvents {
        const DOMAIN: &'static str = "calendar";
        const SERVICE: &'static str = "get_events";
        const RESPONSE: ResponseKind = ResponseKind::Required;

        fn target(&self) -> Option<&Target> {
            None
        }

        fn data(&self) -> Map<String, Value> {
            let mut data = Map::new();
            put(&mut data, "entity_id", &self.calendar);
            data
        }
    }

    /// A service that takes entities of any domain.
    struct UpdateEntity(Target);

    impl UpdateEntity {
        fn new(target: impl TargetFor<Self>) -> Self {
            Self(target.into_target())
        }
    }

    impl<E: Entity> Accepts<E> for UpdateEntity {}

    #[test]
    fn a_service_accepts_its_handles_and_everything_untyped() {
        let lights = json!({"entity_id": ["light.porch", "light.studio"]});
        for call in [
            TurnOn::new([PORCH, STUDIO]),
            TurnOn::new(&[PORCH, STUDIO][..]),
            TurnOn::new(vec![PORCH, STUDIO]),
            TurnOn::new([PORCH.id(), STUDIO.id()]),
        ] {
            assert_eq!(json_of(call.target), lights);
        }
        assert_eq!(
            json_of(TurnOn::new(PORCH).target),
            json!({"entity_id": ["light.porch"]})
        );
        // The way around the check, and everything Home Assistant resolves itself.
        assert_eq!(
            json_of(TurnOn::new(HEATER.id()).target),
            json!({"entity_id": ["switch.heater"]})
        );
        assert_eq!(
            json_of(TurnOn::new(ATTIC).target),
            json!({"area_id": ["attic"]})
        );
        assert_eq!(
            json_of(TurnOn::new([UPSTAIRS]).target),
            json!({"floor_id": ["upstairs"]})
        );
        assert_eq!(
            json_of(TurnOn::new(vec![ENERGY]).target),
            json!({"label_id": ["energy"]})
        );
        assert_eq!(
            json_of(TurnOn::new(Target::new().device("d")).target),
            json!({"device_id": ["d"]})
        );

        // Without a restriction every handle is taken, and the untyped targets too.
        assert_eq!(
            json_of(UpdateEntity::new(HEATER).0),
            json!({"entity_id": ["switch.heater"]})
        );
        assert_eq!(
            json_of(UpdateEntity::new([PORCH]).0),
            json!({"entity_id": ["light.porch"]})
        );
        assert_eq!(
            json_of(UpdateEntity::new(GenericEntity::new("camera.porch")).0),
            json!({"entity_id": ["camera.porch"]})
        );
        assert_eq!(
            json_of(UpdateEntity::new(ATTIC).0),
            json!({"area_id": ["attic"]})
        );
        assert_eq!(json_of(UpdateEntity::new(Target::new()).0), json!({}));
    }

    #[test]
    fn a_typed_service_becomes_the_exact_command() {
        let call = TurnOn {
            transition: Some(1.5),
            brightness_pct: Some(50),
            ..TurnOn::new(PORCH)
        };
        let wire = ServiceCall::of(&call);
        assert_eq!(wire, ServiceCall::from(&call));
        assert_eq!(wire.domain(), "light");
        assert_eq!(wire.service(), "turn_on");
        assert_eq!(wire.service_data().len(), 2);
        assert_eq!(wire.target_ref(), Some(&Target::new().entity(PORCH)));
        assert!(!wire.returns_response());
        assert_eq!(
            wire.to_command(),
            json!({
                "domain": "light",
                "service": "turn_on",
                "service_data": {"transition": 1.5, "brightness_pct": 50},
                "target": {"entity_id": ["light.porch"]},
            })
        );
        assert_eq!(
            wire.to_command().to_string(),
            serde_json::to_string(&json!({
                "domain": "light",
                "service": "turn_on",
                "service_data": {"transition": 1.5, "brightness_pct": 50},
                "target": {"entity_id": ["light.porch"]},
            }))
            .unwrap()
        );

        // Nothing set and nothing aimed at: neither key is sent.
        assert_eq!(
            ServiceCall::of(&TurnOn::new(Target::new())).to_command(),
            json!({"domain": "light", "service": "turn_on"})
        );
    }

    #[test]
    fn a_service_that_needs_its_answer_asks_for_it() {
        let call = GetEvents {
            calendar: EntityId::new("calendar.household"),
        };
        assert_eq!(
            ServiceCall::of(&call).to_command(),
            json!({
                "domain": "calendar",
                "service": "get_events",
                "service_data": {"entity_id": "calendar.household"},
                "return_response": true,
            })
        );
        // An optional answer is the caller's choice.
        let asked = ServiceCall::of(&TurnOn::new(PORCH)).return_response(true);
        assert!(asked.returns_response());
        assert_eq!(asked.to_command()["return_response"], json!(true));
        assert_eq!(
            ServiceCall::of(&call)
                .return_response(false)
                .to_command()
                .get("return_response"),
            None
        );
    }

    #[test]
    fn a_call_by_hand_is_the_raw_way() {
        let call = ServiceCall::new("notify", "mobile_app_tablet")
            .data(json!({"message": "Done", "title": "Old"}))
            .data(json!({"title": "Laundry"}))
            .field("data", json!({"tag": "washer"}))
            .target(Target::new().device("d").and(ATTIC));
        assert_eq!(
            call.to_command(),
            json!({
                "domain": "notify",
                "service": "mobile_app_tablet",
                "service_data": {
                    "message": "Done",
                    "title": "Laundry",
                    "data": {"tag": "washer"},
                },
                "target": {"device_id": ["d"], "area_id": ["attic"]},
            })
        );
        assert_eq!(
            ServiceCall::new("homeassistant", "check_config").to_command(),
            json!({"domain": "homeassistant", "service": "check_config"})
        );
        // An empty target is not sent.
        assert_eq!(
            ServiceCall::new("light", "turn_off")
                .target(Vec::<Light>::new())
                .data(json!({}))
                .to_command(),
            json!({"domain": "light", "service": "turn_off"})
        );
    }

    #[test]
    #[should_panic(expected = "the data of a service call is a JSON object, not an array")]
    fn data_that_is_not_an_object_is_refused() {
        let _ = ServiceCall::new("notify", "notify").data(json!(["message"]));
    }

    #[test]
    fn every_field_value_is_written_the_way_home_assistant_reads_it() {
        assert_eq!(true.to_value(), json!(true));
        assert_eq!(42_i64.to_value(), json!(42));
        assert_eq!((-3_i64).to_value(), json!(-3));
        assert_eq!(2700_u32.to_value(), json!(2700));
        assert_eq!(1.5_f64.to_value(), json!(1.5));
        assert_eq!(2.0_f64.to_value().to_string(), "2.0");
        assert_eq!(f64::NAN.to_value(), Value::Null);
        assert_eq!("eco".to_owned().to_value(), json!("eco"));
        assert_eq!(PORCH.id().to_value(), json!("light.porch"));
        assert_eq!(ATTIC.to_value(), json!("attic"));
        assert_eq!(UPSTAIRS.to_value(), json!("upstairs"));
        assert_eq!(ENERGY.to_value(), json!("energy"));
        assert_eq!(
            vec![PORCH.id(), HEATER.id()].to_value(),
            json!(["light.porch", "switch.heater"])
        );
        assert_eq!(Vec::<String>::new().to_value(), json!([]));
        assert_eq!(json!({"a": [1, null]}).to_value(), json!({"a": [1, null]}));
        assert_eq!(Rgb::new(255, 100, 0).to_value(), json!([255, 100, 0]));
        assert_eq!(Rgb::from([1, 2, 3]), Rgb::from((1, 2, 3)));

        assert_eq!(
            Duration::from_millis(3 * 3_600_000 + 25 * 60_000 + 7_000 + 250).to_value(),
            json!({"hours": 3, "minutes": 25, "seconds": 7, "milliseconds": 250})
        );
        assert_eq!(
            Duration::ZERO.to_value(),
            json!({"hours": 0, "minutes": 0, "seconds": 0, "milliseconds": 0})
        );
        // More than a day stays in hours; what is finer than a millisecond is dropped.
        assert_eq!(
            Duration::new(49 * 3600, 1_999_999).to_value(),
            json!({"hours": 49, "minutes": 0, "seconds": 0, "milliseconds": 1})
        );

        assert_eq!(date(2026, 1, 5).to_value(), json!("2026-01-05"));
        assert_eq!(time(6, 30, 0, 0).to_value(), json!("06:30:00"));
        assert_eq!(time(23, 5, 9, 999_000_000).to_value(), json!("23:05:09"));
        assert_eq!(
            date(2026, 12, 31).at(6, 5, 0, 0).to_value(),
            json!("2026-12-31 06:05:00")
        );
    }

    #[test]
    fn fields_are_put_under_their_key_and_only_when_set() {
        let mut data = Map::new();
        put(&mut data, "mode", "eco");
        put(&mut data, "level", &3_i64);
        put_some(&mut data, "transition", &Some(1.5));
        put_some(&mut data, "flash", &None::<String>);
        assert_eq!(
            Value::Object(data),
            json!({"mode": "eco", "level": 3, "transition": 1.5})
        );
    }
}
