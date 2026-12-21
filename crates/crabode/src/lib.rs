#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(test(attr(deny(warnings), allow(dead_code, unused_variables))))]
#![doc = include_str!("../README.md")]

#[cfg(feature = "testing")]
pub use crabode_runtime::testing;
pub use crabode_runtime::{
    AreaId, AutomationResult, Caller, Change, Clock, Condition, Cooldown, Delivery, Entity,
    EntityId, Error, Firing, FloorId, GenericEntity, Ha, LabelId, Lagged, LiveStates, Outcome,
    RawState, Reading, Runtime, ServiceError, SkipLagged, StateCache, StateView, Store, StoreError,
    Timestamp, TriggerError, Triggers, Wait, answer, cache, call, clock, condition, cooldown,
    define_handle, entity, env, features, ha, ids, jiff, limit, live, runtime, service, state,
    store, sun, trigger, wait,
};

/// The Home Assistant WebSocket API client the runtime is built on: `crabode-client`.
#[doc(inline)]
pub use crabode_client as client;
/// MQTT and the entities that the program owns: `crabode-mqtt`.
#[cfg(feature = "mqtt")]
#[doc(inline)]
pub use crabode_mqtt as mqtt;

/// Tests of automations: scenarios on a paused clock against a fake Home Assistant, with exact
/// expectations on what happened: `crabode-testkit`.
#[cfg(feature = "testing")]
#[doc(inline)]
pub use crabode_testkit as testkit;

/// JSON, as attributes, service data and events carry it: `serde_json`, with
/// [`Value`](serde_json::Value), [`Map`](serde_json::Map) and [`json!`](serde_json::json).
pub use serde_json;

pub mod prelude;
