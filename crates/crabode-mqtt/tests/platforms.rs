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

use crabode_mqtt::entities::InfraredSignal;
use crabode_mqtt::entities::{
    AlarmAction, AlarmCode, AlarmState, ColorMode, CoverCommand, CoverState, DeclareError, Device,
    DeviceEntities, Entities, EntitiesOwner, FanCommand, FanDirection, HumidifierAction,
    HumidifierClass, HumidifierCommand, LawnMowerActivity, LawnMowerCommand, LightColor,
    LightCommand, LightState, LockAction, LockState, SirenState, SourceType, TrackerLocation,
    UpdateState, VacuumAction, VacuumActivity, VacuumCommand, VacuumState, ValveCommand,
    ValveState, WaterHeaterCommand, WaterHeaterMode,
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

/// No further command arrives.
async fn nothing_more<C>(commands: &crabode_mqtt::entities::Commands<C>) {
    let next = tokio::time::timeout(Duration::from_secs(60), commands.next()).await;
    assert!(next.is_err(), "another command arrived");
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

// ---------------------------------------------------------------------------------------
// Cover and valve

#[tokio::test(start_paused = true)]
async fn the_config_state_and_commands_of_a_cover() {
    let (broker, entities) = start().await;
    let cover = entities
        .cover("blind")
        .device_class("blind")
        .position(true)
        .tilt(true)
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/cover/blind/config"),
        json!({
            "state_topic": "porch-automations/blind/state",
            "command_topic": "porch-automations/blind/set",
            "position_topic": "porch-automations/blind/position",
            "set_position_topic": "porch-automations/blind/position/set",
            "tilt_status_topic": "porch-automations/blind/tilt",
            "tilt_command_topic": "porch-automations/blind/tilt/set",
            "device_class": "blind",
        })
    );
    cover.set_state(CoverState::Opening).await.unwrap();
    cover.set_position(40).await.unwrap();
    cover.set_tilt(100).await.unwrap();
    assert_eq!(state(&broker, "porch-automations/blind/state"), "opening");
    assert_eq!(state(&broker, "porch-automations/blind/position"), "40");
    assert_eq!(state(&broker, "porch-automations/blind/tilt"), "100");
    assert!(matches!(
        cover.set_position(101).await,
        Err(PublishError::Invalid(_))
    ));

    let commands = cover.commands();
    for (topic, payload) in [
        ("porch-automations/blind/set", "UP"),
        ("porch-automations/blind/set", "OPEN"),
        ("porch-automations/blind/set", "STOP"),
        ("porch-automations/blind/position/set", "150"),
        ("porch-automations/blind/position/set", "25"),
        ("porch-automations/blind/tilt/set", "STOP"),
        ("porch-automations/blind/tilt/set", "0"),
        ("porch-automations/blind/set", "CLOSE"),
    ] {
        send(&broker, topic, payload);
        within(broker.settle()).await;
    }
    for expected in [
        CoverCommand::Open,
        CoverCommand::Stop,
        CoverCommand::SetPosition(25),
        CoverCommand::StopTilt,
        CoverCommand::SetTilt(0),
        CoverCommand::Close,
    ] {
        assert_eq!(next(&commands).await, expected);
    }

    let plain = entities.cover("door").stop(false).declare().await.unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/cover/door/config"),
        json!({
            "state_topic": "porch-automations/door/state",
            "command_topic": "porch-automations/door/set",
            "payload_stop": null,
        })
    );
    assert!(matches!(
        plain.set_tilt(3).await,
        Err(PublishError::Invalid(_))
    ));
    let commands = plain.commands();
    send(&broker, "porch-automations/door/set", "STOP");
    send(&broker, "porch-automations/door/set", "CLOSE");
    assert_eq!(next(&commands).await, CoverCommand::Close);
}

#[tokio::test(start_paused = true)]
async fn a_cover_accepts_commands_and_restores() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "porch-automations/porch/blind/state",
        "closed",
    ));
    broker.publish(retained_msg("porch-automations/porch/blind/position", "0"));
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let cover = porch(&entities)
        .cover("blind")
        .position(true)
        .declare()
        .await
        .unwrap();
    let restored = cover.restored();
    assert_eq!(restored.state, Some(CoverState::Closed));
    assert_eq!(restored.position, Some(0));
    assert_eq!(restored.tilt, None);
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["blind"]["platform"], "cover");
    let task = tokio::spawn({
        let cover = cover.clone();
        async move { cover.accept_commands().await }
    });
    send(&broker, "porch-automations/porch/blind/position/set", "60");
    within(async {
        while broker
            .retained("porch-automations/porch/blind/state")
            .is_none_or(|message| message.payload != b"open")
        {
            within(broker.settle()).await;
        }
    })
    .await;
    assert_eq!(
        state(&broker, "porch-automations/porch/blind/position"),
        "60"
    );
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn the_config_state_and_commands_of_a_valve() {
    let (broker, entities) = start().await;
    let valve = entities
        .valve("tap")
        .device_class("water")
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/valve/tap/config"),
        json!({
            "state_topic": "porch-automations/tap/state",
            "command_topic": "porch-automations/tap/set",
            "device_class": "water",
        })
    );
    valve.set_state(ValveState::Closing).await.unwrap();
    assert_eq!(state(&broker, "porch-automations/tap/state"), "closing");
    assert!(matches!(
        valve.set_position(3, None).await,
        Err(PublishError::Invalid(_))
    ));
    let commands = valve.commands();
    for payload in ["STOP", "50", "OPEN"] {
        send(&broker, "porch-automations/tap/set", payload);
    }
    assert_eq!(next(&commands).await, ValveCommand::Open);

    let valve = entities
        .valve("main")
        .reports_position(true)
        .stop(true)
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/valve/main/config"),
        json!({
            "state_topic": "porch-automations/main/state",
            "command_topic": "porch-automations/main/set",
            "reports_position": true,
            "payload_stop": "STOP",
        })
    );
    valve
        .set_position(30, Some(ValveState::Opening))
        .await
        .unwrap();
    assert_eq!(
        broker
            .retained_json("porch-automations/main/state")
            .unwrap(),
        json!({"position": 30, "state": "opening"})
    );
    valve.set_position(80, None).await.unwrap();
    assert_eq!(
        state(&broker, "porch-automations/main/state"),
        r#"{"position":80}"#
    );
    assert!(matches!(
        valve.set_position(80, Some(ValveState::Open)).await,
        Err(PublishError::Invalid(_))
    ));
    assert!(matches!(
        valve.set_state(ValveState::Open).await,
        Err(PublishError::Invalid(_))
    ));
    let commands = valve.commands();
    for payload in ["OPEN", "CLOSE", "STOP", "45", "abc"] {
        send(&broker, "porch-automations/main/set", payload);
        within(broker.settle()).await;
    }
    for expected in [
        ValveCommand::Open,
        ValveCommand::Close,
        ValveCommand::Stop,
        ValveCommand::SetPosition(45),
    ] {
        assert_eq!(next(&commands).await, expected);
    }
}

