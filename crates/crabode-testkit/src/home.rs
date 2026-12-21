//! What a test does to the home: states, devices, the connection, restarts, triggers, events,
//! refused calls and templates. These are methods of [`Run`]; each settles.
//!
//! # States
//!
//! [`set`](Run::set) changes an entity to show something (typed, as in
//! [`show`](crate::show)); [`set_together`](Run::set_together) and [`set_all`](Run::set_all)
//! change several in the same instant. [`state`](Run::state) and
//! [`attribute`](Run::attribute) read what the fake home shows.
//!
//! **When order and atomicity matter.** Everything in one `set_all` or `set_together` reaches the
//! automation as one update, applied in the order given. An automation that waits for "all lamps off"
//! sees the moment when the last one went off and never a state with some of them on; with a `set` per
//! lamp it would see each step in between. An entity that is listed twice ends with the last state, and
//! one that goes on and off again within the same update is a pulse that the automation never sees
//! as on. Use one `set` per entity when the steps in between are the point of the test.
//!
//! ```
//! use crabode_runtime::entity::Light;
//! use crabode::testkit::{Scenario, off, on};
//!
//! const HALL: Light = Light::new("light.hall");
//! const KITCHEN: Light = Light::new("light.kitchen");
//! const PORCH: Light = Light::new("light.porch");
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let lamps = [HALL, KITCHEN, PORCH];
//! let run = Scenario::new().states_from(lamps.map(|lamp| (lamp, on()))).start().await;
//! run.set_all(lamps.map(|lamp| (lamp, off()))).await;   // one update, all three
//! assert_eq!(run.state(PORCH), "off");
//! run.finish().await;
//! # });
//! ```
//!
//! # The connection and restarts
//!
//! [`lose_connection`](Run::lose_connection) breaks the connection and returns when the program is
//! back. For "Home Assistant is away for an hour" use [`break_connection`](Run::break_connection),
//! which also refuses new connections, `advance` (the program backs off and fails again and again, as
//! it does for real) and [`restore_connection`](Run::restore_connection), which waits for the fresh
//! start. The runtime's own warnings about the outage are taken for the test. What changed in Home
//! Assistant meanwhile (`set` still works) is seen as the state of the world after the restore, not as
//! changes.
//!
//! [`restart_home_assistant`](Run::restart_home_assistant),
//! [`home_assistant_running`](Run::home_assistant_running) and
//! [`integration_loaded`](Run::integration_loaded) play a restart in steps: the entities are shown as
//! unavailable until their integration loads. [`restart_program`](Run::restart_program) stops the
//! program cleanly and starts it again against the same Home Assistant, store and broker.
//!
//! ```
//! use std::time::Duration;
//! use crabode_runtime::{Ha, entity::BinarySensor, runtime::BoxError};
//! use crabode::testkit::{Scenario, off};
//!
//! const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let run = Scenario::new()
//!     .state(MOTION, off())
//!     .automation("watcher", |ha: Ha| async move {
//!         ha.wait_until(MOTION.on()).await;
//!         Ok::<(), BoxError>(())
//!     })
//!     .start()
//!     .await;
//! run.break_connection().await;
//! run.advance(Duration::from_secs(3600)).await;   // away for an hour
//! run.restore_connection().await;                 // back; the automation has started again
//! run.restart_home_assistant([MOTION]).await;     // MOTION is only restored
//! run.home_assistant_running().await;
//! run.integration_loaded(MOTION).await;           // it shows its real state again
//! run.expect_no_warnings();
//! run.finish().await;
//! # });
//! ```
//!
//! # Triggers and events
//!
//! The fake Home Assistant fires `state`, `numeric_state`, `event`, `tag`, `time` and
//! `time_pattern` triggers by itself, as Home Assistant does: when a test [`set`](Run::set)s a
//! state or fires an event, and when the clock comes to their time. [`webhook`](Run::webhook) and
//! [`mqtt_message`](Run::mqtt_message) are a request and a message from outside, for `webhook` and
//! `mqtt` triggers. Any other trigger (a `template`, `sun`, `zone`, `calendar` or device trigger,
//! …) the test fires itself with [`fire_trigger`](Run::fire_trigger), giving what Home Assistant
//! would put in the variable `trigger` (`fire_trigger_at_all` for any subscriber), and
//! [`fire_event`](Run::fire_event) fires an event for `subscribe_events` and the event triggers. A trigger that reaches nobody
//! fails the test and lists what is subscribed (a test that fires at nothing checks nothing); an event
//! nobody listens to does not, because an event is a broadcast. Use
//! [`waiting_for_triggers`](crate::Scenario::waiting_for_triggers) so that the automations have
//! subscribed before the test starts, and wait for the reconnect before firing again after a break:
//! the old subscriptions end with the connection.
//!
//! # Refused calls
//!
//! [`refuse_next_call`](Run::refuse_next_call) makes Home Assistant answer the next service call,
//! whichever it is, with an error; `refuse_next_call_with` picks the code and message;
//! [`refuse_next_service`](Run::refuse_next_service) refuses the next call of one service and lets
//! the others pass. Each refusal is used once, in the order made. The refused call **still counts as a
//! call**: the test must `expect_call` it, and nothing in the home changes because of it. A refusal
//! that no call used is reported by `finish`.
//!
//! ```
//! use crabode_runtime::{Ha, entity::{BinarySensor, Light}, runtime::BoxError, service::ServiceCall};
//! use crabode::testkit::{Scenario, off, on};
//!
//! const MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
//! const PORCH: Light = Light::new("light.porch");
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let run = Scenario::new()
//!     .state(MOTION, off())
//!     .state(PORCH, off())
//!     .devices_obey()
//!     .automation("porch", |ha: Ha| async move {
//!         ha.wait_until(MOTION.on()).await;
//!         if let Err(error) = ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await {
//!             tracing::warn!(%error, "the porch light did not turn on");
//!         }
//!         Ok::<(), BoxError>(())
//!     })
//!     .start()
//!     .await;
//! run.refuse_next_service_with("light.turn_on", "home_assistant_error", "the lamp is unplugged");
//! run.set(MOTION, on()).await;
//! run.expect_call(&ServiceCall::new("light", "turn_on").target(PORCH));  // it arrived, and failed
//! assert_eq!(run.state(PORCH), "off");
//! run.expect_warning("the lamp is unplugged");
//! run.finish().await;
//! # });
//! ```
//!
//! # Templates and the store
//!
//! [`render_template_as`](Run::render_template_as) and [`fail_template`](Run::fail_template) say
//! what a template renders to from now on (before the start:
//! [`Scenario::renders`](crate::Scenario::renders)); the fake renders plain text as it is, and any
//! other template it was not told about fails. [`remembered`](Run::remembered) reads what an
//! automation kept in the store.
//!
//! # The fakes
//!
//! [`fake_home_assistant`](Run::fake_home_assistant) returns the fake for what the kit does not
//! cover. What a test does through it directly does not settle by itself: follow it with
//! [`settle`](Run::settle). Calls that go through the fake's own recording bypass the kit's
//! bookkeeping, so do not mix the two for the same thing.
#![expect(clippy::expect_used, clippy::panic)]

