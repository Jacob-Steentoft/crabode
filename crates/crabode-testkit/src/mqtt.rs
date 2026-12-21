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
//!
//! # Addressing the program's entities
//!
//! [`Mqtt::command`] sends a command to an entity by its handle, [`Mqtt::state_of`] reads what it
//! shows, and [`Mqtt::config_of`] its discovery config; the topics come from the config that the
//! program announced, so a test never writes `"{node}/{id}/set"` by hand. [`Mqtt::publish`] and
//! [`Mqtt::retained`] are the same by topic, for a message that is not an entity's own, and
//! [`Mqtt::discovered`] finds a config by platform and object id. A handle is any [`Owned`]
//! (every handle of `crabode_mqtt::entities`).
//!
//! # Restarts
//!
//! [`Mqtt::restart_home_assistant`] plays Home Assistant's MQTT integration saying `offline` and then
//! `online` on `homeassistant/status`; a program that owns entities has to publish its discovery
//! configs and states again, which a test reads with [`Mqtt::take_published_json`] and
//! [`Mqtt::expect_published`]. [`Mqtt::restart_broker`] ends every connection, and the retained
//! messages are kept or forgotten as chosen ([`Retained`]).
//!
//! ```
//! # use crabode_runtime::{Ha, runtime::BoxError};
//! # use crabode::testkit::Scenario;
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let run = Scenario::new()
//!     .with_mqtt("hall-automations")
//!     .automation("hall_mode", |ha: Ha| async move {
//!         let select = ha.mqtt()?.select("hall_mode", ["Auto", "Off"]).declare().await?;
//!         select.set("Auto").await?;
//!         Ok::<(), BoxError>(())
//!     })
//!     .start()
//!     .await;
//! run.mqtt().discard_published();
//!
//! run.mqtt().restart_home_assistant().await;
//!
//! let config = run.mqtt().take_published_json("homeassistant/select/hall_mode/config");
//! assert_eq!(config["options"][1], "Off");
//! run.mqtt().expect_published("hall-automations/hall_mode/state", "Auto");
//! run.finish().await;
//! # });
//! ```

use std::time::Duration;

use crabode_mqtt::Publish;
use crabode_mqtt::testing::FakeBroker;
use serde_json::Value;

use crate::Run;
use crate::expect::numbered;
use crate::format::elapsed;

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
    /// The broker, from the test's side.
    ///
    /// # Panics
    ///
    /// If the scenario has no broker ([`Scenario::with_mqtt`](crate::Scenario::with_mqtt)).
    #[must_use]
    #[track_caller]
    #[expect(clippy::expect_used)]
    pub fn mqtt(&self) -> Mqtt<'_> {
        let (broker, _) = self
            .broker
            .as_ref()
            .expect("a scenario with `.with_mqtt(..)`");
        Mqtt { run: self, broker }
    }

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

/// A handle of an entity that the program owns, as a test addresses it.
///
/// By what it is, not by a topic written out: see [`Mqtt::command`]. The entity was declared with
/// [`Ha::mqtt`](crabode_runtime::Ha::mqtt). Implemented for the handles of `crabode_mqtt::entities`
/// except [`RawEntity`](crabode_mqtt::entities::RawEntity),
/// [`DeviceTrigger`](crabode_mqtt::entities::DeviceTrigger) and
/// [`TagScanner`](crabode_mqtt::entities::TagScanner): they have no state or command topic of
/// their own to address, so a test reads and sends their topics with [`Mqtt::retained`] and
/// [`Mqtt::publish`].
pub trait Owned {
    /// The discovery platform of the entity: `select`, `sensor`, `switch`, ...
    fn component(&self) -> &'static str;

    /// The object id the entity was declared with.
    fn object_id(&self) -> &str;

    /// What the handle's `discovery_topic()` returns: where the broker holds the entity's config.
    fn discovery_topic(&self) -> &str;
}

macro_rules! owned {
    ($($handle:ident => $component:literal),+ $(,)?) => {$(
        impl Owned for crabode_mqtt::entities::$handle {
            fn component(&self) -> &'static str {
                $component
            }

            fn object_id(&self) -> &str {
                crabode_mqtt::entities::$handle::object_id(self)
            }

            fn discovery_topic(&self) -> &str {
                crabode_mqtt::entities::$handle::discovery_topic(self)
            }
        }
    )+};
}

