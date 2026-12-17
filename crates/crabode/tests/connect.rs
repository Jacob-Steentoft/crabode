//! The `connect` example: its settings, and its automation tested with the kit.

#[allow(dead_code)]
#[path = "../examples/connect.rs"]
mod connect;

use std::collections::HashMap;
use std::time::Duration;

use connect::{PORCH, Settings, SettingsError, lights_out, turn_off};
use crabode_testkit::{Scenario, off, on};

fn settings(pairs: &[(&str, &str)]) -> Result<Settings, SettingsError> {
    let map: HashMap<String, String> = pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    Settings::from_lookup(|name| map.get(name).cloned())
}

#[test]
fn the_address_and_the_token_are_read_and_dry_run_is_the_default() {
    let settings = settings(&[("HA_URL", "http://ha.test:8123"), ("HA_TOKEN", "secret")]).unwrap();
    assert_eq!(settings.url, "http://ha.test:8123");
    assert_eq!(settings.token, "secret");
    assert!(settings.dry_run);

    let live = self::settings(&[
        ("HA_URL", "http://ha.test:8123"),
        ("HA_TOKEN", "secret"),
        ("DRY_RUN", "false"),
    ])
    .unwrap();
    assert!(!live.dry_run);
}

#[test]
fn a_missing_setting_is_an_error_that_says_what_to_do() {
    let error = settings(&[("HA_TOKEN", "secret")]).unwrap_err();
    assert_eq!(error, SettingsError::Missing("HA_URL"));
    assert_eq!(
        error.to_string(),
        "HA_URL is not set: give the address of Home Assistant, \
         for example http://homeassistant.local:8123"
    );

    let error = settings(&[("HA_URL", "http://ha.test:8123"), ("HA_TOKEN", "  ")]).unwrap_err();
    assert_eq!(error, SettingsError::Missing("HA_TOKEN"));
    assert!(
        error
            .to_string()
            .starts_with("HA_TOKEN is not set: make a long-lived access token")
    );

    let error = settings(&[
        ("HA_URL", "http://ha.test:8123"),
        ("HA_TOKEN", "secret"),
        ("DRY_RUN", "maybe"),
    ])
    .unwrap_err();
    assert_eq!(error.to_string(), "DRY_RUN is \"maybe\": use true or false");
}

#[tokio::test(start_paused = true)]
async fn the_porch_light_is_turned_off_after_eight_hours() {
    let run = Scenario::new()
        .state(PORCH, off())
        .automation("lights_out", lights_out)
        .start()
        .await;
    run.set(PORCH, on()).await;
    run.expect_nothing_for(Duration::from_secs(8 * 3600 - 1))
        .await;
    run.advance(Duration::from_secs(2)).await;
    run.expect_call(&turn_off());
    run.finish().await;
}