use std::future::Future;

use crabode_runtime::Store;
use crabode_runtime::entity::Entity;
use crabode_runtime::state::RawState;
use crabode_runtime::testing::{Batch, FakeHa};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::time::Instant;

use crate::expect::numbered;
use crate::run::Run;
use crate::show::Show;
use crate::time::Journal;

impl Run {
    /// An entity changes to show this. Replaces its attributes. Settles.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The change is made when the future is first polled, before it waits for
    /// anything; dropping it only skips the settle, and the next method that looks picks up
    /// what happened.
    pub async fn set<E: Entity>(&self, entity: E, shown: impl Show<E>) {
        let (state, attributes) = shown.into_state();
        self.record(format!("set {} = {state}", entity.id()));
        self.fake
            .set_state(entity, &state, Value::Object(attributes));
        self.settle().await;
    }

    /// Several entities change in the same instant (one message to the automation, as when a
    /// bridge reports a whole room). Settles.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The change is made when the future is first polled, before it waits for
    /// anything; dropping it only skips the settle, and the next method that looks picks up
    /// what happened.
    pub async fn set_together(&self, changes: impl FnOnce(&mut Changes<'_, '_>)) {
        self.record("set together:".to_owned());
        self.fake.batch(|batch| {
            changes(&mut Changes {
                batch,
                journal: &self.journal,
                start: self.start,
            });
        });
        self.settle().await;
    }

