//! Service calls as data: what is called, on what, and with which fields.
//!
//! Nothing here sends anything: [`Caller`](crate::call::Caller) does. A call is described by
//! a type that implements [`Service`] (usually a generated one, a struct per Home Assistant
//! service), and [`ServiceCall`] is the form it has on the wire. The parts:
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
//! - The value types of fields that have no type of their own in Rust: [`Rgb`], and [`Date`],
//!   [`Time`], [`DateTime`] and [`SignedDuration`] from `jiff`.
//! - [`codegen`]: how a field is written as JSON. Plumbing for generated code.
//!
//! # Which targets a service accepts
//!
//! A service type says what it can be aimed at with [`Accepts`], and takes its target as
//! `impl TargetFor<Self>`. The example is what generated code looks like, cut down to one
//! field:
//!
//! ```
//! use crabode::entity::{EntityId, Light, Switch};
//! use crabode::service::{
//!     Accepts, Map, ResponseKind, Service, ServiceCall, Target, TargetFor, Value,
//! };
//! use crabode::AreaId;
//! use serde_json::json;
//!
//! pub struct TurnOn {
//!     target: Target,
//!     brightness_pct: Option<f64>,
//! }
//!
//! impl TurnOn {
//!     pub fn new(target: impl TargetFor<Self>) -> Self {
//!         Self { target: target.into_target(), brightness_pct: None }
//!     }
//!
//!     pub fn brightness_pct(mut self, value: impl Into<f64>) -> Self {
//!         self.brightness_pct = Some(value.into());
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
//!         crabode::service::codegen::put_some(&mut data, "brightness_pct", &self.brightness_pct);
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
//! # use crabode::entity::{EntityId, Light, Switch};
//! # use crabode::service::{Accepts, IntoTarget, Target, TargetFor};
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
//! # use crabode::entity::{EntityId, Light, Switch};
//! # use crabode::service::{Accepts, IntoTarget, Target, TargetFor};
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
//! A list of handles can be given by reference (`&self.lights`, where that is a `Vec<Light>`).
//! A single handle cannot: it is `Copy`, and is passed as it is. The compiler says so (E0277:
//! `&Light` does not implement `IntoTarget`):
//!
//! ```compile_fail,E0277
//! # use crabode::entity::{EntityId, Light};
//! # use crabode::service::{Accepts, IntoTarget, Target, TargetFor};
//! # pub struct TurnOn { target: Target }
//! # impl TurnOn {
//! #     pub fn new(target: impl TargetFor<Self>) -> Self {
//! #         Self { target: target.into_target() }
//! #     }
//! # }
//! # impl Accepts<Light> for TurnOn {}
//! # impl Accepts<EntityId> for TurnOn {}
//! const PORCH: Light = Light::new("light.porch");
//! let _ = TurnOn::new(&PORCH);
//! ```
//!
//! A field has the type the service gives it, and a field the service does not have is not a
//! method. A brightness that is text is an error of the compiler (E0277: `&str` is not
//! `Into<f64>`), and so is a field that is spelled wrong (E0599: no method named
//! `brightness`). The twin of both, with the right field, compiles:
//!
//! ```
//! # use crabode::entity::{EntityId, Light, Switch};
//! # use crabode::service::{Accepts, Target, TargetFor};
//! # pub struct TurnOn { target: Target, brightness_pct: Option<f64> }
//! # impl TurnOn {
//! #     pub fn new(target: impl TargetFor<Self>) -> Self {
//! #         Self { target: target.into_target(), brightness_pct: None }
//! #     }
//! #     pub fn brightness_pct(mut self, value: impl Into<f64>) -> Self {
//! #         self.brightness_pct = Some(value.into());
//! #         self
//! #     }
//! # }
//! # impl Accepts<Light> for TurnOn {}
//! # impl Accepts<EntityId> for TurnOn {}
//! const PORCH: Light = Light::new("light.porch");
//! const HEATER: Switch = Switch::new("switch.heater");
//! let _ = TurnOn::new(PORCH).brightness_pct(50);
//! ```
//!
//! ```compile_fail,E0277
//! # use crabode::entity::{EntityId, Light, Switch};
//! # use crabode::service::{Accepts, Target, TargetFor};
//! # pub struct TurnOn { target: Target, brightness_pct: Option<f64> }
//! # impl TurnOn {
//! #     pub fn new(target: impl TargetFor<Self>) -> Self {
//! #         Self { target: target.into_target(), brightness_pct: None }
//! #     }
//! #     pub fn brightness_pct(mut self, value: impl Into<f64>) -> Self {
//! #         self.brightness_pct = Some(value.into());
//! #         self
//! #     }
//! # }
//! # impl Accepts<Light> for TurnOn {}
//! # impl Accepts<EntityId> for TurnOn {}
//! const PORCH: Light = Light::new("light.porch");
//! const HEATER: Switch = Switch::new("switch.heater");
//! let _ = TurnOn::new(PORCH).brightness_pct("half"); // does not compile
//! ```
//!
//! ```compile_fail,E0599
//! # use crabode::entity::{EntityId, Light, Switch};
//! # use crabode::service::{Accepts, Target, TargetFor};
//! # pub struct TurnOn { target: Target, brightness_pct: Option<f64> }
//! # impl TurnOn {
//! #     pub fn new(target: impl TargetFor<Self>) -> Self {
//! #         Self { target: target.into_target(), brightness_pct: None }
//! #     }
//! #     pub fn brightness_pct(mut self, value: impl Into<f64>) -> Self {
//! #         self.brightness_pct = Some(value.into());
//! #         self
//! #     }
//! # }
//! # impl Accepts<Light> for TurnOn {}
//! # impl Accepts<EntityId> for TurnOn {}
//! const PORCH: Light = Light::new("light.porch");
//! const HEATER: Switch = Switch::new("switch.heater");
//! let _ = TurnOn::new(PORCH).brightness(50); // does not compile
//! ```
//!
//! Handles of different types do not make one list (E0308: the elements of an array are of
//! one type). The twin takes their ids, which are all one type:
//!
//! ```
//! # use crabode::entity::{EntityId, Light, Switch};
//! # use crabode::service::{Accepts, Target, TargetFor};
//! # pub struct TurnOn { target: Target, brightness_pct: Option<f64> }
//! # impl TurnOn {
//! #     pub fn new(target: impl TargetFor<Self>) -> Self {
//! #         Self { target: target.into_target(), brightness_pct: None }
//! #     }
//! #     pub fn brightness_pct(mut self, value: impl Into<f64>) -> Self {
//! #         self.brightness_pct = Some(value.into());
//! #         self
//! #     }
//! # }
//! # impl Accepts<Light> for TurnOn {}
//! # impl Accepts<EntityId> for TurnOn {}
//! const PORCH: Light = Light::new("light.porch");
//! const HEATER: Switch = Switch::new("switch.heater");
//! let _ = TurnOn::new([PORCH.id(), HEATER.id()]);
//! ```
//!
//! ```compile_fail,E0308
//! # use crabode::entity::{EntityId, Light, Switch};
//! # use crabode::service::{Accepts, Target, TargetFor};
//! # pub struct TurnOn { target: Target, brightness_pct: Option<f64> }
//! # impl TurnOn {
//! #     pub fn new(target: impl TargetFor<Self>) -> Self {
//! #         Self { target: target.into_target(), brightness_pct: None }
//! #     }
//! #     pub fn brightness_pct(mut self, value: impl Into<f64>) -> Self {
//! #         self.brightness_pct = Some(value.into());
//! #         self
//! #     }
//! # }
//! # impl Accepts<Light> for TurnOn {}
//! # impl Accepts<EntityId> for TurnOn {}
//! const PORCH: Light = Light::new("light.porch");
//! const HEATER: Switch = Switch::new("switch.heater");
//! let _ = TurnOn::new([PORCH, HEATER]); // does not compile
//! ```
//!
//! A domain the runtime has no handle type for gets one from
//! [`define_handle!`](crate::define_handle), so that it is checked like the others: a service
//! for cameras takes neither a humidifier nor a
//! [`GenericEntity`](crate::entity::GenericEntity), whose domain the compiler does not know
//! (E0277 both):
//!
//! ```compile_fail,E0277
//! # use crabode::entity::EntityId;
//! # use crabode::service::{Accepts, IntoTarget, Target, TargetFor};
//! crabode::define_handle!(pub Camera, "camera");
//! crabode::define_handle!(pub Humidifier, "humidifier");
//!
//! pub struct Snapshot { target: Target }
//! impl Snapshot {
//!     pub fn new(target: impl TargetFor<Self>) -> Self {
//!         Self { target: target.into_target() }
//!     }
//! }
//! impl Accepts<Camera> for Snapshot {}
//! impl Accepts<EntityId> for Snapshot {}
//!
//! let _ = Snapshot::new(Camera::new("camera.porch"));
//! let _ = Snapshot::new(Humidifier::new("humidifier.attic")); // does not compile
//! ```
//!
//! ```compile_fail,E0277
//! # use crabode::entity::{EntityId, GenericEntity};
//! # use crabode::service::{Accepts, IntoTarget, Target, TargetFor};
//! # crabode::define_handle!(pub Camera, "camera");
//! # pub struct Snapshot { target: Target }
//! # impl Snapshot {
//! #     pub fn new(target: impl TargetFor<Self>) -> Self {
//! #         Self { target: target.into_target() }
//! #     }
//! # }
//! # impl Accepts<Camera> for Snapshot {}
//! # impl Accepts<EntityId> for Snapshot {}
//! let porch = GenericEntity::new("camera.porch");
//! let _ = Snapshot::new(porch.id()); // the way around the check
//! let _ = Snapshot::new(porch); // does not compile
//! ```
//!
//! The check is about the type of the handle and nothing more. An area, a floor, a label and
//! a [`Target`] built by hand are accepted by every service that has a target: Home Assistant
//! picks the entities in them that the service applies to. An [`EntityId`] is accepted by
//! every such service too. That is the deliberate way around the check, and the way to aim
//! one call at entities of several domains.
//!
//! # What the sender refuses
//!
//! Two things a call can be are mistakes that only show at run time, and [`ServiceCall`] has a
//! question for each, so that whatever sends the call can refuse it instead of sending it:
//!
//! - **An empty target** ([`ServiceCall::has_empty_target`]): a service that takes a target was
//!   aimed at a list with nothing in it, such as the lights that are on when none is. Home
//!   Assistant refuses such a call, and a service of a custom integration could read it as
//!   "everything". The sender skips it: there is nothing to do.
//! - **A number that is not one** ([`ServiceCall::null_fields`]): a field that was given a NaN
//!   or an infinity is written as `null`, which JSON has for it and Home Assistant refuses.
//!   The sender returns an error that names the field.
//! - **An entity that cannot do it** ([`ServiceCall::check_support`]): a generated service
//!   knows what Home Assistant says an entity must support for it and for each of its fields
//!   ([`Requirement`]): a feature such as `CoverEntityFeature.SET_POSITION`, or a colour mode.
//!   A sender that knows the states (every automation's does) returns an error that names the
//!   entity, the field and what it lacks. [`ServiceCall::unchecked`] sends the call anyway.
//!
//! # Generated code and this crate belong together
//!
//! The types of services are generated against one revision of this crate, and the two are
//! kept at one revision by whatever builds the automations. That matters for [`Accepts`]:
//! generated code implements it for its own types, so an implementation for every service
//! added here later (`impl<S: Service> Accepts<…> for S`) would collide with generated code
//! until that is generated again.

