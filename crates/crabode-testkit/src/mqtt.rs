//! The MQTT side of a scenario: the people and Home Assistant who talk to the program's own
//! entities, and what is on the broker.
//!
//! # What `finish` is strict about here
//!
//! Messages that the program publishes are collected. Only the ones that are **not
//! retained** have to be mentioned (with [`Mqtt::expect_published`]): they are events, not
//! state. A retained message is state or announcement (the discovery config of an entity,
//! what it shows, its availability); a test reads it with [`Mqtt::retained`] when it cares and
//! never has to list the discovery payloads. [`Mqtt::expect_published`] works for both kinds.

use std::time::Duration;

use crabode_mqtt::Publish;
use crabode_mqtt::testing::FakeBroker;
use serde_json::Value;

use crate::Run;
use crate::format::elapsed;
use crate::scenario::numbered;

/// A message the program published, with what the test has done about it.
#[derive(Debug, Clone)]
pub(crate) struct Published {
    pub(crate) message: Publish,
    pub(crate) at: Duration,
    pub(crate) claimed: bool,
}

impl Published {
    fn text(&self) -> String {
        format!(
            "{} = {}{}   (at {})",
            self.message.topic,
            String::from_utf8_lossy(&self.message.payload),
            if self.message.retain {
                "  [retained]"
            } else {
                ""
            },
            elapsed(self.at)
        )
    }
}

/// What the broker does with the retained messages when it restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retained {
    /// The broker keeps them (a broker with persistence).
    Keep,
    /// The broker forgets them (a broker without persistence, as after a reinstall).
    Forget,
}

impl Run {
    /// Moves what the program published into the inbox.
    pub(crate) fn sync_published(&self) {
        let Some((broker, _)) = &self.broker else {
            return;
        };
        let now = self.now();
        let mut inbox = self.pub_inbox.borrow_mut();
        for message in broker.take_published() {
            if !message.retain {
                self.journal.push(
                    now,
                    format!(
                        "mqtt  {} = {}",
                        message.topic,
                        String::from_utf8_lossy(&message.payload)
                    ),
                );
            }
            inbox.push(Published {
                message,
                at: now,
                claimed: false,
            });
        }
    }

    /// The messages that `finish` is strict about and that nobody mentioned.
    pub(crate) fn unclaimed_messages(&self) -> Vec<String> {
        self.pub_inbox
            .borrow()
            .iter()
            .filter(|m| !m.claimed && !m.message.retain)
            .map(Published::text)
            .collect()
    }
}

/// The broker, from the test's side. Get it with [`Run::mqtt`].
///
/// ```
/// # use crabode_runtime::{Ha, runtime::BoxError};
/// # use crabode_testkit::Scenario;
/// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
/// let run = Scenario::new()
///     .with_mqtt("hall-automations")
///     .automation("hall_mode", |ha: Ha| async move {
///         let select = ha.mqtt()?.select("hall_mode", ["Auto", "Off"]).declare().await?;
///         select.set("Auto").await?;
///         let chosen = select.commands().next().await.ok_or("MQTT closed")??;
///         select.set(&chosen).await?;
///         Ok::<(), BoxError>(())
///     })
///     .start()
///     .await;
/// assert_eq!(run.mqtt().retained("hall-automations/hall_mode/state").as_deref(), Some("Auto"));
/// run.mqtt().publish("hall-automations/hall_mode/set", "Off").await;
/// assert_eq!(run.mqtt().retained("hall-automations/hall_mode/state").as_deref(), Some("Off"));
/// run.finish().await;
/// # });
/// ```
#[derive(Debug)]
pub struct Mqtt<'a> {
    pub(crate) run: &'a Run,
    pub(crate) broker: &'a FakeBroker,
}