#[tokio::test(start_paused = true)]
async fn a_valve_restores_its_position() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "porch-automations/main/state",
        r#"{"position":30,"state":"closing"}"#,
    ));
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let valve = entities
        .valve("main")
        .reports_position(true)
        .declare()
        .await
        .unwrap();
    let restored = valve.restored();
    assert_eq!(restored.position, Some(30));
    assert_eq!(restored.state, Some(ValveState::Closing));
}

// ---------------------------------------------------------------------------------------
// Fan

#[tokio::test(start_paused = true)]
async fn the_config_state_and_commands_of_a_fan() {
    let (broker, entities) = start().await;
    let fan = entities
        .fan("ceiling")
        .percentage(true)
        .preset_modes(["breeze", "sleep"])
        .oscillation(true)
        .direction(true)
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/fan/ceiling/config"),
        json!({
            "state_topic": "porch-automations/ceiling/state",
            "command_topic": "porch-automations/ceiling/set",
            "percentage_state_topic": "porch-automations/ceiling/percentage",
            "percentage_command_topic": "porch-automations/ceiling/percentage/set",
            "preset_mode_state_topic": "porch-automations/ceiling/preset",
            "preset_mode_command_topic": "porch-automations/ceiling/preset/set",
            "preset_modes": ["breeze", "sleep"],
            "oscillation_state_topic": "porch-automations/ceiling/oscillation",
            "oscillation_command_topic": "porch-automations/ceiling/oscillation/set",
            "direction_state_topic": "porch-automations/ceiling/direction",
            "direction_command_topic": "porch-automations/ceiling/direction/set",
        })
    );
    fan.set_on(true).await.unwrap();
    fan.set_percentage(Some(33)).await.unwrap();
    fan.set_preset(Some("sleep")).await.unwrap();
    fan.set_oscillating(true).await.unwrap();
    fan.set_direction(FanDirection::Reverse).await.unwrap();
    for (topic, payload) in [
        ("state", "ON"),
        ("percentage", "33"),
        ("preset", "sleep"),
        ("oscillation", "oscillate_on"),
        ("direction", "reverse"),
    ] {
        assert_eq!(
            state(&broker, &format!("porch-automations/ceiling/{topic}")),
            payload
        );
    }
    fan.set_preset(None).await.unwrap();
    fan.set_percentage(None).await.unwrap();
    assert_eq!(state(&broker, "porch-automations/ceiling/preset"), "None");
    assert_eq!(
        state(&broker, "porch-automations/ceiling/percentage"),
        "None"
    );
    assert!(matches!(
        fan.set_preset(Some("storm")).await,
        Err(PublishError::Invalid(_))
    ));

    let commands = fan.commands();
    for (topic, payload) in [
        ("set", "ON"),
        ("percentage/set", "x"),
        ("percentage/set", "70"),
        ("preset/set", "storm"),
        ("preset/set", "breeze"),
        ("oscillation/set", "oscillate_off"),
        ("direction/set", "sideways"),
        ("direction/set", "forward"),
        ("set", "OFF"),
    ] {
        send(
            &broker,
            &format!("porch-automations/ceiling/{topic}"),
            payload,
        );
        within(broker.settle()).await;
    }
    for expected in [
        FanCommand::TurnOn,
        FanCommand::SetPercentage(70),
        FanCommand::SetPreset("breeze".into()),
        FanCommand::Oscillate(false),
        FanCommand::SetDirection(FanDirection::Forward),
        FanCommand::TurnOff,
    ] {
        assert_eq!(next(&commands).await, expected);
    }

    let plain = entities.fan("plain").declare().await.unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/fan/plain/config"),
        json!({
            "state_topic": "porch-automations/plain/state",
            "command_topic": "porch-automations/plain/set",
        })
    );
    assert!(matches!(
        plain.set_percentage(Some(1)).await,
        Err(PublishError::Invalid(_))
    ));
    let result = entities.fan("odd").preset_modes(["None"]).declare().await;
    assert!(matches!(result, Err(DeclareError::Invalid(_))));
}

#[tokio::test(start_paused = true)]
async fn a_fan_restores_and_is_a_component_of_a_device() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg("porch-automations/porch/fan/state", "ON"));
    broker.publish(retained_msg("porch-automations/porch/fan/percentage", "40"));
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let fan = porch(&entities)
        .fan("fan")
        .percentage(true)
        .declare()
        .await
        .unwrap();
    let restored = fan.restored();
    assert_eq!(restored.on, Some(true));
    assert_eq!(restored.percentage, Some(40));
    assert_eq!(restored.preset, None);
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["fan"]["platform"], "fan");
}

// ---------------------------------------------------------------------------------------
// Lock

#[tokio::test(start_paused = true)]
async fn the_config_state_and_commands_of_a_lock() {
    let (broker, entities) = start().await;
    let lock = entities.lock("door").declare().await.unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/lock/door/config"),
        json!({
            "state_topic": "porch-automations/door/state",
            "command_topic": "porch-automations/door/set",
        })
    );
    lock.set(LockState::Jammed).await.unwrap();
    assert_eq!(state(&broker, "porch-automations/door/state"), "JAMMED");
    let commands = lock.commands();
    for payload in ["OPEN", "SHUT", "UNLOCK"] {
        send(&broker, "porch-automations/door/set", payload);
    }
    let command = next(&commands).await;
    assert_eq!(command.action, LockAction::Unlock);
    assert_eq!(command.code, None);

    let lock = porch(&entities)
        .lock("gate")
        .open(true)
        .code_format(r"^\d{4}$")
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    let gate = &config["components"]["gate"];
    assert_eq!(gate["platform"], "lock");
    assert_eq!(gate["payload_open"], "OPEN");
    assert_eq!(gate["code_format"], r"^\d{4}$");
    assert_eq!(
        gate["command_template"],
        r#"{"action": "{{ value }}", "code": {{ code | tojson }}}"#
    );
    let commands = lock.commands();
    for payload in [
        "OPEN",
        r#"{"action": "OPEN", "code": "1234"}"#,
        r#"{"action": "LOCK", "code": null}"#,
    ] {
        send(&broker, "porch-automations/porch/gate/set", payload);
        within(broker.settle()).await;
    }
    let command = next(&commands).await;
    assert_eq!(command.action, LockAction::Open);
    assert_eq!(command.code.as_deref(), Some("1234"));
    let command = next(&commands).await;
    assert_eq!(command.action, LockAction::Lock);
    assert_eq!(command.code, None);
}

