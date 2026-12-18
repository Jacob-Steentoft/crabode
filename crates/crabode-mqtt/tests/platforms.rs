//! The platforms beyond the first eight (light, cover, fan, ...), against `FakeBroker`, on
//! Tokio's paused clock: each config, state and command, on its own and as a component of a
//! device.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::float_cmp
)]

use std::future::Future;
use std::time::Duration;

use crabode_mqtt::entities::{
    ColorMode, DeclareError, Device, DeviceEntities, Entities, EntitiesOwner, LightColor,
    LightCommand, LightState,
};
use crabode_mqtt::testing::FakeBroker;
use crabode_mqtt::{Options, Publish, PublishError, QoS};
use serde_json::{Value, json};

async fn within<F: Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(3600), future)
        .await
        .expect("did not happen within an hour of virtual time")
}

async fn start() -> (FakeBroker, EntitiesOwner) {
    let broker = FakeBroker::new();
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .expect("valid options");
    within(entities.wait_connected()).await.expect("connects");
    within(broker.settle()).await;
    broker.take_published();
    (broker, entities)
}

fn porch(entities: &Entities) -> DeviceEntities {
    entities
        .device(
            "porch",
            Device::new("porch-automations-porch").name("Porch"),
        )
        .unwrap()
}

fn retained_msg(topic: &str, payload: &str) -> Publish {
    Publish::text(topic, payload)
        .qos(QoS::AtLeastOnce)
        .retain(true)
}

/// The config of an entity of its own, without the keys every platform has.
fn own_keys(broker: &FakeBroker, topic: &str) -> Value {
    let mut config = broker.retained_json(topic).expect("a retained config");
    let map = config.as_object_mut().unwrap();
    for key in [
        "availability_topic",
        "default_entity_id",
        "name",
        "origin",
        "unique_id",
    ] {
        map.remove(key);
    }
    config
}

/// The next command, skipping nothing.
async fn next<C>(commands: &crabode_mqtt::entities::Commands<C>) -> C {
    within(commands.next())
        .await
        .expect("the stream is open")
        .expect("not lagged")
}

fn send(broker: &FakeBroker, topic: &str, payload: &str) {
    broker.publish(Publish::text(topic, payload));
}

fn state(broker: &FakeBroker, topic: &str) -> String {
    String::from_utf8(broker.retained(topic).expect("a retained state").payload).unwrap()
}

// ---------------------------------------------------------------------------------------
// Light

#[tokio::test(start_paused = true)]
async fn the_config_of_a_light() {
    let (broker, entities) = start().await;
    entities
        .light("lamp")
        .color_modes([ColorMode::ColorTemp, ColorMode::Rgb, ColorMode::White])
        .brightness_scale(100)
        .kelvin_range(2700, 6500)
        .effects(["rainbow", "pulse"])
        .flash(false)
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/light/lamp/config")
        .unwrap();
    assert_eq!(config["default_entity_id"], "light.lamp");
    assert_eq!(
        own_keys(&broker, "homeassistant/light/lamp/config"),
        json!({
            "schema": "json",
            "state_topic": "porch-automations/lamp/state",
            "command_topic": "porch-automations/lamp/set",
            "supported_color_modes": ["color_temp", "rgb", "white"],
            "brightness": true,
            "brightness_scale": 100,
            "color_temp_kelvin": true,
            "min_kelvin": 2700,
            "max_kelvin": 6500,
            "effect": true,
            "effect_list": ["rainbow", "pulse"],
            "flash": false,
        })
    );

    entities.light("plain").declare().await.unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/light/plain/config"),
        json!({
            "schema": "json",
            "state_topic": "porch-automations/plain/state",
            "command_topic": "porch-automations/plain/set",
            "supported_color_modes": ["onoff"],
        })
    );
}

