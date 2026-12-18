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
//!
//! ```
//! use crabode::prelude::*;
//!
//! const PORCH: Light = Light::new("light.porch");
//! const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
//!
//! async fn porch_light(ha: Ha) -> AutomationResult {
//!     ha.wait_until(PORCH_MOTION.on()).await;
//!     ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await?;
//!     ha.wait_until(PORCH_MOTION.off())
//!         .for_at_least(Duration::from_secs(120))
//!         .await;
//!     ha.call(&ServiceCall::new("light", "turn_off").target(PORCH)).await?;
//!     Ok(())
//! }
//!
//! fn runtime() -> Result<Runtime, Box<dyn std::error::Error>> {
//!     Ok(Runtime::builder()
//!         .connect_from_env()?
//!         .automation("porch_light", porch_light)
//!         .dry_run_except(["porch_light"])
//!         .build()?)
//! }
//! # let _ = runtime;
//! ```
//!
//! # What is not here
//!
//! What only the code that starts the program, or only a few automations, use stays at its own
//! path, so that a glob import does not bring names that most files never use:
//! [`MqttPolicy`](crate::runtime::MqttPolicy) (`mqtt` feature) and
//! [`RuntimeBuilder`](crate::runtime::RuntimeBuilder) belong to `main`;
//! [`Delivery`](crate::Delivery), [`Lagged`](crate::Lagged) and [`SkipLagged`](crate::SkipLagged)
//! to code that reads streams; [`Timestamp`](crate::Timestamp), [`Store`](crate::Store) and
//! the other domains' handles (`crabode::entity`) to the automations that use them. The
//! builder's `connect_from_env` needs no import.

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
