//! Devices whose entities are announced together (device discovery), against `FakeBroker`, on
//! Tokio's paused clock.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::time::Duration;

use crabode_mqtt::entities::{
    ChildDevice, DeclareError, Device, DeviceEntities, Entities, EntitiesOwner, Origin,
};
use crabode_mqtt::testing::FakeBroker;
use crabode_mqtt::{Options, Publish, PublishError, QoS};
use serde_json::json;

const PORCH: &str = "homeassistant/device/porch/config";

async fn within<F: Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(3600), future)
        .await
        .expect("did not happen within an hour of virtual time")
}

async fn start_on(broker: &FakeBroker) -> EntitiesOwner {
    let entities = Entities::builder("porch-automations")
        .origin(Origin::new("porch-automations").sw_version("1.2.0"))
        .unwrap()
        .start(broker.connector(), Options::new("porch-automations"))
        .expect("valid options");
    within(entities.wait_connected()).await.expect("connects");
    within(broker.settle()).await;
    broker.take_published();
    entities
}

async fn start() -> (FakeBroker, EntitiesOwner) {
    let broker = FakeBroker::new();
    let entities = start_on(&broker).await;
    (broker, entities)
}

fn porch(entities: &Entities) -> DeviceEntities {
    entities
        .device(
            "porch",
            Device::new("porch-automations-porch")
                .name("Porch")
                .suggested_area("Porch"),
        )
        .unwrap()
}

fn retained_msg(topic: &str, payload: &str) -> Publish {
    Publish::text(topic, payload)
        .qos(QoS::AtLeastOnce)
        .retain(true)
}

/// The messages published to one topic, as text, oldest first.
fn on(published: &[Publish], topic: &str) -> Vec<String> {
    published
        .iter()
        .filter(|message| message.topic == topic)
        .map(|message| String::from_utf8(message.payload.clone()).unwrap())
        .collect()
}

fn json_of(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap()
}

// ---- The config ----