// ---------------------------------------------------------------------------------------
// Event and device trigger

#[tokio::test(start_paused = true)]
async fn an_event_is_published_every_time_and_not_retained() {
    let (broker, entities) = start().await;
    let event = entities
        .event("bell", ["ring", "double_press"])
        .device_class("doorbell")
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/event/bell/config"),
        json!({
            "state_topic": "porch-automations/bell/event",
            "event_types": ["ring", "double_press"],
            "device_class": "doorbell",
        })
    );
    broker.take_published();
    event.trigger("ring").await.unwrap();
    event.trigger("ring").await.unwrap();
    let mut attributes = serde_json::Map::new();
    attributes.insert("count".into(), json!(2));
    event
        .trigger_with("double_press", attributes)
        .await
        .unwrap();
    assert!(matches!(
        event.trigger("hold").await,
        Err(PublishError::Invalid(_))
    ));
    within(broker.settle()).await;
    let published: Vec<(String, bool, QoS)> = broker
        .take_published()
        .into_iter()
        .filter(|message| message.topic == "porch-automations/bell/event")
        .map(|message| {
            (
                String::from_utf8(message.payload).unwrap(),
                message.retain,
                message.qos,
            )
        })
        .collect();
    assert_eq!(
        published,
        [
            (r#"{"event_type":"ring"}"#.into(), false, QoS::AtLeastOnce),
            (r#"{"event_type":"ring"}"#.into(), false, QoS::AtLeastOnce),
            (
                r#"{"count":2,"event_type":"double_press"}"#.into(),
                false,
                QoS::AtLeastOnce
            ),
        ]
    );
    assert!(broker.retained("porch-automations/bell/event").is_none());
    let result = entities
        .event("bell2", ["press"])
        .device_class("doorbell")
        .declare()
        .await;
    assert!(matches!(result, Err(DeclareError::Invalid(_))));
    let result = entities
        .event("empty", Vec::<String>::new())
        .declare()
        .await;
    assert!(matches!(result, Err(DeclareError::Invalid(_))));

    // Not sent again after a reconnect.
    broker.drop_connection();
    within(entities.wait_connected()).await.unwrap();
    within(broker.settle()).await;
    assert!(
        broker
            .take_published()
            .iter()
            .all(|message| message.topic != "porch-automations/bell/event")
    );
}

#[tokio::test(start_paused = true)]
async fn a_device_trigger_on_its_own_and_on_a_device() {
    let (broker, entities) = start().await;
    let result = entities
        .device_trigger("button", "button_short_press", "button_1")
        .declare()
        .await;
    assert!(matches!(result, Err(DeclareError::Invalid(_))));

    let trigger = entities
        .device_trigger("button", "button_short_press", "button_1")
        .device(Device::new("remote").name("Remote"))
        .declare()
        .await
        .unwrap();
    assert_eq!(
        broker
            .retained_json("homeassistant/device_automation/button/config")
            .unwrap(),
        json!({
            "automation_type": "trigger",
            "topic": "porch-automations/button/action",
            "type": "button_short_press",
            "subtype": "button_1",
            "payload": "button_short_press_button_1",
            "device": {"identifiers": ["remote"], "name": "Remote"},
            "origin": {"name": "porch-automations"},
        })
    );
    broker.take_published();
    trigger.fire().await.unwrap();
    within(broker.settle()).await;
    let fired = broker.take_published();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].topic, "porch-automations/button/action");
    assert_eq!(fired[0].payload, b"button_short_press_button_1");
    assert!(!fired[0].retain);

    let porch = porch(&entities);
    let long = porch
        .device_trigger("long", "button_long_press", "button_1")
        .topic("porch-automations/porch/action")
        .payload("long")
        .declare()
        .await
        .unwrap();
    porch.sensor("light").declare().await.unwrap();
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(
        config["components"]["long"],
        json!({
            "platform": "device_automation",
            "automation_type": "trigger",
            "topic": "porch-automations/porch/action",
            "type": "button_long_press",
            "subtype": "button_1",
            "payload": "long",
        })
    );
    long.fire().await.unwrap();
    long.remove().await.unwrap();
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert!(config["components"].get("long").is_none());
    assert!(matches!(long.fire().await, Err(PublishError::Invalid(_))));
    trigger.remove().await.unwrap();
    assert_eq!(
        broker
            .retained("homeassistant/device_automation/button/config")
            .map(|message| message.payload),
        None
    );
}

// ---------------------------------------------------------------------------------------
// Siren and alarm control panel

#[tokio::test(start_paused = true)]
async fn the_config_state_and_commands_of_a_siren() {
    let (broker, entities) = start().await;
    let siren = entities
        .siren("alarm")
        .tones(["fire", "bell"])
        .volume(false)
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/siren/alarm/config"),
        json!({
            "state_topic": "porch-automations/alarm/state",
            "command_topic": "porch-automations/alarm/set",
            "available_tones": ["fire", "bell"],
            "support_volume_set": false,
        })
    );
    siren
        .set(&SirenState::on().tone("bell").duration(10).volume(0.5))
        .await
        .unwrap();
    assert_eq!(
        state(&broker, "porch-automations/alarm/state"),
        r#"{"duration":10,"state":"ON","tone":"bell","volume_level":0.5}"#
    );
    assert!(matches!(
        siren.set(&SirenState::on().tone("horn")).await,
        Err(PublishError::Invalid(_))
    ));
    let commands = siren.commands();
    for payload in [
        "ON",
        r#"{"state":"ON","tone":"horn"}"#,
        r#"{"state":"ON","volume_level":2}"#,
        r#"{"state":"ON","tone":"fire","duration":5,"volume_level":0.25}"#,
        r#"{"state":"OFF"}"#,
    ] {
        send(&broker, "porch-automations/alarm/set", payload);
        within(broker.settle()).await;
    }
    let command = next(&commands).await;
    assert!(command.on);
    assert_eq!(command.tone.as_deref(), Some("fire"));
    assert_eq!(command.duration, Some(5));
    assert_eq!(command.volume, Some(0.25));
    assert!(!next(&commands).await.on);
    let after = siren.current().unwrap().with_command(&command);
    assert_eq!(after.tone.as_deref(), Some("fire"));
    assert_eq!(after.duration, Some(5));
}