pub use jiff::SignedDuration;
pub use jiff::civil::{Date, DateTime, Time};
use serde::{Serialize, Serializer};
pub use serde_json::{Map, Value};

use crate::cache::StateCache;
use crate::entity::{Entity, EntityId};
use crate::ids::{AreaId, FloorId, LabelId};

mod requirement;

pub use requirement::{Requirement, Unsupported};

// ---------------------------------------------------------------------------------------------
// Targets
// ---------------------------------------------------------------------------------------------

/// What a service call is aimed at: any number of entities, areas, floors, labels and devices.
///
/// Each is in it once, in the order it was added first.
///
/// ```
/// use crabode::entity::Light;
/// use crabode::service::Target;
/// use crabode::AreaId;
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
        add(&mut self.entities, entity.id());
        self
    }

    /// Adds entities.
    #[must_use]
    pub fn entities<E: Entity>(mut self, entities: impl IntoIterator<Item = E>) -> Self {
        for entity in entities {
            add(&mut self.entities, entity.id());
        }
        self
    }

    /// Adds an area: every entity in it that the service applies to.
    #[must_use]
    pub fn area(mut self, area: AreaId) -> Self {
        add(&mut self.areas, area);
        self
    }

    /// Adds a floor: every entity in its areas that the service applies to.
    #[must_use]
    pub fn floor(mut self, floor: FloorId) -> Self {
        add(&mut self.floors, floor);
        self
    }

    /// Adds a label: every entity with it that the service applies to.
    #[must_use]
    pub fn label(mut self, label: LabelId) -> Self {
        add(&mut self.labels, label);
        self
    }

    /// Adds a device by its id: every entity of it that the service applies to.
    #[must_use]
    pub fn device(mut self, device_id: impl Into<String>) -> Self {
        add(&mut self.devices, device_id.into());
        self
    }

    /// Adds everything of another target.
    #[must_use]
    pub fn and(mut self, other: impl IntoTarget) -> Self {
        let other = other.into_target();
        other
            .entities
            .into_iter()
            .for_each(|id| add(&mut self.entities, id));
        other
            .areas
            .into_iter()
            .for_each(|id| add(&mut self.areas, id));
        other
            .floors
            .into_iter()
            .for_each(|id| add(&mut self.floors, id));
        other
            .labels
            .into_iter()
            .for_each(|id| add(&mut self.labels, id));
        other
            .devices
            .into_iter()
            .for_each(|id| add(&mut self.devices, id));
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

/// Adds `id` to `ids` unless it is there already. The lists are short: a home has hundreds
/// of entities, a call names a few.
fn add<T: PartialEq>(ids: &mut Vec<T>, id: T) {
    if !ids.contains(&id) {
        ids.push(id);
    }
}

impl From<Target> for crabode_client::command::TargetSelector {
    /// The same ids, for the target commands of `crabode_client::command`
    /// (`ExtractFromTarget`, `ExplainTarget`, ...).
    fn from(target: Target) -> Self {
        let mut selector = Self::new();
        selector.entity_id = target
            .entities
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect();
        selector.area_id = target
            .areas
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect();
        selector.floor_id = target
            .floors
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect();
        selector.label_id = target
            .labels
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect();
        selector.device_id = target.devices;
        selector
    }
}

impl Serialize for Target {
    /// Serializes as [`to_json`](Self::to_json).
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json().serialize(serializer)
    }
}