#[tokio::test(start_paused = true)]
async fn the_device_and_the_origin_are_in_the_config_once_and_every_component_has_its_platform() {
    let (broker, entities) = start().await;
    let porch = porch(&entities);
    porch
        .select("mode", ["auto", "on", "off"])
        .name("Mode")
        .declare()
        .await
        .unwrap();
    porch
        .sensor("light")
        .unit_of_measurement("lx")
        .declare()
        .await
        .unwrap();

    let published = broker.take_published();
    let configs = on(&published, PORCH);
    assert_eq!(configs.len(), 2, "one config per declaration: {configs:?}");
    for message in published.iter().filter(|message| message.topic == PORCH) {
        assert!(message.retain);
        assert_eq!(message.qos, QoS::AtLeastOnce);
    }
    assert_eq!(
        json_of(&configs[1]),
        json!({
            "device": {
                "identifiers": ["porch-automations-porch"],
                "name": "Porch",
                "suggested_area": "Porch",
            },
            "origin": {"name": "porch-automations", "sw_version": "1.2.0"},
            "components": {
                "mode": {
                    "platform": "select",
                    "name": "Mode",
                    "unique_id": "porch-automations_porch_mode",
                    "default_entity_id": "select.porch_mode",
                    "availability_topic": "porch-automations/status",
                    "state_topic": "porch-automations/porch/mode/state",
                    "command_topic": "porch-automations/porch/mode/set",
                    "options": ["auto", "on", "off"],
                },
                "light": {
                    "platform": "sensor",
                    "name": "Light",
                    "unique_id": "porch-automations_porch_light",
                    "default_entity_id": "sensor.porch_light",
                    "availability_topic": "porch-automations/status",
                    "state_topic": "porch-automations/porch/light/state",
                    "unit_of_measurement": "lx",
                },
            },
        })
    );
    assert_eq!(
        json_of(&configs[0])["components"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn components_of_two_devices_may_have_the_same_id() {
    let (broker, entities) = start().await;
    let porch = porch(&entities);
    let attic = entities
        .device("attic", Device::new("porch-automations-attic"))
        .unwrap();
    let a = porch.switch("fan").declare().await.unwrap();
    let b = attic.switch("fan").declare().await.unwrap();
    a.set(true).await.unwrap();
    b.set(false).await.unwrap();
    let attic_config = broker
        .retained_json("homeassistant/device/attic/config")
        .unwrap();
    assert_eq!(
        attic_config["components"]["fan"]["unique_id"],
        "porch-automations_attic_fan"
    );
    assert_eq!(
        broker
            .retained("porch-automations/porch/fan/state")
            .unwrap()
            .payload,
        b"ON"
    );
    assert_eq!(
        broker
            .retained("porch-automations/attic/fan/state")
            .unwrap()
            .payload,
        b"OFF"
    );
}

#[tokio::test(start_paused = true)]
async fn a_component_and_an_entity_of_its_own_may_have_the_same_id() {
    let (broker, entities) = start().await;
    entities.switch("fan").declare().await.unwrap();
    porch(&entities).switch("fan").declare().await.unwrap();
    assert!(broker.retained("homeassistant/switch/fan/config").is_some());
    assert!(broker.retained_json(PORCH).unwrap()["components"]["fan"].is_object());
}

#[tokio::test(start_paused = true)]
async fn every_setting_of_a_component_can_be_kept_from_an_earlier_installation() {
    let (broker, entities) = start().await;
    porch(&entities)
        .switch("fan")
        .unique_id("porch_fan_1")
        .entity_id("switch.porch_fan")
        .state_topic("porch/fan")
        .command_topic("porch/fan/set")
        .declare()
        .await
        .unwrap();
    let fan = &broker.retained_json(PORCH).unwrap()["components"]["fan"];
    assert_eq!(fan["unique_id"], "porch_fan_1");
    assert_eq!(fan["default_entity_id"], "switch.porch_fan");
    assert_eq!(fan["state_topic"], "porch/fan");
    assert_eq!(fan["command_topic"], "porch/fan/set");
}

#[tokio::test(start_paused = true)]
async fn commands_arrive_on_the_component_s_topic() {
    let (broker, entities) = start().await;
    let fan = porch(&entities).switch("fan").declare().await.unwrap();
    let commands = fan.commands();
    broker.publish(Publish::text("porch-automations/porch/fan/set", "ON"));
    assert!(within(commands.next()).await.unwrap().unwrap());
}

#[tokio::test(start_paused = true)]
async fn an_unchanged_config_is_not_published_again() {
    let (broker, entities) = start().await;
    let porch = porch(&entities);
    let fan = porch.switch("fan").declare().await.unwrap();
    drop(fan);
    broker.take_published();
    // As an automation that the supervisor restarts declares it again.
    let _fan = porch.switch("fan").declare().await.unwrap();
    within(broker.settle()).await;
    assert_eq!(on(&broker.take_published(), PORCH), [] as [String; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_raw_component_gets_its_platform_and_a_device_trigger_needs_no_unique_id() {
    let (broker, entities) = start().await;
    let porch = porch(&entities);
    porch
        .declare_raw(
            "device_automation",
            "button_press",
            json!({
                "automation_type": "trigger",
                "topic": "porch-automations/porch/button",
                "type": "button_short_press",
                "subtype": "button_1",
            }),
        )
        .await
        .unwrap();
    porch
        .declare_raw(
            "light",
            "lamp",
            json!({"unique_id": "porch_lamp", "command_topic": "porch-automations/porch/lamp/set"}),
        )
        .await
        .unwrap();
    let components = broker.retained_json(PORCH).unwrap()["components"].clone();
    assert_eq!(components["button_press"]["platform"], "device_automation");
    assert_eq!(
        components["lamp"],
        json!({"platform": "light", "unique_id": "porch_lamp", "command_topic": "porch-automations/porch/lamp/set"})
    );
}

// ---- Removing ----

#[tokio::test(start_paused = true)]
async fn removing_a_component_publishes_its_platform_alone_and_then_the_config_without_it() {
    let (broker, entities) = start().await;
    let porch = porch(&entities);
    let mode = porch
        .select("mode", ["auto", "off"])
        .declare()
        .await
        .unwrap();
    let light = porch.sensor("light").attributes().declare().await.unwrap();
    light.set(120.0).await.unwrap();
    light
        .set_attributes(&json!({"lamp": "east"}))
        .await
        .unwrap();
    broker.take_published();

    light.remove().await.unwrap();

    let published = broker.take_published();
    let configs = on(&published, PORCH);
    assert_eq!(configs.len(), 2, "{configs:?}");
    assert_eq!(
        json_of(&configs[0])["components"]["light"],
        json!({"platform": "sensor"})
    );
    assert!(json_of(&configs[0])["components"]["mode"]["options"].is_array());
    assert_eq!(
        json_of(&configs[1])["components"],
        json!({"mode": json_of(&configs[0])["components"]["mode"]})
    );
    assert_eq!(on(&published, "porch-automations/porch/light/state"), [""]);
    assert_eq!(
        on(&published, "porch-automations/porch/light/attributes"),
        [""]
    );
    assert!(
        broker
            .retained("porch-automations/porch/light/state")
            .is_none()
    );
    assert_eq!(
        light.set(1.0).await,
        Err(PublishError::Invalid("the entity was removed"))
    );
    // The other one goes on.
    mode.set("off").await.unwrap();
    // Removing twice does nothing.
    light.remove().await.unwrap();
    within(broker.settle()).await;
    assert_eq!(on(&broker.take_published(), PORCH), [] as [String; 0]);
}

#[tokio::test(start_paused = true)]
async fn removing_the_last_component_removes_the_device() {
    let (broker, entities) = start().await;
    let fan = porch(&entities).switch("fan").declare().await.unwrap();
    broker.take_published();
    fan.remove().await.unwrap();
    assert_eq!(on(&broker.take_published(), PORCH), [""]);
    assert!(broker.retained(PORCH).is_none());
}

#[tokio::test(start_paused = true)]
async fn removing_the_device_removes_every_component_and_a_declaration_brings_it_back() {
    let (broker, entities) = start().await;
    let porch = porch(&entities);
    let fan = porch.switch("fan").declare().await.unwrap();
    let mode = porch.select("mode", ["a", "b"]).declare().await.unwrap();
    fan.set(true).await.unwrap();
    mode.set("a").await.unwrap();
    broker.take_published();

    porch.remove().await.unwrap();

    let published = broker.take_published();
    assert_eq!(on(&published, PORCH), [""]);
    assert!(
        broker
            .retained("porch-automations/porch/fan/state")
            .is_none()
    );
    assert!(
        broker
            .retained("porch-automations/porch/mode/state")
            .is_none()
    );
    assert_eq!(
        fan.set(false).await,
        Err(PublishError::Invalid("the entity was removed"))
    );

    drop(fan);
    porch.switch("fan").declare().await.unwrap();
    let components = broker.retained_json(PORCH).unwrap()["components"].clone();
    assert_eq!(
        components.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["fan"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_device_left_by_an_earlier_run_can_be_removed() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(PORCH, r#"{"device":{"identifiers":["x"]}}"#));
    let entities = start_on(&broker).await;
    porch(&entities).remove().await.unwrap();
    assert!(broker.retained(PORCH).is_none());
}

// ---- Moving entities into a device ----

#[tokio::test(start_paused = true)]
async fn an_entity_announced_alone_before_gets_the_device_and_then_moves_into_it() {
    let broker = FakeBroker::new();
    // What an earlier version of the program left: the switch on its own topic.
    broker.publish(retained_msg(
        "homeassistant/switch/fan/config",
        r#"{"name":"Fan","unique_id":"porch_fan_1","command_topic":"porch/fan/set"}"#,
    ));
    let entities = start_on(&broker).await;

    porch(&entities)
        .switch("fan")
        .unique_id("porch_fan_1")
        .declare()
        .await
        .unwrap();

    let published = broker.take_published();
    let order: Vec<(&str, String)> = published
        .iter()
        .filter(|message| message.topic.ends_with("/config"))
        .map(|message| {
            (
                message.topic.as_str(),
                String::from_utf8(message.payload.clone()).unwrap(),
            )
        })
        .collect();
    assert_eq!(order.len(), 4, "{order:?}");
    assert_eq!(order[0].0, "homeassistant/switch/fan/config");
    let old_with_device = json_of(&order[0].1);
    assert_eq!(old_with_device["unique_id"], "porch_fan_1");
    assert_eq!(old_with_device["command_topic"], "porch/fan/set");
    assert_eq!(
        old_with_device["device"],
        json_of(&order[2].1)["device"],
        "the old config gets the device's mapping"
    );
    assert_eq!(
        order[1],
        (
            "homeassistant/switch/fan/config",
            r#"{"migrate_discovery":true}"#.to_owned()
        )
    );
    assert_eq!(order[2].0, PORCH);
    assert_eq!(
        json_of(&order[2].1)["components"]["fan"]["unique_id"],
        "porch_fan_1"
    );
    assert_eq!(order[3], ("homeassistant/switch/fan/config", String::new()));
    assert!(broker.retained("homeassistant/switch/fan/config").is_none());
    for message in &published {
        assert!(message.retain && message.qos == QoS::AtLeastOnce);
    }
}

#[tokio::test(start_paused = true)]
async fn an_entity_from_before_with_a_node_id_moves_too() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "homeassistant/switch/porch/fan/config",
        r#"{"uniq_id":"porch_fan_1"}"#,
    ));
    let entities = start_on(&broker).await;
    porch(&entities)
        .switch("fan")
        .node_id("porch")
        .unique_id("porch_fan_1")
        .declare()
        .await
        .unwrap();
    let configs = on(
        &broker.take_published(),
        "homeassistant/switch/porch/fan/config",
    );
    assert_eq!(configs.len(), 3, "{configs:?}");
    assert_eq!(json_of(&configs[0])["uniq_id"], "porch_fan_1");
    assert!(json_of(&configs[0])["device"].is_object());
    assert_eq!(configs[1..], [r#"{"migrate_discovery":true}"#, ""]);
}

#[tokio::test(start_paused = true)]
async fn an_entity_from_before_that_had_a_device_moves_at_once() {
    let broker = FakeBroker::new();
    for device in [
        r#""device":{"identifiers":["old"]}"#,
        r#""dev":{"ids":["old"]}"#,
    ] {
        broker.publish(retained_msg(
            "homeassistant/switch/fan/config",
            &format!(r#"{{"unique_id":"porch_fan_1",{device}}}"#),
        ));
        let entities = start_on(&broker).await;
        let fan = porch(&entities)
            .switch("fan")
            .unique_id("porch_fan_1")
            .declare()
            .await
            .unwrap();
        let configs = on(&broker.take_published(), "homeassistant/switch/fan/config");
        assert_eq!(configs, [r#"{"migrate_discovery":true}"#, ""], "{device}");
        fan.remove().await.unwrap();
        broker.take_published();
    }
}

#[tokio::test(start_paused = true)]
async fn another_entity_on_the_old_topic_is_left_alone() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "homeassistant/switch/fan/config",
        r#"{"unique_id":"somebody_else"}"#,
    ));
    let entities = start_on(&broker).await;
    porch(&entities).switch("fan").declare().await.unwrap();
    let published = broker.take_published();
    assert_eq!(
        on(&published, "homeassistant/switch/fan/config"),
        [] as [String; 0]
    );
    assert!(broker.retained("homeassistant/switch/fan/config").is_some());
}

#[tokio::test(start_paused = true)]
async fn a_dry_run_device_only_logs_the_move() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "homeassistant/switch/fan/config",
        r#"{"unique_id":"porch_fan_1"}"#,
    ));
    let entities = start_on(&broker).await;
    let porch = porch(&entities.with_dry_run(true));
    assert!(porch.is_dry_run());
    let fan = porch
        .switch("fan")
        .unique_id("porch_fan_1")
        .declare()
        .await
        .unwrap();
    fan.set(true).await.unwrap();
    fan.remove().await.unwrap();
    porch.remove().await.unwrap();
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
    assert!(broker.retained("homeassistant/switch/fan/config").is_some());
}

// ---- Order, reconnects, Home Assistant restarting ----

#[tokio::test(start_paused = true)]
async fn components_declared_at_the_same_time_all_end_up_in_the_config() {
    let broker = FakeBroker::new();
    // Two of them move into the device, which takes messages of their own in between.
    for (topic, id) in [
        ("homeassistant/switch/a/config", "porch-automations_porch_a"),
        ("homeassistant/sensor/c/config", "porch-automations_porch_c"),
    ] {
        broker.publish(retained_msg(topic, &json!({ "unique_id": id }).to_string()));
    }
    let entities = start_on(&broker).await;
    let porch = porch(&entities);
    let (a, b, c, d) = tokio::join!(
        porch.switch("a").declare(),
        porch.switch("b").declare(),
        porch.sensor("c").declare(),
        porch.binary_sensor("d").declare(),
    );
    let (_a, _b, _c, _d) = (a.unwrap(), b.unwrap(), c.unwrap(), d.unwrap());
    let components = broker.retained_json(PORCH).unwrap()["components"].clone();
    assert_eq!(
        components.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["a", "b", "c", "d"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_reconnect_and_a_restart_of_home_assistant_publish_the_device_once_and_the_states() {
    let (broker, entities) = start().await;
    let porch = porch(&entities);
    let fan = porch.switch("fan").declare().await.unwrap();
    let light = porch.sensor("light").declare().await.unwrap();
    fan.set(true).await.unwrap();
    light.set(3.0).await.unwrap();
    let config = broker.retained(PORCH).unwrap().payload;
    broker.take_published();

    broker.forget_retained();
    broker.drop_connection();
    within(broker.wait_until_connected()).await;
    within(broker.wait_until_subscribed("porch-automations/porch/fan/set")).await;
    within(broker.settle()).await;
    let published = broker.take_published();
    assert_eq!(on(&published, PORCH).len(), 1);
    assert_eq!(broker.retained(PORCH).unwrap().payload, config);
    assert_eq!(on(&published, "porch-automations/porch/fan/state"), ["ON"]);
    assert_eq!(on(&published, "porch-automations/porch/light/state"), ["3"]);
    // Nothing is published under the names the program keeps its components by.
    assert!(published.iter().all(|message| !message.topic.contains(' ')));

    broker.home_assistant_restarts();
    within(broker.settle()).await;
    let published = broker.take_published();
    assert_eq!(on(&published, PORCH).len(), 1);
    assert_eq!(on(&published, "porch-automations/porch/fan/state"), ["ON"]);
}

// ---- Mistakes ----

#[tokio::test(start_paused = true)]
async fn the_same_component_twice_is_refused_while_its_handle_is_used() {
    let (_broker, entities) = start().await;
    let porch = porch(&entities);
    let _fan = porch.switch("fan").declare().await.unwrap();
    let error = porch.switch("fan").declare().await.unwrap_err();
    assert!(
        matches!(error, DeclareError::AlreadyDeclared { .. }),
        "{error}"
    );
}

#[tokio::test(start_paused = true)]
async fn another_platform_with_the_id_of_a_component_is_refused_until_it_is_removed() {
    let (broker, entities) = start().await;
    let porch = porch(&entities);
    let fan = porch.switch("fan").declare().await.unwrap();
    drop(fan);
    let error = porch.sensor("fan").declare().await.unwrap_err();
    assert!(matches!(error, DeclareError::Invalid(_)), "{error}");
    assert_eq!(
        broker.retained_json(PORCH).unwrap()["components"]["fan"]["platform"],
        "switch"
    );
    let fan = porch.switch("fan").declare().await.unwrap();
    fan.remove().await.unwrap();
    drop(fan);
    porch.sensor("fan").declare().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn nonsense_is_refused_before_anything_is_published() {
    let (broker, entities) = start().await;
    let invalid = |result: Result<DeviceEntities, DeclareError>| {
        assert!(matches!(result, Err(DeclareError::Invalid(_))));
    };
    invalid(entities.device("the porch", Device::new("x")));
    invalid(entities.device("", Device::new("x")));
    invalid(entities.device(
        "porch",
        Device::new("x").child_device(ChildDevice::new("y")),
    ));
    invalid(entities.device("porch", Device::new("x").configuration_url("ftp://x")));

    let porch = porch(&entities);
    let refused = [
        porch
            .switch("fan")
            .device(Device::new("other"))
            .declare()
            .await
            .unwrap_err(),
        porch
            .declare_raw("light", "lamp", json!({"command_topic": "a/b"}))
            .await
            .unwrap_err(),
        porch
            .declare_raw(
                "light",
                "lamp",
                json!({"unique_id": "x", "device": {"identifiers": ["y"]}}),
            )
            .await
            .unwrap_err(),
        porch
            .declare_raw("light", "lamp", json!({"unique_id": "x", "p": "switch"}))
            .await
            .unwrap_err(),
        porch
            .switch("fan")
            .config("origin", json!({"name": "x"}))
            .declare()
            .await
            .unwrap_err(),
    ];
    for error in refused {
        assert!(matches!(error, DeclareError::Invalid(_)), "{error}");
    }
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
}

// ---- Ids and topics of entities that moved onto a device ----

#[tokio::test(start_paused = true)]
async fn the_default_ids_of_a_component_have_the_device_in_them_and_a_flat_device_leaves_it_out() {
    let (broker, entities) = start().await;
    let scoped = porch(&entities).switch("fan").declare().await.unwrap();
    assert_eq!(scoped.unique_id(), "porch-automations_porch_fan");
    let flat = entities
        .device_flat("hall", Device::new("porch-automations-hall"))
        .unwrap()
        .switch("lamp")
        .declare()
        .await
        .unwrap();
    assert_eq!(flat.unique_id(), "porch-automations_lamp");
    flat.set(true).await.unwrap();
    assert!(broker.retained("porch-automations/lamp/state").is_some());
    let config = broker.discovered("switch", "lamp").unwrap();
    assert_eq!(config["default_entity_id"], "switch.lamp");
    assert_eq!(config["state_topic"], "porch-automations/lamp/state");
    assert_eq!(config["command_topic"], "porch-automations/lamp/set");
    assert_eq!(
        config["device"]["identifiers"],
        json!(["porch-automations-hall"])
    );
    let config = broker.discovered("switch", "fan").unwrap();
    assert_eq!(config["state_topic"], "porch-automations/porch/fan/state");
}

#[tokio::test(start_paused = true)]
async fn an_entity_that_moves_onto_a_flat_device_keeps_its_ids_and_topics() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "homeassistant/switch/fan/config",
        r#"{"name":"Fan","unique_id":"porch-automations_fan","state_topic":"porch-automations/fan/state","command_topic":"porch-automations/fan/set"}"#,
    ));
    let entities = start_on(&broker).await;

    let fan = entities
        .device_flat("porch", Device::new("porch-automations-porch"))
        .unwrap()
        .switch("fan")
        .declare()
        .await
        .unwrap();
    assert_eq!(fan.unique_id(), "porch-automations_fan");

    let configs = on(&broker.take_published(), "homeassistant/switch/fan/config");
    assert_eq!(configs.len(), 3, "{configs:?}");
    assert!(json_of(&configs[0])["device"].is_object());
    assert_eq!(configs[1..], [r#"{"migrate_discovery":true}"#, ""]);
    assert!(broker.retained("homeassistant/switch/fan/config").is_none());
    let config = broker.discovered("switch", "fan").unwrap();
    assert_eq!(config["unique_id"], "porch-automations_fan");
    assert_eq!(config["state_topic"], "porch-automations/fan/state");
    assert_eq!(config["command_topic"], "porch-automations/fan/set");
    assert!(config.get("platform").is_none());
    assert!(config["origin"].is_object());
}

#[tokio::test(start_paused = true)]
async fn without_a_flat_device_the_same_entity_is_not_found_on_its_old_topic() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "homeassistant/switch/fan/config",
        r#"{"unique_id":"porch-automations_fan"}"#,
    ));
    let entities = start_on(&broker).await;
    porch(&entities).switch("fan").declare().await.unwrap();
    assert!(
        broker.retained("homeassistant/switch/fan/config").is_some(),
        "another unique id: left alone"
    );
}

#[tokio::test(start_paused = true)]
async fn discovered_reads_both_kinds_of_discovery_the_same_way() {
    let (broker, entities) = start().await;
    entities
        .sensor("alone")
        .device(Device::new("d1"))
        .declare()
        .await
        .unwrap();
    porch(&entities).sensor("together").declare().await.unwrap();
    let alone = broker.discovered("sensor", "alone").unwrap();
    let together = broker.discovered("sensor", "together").unwrap();
    for config in [&alone, &together] {
        assert!(config["device"].is_object());
        assert!(config["origin"].is_object());
        assert!(config.get("platform").is_none());
        assert!(config["unique_id"].is_string());
    }
    assert!(broker.discovered("switch", "together").is_none());
    assert!(broker.discovered("sensor", "nothing").is_none());
}

#[tokio::test(start_paused = true)]
async fn two_flat_devices_cannot_both_have_the_same_component() {
    let (_broker, entities) = start().await;
    let hall = entities.device_flat("hall", Device::new("hall")).unwrap();
    let first = hall.select("mode", ["a"]).declare().await.unwrap();
    let porch = entities.device_flat("porch", Device::new("porch")).unwrap();
    let second = porch.select("mode", ["a"]).declare().await;
    assert!(
        matches!(second, Err(DeclareError::Invalid(_))),
        "{second:?}"
    );
    // The same unique id on another platform is another entity for Home Assistant.
    porch.switch("mode").declare().await.unwrap();
    drop(first);
    let attic = entities.device_flat("attic", Device::new("attic")).unwrap();
    attic.select("mode", ["a"]).declare().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_flat_component_and_a_standalone_entity_cannot_share_a_unique_id() {
    let (broker, entities) = start().await;
    let alone = entities.select("mode", ["a"]).declare().await.unwrap();
    let flat = entities.device_flat("porch", Device::new("porch")).unwrap();
    let refused = flat.select("mode", ["a"]).declare().await;
    assert!(
        matches!(refused, Err(DeclareError::Invalid(_))),
        "{refused:?}"
    );
    assert!(
        broker
            .retained("homeassistant/device/porch/config")
            .is_none(),
        "nothing was published for the refused one"
    );
    assert!(
        broker
            .retained("homeassistant/select/mode/config")
            .is_some()
    );
    drop(alone);
    flat.select("mode", ["a"]).declare().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_move_that_did_not_finish_is_finished_by_the_next_declare() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "homeassistant/switch/fan/config",
        r#"{"name":"Fan","unique_id":"porch-automations_fan"}"#,
    ));
    let entities = start_on(&broker).await;
    let flat = entities
        .device_flat("porch", Device::new("porch-automations-porch"))
        .unwrap();
    broker.withhold_acknowledgements("homeassistant/switch/fan/config", true);
    // The connection ends while the move is on its way, and the broker takes no new one.
    let declaring = tokio::spawn({
        let flat = flat.clone();
        async move { flat.switch("fan").declare().await.map(|_| ()) }
    });
    within(broker.settle()).await;
    broker.refuse_connections(true);
    broker.drop_connection();
    within(broker.settle()).await;
    let result = within(async { declaring.await.unwrap() }).await;
    assert!(result.is_err(), "the move did not finish: {result:?}");
    broker.refuse_connections(false);
    broker.withhold_acknowledgements("homeassistant/switch/fan/config", false);
    within(entities.wait_connected()).await.unwrap();
    within(broker.settle()).await;
    broker.take_published();

    flat.switch("fan").declare().await.unwrap();
    let published = broker.take_published();
    assert_eq!(
        on(&published, "homeassistant/switch/fan/config")
            .last()
            .map(String::as_str),
        Some(""),
        "the old topic is cleared at the end"
    );
    assert!(
        !on(&published, PORCH).is_empty(),
        "the device config is published"
    );
    assert!(broker.retained("homeassistant/switch/fan/config").is_none());
    assert!(broker.discovered("switch", "fan").is_some());
}

#[tokio::test(start_paused = true)]
async fn a_declare_dropped_during_a_move_publishes_the_device_on_the_next_try() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg(
        "homeassistant/switch/fan/config",
        r#"{"unique_id":"porch-automations_fan"}"#,
    ));
    let entities = start_on(&broker).await;
    let flat = entities
        .device_flat("porch", Device::new("porch-automations-porch"))
        .unwrap();
    broker.withhold_acknowledgements("homeassistant/switch/fan/config", true);
    let declaring = tokio::spawn({
        let flat = flat.clone();
        async move { flat.switch("fan").declare().await.map(|_| ()) }
    });
    within(broker.settle()).await;
    declaring.abort();
    let _ = declaring.await;
    broker.withhold_acknowledgements("homeassistant/switch/fan/config", false);
    within(broker.settle()).await;
    broker.take_published();
    within(flat.switch("fan").declare()).await.unwrap();
    let published = broker.take_published();
    assert!(
        !on(&published, PORCH).is_empty(),
        "the device config goes out: {published:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn discovered_finds_configs_under_a_prefix_of_several_levels() {
    let broker = FakeBroker::new();
    let entities = Entities::builder("porch-automations")
        .discovery_prefix("ha/test")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    within(entities.wait_connected()).await.unwrap();
    entities
        .sensor("alone")
        .node_id("node")
        .declare()
        .await
        .unwrap();
    entities
        .device("porch", Device::new("porch-automations-porch"))
        .unwrap()
        .sensor("together")
        .declare()
        .await
        .unwrap();
    assert!(
        broker
            .retained("ha/test/sensor/node/alone/config")
            .is_some()
    );
    assert!(broker.discovered("sensor", "alone").is_some());
    assert!(broker.discovered("sensor", "together").is_some());
    assert!(broker.discovered("sensor", "other").is_none());
}

#[tokio::test(start_paused = true)]
async fn discovered_at_finds_the_entity_of_its_own_key_when_several_share_platform_and_id() {
    let (broker, entities) = start().await;
    let in_porch = porch(&entities).sensor("level").declare().await.unwrap();
    let hall = entities.device("hall", Device::new("hall-device")).unwrap();
    let in_hall = hall.sensor("level").declare().await.unwrap();
    let alone = entities.sensor("level").declare().await.unwrap();

    let identifier =
        |key: &str| broker.discovered_at(key).unwrap()["device"]["identifiers"].clone();
    assert_ne!(
        identifier(in_porch.discovery_topic()),
        identifier(in_hall.discovery_topic())
    );
    assert!(
        broker
            .discovered_at(alone.discovery_topic())
            .unwrap()
            .get("device")
            .is_none()
    );
    assert!(
        broker
            .discovered_at("homeassistant/device/porch/config nothing")
            .is_none()
    );
    assert!(
        broker
            .discovered_at("homeassistant/sensor/nothing/config")
            .is_none()
    );

    let panic = std::panic::catch_unwind(|| broker.discovered("sensor", "level")).unwrap_err();
    let text = panic.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        text.contains("several discovery configs match sensor `level`"),
        "{text}"
    );
    assert!(text.contains("discovered_at"), "{text}");
}