#[tokio::test(start_paused = true)]
async fn the_config_state_and_commands_of_an_alarm_control_panel() {
    let (broker, entities) = start().await;
    let panel = entities
        .alarm_control_panel("house")
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/alarm_control_panel/house/config"),
        json!({
            "state_topic": "porch-automations/house/state",
            "command_topic": "porch-automations/house/set",
            "code_arm_required": false,
            "code_disarm_required": false,
            "code_trigger_required": false,
        })
    );
    panel.set(AlarmState::ArmedNight).await.unwrap();
    assert_eq!(
        state(&broker, "porch-automations/house/state"),
        "armed_night"
    );
    let commands = panel.commands();
    for payload in ["ARM_SOMETIMES", "ARM_VACATION", "DISARM"] {
        send(&broker, "porch-automations/house/set", payload);
        within(broker.settle()).await;
    }
    assert_eq!(next(&commands).await.action, AlarmAction::ArmVacation);
    assert_eq!(next(&commands).await.action, AlarmAction::Disarm);

    let panel = porch(&entities)
        .alarm_control_panel("panel")
        .actions([AlarmAction::ArmAway, AlarmAction::Trigger])
        .code(AlarmCode::Number)
        .code_required(true, true, false)
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    let component = &config["components"]["panel"];
    assert_eq!(component["platform"], "alarm_control_panel");
    assert_eq!(
        component["supported_features"],
        json!(["arm_away", "trigger"])
    );
    assert_eq!(component["code"], "REMOTE_CODE");
    assert_eq!(component["code_trigger_required"], false);
    assert!(component.get("code_arm_required").is_none());
    let commands = panel.commands();
    for payload in [
        r#"{"action": "ARM_HOME", "code": "1"}"#,
        r#"{"action": "ARM_AWAY", "code": "1234"}"#,
        r#"{"action": "TRIGGER", "code": null}"#,
    ] {
        send(&broker, "porch-automations/porch/panel/set", payload);
        within(broker.settle()).await;
    }
    let command = next(&commands).await;
    assert_eq!(command.action, AlarmAction::ArmAway);
    assert_eq!(command.code.as_deref(), Some("1234"));
    let command = next(&commands).await;
    assert_eq!(command.action, AlarmAction::Trigger);
    assert_eq!(command.code, None);
}

// ---------------------------------------------------------------------------------------
// Humidifier

