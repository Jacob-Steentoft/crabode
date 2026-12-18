//! A call is sent on the first poll of its future: dropped before that, nothing is sent; after
//! it, dropping the future only gives up the answer. On the paused clock, against `FakeHa`,
//! which counts the commands of each type that arrive.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use crabode_client::command::{FireEvent, GetConfig};
use crabode_runtime::service::ServiceCall;
use crabode_runtime::testing::{FakeHa, within};

const LIMIT: Duration = Duration::from_secs(60);

/// A pair of tests for one way of making a call: `$kind` is the type of the command that
/// arrives at the fake, `$make` makes the future.
macro_rules! lazy {
    ($before:ident, $after:ident, $kind:literal, |$ha:ident| $make:expr) => {
        #[tokio::test(start_paused = true)]
        async fn $before() {
            within(LIMIT, async {
                let fake = FakeHa::new();
                let observer = fake.clone();
                let counted = fake
                    .run_automation(|$ha| async move {
                        let before = observer.received($kind);
                        drop($make);
                        (observer, before)
                    })
                    .await;
                let (observer, before) = counted;
                observer.settle().await;
                assert_eq!(observer.received($kind), before);
            })
            .await;
        }

        #[tokio::test(start_paused = true)]
        async fn $after() {
            within(LIMIT, async {
                let fake = FakeHa::new();
                let observer = fake.clone();
                let counted = fake
                    .run_automation(|$ha| async move {
                        let before = observer.received($kind);
                        // The first poll sends it; the reply comes later, so the timeout ends it.
                        let answered = tokio::time::timeout(Duration::ZERO, $make).await;
                        assert!(answered.is_err(), "the reply cannot have come yet");
                        (observer, before)
                    })
                    .await;
                let (observer, before) = counted;
                observer.settle().await;
                assert_eq!(observer.received($kind), before + 1);
            })
            .await;
        }
    };
}

lazy!(
    call_dropped_before_the_first_poll_sends_nothing,
    call_dropped_after_the_first_poll_was_sent,
    "call_service",
    |ha| ha.call(&ServiceCall::new("light", "turn_on"))
);
lazy!(
    call_for_response_dropped_before_the_first_poll_sends_nothing,
    call_for_response_dropped_after_the_first_poll_was_sent,
    "call_service",
    |ha| ha.call_for_response(&ServiceCall::new("weather", "get_forecasts"))
);
lazy!(
    query_dropped_before_the_first_poll_sends_nothing,
    query_dropped_after_the_first_poll_was_sent,
    "call_service",
    |ha| ha.query(&ServiceCall::new("weather", "get_forecasts"))
);
lazy!(
    command_dropped_before_the_first_poll_sends_nothing,
    command_dropped_after_the_first_poll_was_sent,
    "get_config",
    |ha| ha.command(&GetConfig)
);
lazy!(
    act_dropped_before_the_first_poll_sends_nothing,
    act_dropped_after_the_first_poll_was_sent,
    "fire_event",
    |ha| ha.act(&FireEvent::new("doorbell_pressed"))
);
