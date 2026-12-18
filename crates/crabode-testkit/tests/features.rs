//! What an entity supports, in a scenario: a call that needs a feature or a colour mode the
//! entity lacks fails in the automation as it would against Home Assistant.

use crabode_runtime::entity::{Cover, EntityId, Light};
use crabode_runtime::features::{CoverFeatures, LightFeatures};
use crabode_runtime::service::{
    Accepts, Map, Requirement, ResponseKind, Service, Target, TargetFor, Value, codegen,
};
use crabode_runtime::state::ColorMode;
use crabode_runtime::{Ha, runtime::BoxError};
use crabode_testkit::{Level, Scenario, call, off, raw_state};

const GATE: Cover = Cover::new("cover.gate");
const STUDIO: Light = Light::new("light.studio");

/// `cover.set_cover_position`, cut down to what the generator writes for it.
struct SetCoverPosition {
    target: Target,
    position: f64,
}

impl SetCoverPosition {
    fn new(target: impl TargetFor<Self>, position: impl Into<f64>) -> Self {
        Self {
            target: target.into_target(),
            position: position.into(),
        }
    }
}

impl Service for SetCoverPosition {
    const DOMAIN: &'static str = "cover";
    const SERVICE: &'static str = "set_cover_position";
    const RESPONSE: ResponseKind = ResponseKind::None;

    fn target(&self) -> Option<&Target> {
        Some(&self.target)
    }

    fn data(&self) -> Map<String, Value> {
        let mut data = Map::new();
        codegen::put(&mut data, "position", &self.position);
        data
    }

    fn requirements(&self) -> Vec<Requirement> {
        Vec::from([Requirement::service("cover", &[4])])
    }
}

impl Accepts<Cover> for SetCoverPosition {}
impl Accepts<EntityId> for SetCoverPosition {}

/// `light.turn_on` with a colour.
struct Red {
    target: Target,
}

impl Service for Red {
    const DOMAIN: &'static str = "light";
    const SERVICE: &'static str = "turn_on";
    const RESPONSE: ResponseKind = ResponseKind::None;

    fn target(&self) -> Option<&Target> {
        Some(&self.target)
    }

    fn data(&self) -> Map<String, Value> {
        let mut data = Map::new();
        data.insert("rgb_color".to_owned(), serde_json::json!([255, 0, 0]));
        data
    }

    fn requirements(&self) -> Vec<Requirement> {
        Vec::from([Requirement::field("rgb_color", "light").attribute(
            "supported_color_modes",
            &["hs", "xy", "rgb", "rgbw", "rgbww"],
        )])
    }
}

async fn half_open(ha: Ha) -> Result<(), BoxError> {
    match ha.call(&SetCoverPosition::new(GATE, 50)).await {
        Ok(_) => {}
        Err(error) => tracing::info!("{error}"),
    }
    match ha
        .call(&Red {
            target: Target::new().entity(STUDIO),
        })
        .await
    {
        Ok(_) => {}
        Err(error) => tracing::info!("{error}"),
    }
    std::future::pending().await
}

#[tokio::test(start_paused = true)]
async fn a_call_the_entity_cannot_do_fails_in_the_automation_and_is_not_sent() {
    let run = Scenario::new()
        .state(GATE, raw_state("closed"))
        .supports(GATE, CoverFeatures::OPEN | CoverFeatures::CLOSE)
        .state(STUDIO, off())
        .supports(STUDIO, LightFeatures::TRANSITION)
        .color_modes(STUDIO, [ColorMode::ColorTemp])
        .automation("half_open", half_open)
        .start()
        .await;
    run.expect_log(
        Level::INFO,
        "cover.set_cover_position: not sent: `cover.gate` does not support this service: it \
         needs SET_POSITION and reports OPEN | CLOSE",
    );
    run.expect_log(
        Level::INFO,
        "light.turn_on: not sent: `light.studio` does not support the field `rgb_color`",
    );
    run.expect_no_calls();
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn an_entity_that_can_do_it_gets_the_call() {
    let run = Scenario::new()
        .state(GATE, raw_state("closed"))
        .supports(GATE, CoverFeatures::all_known())
        .state(STUDIO, off())
        .color_modes(STUDIO, [ColorMode::ColorTemp, ColorMode::Hs])
        .automation("half_open", half_open)
        .start()
        .await;
    run.expect_calls([
        call(&SetCoverPosition::new(GATE, 50)),
        call(&Red {
            target: Target::new().entity(STUDIO),
        }),
    ]);
    // Kept through every state the scenario sets.
    run.set(STUDIO, off().attr("friendly_name", "Studio")).await;
    assert_eq!(
        run.attribute::<Vec<String>>(STUDIO, "supported_color_modes"),
        Some(vec!["color_temp".to_owned(), "hs".to_owned()])
    );
    run.finish().await;
}