#[tokio::test(start_paused = true)]
async fn the_config_state_and_commands_of_a_humidifier() {
    let (broker, entities) = start().await;
    let dryer = entities
        .humidifier("dryer")
        .device_class(HumidifierClass::Dehumidifier)
        .modes(["normal", "boost"])
        .current_humidity(true)
        .action(true)
        .min_humidity(30)
        .max_humidity(80)
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/humidifier/dryer/config"),
        json!({
            "state_topic": "porch-automations/dryer/state",
            "command_topic": "porch-automations/dryer/set",
            "target_humidity_state_topic": "porch-automations/dryer/target_humidity",
            "target_humidity_command_topic": "porch-automations/dryer/target_humidity/set",
            "mode_state_topic": "porch-automations/dryer/mode",
            "mode_command_topic": "porch-automations/dryer/mode/set",
            "modes": ["normal", "boost"],
            "current_humidity_topic": "porch-automations/dryer/current_humidity",
            "action_topic": "porch-automations/dryer/action",
            "device_class": "dehumidifier",
            "min_humidity": 30,
            "max_humidity": 80,
        })
    );

    dryer.set_on(true).await.unwrap();
    dryer.set_target_humidity(Some(55)).await.unwrap();
    dryer.set_current_humidity(Some(61.5)).await.unwrap();
    dryer.set_mode(Some("boost")).await.unwrap();
    dryer.set_action(HumidifierAction::Drying).await.unwrap();
    within(broker.settle()).await;
    for (topic, payload) in [
        ("state", "ON"),
        ("target_humidity", "55"),
        ("current_humidity", "61.5"),
        ("mode", "boost"),
        ("action", "drying"),
    ] {
        assert_eq!(
            state(&broker, &format!("porch-automations/dryer/{topic}")),
            payload
        );
    }
    dryer.set_mode(None).await.unwrap();
    dryer.set_target_humidity(None).await.unwrap();
    assert_eq!(state(&broker, "porch-automations/dryer/mode"), "None");
    assert_eq!(
        state(&broker, "porch-automations/dryer/target_humidity"),
        "None"
    );
    for result in [
        dryer.set_target_humidity(Some(90)).await,
        dryer.set_current_humidity(Some(101.0)).await,
        dryer.set_mode(Some("eco")).await,
    ] {
        assert!(matches!(result, Err(PublishError::Invalid(_))));
    }

    let commands = dryer.commands();
    for (topic, payload) in [
        ("set", "ON"),
        ("target_humidity/set", "x"),
        ("target_humidity/set", "45"),
        ("mode/set", "eco"),
        ("mode/set", "normal"),
        ("set", "OFF"),
    ] {
        send(
            &broker,
            &format!("porch-automations/dryer/{topic}"),
            payload,
        );
        within(broker.settle()).await;
    }
    for expected in [
        HumidifierCommand::TurnOn,
        HumidifierCommand::SetHumidity(45),
        HumidifierCommand::SetMode("normal".into()),
        HumidifierCommand::TurnOff,
    ] {
        assert_eq!(next(&commands).await, expected);
    }

    let plain = entities.humidifier("plain").declare().await.unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/humidifier/plain/config"),
        json!({
            "state_topic": "porch-automations/plain/state",
            "command_topic": "porch-automations/plain/set",
            "target_humidity_state_topic": "porch-automations/plain/target_humidity",
            "target_humidity_command_topic": "porch-automations/plain/target_humidity/set",
        })
    );
    assert!(matches!(
        plain.set_mode(Some("normal")).await,
        Err(PublishError::Invalid(_))
    ));
    for builder in [
        entities.humidifier("a").modes(["None"]),
        entities.humidifier("b").max_humidity(101),
        entities.humidifier("c").min_humidity(60).max_humidity(60),
    ] {
        assert!(matches!(
            builder.declare().await,
            Err(DeclareError::Invalid(_))
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn a_humidifier_restores_and_is_a_component_of_a_device() {
    let broker = FakeBroker::new();
    for (topic, payload) in [
        ("state", "OFF"),
        ("target_humidity", "50"),
        ("current_humidity", "48.2"),
        ("mode", "gone"),
    ] {
        broker.publish(retained_msg(
            &format!("porch-automations/porch/humid/{topic}"),
            payload,
        ));
    }
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let humidifier = porch(&entities)
        .humidifier("humid")
        .modes(["normal"])
        .current_humidity(true)
        .declare()
        .await
        .unwrap();
    let restored = humidifier.restored();
    assert_eq!(restored.on, Some(false));
    assert_eq!(restored.target_humidity, Some(50));
    assert_eq!(restored.current_humidity, Some(48.2));
    assert_eq!(restored.mode, None);
    assert_eq!(restored.action, None);
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["humid"]["platform"], "humidifier");
}

// ---------------------------------------------------------------------------------------
// Water heater

#[tokio::test(start_paused = true)]
async fn the_config_state_and_commands_of_a_water_heater() {
    let (broker, entities) = start().await;
    let boiler = entities
        .water_heater("boiler")
        .modes([
            WaterHeaterMode::Eco,
            WaterHeaterMode::Performance,
            WaterHeaterMode::Off,
        ])
        .power(true)
        .min_temp(40.0)
        .max_temp(70.0)
        .precision(0.5)
        .temperature_unit("C")
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/water_heater/boiler/config"),
        json!({
            "current_temperature_topic": "porch-automations/boiler/current_temperature",
            "temperature_state_topic": "porch-automations/boiler/target_temperature",
            "temperature_command_topic": "porch-automations/boiler/target_temperature/set",
            "mode_state_topic": "porch-automations/boiler/mode",
            "mode_command_topic": "porch-automations/boiler/mode/set",
            "power_command_topic": "porch-automations/boiler/power/set",
            "modes": ["eco", "performance", "off"],
            "min_temp": 40.0,
            "max_temp": 70.0,
            "precision": 0.5,
            "temperature_unit": "C",
        })
    );
    boiler.set_current_temperature(51.5).await.unwrap();
    boiler.set_target_temperature(55.0).await.unwrap();
    boiler.set_mode(WaterHeaterMode::Eco).await.unwrap();
    within(broker.settle()).await;
    assert_eq!(
        state(&broker, "porch-automations/boiler/current_temperature"),
        "51.5"
    );
    assert_eq!(
        state(&broker, "porch-automations/boiler/target_temperature"),
        "55"
    );
    assert_eq!(state(&broker, "porch-automations/boiler/mode"), "eco");
    assert!(matches!(
        boiler.set_mode(WaterHeaterMode::Gas).await,
        Err(PublishError::Invalid(_))
    ));

    let commands = boiler.commands();
    for (topic, payload) in [
        ("mode/set", "gas"),
        ("mode/set", "performance"),
        ("target_temperature/set", "60.0"),
        ("power/set", "OFF"),
        ("power/set", "ON"),
    ] {
        send(
            &broker,
            &format!("porch-automations/boiler/{topic}"),
            payload,
        );
        within(broker.settle()).await;
    }
    for expected in [
        WaterHeaterCommand::SetMode(WaterHeaterMode::Performance),
        WaterHeaterCommand::SetTemperature(60.0),
        WaterHeaterCommand::TurnOff,
        WaterHeaterCommand::TurnOn,
    ] {
        assert_eq!(next(&commands).await, expected);
    }

    entities.water_heater("plain").declare().await.unwrap();
    let config = own_keys(&broker, "homeassistant/water_heater/plain/config");
    assert_eq!(
        config["modes"],
        json!([
            "eco",
            "electric",
            "gas",
            "heat_pump",
            "high_demand",
            "performance",
            "off"
        ])
    );
    assert!(config.get("power_command_topic").is_none());
    for builder in [
        entities.water_heater("a").modes([]),
        entities.water_heater("b").precision(0.2),
        entities.water_heater("c").max_temp(f64::NAN),
    ] {
        assert!(matches!(
            builder.declare().await,
            Err(DeclareError::Invalid(_))
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn a_water_heater_restores_and_is_a_component_of_a_device() {
    let broker = FakeBroker::new();
    for (topic, payload) in [
        ("current_temperature", "47"),
        ("target_temperature", "50.5"),
        ("mode", "heat_pump"),
    ] {
        broker.publish(retained_msg(
            &format!("porch-automations/porch/tank/{topic}"),
            payload,
        ));
    }
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let tank = porch(&entities)
        .water_heater("tank")
        .declare()
        .await
        .unwrap();
    let restored = tank.restored();
    assert_eq!(restored.current_temperature, Some(47.0));
    assert_eq!(restored.target_temperature, Some(50.5));
    assert_eq!(restored.mode, Some(WaterHeaterMode::HeatPump));
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["tank"]["platform"], "water_heater");
}

// ---------------------------------------------------------------------------------------
// Scene

#[tokio::test(start_paused = true)]
async fn a_scene_is_activated() {
    let (broker, entities) = start().await;
    let scene = entities.scene("evening").declare().await.unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/scene/evening/config"),
        json!({ "command_topic": "porch-automations/evening/activate" })
    );
    let custom = porch(&entities)
        .scene("night")
        .payload_on("GO")
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["night"]["platform"], "scene");
    assert_eq!(config["components"]["night"]["payload_on"], "GO");

    let (activations, others) = (scene.commands(), custom.commands());
    send(&broker, "porch-automations/evening/activate", "OFF");
    send(&broker, "porch-automations/evening/activate", "ON");
    send(&broker, "porch-automations/porch/night/activate", "ON");
    send(&broker, "porch-automations/porch/night/activate", "GO");
    within(broker.settle()).await;
    next(&activations).await;
    next(&others).await;
    nothing_more(&activations).await;
    nothing_more(&others).await;
    assert!(matches!(
        entities.scene("empty").payload_on("").declare().await,
        Err(DeclareError::Invalid(_))
    ));
}

// ---------------------------------------------------------------------------------------
// Update

#[tokio::test(start_paused = true)]
async fn the_config_state_and_install_of_an_update() {
    let (broker, entities) = start().await;
    let update = entities
        .update("firmware")
        .firmware(true)
        .install(true)
        .display_precision(1)
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/update/firmware/config"),
        json!({
            "state_topic": "porch-automations/firmware/state",
            "command_topic": "porch-automations/firmware/install",
            "payload_install": "install",
            "device_class": "firmware",
            "display_precision": 1,
        })
    );
    update
        .set(
            &UpdateState::available("1.0.0", "1.1.0")
                .title("Porch firmware")
                .release_summary("Fixes")
                .release_url("https://example.org/notes"),
        )
        .await
        .unwrap();
    within(broker.settle()).await;
    assert_eq!(
        broker
            .retained_json("porch-automations/firmware/state")
            .unwrap(),
        json!({
            "installed_version": "1.0.0",
            "latest_version": "1.1.0",
            "title": "Porch firmware",
            "release_summary": "Fixes",
            "release_url": "https://example.org/notes",
            "update_percentage": null,
            "in_progress": false,
        })
    );
    update
        .set(&UpdateState::available("1.0.0", "1.1.0").installing(Some(42.5)))
        .await
        .unwrap();
    within(broker.settle()).await;
    let state = broker
        .retained_json("porch-automations/firmware/state")
        .unwrap();
    assert_eq!(state["in_progress"], true);
    assert_eq!(state["update_percentage"], 42.5);
    assert!(matches!(
        update
            .set(&UpdateState::current("1").installing(Some(120.0)))
            .await,
        Err(PublishError::Invalid(_))
    ));

    let commands = update.commands();
    send(&broker, "porch-automations/firmware/install", "now");
    send(&broker, "porch-automations/firmware/install", "install");
    within(broker.settle()).await;
    next(&commands).await;
    nothing_more(&commands).await;

    entities.update("plain").declare().await.unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/update/plain/config"),
        json!({ "state_topic": "porch-automations/plain/state" })
    );
}

