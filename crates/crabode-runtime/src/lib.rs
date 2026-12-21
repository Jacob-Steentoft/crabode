#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(test(attr(deny(warnings), allow(dead_code, unused_variables))))]
#![doc = include_str!("../README.md")]
//!
//! # Modules
//!
//! What runs the automations:
//!
//! - [`runtime`]: [`Runtime`] connects, starts every automation, starts them all again
//!   after a reconnect, and restarts one that failed.
//! - [`ha`]: [`Ha`], what an automation is given: the states, waits, service calls, a
//!   store and tasks of its own. Start reading there.
//! - `testing` (cargo feature `testing`): `FakeHa`, a fake Home Assistant for testing
//!   automations on Tokio's paused clock.
//! - `Ha::mqtt` and `RuntimeBuilder::mqtt` (cargo feature `mqtt`, which depends on `crabode-mqtt`):
//!   entities of the program's own over MQTT discovery (a select per room, status sensors,
//!   a thermostat), in each automation's own dry-run mode, on a connection that the
//!   generations do not touch. Without the feature nothing of it exists and nothing
//!   changes.
//!
//! the read side and what waits on it:
//!
//! - [`entity`]: [`EntityId`] and one handle type per common domain ([`entity::Light`],
//!   [`entity::Sensor`], …), which are what generated code consists of, and
//!   [`define_handle!`], which makes the handle type of any other domain.
//! - [`state`]: [`RawState`], the explicit availability of a [`Reading`], and the typed view
//!   of each domain's state.
//! - [`features`]: the `supported_features` of each domain as typed flags ([`features::LightFeatures`],
//!   …), which calls of generated services are checked against before they are sent.
//! - [`cache`]: [`StateCache`], built from `subscribe_entities` events, and [`StateView`],
//!   what a condition reads from.
//! - [`live`]: [`LiveStates`], a cache kept up to date from one connection, and
//!   [`live::Watch`], which follows some entities one change at a time with a view that
//!   is consistent with each change.
//! - [`ids`]: [`AreaId`], [`FloorId`] and [`LabelId`], the ids generated code names areas,
//!   floors and labels by.
//! - [`condition`]: [`Condition`], a question about the states that every handle can make
//!   (`PORCH.on()`, `ATTIC_TEMPERATURE.above(28.0)`, `SPOT.unavailable()`), with `all`,
//!   `any`, `not` and closures over several entities. The module says what is true when.
//! - [`wait`]: [`LiveStates::wait_until`] and [`LiveStates::wait_until_next`], which wait
//!   for a condition as a level or as an edge, and [`Wait::for_at_least`], which asks for it
//!   to stay true.
//! - [`cooldown`]: [`Cooldown`], which lets something happen and then not again for a while.
//! - [`trigger`]: [`Triggers`], a stream of what Home Assistant's own triggers report
//!   (a device trigger, a webhook, an event, a zone), for what is not a state change. Needs an
//!   admin token.
//!
//! and time:
//!
//! - [`clock`]: [`Clock`], the system's or a simulated one that a test chooses the date of,
//!   behind [`Ha::now`] (the time in Home Assistant's time zone), [`Ha::sleep_until`] (an
//!   absolute point in time, right even if the system clock is stepped) and
//!   [`Ha::wait_for_time`] (the next 09:00, with the rules for daylight saving), and [`sun`]:
//!   [`Ha::wait_for_sunrise`] and [`Ha::wait_for_sunset`], with an offset before or after.
//!
//! service calls:
//!
//! - [`service`]: a call as data. [`service::Target`], the [`service::Service`] trait that the
//!   generated type of each Home Assistant service implements, [`service::Accepts`], which
//!   keeps `light.turn_on` away from a switch, and [`service::ServiceCall`], the form a call
//!   has on the wire.
//! - [`call`]: [`Caller`] sends calls over one connection and says what became of each
//!   ([`Outcome`], [`ServiceError`]); in dry-run mode ([`call::Mode::DryRun`]) it logs
//!   them instead; and it remembers the contexts of its calls, so that a change can be
//!   told from someone else's.
//! - [`answer`]: the answers of the services that answer with data, read as types: the events of a
//!   calendar ([`Ha::calendar_events`]), the items of a to-do list ([`Ha::todo_items`]) and the
//!   forecasts of a weather entity ([`Ha::forecasts`]).
//! - [`limit`]: [`limit::CallLimit`], a safety net on how fast one automation may call
//!   services (a burst of 100, then one a second, by default): a call over the limit is
//!   not sent, and fails with [`call::ServiceErrorKind::RateLimited`]. Each automation can
//!   also have its own mode, so that a new one runs in dry-run mode next to live ones
//!   ([`runtime::RuntimeBuilder::dry_run_for`]).
//!
//! and, for the little state that must survive a restart of the program:
//!
//! - [`store`]: [`Store`], typed values by key in one JSON file that is replaced atomically.
//!
//! Generated code names only paths of this crate (through `crabode`, which re-exports it). [`Timestamp`] is re-exported for it: the
//! type a `Sensor<Timestamp>` is read as.
//!
//! Reading goes through a handle, and the handle decides the type:
//!
//! ```
//! use crabode::entity::{Light, Sensor};
//! use crabode::{Reading, StateCache};
//! use serde_json::json;
//!
//! // What the code generator writes, one constant per entity.
//! pub const PORCH: Light = Light::new("light.porch");
//! pub const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");
//! pub const GARAGE_DOOR_BATTERY: Sensor<f64> = Sensor::new("sensor.garage_door_battery");
//!
//! // The first event of `subscribe_entities` is the full snapshot. `LiveStates` feeds
//! // these to the cache from a connection; here one is applied by hand.
//! let mut cache = StateCache::new();
//! cache.apply(&json!({"a": {
//!     "light.porch": {
//!         "s": "on",
//!         "a": {"brightness": 128, "color_mode": "color_temp", "color_temp_kelvin": 2700},
//!         "c": "01JF0000000000000000000000",
//!         "lc": 1797500000.25,
//!     },
//!     "sensor.attic_temperature": {
//!         "s": "17.5",
//!         "a": {"unit_of_measurement": "°C", "device_class": "temperature"},
//!         "c": "01JF0000000000000000000001",
//!         "lc": 1797500000.5,
//!     },
//!     "sensor.garage_door_battery": {
//!         "s": "unavailable",
//!         "a": {},
//!         "c": "01JF0000000000000000000002",
//!         "lc": 1797500000.75,
//!     },
//! }}))?;
//!
//! // A reading is a value or the reason there is none.
//! match cache.get(PORCH) {
//!     Reading::Value(porch) => {
//!         assert!(porch.is_on());
//!         assert_eq!(porch.brightness_percent(), Some(50));
//!         assert_eq!(porch.color_temp_kelvin(), Some(2700));
//!         // Whatever the typed view does not model is still there.
//!         assert_eq!(porch.attr::<String>("color_mode").as_deref(), Some("color_temp"));
//!     }
//!     other => panic!("the porch light has no value: {other:?}"),
//! }
//!
//! // A condition is false without a value, whichever way it is asked.
//! assert!(cache.get(ATTIC_TEMPERATURE).is_and(|attic| *attic.value() < 18.0));
//! assert!(cache.get(GARAGE_DOOR_BATTERY).is_unavailable());
//! assert!(!cache.get(GARAGE_DOOR_BATTERY).is_and(|battery| *battery.value() < 20.0));
//! assert!(!cache.get(GARAGE_DOOR_BATTERY).is_and(|battery| *battery.value() >= 20.0));
//!
//! // The same questions as conditions, which is what a wait is given.
//! assert!(ATTIC_TEMPERATURE.below(18.0).holds(&cache));
//! assert!(GARAGE_DOOR_BATTERY.unavailable().holds(&cache));
//! assert!(!GARAGE_DOOR_BATTERY.below(20.0).holds(&cache));
//! # Ok::<(), crabode::cache::CacheError>(())
//! ```
//!
//! See `docs/design.md` in the repository root.

