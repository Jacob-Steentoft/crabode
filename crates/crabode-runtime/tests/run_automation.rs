//! `FakeHa::run_automation` on a fake that refuses connections. Every name is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use crabode_runtime::testing::{FakeHa, within};

#[tokio::test(start_paused = true)]
#[should_panic(expected = "the fake refuses connections")]
async fn a_fake_that_refuses_connections_is_a_panic_and_not_a_wait_for_ever() {
    let fake = FakeHa::new();
    fake.refuse_connections(true);
    within(Duration::from_secs(60), fake.run_automation(|_ha| async {})).await;
}