#[tokio::test(start_paused = true)]
async fn an_update_restores_and_is_a_component_of_a_device() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "porch-automations/porch/app/state",
        r#"{"installed_version":"2.0","latest_version":"2.1","in_progress":false}"#,
    ));
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let update = porch(&entities).update("app").declare().await.unwrap();
    assert_eq!(
        update.restored(),
        Some(UpdateState::available("2.0", "2.1"))
    );
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["app"]["platform"], "update");
}

// ---------------------------------------------------------------------------------------
// Notify

#[tokio::test(start_paused = true)]
async fn a_notify_entity_receives_messages() {
    let (broker, entities) = start().await;
    let notify = entities.notify("speaker").declare().await.unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/notify/speaker/config"),
        json!({ "command_topic": "porch-automations/speaker/set" })
    );
    let messages = notify.commands();
    send(&broker, "porch-automations/speaker/set", "The post is here");
    within(broker.settle()).await;
    assert_eq!(next(&messages).await, "The post is here");

    porch(&entities).notify("panel").declare().await.unwrap();
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["panel"]["platform"], "notify");
}

// ---------------------------------------------------------------------------------------
// Tag scanner

#[tokio::test(start_paused = true)]
async fn a_tag_scanner_on_its_own_and_on_a_device() {
    let (broker, entities) = start().await;
    let scanner = entities.tag_scanner("reader").declare().await.unwrap();
    let mut config = broker
        .retained_json("homeassistant/tag/reader/config")
        .unwrap();
    assert_eq!(config["origin"]["name"], "porch-automations");
    config.as_object_mut().unwrap().remove("origin");
    assert_eq!(config, json!({ "topic": "porch-automations/reader/tag" }));
    broker.take_published();
    scanner.scanned("04-a1-b2").await.unwrap();
    scanner.scanned("04-a1-b2").await.unwrap();
    within(broker.settle()).await;
    let sent: Vec<_> = broker
        .take_published()
        .into_iter()
        .filter(|message| message.topic == "porch-automations/reader/tag")
        .collect();
    assert_eq!(sent.len(), 2);
    assert!(!sent[0].retain);
    assert_eq!(sent[0].payload, b"04-a1-b2");
    assert!(matches!(
        scanner.scanned(" ").await,
        Err(PublishError::Invalid(_))
    ));

    let on_device = porch(&entities)
        .tag_scanner("door")
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["door"]["platform"], "tag");
    assert_eq!(
        config["components"]["door"]["topic"],
        "porch-automations/porch/door/tag"
    );
    assert!(config["components"]["door"].get("unique_id").is_none());
    on_device.remove().await.unwrap();
    within(broker.settle()).await;
    assert!(
        broker
            .retained_json("homeassistant/device/porch/config")
            .is_none(),
        "the device had no other component"
    );
}

// ---------------------------------------------------------------------------------------
// Date, time, datetime

#[tokio::test(start_paused = true)]
async fn the_config_state_and_commands_of_a_date_a_time_and_a_datetime() {
    use jiff::Timestamp;
    use jiff::civil::{Date, Time};

    let (broker, entities) = start().await;
    let date = entities.date("holiday").declare().await.unwrap();
    let time = entities.time("alarm").declare().await.unwrap();
    let datetime = entities.datetime("visit").declare().await.unwrap();
    for (component, id) in [
        ("date", "holiday"),
        ("time", "alarm"),
        ("datetime", "visit"),
    ] {
        assert_eq!(
            own_keys(&broker, &format!("homeassistant/{component}/{id}/config")),
            json!({
                "state_topic": format!("porch-automations/{id}/state"),
                "command_topic": format!("porch-automations/{id}/set"),
            })
        );
    }

    date.set(Some(Date::constant(2026, 12, 24))).await.unwrap();
    time.set(Some(Time::constant(7, 30, 0, 0))).await.unwrap();
    let at: Timestamp = "2026-12-24T18:00:00Z".parse().unwrap();
    datetime.set(Some(at)).await.unwrap();
    within(broker.settle()).await;
    assert_eq!(
        state(&broker, "porch-automations/holiday/state"),
        "2026-12-24"
    );
    assert_eq!(state(&broker, "porch-automations/alarm/state"), "07:30:00");
    assert_eq!(
        state(&broker, "porch-automations/visit/state"),
        "2026-12-24T18:00:00Z"
    );
    date.set(None).await.unwrap();
    assert_eq!(state(&broker, "porch-automations/holiday/state"), "None");

    let (dates, times, datetimes) = (date.commands(), time.commands(), datetime.commands());
    for (topic, payload) in [
        ("holiday", "christmas"),
        ("holiday", "2027-01-01"),
        ("alarm", "25:00"),
        ("alarm", "06:45:00"),
        ("visit", "2027-01-01T10:00:00"),
        ("visit", "2027-01-01T10:00:00+00:00"),
    ] {
        send(&broker, &format!("porch-automations/{topic}/set"), payload);
        within(broker.settle()).await;
    }
    assert_eq!(next(&dates).await, Date::constant(2027, 1, 1));
    assert_eq!(next(&times).await, Time::constant(6, 45, 0, 0));
    assert_eq!(
        next(&datetimes).await,
        "2027-01-01T10:00:00Z".parse::<Timestamp>().unwrap()
    );
    nothing_more(&dates).await;
    nothing_more(&datetimes).await;
}

#[tokio::test(start_paused = true)]
async fn a_date_restores_and_is_a_component_of_a_device() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "porch-automations/porch/day/state",
        "2026-05-01",
    ));
    broker.publish(retained_msg("porch-automations/porch/hour/state", "None"));
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let porch = porch(&entities);
    let day = porch.date("day").declare().await.unwrap();
    let hour = porch.time("hour").declare().await.unwrap();
    assert_eq!(
        day.restored(),
        Some(jiff::civil::Date::constant(2026, 5, 1))
    );
    assert_eq!(hour.restored(), None);
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["day"]["platform"], "date");
    assert_eq!(config["components"]["hour"]["platform"], "time");
}

// ---------------------------------------------------------------------------------------
// Device tracker

