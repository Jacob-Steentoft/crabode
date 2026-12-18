//! `supported_features` and colour modes: the typed flags, what the states say, and the
//! check of a call before it is sent, against a `FakeHa` on the paused clock. Every entity and
//! value is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use crabode_runtime::call::{Caller, Mode, Outcome, ServiceErrorKind};
use crabode_runtime::entity::{Cover, EntityId, Light, MediaPlayer};
use crabode_runtime::features::{CoverFeatures, LightFeatures, MediaPlayerFeatures};
use crabode_runtime::runtime::{BoxError, RunError};
use crabode_runtime::service::{
    Accepts, Map, Requirement, ResponseKind, Service, ServiceCall, Target, TargetFor, Value,
    codegen,
};
use crabode_runtime::state::ColorMode;
use crabode_runtime::testing::{FakeHa, within};
use crabode_runtime::{AreaId, Ha, LiveStates, Runtime};
use serde_json::json;
use tokio::sync::{mpsc, oneshot};

const GATE: Cover = Cover::new("cover.gate");
const SHED_DOOR: Cover = Cover::new("cover.shed_door");
const PORCH: Light = Light::new("light.porch");
const STUDIO: Light = Light::new("light.studio");
const TV: MediaPlayer = MediaPlayer::new("media_player.tv");

const LIMIT: Duration = Duration::from_secs(24 * 3600);

/// `cover.set_cover_position` as the generator writes it: the service needs `SET_POSITION`,
/// the field `speed` needs `SPEED`.
#[derive(Debug, Clone, PartialEq)]
struct SetCoverPosition {
    target: Target,
    position: f64,
    speed: Option<f64>,
}

impl SetCoverPosition {
    fn new(target: impl TargetFor<Self>, position: impl Into<f64>) -> Self {
        Self {
            target: target.into_target(),
            position: position.into(),
            speed: None,
        }
    }

    fn speed(mut self, value: impl Into<f64>) -> Self {
        self.speed = Some(value.into());
        self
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
        codegen::put_some(&mut data, "speed", &self.speed);
        data
    }

    fn requirements(&self) -> Vec<Requirement> {
        let mut needs = vec![Requirement::service("cover", &[4])];
        if self.speed.is_some() {
            needs.push(Requirement::field("speed", "cover").features(256));
        }
        needs
    }
}

impl Accepts<Cover> for SetCoverPosition {}
impl Accepts<EntityId> for SetCoverPosition {}

/// `light.turn_on` with two of its fields, as the generator writes it.
#[derive(Debug, Clone, PartialEq)]
struct TurnOn {
    target: Target,
    transition: Option<f64>,
    rgb_color: Option<[u8; 3]>,
}

impl TurnOn {
    fn new(target: impl TargetFor<Self>) -> Self {
        Self {
            target: target.into_target(),
            transition: None,
            rgb_color: None,
        }
    }

    fn transition(mut self, value: impl Into<f64>) -> Self {
        self.transition = Some(value.into());
        self
    }

    fn rgb_color(mut self, value: [u8; 3]) -> Self {
        self.rgb_color = Some(value);
        self
    }
}

impl Service for TurnOn {
    const DOMAIN: &'static str = "light";
    const SERVICE: &'static str = "turn_on";
    const RESPONSE: ResponseKind = ResponseKind::None;

    fn target(&self) -> Option<&Target> {
        Some(&self.target)
    }

    fn data(&self) -> Map<String, Value> {
        let mut data = Map::new();
        codegen::put_some(&mut data, "transition", &self.transition);
        if let Some(rgb) = self.rgb_color {
            data.insert("rgb_color".to_owned(), json!(rgb));
        }
        data
    }

    fn requirements(&self) -> Vec<Requirement> {
        let mut needs = Vec::new();
        if self.transition.is_some() {
            needs.push(Requirement::field("transition", "light").features(32));
        }
        if self.rgb_color.is_some() {
            needs.push(Requirement::field("rgb_color", "light").attribute(
                "supported_color_modes",
                &["hs", "xy", "rgb", "rgbw", "rgbww"],
            ));
        }
        needs
    }
}

impl Accepts<Light> for TurnOn {}
impl Accepts<EntityId> for TurnOn {}

async fn caller_with_states(fake: &FakeHa, mode: Mode) -> Caller {
    let client = fake.connect().await.expect("a connection");
    let states = LiveStates::start(&client).await.expect("the states");
    Caller::new(client, mode).with_states(states)
}

