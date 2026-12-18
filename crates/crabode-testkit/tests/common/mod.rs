//! What the kit's own tests share: a tiny home with one automation, and a way to see what a
//! failing test says.
#![allow(dead_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use crabode_runtime::Ha;
use crabode_runtime::entity::{BinarySensor, Light, Sensor, Switch};
use crabode_runtime::runtime::BoxError;
use crabode_runtime::service::ServiceCall;
use crabode_testkit::{Scenario, off, reading};

pub(crate) const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
pub(crate) const HALL: Light = Light::new("light.hall");
pub(crate) const HALL_2: Light = Light::new("light.hall_2");
pub(crate) const TEMPERATURE: Sensor<f64> = Sensor::new("sensor.hall_temperature");
pub(crate) const PLUG: Switch = Switch::new("switch.hall_plug");

pub(crate) fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

pub(crate) fn turn(on: bool, lamp: Light) -> ServiceCall {
    ServiceCall::new("light", if on { "turn_on" } else { "turn_off" }).target(lamp)
}

/// Motion: both lamps on. Two minutes without motion: both off.
pub(crate) async fn hall(ha: Ha) -> Result<(), BoxError> {
    loop {
        ha.wait_until(MOTION.on()).await;
        ha.call(&turn(true, HALL)).await?;
        ha.call(&turn(true, HALL_2)).await?;
        ha.wait_until(MOTION.off()).for_at_least(secs(120)).await;
        ha.call(&ServiceCall::new("light", "turn_off").target([HALL, HALL_2]))
            .await?;
    }
}

pub(crate) fn scenario() -> Scenario {
    Scenario::new()
        .state(MOTION, off())
        .state(HALL, off())
        .state(HALL_2, off())
        .state(TEMPERATURE, reading(20.5).unit("°C"))
        .devices_obey()
        .automation("hall", hall)
}

fn paused_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("a Tokio runtime")
}

/// What a test that fails says, as text. Runs the body on a paused clock of its own.
pub(crate) fn failure_of(body: impl Future<Output = ()>) -> String {
    text_of(catch_unwind(AssertUnwindSafe(|| {
        paused_runtime().block_on(body);
    })))
}

/// Like `failure_of`, on a clock that is not paused.
pub(crate) fn failure_of_unpaused(body: impl Future<Output = ()>) -> String {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a Tokio runtime");
    text_of(catch_unwind(AssertUnwindSafe(|| runtime.block_on(body))))
}

fn text_of(outcome: std::thread::Result<()>) -> String {
    let payload = outcome.expect_err("the body was meant to fail");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .expect("a panic with text")
}

/// Runs a body that must pass, on a paused clock of its own.
pub(crate) fn passes(body: impl Future<Output = ()>) {
    paused_runtime().block_on(body);
}

/// The failure message of a test says this.
pub(crate) fn has(message: &str, needle: &str) {
    assert!(
        message.contains(needle),
        "the message should contain `{needle}`:\n{message}"
    );
}
