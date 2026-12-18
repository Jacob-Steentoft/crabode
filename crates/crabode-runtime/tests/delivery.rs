//! What a failed call or command says about sending it again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crabode_client::command::GetConfig;
use crabode_runtime::Delivery;
use crabode_runtime::call::{Caller, CallerOptions, Mode};
use crabode_runtime::limit::CallLimit;
use crabode_runtime::service::ServiceCall;
use crabode_runtime::testing::FakeHa;
use std::time::Duration;

fn light(service: &str) -> ServiceCall {
    ServiceCall::new("light", service)
}

#[tokio::test(start_paused = true)]
async fn a_call_says_what_is_known_of_what_home_assistant_did() {
    let fake = FakeHa::new();
    let caller = Caller::new(fake.connect().await.unwrap(), Mode::Live);

    // Refused for the request itself.
    fake.refuse_next_call("not_found", "no such service");
    let error = caller.call(&light("turn_on")).await.unwrap_err();
    assert_eq!(error.delivery(), Delivery::Refused);
    assert!(!error.not_sent() && !error.outcome_unknown());

    // `timeout`: Home Assistant ran out of time, and the work may have been done.
    fake.refuse_next_call("timeout", "the service took too long");
    let error = caller.call(&light("turn_on")).await.unwrap_err();
    assert_eq!(error.delivery(), Delivery::Unknown);
    assert!(error.outcome_unknown() && !error.not_sent());

    // Never sent: the connection is gone.
    fake.drop_connection();
    caller.client().closed().await;
    let error = caller.call(&light("turn_on")).await.unwrap_err();
    assert_eq!(error.delivery(), Delivery::NotSent);
    assert!(error.not_sent());
}

#[tokio::test(start_paused = true)]
async fn a_call_over_the_limit_or_in_dry_run_was_not_sent() {
    let fake = FakeHa::new();
    let options = CallerOptions::default().with_limit(CallLimit::new(1, Duration::from_secs(3600)));
    let caller = Caller::with_options(fake.connect().await.unwrap(), options);
    caller.call(&light("turn_on")).await.unwrap();
    let error = caller.call(&light("turn_on")).await.unwrap_err();
    assert_eq!(error.delivery(), Delivery::NotSent);

    let dry = Caller::new(fake.connect().await.unwrap(), Mode::DryRun);
    let error = dry.call_for_response(&light("turn_on")).await.unwrap_err();
    assert_eq!(error.delivery(), Delivery::NotSent);
}

#[tokio::test(start_paused = true)]
async fn a_command_says_what_is_known_of_what_home_assistant_did() {
    let fake = FakeHa::new();
    let caller = Caller::new(fake.connect().await.unwrap(), Mode::Live);

    fake.refuse_command("get_config", "unknown_error", "it did not work");
    let error = caller.command(&GetConfig).await.unwrap_err();
    assert_eq!(error.delivery(), Delivery::Refused);

    fake.refuse_command("get_config", "timeout", "it took too long");
    let error = caller.command(&GetConfig).await.unwrap_err();
    assert_eq!(error.delivery(), Delivery::Unknown);
    assert!(error.outcome_unknown() && !error.not_sent());

    fake.drop_connection();
    caller.client().closed().await;
    let error = caller.command(&GetConfig).await.unwrap_err();
    assert_eq!(error.delivery(), Delivery::NotSent);
    assert!(error.not_sent());
}