fn unsupported(result: Result<Outcome, crabode_runtime::ServiceError>) -> String {
    let error = result.expect_err("refused before it was sent");
    assert!(error.not_sent() && !error.outcome_unknown());
    match error.kind() {
        ServiceErrorKind::Unsupported(unsupported) => {
            assert_eq!(
                error.to_string(),
                format!("{}: not sent: {unsupported}", error.service_id())
            );
            unsupported.to_string()
        }
        other => panic!("not refused for what the entity supports: {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_call_that_needs_a_feature_the_entity_lacks_is_refused_before_it_is_sent() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        fake.set_supported_features(GATE, CoverFeatures::OPEN | CoverFeatures::CLOSE);
        fake.update_state(GATE, "closed");
        fake.set_supported_features(SHED_DOOR, CoverFeatures::all_known());
        fake.update_state(SHED_DOOR, "closed");
        let caller = caller_with_states(&fake, Mode::Live).await;

        let refused = unsupported(caller.call(&SetCoverPosition::new(GATE, 40)).await);
        assert_eq!(
            refused,
            "`cover.gate` does not support this service: it needs SET_POSITION and reports OPEN | CLOSE"
        );
        // One entity of several that lacks it is enough.
        let refused = unsupported(
            caller
                .call(&SetCoverPosition::new([SHED_DOOR, GATE], 40))
                .await,
        );
        assert!(refused.starts_with("`cover.gate`"));
        fake.settle().await;
        assert_eq!(fake.calls().len(), 0);

        // An entity that supports it, and the way around the check.
        assert!(
            caller
                .call(&SetCoverPosition::new(SHED_DOOR, 40).speed(2))
                .await
                .expect("sent")
                .was_sent()
        );
        let anyway = ServiceCall::of(&SetCoverPosition::new(GATE, 40)).unchecked();
        assert!(caller.call(&anyway).await.expect("sent").was_sent());
        fake.settle().await;
        let calls = fake.take_calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].service_data, json!({"position": 40}));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_field_is_checked_only_when_it_is_set() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        fake.set_supported_features(GATE, CoverFeatures::SET_POSITION);
        fake.update_state(GATE, "open");
        let caller = caller_with_states(&fake, Mode::Live).await;
        assert!(caller.call(&SetCoverPosition::new(GATE, 40)).await.is_ok());
        let refused = unsupported(caller.call(&SetCoverPosition::new(GATE, 40).speed(1)).await);
        assert_eq!(
            refused,
            "`cover.gate` does not support the field `speed`: it needs SPEED and reports SET_POSITION"
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn what_the_states_do_not_say_is_left_to_home_assistant() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        // No `supported_features` at all, an entity that is not there, and an area.
        fake.update_state(GATE, "closed");
        let caller = caller_with_states(&fake, Mode::Live).await;
        assert!(caller.call(&SetCoverPosition::new(GATE, 40)).await.is_ok());
        assert!(
            caller
                .call(&SetCoverPosition::new(SHED_DOOR, 40))
                .await
                .is_ok()
        );
        assert!(
            caller
                .call(&SetCoverPosition::new(AreaId::new("yard"), 40))
                .await
                .is_ok()
        );
        // A caller without states checks nothing.
        fake.set_supported_features(GATE, CoverFeatures::OPEN);
        let plain = Caller::new(fake.connect().await.expect("a connection"), Mode::Live);
        assert!(plain.call(&SetCoverPosition::new(GATE, 40)).await.is_ok());
        fake.settle().await;
        assert_eq!(fake.calls().len(), 4);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn dry_run_refuses_the_same_calls() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        fake.set_supported_features(GATE, CoverFeatures::OPEN);
        fake.update_state(GATE, "closed");
        let caller = caller_with_states(&fake, Mode::DryRun).await;
        unsupported(caller.call(&SetCoverPosition::new(GATE, 40)).await);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn colour_modes_and_light_features() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        fake.set_supported_color_modes(PORCH, [ColorMode::ColorTemp]);
        fake.set_supported_features(PORCH, LightFeatures::FLASH);
        fake.update_state(PORCH, "off");
        fake.set_supported_color_modes(STUDIO, [ColorMode::ColorTemp, ColorMode::Xy]);
        fake.set_supported_features(STUDIO, LightFeatures::TRANSITION | LightFeatures::EFFECT);
        fake.update_state(STUDIO, "off");
        let caller = caller_with_states(&fake, Mode::Live).await;

        let error = caller
            .call(&TurnOn::new(PORCH).rgb_color([255, 0, 0]))
            .await
            .expect_err("no colour mode");
        assert_eq!(
            error.to_string(),
            "light.turn_on: not sent: `light.porch` does not support the field `rgb_color`: it needs \
             supported_color_modes hs, xy, rgb, rgbw or rgbww and reports supported_color_modes color_temp"
        );
        let error = caller
            .call(&TurnOn::new(PORCH).transition(2))
            .await
            .expect_err("no transition");
        assert!(error.to_string().ends_with("it needs TRANSITION and reports FLASH"));
        assert!(
            caller
                .call(&TurnOn::new(STUDIO).transition(2).rgb_color([255, 0, 0]))
                .await
                .is_ok()
        );

        let states = LiveStates::start(&fake.connect().await.expect("a connection"))
            .await
            .expect("the states");
        let studio = states.get(STUDIO).into_value().expect("a light");
        assert_eq!(
            studio.supported_features(),
            LightFeatures::TRANSITION | LightFeatures::EFFECT
        );
        assert!(studio.supports_color() && studio.supports_color_temp());
        assert!(studio.supports_brightness());
        let porch = states.get(PORCH).into_value().expect("a light");
        assert!(!porch.supports_color() && porch.supports_color_temp());
        assert!(porch.supports_color_mode(&ColorMode::ColorTemp));
        assert_eq!(
            states.supported_features(STUDIO),
            Some(LightFeatures::TRANSITION | LightFeatures::EFFECT)
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_fake_keeps_what_an_entity_can_do_through_every_state() {
    let fake = FakeHa::new();
    fake.update_state(TV, "off");
    fake.set_supported_features(
        TV,
        MediaPlayerFeatures::TURN_ON | MediaPlayerFeatures::TURN_OFF,
    );
    // Given to the state it had, and kept in every later one.
    assert_eq!(fake.state(TV).unwrap().supported_features(), Some(384));
    fake.set_state(TV, "playing", json!({"media_title": "News"}));
    assert_eq!(fake.state(TV).unwrap().supported_features(), Some(384));
    fake.set_state(TV, "unavailable", Value::Null);
    assert_eq!(fake.state(TV).unwrap().supported_features(), Some(384));
    fake.mark_restored(TV);
    let restored = fake.state(TV).unwrap();
    assert!(restored.is_not_loaded());
    assert_eq!(restored.supported_features(), Some(384));
    // A state that says otherwise wins.
    fake.set_state(TV, "on", json!({"supported_features": 1}));
    assert_eq!(fake.state(TV).unwrap().supported_features(), Some(1));
}

#[tokio::test(start_paused = true)]
async fn an_automation_gets_the_refusal_and_can_read_the_features() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        fake.set_supported_features(GATE, CoverFeatures::OPEN | CoverFeatures::CLOSE);
        fake.update_state(GATE, "closed");
        let (report, mut reports) = mpsc::unbounded_channel();
        let report = Arc::new(report);
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("gate", move |ha: Ha| {
                let report = Arc::clone(&report);
                async move {
                    let features = ha.supported_features(GATE);
                    let result = ha.call(&SetCoverPosition::new(GATE, 40)).await;
                    report
                        .send((features, result.map_err(|error| error.to_string())))
                        .ok();
                    std::future::pending::<Result<(), BoxError>>().await
                }
            })
            .build()
            .expect("a runtime");
        let (stop, stopped) = oneshot::channel::<()>();
        let run = tokio::spawn(runtime.run_until(stopped));
        let (features, result) = reports.recv().await.expect("a report");
        assert_eq!(features, Some(CoverFeatures::OPEN | CoverFeatures::CLOSE));
        assert_eq!(
            result.expect_err("refused"),
            "cover.set_cover_position: not sent: `cover.gate` does not support this service: it \
             needs SET_POSITION and reports OPEN | CLOSE"
        );
        drop(stop);
        let ended: Result<(), RunError> = run.await.expect("the runtime task");
        ended.expect("a clean shutdown");
        assert_eq!(fake.calls().len(), 0);
    })
    .await;
}