#[tokio::test(start_paused = true)]
async fn the_config_and_state_of_a_device_tracker() {
    let (broker, entities) = start().await;
    let phone = entities
        .device_tracker("phone")
        .source_type(SourceType::Router)
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/device_tracker/phone/config"),
        json!({
            "state_topic": "porch-automations/phone/state",
            "json_attributes_topic": "porch-automations/phone/attributes",
            "source_type": "router",
        })
    );
    for (location, payload) in [
        (Some(TrackerLocation::Home), "home"),
        (Some(TrackerLocation::NotHome), "not_home"),
        (Some(TrackerLocation::Zone("Office".into())), "Office"),
        (None, "None"),
    ] {
        phone.set_location(location).await.unwrap();
        within(broker.settle()).await;
        assert_eq!(state(&broker, "porch-automations/phone/state"), payload);
    }
    phone.set_position(55.5, 12.25, 20.0).await.unwrap();
    within(broker.settle()).await;
    assert_eq!(
        broker
            .retained_json("porch-automations/phone/attributes")
            .unwrap(),
        json!({"latitude": 55.5, "longitude": 12.25, "gps_accuracy": 20.0})
    );
    for result in [
        phone.set_position(91.0, 0.0, 1.0).await,
        phone.set_position(0.0, 0.0, -1.0).await,
        phone
            .set_location(Some(TrackerLocation::Zone(" ".into())))
            .await,
    ] {
        assert!(matches!(result, Err(PublishError::Invalid(_))));
    }
}

#[tokio::test(start_paused = true)]
async fn a_device_tracker_restores_and_is_a_component_of_a_device() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "porch-automations/porch/tracker/state",
        "Office",
    ));
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let tracker = porch(&entities)
        .device_tracker("tracker")
        .declare()
        .await
        .unwrap();
    assert_eq!(
        tracker.restored(),
        Some(Some(TrackerLocation::Zone("Office".into())))
    );
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(
        config["components"]["tracker"]["platform"],
        "device_tracker"
    );
    assert!(config["components"]["tracker"]["json_attributes_topic"].is_string());
}

// ---------------------------------------------------------------------------------------
// Lawn mower

#[tokio::test(start_paused = true)]
async fn the_config_state_and_commands_of_a_lawn_mower() {
    let (broker, entities) = start().await;
    let mower = entities.lawn_mower("mower").declare().await.unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/lawn_mower/mower/config"),
        json!({
            "activity_state_topic": "porch-automations/mower/activity",
            "start_mowing_command_topic": "porch-automations/mower/start_mowing",
            "pause_command_topic": "porch-automations/mower/pause",
            "dock_command_topic": "porch-automations/mower/dock",
            "stop_command_topic": "porch-automations/mower/stop",
        })
    );
    mower
        .set_activity(Some(LawnMowerActivity::Returning))
        .await
        .unwrap();
    within(broker.settle()).await;
    assert_eq!(
        state(&broker, "porch-automations/mower/activity"),
        "returning"
    );
    mower.set_activity(None).await.unwrap();
    assert_eq!(state(&broker, "porch-automations/mower/activity"), "None");

    let commands = mower.commands();
    for (topic, payload) in [
        ("pause", "start_mowing"),
        ("start_mowing", "start_mowing"),
        ("dock", "dock"),
    ] {
        send(
            &broker,
            &format!("porch-automations/mower/{topic}"),
            payload,
        );
        within(broker.settle()).await;
    }
    assert_eq!(next(&commands).await, LawnMowerCommand::StartMowing);
    assert_eq!(next(&commands).await, LawnMowerCommand::Dock);
    nothing_more(&commands).await;
    assert_eq!(LawnMowerCommand::Stop.activity(), LawnMowerActivity::Idle);

    let simple = porch(&entities)
        .lawn_mower("simple")
        .commands([LawnMowerCommand::StartMowing, LawnMowerCommand::Dock])
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    let component = &config["components"]["simple"];
    assert_eq!(component["platform"], "lawn_mower");
    assert!(component.get("pause_command_topic").is_none());
    assert!(component["dock_command_topic"].is_string());
    simple
        .set_activity(Some(LawnMowerActivity::Docked))
        .await
        .unwrap();
}

// ---------------------------------------------------------------------------------------
// Vacuum

#[tokio::test(start_paused = true)]
async fn the_config_state_and_commands_of_a_vacuum() {
    let (broker, entities) = start().await;
    let vacuum = entities
        .vacuum("robot")
        .actions([
            VacuumAction::Start,
            VacuumAction::Pause,
            VacuumAction::ReturnToBase,
        ])
        .fan_speeds(["quiet", "max"])
        .send_command(true)
        .segments(true)
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/vacuum/robot/config"),
        json!({
            "state_topic": "porch-automations/robot/state",
            "command_topic": "porch-automations/robot/set",
            "set_fan_speed_topic": "porch-automations/robot/fan_speed/set",
            "send_command_topic": "porch-automations/robot/send_command",
            "clean_segments_command_topic": "porch-automations/robot/clean_segments",
            "fan_speed_list": ["quiet", "max"],
            "supported_features": ["start", "pause", "return_home", "fan_speed", "send_command"],
        })
    );
    vacuum
        .set(
            &VacuumState::new(VacuumActivity::Cleaning)
                .fan_speed("quiet")
                .segments([("1", "Kitchen"), ("2", "Hall")]),
        )
        .await
        .unwrap();
    within(broker.settle()).await;
    assert_eq!(
        broker
            .retained_json("porch-automations/robot/state")
            .unwrap(),
        json!({"state": "cleaning", "fan_speed": "quiet", "segments": {"1": "Kitchen", "2": "Hall"}})
    );
    assert!(matches!(
        vacuum
            .set(&VacuumState::new(VacuumActivity::Idle).fan_speed("turbo"))
            .await,
        Err(PublishError::Invalid(_))
    ));
    vacuum.set(&VacuumState::default()).await.unwrap();
    within(broker.settle()).await;
    assert_eq!(
        broker
            .retained_json("porch-automations/robot/state")
            .unwrap(),
        json!({"state": null})
    );

    let commands = vacuum.commands();
    for (topic, payload) in [
        ("set", "locate"),
        ("set", "pause"),
        ("fan_speed/set", "turbo"),
        ("fan_speed/set", "max"),
        ("send_command", "beep"),
        ("send_command", r#"{"command":"mop","level":2}"#),
        ("clean_segments", r#"["2","1"]"#),
    ] {
        send(
            &broker,
            &format!("porch-automations/robot/{topic}"),
            payload,
        );
        within(broker.settle()).await;
    }
    assert_eq!(
        next(&commands).await,
        VacuumCommand::Action(VacuumAction::Pause)
    );
    assert_eq!(
        next(&commands).await,
        VacuumCommand::SetFanSpeed("max".into())
    );
    assert_eq!(
        next(&commands).await,
        VacuumCommand::SendCommand {
            command: "beep".into(),
            params: serde_json::Map::new()
        }
    );
    let VacuumCommand::SendCommand { command, params } = next(&commands).await else {
        panic!("a send_command");
    };
    assert_eq!(command, "mop");
    assert_eq!(params["level"], 2);
    assert_eq!(
        next(&commands).await,
        VacuumCommand::CleanSegments(vec!["2".into(), "1".into()])
    );

    entities.vacuum("plain").declare().await.unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/vacuum/plain/config"),
        json!({
            "state_topic": "porch-automations/plain/state",
            "command_topic": "porch-automations/plain/set",
            "supported_features": ["start", "stop", "return_home", "clean_spot"],
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_vacuum_restores_and_is_a_component_of_a_device() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "porch-automations/porch/robot/state",
        r#"{"state":"docked","fan_speed":"max","segments":{"7":"Porch"}}"#,
    ));
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let vacuum = porch(&entities)
        .vacuum("robot")
        .fan_speeds(["max"])
        .declare()
        .await
        .unwrap();
    assert_eq!(
        vacuum.restored(),
        Some(
            VacuumState::new(VacuumActivity::Docked)
                .fan_speed("max")
                .segments([("7", "Porch")])
        )
    );
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["robot"]["platform"], "vacuum");
}

