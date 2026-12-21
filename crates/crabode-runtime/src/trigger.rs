//! Triggers of Home Assistant as a stream: [`Triggers`], from [`Ha::triggers`](crate::Ha::triggers).
//!
//! Most of what an automation reacts to is a change of a state, and there are the waits and
//! the [`Changes`](crate::live::Changes) for that. Some things are not a state change but
//! something only Home Assistant's own trigger engine knows: a device trigger (`{"trigger":
//! "samsungtv.turn_on", "entity_id": "media_player.tv"}`, "someone asked to turn the TV
//! on"), a `webhook`, an `event`, a `zone` or an `mqtt` trigger. For these, Home Assistant
//! has the WebSocket command `subscribe_trigger`: the program sends a trigger configuration,
//! in the shape it has in a Home Assistant automation, and gets a message each time the
//! trigger fires.
//!
//! ```no_run
//! use crabode::Ha;
//! use crabode::entity::Light;
//! use crabode::runtime::BoxError;
//! use crabode::service::ServiceCall;
//! use serde_json::json;
//!
//! const PORCH: Light = Light::new("light.porch");
//!
//! /// When someone asks to turn the TV on (with the remote, or the app), the porch light
//! /// goes on too.
//! async fn tv_on_porch_on(ha: Ha) -> Result<(), BoxError> {
//!     let mut asked = ha
//!         .triggers(json!({"trigger": "samsungtv.turn_on", "entity_id": "media_player.tv"}))
//!         .await?;
//!     loop {
//!         let firing = match asked.next().await {
//!             Ok(firing) => firing,
//!             // This automation fell so far behind that firings were dropped.
//!             Err(lagged) => {
//!                 tracing::warn!(%lagged, "missed some requests to turn the TV on");
//!                 continue;
//!             }
//!         };
//!         tracing::info!(description = firing.description(), "the TV was asked to turn on");
//!         ha.call(&ServiceCall::new("light", "turn_on").target(PORCH)).await?;
//!     }
//! }
//! ```
//!
//! # Typed triggers
//!
//! Each platform of Home Assistant has a builder that writes its configuration, and each kind
//! of firing a view that reads it:
//!
//! ```no_run
//! use std::time::Duration;
//!
//! use crabode::Ha;
//! use crabode::entity::{BinarySensor, Light};
//! use crabode::runtime::BoxError;
//! use crabode::service::ServiceCall;
//! use crabode::trigger::{EventTrigger, StateTrigger, Trigger};
//!
//! const HALL: Light = Light::new("light.hall");
//! const DOOR: BinarySensor = BinarySensor::new("binary_sensor.front_door");
//!
//! /// The hall light goes on when the doorbell rings, or when the door has stood open for a
//! /// minute.
//! async fn hall_light(ha: Ha) -> Result<(), BoxError> {
//!     let mut fired = ha
//!         .triggers([
//!             Trigger::from(EventTrigger::of("doorbell_pressed").data("button", "front")),
//!             StateTrigger::of(DOOR).to("on").for_at_least(Duration::from_secs(60)).into(),
//!         ])
//!         .await?
//!         .skip_lagged("hall light triggers");
//!     while let Some(firing) = fired.next().await {
//!         if let Some(change) = firing.state_change() {
//!             tracing::info!(held = ?change.held_for(), "the door stood open");
//!         }
//!         ha.call(&ServiceCall::new("light", "turn_on").target(HALL)).await?;
//!     }
//!     Ok(())
//! }
//! ```
//!
//! The builders write the form every supported release of Home Assistant takes
//! (`trigger: state`, with the keys of the platform). [`Trigger::json`] takes any other
//! configuration as it is written in an automation, such as a device trigger.
//!
//! # What a firing is
//!
//! A [`Firing`] carries the `variables` that Home Assistant gives an automation when its
//! trigger fires. The one that matters is `trigger`, which says what fired: `platform`,
//! `entity_id`, `description`, and more depending on the kind of trigger (the
//! [Home Assistant documentation](https://www.home-assistant.io/docs/automation/templating/#trigger)
//! lists them). [`Firing`] has an accessor for the common fields and a view per platform
//! ([`state_change`](Firing::state_change), [`event`](Firing::event),
//! [`time`](Firing::time), [`zone`](Firing::zone), [`mqtt`](Firing::mqtt), …), which is
//! `None` for a firing of another platform; [`Firing::get`] reads any other field, and
//! [`Firing::variables`] all of it as JSON. It also carries the [`Context`] if there is one.
//!
//! # Only live ones
//!
//! Like a [change](crate::live::Changes), a firing is an edge, and only a live one: what
//! fired while the program was not subscribed (before the subscription, or while it was
//! disconnected) is never replayed. After a reconnect the automation starts again and
//! subscribes again; it sees the firings from then on. State that matters has to be read
//! as a state, which is a level.
//!
//! # Needs an admin
//!
//! `subscribe_trigger` is allowed to administrators only. With the token of any other user
//! Home Assistant answers `unauthorized`, which is [`TriggerError::NotAllowed`].
//!
//! # Ending
//!
//! The firings wait until they are read, like the events of a [`Subscription`]: up to the
//! connection's [`queue_limit`](crabode_client::ClientOptions::queue_limit), after which a
//! reader that is that far behind gets one [`Lagged`] with the number of firings it missed,
//! and then the firings after them. Dropping the stream unsubscribes. When the connection
//! ends, the stream ends after the firings it already has;
//! [`Triggers::next`] then never returns (the automation is cancelled at that point and
//! started again in the next generation), and as a [`Stream`] it ends.
//!
//! The configuration is anything that serialises (E0277 for what does not), and the stream is
//! of firings, not of states. The twin passes a `json!` value:
//!
//! ```
//! # use crabode::Ha;
//! # async fn example(ha: Ha) -> Result<(), Box<dyn std::error::Error>> {
//! let _rings = ha.triggers(serde_json::json!({"trigger": "event", "event_type": "doorbell"})).await?;
//! # Ok(())
//! # }
//! ```
//!
//! ```compile_fail,E0277
//! # use crabode::Ha;
//! struct Config;
//!
//! # async fn example(ha: Ha) {
//! let _ = ha.triggers(Config).await; // does not compile
//! # }
//! ```