impl Mqtt<'_> {
    /// Somebody publishes `payload` to `topic` (a command to one of the program's
    /// entities), and everything reacts.
    pub async fn publish(&self, topic: &str, payload: &str) {
        self.run.record(format!("mqtt publish {topic} = {payload}"));
        self.broker.publish(Publish::text(topic, payload));
        self.run.settle().await;
    }

    /// Another client publishes `payload` to `topic` and the broker keeps it (a status or a
    /// last will that another program leaves), and everything reacts.
    pub async fn publish_retained(&self, topic: &str, payload: &str) {
        self.run
            .record(format!("mqtt publish {topic} = {payload}  [retained]"));
        self.broker
            .publish(Publish::text(topic, payload).retain(true));
        self.run.settle().await;
    }

    /// The retained message of `topic` as text, if there is one. What an entity shows.
    #[must_use]
    pub fn retained(&self, topic: &str) -> Option<String> {
        self.broker
            .retained(topic)
            .map(|message| String::from_utf8_lossy(&message.payload).into_owned())
    }

    /// The retained message of `topic` as JSON (the discovery config, the attributes).
    #[must_use]
    pub fn retained_json(&self, topic: &str) -> Option<Value> {
        self.broker.retained_json(topic)
    }

    /// The program published `payload` to `topic`, and the test has now seen it. Takes the
    /// oldest message on that topic with that payload that was not checked.
    ///
    /// ```text
    /// a message was not published (+7s into the scenario)
    ///   expected: a message on `hall/mode/state` with the payload `Off`
    ///   happened: other messages on that topic, not yet checked:
    ///     1. hall/mode/state = Auto   (at +3ms)
    /// ```
    ///
    /// # Panics
    ///
    /// If there is no such message.
    #[track_caller]
    pub fn expect_published(&self, topic: &str, payload: &str) {
        self.run.sync();
        let found = {
            let mut inbox = self.run.pub_inbox.borrow_mut();
            inbox
                .iter_mut()
                .find(|m| {
                    !m.claimed
                        && m.message.topic == topic
                        && m.message.payload == payload.as_bytes()
                })
                .map(|m| m.claimed = true)
                .is_some()
        };
        if found {
            return;
        }
        let same: Vec<String> = self
            .run
            .pub_inbox
            .borrow()
            .iter()
            .filter(|m| !m.claimed && m.message.topic == topic)
            .map(Published::text)
            .collect();
        let mut body = vec![format!(
            "expected: a message on `{topic}` with the payload `{payload}`"
        )];
        if same.is_empty() {
            body.push("happened: no message on that topic that was not checked".to_owned());
        } else {
            body.push("happened: other messages on that topic, not yet checked:".to_owned());
            body.extend(numbered(same.into_iter()));
        }
        self.run.fail("a message was not published", body);
    }

    /// The program has published nothing, not retained, that the test has not checked: no
    /// event is left over. (`finish` checks this at the end too.)
    ///
    /// # Panics
    ///
    /// If something was.
    #[track_caller]
    pub fn expect_no_publish(&self) {
        self.run.sync();
        let left = self.run.unclaimed_messages();
        if !left.is_empty() {
            let mut body = vec!["expected: no message that was not checked".to_owned()];
            body.push("happened (not retained, not yet checked):".to_owned());
            body.extend(numbered(left.into_iter()));
            self.run.fail("the program published a message", body);
        }
    }

    /// The program has published nothing at all (retained or not) under `prefix` that the
    /// test has not checked. Useful for "a dry run publishes no state".
    ///
    /// # Panics
    ///
    /// If something was.
    #[track_caller]
    pub fn expect_no_publish_under(&self, prefix: &str) {
        self.run.sync();
        let left: Vec<String> = self
            .run
            .pub_inbox
            .borrow()
            .iter()
            .filter(|m| !m.claimed && m.message.topic.starts_with(prefix))
            .map(Published::text)
            .collect();
        if !left.is_empty() {
            let mut body = vec![format!(
                "expected: no message under `{prefix}` that was not checked"
            )];
            body.push("happened:".to_owned());
            body.extend(numbered(left.into_iter()));
            self.run.fail("the program published a message", body);
        }
    }

    /// Forgets what the program has published so far, retained or not: the next
    /// `expect_published` looks only at what comes after. For a test that is about what
    /// one step publishes and not about the start.
    pub fn discard_published(&self) {
        self.run.sync();
        self.run.pub_inbox.borrow_mut().clear();
    }

    /// Home Assistant restarts, as its MQTT integration shows it: `offline` (its will) and
    /// then `online` (its birth message) on `homeassistant/status`. The retained messages
    /// stay. A program that owns entities publishes its configs and states again; read them
    /// with [`take_published_json`](Self::take_published_json) and
    /// [`expect_published`](Self::expect_published). Returns when everything has settled.
    pub async fn restart_home_assistant(&self) {
        self.run
            .record("Home Assistant restarts (MQTT status: offline, online)".to_owned());
        self.broker.home_assistant_restarts();
        self.run.settle().await;
    }

    /// The program published a JSON message to `topic` that the test has not checked, retained
    /// or not (a discovery config, for one), and the test takes it: the oldest such message.
    /// Returns the JSON.
    ///
    /// # Panics
    ///
    /// If there is no such message, or it is not JSON.
    #[track_caller]
    pub fn take_published_json(&self, topic: &str) -> Value {
        self.run.sync();
        let found = {
            let mut inbox = self.run.pub_inbox.borrow_mut();
            inbox
                .iter_mut()
                .find(|m| !m.claimed && m.message.topic == topic)
                .map(|m| {
                    m.claimed = true;
                    m.message.payload.clone()
                })
        };
        match found.map(|payload| serde_json::from_slice::<Value>(&payload)) {
            Some(Ok(value)) => value,
            Some(Err(error)) => self.run.fail(
                "a message was not JSON",
                vec![
                    format!("expected: JSON on `{topic}`"),
                    format!("happened: {error}"),
                ],
            ),
            None => self.run.fail(
                "a message was not published",
                vec![
                    format!("expected: a message on `{topic}`"),
                    "happened: no message on that topic that was not checked".to_owned(),
                ],
            ),
        }
    }

    /// The broker restarts: every connection ends, and the program connects again. The
    /// messages that were not retained are gone, and the retained ones are kept or
    /// forgotten as chosen. Returns when the program is connected again and settled.
    pub async fn restart_broker(&self, retained: Retained) {
        self.run.record(format!(
            "the broker restarts ({})",
            match retained {
                Retained::Keep => "keeps retained messages",
                Retained::Forget => "forgets retained messages",
            }
        ));
        let from = self.run.lines.with(|lines| lines.len());
        if retained == Retained::Forget {
            self.broker.forget_retained();
        }
        self.broker.drop_connection();
        self.run
            .waiting(
                "the program to connect to the broker again",
                self.broker.wait_until_connected(),
            )
            .await;
        self.run.settle().await;
        self.run.claim_warnings(from, "no MQTT connection");
    }

    /// The fake broker itself, for what the kit does not cover.
    #[must_use]
    pub fn fake_broker(&self) -> &FakeBroker {
        self.broker
    }
}
