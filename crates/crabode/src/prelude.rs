//! What nearly every automation needs: `use crabode::prelude::*;`.
//!
//! - [`Ha`], what an automation is given, and [`AutomationResult`], what it returns
//!   ([`BoxError`] is its error).
//! - [`Runtime`], which runs automations.
//! - [`Condition`] and the combinators [`all`], [`any`] and [`not`]; the questions about one
//!   entity (`PORCH_MOTION.on()`) are methods of its handle.
//! - [`ServiceCall`], a service call written by hand; generated code has a typed builder per
//!   service.
//! - [`EntityId`], and the handle types of the common domains: [`BinarySensor`], [`Climate`], [`Cover`],
//!   [`Fan`], [`Light`], [`MediaPlayer`], [`Number`], [`Select`], [`Sensor`] and [`Switch`].
//! - [`Duration`], the type of every wait.

pub use std::time::Duration;

pub use crabode_runtime::Ha;
pub use crabode_runtime::Runtime;
pub use crabode_runtime::condition::{Condition, all, any, not};
pub use crabode_runtime::entity::{
    BinarySensor, Climate, Cover, EntityId, Fan, Light, MediaPlayer, Number, Select, Sensor, Switch,
};
pub use crabode_runtime::runtime::BoxError;
pub use crabode_runtime::service::ServiceCall;

pub use crate::AutomationResult;