use std::future::pending;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};

use crabode_client::{
    CallError, Client, CloseReason, ErrorCode, Lagged, Refusal, SkipLagged, Subscription,
};
use futures_core::Stream;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::state::Context;

mod config;
mod fired;

pub use config::{
    At, AttributeTrigger, CalendarTrigger, ConversationTrigger, EventTrigger, HomeAssistantTrigger,
    Limit, MqttTrigger, NotificationTrigger, NotificationUpdate, NumericStateTrigger, StateTrigger,
    StateWord, SunTrigger, TagTrigger, TemplateTrigger, TimePattern, TimePatternTrigger,
    TimeTrigger, Trigger, WebhookMethod, WebhookTrigger, ZoneTrigger,
};
pub use fired::{
    CalendarFiring, ConversationFiring, EventFiring, MqttFiring, NotificationFiring, StateChange,
    SunFiring, TagFiring, TimeFiring, WebhookFiring, ZoneFiring,
};

/// Why a subscription to triggers failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TriggerError {
    /// The user of the access token is not an administrator. Subscribing to triggers
    /// (`subscribe_trigger`) needs an admin token; use the token of an administrator.
    #[error(
        "Home Assistant refused to subscribe to triggers because the user of the access token \
         is not an administrator: `subscribe_trigger` needs an admin token ({message})"
    )]
    NotAllowed {
        /// The message Home Assistant sent.
        message: String,
    },
    /// Home Assistant did not accept the trigger configuration, or refused the command for
    /// another reason.
    /// The code is, for example, `invalid_format` or `home_assistant_error`; for a configuration
    /// that does not validate, the message says what is wrong with it.
    #[error("Home Assistant refused the trigger: {0}")]
    Refused(Refusal),
    /// The configuration is neither a trigger (a JSON object) nor a list of triggers, or it
    /// cannot be written as JSON. Nothing was sent.
    #[error("the trigger configuration must be a JSON object or a list of them: {0}")]
    InvalidConfig(String),
    /// The connection ended before Home Assistant accepted the subscription.
    #[error("the connection ended before the subscription to triggers was accepted: {0}")]
    Closed(#[source] CloseReason),
}

/// One firing of a subscribed trigger: what fired, and the context it fired in.
///
/// See the [module documentation](self) for what the variables are.
#[derive(Debug, Clone, PartialEq)]
pub struct Firing {
    variables: Value,
    context: Option<Context>,
}

impl Firing {
    /// A firing with these variables (a JSON object with the `trigger` in it) and context, as
    /// Home Assistant sends them: for a test of code that reads firings.
    #[must_use]
    pub fn new(variables: Value, context: Option<Context>) -> Self {
        Self { variables, context }
    }

    /// Reads the `event` of one `subscribe_trigger` message.
    fn from_event(mut event: Value) -> Self {
        let variables = event.get_mut("variables").map_or(Value::Null, Value::take);
        let context = event.get("context").and_then(fired::context);
        Self { variables, context }
    }