/// Something a service call can be aimed at.
///
/// That is an entity handle, a list of handles of one type (an array, a slice or a `Vec`, owned
/// or by reference), an area, a floor, a label, lists of those, or a [`Target`].
///
/// ```
/// use crabode::entity::Light;
/// use crabode::service::IntoTarget;
/// use crabode::LabelId;
///
/// const PORCH: Light = Light::new("light.porch");
/// const STUDIO: Light = Light::new("light.studio");
/// assert_eq!([PORCH, STUDIO].into_target().entity_ids(), [PORCH.id(), STUDIO.id()]);
/// let lights = vec![PORCH, STUDIO];
/// assert_eq!((&lights).into_target().entity_ids().len(), 2);
/// assert_eq!(LabelId::new("energy").into_target().label_ids().len(), 1);
/// ```
#[diagnostic::on_unimplemented(
    message = "a service call cannot be aimed at a `{Self}`",
    label = "not an entity handle, a list of handles, an area, a floor, a label or a `Target`",
    note = "a handle is `Copy`: pass it as it is, not by reference (`light` or `*light`, not \
            `&light`)",
    note = "a list of handles is an array, a slice or a `Vec` of handles of one type, owned or \
            by reference; for entities of several domains use their entity ids (`.id()`) or a \
            `Target`"
)]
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

impl<E: Entity, const N: usize> IntoTarget for &[E; N] {
    type Kind = E;