    /// What an entity shows now.
    ///
    /// # Panics
    ///
    /// If the fake home has no such entity.
    #[must_use]
    #[track_caller]
    pub fn raw_state(&self, entity: impl Entity) -> RawState {
        match self.fake.state(entity) {
            Some(state) => state,
            None => panic!("the fake home has no entity {}", entity.id()),
        }
    }

    /// The state text of an entity: `on`, `21.5`, `unavailable`.
    ///
    /// # Panics
    ///
    /// If the fake home has no such entity.
    #[must_use]
    #[track_caller]
    pub fn state(&self, entity: impl Entity) -> String {
        self.raw_state(entity).state
    }

    /// One attribute of an entity, read as a `T`.
    ///
    /// # Panics
    ///
    /// If the fake home has no such entity.
    #[must_use]
    #[track_caller]
    pub fn attribute<T: DeserializeOwned>(&self, entity: impl Entity, key: &str) -> Option<T> {
        self.raw_state(entity).attr(key)
    }

    /// The entity stops obeying: it is reachable but does not do what it is told (needs
    /// [`Scenario::devices_obey`](crate::Scenario::devices_obey)).
    pub fn stop_obeying(&self, entity: impl Entity) {
        self.record(format!("{} stops obeying commands", entity.id()));
        self.faults.deafen(entity.id());
    }

    /// The entity obeys commands again.
    pub fn obey_again(&self, entity: impl Entity) {
        self.record(format!("{} obeys commands again", entity.id()));
        self.faults.hear(entity.id());
    }

    /// The connection to Home Assistant breaks. Returns when the program is connected again
    /// (the paused clock runs through the backoff) and settled.
    ///
    /// # Cancel safety
    ///
    /// Not cancel safe for the end check. The connection is broken when the future is first
    /// polled; if it is dropped while waiting, the program still reconnects by itself, but the
    /// runtime's warning about that break is not taken for the test, so `finish` reports it
    /// unless the test mentions it.
    pub async fn lose_connection(&self) {
        self.record("the connection to Home Assistant breaks".to_owned());
        let from = self.lines.with(|lines| lines.len());
        self.fake.drop_connection();
        self.waiting(
            "the program to connect to Home Assistant again",
            self.fake.wait_until_subscribed(),
        )
        .await;
        self.settle().await;
        self.claim_warnings(from, "generation ended");
    }

    /// Home Assistant restarts: the connection ends, and until
    /// [`home_assistant_running`](Self::home_assistant_running) it is starting. The
    /// `restoring` entities are only restored from the registry (shown as unavailable)
    /// until [`integration_loaded`](Self::integration_loaded).
    ///
    /// # Cancel safety
    ///
    /// Not cancel safe for the end check. Home Assistant restarts when the future is first
    /// polled; if it is dropped before it ends, the warning about the connection that ended is
    /// not taken for the test, and `finish` reports it.
    pub async fn restart_home_assistant(&self, restoring: impl IntoIterator<Item = impl Entity>) {
        self.record("Home Assistant restarts".to_owned());
        let from = self.lines.with(|lines| lines.len());
        self.fake.restart();
        for entity in restoring {
            self.fake.mark_restored(entity);
        }
        self.settle().await;
        self.claim_warnings(from, "generation ended");
    }

    /// Home Assistant says it is running; waits until the program has subscribed again.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Home Assistant is running when the future is first polled; dropping it only
    /// skips the wait for the program to subscribe again and the settle.
    pub async fn home_assistant_running(&self) {
        self.record("Home Assistant is running".to_owned());
        self.fake.set_core_state("RUNNING");
        self.fake
            .fire_event("homeassistant_started", serde_json::json!({}));
        self.waiting(
            "the program to subscribe again once Home Assistant is running",
            self.fake.wait_until_subscribed(),
        )
        .await;
        self.settle().await;
    }