    /// All the variables of the firing as Home Assistant sent them: a JSON object with the
    /// `trigger` in it.
    #[must_use]
    pub fn variables(&self) -> &Value {
        &self.variables
    }

    /// Takes the variables out of the firing.
    #[must_use]
    pub fn into_variables(self) -> Value {
        self.variables
    }

    /// The `trigger` variable: what fired. `null` if Home Assistant sent none.
    #[must_use]
    pub fn trigger(&self) -> &Value {
        self.variables.get("trigger").unwrap_or(&Value::Null)
    }

    /// A field of [`trigger`](Self::trigger), if it has one.
    #[must_use]
    pub fn get(&self, field: &str) -> Option<&Value> {
        self.trigger().get(field)
    }

    /// A text field of [`trigger`](Self::trigger), if it has one and it is text.
    fn text(&self, field: &str) -> Option<&str> {
        self.get(field).and_then(Value::as_str)
    }

    /// The platform of the trigger that fired (`state`, `event`, `webhook`, `device`, …).
    #[must_use]
    pub fn platform(&self) -> Option<&str> {
        self.text("platform")
    }

    /// The `id` of the trigger. One that was given in the configuration, or else the position of
    /// the trigger in the list as text (`"0"` for the first and for a single one): Home Assistant
    /// (2026.12) fills it in, so a trigger without an `id` does not give `None`. Tried on
    /// 2026.12 only; whether the oldest of the [supported releases](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/compliance.md#supported-releases) does the
    /// same is not known, and `None` is possible there.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.text("id")
    }

    /// The entity of the trigger, if it has one and it is a single entity.
    #[must_use]
    pub fn entity_id(&self) -> Option<&str> {
        self.text("entity_id")
    }

    /// The description Home Assistant gives of what happened, if the trigger has one
    /// (`state of media_player.tv`).
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.text("description")
    }

    /// Who or what caused the firing, if Home Assistant said. For a `state` trigger it is the
    /// context of the change of state (the user whose service call changed it, in
    /// `user_id`; `None` there for a change by an automation or a device).
    #[must_use]
    pub fn context(&self) -> Option<&Context> {
        self.context.as_ref()
    }
}

/// The firings of one subscription, from [`Ha::triggers`](crate::Ha::triggers): a stream
/// of [`Firing`].
///
/// See the [module documentation](self): the firings are live ones only, the stream ends
/// with the connection, and dropping it unsubscribes.
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
/// use crabode::testing::FakeHa;
/// use serde_json::json;
///
/// let fake = FakeHa::new();
/// let doorbell = fake.clone();
/// let pressed = fake
///     .run_automation(|ha| async move {
///         let config = json!({"trigger": "event", "event_type": "doorbell_pressed"});
///         let mut rings = ha.triggers(config).await?;
///         // In a house, someone rings.
///         assert!(doorbell.fire_trigger_at_all(json!({"platform": "event"})) > 0);
///         Ok::<_, crabode::trigger::TriggerError>(rings.next().await.is_ok())
///     })
///     .await;
/// assert_eq!(pressed, Ok(true));
/// # }
/// ```
#[derive(Debug)]
pub struct Triggers {
    events: Subscription,
    client: Client,
}

impl Triggers {
    /// Subscribes with `subscribe_trigger` and returns once Home Assistant has accepted
    /// the subscription.
    pub(crate) async fn subscribe(
        client: &Client,
        config: impl Serialize,
        variables: Option<Value>,
    ) -> Result<Self, TriggerError> {
        let config = serde_json::to_value(config)
            .map_err(|error| TriggerError::InvalidConfig(error.to_string()))?;
        if !config.is_object() && !config.is_array() {
            return Err(TriggerError::InvalidConfig(format!("got `{config}`")));
        }
        let mut fields = Map::new();
        fields.insert("trigger".to_owned(), config);
        if let Some(variables) = variables {
            fields.insert("variables".to_owned(), variables);
        }
        match client
            .subscribe("subscribe_trigger", Value::Object(fields))
            .await
        {
            Ok(events) => Ok(Self {
                events,
                client: client.clone(),
            }),
            Err(CallError::Refused(refusal)) if refusal.code == ErrorCode::Unauthorized => {
                Err(TriggerError::NotAllowed {
                    message: refusal.message,
                })
            }
            Err(CallError::Refused(refusal)) => Err(TriggerError::Refused(refusal)),
            // The fields are an object; the connection is what is left.
            Err(_) => Err(TriggerError::Closed(client.closed().await)),
        }
    }