    fn into_target(self) -> Target {
        Target::new().entities(self.iter().copied())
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

impl<E: Entity> IntoTarget for &Vec<E> {
    type Kind = E;

    fn into_target(self) -> Target {
        Target::new().entities(self.iter().copied())
    }
}

impl IntoTarget for Target {
    type Kind = EntityId;

    fn into_target(self) -> Target {
        self
    }
}

macro_rules! id_targets {
    ($( $id:ty, $add:ident; )+) => {
        $(
            impl IntoTarget for $id {
                type Kind = EntityId;

                fn into_target(self) -> Target {
                    Target::new().$add(self)
                }
            }

            impl<const N: usize> IntoTarget for [$id; N] {
                type Kind = EntityId;

                fn into_target(self) -> Target {
                    self.into_iter().fold(Target::new(), Target::$add)
                }
            }

            impl<const N: usize> IntoTarget for &[$id; N] {
                type Kind = EntityId;

                fn into_target(self) -> Target {
                    self.iter().copied().fold(Target::new(), Target::$add)
                }
            }

            impl IntoTarget for &[$id] {
                type Kind = EntityId;

                fn into_target(self) -> Target {
                    self.iter().copied().fold(Target::new(), Target::$add)
                }
            }

            impl IntoTarget for Vec<$id> {
                type Kind = EntityId;

                fn into_target(self) -> Target {
                    self.into_iter().fold(Target::new(), Target::$add)
                }
            }

            impl IntoTarget for &Vec<$id> {
                type Kind = EntityId;

                fn into_target(self) -> Target {
                    self.iter().copied().fold(Target::new(), Target::$add)
                }
            }
        )+
    };
}

id_targets! {
    AreaId, area;
    FloorId, floor;
    LabelId, label;
}

/// A handle, or a list of handles of one type, looked at as a target without being given away.
///
/// It is implemented for every handle and for every slice of handles, and with that for
/// everything that is a slice underneath: arrays, vectors, and references to them. The
/// generated extension traits are built on it, which is why their methods can be called on
/// a list that is only borrowed:
///
/// ```
/// use crabode::entity::Light;
/// use crabode::service::AsTarget;
///
/// struct Hallway {
///     lights: Vec<Light>,
/// }
///
/// impl Hallway {
///     fn count(&self) -> usize {
///         // `self.lights` stays where it is.
///         self.lights.as_target().entity_ids().len()
///     }
/// }
///
/// let hallway = Hallway { lights: vec![Light::new("light.hall"), Light::new("light.stairs")] };
/// assert_eq!(hallway.count(), 2);
/// assert_eq!(Light::new("light.hall").as_target().entity_ids().len(), 1);
/// ```
///
/// A trait that is implemented for everything of one kind has its methods on handles of that
/// kind and on lists of them, and on nothing else. This is the shape of a generated
/// extension trait, and a switch has no such method (E0599):
///
/// ```compile_fail,E0599
/// use crabode::entity::{Light, Switch};
/// use crabode::service::{AsTarget, Target};
///
/// trait LightExt: AsTarget<Kind = Light> {
///     fn lights(&self) -> Target {
///         self.as_target()
///     }
/// }
/// impl<T: AsTarget<Kind = Light> + ?Sized> LightExt for T {}
///
/// let _ = [Light::new("light.hall")].lights();
/// let _ = Switch::new("switch.heater").lights(); // does not compile
/// ```
pub trait AsTarget {
    /// The handle type: see [`IntoTarget::Kind`].
    type Kind;

    /// The target.
    fn as_target(&self) -> Target;
}

impl<E: Entity> AsTarget for E {
    type Kind = E;

    fn as_target(&self) -> Target {
        Target::new().entity(*self)
    }
}

impl<E: Entity> AsTarget for [E] {
    type Kind = E;

    fn as_target(&self) -> Target {
        Target::new().entities(self.iter().copied())
    }
}

/// Says that a service can be aimed at targets of the kind `K` (see [`IntoTarget::Kind`]):
/// `impl Accepts<Light> for TurnOn {}`.
///
/// Generated code implements it per service, from the target Home Assistant describes:
///
/// - for the handle type of every domain the service is restricted to (a domain the runtime
///   has no handle type for gets one in the generated code:
///   [`define_handle!`](crate::define_handle));
/// - for [`EntityId`], always. That covers entity ids, areas, floors, labels and a
///   [`Target`]: everything the compiler does not know the domain of;
/// - for every `E: Entity` when the service takes entities of any domain.
///
/// See the [module documentation](self) for an example, and for what does not compile.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be aimed at `{K}`",
    label = "this service does not take a `{K}` as its target",
    note = "if `{K}` is a reference to a handle (`&light`): a handle is `Copy`, pass it as it \
            is (`light` or `*light`)",
    note = "if `{K}` is a handle of another domain: Home Assistant describes this service for \
            other domains. To aim it at this entity anyway, pass its entity id (`.id()`): an \
            `EntityId` is accepted by every service that has a target"
)]
pub trait Accepts<K> {}

/// A target that the service `S` accepts: any [`IntoTarget`] of a kind that `S` [`Accepts`].
///
/// This is what a generated constructor takes: `fn new(target: impl TargetFor<Self>)`. It is
/// implemented for everything it can be; there is nothing to implement by hand.
#[diagnostic::on_unimplemented(
    message = "`{S}` cannot be aimed at a `{Self}`",
    label = "not a target this service takes",
    note = "a target is an entity handle, a list of handles of one type (an array, a slice or a \
            `Vec`, owned or by reference), an `AreaId`, a `FloorId`, a `LabelId`, an `EntityId` \
            or a `Target`",
    note = "a handle is `Copy`: pass it as it is, not by reference (`light` or `*light`, not \
            `&light`)"
)]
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

    /// What an entity must support for this call: for the service, and for each field that
    /// was set. Generated code lists what Home Assistant describes; the default is nothing.
    fn requirements(&self) -> Vec<Requirement> {
        Vec::new()
    }
}

/// A service call in the form it has on the wire: the fields of a `call_service` WebSocket
/// message.
///
/// It is built from a typed service with [`of`](Self::of), or by hand for a service that
/// has no generated type. By hand nothing is checked:
///
/// ```
/// use crabode::entity::EntityId;
/// use crabode::service::ServiceCall;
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
///
/// Before a call is sent, two questions are worth asking it, because the answer shows a
/// mistake that Home Assistant would only refuse: [`has_empty_target`](Self::has_empty_target)
/// (a list of entities with nothing in it: the sender skips the call, there is nothing to do)
/// and [`null_fields`](Self::null_fields) (a number that was NaN or infinite: the sender
/// returns an error that names the field).
///
/// A call made from a typed service also carries what the entities it names must support
/// ([`requirements`](Self::requirements)); it is not part of the message, and two calls are
/// equal when their messages are.
#[derive(Debug, Clone)]
pub struct ServiceCall {
    domain: String,
    service: String,
    service_data: Value,
    target: Option<Target>,
    return_response: bool,
    requirements: Vec<Requirement>,
}

impl PartialEq for ServiceCall {
    fn eq(&self, other: &Self) -> bool {
        self.domain == other.domain
            && self.service == other.service
            && self.service_data == other.service_data
            && self.target == other.target
            && self.return_response == other.return_response
    }
}

