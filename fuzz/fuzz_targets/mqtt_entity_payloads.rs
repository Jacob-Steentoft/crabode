#![no_main]

use std::time::Duration;

use arbitrary::Arbitrary;
use crabode_fuzz::run;
use crabode_mqtt::entities::{Entities, HvacMode};
use crabode_mqtt::testing::FakeBroker;
use crabode_mqtt::{Options, Publish, QoS};
use libfuzzer_sys::fuzz_target;

const STATE_TOPICS: [&str; 10] = [
    "p/mode/state",
    "p/delay/state",
    "p/lamp/state",
    "p/note/state",
    "p/uptime/state",
    "p/flag/state",
    "p/hall/current_temperature",
    "p/hall/target_temperature",
    "p/hall/mode",
    "p/hall/action",
];
const COMMAND_TOPICS: [&str; 11] = [
    "homeassistant/status",
    "p/status",
    "hall-sensor/availability",
    "p/mode/set",
    "p/delay/set",
    "p/lamp/set",
    "p/note/set",
    "p/reset/press",
    "p/hall/target_temperature/set",
    "p/hall/mode/set",
    "p/hall/preset/set",
];

#[derive(Debug, Arbitrary)]
struct Message {
    topic: u8,
    payload: Vec<u8>,
    retain: bool,
}

#[derive(Debug, Arbitrary)]
struct Input {
    retained: Vec<Message>,
    commands: Vec<Message>,
}

fn publish(message: &Message, topics: &[&str]) -> Publish {
    let topic = topics[usize::from(message.topic) % topics.len()];
    Publish::new(topic, message.payload.clone())
        .qos(QoS::AtLeastOnce)
        .retain(message.retain)
}

fuzz_target!(|input: Input| {
    run(async move {
        let broker = FakeBroker::new();
        for message in &input.retained {
            let mut message = publish(message, &STATE_TOPICS);
            message.retain = true;
            broker.publish(message);
        }
        let entities = Entities::builder("p")
            .start(broker.connector(), Options::new("fuzz"))
            .expect("options");
        let select = entities.select("mode", ["auto", "on"]).declare().await;
        let number = entities.number("delay").declare().await;
        let switch = entities.switch("lamp").declare().await;
        let text = entities.text("note").declare().await;
        let sensor = entities.sensor("uptime").declare().await;
        let binary = entities.binary_sensor("flag").declare().await;
        let button = entities.button("reset").declare().await;
        let climate = entities
            .climate("hall")
            .modes([HvacMode::Off, HvacMode::Heat])
            .preset_modes(["eco"])
            .declare()
            .await;
        let (select, number, switch, text, sensor, binary, button, climate) = (
            select.expect("select"),
            number.expect("number"),
            switch.expect("switch"),
            text.expect("text"),
            sensor.expect("sensor"),
            binary.expect("binary"),
            button.expect("button"),
            climate.expect("climate"),
        );

        drop(select.restored());
        if let Some(value) = number.restored() {
            assert!(value.is_finite());
        }
        drop(switch.restored());
        drop(text.restored());
        drop(sensor.restored());
        drop(binary.restored());
        let restored = climate.restored();
        for value in [restored.current_temperature, restored.target_temperature]
            .into_iter()
            .flatten()
        {
            assert!(value.is_finite());
        }

        let (c_select, c_number, c_switch, c_text, c_button, c_climate) = (
            select.commands(),
            number.commands(),
            switch.commands(),
            text.commands(),
            button.commands(),
            climate.commands(),
        );
        for message in &input.commands {
            broker.publish(publish(message, &COMMAND_TOPICS));
        }
        broker.settle().await;

        let wait = Duration::from_millis(10);
        while let Ok(Some(_)) = tokio::time::timeout(wait, c_select.next()).await {}
        while let Ok(Some(value)) = tokio::time::timeout(wait, c_number.next()).await {
            if let Ok(value) = value {
                assert!(value.is_finite());
            }
        }
        while let Ok(Some(_)) = tokio::time::timeout(wait, c_switch.next()).await {}
        while let Ok(Some(_)) = tokio::time::timeout(wait, c_text.next()).await {}
        while let Ok(Some(_)) = tokio::time::timeout(wait, c_button.next()).await {}
        while let Ok(Some(_)) = tokio::time::timeout(wait, c_climate.next()).await {}
    });
});