    /// Waits for the next firing.
    ///
    /// When the connection has ended and every firing before that has been handed out, this
    /// never returns, like the waits of [`Ha`](crate::Ha): the runtime cancels the
    /// automation at that point. [`next_or_end`](Self::next_or_end) says when the stream
    /// has ended instead.
    ///
    /// # Errors
    ///
    /// [`Lagged`] where firings were dropped because this stream fell too far behind (see the
    /// [module documentation](self#ending)).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: a call that is dropped has taken no firing.
    pub async fn next(&mut self) -> Result<Firing, Lagged> {
        match self.next_or_end().await {
            Some(firing) => firing,
            None => pending().await,
        }
    }

    /// Waits for the next firing, or a [`Lagged`] where firings were dropped. `None` when the
    /// connection has ended and every firing before that has been handed out.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: a call that is dropped has taken no firing.
    pub async fn next_or_end(&mut self) -> Option<Result<Firing, Lagged>> {
        self.events
            .next()
            .await
            .map(|event| event.map(Firing::from_event))
    }

    /// These firings without the gaps: a [`Lagged`] is logged as a warning that says `what`
    /// was missed, and skipped. For a program that cannot do anything about a gap. See
    /// [`SkipLagged`]; the stream ends when the connection does.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// let fake = FakeHa::new();
    /// let doorbell = fake.clone();
    /// let pressed = fake
    ///     .run_automation(|ha| async move {
    ///         let config = json!({"trigger": "event", "event_type": "doorbell_pressed"});
    ///         let rings = ha.triggers(config).await?;
    ///         let mut rings = rings.skip_lagged("doorbell presses");
    ///         // In a house, someone rings.
    ///         assert!(doorbell.fire_trigger_at_all(json!({"platform": "event"})) > 0);
    ///         Ok::<_, crabode::trigger::TriggerError>(rings.next().await.is_some())
    ///     })
    ///     .await;
    /// assert_eq!(pressed, Ok(true));
    /// # }
    /// ```
    pub fn skip_lagged(self, what: impl Into<std::borrow::Cow<'static, str>>) -> SkipLagged<Self> {
        SkipLagged::new(self, what)
    }

    /// Why the connection ended, or `None` while it is open. Does not wait.
    ///
    /// Firings from before the end can still be waiting: they are handed out first.
    #[must_use]
    pub fn end_reason(&self) -> Option<CloseReason> {
        self.client.close_reason()
    }
}

impl Stream for Triggers {
    type Item = Result<Firing, Lagged>;

    /// Like [`Triggers::next_or_end`]: `None` when the connection has ended.
    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Firing, Lagged>>> {
        Pin::new(&mut self.events)
            .poll_next(cx)
            .map(|event| event.map(|event| event.map(Firing::from_event)))
    }
}

/// The event of `subscribe_trigger` that Home Assistant sends for a firing. Used by the
/// fake.
#[cfg(feature = "testing")]
pub(crate) fn event(trigger: &Value, context: Option<&Context>) -> Value {
    use serde_json::json;
    json!({
        "variables": {"trigger": trigger},
        "context": context.map(|context| json!({
            "id": context.id,
            "parent_id": context.parent_id,
            "user_id": context.user_id,
        })),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_firing_of_an_unexpected_shape_is_read_without_failing() {
        for event in [
            Value::Null,
            json!({}),
            json!({"variables": null, "context": null}),
            json!({"variables": "text", "context": 5}),
            json!({"variables": {"trigger": "text"}, "context": {"id": 7}}),
            json!({"variables": {"trigger": ["a"]}}),
        ] {
            let firing = Firing::from_event(event.clone());
            assert_eq!(firing.platform(), None, "{event}");
            assert_eq!(firing.description(), None, "{event}");
            assert_eq!(firing.get("platform"), None, "{event}");
            assert_eq!(
                firing.trigger(),
                event.pointer("/variables/trigger").unwrap_or(&Value::Null)
            );
        }
        let firing = Firing::from_event(json!({"variables": {"trigger": {"platform": 3}}}));
        assert_eq!(firing.platform(), None);
        assert_eq!(firing.get("platform"), Some(&json!(3)));
    }

    #[test]
    fn a_context_with_missing_fields_keeps_what_it_has() {
        let firing = Firing::from_event(
            json!({"variables": {}, "context": {"id": "c1", "parent_id": null}}),
        );
        let context = firing.context().expect("a context");
        assert_eq!(context.id.as_deref(), Some("c1"));
        assert_eq!(context.parent_id, None);
        assert_eq!(context.user_id, None);
    }
}