    /// The integration of a restored entity has loaded: it now shows its real state.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The change is made when the future is first polled, before it waits for
    /// anything; dropping it only skips the settle, and the next method that looks picks up
    /// what happened.
    pub async fn integration_loaded(&self, entity: impl Entity) {
        self.record(format!("{} has loaded", entity.id()));
        self.fake.load(entity);
        self.settle().await;
    }

    /// The fake Home Assistant itself, for what the kit does not cover. Calls that go
    /// through it (`take_calls`, `expect_call` of the fake) bypass the kit's bookkeeping, and
    /// its `on_call` replaces the kit's own handler (`devices_obey`, `home_reacts`). What it
    /// changes does not settle by itself: follow it with [`settle`](Self::settle).
    #[must_use]
    pub fn fake_home_assistant(&self) -> &FakeHa {
        &self.fake
    }

    /// The store the automations share.
    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// What automation `name` has kept under `key`.
    ///
    /// # Panics
    ///
    /// If the store cannot be read.
    #[must_use]
    #[track_caller]
    pub fn remembered<T: DeserializeOwned>(&self, name: &str, key: &str) -> Option<T> {
        self.store.scoped(name).get(key).expect("a readable store")
    }
}

impl Run {
    // ---- templates ----

    /// What `template` renders to from now on; automations that follow it get the new result.
    /// See [`Scenario::renders`](crate::Scenario::renders).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The change is made when the future is first polled, before it waits for
    /// anything; dropping it only skips the settle, and the next method that looks picks up
    /// what happened.
    pub async fn render_template_as(&self, template: &str, result: Value) {
        self.record(format!("template {template} renders {result}"));
        self.fake.render_template_as(template, result);
        self.settle().await;
    }

    /// `template` fails to render with `error` from now on: [`Ha::render_template`](crabode_runtime::Ha::render_template) returns a
    /// `template_error`.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The change is made when the future is first polled, before it waits for
    /// anything; dropping it only skips the settle, and the next method that looks picks up
    /// what happened.
    pub async fn fail_template(&self, template: &str, error: &str) {
        self.record(format!("template {template} fails: {error}"));
        self.fake.fail_template(template, error);
        self.settle().await;
    }
}

/// Several changes in the same instant. See [`Run::set_together`].
pub struct Changes<'a, 'b> {
    batch: &'a mut Batch<'b>,
    journal: &'a Journal,
    start: Instant,
}

impl std::fmt::Debug for Changes<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Changes")
            .field("start", &self.start)
            .finish_non_exhaustive()
    }
}

impl Changes<'_, '_> {
    /// Many of the changes, from an iterator of `(entity, state)`, applied in the order given.
    /// See [`Run::set_all`] for when the order matters.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The change is made when the future is first polled, before it waits for
    /// anything; dropping it only skips the settle, and the next method that looks picks up
    /// what happened.
    pub fn set_all<E: Entity, S: Show<E>>(
        &mut self,
        states: impl IntoIterator<Item = (E, S)>,
    ) -> &mut Self {
        for (entity, shown) in states {
            self.set(entity, shown);
        }
        self
    }

    /// One of the changes.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The change is made when the future is first polled, before it waits for
    /// anything; dropping it only skips the settle, and the next method that looks picks up
    /// what happened.
    pub fn set<E: Entity>(&mut self, entity: E, shown: impl Show<E>) -> &mut Self {
        let (state, attributes) = shown.into_state();
        self.journal
            .push(self.start.elapsed(), format!("  {} = {state}", entity.id()));
        self.batch
            .set_state(entity, &state, Value::Object(attributes));
        self
    }
}

/// The error code of a refused call when the test names none: what Home Assistant answers when
/// a service fails.
const REFUSED_CODE: &str = "home_assistant_error";
/// The message of a refused call when the test names none.
const REFUSED_MESSAGE: &str = "refused by the test: the device did not answer";