pub mod answer;
pub mod cache;
pub mod call;
pub mod clock;
pub mod condition;
pub mod cooldown;
pub mod entity;
pub mod env;
mod error;
pub mod features;
pub mod ha;
pub mod ids;
pub mod limit;
pub mod live;
pub mod runtime;
pub mod service;
pub mod state;
pub mod store;
pub mod sun;
mod tasks;
#[cfg(feature = "testing")]
pub mod testing;
pub mod trigger;
pub mod wait;

pub use cache::{Change, StateCache, StateView};
pub use call::{Caller, CommandError, CommandOutcome, Outcome, ServiceError};
pub use clock::Clock;
pub use condition::Condition;
pub use cooldown::Cooldown;
pub use crabode_client::{Delivery, Lagged, SkipLagged};
pub use entity::{Entity, EntityId, GenericEntity};
pub use error::Error;
pub use ha::Ha;
pub use ids::{AreaId, FloorId, LabelId};
/// The [`jiff`] this crate is built with, so that an automation uses the same version
/// for the times of day and durations it gives the clock functions
/// (`crabode_runtime::jiff::civil::time(9, 0, 0, 0)`) without a dependency of its own.
pub use jiff;
pub use jiff::Timestamp;
pub use live::LiveStates;
pub use runtime::{AutomationResult, Runtime};
pub use state::{RawState, Reading};
pub use store::{Store, StoreError};
pub use trigger::{Firing, TriggerError, Triggers};
pub use wait::Wait;

/// `serde`, for the code that [`define_handle!`] expands to in another crate.
#[doc(hidden)]
pub use serde as __serde;
