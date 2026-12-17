#![doc = include_str!("../README.md")]

#[cfg(feature = "testing")]
pub use crabode_runtime::testing;
pub use crabode_runtime::{
    AreaId, Caller, Change, Clock, Condition, Cooldown, Entity, EntityId, Error, Firing, FloorId,
    GenericEntity, Ha, LabelId, Lagged, LiveStates, Outcome, RawState, Reading, Runtime,
    ServiceError, StateCache, StateView, Store, StoreError, Timestamp, TriggerError, Triggers,
    Wait, cache, call, clock, condition, cooldown, define_handle, entity, ha, ids, jiff, limit,
    live, runtime, service, state, store, sun, trigger, wait,
};

/// The Home Assistant WebSocket API client the runtime is built on: `crabode-client`.
pub use crabode_client as client;
/// MQTT and the entities that the program owns: `crabode-mqtt`. Needs the cargo feature `mqtt`.
#[cfg(feature = "mqtt")]
pub use crabode_mqtt as mqtt;

pub mod prelude;

/// What an automation returns: `Result<(), BoxError>`. Any error converts into it with `?`.
pub type AutomationResult = Result<(), runtime::BoxError>;
