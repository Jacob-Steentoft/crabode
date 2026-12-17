//! Events the program fires and templates it renders, on a fictional garden gate.
#![allow(clippy::manual_assert)]

mod common;

use crabode_runtime::Ha;
use crabode_runtime::entity::{BinarySensor, Light};
use crabode_runtime::runtime::BoxError;
use crabode_runtime::service::ServiceCall;
use crabode_testkit::{Level, Scenario, off, on};
use serde_json::json;

use common::*;

const GATE_BUTTON: BinarySensor = BinarySensor::new("binary_sensor.gate_button");
const GATE_LAMP: Light = Light::new("light.gate_lamp");
const GREETING: &str = "{{ states('input_text.gate_greeting') }}";

/// Says who is at the gate each time its button is pressed, in the words of a template.
async fn gate(ha: Ha) -> Result<(), BoxError> {
    loop {
        ha.wait_until(GATE_BUTTON.on()).await;
        match ha.render_template(GREETING).await {
            Ok(greeting) => {
                ha.fire_event("gate_greeted", json!({"greeting": greeting}))
                    .await?;
            }
            Err(error) => tracing::warn!(%error, "no greeting"),
        }
        ha.wait_until(GATE_BUTTON.off()).await;
    }
}

fn garden() -> Scenario {
    Scenario::new()
        .state(GATE_BUTTON, off())
        .renders(GREETING, json!("Welcome"))
        .automation("gate", gate)
}

#[tokio::test(start_paused = true)]
async fn a_fired_event_is_checked_like_a_call() {
    let run = garden().start().await;
    run.set(GATE_BUTTON, on()).await;
    run.expect_fired_event("gate_greeted", json!({"greeting": "Welcome"}));
    run.set(GATE_BUTTON, off()).await;

    run.render_template_as(GREETING, json!("Hello again")).await;
    run.set(GATE_BUTTON, on()).await;
    let event = run.take_next_fired_event();
    assert_eq!(event.data["greeting"], "Hello again");
    run.expect_no_fired_events();
    run.expect_no_calls();
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_template_that_fails_is_an_error_for_the_automation() {
    let run = garden().start().await;
    run.fail_template(GREETING, "UndefinedError: 'input_text' is undefined")
        .await;
    run.set(GATE_BUTTON, on()).await;
    run.expect_log(Level::WARN, "no greeting");
    run.expect_no_fired_events();
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_program_in_dry_run_mode_fires_nothing() {
    let run = garden().dry_run().start().await;
    run.set(GATE_BUTTON, on()).await;
    run.expect_no_fired_events();
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_user_who_is_not_an_administrator_may_not_fire_events() {
    let run = garden().not_admin().lenient().start().await;
    run.set(GATE_BUTTON, on()).await;
    run.expect_no_fired_events();
    run.expect_log(Level::ERROR, "unauthorized");
    run.finish().await;
}

#[test]
fn an_event_that_nobody_checked_fails_at_the_end() {
    let message = failure_of(async {
        let run = garden().start().await;
        run.set(GATE_BUTTON, on()).await;
        run.finish().await;
    });
    assert!(
        message.contains("1 fired event(s) that no `expect_fired_event` mentioned:"),
        "{message}"
    );
    assert!(
        message.contains("gate_greeted  {\"greeting\":\"Welcome\"}"),
        "{message}"
    );
}

#[test]
fn another_event_than_the_expected_one_says_what_came() {
    let message = failure_of(async {
        let run = garden().start().await;
        run.set(GATE_BUTTON, on()).await;
        run.expect_fired_event("gate_greeted", json!({"greeting": "Goodbye"}));
        run.finish().await;
    });
    assert!(
        message.contains("the fired event is not what the scenario expected"),
        "{message}"
    );
    assert!(
        message.contains("expected: gate_greeted  {\"greeting\":\"Goodbye\"}"),
        "{message}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_misspelt_service_fails_only_when_the_home_lists_its_services() {
    async fn lamp(ha: Ha) -> Result<(), BoxError> {
        ha.wait_until(GATE_BUTTON.on()).await;
        if let Err(error) = ha
            .call(&ServiceCall::new("light", "turn_onn").target(GATE_LAMP))
            .await
        {
            tracing::warn!(%error, "the lamp stays dark");
        }
        Ok(())
    }
    let home = || {
        Scenario::new()
            .state(GATE_BUTTON, off())
            .automation("lamp", lamp)
    };

    let run = home().start().await;
    run.set(GATE_BUTTON, on()).await;
    run.expect_call(&ServiceCall::new("light", "turn_onn").target(GATE_LAMP));
    run.finish().await;

    let run = home().only_services([("light", "turn_on")]).start().await;
    run.set(GATE_BUTTON, on()).await;
    run.expect_log(Level::WARN, "the lamp stays dark");
    run.expect_no_calls();
    run.finish().await;
}