impl Run {
    // ---- triggers and events ----

    /// Home Assistant fires a trigger at the automations that subscribed to `config` (with
    /// `Ha::triggers`), and everything settles. `config` is the trigger as the automation
    /// subscribed to it; `trigger` is what Home Assistant puts in the variable `trigger`
    /// (`platform`, `entity_id`, `description`, ...).
    ///
    /// The trigger is delivered when this is **called**, so that a failure points at the
    /// test line; the returned future only settles, and must be awaited.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError, entity::{Light, MediaPlayer}, service::ServiceCall};
    /// # use crabode::testkit::{Scenario, standby};
    /// # use serde_json::json;
    /// # const TV: MediaPlayer = MediaPlayer::new("media_player.living_room_tv");
    /// # const LAMP: Light = Light::new("light.living_room_lamp");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let subscribed = json!({"trigger": "device", "entity_id": "media_player.living_room_tv"});
    /// let config = subscribed.clone();
    /// let run = Scenario::new()
    ///     .state(TV, standby())
    ///     .automation("tv_wakes_the_lamp", move |ha: Ha| {
    ///         let config = config.clone();
    ///         async move {
    ///             let mut asked = ha.triggers(config).await?;
    ///             asked.next().await?;
    ///             ha.call(&ServiceCall::new("light", "turn_on").target(LAMP)).await?;
    ///             Ok::<(), BoxError>(())
    ///         }
    ///     })
    ///     .waiting_for_triggers(1)
    ///     .start()
    ///     .await;
    /// run.fire_trigger(subscribed, json!({"platform": "device", "description": "turn on"})).await;
    /// run.expect_call(&ServiceCall::new("light", "turn_on").target(LAMP));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// If no automation is subscribed to `config`, the test fails and lists what is
    /// subscribed: a trigger that goes nowhere is a test that checks nothing. After a
    /// connection was lost, the automations subscribe again by themselves; wait for that
    /// (`restore_connection`, `lose_connection`) before firing.
    ///
    /// # Panics
    ///
    /// If nobody is subscribed to `config`.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The trigger is delivered when this is called, not when the future is
    /// polled; dropping the future only skips the settle.
    #[track_caller]
    pub fn fire_trigger(
        &self,
        config: impl Serialize,
        trigger: Value,
    ) -> impl Future<Output = ()> + '_ {
        let config = serde_json::to_value(config).unwrap_or(Value::Null);
        self.record(format!("fire trigger {config}: {trigger}"));
        let reached = self.fake.fire_trigger(&config, trigger);
        if reached == 0 {
            let subscribed: Vec<String> = self
                .fake
                .trigger_subscriptions()
                .into_iter()
                .map(|subscription| subscription.config.to_string())
                .collect();
            let mut body = vec![format!(
                "expected: an automation subscribed to the trigger {config}"
            )];
            if subscribed.is_empty() {
                body.push("happened: no automation is subscribed to any trigger".to_owned());
            } else {
                body.push("happened: only these triggers are subscribed:".to_owned());
                body.extend(numbered(subscribed.into_iter()));
            }
            self.fail("the trigger reached nobody", body);
        }
        self.settle()
    }

    /// Home Assistant fires a trigger at every automation that subscribed to any trigger, and
    /// everything settles. See [`fire_trigger`](Self::fire_trigger).
    ///
    /// # Panics
    ///
    /// If no automation is subscribed to any trigger.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The trigger is delivered when this is called, not when the future is
    /// polled; dropping the future only skips the settle.
    #[track_caller]
    pub fn fire_trigger_at_all(&self, trigger: Value) -> impl Future<Output = ()> + '_ {
        self.record(format!("fire trigger at all subscribers: {trigger}"));
        if self.fake.fire_trigger_at_all(trigger) == 0 {
            self.fail(
                "the trigger reached nobody",
                vec![
                    "expected: an automation subscribed to a trigger".to_owned(),
                    "happened: no automation is subscribed to any trigger".to_owned(),
                ],
            );
        }
        self.settle()
    }

    /// A request with this JSON body arrives at the webhook `webhook_id` of Home Assistant, by
    /// `POST`, and everything settles: the automations subscribed to a `webhook` trigger for it
    /// get its firing, as Home Assistant sends it.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError, entity::Light, service::ServiceCall};
    /// # use crabode_runtime::trigger::WebhookTrigger;
    /// # use crabode::testkit::Scenario;
    /// # use serde_json::json;
    /// # const GATE_LIGHT: Light = Light::new("light.garden_gate");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .automation("gate", |ha: Ha| async move {
    ///         let mut opened = ha.triggers(WebhookTrigger::new("garden-gate-7c1e")).await?;
    ///         let firing = opened.next().await?;
    ///         if firing.webhook().and_then(|hook| hook.json()) == Some(&json!({"open": true})) {
    ///             ha.call(&ServiceCall::new("light", "turn_on").target(GATE_LIGHT)).await?;
    ///         }
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .waiting_for_triggers(1)
    ///     .start()
    ///     .await;
    /// run.webhook("garden-gate-7c1e", json!({"open": true})).await;
    /// run.expect_call(&ServiceCall::new("light", "turn_on").target(GATE_LIGHT));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// If no automation is subscribed to a webhook trigger for `webhook_id`.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The request arrives when this is called, not when the future is polled;
    /// dropping the future only skips the settle.
    #[track_caller]
    #[expect(clippy::needless_pass_by_value)]
    pub fn webhook(&self, webhook_id: &str, body: Value) -> impl Future<Output = ()> + '_ {
        self.record(format!("webhook {webhook_id}: {body}"));
        if self.fake.receive_webhook(webhook_id, &body) == 0 {
            self.fail(
                "the webhook reached nobody",
                vec![
                    format!("expected: an automation subscribed to the webhook {webhook_id}"),
                    "happened: no webhook trigger is for it".to_owned(),
                ],
            );
        }
        self.settle()
    }

    /// A message arrives on Home Assistant's MQTT broker, and everything settles: the
    /// automations subscribed to an `mqtt` trigger whose topic and payload match get its firing.
    /// In a scenario `with_mqtt` (feature `mqtt`) that broker is the program's too, and the
    /// message is published there as well, as `run.mqtt().publish` does.
    ///
    /// # Panics
    ///
    /// If the scenario has no broker and no `mqtt` trigger matches.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The message arrives when this is called, not when the future is polled;
    /// dropping the future only skips the settle.
    #[track_caller]
    pub fn mqtt_message(&self, topic: &str, payload: &str) -> impl Future<Output = ()> + '_ {
        self.record(format!("mqtt message {topic} = {payload}"));
        let fired = self.fake.receive_mqtt(topic, payload);
        #[cfg(feature = "mqtt")]
        let on_a_broker = self.broker.as_ref().is_some_and(|(broker, _)| {
            broker.publish(crabode_mqtt::Publish::text(topic, payload));
            true
        });
        #[cfg(not(feature = "mqtt"))]
        let on_a_broker = false;
        if fired == 0 && !on_a_broker {
            self.fail(
                "the MQTT message reached nobody",
                vec![
                    format!("expected: an automation subscribed to an mqtt trigger for {topic}"),
                    "happened: no mqtt trigger matches it, and the scenario has no broker"
                        .to_owned(),
                ],
            );
        }
        self.settle()
    }

    /// Home Assistant fires an event (`subscribe_events` gets it) and everything settles.
    /// Nothing fails if nobody listens to that event type: an event is a broadcast.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError, entity::Light, service::ServiceCall};
    /// # use crabode::testkit::Scenario;
    /// # use serde_json::json;
    /// # const PORCH: Light = Light::new("light.porch");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .automation("doorbell", |ha: Ha| async move {
    ///         let mut events = ha
    ///             .client()
    ///             .subscribe("subscribe_events", json!({"event_type": "porch_doorbell"}))
    ///             .await?;
    ///         events.next().await.transpose()?;
    ///         ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await?;
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.fire_event("porch_doorbell", json!({"times": 2})).await;
    /// run.expect_call(&ServiceCall::new("light", "turn_on").target(PORCH));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The change is made when the future is first polled, before it waits for
    /// anything; dropping it only skips the settle, and the next method that looks picks up
    /// what happened.
    pub async fn fire_event(&self, event_type: &str, data: Value) {
        self.record(format!("fire event {event_type}: {data}"));
        self.fake.fire_event(event_type, data);
        self.settle().await;
    }

    // ---- refused calls ----

    /// Home Assistant answers the next service call, whichever it is, with an error
    /// (`home_assistant_error`). Only the next one: a second call goes through. Calling it
    /// twice refuses the next two.
    ///
    /// The refused call is still a call that arrived: it must be expected with `expect_call`
    /// like any other, and nothing in the home changes because of it (a light stays as it
    /// was, even with `devices_obey`). A refusal that no call ever used is reported by
    /// `finish`, unless the scenario is lenient.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError, entity::{BinarySensor, Light}, service::ServiceCall};
    /// # use crabode::testkit::{Scenario, off, on};
    /// # const MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
    /// # const PORCH: Light = Light::new("light.porch");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .state(MOTION, off())
    ///     .automation("porch", |ha: Ha| async move {
    ///         ha.wait_until(MOTION.on()).await;
    ///         if let Err(error) = ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await {
    ///             tracing::warn!(%error, "the porch light did not turn on");
    ///         }
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.refuse_next_call();
    /// run.set(MOTION, on()).await;
    /// run.expect_call(&ServiceCall::new("light", "turn_on").target(PORCH));
    /// run.expect_warning("did not turn on");
    /// run.finish().await;
    /// # });
    /// ```
    pub fn refuse_next_call(&self) {
        self.refuse(None, REFUSED_CODE, REFUSED_MESSAGE);
    }

    /// Like [`refuse_next_call`](Self::refuse_next_call), with the error code and message that
    /// Home Assistant answers with (`home_assistant_error`, `service_validation_error`,
    /// `not_found`, ...), for a test that reacts to the code.
    pub fn refuse_next_call_with(&self, code: &str, message: &str) {
        self.refuse(None, code, message);
    }

    /// The next call of this service (`"light.turn_on"`) is refused, as with
    /// [`refuse_next_call`](Self::refuse_next_call); calls of other services before it go
    /// through. Several refusals are used in the order they were made, each by the first call
    /// that fits it.
    ///
    /// # Panics
    ///
    /// If `service` is not `domain.service`.
    #[track_caller]
    pub fn refuse_next_service(&self, service: &str) {
        self.refuse_next_service_with(service, REFUSED_CODE, REFUSED_MESSAGE);
    }

    /// [`refuse_next_service`](Self::refuse_next_service) with the error code and message.
    ///
    /// # Panics
    ///
    /// If `service` is not `domain.service`.
    #[track_caller]
    pub fn refuse_next_service_with(&self, service: &str, code: &str, message: &str) {
        assert!(
            service
                .split_once('.')
                .is_some_and(|(domain, name)| !domain.is_empty() && !name.is_empty()),
            "`refuse_next_service` takes `domain.service`, such as `light.turn_on`; got `{service}`"
        );
        self.refuse(Some(service), code, message);
    }

    fn refuse(&self, service: Option<&str>, code: &str, message: &str) {
        self.record(match service {
            Some(service) => format!("Home Assistant will refuse the next {service} ({code})"),
            None => format!("Home Assistant will refuse the next call ({code})"),
        });
        self.refusals.add(service, code, message);
    }

    // ---- the connection ----

    /// The connection to Home Assistant breaks and **stays broken**: new connections are
    /// refused until [`restore_connection`](Self::restore_connection). Returns when the
    /// program has noticed and settled. Time can pass meanwhile (`advance`): the program
    /// waits and tries again, as it does for real, and fails every time.
    ///
    /// The runtime's warnings about it (the generation that ended, the connection that could
    /// not be made) are the kit's doing and are taken for the test when the connection is
    /// restored; any other warning still has to be mentioned.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use crabode_runtime::{Ha, runtime::BoxError, entity::BinarySensor};
    /// # use crabode::testkit::{Scenario, off};
    /// # const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .state(MOTION, off())
    ///     .automation("watcher", |ha: Ha| async move {
    ///         ha.wait_until(MOTION.on()).await;
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.break_connection().await;
    /// run.advance(Duration::from_secs(3600)).await;   // Home Assistant is away for an hour
    /// run.restore_connection().await;                 // back, and the program has started again
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The connection is broken and refused when the future is first polled;
    /// dropping it only skips the settle.
    pub async fn break_connection(&self) {
        self.record("the connection to Home Assistant breaks and stays broken".to_owned());
        self.broken_from.set(
            self.broken_from
                .get()
                .or_else(|| Some(self.lines.with(|lines| lines.len()))),
        );
        self.fake.refuse_connections(true);
        self.fake.drop_connection();
        self.settle().await;
    }

    pub(crate) fn claim_outage_warnings(&self, from: usize) {
        self.claim_warnings(from, "generation ended");
        self.claim_warnings(from, "could not connect to Home Assistant");
        self.claim_warnings(from, "connecting to Home Assistant took too long");
    }

    /// Home Assistant accepts connections again. Waits until the program has connected,
    /// subscribed and started its automations again (the paused clock runs through the
    /// backoff), and settles. See [`break_connection`](Self::break_connection).
    ///
    /// Without a break before it, this only waits for the program to be connected, which it
    /// is: it returns after a settle.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Connections are accepted again when the future is first polled; dropping it
    /// only skips the wait for the program and the settle, and the outage's warnings are then
    /// not taken for the test until the next `restore_connection` or `finish`.
    pub async fn restore_connection(&self) {
        self.record("Home Assistant accepts connections again".to_owned());
        self.fake.refuse_connections(false);
        self.waiting(
            "the program to connect to Home Assistant again",
            self.fake.wait_until_subscribed(),
        )
        .await;
        if self.trigger_subscriptions > 0 {
            self.waiting(
                "the automations to subscribe to their triggers again",
                self.fake
                    .wait_until_trigger_subscriptions(self.trigger_subscriptions),
            )
            .await;
        }
        self.settle().await;
        if let Some(from) = self.broken_from.take() {
            self.claim_outage_warnings(from);
        }
    }

    // ---- many states at once ----

    /// Many entities change in the same instant, from an iterator of `(entity, state)`: the
    /// automation gets one update with all of them, as when a bridge reports a whole room.
    /// Settles. The entities must be of one type and shown with one kind of state; for a mix
    /// use [`set_together`](Self::set_together) (it has `set_all` too).
    ///
    /// **When order and atomicity matter.** Everything in one `set_all` (or `set_together`)
    /// reaches the automation as one frame, applied in the order given. An automation that
    /// waits for "all lamps off" sees the moment when the last one went off and never a state
    /// with some of them on; with a `set` per lamp it would see each step in between. An
    /// entity that is listed twice ends with the last state, and one that goes on and off
    /// again within the same frame is a pulse that the automation never sees as on. Use one
    /// `set` per entity when the steps in between are the point of the test.
    ///
    /// ```
    /// # use crabode_runtime::entity::Light;
    /// # use crabode::testkit::{Scenario, off, on};
    /// # const HALL: Light = Light::new("light.hall");
    /// # const KITCHEN: Light = Light::new("light.kitchen");
    /// # const PORCH: Light = Light::new("light.porch");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let lamps = [HALL, KITCHEN, PORCH];
    /// let run = Scenario::new().states(lamps, on()).start().await;
    /// run.set_all(lamps.map(|lamp| (lamp, off()))).await;
    /// assert_eq!(run.state(KITCHEN), "off");
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. The change is made when the future is first polled, before it waits for
    /// anything; dropping it only skips the settle, and the next method that looks picks up
    /// what happened.
    pub async fn set_all<E: Entity, S: Show<E>>(&self, states: impl IntoIterator<Item = (E, S)>) {
        self.set_together(|changes| {
            changes.set_all(states);
        })
        .await;
    }
}