owned! {
    AlarmControlPanel => "alarm_control_panel", BinarySensor => "binary_sensor", Button => "button",
    Camera => "camera", Climate => "climate", Cover => "cover", DeviceTracker => "device_tracker",
    Event => "event", Fan => "fan", Humidifier => "humidifier", Image => "image", InfraredEmitter => "infrared", InfraredReceiver => "infrared",
    LawnMower => "lawn_mower", Light => "light", Lock => "lock", Notify => "notify",
    Number => "number", Scene => "scene", Select => "select", Sensor => "sensor",
    Siren => "siren", Switch => "switch", Text => "text", Update => "update",
    Vacuum => "vacuum", Valve => "valve", WaterHeater => "water_heater",
}

/// The broker, from the test's side. Get it with [`Run::mqtt`].
///
/// ```
/// # use crabode_runtime::{Ha, runtime::BoxError};
/// # use crabode::testkit::Scenario;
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

impl<'a> Mqtt<'a> {
    /// Somebody publishes `payload` to `topic` (a command to one of the program's
    /// entities), and everything reacts. Home Assistant hears it too: its `mqtt` triggers that
    /// match fire.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The change is made when the future is first polled, before it waits for
    /// anything; dropping it only skips the settle, and the next method that looks picks up
    /// what happened.
    pub async fn publish(&self, topic: &str, payload: &str) {
        self.run.record(format!("mqtt publish {topic} = {payload}"));
        self.broker.publish(Publish::text(topic, payload));
        let _ = self.run.fake_home_assistant().receive_mqtt(topic, payload);
        self.run.settle().await;
    }

    /// The discovery config of the entity `object_id` of `component` (`select`, `sensor`, ...),
    /// as Home Assistant reads it, or `None` when there is none. See
    /// [`FakeBroker::discovered`].
    #[must_use]
    pub fn discovered(&self, component: &str, object_id: &str) -> Option<Value> {
        self.broker.discovered(component, object_id)
    }

    /// The discovery config of this entity, or `None` when the program has not announced it.
    #[must_use]
    pub fn config_of(&self, entity: &impl Owned) -> Option<Value> {
        self.broker.discovered_at(entity.discovery_topic())
    }

    /// What this entity shows: the retained message on its state topic, as text. `None` when
    /// nothing was published there yet.
    ///
    /// # Panics
    ///
    /// If the entity was not announced, or has no single state topic (a climate has several:
    /// read those with [`retained`](Self::retained)).
    #[must_use]
    #[track_caller]
    pub fn state_of(&self, entity: &impl Owned) -> Option<String> {
        let topic = self.topic_of(entity, "state_topic");
        self.retained(&topic)
    }

    /// Somebody, as Home Assistant does, sends `payload` to the command topic of this entity,
    /// and everything reacts.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError};
    /// # use crabode::testkit::Scenario;
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// # use std::sync::{Arc, Mutex};
    /// # let handle = Arc::new(Mutex::new(None));
    /// # let slot = Arc::clone(&handle);
    /// let run = Scenario::new()
    ///     .with_mqtt("hall-automations")
    ///     .automation("hall_mode", move |ha: Ha| {
    ///         let slot = Arc::clone(&slot);
    ///         async move {
    ///             let select = ha.mqtt()?.select("hall_mode", ["Auto", "Off"]).declare().await?;
    ///             select.set("Auto").await?;
    ///             *slot.lock().unwrap() = Some(select.clone());
    ///             let chosen = select.commands().next().await.ok_or("MQTT closed")??;
    ///             select.set(&chosen).await?;
    ///             Ok::<(), BoxError>(())
    ///         }
    ///     })
    ///     .start()
    ///     .await;
    /// # let select = handle.lock().unwrap().take().unwrap();
    /// run.mqtt().command(&select, "Off").await;
    /// assert_eq!(run.mqtt().state_of(&select).as_deref(), Some("Off"));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// If the entity was not announced, or has no single command topic (a climate has one per
    /// setting: use [`publish`](Self::publish)).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The command is sent when the future is first polled, before it waits;
    /// dropping it only skips the settle.
    pub async fn command(&self, entity: &impl Owned, payload: &str) {
        let topic = self.topic_of(entity, "command_topic");
        self.publish(&topic, payload).await;
    }

