//! Typed triggers in a scenario: the fake Home Assistant fires them by itself when a state
//! changes, an event is fired or the clock comes to their time, and the test sends webhooks and
//! MQTT messages. A fictional home: a porch with a motion sensor, a hall, a garden gate.

mod common;

use std::time::Duration;

use crabode_runtime::Ha;
use crabode_runtime::entity::{BinarySensor, Light, Sensor};
use crabode_runtime::jiff::civil::{date, time};
use crabode_runtime::runtime::BoxError;
use crabode_runtime::service::ServiceCall;
use crabode_runtime::trigger::{
    EventTrigger, MqttTrigger, NumericStateTrigger, StateTrigger, TimeTrigger, Trigger,
    WebhookTrigger,
};
use crabode_testkit::{Scenario, off, on, reading};
use serde_json::{Value, json};

use common::*;

const MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
const PORCH: Light = Light::new("light.porch");
const HALL: Light = Light::new("light.hall");
const ATTIC: Sensor<f64> = Sensor::new("sensor.attic_temperature");

fn turn_on(lamp: Light) -> ServiceCall {
    ServiceCall::new("light", "turn_on").target(lamp)
}

/// Turns `lamp` on at every firing of `trigger`.
fn on_every(
    trigger: impl Into<Trigger>,
    lamp: Light,
) -> impl Fn(Ha) -> std::pin::Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>> {
    let trigger: Trigger = trigger.into();
    move |ha: Ha| {
        let trigger = trigger.clone();
        Box::pin(async move {
            let mut fired = ha.triggers(trigger).await?;
            loop {
                let firing = fired.next().await?;
                tracing::info!(platform = firing.platform(), "fired");
                ha.call(&turn_on(lamp)).await?;
            }
        })
    }
}

#[test]
fn a_state_trigger_fires_when_the_test_sets_the_state() {
    passes(async {
        let still = StateTrigger::of(MOTION)
            .to("off")
            .for_at_least(Duration::from_secs(120));
        let run = Scenario::new()
            .state(MOTION, on())
            .automation("porch", on_every(still, PORCH))
            .waiting_for_triggers(1)
            .start()
            .await;
        run.set(MOTION, off()).await;
        run.advance(Duration::from_secs(60)).await;
        run.set(MOTION, on()).await;
        run.set(MOTION, off()).await;
        run.advance(Duration::from_secs(119)).await;
        run.advance(Duration::from_secs(1)).await;
        run.expect_call(&turn_on(PORCH));
        run.finish().await;
    });
}

#[test]
fn numeric_and_event_triggers_fire_by_themselves() {
    passes(async {
        let run = Scenario::new()
            .state(ATTIC, reading(21.0))
            .automation(
                "hot",
                on_every(NumericStateTrigger::above(ATTIC, 28.0), HALL),
            )
            .automation("bell", on_every(EventTrigger::of("doorbell"), PORCH))
            .waiting_for_triggers(2)
            .start()
            .await;
        run.set(ATTIC, reading(29.5)).await;
        run.expect_call(&turn_on(HALL));
        run.set(ATTIC, reading(30.0)).await;
        run.fire_event("doorbell", json!({"button": "front"})).await;
        run.expect_call(&turn_on(PORCH));
        run.finish().await;
    });
}

#[test]
fn a_time_trigger_fires_at_its_local_time() {
    passes(async {
        let run = Scenario::new()
            .starting_at(date(2026, 3, 28).at(6, 0, 0, 0), "Europe/Berlin")
            .automation(
                "morning",
                on_every(TimeTrigger::at(time(6, 30, 0, 0)), HALL),
            )
            .waiting_for_triggers(1)
            .start()
            .await;
        run.advance(Duration::from_secs(29 * 60)).await;
        run.advance(Duration::from_secs(60)).await;
        run.expect_call(&turn_on(HALL));
        run.finish().await;
    });
}

#[test]
fn a_webhook_and_an_mqtt_message_come_from_the_test() {
    passes(async {
        let run = Scenario::new()
            .automation("gate", on_every(WebhookTrigger::new("garden-gate"), PORCH))
            .automation(
                "button",
                on_every(MqttTrigger::topic("hall/button").payload("single"), HALL),
            )
            .waiting_for_triggers(2)
            .start()
            .await;
        run.webhook("garden-gate", json!({"open": true})).await;
        run.expect_call(&turn_on(PORCH));
        run.mqtt_message("hall/button", "single").await;
        run.expect_call(&turn_on(HALL));
        run.finish().await;
    });
}

#[test]
fn a_webhook_that_reaches_nobody_fails_the_test() {
    let message = failure_of(async {
        let run = Scenario::new().start().await;
        run.webhook("garden-gate", Value::Null).await;
        run.finish().await;
    });
    has(&message, "the webhook reached nobody");
    has(
        &message,
        "expected: an automation subscribed to the webhook garden-gate",
    );
}

#[test]
fn an_mqtt_message_that_reaches_nobody_fails_the_test() {
    let message = failure_of(async {
        let run = Scenario::new().start().await;
        run.mqtt_message("hall/button", "single").await;
        run.finish().await;
    });
    has(&message, "the MQTT message reached nobody");
}

#[test]
fn a_typed_trigger_the_fake_does_not_play_is_fired_by_hand() {
    passes(async {
        let sunset = crabode_runtime::trigger::SunTrigger::sunset();
        let run = Scenario::new()
            .automation("dusk", on_every(sunset.clone(), PORCH))
            .waiting_for_triggers(1)
            .start()
            .await;
        run.fire_trigger(sunset, json!({"platform": "sun", "event": "sunset"}))
            .await;
        run.expect_call(&turn_on(PORCH));
        run.finish().await;
    });
}

#[cfg(feature = "mqtt")]
#[test]
fn a_message_published_on_the_programs_broker_reaches_home_assistant_too() {
    passes(async {
        let run = Scenario::new()
            .with_mqtt("hall-automations")
            .automation("button", on_every(MqttTrigger::topic("hall/button"), HALL))
            .waiting_for_triggers(1)
            .start()
            .await;
        run.mqtt().publish("hall/button", "double").await;
        run.expect_call(&turn_on(HALL));
        run.mqtt_message("hall/button", "single").await;
        run.expect_call(&turn_on(HALL));
        run.finish().await;
    });
}
