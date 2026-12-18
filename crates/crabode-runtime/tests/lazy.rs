//! A call is sent on the first poll of its future: dropped before that, nothing is sent; after
//! it, dropping the future only gives up the answer. On the paused clock, against `FakeHa`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use crabode_client::command::GetConfig;
use crabode_runtime::service::ServiceCall;
use crabode_runtime::testing::{FakeHa, within};

const LIMIT: Duration = Duration::from_secs(60);

#[tokio::test(start_paused = true)]
async fn a_call_that_is_dropped_before_it_is_polled_is_not_sent() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let observer = fake.clone();
        fake.run_automation(|ha| async move {
            drop(ha.call(&ServiceCall::new("light", "turn_on")));
            drop(ha.query(&ServiceCall::new("weather", "get_forecasts")));
            drop(ha.command(&GetConfig));
        })
        .await;
        observer.settle().await;
        assert!(observer.calls().is_empty(), "{:?}", observer.calls());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_call_that_is_dropped_after_its_first_poll_was_sent() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let observer = fake.clone();
        fake.run_automation(|ha| async move {
            // The first poll sends it; the reply comes later, so the timeout ends it.
            let answered = tokio::time::timeout(
                Duration::ZERO,
                ha.call(&ServiceCall::new("light", "turn_on")),
            )
            .await;
            assert!(answered.is_err(), "the reply cannot have come yet");
        })
        .await;
        observer.settle().await;
        assert_eq!(observer.calls().len(), 1);
    })
    .await;
}
