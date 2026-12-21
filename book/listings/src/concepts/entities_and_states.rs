//! The listings of "Entities and states" (3.1).
#![allow(dead_code, clippy::unused_async)]

// ANCHOR: read_states
use crabode::Reading;
use crabode::prelude::*;

use crate::generated::entities::light;

async fn porch_report(ha: Ha) -> AutomationResult {
    match ha.get(light::PORCH) {
        Reading::Value(porch) if porch.is_on() => {
            tracing::info!(
                brightness = porch.brightness_percent(),
                "the porch light is on"
            );
        }
        Reading::Value(_) => tracing::info!("the porch light is off"),
        Reading::Unavailable => tracing::warn!("the porch light cannot be reached"),
        reading => tracing::info!(?reading, "the porch light has no value"),
    }
    Ok(())
}
// ANCHOR_END: read_states

// ANCHOR: attributes
use crate::generated::entities::sensor;

async fn outdoors(ha: Ha) -> AutomationResult {
    if let Some(outdoor) = ha.get(sensor::OUTDOOR_TEMPERATURE).value() {
        tracing::info!(celsius = outdoor.value(), unit = outdoor.unit(), "outside");
    }
    if let Some(porch) = ha.get(light::PORCH).value() {
        let kelvin: Option<u32> = porch.attr("min_color_temp_kelvin");
        tracing::info!(kelvin, "the warmest the porch light goes");
    }
    Ok(())
}
// ANCHOR_END: attributes

// ANCHOR: features
use crabode::features::LightFeatures;

async fn porch_abilities(ha: Ha) -> AutomationResult {
    let features: LightFeatures = ha.supported_features(light::PORCH).unwrap_or_default();
    tracing::info!(
        transition = features.contains(LightFeatures::TRANSITION),
        effects = features.contains(LightFeatures::EFFECT),
        "what the porch light can do"
    );
    Ok(())
}
// ANCHOR_END: features

#[cfg(test)]
mod tests {
    use crabode::testkit::{Level, Scenario, off, on, reading, unavailable, unknown};

    use super::*;

    // ANCHOR: handles_test
    #[test]
    fn a_handle_knows_its_id() {
        let porch: Light = light::PORCH;
        let id: EntityId = porch.id();
        assert_eq!(id.as_str(), "light.porch");
        assert_eq!(id.domain(), "light");
        assert_eq!(id.object_id(), "porch");
    }
    // ANCHOR_END: handles_test

    // ANCHOR: read_states_test
    #[tokio::test(start_paused = true)]
    async fn the_report_says_what_the_light_shows() {
        let run = Scenario::new()
            .state(light::PORCH, on().brightness_pct(60))
            .automation("porch_report", porch_report)
            .start()
            .await;
        run.expect_log(Level::INFO, ["the porch light is on", "brightness=60"]);
        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_light_that_is_gone_has_no_value() {
        let run = Scenario::new()
            .state(light::PORCH, unavailable())
            .automation("porch_report", porch_report)
            .start()
            .await;
        run.expect_warning("the porch light cannot be reached");
        run.finish().await;
    }
    // ANCHOR_END: read_states_test

    #[tokio::test(start_paused = true)]
    async fn a_light_that_is_off_or_unknown() {
        let run = Scenario::new()
            .state(light::PORCH, off())
            .automation("porch_report", porch_report)
            .start()
            .await;
        run.expect_log(Level::INFO, "the porch light is off");
        run.finish().await;

        let run = Scenario::new()
            .state(light::PORCH, unknown())
            .automation("porch_report", porch_report)
            .start()
            .await;
        run.expect_log(Level::INFO, ["the porch light has no value", "Unknown"]);
        run.finish().await;
    }

    // ANCHOR: attributes_test
    #[tokio::test(start_paused = true)]
    async fn attributes_are_read_as_the_type_you_ask_for() {
        let run = Scenario::new()
            .state(sensor::OUTDOOR_TEMPERATURE, reading(4.5).unit("°C"))
            .state(light::PORCH, on().attr("min_color_temp_kelvin", 2000))
            .automation("outdoors", outdoors)
            .start()
            .await;
        run.expect_log(Level::INFO, ["outside", "celsius=4.5", "unit=°C"]);
        run.expect_log(
            Level::INFO,
            ["the warmest the porch light goes", "kelvin=2000"],
        );
        run.finish().await;
    }
    // ANCHOR_END: attributes_test

    // ANCHOR: features_test
    #[tokio::test(start_paused = true)]
    async fn the_features_are_those_the_light_reports() {
        let run = Scenario::new()
            .state(light::PORCH, on())
            .supports(light::PORCH, LightFeatures::TRANSITION)
            .automation("porch_abilities", porch_abilities)
            .start()
            .await;
        run.expect_log(Level::INFO, ["transition=true", "effects=false"]);
        run.finish().await;
    }
    // ANCHOR_END: features_test
}