// ---------------------------------------------------------------------------------------
// Camera and image

#[tokio::test(start_paused = true)]
async fn a_camera_and_an_image_publish_raw_bytes() {
    let (broker, entities) = start().await;
    let picture: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0, 0xff, 0x10];
    let camera = entities.camera("door").declare().await.unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/camera/door/config"),
        json!({ "topic": "porch-automations/door/image" })
    );
    camera.set_image(picture.clone()).await.unwrap();
    within(broker.settle()).await;
    let retained = broker.retained("porch-automations/door/image").unwrap();
    assert_eq!(retained.payload, picture);
    assert!(retained.retain);
    assert!(matches!(
        camera.set_image(Vec::new()).await,
        Err(PublishError::Invalid(_))
    ));

    let image = entities
        .image("chart")
        .content_type("image/png")
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/image/chart/config"),
        json!({ "image_topic": "porch-automations/chart/image", "content_type": "image/png" })
    );
    image.set_image(picture.clone()).await.unwrap();
    within(broker.settle()).await;
    assert_eq!(
        broker
            .retained("porch-automations/chart/image")
            .unwrap()
            .payload,
        picture
    );
    assert!(matches!(
        image.set_url("https://example.org/a.png").await,
        Err(PublishError::Invalid(_))
    ));

    let link = porch(&entities)
        .image("link")
        .url(true)
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["link"]["platform"], "image");
    assert_eq!(
        config["components"]["link"]["url_topic"],
        "porch-automations/porch/link/url"
    );
    link.set_url("https://example.org/a.png").await.unwrap();
    within(broker.settle()).await;
    assert_eq!(
        state(&broker, "porch-automations/porch/link/url"),
        "https://example.org/a.png"
    );
    for result in [
        link.set_url("ftp://example.org/a.png").await,
        link.set_image(picture.clone()).await,
    ] {
        assert!(matches!(result, Err(PublishError::Invalid(_))));
    }
    assert!(matches!(
        entities
            .image("odd")
            .url(true)
            .content_type("image/png")
            .declare()
            .await,
        Err(DeclareError::Invalid(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn a_camera_restores_its_last_picture() {
    let broker = FakeBroker::new();
    broker.publish(
        Publish::new("porch-automations/door/image", vec![1u8, 2, 3])
            .qos(QoS::AtLeastOnce)
            .retain(true),
    );
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let camera = entities.camera("door").declare().await.unwrap();
    assert_eq!(camera.restored(), Some(vec![1, 2, 3]));
}

// ---------------------------------------------------------------------------------------
// Infrared

#[tokio::test(start_paused = true)]
async fn an_infrared_emitter_reads_commands() {
    let (broker, entities) = start().await;
    let emitter = entities
        .infrared_emitter("blaster")
        .declare()
        .await
        .unwrap();
    assert_eq!(
        own_keys(&broker, "homeassistant/infrared/blaster/config"),
        json!({ "schema": "emitter", "command_topic": "porch-automations/blaster/set" })
    );
    let commands = emitter.commands();
    for payload in [
        "not json",
        r#"{"timings": []}"#,
        r#"{"timings": [9000, -4500, 560], "modulation": 38000, "repeat_count": 1}"#,
        r#"{"timings": [560, -560], "modulation": null, "repeat_count": 0}"#,
    ] {
        send(&broker, "porch-automations/blaster/set", payload);
        within(broker.settle()).await;
    }
    let first = next(&commands).await;
    assert_eq!(first.timings, [9000, -4500, 560]);
    assert_eq!(first.modulation, Some(38000));
    assert_eq!(first.repeat_count, 1);
    let second = next(&commands).await;
    assert_eq!(second.timings, [560, -560]);
    assert_eq!(second.modulation, None);
    nothing_more(&commands).await;

    porch(&entities)
        .infrared_emitter("remote")
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["remote"]["platform"], "infrared");
    assert_eq!(config["components"]["remote"]["schema"], "emitter");
}

#[tokio::test(start_paused = true)]
async fn an_infrared_receiver_publishes_signals_once() {
    let (broker, entities) = start().await;
    let receiver = porch(&entities)
        .infrared_receiver("eye")
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/device/porch/config")
        .unwrap();
    assert_eq!(config["components"]["eye"]["schema"], "receiver");
    assert_eq!(
        config["components"]["eye"]["state_topic"],
        "porch-automations/porch/eye/state"
    );
    broker.take_published();
    let signal = InfraredSignal::new(vec![9000, -4500, 560]).modulation(38000);
    receiver.received(&signal).await.unwrap();
    receiver.received(&signal).await.unwrap();
    receiver
        .received(&InfraredSignal::new(vec![560]))
        .await
        .unwrap();
    within(broker.settle()).await;
    let sent: Vec<_> = broker
        .take_published()
        .into_iter()
        .filter(|message| message.topic == "porch-automations/porch/eye/state")
        .collect();
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|message| !message.retain));
    assert_eq!(
        serde_json::from_slice::<Value>(&sent[0].payload).unwrap(),
        json!({"timings": [9000, -4500, 560], "modulation": 38000})
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&sent[2].payload).unwrap(),
        json!({"timings": [560]})
    );
    assert!(matches!(
        receiver.received(&InfraredSignal::new(Vec::new())).await,
        Err(PublishError::Invalid(_))
    ));
}