    /// What the entity `object_id` of `component` shows, like [`state_of`](Self::state_of), for an
    /// entity whose handle the test cannot reach (one the automation makes for itself). Found
    /// as [`discovered`](Self::discovered) finds it.
    ///
    /// # Panics
    ///
    /// As [`state_of`](Self::state_of), and when several entities match: give the handle then.
    #[must_use]
    #[track_caller]
    pub fn state_by_id(&self, component: &str, object_id: &str) -> Option<String> {
        let config = self.broker.discovered(component, object_id);
        let topic = self.topic_in(config, component, object_id, "state_topic");
        self.retained(&topic)
    }

    /// Sends `payload` to the command topic of the entity `object_id` of `component`, like
    /// [`command`](Self::command), for an entity whose handle the test cannot reach (one the
    /// automation makes for itself, one per room for example), and everything reacts.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError};
    /// # use crabode::testkit::Scenario;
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
    /// run.mqtt().command_by_id("select", "hall_mode", "Off").await;
    /// assert_eq!(run.mqtt().state_by_id("select", "hall_mode").as_deref(), Some("Off"));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// As [`command`](Self::command), and when several entities match: give the handle then.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, as [`command`](Self::command).
    pub async fn command_by_id(&self, component: &str, object_id: &str, payload: &str) {
        let config = self.broker.discovered(component, object_id);
        let topic = self.topic_in(config, component, object_id, "command_topic");
        self.publish(&topic, payload).await;
    }

    #[track_caller]
    fn topic_of(&self, entity: &impl Owned, key: &str) -> String {
        let config = self.broker.discovered_at(entity.discovery_topic());
        self.topic_in(config, entity.component(), entity.object_id(), key)
    }

    #[track_caller]
    fn topic_in(
        &self,
        config: Option<Value>,
        component: &str,
        object_id: &str,
        key: &str,
    ) -> String {
        let Some(config) = config else {
            self.run.fail(
                "the entity was not announced",
                vec![
                    format!("expected: a discovery config for {component} `{object_id}`"),
                    "happened: the broker has none (the program did not declare it, or is in dry-run mode)".to_owned(),
                ],
            );
        };
        if let Some(topic) = config.get(key).and_then(Value::as_str) {
            return topic.to_owned();
        }
        let topics: Vec<&str> = config
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(name, _)| name.ends_with("_topic"))
            .map(|(name, _)| name.as_str())
            .collect();
        self.run.fail(
            "the entity has no such topic",
            vec![
                format!("expected: `{key}` in the config of {component} `{object_id}`"),
                format!("happened: its topics are {}", topics.join(", ")),
            ],
        )
    }

    /// Another client publishes `payload` to `topic` and the broker keeps it (a status or a
    /// last will that another program leaves), and everything reacts. Home Assistant's `mqtt`
    /// triggers that match fire.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The change is made when the future is first polled, before it waits for
    /// anything; dropping it only skips the settle, and the next method that looks picks up
    /// what happened.
    pub async fn publish_retained(&self, topic: &str, payload: &str) {
        self.run
            .record(format!("mqtt publish {topic} = {payload}  [retained]"));
        self.broker
            .publish(Publish::text(topic, payload).retain(true));
        let _ = self.run.fake_home_assistant().receive_mqtt(topic, payload);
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
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Home Assistant's restart is announced when the future is first polled;
    /// dropping it only skips the settle.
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
    ///
    /// # Cancel safety
    ///
    /// Not cancel safe for the end check. The broker restarts when the future is first polled;
    /// if it is dropped while waiting, the program still connects again by itself, but the
    /// warning about the lost connection is not taken for the test.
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
    pub fn fake_broker(&self) -> &'a FakeBroker {
        self.broker
    }
}
