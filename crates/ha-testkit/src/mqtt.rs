//! The MQTT side of a scenario: the people and Home Assistant who talk to the program's own
//! entities, and what is on the broker.

use ha_mqtt::Publish;
use ha_mqtt::testing::FakeBroker;
use serde_json::Value;

use crate::Run;

/// The broker, from the test's side. Get it with [`Run::mqtt`].
#[derive(Debug)]
pub struct Mqtt<'a> {
    pub(crate) run: &'a Run,
    pub(crate) broker: &'a FakeBroker,
}

impl Mqtt<'_> {
    /// Somebody publishes `payload` to `topic` (a command to one of the program's
    /// entities), and everything reacts.
    pub async fn publish(&self, topic: &str, payload: &str) {
        self.broker.publish(Publish::text(topic, payload));
        self.run.record(format!("mqtt publish {topic} = {payload}"));
        self.run.settle().await;
    }

    /// The retained message of `topic` as text, if there is one. What an entity shows.
    #[must_use]
    pub fn shown(&self, topic: &str) -> Option<String> {
        self.broker
            .retained(topic)
            .map(|message| String::from_utf8_lossy(&message.payload).into_owned())
    }

    /// The retained message of `topic` as JSON (the discovery config, the attributes).
    #[must_use]
    pub fn shown_json(&self, topic: &str) -> Option<Value> {
        self.broker.retained_json(topic)
    }

    /// The topics of everything published since the last call, oldest first; takes them.
    pub fn take_published_topics(&self) -> Vec<String> {
        self.broker
            .take_published()
            .into_iter()
            .map(|message| message.topic)
            .collect()
    }

    /// The broker itself, for what the kit does not cover.
    #[must_use]
    pub fn broker(&self) -> &FakeBroker {
        self.broker
    }
}