impl ServiceCall {
    /// A call of `domain.service` with no fields and no target.
    #[must_use]
    pub fn new(domain: impl Into<String>, service: impl Into<String>) -> Self {
        Self {
            domain: domain.into(),
            service: service.into(),
            service_data: Value::Object(Map::new()),
            target: None,
            return_response: false,
            requirements: Vec::new(),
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
            service_data: Value::Object(service.data()),
            target: service.target().cloned(),
            return_response: S::RESPONSE == ResponseKind::Required,
            requirements: service.requirements(),
        }
    }

    /// Adds fields: the entries of a JSON object, such as `json!({"message": "Hello"})`. A
    /// field that is there already gets the new value.
    ///
    /// The data of a service is an object. Anything else that is given here is kept as it
    /// is, in place of the fields so far, and sent: Home Assistant refuses it, and the error
    /// comes back from the call.
    #[must_use]
    pub fn data(mut self, data: Value) -> Self {
        match (&mut self.service_data, data) {
            (Value::Object(fields), Value::Object(data)) => fields.extend(data),
            (_, data) => self.service_data = data,
        }
        self
    }

    /// Sets one field. If the data so far is not an object (see [`data`](Self::data)), the
    /// field is all that is left of it.
    #[must_use]
    pub fn field(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        if !self.service_data.is_object() {
            self.service_data = Value::Object(Map::new());
        }
        if let Value::Object(fields) = &mut self.service_data {
            fields.insert(key.into(), value.into());
        }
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

    /// The data of the call: an object with the fields, unless [`data`](Self::data) was
    /// given something else.
    #[must_use]
    pub fn service_data(&self) -> &Value {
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

    /// What the entities this call names must support: those of the typed service it was made
    /// from, and any that were [added](Self::require).
    #[must_use]
    pub fn requirements(&self) -> &[Requirement] {
        &self.requirements
    }

    /// Adds something the entities this call names must support.
    #[must_use]
    pub fn require(mut self, requirement: Requirement) -> Self {
        self.requirements.push(requirement);
        self
    }

    /// The same call without its [requirements](Self::requirements): it is sent whatever the
    /// entities report, and Home Assistant decides. The way around the check, for an entity
    /// that does more than it says.
    ///
    /// ```
    /// use crabode::entity::Cover;
    /// use crabode::features::CoverFeatures;
    /// use crabode::service::{Requirement, ServiceCall};
    ///
    /// let call = ServiceCall::new("cover", "set_cover_position")
    ///     .target(Cover::new("cover.gate"))
    ///     .field("position", 40)
    ///     .require(Requirement::service_features(&[CoverFeatures::SET_POSITION]));
    /// assert_eq!(call.requirements().len(), 1);
    /// assert!(call.unchecked().requirements().is_empty());
    /// ```
    #[must_use]
    pub fn unchecked(mut self) -> Self {
        self.requirements.clear();
        self
    }

    /// Whether every entity this call names meets its [requirements](Self::requirements), as
    /// the entities are in `states`. Only entities named in the target are checked: Home
    /// Assistant itself leaves out the members of an area, a floor, a label or a device that
    /// do not support a service, and refuses only an entity that was named. An entity that is
    /// not in `states`, or that reports nothing a requirement asks about, is not refused.
    ///
    /// # Errors
    ///
    /// The first entity and requirement that do not match, in the order of the target and
    /// then of the requirements.
    pub fn check_support(&self, states: &StateCache) -> Result<(), Unsupported> {
        let Some(target) = &self.target else {
            return Ok(());
        };
        if self.requirements.is_empty() {
            return Ok(());
        }
        for &entity in target.entity_ids() {
            let Some(state) = states.get_raw(entity) else {
                continue;
            };
            for requirement in &self.requirements {
                requirement.check(entity, state)?;
            }
        }
        Ok(())
    }

    /// Whether the call has a target with nothing in it: it was aimed, and at nothing, such
    /// as `Vec::<Light>::new()`. A call that was never given a target is not meant here.
    ///
    /// Such a call is sent without a `target` (see [`to_command`](Self::to_command)), which
    /// Home Assistant refuses for its own services and which a service of a custom
    /// integration could read as "everything". Whatever sends calls asks this first and
    /// skips the call: with no entity to act on there is nothing to do.
    #[must_use]
    pub fn has_empty_target(&self) -> bool {
        self.target.as_ref().is_some_and(Target::is_empty)
    }

    /// The keys of the fields whose value is `null`, in the order of the data.
    ///
    /// A number field that was given a NaN or an infinity is written as `null`, because JSON
    /// has no such numbers. Home Assistant refuses a `null` where it expects a value, with
    /// an error that does not say how it came about. Whatever sends calls asks this first
    /// and returns an error that names the fields. (A `null` that was put there on purpose,
    /// in a field that takes any JSON, is listed too.)
    #[must_use]
    pub fn null_fields(&self) -> Vec<&str> {
        match &self.service_data {
            Value::Object(fields) => fields
                .iter()
                .filter(|(_, value)| value.is_null())
                .map(|(key, _)| key.as_str())
                .collect(),
            _ => Vec::new(),
        }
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
        let no_fields = matches!(&self.service_data, Value::Object(fields) if fields.is_empty());
        if !no_fields {
            command.insert("service_data".to_owned(), self.service_data.clone());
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

/// A colour as red, green and blue, each from 0 to 255.
///
/// ```
/// use crabode::service::Rgb;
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

/// Plumbing for generated code: how the value of a field is written as JSON.
///
/// The types of services that `crabode-codegen` writes call these from their
/// [`Service::data`]. Nothing here is meant to be called by hand, and
/// it changes with the generator.
pub mod codegen {
    use std::time::Duration;

    use super::{
        AreaId, Date, DateTime, EntityId, FloorId, LabelId, Map, Rgb, SignedDuration, Target, Time,
        Value,
    };

    /// A value of a service field, and how Home Assistant wants it written.
    ///
    /// | Type | JSON |
    /// |---|---|
    /// | `bool`, `i64`, `u32` | the value |
    /// | `f64` | a whole number as an integer (`50`, not `50.0`), any other as it is, and one that is not finite as `null` |
    /// | `String`, `str` | a string |
    /// | [`EntityId`], [`AreaId`], [`FloorId`], [`LabelId`] | the id, a string |
    /// | [`Target`] | `{"entity_id": [..], "area_id": [..], …}` |
    /// | [`Rgb`] | `[red, green, blue]` |
    /// | [`Duration`] | `{"hours": .., "minutes": .., "seconds": .., "milliseconds": ..}` |
    /// | [`SignedDuration`] | the same, with every part negative for a negative duration |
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

    plain_field_values!(bool, i64, u32);

    /// The largest whole number up to which every whole number is an `f64`: 2^53.
    const EXACT: f64 = 9_007_199_254_740_992.0;

    impl FieldValue for f64 {
        /// A whole number is written as an integer, because some services take nothing else
        /// where they expect one: `50`, not `50.0`. A number that is not finite is `null`:
        /// see [`ServiceCall::null_fields`](super::ServiceCall::null_fields).
        fn to_value(&self) -> Value {
            if self.fract() == 0.0 && self.abs() <= EXACT {
                // Whole and within the range of an `i64`: the cast is exact.
                #[expect(clippy::cast_possible_truncation)]
                Value::from(*self as i64)
            } else {
                // `null` for NaN and the infinities.
                Value::from(*self)
            }
        }
    }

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

    impl FieldValue for Rgb {
        fn to_value(&self) -> Value {
            Value::from(vec![self.red, self.green, self.blue])
        }
    }

    /// Home Assistant's own form of a duration. It adds the parts up, so a negative duration
    /// is one whose parts are all negative.
    fn duration(seconds: i64, milliseconds: i32) -> Value {
        let mut duration = Map::new();
        duration.insert("hours".to_owned(), Value::from(seconds / 3600));
        duration.insert("minutes".to_owned(), Value::from(seconds % 3600 / 60));
        duration.insert("seconds".to_owned(), Value::from(seconds % 60));
        duration.insert("milliseconds".to_owned(), Value::from(milliseconds));
        Value::Object(duration)
    }

    impl FieldValue for Duration {
        /// Hours, minutes, seconds and milliseconds. What is finer than a millisecond is
        /// dropped, and a duration longer than Home Assistant can hold is as long as it can
        /// hold.
        fn to_value(&self) -> Value {
            let seconds = i64::try_from(self.as_secs()).unwrap_or(i64::MAX);
            // Below 1000: it fits.
            duration(seconds, i32::try_from(self.subsec_millis()).unwrap_or(0))
        }
    }

    impl FieldValue for SignedDuration {
        /// Hours, minutes, seconds and milliseconds, each negative or zero for a negative
        /// duration. What is finer than a millisecond is dropped.
        fn to_value(&self) -> Value {
            duration(self.as_secs(), self.subsec_millis())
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
}

#[cfg(test)]
// The borrowed and the owned forms of a list are what is tested here, each on purpose.
#[allow(
    clippy::needless_borrow,
    clippy::needless_borrows_for_generic_args,
    clippy::useless_vec
)]
mod tests {
    use std::time::Duration;

    use jiff::civil::{date, time};
    use serde_json::json;

    use super::codegen::{FieldValue, put, put_some};
    use super::{
        Accepts, AsTarget, IntoTarget, Map, ResponseKind, Rgb, Service, ServiceCall,
        SignedDuration, Target, TargetFor, Value,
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
    fn a_target_becomes_the_selector_of_the_target_commands() {
        let target = Target::new()
            .entity(Light::new("light.porch"))
            .area(AreaId::new("attic"))
            .device("fictional_device");
        let selector = crabode_client::command::TargetSelector::from(target.clone());
        assert_eq!(
            serde_json::to_value(&selector).expect("JSON"),
            serde_json::to_value(&target).expect("JSON")
        );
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
    fn a_target_names_everything_once_in_the_order_it_came_first() {
        let target = Target::new()
            .entity(STUDIO)
            .entities([PORCH, STUDIO, PORCH])
            .entity(PORCH.id())
            .area(ATTIC)
            .area(ATTIC)
            .floor(UPSTAIRS)
            .floor(UPSTAIRS)
            .label(ENERGY)
            .label(ENERGY)
            .device("d")
            .device(String::from("d"))
            .and(
                Target::new()
                    .entity(PORCH)
                    .entity(HEATER)
                    .area(ATTIC)
                    .device("d"),
            )
            .and([CELLAR, ATTIC]);
        assert_eq!(
            json_of(target),
            json!({
                "entity_id": ["light.studio", "light.porch", "switch.heater"],
                "area_id": ["attic", "cellar"],
                "floor_id": ["upstairs"],
                "label_id": ["energy"],
                "device_id": ["d"],
            })
        );
        // Every way into a target does it.
        let once = json!({"entity_id": ["light.porch"]});
        assert_eq!(json_of([PORCH, PORCH]), once);
        assert_eq!(json_of(vec![PORCH, PORCH]), once);
        assert_eq!(json_of(&[PORCH, PORCH][..]), once);
        assert_eq!(json_of(&vec![PORCH, PORCH]), once);
        assert_eq!(Value::Object([PORCH, PORCH].as_target().to_json()), once);
        assert_eq!(json_of([ATTIC, ATTIC]), json!({"area_id": ["attic"]}));
        assert_eq!(
            json_of(vec![ENERGY, ENERGY]),
            json!({"label_id": ["energy"]})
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
        // By reference: a list that stays where it is.
        let list = vec![PORCH, STUDIO];
        let array = [PORCH, STUDIO];
        assert_eq!(json_of(&list), lights);
        assert_eq!(json_of(&array), lights);
        assert_eq!(list.len() + array.len(), 4);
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
        assert_eq!(json_of(&[ATTIC, CELLAR]), areas);
        assert_eq!(json_of(&[ATTIC, CELLAR][..]), areas);
        assert_eq!(json_of(vec![ATTIC, CELLAR]), areas);
        assert_eq!(json_of(&vec![ATTIC, CELLAR]), areas);
        assert_eq!(json_of(UPSTAIRS), json!({"floor_id": ["upstairs"]}));
        assert_eq!(json_of([UPSTAIRS]), json!({"floor_id": ["upstairs"]}));
        assert_eq!(json_of(vec![UPSTAIRS]), json!({"floor_id": ["upstairs"]}));
        assert_eq!(json_of(ENERGY), json!({"label_id": ["energy"]}));
        assert_eq!(json_of(&[ENERGY][..]), json!({"label_id": ["energy"]}));

        let target = Target::new().entity(PORCH);
        assert_eq!(target.clone().into_target(), target);
    }

    /// What a generated extension trait is: methods on everything that is a handle or a slice
    /// of handles underneath.
    trait LightExt: AsTarget<Kind = Light> {
        fn turn_on(&self) -> TurnOn {
            TurnOn::new(self.as_target())
        }
    }

    impl<T: AsTarget<Kind = Light> + ?Sized> LightExt for T {}

    struct Hallway {
        lights: Vec<Light>,
        pair: [Light; 2],
    }

    impl Hallway {
        /// Behind `&self`: nothing can be moved out, and nothing has to be.
        fn on(&self) -> (TurnOn, TurnOn) {
            (self.lights.turn_on(), self.pair.turn_on())
        }
    }

    #[test]
    fn a_borrowed_handle_or_list_is_a_target_without_being_given_away() {
        let lights = json!({"entity_id": ["light.porch", "light.studio"]});
        let one = json!({"entity_id": ["light.porch"]});
        let target = |call: TurnOn| json_of(call.target);

        assert_eq!(target(PORCH.turn_on()), one);
        assert_eq!(target([PORCH, STUDIO].turn_on()), lights);
        assert_eq!(target(vec![PORCH, STUDIO].turn_on()), lights);
        let list = vec![PORCH, STUDIO];
        let slice: &[Light] = &list;
        assert_eq!(target(list.turn_on()), lights);
        assert_eq!(target(slice.turn_on()), lights);
        assert_eq!(target((&list).turn_on()), lights);
        assert_eq!(target((&&list).turn_on()), lights);
        // Still here.
        assert_eq!(list.len(), 2);
        let boxed: Box<[Light]> = list.clone().into_boxed_slice();
        assert_eq!(target(boxed.turn_on()), lights);

        let hallway = Hallway {
            lights: list,
            pair: [PORCH, STUDIO],
        };
        let (from_vec, from_array) = hallway.on();
        assert_eq!(target(from_vec), lights);
        assert_eq!(target(from_array), lights);
        assert_eq!(target(TurnOn::new(&hallway.lights)), lights);
        assert_eq!(target(TurnOn::new(&hallway.pair)), lights);
    }

    /// `light.turn_on`, as generated code would write it.
    #[derive(Debug, Clone, PartialEq)]
    struct TurnOn {
        target: Target,
        transition: Option<f64>,
        brightness_pct: Option<f64>,
    }

    impl TurnOn {
        fn new(target: impl TargetFor<Self>) -> Self {
            Self {
                target: target.into_target(),
                transition: None,
                brightness_pct: None,
            }
        }

        fn transition(mut self, value: impl Into<f64>) -> Self {
            self.transition = Some(value.into());
            self
        }

        fn brightness_pct(mut self, value: impl Into<f64>) -> Self {
            self.brightness_pct = Some(value.into());
            self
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
            TurnOn::new(&[PORCH, STUDIO]),
            TurnOn::new(&[PORCH, STUDIO][..]),
            TurnOn::new(vec![PORCH, STUDIO]),
            TurnOn::new(&vec![PORCH, STUDIO]),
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
        let call = TurnOn::new(PORCH).transition(1.5).brightness_pct(50);
        let wire = ServiceCall::of(&call);
        assert_eq!(wire, ServiceCall::from(&call));
        assert_eq!(wire.domain(), "light");
        assert_eq!(wire.service(), "turn_on");
        assert_eq!(
            wire.service_data(),
            &json!({"transition": 1.5, "brightness_pct": 50})
        );
        assert_eq!(wire.target_ref(), Some(&Target::new().entity(PORCH)));
        assert!(!wire.returns_response());
        let expected = json!({
            "domain": "light",
            "service": "turn_on",
            "service_data": {"transition": 1.5, "brightness_pct": 50},
            "target": {"entity_id": ["light.porch"]},
        });
        assert_eq!(wire.to_command(), expected);
        // To the letter: a whole number is an integer on the wire, not `50.0`.
        assert_eq!(
            wire.to_command().to_string(),
            serde_json::to_string(&expected).unwrap()
        );
        assert!(
            wire.to_command()
                .to_string()
                .contains("\"brightness_pct\":50,")
        );

        // Nothing set and nothing aimed at: neither key is sent.
        assert_eq!(
            ServiceCall::of(&TurnOn::new(Target::new())).to_command(),
            json!({"domain": "light", "service": "turn_on"})
        );
    }

    #[test]
    fn a_number_takes_whole_numbers_and_fractions() {
        // A whole number as it is written, a float, and the smaller number types.
        for (call, json) in [
            (TurnOn::new(PORCH).transition(1), json!(1)),
            (TurnOn::new(PORCH).transition(0.5), json!(0.5)),
            (TurnOn::new(PORCH).transition(2.0), json!(2)),
            (TurnOn::new(PORCH).transition(3_u8), json!(3)),
            (TurnOn::new(PORCH).transition(-4_i32), json!(-4)),
            (TurnOn::new(PORCH).transition(0.25_f32), json!(0.25)),
        ] {
            assert_eq!(call.data()["transition"], json);
        }
    }

    #[test]
    fn a_call_says_when_it_was_aimed_at_nothing() {
        // Aimed at a list with nothing in it: no target is sent, and the call says so.
        let call = ServiceCall::of(&TurnOn::new(Vec::<Light>::new()));
        assert!(call.has_empty_target());
        assert_eq!(call.to_command().get("target"), None);
        assert!(ServiceCall::of(&TurnOn::new(Target::new())).has_empty_target());
        assert!(
            ServiceCall::new("light", "turn_off")
                .target(&[] as &[Light])
                .has_empty_target()
        );
        // Aimed at something, or a call that has no target to begin with.
        assert!(!ServiceCall::of(&TurnOn::new(PORCH)).has_empty_target());
        assert!(!ServiceCall::of(&TurnOn::new(ATTIC)).has_empty_target());
        let events = GetEvents {
            calendar: EntityId::new("calendar.household"),
        };
        assert!(!ServiceCall::of(&events).has_empty_target());
        assert!(!ServiceCall::new("homeassistant", "restart").has_empty_target());
    }

    #[test]
    fn a_call_names_the_fields_that_are_null() {
        let call = TurnOn::new(PORCH)
            .transition(f64::NAN)
            .brightness_pct(f64::INFINITY);
        let wire = ServiceCall::of(&call);
        assert_eq!(
            wire.service_data(),
            &json!({"transition": null, "brightness_pct": null})
        );
        let mut null = wire.null_fields();
        null.sort_unstable();
        assert_eq!(null, ["brightness_pct", "transition"]);

        let fine = ServiceCall::of(&TurnOn::new(PORCH).transition(1));
        assert_eq!(fine.null_fields(), [] as [&str; 0]);
        // Only the fields themselves: what is inside a value is the caller's.
        let nested = ServiceCall::new("notify", "notify")
            .field("data", json!({"tag": null}))
            .field("title", Value::Null);
        assert_eq!(nested.null_fields(), ["title"]);
        assert_eq!(
            ServiceCall::new("notify", "notify")
                .data(json!([null]))
                .null_fields(),
            [] as [&str; 0]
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
        // An empty target is not sent, and neither is data without fields.
        assert_eq!(
            ServiceCall::new("light", "turn_off")
                .target(Vec::<Light>::new())
                .data(json!({}))
                .to_command(),
            json!({"domain": "light", "service": "turn_off"})
        );
    }

    #[test]
    fn data_that_is_not_an_object_is_kept_and_sent_for_home_assistant_to_refuse() {
        let call = ServiceCall::new("notify", "notify")
            .field("title", "Lost")
            .data(json!(["message"]));
        assert_eq!(call.service_data(), &json!(["message"]));
        assert_eq!(
            call.to_command(),
            json!({"domain": "notify", "service": "notify", "service_data": ["message"]})
        );
        assert_eq!(
            ServiceCall::new("notify", "notify")
                .data(Value::Null)
                .to_command(),
            json!({"domain": "notify", "service": "notify", "service_data": null})
        );
        // An object after it starts over, and so does a field.
        assert_eq!(
            call.clone()
                .data(json!({"message": "Hello"}))
                .service_data(),
            &json!({"message": "Hello"})
        );
        assert_eq!(
            call.field("message", "Hello").service_data(),
            &json!({"message": "Hello"})
        );
    }

    #[test]
    fn every_field_value_is_written_the_way_home_assistant_reads_it() {
        assert_eq!(true.to_value(), json!(true));
        assert_eq!(42_i64.to_value(), json!(42));
        assert_eq!((-3_i64).to_value(), json!(-3));
        assert_eq!(2700_u32.to_value(), json!(2700));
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

        assert_eq!(date(2026, 1, 5).to_value(), json!("2026-01-05"));
        assert_eq!(time(6, 30, 0, 0).to_value(), json!("06:30:00"));
        assert_eq!(time(23, 5, 9, 999_000_000).to_value(), json!("23:05:09"));
        assert_eq!(
            date(2026, 12, 31).at(6, 5, 0, 0).to_value(),
            json!("2026-12-31 06:05:00")
        );
    }

    #[test]
    fn a_number_is_an_integer_on_the_wire_when_it_is_whole() {
        for (number, text) in [
            (50.0, "50"),
            (0.0, "0"),
            (-0.0, "0"),
            (-255.0, "-255"),
            (1e3, "1000"),
            (9_007_199_254_740_992.0, "9007199254740992"),
            (-9_007_199_254_740_992.0, "-9007199254740992"),
            (1.5, "1.5"),
            (-0.25, "-0.25"),
            (0.1, "0.1"),
            (f64::NAN, "null"),
            (f64::INFINITY, "null"),
            (f64::NEG_INFINITY, "null"),
        ] {
            assert_eq!(number.to_value().to_string(), text, "{number}");
        }
        assert!(50.0_f64.to_value().is_i64());
        assert!(1.5_f64.to_value().is_f64());
        // Whole, but past the numbers an `f64` holds exactly: left as the float it is.
        for number in [1e16, -1e16, 1e300] {
            assert!(number.to_value().is_f64(), "{number}");
            assert_eq!(number.to_value().as_f64(), Some(number));
        }
    }

    #[test]
    fn a_duration_is_hours_minutes_seconds_and_milliseconds() {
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
        assert_eq!(Duration::MAX.to_value()["hours"], json!(i64::MAX / 3600));

        // With a sign: every part of a negative duration is negative, so that they add up.
        assert_eq!(
            SignedDuration::from_millis(-(3_600_000 + 30 * 60_000 + 15_000 + 500)).to_value(),
            json!({"hours": -1, "minutes": -30, "seconds": -15, "milliseconds": -500})
        );
        assert_eq!(
            SignedDuration::from_secs(-30).to_value(),
            json!({"hours": 0, "minutes": 0, "seconds": -30, "milliseconds": 0})
        );
        assert_eq!(
            SignedDuration::from_millis(-250).to_value(),
            json!({"hours": 0, "minutes": 0, "seconds": 0, "milliseconds": -250})
        );
        assert_eq!(
            SignedDuration::from_secs(90 * 60).to_value(),
            json!({"hours": 1, "minutes": 30, "seconds": 0, "milliseconds": 0})
        );
        assert_eq!(
            SignedDuration::ZERO.to_value(),
            json!({"hours": 0, "minutes": 0, "seconds": 0, "milliseconds": 0})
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
