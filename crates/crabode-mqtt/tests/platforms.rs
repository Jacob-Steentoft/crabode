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
    AlarmAction, AlarmCode, AlarmState, ColorMode, CoverCommand, CoverState, DeclareError, Device,
    DeviceEntities, Entities, EntitiesOwner, FanCommand, FanDirection, LightColor, LightCommand,
    LightState, LockAction, LockState, SirenState, ValveCommand, ValveState,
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
