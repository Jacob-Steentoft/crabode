//! The listings of "Running it" (chapter 6).

#![cfg(test)]

use std::path::Path;

use crabode::env::{EnvError, HomeAssistant};
use crabode::mqtt::env::Broker;
use crabode::prelude::BoxError;
use serde::Deserialize;

// ANCHOR: home_assistant_env
#[test]
fn an_address_and_a_token_say_where_home_assistant_is() {
    let found = HomeAssistant::from_lookup(|name| match name {
        "HASS_SERVER" => Some("http://homeassistant.local:8123".into()),
        "HASS_TOKEN" => Some("a long-lived token".into()),
        _ => None,
    })
    .unwrap();
    assert!(matches!(found, HomeAssistant::Url { .. }));
}

#[test]
fn without_an_address_the_supervisor_is_next() {
    let found = HomeAssistant::from_lookup(|name| match name {
        "SUPERVISOR_TOKEN" => Some("the app's token".into()),
        _ => None,
    })
    .unwrap();
    assert!(matches!(found, HomeAssistant::Supervisor { .. }));
}

#[test]
fn an_address_without_a_token_is_refused() {
    let refused = HomeAssistant::from_lookup(|name| match name {
        "HASS_SERVER" => Some("http://homeassistant.local:8123".into()),
        _ => None,
    });
    assert!(matches!(
        refused,
        Err(EnvError::Missing { name: "HASS_TOKEN" })
    ));
}
// ANCHOR_END: home_assistant_env

// ANCHOR: broker_env
#[test]
fn the_broker_comes_from_the_mqtt_variables() {
    let broker = Broker::from_lookup("MQTT", |name| match name {
        "MQTT_HOST" => Some("broker.local".into()),
        "MQTT_USER" => Some("automations".into()),
        "MQTT_PASSWORD" => Some("secret".into()),
        _ => None,
    })
    .unwrap();
    assert_eq!(broker.address(), "broker.local:1883");
}
// ANCHOR_END: broker_env

// ANCHOR: app_options
/// Where the Supervisor writes the options of an app.
const APP_OPTIONS: &str = "/data/options.json";

#[derive(Deserialize)]
struct AppOptions {
    live_automations: Vec<String>,
}

/// The automations that may act for real: the option of the app when there is one, otherwise
/// the names in `LIVE_AUTOMATIONS`, comma-separated.
fn live_automations(options: &Path, variable: Option<&str>) -> Result<Vec<String>, BoxError> {
    match std::fs::read_to_string(options) {
        Ok(text) => Ok(crabode::serde_json::from_str::<AppOptions>(&text)?.live_automations),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(variable
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()),
        Err(error) => Err(error.into()),
    }
}
// ANCHOR_END: app_options

// ANCHOR: app_options_test
#[test]
fn the_options_of_the_app_win_and_the_variable_is_the_fallback() {
    let file = std::env::temp_dir().join("crabode-book-options.json");
    std::fs::write(&file, r#"{"live_automations": ["hall_light", "bedtime"]}"#).unwrap();
    let live = live_automations(&file, Some("ignored")).unwrap();
    assert_eq!(live, ["hall_light", "bedtime"]);
    std::fs::remove_file(&file).unwrap();

    let live = live_automations(Path::new(APP_OPTIONS), Some("hall_light, bedtime")).unwrap();
    assert_eq!(live, ["hall_light", "bedtime"]);
    assert_eq!(
        live_automations(Path::new(APP_OPTIONS), None).unwrap(),
        Vec::<String>::new()
    );
}
// ANCHOR_END: app_options_test

// ANCHOR: log_filter
/// `RUST_LOG` when it is set, info and above when it is not.
fn init_logging() -> Result<(), BoxError> {
    use tracing_subscriber::EnvFilter;
    use tracing_subscriber::filter::LevelFilter;

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::builder()
                .with_default_directive(LevelFilter::INFO.into())
                .from_env_lossy(),
        )
        .try_init()
}
// ANCHOR_END: log_filter

#[test]
fn logging_starts() {
    // Another test may have installed a subscriber already; either answer is fine here.
    let _ = init_logging();
}
