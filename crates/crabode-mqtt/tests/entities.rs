//! Entities that the program owns, against `FakeBroker`, on Tokio's paused clock.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::num::NonZeroUsize;
use std::time::Duration;

use crabode_mqtt::entities::{
    AvailabilityMode, AvailabilitySource, AvailabilityTopic, ChildDevice, ClimateCommand,
    DeclareError, Device, Entities, EntitiesOwner, EntityCategory, HvacAction, HvacMode,
    NumberMode, Origin, StateClass, TextMode,
};
use crabode_mqtt::testing::FakeBroker;
use crabode_mqtt::{Client, Lagged, Options, Publish, PublishError, QoS};
use serde_json::json;

/// Fails a test that waits for something that never happens (in virtual time).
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

fn retained_msg(topic: &str, payload: &str) -> Publish {
    Publish::text(topic, payload)
        .qos(QoS::AtLeastOnce)
        .retain(true)
}

fn config_text(broker: &FakeBroker, topic: &str) -> String {
    String::from_utf8(broker.retained(topic).expect("a retained config").payload).unwrap()
}

fn topics(published: &[Publish]) -> Vec<&str> {
    published.iter().map(|p| p.topic.as_str()).collect()
}

fn device() -> Device {
    Device::new("porch-automations")
        .name("Porch automations")
        .manufacturer("Example")
        .model("Controller")
        .sw_version("1.2.0")
        .suggested_area("Porch")
        .via_device("hub")
}

// ---- Discovery configs, byte for byte ----

#[tokio::test(start_paused = true)]
async fn the_config_of_a_sensor() {
    let (broker, entities) = start().await;
    entities
        .sensor("attic_temp")
        .name("Attic temperature")
        .device_class("temperature")
        .unit_of_measurement("°C")
        .state_class(StateClass::Measurement)
        .icon("mdi:thermometer")
        .entity_category(EntityCategory::Diagnostic)
        .device(device())
        .attributes()
        .expire_after(600)
        .declare()
        .await
        .unwrap();
    let published = broker.published();
    let config = &published[0];
    assert_eq!(config.topic, "homeassistant/sensor/attic_temp/config");
    assert!(config.retain && config.qos == QoS::AtLeastOnce);
    assert_eq!(
        config_text(&broker, "homeassistant/sensor/attic_temp/config"),
        concat!(
            r#"{"availability_topic":"porch-automations/status","#,
            r#""default_entity_id":"sensor.attic_temp","#,
            r#""device":{"identifiers":["porch-automations"],"manufacturer":"Example","model":"Controller","#,
            r#""name":"Porch automations","suggested_area":"Porch","sw_version":"1.2.0","via_device":"hub"},"#,
            r#""device_class":"temperature","entity_category":"diagnostic","expire_after":600,"#,
            r#""icon":"mdi:thermometer","json_attributes_topic":"porch-automations/attic_temp/attributes","#,
            r#""name":"Attic temperature","origin":{"name":"porch-automations"},"#,
            r#""state_class":"measurement","state_topic":"porch-automations/attic_temp/state","#,
            r#""unique_id":"porch-automations_attic_temp","unit_of_measurement":"°C"}"#,
        )
    );
}

#[tokio::test(start_paused = true)]
async fn the_config_of_a_sensor_with_the_defaults() {
    let (broker, entities) = start().await;
    entities.sensor("uptime").declare().await.unwrap();
    assert_eq!(
        config_text(&broker, "homeassistant/sensor/uptime/config"),
        concat!(
            r#"{"availability_topic":"porch-automations/status","default_entity_id":"sensor.uptime","#,
            r#""name":"Uptime","origin":{"name":"porch-automations"},"#,
            r#""state_topic":"porch-automations/uptime/state","unique_id":"porch-automations_uptime"}"#,
        )
    );
}

#[tokio::test(start_paused = true)]
async fn the_config_of_a_binary_sensor_and_a_switch() {
    let (broker, entities) = start().await;
    entities
        .binary_sensor("porch_occupied")
        .device_class("occupancy")
        .unnamed()
        .declare()
        .await
        .unwrap();
    entities
        .switch("porch_lamp")
        .payloads("on", "off")
        .device_class("outlet")
        .enabled_by_default(false)
        .declare()
        .await
        .unwrap();
    assert_eq!(
        config_text(&broker, "homeassistant/binary_sensor/porch_occupied/config"),
        concat!(
            r#"{"availability_topic":"porch-automations/status","#,
            r#""default_entity_id":"binary_sensor.porch_occupied","device_class":"occupancy","name":null,"#,
            r#""origin":{"name":"porch-automations"},"state_topic":"porch-automations/porch_occupied/state","#,
            r#""unique_id":"porch-automations_porch_occupied"}"#,
        )
    );
    assert_eq!(
        config_text(&broker, "homeassistant/switch/porch_lamp/config"),
        concat!(
            r#"{"availability_topic":"porch-automations/status","command_topic":"porch-automations/porch_lamp/set","#,
            r#""default_entity_id":"switch.porch_lamp","device_class":"outlet","enabled_by_default":false,"#,
            r#""name":"Porch lamp","origin":{"name":"porch-automations"},"payload_off":"off","payload_on":"on","#,
            r#""state_topic":"porch-automations/porch_lamp/state","unique_id":"porch-automations_porch_lamp"}"#,
        )
    );
}

#[tokio::test(start_paused = true)]
async fn the_config_of_a_select_a_number_a_button_and_a_text() {
    let (broker, entities) = start().await;
    entities
        .select("porch_mode", ["auto", "on", "off"])
        .name("Porch mode")
        .declare()
        .await
        .unwrap();
    entities
        .number("porch_delay")
        .min(0.0)
        .max(30.5)
        .step(0.5)
        .unit_of_measurement("min")
        .mode(NumberMode::Slider)
        .declare()
        .await
        .unwrap();
    entities
        .button("porch_reset")
        .device_class("restart")
        .declare()
        .await
        .unwrap();
    entities
        .text("porch_note")
        .min(1)
        .max(40)
        .mode(TextMode::Password)
        .pattern("^[a-z]+$")
        .declare()
        .await
        .unwrap();
    assert_eq!(
        config_text(&broker, "homeassistant/select/porch_mode/config"),
        concat!(
            r#"{"availability_topic":"porch-automations/status","command_topic":"porch-automations/porch_mode/set","#,
            r#""default_entity_id":"select.porch_mode","name":"Porch mode","options":["auto","on","off"],"#,
            r#""origin":{"name":"porch-automations"},"state_topic":"porch-automations/porch_mode/state","#,
            r#""unique_id":"porch-automations_porch_mode"}"#,
        )
    );
    assert_eq!(
        config_text(&broker, "homeassistant/number/porch_delay/config"),
        concat!(
            r#"{"availability_topic":"porch-automations/status","command_topic":"porch-automations/porch_delay/set","#,
            r#""default_entity_id":"number.porch_delay","max":30.5,"min":0.0,"mode":"slider","name":"Porch delay","#,
            r#""origin":{"name":"porch-automations"},"state_topic":"porch-automations/porch_delay/state","step":0.5,"#,
            r#""unique_id":"porch-automations_porch_delay","unit_of_measurement":"min"}"#,
        )
    );
    assert_eq!(
        config_text(&broker, "homeassistant/button/porch_reset/config"),
        concat!(
            r#"{"availability_topic":"porch-automations/status","command_topic":"porch-automations/porch_reset/press","#,
            r#""default_entity_id":"button.porch_reset","device_class":"restart","name":"Porch reset","#,
            r#""origin":{"name":"porch-automations"},"unique_id":"porch-automations_porch_reset"}"#,
        )
    );
    assert_eq!(
        config_text(&broker, "homeassistant/text/porch_note/config"),
        concat!(
            r#"{"availability_topic":"porch-automations/status","command_topic":"porch-automations/porch_note/set","#,
            r#""default_entity_id":"text.porch_note","max":40,"min":1,"mode":"password","name":"Porch note","#,
            r#""origin":{"name":"porch-automations"},"pattern":"^[a-z]+$","#,
            r#""state_topic":"porch-automations/porch_note/state","unique_id":"porch-automations_porch_note"}"#,
        )
    );
}