#[tokio::test(start_paused = true)]
async fn color_modes_home_assistant_refuses_are_refused() {
    let (broker, entities) = start().await;
    for modes in [
        vec![],
        vec![ColorMode::OnOff, ColorMode::Rgb],
        vec![ColorMode::Brightness, ColorMode::ColorTemp],
        vec![ColorMode::White, ColorMode::ColorTemp],
        vec![ColorMode::Rgb, ColorMode::Rgb],
    ] {
        let result = entities.light("lamp").color_modes(modes).declare().await;
        assert!(
            matches!(result, Err(DeclareError::Invalid(_))),
            "{result:?}"
        );
    }
    let result = entities.light("lamp").brightness_scale(0).declare().await;
    assert!(matches!(result, Err(DeclareError::Invalid(_))));
    let result = entities
        .light("lamp")
        .kelvin_range(6500, 2700)
        .declare()
        .await;
    assert!(matches!(result, Err(DeclareError::Invalid(_))));
    within(broker.settle()).await;
    assert!(broker.retained("homeassistant/light/lamp/config").is_none());
}

#[tokio::test(start_paused = true)]
async fn the_state_of_a_light_is_one_json_object() {
    let (broker, entities) = start().await;
    let light = entities
        .light("lamp")
        .color_modes([
            ColorMode::ColorTemp,
            ColorMode::Hs,
            ColorMode::Rgbww,
            ColorMode::White,
        ])
        .effects(["pulse"])
        .declare()
        .await
        .unwrap();
    let topic = "porch-automations/lamp/state";
    light.set(&LightState::off()).await.unwrap();
    assert_eq!(state(&broker, topic), r#"{"state":"OFF"}"#);
    light
        .set(
            &LightState::on()
                .brightness(128)
                .color(LightColor::ColorTemp(3000)),
        )
        .await
        .unwrap();
    assert_eq!(
        state(&broker, topic),
        r#"{"brightness":128,"color_mode":"color_temp","color_temp":3000,"state":"ON"}"#
    );
    light
        .set(
            &LightState::on()
                .color(LightColor::Hs(30.5, 80.0))
                .effect("pulse"),
        )
        .await
        .unwrap();
    assert_eq!(
        state(&broker, topic),
        r#"{"color":{"h":30.5,"s":80.0},"color_mode":"hs","effect":"pulse","state":"ON"}"#
    );
    light
        .set(&LightState::on().color(LightColor::Rgbww(1, 2, 3, 4, 5)))
        .await
        .unwrap();
    assert_eq!(
        broker.retained_json(topic).unwrap()["color"],
        json!({"r": 1, "g": 2, "b": 3, "c": 4, "w": 5})
    );
    light
        .set(&LightState::on().brightness(10).color(LightColor::White))
        .await
        .unwrap();
    assert_eq!(
        state(&broker, topic),
        r#"{"brightness":10,"color_mode":"white","state":"ON"}"#
    );
    assert_eq!(
        light.current(),
        Some(LightState::on().brightness(10).color(LightColor::White))
    );

    // A mode the light does not have, and a color that is not finite, are refused.
    assert!(matches!(
        light
            .set(&LightState::on().color(LightColor::Rgb(1, 2, 3)))
            .await,
        Err(PublishError::Invalid(_))
    ));
    assert!(matches!(
        light
            .set(&LightState::on().color(LightColor::Hs(f64::NAN, 1.0)))
            .await,
        Err(PublishError::Invalid(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn commands_of_a_light_as_home_assistant_writes_them() {
    let (broker, entities) = start().await;
    let light = entities
        .light("lamp")
        .color_modes([
            ColorMode::ColorTemp,
            ColorMode::Xy,
            ColorMode::Rgbw,
            ColorMode::White,
        ])
        .effects(["pulse"])
        .declare()
        .await
        .unwrap();
    let commands = light.commands();
    let topic = "porch-automations/lamp/set";
    for payload in [
        "ON",
        r#"{"state":"DIM"}"#,
        r#"{"state":"ON","color":{"h":1,"s":2}}"#,
        r#"{"state":"ON","brightness":"high"}"#,
        r#"{"state":"ON","color":{"r":1,"g":2}}"#,
    ] {
        send(&broker, topic, payload);
    }
    send(&broker, topic, r#"{"state":"ON"}"#);
    let command = next(&commands).await;
    assert!(command.on);
    let mut expected = LightCommand::default();
    expected.on = true;
    assert_eq!(command, expected);
    send(
        &broker,
        topic,
        r#"{"state":"ON","color":{"x":0.3,"y":0.4},"brightness":200,"transition":2.5}"#,
    );
    let command = next(&commands).await;
    assert_eq!(command.color, Some(LightColor::Xy(0.3, 0.4)));
    assert_eq!(command.brightness, Some(200));
    assert_eq!(command.transition, Some(2.5));
    send(&broker, topic, r#"{"state":"ON","color_temp":2700}"#);
    assert_eq!(
        next(&commands).await.color,
        Some(LightColor::ColorTemp(2700))
    );
    send(
        &broker,
        topic,
        r#"{"state":"ON","color":{"r":1,"g":2,"b":3,"w":4}}"#,
    );
    assert_eq!(
        next(&commands).await.color,
        Some(LightColor::Rgbw(1, 2, 3, 4))
    );
    send(&broker, topic, r#"{"state":"ON","white":50}"#);
    assert_eq!(next(&commands).await.white, Some(50));
    send(
        &broker,
        topic,
        r#"{"state":"ON","effect":"pulse","flash":2}"#,
    );
    let command = next(&commands).await;
    assert_eq!(command.effect.as_deref(), Some("pulse"));
    assert_eq!(command.flash, Some(2));
    send(&broker, topic, r#"{"state":"OFF","transition":1}"#);
    let command = next(&commands).await;
    assert!(!command.on);
    assert_eq!(command.transition, Some(1.0));
}

#[tokio::test(start_paused = true)]
async fn accepting_commands_keeps_what_a_command_does_not_change() {
    let (broker, entities) = start().await;
    let light = entities
        .light("lamp")
        .color_modes([ColorMode::Hs])
        .declare()
        .await
        .unwrap();
    light
        .set(
            &LightState::on()
                .brightness(40)
                .color(LightColor::Hs(10.0, 20.0)),
        )
        .await
        .unwrap();
    let task = tokio::spawn({
        let light = light.clone();
        async move { light.accept_commands().await }
    });
    send(
        &broker,
        "porch-automations/lamp/set",
        r#"{"state":"ON","brightness":90}"#,
    );
    within(async {
        while light.current().and_then(|s| s.brightness) != Some(90) {
            within(broker.settle()).await;
        }
    })
    .await;
    assert_eq!(
        broker
            .retained_json("porch-automations/lamp/state")
            .unwrap(),
        json!({"state": "ON", "brightness": 90, "color_mode": "hs", "color": {"h": 10.0, "s": 20.0}})
    );
    send(&broker, "porch-automations/lamp/set", r#"{"state":"OFF"}"#);
    within(async {
        while light.current().is_some_and(|s| s.on) {
            within(broker.settle()).await;
        }
    })
    .await;
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn a_light_restores_its_state_and_is_a_component_of_a_device() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "porch-automations/porch/lamp/state",
        r#"{"state":"ON","brightness":77,"color_mode":"rgb","color":{"r":9,"g":8,"b":7}}"#,
    ));
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let porch = porch(&entities);
    let light = porch
        .light("lamp")
        .color_modes([ColorMode::Rgb])
        .declare()
        .await
        .unwrap();
    assert_eq!(
        light.restored(),
        Some(
            LightState::on()
                .brightness(77)
                .color(LightColor::Rgb(9, 8, 7))
        )
    );
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    let component = &config["components"]["lamp"];
    assert_eq!(component["platform"], "light");
    assert_eq!(component["schema"], "json");
    assert_eq!(
        component["command_topic"],
        "porch-automations/porch/lamp/set"
    );
    assert_eq!(component["default_entity_id"], "light.porch_lamp");
}