#[tokio::test(start_paused = true)]
async fn the_config_of_a_thermostat() {
    let (broker, entities) = start().await;
    entities
        .climate("living_room")
        .modes([HvacMode::Off, HvacMode::Heat, HvacMode::Auto])
        .preset_modes(["eco", "away"])
        .min_temp(5.0)
        .max_temp(30.0)
        .temp_step(0.5)
        .precision(0.1)
        .temperature_unit("C")
        .declare()
        .await
        .unwrap();
    assert_eq!(
        config_text(&broker, "homeassistant/climate/living_room/config"),
        concat!(
            r#"{"action_topic":"porch-automations/living_room/action","availability_topic":"porch-automations/status","#,
            r#""current_temperature_topic":"porch-automations/living_room/current_temperature","#,
            r#""default_entity_id":"climate.living_room","max_temp":30.0,"min_temp":5.0,"#,
            r#""mode_command_topic":"porch-automations/living_room/mode/set","#,
            r#""mode_state_topic":"porch-automations/living_room/mode","modes":["off","heat","auto"],"#,
            r#""name":"Living room","origin":{"name":"porch-automations"},"precision":0.1,"#,
            r#""preset_mode_command_topic":"porch-automations/living_room/preset/set","#,
            r#""preset_mode_state_topic":"porch-automations/living_room/preset","preset_modes":["eco","away"],"#,
            r#""temp_step":0.5,"temperature_command_topic":"porch-automations/living_room/target_temperature/set","#,
            r#""temperature_state_topic":"porch-automations/living_room/target_temperature","temperature_unit":"C","#,
            r#""unique_id":"porch-automations_living_room"}"#,
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_thermostat_without_presets_has_no_preset_topics() {
    let (broker, entities) = start().await;
    entities.climate("hall").declare().await.unwrap();
    let config = broker
        .retained_json("homeassistant/climate/hall/config")
        .unwrap();
    assert!(config.get("preset_modes").is_none());
    assert!(config.get("preset_mode_state_topic").is_none());
    assert_eq!(config["modes"], json!(["off", "heat"]));
}

// ---- Availability ----

#[tokio::test(start_paused = true)]
async fn online_is_published_first_and_the_will_says_offline() {
    let broker = FakeBroker::new();
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    within(entities.wait_connected()).await.unwrap();
    within(broker.settle()).await;
    let online = broker.next_published().await;
    assert_eq!(online.topic, "porch-automations/status");
    assert_eq!(online.payload, b"online");
    assert!(online.retain && online.qos == QoS::AtLeastOnce);
    let connects = broker.connects();
    let will = connects[0].will.as_ref().expect("a will");
    assert_eq!(
        (
            will.topic.as_str(),
            will.payload.as_slice(),
            will.retain,
            will.qos
        ),
        (
            "porch-automations/status",
            &b"offline"[..],
            true,
            QoS::AtLeastOnce
        )
    );
    assert_eq!(entities.availability_topic(), "porch-automations/status");
}

#[tokio::test(start_paused = true)]
async fn the_options_helper_and_attach_make_the_same_will() {
    let broker = FakeBroker::new();
    let builder = Entities::builder("porch-automations");
    let client = Client::start(
        broker.connector(),
        builder.options(Options::new("porch-automations")),
    )
    .unwrap();
    let entities = builder.attach(client);
    within(entities.wait_connected()).await.unwrap();
    let connects = broker.connects();
    assert_eq!(connects[0].will.as_ref().unwrap().payload, b"offline");
}

#[tokio::test(start_paused = true)]
async fn shutdown_says_offline_and_disconnects_cleanly() {
    let (broker, entities) = start().await;
    within(entities.shutdown()).await.unwrap();
    assert_eq!(
        broker.retained("porch-automations/status").unwrap().payload,
        b"offline"
    );
    assert_eq!(broker.delivered_wills(), [] as [Publish; 0]);
    assert_eq!(broker.clean_disconnects(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_crash_leaves_the_will() {
    let (broker, entities) = start().await;
    drop(entities);
    within(broker.settle()).await;
    assert_eq!(broker.delivered_wills().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn another_base_topic_availability_topic_and_payloads() {
    let broker = FakeBroker::new();
    let entities = Entities::builder("garage/auto/")
        .discovery_prefix("ha")
        .availability_topic("garage/auto/lwt")
        .availability_payloads("up", "down")
        .start(broker.connector(), Options::new("garage"))
        .unwrap();
    within(entities.wait_connected()).await.unwrap();
    entities.sensor("door").declare().await.unwrap();
    assert_eq!(broker.retained("garage/auto/lwt").unwrap().payload, b"up");
    assert_eq!(broker.connects()[0].will.as_ref().unwrap().payload, b"down");
    assert_eq!(
        config_text(&broker, "ha/sensor/door/config"),
        concat!(
            r#"{"availability_topic":"garage/auto/lwt","default_entity_id":"sensor.door","name":"Door","#,
            r#""origin":{"name":"garage/auto"},"payload_available":"up","payload_not_available":"down","#,
            r#""state_topic":"garage/auto/door/state","unique_id":"garage_auto_door"}"#,
        )
    );
}

// ---- State ----

#[tokio::test(start_paused = true)]
async fn state_is_retained_qos_1_and_not_repeated() {
    let (broker, entities) = start().await;
    let sensor = entities.sensor("uptime").declare().await.unwrap();
    broker.take_published();

    sensor.set(5).await.unwrap();
    sensor.set(5).await.unwrap();
    sensor.set("5").await.unwrap();
    sensor.set(6.5).await.unwrap();
    let published = broker.take_published();
    assert_eq!(published.len(), 2, "{published:?}");
    assert_eq!(
        published[0],
        retained_msg("porch-automations/uptime/state", "5")
    );
    assert_eq!(published[1].payload, b"6.5");

    // Forcing sends it again.
    sensor.set_forced(6.5).await.unwrap();
    assert_eq!(broker.take_published().len(), 1);
    // After a change back, it is sent.
    sensor.set(5).await.unwrap();
    assert_eq!(broker.take_published().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn nan_and_infinity_are_refused() {
    let (broker, entities) = start().await;
    let sensor = entities.sensor("uptime").declare().await.unwrap();
    let number = entities.number("delay").declare().await.unwrap();
    broker.take_published();
    assert!(matches!(
        sensor.set(f64::NAN).await,
        Err(PublishError::Invalid(_))
    ));
    assert!(matches!(
        sensor.set(f64::INFINITY).await,
        Err(PublishError::Invalid(_))
    ));
    assert!(matches!(
        number.set(f64::NEG_INFINITY).await,
        Err(PublishError::Invalid(_))
    ));
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
}

#[tokio::test(start_paused = true)]
async fn the_states_of_every_kind() {
    let (broker, entities) = start().await;
    let binary = entities.binary_sensor("occupied").declare().await.unwrap();
    let switch = entities.switch("lamp").declare().await.unwrap();
    let select = entities.select("mode", ["a", "b"]).declare().await.unwrap();
    let number = entities.number("delay").declare().await.unwrap();
    let text = entities.text("note").declare().await.unwrap();
    let climate = entities
        .climate("hall")
        .preset_modes(["eco"])
        .declare()
        .await
        .unwrap();
    binary.set(true).await.unwrap();
    switch.set(false).await.unwrap();
    select.set("b").await.unwrap();
    number.set(21.0).await.unwrap();
    text.set("hello").await.unwrap();
    climate.set_current_temperature(19.5).await.unwrap();
    climate.set_target_temperature(21.0).await.unwrap();
    climate.set_mode(HvacMode::Heat).await.unwrap();
    climate.set_action(HvacAction::Heating).await.unwrap();
    climate.set_preset("eco").await.unwrap();
    for (topic, payload) in [
        ("porch-automations/occupied/state", "ON"),
        ("porch-automations/lamp/state", "OFF"),
        ("porch-automations/mode/state", "b"),
        ("porch-automations/delay/state", "21"),
        ("porch-automations/note/state", "hello"),
        ("porch-automations/hall/current_temperature", "19.5"),
        ("porch-automations/hall/target_temperature", "21"),
        ("porch-automations/hall/mode", "heat"),
        ("porch-automations/hall/action", "heating"),
        ("porch-automations/hall/preset", "eco"),
    ] {
        let message = broker.retained(topic).unwrap_or_else(|| panic!("{topic}"));
        assert_eq!(message.payload, payload.as_bytes(), "{topic}");
    }
    // Wrong values are refused before they are sent.
    assert!(select.set("c").await.is_err());
    assert!(climate.set_mode(HvacMode::Cool).await.is_err());
    assert!(climate.set_preset("away").await.is_err());
}

#[tokio::test(start_paused = true)]
async fn attributes_are_json_on_their_own_topic() {
    let (broker, entities) = start().await;
    let with = entities.sensor("a").attributes().declare().await.unwrap();
    let without = entities.sensor("b").declare().await.unwrap();
    with.set_attributes(&json!({"since": "monday", "n": 3}))
        .await
        .unwrap();
    assert_eq!(
        broker
            .retained("porch-automations/a/attributes")
            .unwrap()
            .payload,
        br#"{"n":3,"since":"monday"}"#
    );
    broker.take_published();
    with.set_attributes(&json!({"since": "monday", "n": 3}))
        .await
        .unwrap();
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
    assert!(without.set_attributes(&json!({})).await.is_err());
}

// ---- Commands ----

#[tokio::test(start_paused = true)]
async fn commands_of_a_switch_with_a_malformed_one_between() {
    let (broker, entities) = start().await;
    let switch = entities.switch("lamp").declare().await.unwrap();
    let commands = switch.commands();
    broker.take_published();
    broker.publish(Publish::text("porch-automations/lamp/set", "ON"));
    broker.publish(Publish::text("porch-automations/lamp/set", "maybe"));
    broker.publish(Publish::new("porch-automations/lamp/set", vec![0xff, 0xfe]));
    broker.publish(Publish::text("porch-automations/lamp/set", "OFF"));
    assert_eq!(
        within(commands.next())
            .await
            .transpose()
            .expect("not lagged"),
        Some(true)
    );
    assert_eq!(
        within(commands.next())
            .await
            .transpose()
            .expect("not lagged"),
        Some(false)
    );
    // Nothing was echoed.
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
}

#[tokio::test(start_paused = true)]
async fn commands_nobody_reads_in_time_are_counted_and_the_stream_goes_on() {
    let broker = FakeBroker::new();
    let entities = Entities::builder("porch-automations")
        .start(
            broker.connector(),
            Options::new("porch-automations").queue_limit(NonZeroUsize::new(2).unwrap()),
        )
        .unwrap();
    within(entities.wait_connected()).await.unwrap();
    let switch = entities.switch("lamp").declare().await.unwrap();
    let commands = switch.commands();
    for payload in ["ON", "OFF", "ON", "OFF"] {
        broker.publish(Publish::text("porch-automations/lamp/set", payload));
    }
    within(broker.settle()).await;

    assert_eq!(within(commands.next()).await, Some(Ok(true)));
    assert_eq!(within(commands.next()).await, Some(Ok(false)));
    assert_eq!(
        within(commands.next()).await,
        Some(Err(Lagged { missed: 2 }))
    );
    broker.publish(Publish::text("porch-automations/lamp/set", "ON"));
    assert_eq!(within(commands.next()).await, Some(Ok(true)));
}

#[tokio::test(start_paused = true)]
async fn commands_as_a_stream_without_gaps_skip_the_lag_and_go_on() {
    let broker = FakeBroker::new();
    let entities = Entities::builder("porch-automations")
        .start(
            broker.connector(),
            Options::new("porch-automations").queue_limit(NonZeroUsize::new(2).unwrap()),
        )
        .unwrap();
    within(entities.wait_connected()).await.unwrap();
    let switch = entities.switch("lamp").declare().await.unwrap();
    let mut commands = switch.commands().skip_lagged("lamp commands");
    for payload in ["ON", "OFF", "ON", "OFF"] {
        broker.publish(Publish::text("porch-automations/lamp/set", payload));
    }
    within(broker.settle()).await;

    assert_eq!(within(commands.next()).await, Some(true));
    assert_eq!(within(commands.next()).await, Some(false));
    broker.publish(Publish::text("porch-automations/lamp/set", "ON"));
    assert_eq!(
        within(commands.next()).await,
        Some(true),
        "the two that were missed are skipped"
    );

    // A clone of the commands shares the stream: the next command goes to whichever asks first.
    let other = commands.get_ref().commands().clone();
    broker.publish(Publish::text("porch-automations/lamp/set", "OFF"));
    assert_eq!(within(other.next()).await, Some(Ok(false)));
}

#[tokio::test(start_paused = true)]
async fn dropping_the_commands_unsubscribes_without_waiting_for_a_message() {
    let (broker, entities) = start().await;
    let switch = entities.switch("lamp").declare().await.unwrap();
    within(broker.wait_until_subscribed("porch-automations/lamp/set")).await;
    drop(switch);
    within(broker.wait_until_unsubscribed("porch-automations/lamp/set")).await;
}

#[tokio::test(start_paused = true)]
async fn commands_of_a_select_are_checked_against_the_options() {
    let (broker, entities) = start().await;
    let select = entities
        .select("mode", ["auto", "on"])
        .declare()
        .await
        .unwrap();
    let commands = select.commands();
    broker.publish(Publish::text("porch-automations/mode/set", "nonsense"));
    broker.publish(Publish::text("porch-automations/mode/set", "on"));
    assert_eq!(
        within(commands.next())
            .await
            .transpose()
            .expect("not lagged")
            .as_deref(),
        Some("on")
    );
    // Cloned streams share the commands.
    let other = commands.clone();
    broker.publish(Publish::text("porch-automations/mode/set", "auto"));
    assert_eq!(
        within(other.next())
            .await
            .transpose()
            .expect("not lagged")
            .as_deref(),
        Some("auto")
    );
    drop(commands);
}

#[tokio::test(start_paused = true)]
async fn commands_of_a_number_a_text_and_a_button() {
    let (broker, entities) = start().await;
    let number = entities.number("delay").declare().await.unwrap();
    let text = entities.text("note").declare().await.unwrap();
    let button = entities.button("reset").declare().await.unwrap();
    let (n, t, b) = (number.commands(), text.commands(), button.commands());

    broker.publish(Publish::text("porch-automations/delay/set", "abc"));
    broker.publish(Publish::text("porch-automations/delay/set", "NaN"));
    broker.publish(Publish::text("porch-automations/delay/set", "inf"));
    broker.publish(Publish::text("porch-automations/delay/set", " 12.5 "));
    assert_eq!(
        within(n.next()).await.transpose().expect("not lagged"),
        Some(12.5)
    );

    broker.publish(Publish::new("porch-automations/note/set", vec![0xff]));
    broker.publish(Publish::text("porch-automations/note/set", "hello there"));
    assert_eq!(
        within(t.next())
            .await
            .transpose()
            .expect("not lagged")
            .as_deref(),
        Some("hello there")
    );

    broker.publish(Publish::text("porch-automations/reset/press", "HOLD"));
    broker.publish(Publish::text("porch-automations/reset/press", "PRESS"));
    assert_eq!(
        within(b.next()).await.transpose().expect("not lagged"),
        Some(())
    );
}

#[tokio::test(start_paused = true)]
async fn commands_of_a_thermostat() {
    let (broker, entities) = start().await;
    let climate = entities
        .climate("hall")
        .modes([HvacMode::Off, HvacMode::Heat])
        .preset_modes(["eco"])
        .declare()
        .await
        .unwrap();
    let commands = climate.commands();
    for (topic, payload) in [
        ("porch-automations/hall/target_temperature/set", "warm"),
        ("porch-automations/hall/target_temperature/set", "21.5"),
        ("porch-automations/hall/mode/set", "cool"),
        ("porch-automations/hall/mode/set", "heat"),
        ("porch-automations/hall/preset/set", "party"),
        ("porch-automations/hall/preset/set", "eco"),
    ] {
        broker.publish(Publish::text(topic, payload));
        within(broker.settle()).await;
    }
    assert_eq!(
        within(commands.next())
            .await
            .transpose()
            .expect("not lagged"),
        Some(ClimateCommand::SetTemperature(21.5))
    );
    assert_eq!(
        within(commands.next())
            .await
            .transpose()
            .expect("not lagged"),
        Some(ClimateCommand::SetMode(HvacMode::Heat))
    );
    assert_eq!(
        within(commands.next())
            .await
            .transpose()
            .expect("not lagged"),
        Some(ClimateCommand::SetPreset("eco".into()))
    );
}

#[tokio::test(start_paused = true)]
async fn accept_commands_sets_what_was_commanded() {
    let (broker, entities) = start().await;
    let select = entities
        .select("mode", ["auto", "on"])
        .declare()
        .await
        .unwrap();
    let task = tokio::spawn({
        let select = select.clone();
        async move { select.accept_commands().await }
    });
    broker.publish(Publish::text("porch-automations/mode/set", "on"));
    within(async {
        loop {
            if broker.retained("porch-automations/mode/state").is_some() {
                break;
            }
            within(broker.settle()).await;
        }
    })
    .await;
    assert_eq!(
        broker
            .retained("porch-automations/mode/state")
            .unwrap()
            .payload,
        b"on"
    );
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn a_retained_command_is_a_leftover_and_is_ignored() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg("porch-automations/mode/set", "on"));
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("p"))
        .unwrap();
    let select = entities
        .select("mode", ["auto", "on"])
        .declare()
        .await
        .unwrap();
    let commands = select.commands();
    broker.publish(Publish::text("porch-automations/mode/set", "auto"));
    assert_eq!(
        within(commands.next())
            .await
            .transpose()
            .expect("not lagged")
            .as_deref(),
        Some("auto")
    );
}

// ---- Restoring ----

#[tokio::test(start_paused = true)]
async fn declare_tells_the_state_that_was_retained() {
    let broker = FakeBroker::new();
    broker.publish(retained_msg("porch-automations/mode/state", "on"));
    broker.publish(retained_msg("porch-automations/delay/state", "12.5"));
    broker.publish(retained_msg("porch-automations/lamp/state", "ON"));
    broker.publish(retained_msg("porch-automations/note/state", "hi"));
    broker.publish(retained_msg(
        "porch-automations/hall/target_temperature",
        "20.5",
    ));
    broker.publish(retained_msg("porch-automations/hall/mode", "heat"));
    broker.publish(retained_msg("porch-automations/hall/action", "idle"));
    broker.publish(retained_msg("porch-automations/uptime/state", "99"));
    broker.publish(retained_msg("porch-automations/other/state", "nonsense"));
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("p"))
        .unwrap();
    let select = entities
        .select("mode", ["auto", "on"])
        .declare()
        .await
        .unwrap();
    assert_eq!(select.restored().as_deref(), Some("on"));
    assert_eq!(
        entities.number("delay").declare().await.unwrap().restored(),
        Some(12.5)
    );
    assert_eq!(
        entities.switch("lamp").declare().await.unwrap().restored(),
        Some(true)
    );
    assert_eq!(
        entities
            .text("note")
            .declare()
            .await
            .unwrap()
            .restored()
            .as_deref(),
        Some("hi")
    );
    assert_eq!(
        entities
            .sensor("uptime")
            .declare()
            .await
            .unwrap()
            .restored()
            .as_deref(),
        Some("99")
    );
    assert_eq!(
        entities
            .binary_sensor("none")
            .declare()
            .await
            .unwrap()
            .restored(),
        None
    );
    // Not one of the options any more: not restored.
    let stale = entities.select("other", ["x"]).declare().await.unwrap();
    assert_eq!(stale.restored(), None);
    let climate = entities.climate("hall").declare().await.unwrap();
    let restored = climate.restored();
    assert_eq!(restored.target_temperature, Some(20.5));
    assert_eq!(restored.mode, Some(HvacMode::Heat));
    assert_eq!(restored.action, Some(HvacAction::Idle));
    assert_eq!(restored.current_temperature, None);
    assert_eq!(restored.preset, None);

    // Setting what the broker has already sends nothing.
    within(broker.settle()).await;
    broker.take_published();
    select.set("on").await.unwrap();
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
}

#[tokio::test(start_paused = true)]
async fn the_restore_does_not_leave_a_subscription_behind() {
    let (broker, entities) = start().await;
    entities.sensor("uptime").declare().await.unwrap();
    within(broker.settle()).await;
    assert_eq!(broker.subscriptions(), ["homeassistant/status"]);
}

// ---- A broker that forgot ----

#[tokio::test(start_paused = true)]
async fn everything_is_published_again_after_a_broker_restart() {
    let (broker, entities) = start().await;
    let select = entities
        .select("mode", ["auto", "on"])
        .declare()
        .await
        .unwrap();
    let sensor = entities.sensor("uptime").declare().await.unwrap();
    select.set("on").await.unwrap();
    sensor.set(7).await.unwrap();
    broker.take_published();

    // The broker restarts and has no memory.
    broker.forget_retained();
    assert_eq!(broker.all_retained(), [] as [Publish; 0]);
    broker.drop_connection();
    broker.wait_until_connected().await;
    broker
        .wait_until_subscribed("porch-automations/mode/set")
        .await;
    within(broker.settle()).await;

    let published = broker.take_published();
    assert_eq!(
        topics(&published),
        [
            "porch-automations/status",
            "homeassistant/select/mode/config",
            "homeassistant/sensor/uptime/config",
            "porch-automations/mode/state",
            "porch-automations/uptime/state",
        ]
    );
    assert_eq!(published[0].payload, b"online");
    assert_eq!(
        broker
            .retained("porch-automations/mode/state")
            .unwrap()
            .payload,
        b"on"
    );
    assert_eq!(
        broker
            .retained("porch-automations/uptime/state")
            .unwrap()
            .payload,
        b"7"
    );
    // The commands still arrive.
    broker.publish(Publish::text("porch-automations/mode/set", "auto"));
    assert_eq!(
        within(select.commands().next())
            .await
            .transpose()
            .expect("not lagged")
            .as_deref(),
        Some("auto")
    );
}

#[tokio::test(start_paused = true)]
async fn a_state_set_while_disconnected_is_sent_after_the_reconnect() {
    let (broker, entities) = start().await;
    let sensor = entities.sensor("uptime").declare().await.unwrap();
    broker.refuse_connections(true);
    broker.drop_connection();
    within(broker.settle()).await;
    let waiting = tokio::spawn({
        let sensor = sensor.clone();
        async move { sensor.set(42).await }
    });
    within(broker.settle()).await;
    broker.take_published();
    broker.refuse_connections(false);
    within(async { waiting.await.unwrap() }).await.unwrap();
    assert_eq!(
        broker
            .retained("porch-automations/uptime/state")
            .unwrap()
            .payload,
        b"42"
    );
}

// ---- Fixed topics and ids ----

#[tokio::test(start_paused = true)]
async fn every_topic_and_id_can_be_kept_from_an_existing_installation() {
    let (broker, entities) = start().await;
    entities
        .select("heat_mode", ["a"])
        .node_id("old-node")
        .unique_id("old_unique_heat_mode")
        .entity_id("select.old_heat_mode")
        .state_topic("old/heat/state")
        .command_topic("old/heat/cmd")
        .availability_topic("old/avail")
        .declare()
        .await
        .unwrap();
    assert_eq!(
        config_text(&broker, "homeassistant/select/old-node/heat_mode/config"),
        concat!(
            r#"{"availability_topic":"old/avail","command_topic":"old/heat/cmd","default_entity_id":"select.old_heat_mode","#,
            r#""name":"Heat mode","options":["a"],"origin":{"name":"porch-automations"},"state_topic":"old/heat/state","#,
            r#""unique_id":"old_unique_heat_mode"}"#,
        )
    );
    // Without an availability or an entity id at all.
    entities
        .sensor("plain")
        .no_availability()
        .no_entity_id()
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/sensor/plain/config")
        .unwrap();
    assert!(config.get("availability_topic").is_none());
    assert!(config.get("default_entity_id").is_none());
}

#[tokio::test(start_paused = true)]
async fn every_topic_of_a_thermostat_can_be_set() {
    let (broker, entities) = start().await;
    let climate = entities
        .climate("hall")
        .preset_modes(["eco"])
        .current_temperature_topic("t/cur")
        .temperature_state_topic("t/tgt")
        .temperature_command_topic("t/tgt/cmd")
        .mode_state_topic("t/mode")
        .mode_command_topic("t/mode/cmd")
        .action_topic("t/act")
        .preset_state_topic("t/pre")
        .preset_command_topic("t/pre/cmd")
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/climate/hall/config")
        .unwrap();
    for (key, value) in [
        ("current_temperature_topic", "t/cur"),
        ("temperature_state_topic", "t/tgt"),
        ("temperature_command_topic", "t/tgt/cmd"),
        ("mode_state_topic", "t/mode"),
        ("mode_command_topic", "t/mode/cmd"),
        ("action_topic", "t/act"),
        ("preset_mode_state_topic", "t/pre"),
        ("preset_mode_command_topic", "t/pre/cmd"),
    ] {
        assert_eq!(config[key], value, "{key}");
    }
    climate.set_current_temperature(18.0).await.unwrap();
    assert_eq!(broker.retained("t/cur").unwrap().payload, b"18");
    broker.publish(Publish::text("t/pre/cmd", "eco"));
    assert_eq!(
        within(climate.commands().next())
            .await
            .transpose()
            .expect("not lagged"),
        Some(ClimateCommand::SetPreset("eco".into()))
    );
}

#[tokio::test(start_paused = true)]
async fn raw_config_keys_and_a_raw_declaration() {
    let (broker, entities) = start().await;
    entities
        .sensor("t")
        .config("value_template", json!("{{ value_json.t }}"))
        .config("name", json!("Overridden"))
        .without_config("origin")
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/sensor/t/config")
        .unwrap();
    assert_eq!(config["value_template"], "{{ value_json.t }}");
    assert_eq!(config["name"], "Overridden");
    assert!(config.get("origin").is_none());

    let raw = entities
        .declare_raw(
            "light",
            "porch",
            json!({"name": "Porch", "command_topic": "x/y"}),
        )
        .await
        .unwrap();
    assert_eq!(
        config_text(&broker, "homeassistant/light/porch/config"),
        r#"{"command_topic":"x/y","name":"Porch"}"#
    );
    assert_eq!(raw.discovery_topic(), "homeassistant/light/porch/config");
    raw.publish_state("x/state", "ON").await.unwrap();
    raw.publish_state("x/state", "ON").await.unwrap();
    assert_eq!(broker.retained("x/state").unwrap().payload, b"ON");
    broker.take_published();
    raw.publish_state_forced("x/state", "ON").await.unwrap();
    assert_eq!(broker.take_published().len(), 1);
    let mut stream = raw.subscribe("x/y").await.unwrap();
    broker.publish(Publish::text("x/y", "go"));
    assert_eq!(
        within(stream.next())
            .await
            .transpose()
            .expect("not lagged")
            .unwrap()
            .payload,
        b"go"
    );
    raw.remove().await.unwrap();
    assert!(
        broker
            .retained("homeassistant/light/porch/config")
            .is_none()
    );
    assert!(matches!(
        entities.declare_raw("light", "x", json!([1])).await,
        Err(DeclareError::Invalid(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn nonsense_is_refused_before_anything_is_published() {
    let (broker, entities) = start().await;
    for result in [
        entities.sensor("a b").declare().await.map(drop),
        entities.sensor("a/b").declare().await.map(drop),
        entities.sensor("").declare().await.map(drop),
        entities
            .sensor("x")
            .node_id("a/b")
            .declare()
            .await
            .map(drop),
        entities
            .sensor("x")
            .state_topic("a/#")
            .declare()
            .await
            .map(drop),
        entities
            .select("s", Vec::<String>::new())
            .declare()
            .await
            .map(drop),
        entities
            .number("n")
            .min(5.0)
            .max(1.0)
            .declare()
            .await
            .map(drop),
        entities.number("n").max(f64::NAN).declare().await.map(drop),
        entities.climate("c").modes([]).declare().await.map(drop),
        entities
            .switch("s")
            .command_topic("a/+")
            .declare()
            .await
            .map(drop),
    ] {
        assert!(
            matches!(result, Err(DeclareError::Invalid(_))),
            "{result:?}"
        );
    }
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
}

// ---- Removing ----

#[tokio::test(start_paused = true)]
async fn remove_publishes_an_empty_retained_config() {
    let (broker, entities) = start().await;
    let sensor = entities.sensor("uptime").declare().await.unwrap();
    sensor.set(1).await.unwrap();
    broker.take_published();
    sensor.remove().await.unwrap();
    // The config first, then the retained state (an entity that is gone must not come back
    // with an old state when it is declared again).
    let published = broker.take_published();
    assert_eq!(published.len(), 2, "{published:?}");
    assert_eq!(published[0].topic, "homeassistant/sensor/uptime/config");
    assert_eq!(published[1].topic, "porch-automations/uptime/state");
    assert!(published.iter().all(|m| m.payload.is_empty() && m.retain));
    assert!(
        broker
            .retained("homeassistant/sensor/uptime/config")
            .is_none()
    );
    assert!(broker.retained("porch-automations/uptime/state").is_none());
    assert!(sensor.set(2).await.is_err());
    // A removed entity is not put back after a reconnect.
    broker.drop_connection();
    broker.wait_until_connected().await;
    within(broker.settle()).await;
    assert!(
        broker
            .retained("homeassistant/sensor/uptime/config")
            .is_none()
    );
}

#[tokio::test(start_paused = true)]
async fn dropping_a_handle_removes_nothing() {
    let (broker, entities) = start().await;
    let sensor = entities.sensor("uptime").declare().await.unwrap();
    sensor.set(1).await.unwrap();
    drop(sensor);
    within(broker.settle()).await;
    assert!(
        broker
            .retained("homeassistant/sensor/uptime/config")
            .is_some()
    );
    assert_eq!(
        broker
            .retained("porch-automations/uptime/state")
            .unwrap()
            .payload,
        b"1"
    );
}

// ---- Declaring twice ----

#[tokio::test(start_paused = true)]
async fn declaring_a_live_entity_again_is_an_error() {
    let (_broker, entities) = start().await;
    let first = entities.sensor("uptime").declare().await.unwrap();
    let error = entities.sensor("uptime").declare().await.unwrap_err();
    assert_eq!(
        error,
        DeclareError::AlreadyDeclared {
            topic: "homeassistant/sensor/uptime/config".into()
        }
    );
    // The first handle still works.
    first.set(1).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn declaring_again_after_the_handle_was_dropped_works_and_keeps_the_commands() {
    let (broker, entities) = start().await;
    let first = entities
        .select("mode", ["auto", "on"])
        .declare()
        .await
        .unwrap();
    first.set("on").await.unwrap();
    let commands = first.commands();
    drop(first);
    // The stream holds the entity too.
    assert!(
        entities
            .select("mode", ["auto", "on"])
            .declare()
            .await
            .is_err()
    );
    drop(commands);
    within(broker.settle()).await;
    broker.take_published();

    let second = entities
        .select("mode", ["auto", "on"])
        .declare()
        .await
        .unwrap();
    within(broker.settle()).await;
    // Nothing changed, so the config is not sent again, and the state is remembered.
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
    assert_eq!(second.restored().as_deref(), Some("on"));
    second.set("on").await.unwrap();
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
    broker.publish(Publish::text("porch-automations/mode/set", "auto"));
    assert_eq!(
        within(second.commands().next())
            .await
            .transpose()
            .expect("not lagged")
            .as_deref(),
        Some("auto")
    );

    // A changed config is published.
    drop(second);
    let third = entities
        .select("mode", ["auto", "on", "off"])
        .declare()
        .await
        .unwrap();
    within(broker.settle()).await;
    assert_eq!(
        topics(&broker.take_published()),
        ["homeassistant/select/mode/config"]
    );
    drop(third);
}

// ---- Dry run ----

#[tokio::test(start_paused = true)]
async fn dry_run_publishes_nothing_but_still_receives() {
    let (broker, live) = start().await;
    broker.publish(retained_msg("porch-automations/mode/state", "on"));
    let dry = live.with_dry_run(true);
    assert!(dry.is_dry_run() && !live.is_dry_run());
    let select = dry
        .select("mode", ["auto", "on"])
        .attributes()
        .declare()
        .await
        .unwrap();
    // Reads what is retained, and commands arrive.
    assert_eq!(select.restored().as_deref(), Some("on"));
    broker.publish(Publish::text("porch-automations/mode/set", "auto"));
    assert_eq!(
        within(select.commands().next())
            .await
            .transpose()
            .expect("not lagged")
            .as_deref(),
        Some("auto")
    );
    // `set` behaves as if it had worked.
    select.set("auto").await.unwrap();
    select.set_attributes(&json!({"a": 1})).await.unwrap();
    select.remove().await.unwrap();
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
    assert!(
        broker
            .retained("homeassistant/select/mode/config")
            .is_none()
    );
    assert_eq!(
        broker
            .retained("porch-automations/mode/state")
            .unwrap()
            .payload,
        b"on"
    );
}

/// What an automation in dry-run mode is given cannot be turned live.
#[tokio::test(start_paused = true)]
async fn a_dry_run_view_cannot_make_itself_live() {
    let (broker, live) = start().await;
    let dry = live.with_dry_run(true);
    let again = dry.with_dry_run(false);
    assert!(again.is_dry_run());
    let sensor = again.sensor("ghost").declare().await.unwrap();
    sensor.set(1).await.unwrap();
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
    assert!(
        broker
            .retained("porch-automations/status")
            .is_none_or(|m| m.payload == b"online")
    );
    // The connection is still up, and the live owner still works.
    assert_eq!(
        live.state(),
        crabode_mqtt::ConnectionState::Connected { connections: 1 }
    );
    live.sensor("real")
        .declare()
        .await
        .unwrap()
        .set(2)
        .await
        .unwrap();
    within(broker.settle()).await;
    assert_eq!(
        broker
            .retained("porch-automations/real/state")
            .unwrap()
            .payload,
        b"2"
    );
}

#[tokio::test(start_paused = true)]
async fn dry_run_entities_are_not_republished_and_live_ones_do_not_clash() {
    let (broker, live) = start().await;
    let dry = live.with_dry_run(true);
    let dry_sensor = dry.sensor("uptime").declare().await.unwrap();
    // The same entity live: no clash, the registries are apart.
    let live_sensor = live.sensor("uptime").declare().await.unwrap();
    dry_sensor.set(1).await.unwrap();
    live_sensor.set(2).await.unwrap();
    assert_eq!(
        broker
            .retained("porch-automations/uptime/state")
            .unwrap()
            .payload,
        b"2"
    );
    broker.forget_retained();
    broker.drop_connection();
    broker.wait_until_connected().await;
    within(broker.settle()).await;
    assert_eq!(
        broker
            .retained("porch-automations/uptime/state")
            .unwrap()
            .payload,
        b"2"
    );
}

#[tokio::test(start_paused = true)]
async fn availability_is_exempt_from_dry_run() {
    let broker = FakeBroker::new();
    let owner = Entities::builder("twin")
        .start(broker.connector(), Options::new("twin"))
        .unwrap();
    let entities = owner.with_dry_run(true);
    within(entities.wait_connected()).await.unwrap();
    within(broker.settle()).await;
    assert_eq!(broker.retained("twin/status").unwrap().payload, b"online");
    within(owner.shutdown()).await.unwrap();
    assert_eq!(broker.retained("twin/status").unwrap().payload, b"offline");
}

#[tokio::test(start_paused = true)]
async fn a_device_shared_by_two_entities_is_the_same_json() {
    let (broker, entities) = start().await;
    entities
        .sensor("a")
        .device(device())
        .declare()
        .await
        .unwrap();
    entities
        .sensor("b")
        .device(device().identifier("second"))
        .declare()
        .await
        .unwrap();
    let a = broker
        .retained_json("homeassistant/sensor/a/config")
        .unwrap();
    let b = broker
        .retained_json("homeassistant/sensor/b/config")
        .unwrap();
    assert_eq!(a["device"]["identifiers"], json!(["porch-automations"]));
    assert_eq!(
        b["device"]["identifiers"],
        json!(["porch-automations", "second"])
    );
    assert_eq!(a["device"]["name"], b["device"]["name"]);
}

// ---- Home Assistant's birth message ----

async fn with_two_entities() -> (FakeBroker, EntitiesOwner) {
    let (broker, entities) = start().await;
    let select = entities
        .select("mode", ["auto", "on"])
        .declare()
        .await
        .unwrap();
    let sensor = entities.sensor("uptime").declare().await.unwrap();
    select.set("on").await.unwrap();
    sensor.set(7).await.unwrap();
    within(broker.settle()).await;
    broker.take_published();
    (broker, entities)
}

#[tokio::test(start_paused = true)]
async fn the_status_topic_is_followed_from_the_first_live_entity_on() {
    let (broker, entities) = start().await;
    within(broker.settle()).await;
    assert_eq!(broker.subscriptions(), [] as [String; 0]);

    entities.sensor("uptime").declare().await.unwrap();
    within(broker.wait_until_subscribed("homeassistant/status")).await;

    entities.sensor("other").declare().await.unwrap();
    within(broker.settle()).await;
    assert_eq!(broker.subscriptions(), ["homeassistant/status"]);
}

#[tokio::test(start_paused = true)]
async fn an_owner_with_only_dry_run_entities_follows_nothing_also_after_a_reconnect() {
    let (broker, entities) = start().await;
    let shadow = entities.with_dry_run(true);
    shadow.sensor("uptime").declare().await.unwrap();
    within(broker.settle()).await;
    assert_eq!(broker.subscriptions(), [] as [String; 0]);

    broker.drop_connection();
    within(broker.wait_until_connected()).await;
    within(broker.settle()).await;
    assert_eq!(broker.subscriptions(), [] as [String; 0]);
    broker.take_published();
    broker.home_assistant_restarts();
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
}

#[tokio::test(start_paused = true)]
async fn the_first_live_entity_after_dry_run_ones_starts_the_subscription_and_births_republish() {
    let (broker, entities) = start().await;
    entities
        .with_dry_run(true)
        .sensor("rehearsal")
        .declare()
        .await
        .unwrap();
    within(broker.settle()).await;
    assert_eq!(broker.subscriptions(), [] as [String; 0]);

    let live = entities.sensor("live").declare().await.unwrap();
    live.set(1).await.unwrap();
    within(broker.wait_until_subscribed("homeassistant/status")).await;
    within(broker.settle()).await;
    broker.take_published();

    broker.drop_connection();
    within(broker.wait_until_connected()).await;
    within(broker.wait_until_subscribed("homeassistant/status")).await;
    within(broker.settle()).await;
    broker.take_published();

    broker.home_assistant_restarts();
    within(broker.settle()).await;
    assert_eq!(
        topics(&broker.take_published()),
        [
            "porch-automations/status",
            "homeassistant/sensor/live/config",
            "porch-automations/live/state",
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn when_home_assistant_restarts_configs_and_states_are_published_again() {
    let (broker, _entities) = with_two_entities().await;
    broker.forget_retained();

    broker.home_assistant_restarts();
    within(broker.settle()).await;

    let published = broker.take_published();
    assert_eq!(
        topics(&published),
        [
            "porch-automations/status",
            "homeassistant/select/mode/config",
            "homeassistant/sensor/uptime/config",
            "porch-automations/mode/state",
            "porch-automations/uptime/state",
        ]
    );
    assert!(
        published
            .iter()
            .all(|message| message.retain && message.qos == QoS::AtLeastOnce)
    );
    let config = broker
        .retained_json("homeassistant/select/mode/config")
        .unwrap();
    assert_eq!(config["options"], json!(["auto", "on"]));
    assert_eq!(
        broker
            .retained("porch-automations/uptime/state")
            .unwrap()
            .payload,
        b"7"
    );
}

#[tokio::test(start_paused = true)]
async fn every_restart_of_home_assistant_is_answered() {
    let (broker, _entities) = with_two_entities().await;
    for _ in 0..3 {
        broker.home_assistant_restarts();
        within(broker.settle()).await;
        assert_eq!(broker.take_published().len(), 5);
    }
}

#[tokio::test(start_paused = true)]
async fn offline_and_other_payloads_are_not_a_birth() {
    let (broker, _entities) = with_two_entities().await;
    broker.home_assistant_status("homeassistant", "offline");
    broker.home_assistant_status("homeassistant", "ONLINE");
    broker.home_assistant_status("homeassistant", "");
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_retained_online_left_on_the_status_topic_is_not_news() {
    let broker = FakeBroker::new();
    broker.publish(Publish::text("homeassistant/status", "online").retain(true));
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    within(entities.wait_connected()).await.unwrap();
    entities.sensor("uptime").declare().await.unwrap();
    within(broker.settle()).await;
    assert_eq!(
        topics(&broker.take_published()),
        [
            "porch-automations/status",
            "homeassistant/sensor/uptime/config"
        ]
    );
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_state_set_or_an_entity_removed_while_the_configs_go_out_is_not_overwritten() {
    for before in 0..400 {
        let (broker, entities) = start().await;
        let mut sensors = Vec::new();
        for n in 0..20 {
            let sensor = entities.sensor(format!("s{n}")).declare().await.unwrap();
            sensor.set(0).await.unwrap();
            sensors.push(sensor);
        }
        within(broker.settle()).await;
        broker.take_published();

        broker.home_assistant_restarts();
        for _ in 0..before {
            tokio::task::yield_now().await;
        }
        sensors[19].set(1).await.unwrap();
        sensors[18].remove().await.unwrap();
        sensors[19].set(2).await.unwrap();
        within(broker.settle()).await;

        let state = broker.retained("porch-automations/s19/state").unwrap();
        assert_eq!(state.payload, b"2", "{before} yields before the changes");
        assert_eq!(
            broker.retained("homeassistant/sensor/s18/config"),
            None,
            "{before} yields before the changes"
        );
        assert_eq!(broker.retained("porch-automations/s18/state"), None);
        assert!(broker.retained("homeassistant/sensor/s17/config").is_some());
    }
}

#[tokio::test(start_paused = true)]
async fn the_status_topic_follows_the_discovery_prefix() {
    let broker = FakeBroker::new();
    let entities = Entities::builder("porch-automations")
        .discovery_prefix("ha")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    within(entities.wait_connected()).await.unwrap();
    entities.sensor("uptime").declare().await.unwrap();
    within(broker.wait_until_subscribed("ha/status")).await;
    assert!(
        !broker
            .subscriptions()
            .contains(&"homeassistant/status".to_owned())
    );
    within(broker.settle()).await;
    broker.take_published();

    broker.home_assistant_restarts();
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);

    broker.home_assistant_restarts_with_prefix("ha");
    within(broker.settle()).await;
    assert_eq!(
        topics(&broker.take_published()),
        ["porch-automations/status", "ha/sensor/uptime/config",]
    );
}

#[tokio::test(start_paused = true)]
async fn the_birth_message_can_be_set_when_home_assistant_was_changed() {
    let broker = FakeBroker::new();
    let entities = Entities::builder("porch-automations")
        .birth_message("house/ha", "up")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    within(entities.wait_connected()).await.unwrap();
    entities.sensor("uptime").declare().await.unwrap();
    within(broker.wait_until_subscribed("house/ha")).await;
    within(broker.settle()).await;
    broker.take_published();

    for payload in ["online", "UP", " up", "up "] {
        broker.publish(Publish::text("house/ha", payload));
    }
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);

    broker.publish(Publish::text("house/ha", "up"));
    within(broker.settle()).await;
    assert_eq!(
        topics(&broker.take_published()),
        [
            "porch-automations/status",
            "homeassistant/sensor/uptime/config"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_dry_run_entity_and_a_removed_one_are_not_published_again() {
    let (broker, entities) = start().await;
    let live = entities.sensor("live").declare().await.unwrap();
    let removed = entities.sensor("gone").declare().await.unwrap();
    entities
        .with_dry_run(true)
        .sensor("rehearsal")
        .declare()
        .await
        .unwrap();
    live.set(1).await.unwrap();
    removed.remove().await.unwrap();
    within(broker.settle()).await;
    broker.take_published();

    broker.home_assistant_restarts();
    within(broker.settle()).await;
    assert_eq!(
        topics(&broker.take_published()),
        [
            "porch-automations/status",
            "homeassistant/sensor/live/config",
            "porch-automations/live/state",
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn the_birth_message_is_followed_after_a_reconnect() {
    let (broker, _entities) = with_two_entities().await;
    broker.drop_connection();
    within(broker.wait_until_connected()).await;
    within(broker.wait_until_subscribed("homeassistant/status")).await;
    within(broker.settle()).await;
    broker.take_published();
    broker.home_assistant_restarts();
    within(broker.settle()).await;
    assert_eq!(broker.take_published().len(), 5);
}

#[tokio::test(start_paused = true)]
async fn dropping_the_entities_ends_the_connection_and_the_birth_task() {
    let (broker, entities) = start().await;
    drop(entities);
    within(broker.wait_until_disconnected()).await;
    assert_eq!(broker.delivered_wills().len(), 1);
}

// ---- Origin, device and availability ----

#[tokio::test(start_paused = true)]
async fn the_origin_says_who_and_which_version() {
    let broker = FakeBroker::new();
    let entities = Entities::builder("porch-automations")
        .origin(
            Origin::new("Porch automations")
                .sw_version("1.2.0")
                .support_url("https://example.com/porch/support"),
        )
        .unwrap()
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    within(entities.wait_connected()).await.unwrap();
    entities.sensor("uptime").declare().await.unwrap();
    entities
        .switch("pump")
        .config("origin", json!({"name": "by hand"}))
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/sensor/uptime/config")
        .unwrap();
    assert_eq!(
        config["origin"],
        json!({
            "name": "Porch automations",
            "sw_version": "1.2.0",
            "support_url": "https://example.com/porch/support",
        })
    );
    assert_eq!(
        broker
            .retained_json("homeassistant/switch/pump/config")
            .unwrap()["origin"],
        json!({"name": "by hand"})
    );
}

#[tokio::test(start_paused = true)]
async fn a_bad_origin_is_refused_when_it_is_given_to_the_builder() {
    for origin in [
        Origin::new(""),
        Origin::new("porch").support_url("example.com/support"),
        Origin::new("porch").support_url("ftp://example.com"),
        Origin::new("porch").support_url("http://"),
    ] {
        let result = Entities::builder("porch-automations").origin(origin);
        assert!(matches!(result, Err(DeclareError::Invalid(_))));
    }
    for url in [
        "https://example.com/support",
        "HTTPS://Example.com",
        "homeassistant://config/devices",
    ] {
        assert!(
            Entities::builder("porch-automations")
                .origin(Origin::new("porch").support_url(url))
                .is_ok(),
            "{url}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn every_field_of_a_device() {
    let (broker, entities) = start().await;
    entities
        .sensor("uptime")
        .device(
            Device::new("porch-automations")
                .identifier("porch-2")
                .connection("mac", "00:00:5e:00:53:01")
                .connection("zigbee", "0x00124b0001")
                .name("Porch automations")
                .manufacturer("Example")
                .model("Controller")
                .model_id("PC-1")
                .serial_number("0001")
                .hw_version("rev B")
                .sw_version("1.2.0")
                .configuration_url("https://example.com/porch")
                .suggested_area("Porch")
                .via_device("hub"),
        )
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/sensor/uptime/config")
        .unwrap();
    assert_eq!(
        config["device"],
        json!({
            "identifiers": ["porch-automations", "porch-2"],
            "connections": [["mac", "00:00:5e:00:53:01"], ["zigbee", "0x00124b0001"]],
            "name": "Porch automations",
            "manufacturer": "Example",
            "model": "Controller",
            "model_id": "PC-1",
            "serial_number": "0001",
            "hw_version": "rev B",
            "sw_version": "1.2.0",
            "configuration_url": "https://example.com/porch",
            "suggested_area": "Porch",
            "via_device": "hub",
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_device_can_be_known_by_a_connection_alone_and_have_a_child() {
    let (broker, entities) = start().await;
    entities
        .switch("outlet_1")
        .device(
            Device::from_connection("mac", "00:00:5e:00:53:02")
                .name("Power strip")
                .child_device(ChildDevice::new("strip-outlet-1").name("Outlet 1")),
        )
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/switch/outlet_1/config")
        .unwrap();
    assert_eq!(
        config["device"],
        json!({
            "connections": [["mac", "00:00:5e:00:53:02"]],
            "name": "Power strip",
            "child_device": {"identifiers": ["strip-outlet-1"], "name": "Outlet 1"},
        })
    );
    assert!(config["unique_id"].is_string());
}

#[tokio::test(start_paused = true)]
async fn a_configuration_url_must_be_a_url_home_assistant_accepts() {
    let (broker, entities) = start().await;
    for url in [
        "https://example.com",
        "http://192.0.2.1/",
        "homeassistant://config",
        "HTTPS://Example.com:8123/config?x=1",
        "http://user@host.example:80",
        "http://[::1]:8123",
        " https://example.com ",
    ] {
        entities
            .sensor("ok")
            .device(Device::new("d").configuration_url(url))
            .declare()
            .await
            .unwrap()
            .remove()
            .await
            .unwrap();
    }
    for url in [
        "example.com",
        "file:///etc",
        "",
        "http://",
        "https:///path",
        "https://exa mple.com",
        "https://example.com:99999",
        "https://example.com:+80",
        "https://example.com/a\tb",
        "ftp://example.com",
    ] {
        let result = entities
            .sensor("bad")
            .device(Device::new("d").configuration_url(url))
            .declare()
            .await
            .map(drop);
        assert!(
            matches!(result, Err(DeclareError::Invalid(_))),
            "{url}: {result:?}"
        );
    }
    assert_eq!(broker.retained("homeassistant/sensor/bad/config"), None);
}

#[tokio::test(start_paused = true)]
async fn a_list_of_availability_topics_and_its_mode() {
    let (broker, entities) = start().await;
    entities
        .sensor("pump_flow")
        .availability_sources(
            AvailabilityMode::All,
            [
                AvailabilitySource::program(),
                AvailabilityTopic::new("pump/status")
                    .payloads("up", "down")
                    .value_template("{{ value_json.state }}")
                    .into(),
                AvailabilityTopic::new("pump/lwt").into(),
            ],
        )
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/sensor/pump_flow/config")
        .unwrap();
    assert_eq!(
        config["availability"],
        json!([
            {"topic": "porch-automations/status"},
            {
                "topic": "pump/status",
                "payload_available": "up",
                "payload_not_available": "down",
                "value_template": "{{ value_json.state }}",
            },
            {"topic": "pump/lwt"},
        ])
    );
    assert_eq!(config["availability_mode"], "all");
    assert!(config.get("availability_topic").is_none());
}

#[tokio::test(start_paused = true)]
async fn the_default_mode_is_not_written_and_the_program_payloads_are_used() {
    let broker = FakeBroker::new();
    let entities = Entities::builder("porch-automations")
        .availability_payloads("up", "down")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    within(entities.wait_connected()).await.unwrap();
    entities
        .binary_sensor("door")
        .availability_sources(
            AvailabilityMode::Latest,
            [
                AvailabilitySource::program(),
                AvailabilityTopic::new("door/lwt").into(),
            ],
        )
        .declare()
        .await
        .unwrap();
    let config = broker
        .retained_json("homeassistant/binary_sensor/door/config")
        .unwrap();
    assert!(config.get("availability_mode").is_none());
    assert_eq!(
        config["availability"][0],
        json!({
            "topic": "porch-automations/status",
            "payload_available": "up",
            "payload_not_available": "down",
        })
    );
}

#[tokio::test(start_paused = true)]
async fn the_last_availability_setting_wins() {
    let (broker, entities) = start().await;
    entities
        .sensor("a")
        .availability_sources(AvailabilityMode::Any, [AvailabilitySource::program()])
        .availability_topic("a/lwt")
        .declare()
        .await
        .unwrap();
    entities
        .sensor("b")
        .availability_topic("b/lwt")
        .availability_sources(AvailabilityMode::Any, [AvailabilitySource::program()])
        .declare()
        .await
        .unwrap();
    entities
        .sensor("c")
        .availability_sources(AvailabilityMode::Any, [AvailabilitySource::program()])
        .no_availability()
        .declare()
        .await
        .unwrap();
    let a = broker
        .retained_json("homeassistant/sensor/a/config")
        .unwrap();
    assert_eq!(a["availability_topic"], "a/lwt");
    assert!(a.get("availability").is_none() && a.get("availability_mode").is_none());
    let b = broker
        .retained_json("homeassistant/sensor/b/config")
        .unwrap();
    assert!(b.get("availability_topic").is_none());
    assert_eq!(b["availability_mode"], "any");
    let c = broker
        .retained_json("homeassistant/sensor/c/config")
        .unwrap();
    assert!(
        c.get("availability").is_none()
            && c.get("availability_mode").is_none()
            && c.get("availability_topic").is_none()
    );
}

#[tokio::test(start_paused = true)]
async fn an_empty_list_of_availability_topics_is_refused() {
    let (broker, entities) = start().await;
    let result = entities
        .sensor("a")
        .availability_sources(AvailabilityMode::All, Vec::<AvailabilitySource>::new())
        .declare()
        .await
        .map(drop);
    assert!(
        matches!(result, Err(DeclareError::Invalid(_))),
        "{result:?}"
    );
    let result = entities
        .sensor("a")
        .availability_sources(AvailabilityMode::All, [AvailabilityTopic::new("a/#")])
        .declare()
        .await
        .map(drop);
    assert!(
        matches!(result, Err(DeclareError::Invalid(_))),
        "{result:?}"
    );
    assert_eq!(broker.retained("homeassistant/sensor/a/config"), None);
}

// ---- A client of its own beside the entities ----

async fn attached() -> (FakeBroker, Client, EntitiesOwner) {
    let broker = FakeBroker::new();
    let builder = Entities::builder("porch-automations");
    let client = Client::start(
        broker.connector(),
        builder.options(Options::new("porch-automations")),
    )
    .unwrap();
    let owner = builder.attach(client.clone());
    within(owner.wait_connected()).await.unwrap();
    within(broker.settle()).await;
    broker.take_published();
    (broker, client, owner)
}

#[tokio::test(start_paused = true)]
async fn a_birth_does_not_run_the_hooks_of_the_user() {
    let (broker, client, owner) = attached().await;
    let runs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = runs.clone();
    client.on_connect(move |_| {
        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Vec::new()
    });
    owner.sensor("uptime").declare().await.unwrap();
    within(broker.settle()).await;
    assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);
    broker.take_published();

    broker.home_assistant_restarts();
    within(broker.settle()).await;
    assert_eq!(broker.take_published().len(), 2);
    assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn online_on_another_topic_is_not_a_birth() {
    let (broker, client, owner) = attached().await;
    owner.sensor("uptime").declare().await.unwrap();
    let mut elsewhere = client.subscribe("elsewhere/status").await.unwrap();
    within(broker.settle()).await;
    broker.take_published();

    broker.publish(Publish::text("elsewhere/status", "online"));
    within(broker.settle()).await;
    assert_eq!(
        within(elsewhere.next())
            .await
            .transpose()
            .expect("not lagged")
            .unwrap()
            .payload_str(),
        Some("online")
    );
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
}

#[tokio::test(start_paused = true)]
async fn dropping_a_stream_of_the_user_on_the_birth_topic_does_not_end_the_following() {
    let (broker, client, owner) = attached().await;
    let own = client.subscribe("homeassistant/status").await.unwrap();
    owner.sensor("uptime").declare().await.unwrap();
    within(broker.settle()).await;
    drop(own);
    within(broker.settle()).await;
    assert_eq!(broker.subscriptions(), ["homeassistant/status"]);
    broker.take_published();

    broker.home_assistant_restarts();
    within(broker.settle()).await;
    assert_eq!(broker.take_published().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_refused_birth_subscription_changes_nothing_else() {
    let (broker, _client, owner) = attached().await;
    broker.refuse_subscriptions_to("homeassistant/status");
    let sensor = owner.sensor("uptime").declare().await.unwrap();
    sensor.set(1).await.unwrap();
    within(broker.settle()).await;
    assert_eq!(broker.subscriptions(), [] as [String; 0]);
    broker.take_published();
    broker.home_assistant_restarts();
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
    assert_eq!(
        broker
            .retained("porch-automations/uptime/state")
            .unwrap()
            .payload,
        b"1"
    );
}

#[tokio::test(start_paused = true)]
async fn when_the_owner_is_gone_the_birth_topic_is_not_followed_any_more() {
    let (broker, _client, owner) = attached().await;
    owner.sensor("uptime").declare().await.unwrap();
    within(broker.wait_until_subscribed("homeassistant/status")).await;
    drop(owner);
    within(broker.wait_until_unsubscribed("homeassistant/status")).await;
    broker.take_published();
    broker.home_assistant_restarts();
    within(broker.settle()).await;
    assert_eq!(broker.take_published(), [] as [Publish; 0]);
}

// ---- A thermostat with one mode ----

#[tokio::test(start_paused = true)]
async fn a_thermostat_with_one_mode_has_no_mode_topics() {
    let (broker, entities) = start().await;
    let climate = entities
        .climate("floor")
        .modes([HvacMode::Heat])
        .preset_modes(["eco"])
        .declare()
        .await
        .unwrap();
    let config = broker.discovered("climate", "floor").unwrap();
    assert!(config.get("mode_state_topic").is_none());
    assert!(config.get("mode_command_topic").is_none());
    assert_eq!(config["modes"], json!(["heat"]));
    assert!(config.get("temperature_command_topic").is_some());
    assert!(config.get("preset_mode_command_topic").is_some());

    climate.set_mode(HvacMode::Heat).await.unwrap();
    assert!(matches!(
        climate.set_mode(HvacMode::Cool).await,
        Err(PublishError::Invalid(_))
    ));
    assert!(
        broker
            .all_retained()
            .iter()
            .all(|message| !message.topic.ends_with("/mode"))
    );

    // The commands still reach the right slot with the mode topic gone.
    let commands = climate.commands();
    broker.publish(Publish::text("porch-automations/floor/preset/set", "eco"));
    broker.publish(Publish::text(
        "porch-automations/floor/target_temperature/set",
        "21",
    ));
    let first = within(commands.next()).await.unwrap().unwrap();
    let second = within(commands.next()).await.unwrap().unwrap();
    let mut got = [first, second];
    got.sort_by_key(|command| matches!(command, ClimateCommand::SetPreset(_)));
    assert_eq!(
        got,
        [
            ClimateCommand::SetTemperature(21.0),
            ClimateCommand::SetPreset("eco".to_owned())
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_thermostat_with_two_modes_has_them() {
    let (broker, entities) = start().await;
    entities.climate("floor").declare().await.unwrap();
    let config = broker.discovered("climate", "floor").unwrap();
    assert!(config.get("mode_state_topic").is_some());
    assert!(config.get("mode_command_topic").is_some());
}

// ---- Declaring without a connection ----

#[tokio::test(start_paused = true)]
async fn declare_waits_for_the_first_connection() {
    let broker = FakeBroker::new();
    broker.refuse_connections(true);
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let declaring = tokio::spawn({
        let entities = entities.clone();
        async move { entities.sensor("uptime").declare().await.map(|_| ()) }
    });
    within(broker.settle()).await;
    assert!(!declaring.is_finished());
    broker.refuse_connections(false);
    within(async { declaring.await.unwrap() }).await.unwrap();
    assert!(broker.discovered("sensor", "uptime").is_some());
}

#[tokio::test(start_paused = true)]
async fn declare_goes_on_when_the_connection_breaks_while_it_waits() {
    let (broker, entities) = start().await;
    broker.refuse_connections(true);
    broker.drop_connection();
    within(broker.settle()).await;
    let declaring = tokio::spawn({
        let entities = entities.clone();
        async move { entities.switch("fan").declare().await.map(|_| ()) }
    });
    within(broker.settle()).await;
    assert!(!declaring.is_finished());
    broker.refuse_connections(false);
    within(async { declaring.await.unwrap() }).await.unwrap();
    assert!(broker.discovered("switch", "fan").is_some());
}

#[tokio::test(start_paused = true)]
async fn declare_waits_even_for_a_sensor_whose_state_nobody_restores() {
    let broker = FakeBroker::new();
    broker.refuse_connections(true);
    let entities = Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .unwrap();
    let declaring = tokio::spawn({
        let entities = entities.clone();
        async move { entities.button("ring").declare().await.map(|_| ()) }
    });
    within(broker.settle()).await;
    assert!(!declaring.is_finished());
    broker.refuse_connections(false);
    within(async { declaring.await.unwrap() }).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_config_whose_connection_ended_before_the_answer_is_declared_and_published_again() {
    for device in [false, true] {
        let (broker, entities) = start().await;
        broker.stop_answering();
        let declaring = tokio::spawn({
            let entities = entities.clone();
            async move {
                let config =
                    json!({"name": "Ring", "unique_id": "ring", "command_topic": "ring/set"});
                if device {
                    let porch = entities
                        .device("porch", Device::new("porch-automations"))
                        .unwrap();
                    porch
                        .declare_raw("button", "ring", config)
                        .await
                        .map(|_| ())
                } else {
                    entities
                        .declare_raw("button", "ring", config)
                        .await
                        .map(|_| ())
                }
            }
        });
        within(broker.settle()).await;
        assert!(!declaring.is_finished());
        broker.drop_connection();
        broker.resume_answering();
        within(async { declaring.await.unwrap() }).await.unwrap();
        within(entities.wait_connected()).await.unwrap();
        within(broker.settle()).await;
        assert!(
            broker.discovered("button", "ring").is_some(),
            "device: {device}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn declare_fails_when_the_connection_ended_and_the_client_closed_before_the_answer() {
    let (broker, entities) = start().await;
    broker.withhold_acknowledgements("homeassistant/button/ring/config", true);
    let declaring = tokio::spawn({
        let entities = entities.clone();
        async move {
            let config = json!({"name": "Ring", "unique_id": "ring", "command_topic": "ring/set"});
            entities
                .declare_raw("button", "ring", config)
                .await
                .map(|_| ())
        }
    });
    within(broker.settle()).await;
    assert!(!declaring.is_finished());
    broker.refuse_connections(true);
    broker.drop_connection();
    within(broker.settle()).await;
    let _ = entities.shutdown().await;
    let result = within(async { declaring.await.unwrap() }).await;
    assert_eq!(result, Err(DeclareError::Publish(PublishError::Closed)));
}

#[tokio::test(start_paused = true)]
async fn declare_waits_for_the_next_connection_when_the_answer_was_lost() {
    let (broker, entities) = start().await;
    broker.withhold_acknowledgements("homeassistant/button/ring/config", true);
    let declaring = tokio::spawn({
        let entities = entities.clone();
        async move {
            let config = json!({"name": "Ring", "unique_id": "ring", "command_topic": "ring/set"});
            entities
                .declare_raw("button", "ring", config)
                .await
                .map(|_| ())
        }
    });
    within(broker.settle()).await;
    broker.refuse_connections(true);
    broker.drop_connection();
    within(broker.settle()).await;
    assert!(
        !declaring.is_finished(),
        "no connection yet: nothing has been published again"
    );
    broker.withhold_acknowledgements("homeassistant/button/ring/config", false);
    broker.refuse_connections(false);
    within(async { declaring.await.unwrap() }).await.unwrap();
    assert!(broker.discovered("button", "ring").is_some());
}

#[tokio::test(start_paused = true)]
async fn a_thermostat_with_one_mode_keeps_the_mode_topics_that_were_set() {
    let (broker, entities) = start().await;
    let climate = entities
        .climate("floor")
        .modes([HvacMode::Heat])
        .mode_state_topic("legacy/mode")
        .mode_command_topic("legacy/mode/set")
        .declare()
        .await
        .unwrap();
    let config = broker.discovered("climate", "floor").unwrap();
    assert_eq!(config["mode_state_topic"], "legacy/mode");
    assert_eq!(config["mode_command_topic"], "legacy/mode/set");
    climate.set_mode(HvacMode::Heat).await.unwrap();
    assert_eq!(broker.retained("legacy/mode").unwrap().payload, b"heat");

    let only_state = entities
        .climate("attic")
        .modes([HvacMode::Heat])
        .mode_state_topic("legacy/attic")
        .declare()
        .await
        .unwrap();
    let config = broker.discovered("climate", "attic").unwrap();
    assert_eq!(config["mode_state_topic"], "legacy/attic");
    assert!(config.get("mode_command_topic").is_none());
    only_state.set_mode(HvacMode::Heat).await.unwrap();
    assert!(broker.retained("legacy/attic").is_some());
}

#[test]
fn every_error_says_whether_it_can_be_repeated() {
    use crabode_mqtt::{Delivery, SubscribeError};
    for error in [
        PublishError::NotConnected,
        PublishError::Superseded,
        PublishError::Closed,
        PublishError::Invalid("x"),
    ] {
        assert_eq!(error.delivery(), Delivery::NotSent, "{error}");
        assert!(error.not_sent() && !error.outcome_unknown());
    }
    assert_eq!(PublishError::OutcomeUnknown.delivery(), Delivery::Unknown);
    assert!(PublishError::OutcomeUnknown.outcome_unknown());
    assert_eq!(SubscribeError::Refused.delivery(), Delivery::Refused);
    assert_eq!(SubscribeError::Closed.delivery(), Delivery::NotSent);
    assert_eq!(SubscribeError::InvalidFilter.delivery(), Delivery::NotSent);
    assert_eq!(
        DeclareError::Invalid("x".into()).delivery(),
        Delivery::NotSent
    );
    assert_eq!(
        DeclareError::Publish(PublishError::OutcomeUnknown).delivery(),
        Delivery::Unknown
    );
    assert_eq!(
        DeclareError::Subscribe(SubscribeError::Refused).delivery(),
        Delivery::Refused
    );
}
