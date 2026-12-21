//! What a firing of each platform carries: [`Firing::state_change`], [`Firing::event`] and
//! the others.

use std::sync::Arc;
use std::time::Duration;

use jiff::SignedDuration;
use serde_json::{Map, Value};

use super::{Firing, NotificationUpdate};
use crate::Timestamp;
use crate::answer::CalendarEvent;
use crate::state::{Context, RawState, Reading, TypedState};

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn time(value: &Value, key: &str) -> Option<Timestamp> {
    text(value, key)?.parse().ok()
}

/// A duration as Home Assistant writes one in a firing:
/// `{"__type": "<class 'datetime.timedelta'>", "total_seconds": 90.0}`.
fn period(value: &Value) -> Option<SignedDuration> {
    let seconds = value.get("total_seconds")?.as_f64()?;
    SignedDuration::try_from_secs_f64(seconds).ok()
}

/// A context as Home Assistant writes one: what it has of `id`, `parent_id` and `user_id`.
pub(super) fn context(value: &Value) -> Option<Context> {
    value.is_object().then(|| {
        let field = |key: &str| text(value, key).map(str::to_owned);
        let mut read = Context::default();
        read.id = field("id");
        read.parent_id = field("parent_id");
        read.user_id = field("user_id");
        read
    })
}

/// A whole state as Home Assistant writes one: `None` without its state, attributes and
/// times.
fn state(value: &Value) -> Option<RawState> {
    let mut read = RawState::new(text(value, "state")?);
    read.attributes
        .clone_from(value.get("attributes")?.as_object()?);
    read.last_changed = time(value, "last_changed")?;
    read.last_updated = time(value, "last_updated")?;
    read.context = value.get("context").and_then(context).unwrap_or_default();
    Some(read)
}

fn reading<T: TypedState>(state: Option<RawState>) -> Reading<T> {
    Reading::from_raw(state.map(Arc::new).as_ref())
}

impl Firing {
    fn platform_is(&self, platforms: &[&str]) -> Option<&Value> {
        let platform = self.platform()?;
        platforms.contains(&platform).then(|| self.trigger())
    }

    /// The `alias` of the trigger, if it was given one.
    #[must_use]
    pub fn alias(&self) -> Option<&str> {
        self.text("alias")
    }

    /// The position of the trigger in the list it was subscribed with, from 0 (Home
    /// Assistant's `idx`).
    #[must_use]
    pub fn index(&self) -> Option<usize> {
        self.text("idx")?.parse().ok()
    }

    /// A firing of a `state`, `numeric_state` or `template` trigger: the entity and its state
    /// before and after.
    #[must_use]
    pub fn state_change(&self) -> Option<StateChange<'_>> {
        self.platform_is(&["state", "numeric_state", "template"])
            .map(|trigger| StateChange { trigger })
    }

    /// A firing of a `time` or `time_pattern` trigger.
    #[must_use]
    pub fn time(&self) -> Option<TimeFiring<'_>> {
        self.platform_is(&["time", "time_pattern"])
            .map(|trigger| TimeFiring { trigger })
    }

    /// A firing of an `event` or `homeassistant` trigger: the event.
    #[must_use]
    pub fn event(&self) -> Option<EventFiring<'_>> {
        self.platform_is(&["event", "homeassistant"])
            .map(|trigger| EventFiring {
                event: trigger.get("event").unwrap_or(&Value::Null),
            })
    }

    /// A firing of a `tag` trigger.
    #[must_use]
    pub fn tag(&self) -> Option<TagFiring<'_>> {
        self.platform_is(&["tag"]).map(|trigger| TagFiring {
            event: EventFiring {
                event: trigger.get("event").unwrap_or(&Value::Null),
            },
        })
    }

    /// A firing of a `zone` trigger.
    #[must_use]
    pub fn zone(&self) -> Option<ZoneFiring<'_>> {
        self.platform_is(&["zone"])
            .map(|trigger| ZoneFiring { trigger })
    }

    /// A firing of a `sun` trigger.
    #[must_use]
    pub fn sun(&self) -> Option<SunFiring<'_>> {
        self.platform_is(&["sun"])
            .map(|trigger| SunFiring { trigger })
    }

    /// A firing of a `calendar` trigger.
    #[must_use]
    pub fn calendar(&self) -> Option<CalendarFiring<'_>> {
        self.platform_is(&["calendar"])
            .map(|trigger| CalendarFiring { trigger })
    }

    /// A firing of a `webhook` trigger.
    #[must_use]
    pub fn webhook(&self) -> Option<WebhookFiring<'_>> {
        self.platform_is(&["webhook"])
            .map(|trigger| WebhookFiring { trigger })
    }

    /// A firing of an `mqtt` trigger.
    #[must_use]
    pub fn mqtt(&self) -> Option<MqttFiring<'_>> {
        self.platform_is(&["mqtt"])
            .map(|trigger| MqttFiring { trigger })
    }

    /// A firing of a `conversation` trigger.
    #[must_use]
    pub fn conversation(&self) -> Option<ConversationFiring<'_>> {
        self.platform_is(&["conversation"])
            .map(|trigger| ConversationFiring { trigger })
    }

    /// A firing of a `persistent_notification` trigger.
    #[must_use]
    pub fn notification(&self) -> Option<NotificationFiring<'_>> {
        self.platform_is(&["persistent_notification"])
            .map(|trigger| NotificationFiring { trigger })
    }
}

/// A firing of a `state`, `numeric_state` or `template` trigger, from
/// [`Firing::state_change`].
///
/// A `template` trigger has an entity and states only when a change of state made the template
/// true; one that became true because time passed has none.
#[derive(Debug, Clone, Copy)]
pub struct StateChange<'a> {
    trigger: &'a Value,
}

impl StateChange<'_> {
    /// The entity whose state changed.
    #[must_use]
    pub fn entity_id(&self) -> Option<&str> {
        text(self.trigger, "entity_id")
    }

    /// The state before the change. `None` when the entity had no state (it was just added).
    #[must_use]
    pub fn from(&self) -> Option<RawState> {
        self.trigger.get("from_state").and_then(state)
    }

    /// The state after the change. `None` when the entity was removed.
    #[must_use]
    pub fn to(&self) -> Option<RawState> {
        self.trigger.get("to_state").and_then(state)
    }

    /// [`from`](Self::from) read as `T`, such as `LightState`.
    pub fn from_as<T: TypedState>(&self) -> Reading<T> {
        reading(self.from())
    }

    /// [`to`](Self::to) read as `T`, such as `LightState`.
    pub fn to_as<T: TypedState>(&self) -> Reading<T> {
        reading(self.to())
    }

    /// The attribute the trigger watched, for a `state` trigger on an attribute.
    #[must_use]
    pub fn attribute(&self) -> Option<&str> {
        text(self.trigger, "attribute")
    }

    /// How long the new state had held when the trigger fired: its `for`. `None` for a trigger
    /// without one.
    #[must_use]
    pub fn held_for(&self) -> Option<Duration> {
        self.trigger
            .get("for")
            .and_then(period)
            .and_then(|held| Duration::try_from(held).ok())
    }

    /// The lower limit of a `numeric_state` trigger, when it is a number.
    #[must_use]
    pub fn above(&self) -> Option<f64> {
        self.trigger.get("above").and_then(Value::as_f64)
    }

    /// The upper limit of a `numeric_state` trigger, when it is a number.
    #[must_use]
    pub fn below(&self) -> Option<f64> {
        self.trigger.get("below").and_then(Value::as_f64)
    }
}

/// A firing of a `time` or `time_pattern` trigger, from [`Firing::time`].
#[derive(Debug, Clone, Copy)]
pub struct TimeFiring<'a> {
    trigger: &'a Value,
}

impl TimeFiring<'_> {
    /// When it fired (Home Assistant's `now`).
    #[must_use]
    pub fn at(&self) -> Option<Timestamp> {
        time(self.trigger, "now")
    }

    /// The entity whose time it was, for a `time` trigger on an entity.
    #[must_use]
    pub fn entity_id(&self) -> Option<&str> {
        text(self.trigger, "entity_id")
    }
}

/// The event of a firing of an `event` or `homeassistant` trigger, from [`Firing::event`].
#[derive(Debug, Clone, Copy)]
pub struct EventFiring<'a> {
    event: &'a Value,
}

impl<'a> EventFiring<'a> {
    /// The type of the event.
    #[must_use]
    pub fn event_type(&self) -> Option<&'a str> {
        text(self.event, "event_type")
    }

    /// The data of the event: a JSON object, `null` if there is none.
    #[must_use]
    pub fn data(&self) -> &'a Value {
        self.event.get("data").unwrap_or(&Value::Null)
    }

    /// Where it was fired: `LOCAL`, or `REMOTE` for one that came in through the API.
    #[must_use]
    pub fn origin(&self) -> Option<&'a str> {
        text(self.event, "origin")
    }

    /// When it was fired.
    #[must_use]
    pub fn time_fired(&self) -> Option<Timestamp> {
        time(self.event, "time_fired")
    }

    /// The context it was fired in.
    #[must_use]
    pub fn context(&self) -> Option<Context> {
        self.event.get("context").and_then(context)
    }
}

/// A firing of a `tag` trigger, from [`Firing::tag`].
#[derive(Debug, Clone, Copy)]
pub struct TagFiring<'a> {
    event: EventFiring<'a>,
}

impl<'a> TagFiring<'a> {
    /// The tag that was scanned.
    #[must_use]
    pub fn tag_id(&self) -> Option<&'a str> {
        text(self.event.data(), "tag_id")
    }

    /// The device that scanned it, if Home Assistant knows it.
    #[must_use]
    pub fn device_id(&self) -> Option<&'a str> {
        text(self.event.data(), "device_id")
    }

    /// The `tag_scanned` event itself.
    #[must_use]
    pub fn event(&self) -> EventFiring<'a> {
        self.event
    }
}

/// A firing of a `zone` trigger, from [`Firing::zone`].
#[derive(Debug, Clone, Copy)]
pub struct ZoneFiring<'a> {
    trigger: &'a Value,
}

impl ZoneFiring<'_> {
    /// The person or device tracker that entered or left.
    #[must_use]
    pub fn entity_id(&self) -> Option<&str> {
        text(self.trigger, "entity_id")
    }

    /// Whether it entered the zone.
    #[must_use]
    pub fn entered(&self) -> bool {
        text(self.trigger, "event") == Some("enter")
    }

    /// Whether it left the zone.
    #[must_use]
    pub fn left(&self) -> bool {
        text(self.trigger, "event") == Some("leave")
    }

    /// The zone's state when it fired.
    #[must_use]
    pub fn zone(&self) -> Option<RawState> {
        self.trigger.get("zone").and_then(state)
    }

    /// The zone's entity id.
    #[must_use]
    pub fn zone_id(&self) -> Option<&str> {
        self.trigger
            .get("zone")
            .and_then(|zone| text(zone, "entity_id"))
    }

    /// The entity's state before.
    #[must_use]
    pub fn from(&self) -> Option<RawState> {
        self.trigger.get("from_state").and_then(state)
    }

    /// The entity's state after.
    #[must_use]
    pub fn to(&self) -> Option<RawState> {
        self.trigger.get("to_state").and_then(state)
    }
}

/// A firing of a `sun` trigger, from [`Firing::sun`].
#[derive(Debug, Clone, Copy)]
pub struct SunFiring<'a> {
    trigger: &'a Value,
}

impl SunFiring<'_> {
    /// Whether it was for sunrise.
    #[must_use]
    pub fn is_sunrise(&self) -> bool {
        text(self.trigger, "event") == Some("sunrise")
    }

    /// Whether it was for sunset.
    #[must_use]
    pub fn is_sunset(&self) -> bool {
        text(self.trigger, "event") == Some("sunset")
    }

    /// The offset of the trigger: negative before the event.
    #[must_use]
    pub fn offset(&self) -> Option<SignedDuration> {
        self.trigger.get("offset").and_then(period)
    }
}

/// A firing of a `calendar` trigger, from [`Firing::calendar`].
#[derive(Debug, Clone, Copy)]
pub struct CalendarFiring<'a> {
    trigger: &'a Value,
}

impl CalendarFiring<'_> {
    /// Whether it was for the start of the event.
    #[must_use]
    pub fn is_start(&self) -> bool {
        text(self.trigger, "event") == Some("start")
    }

    /// Whether it was for the end of the event.
    #[must_use]
    pub fn is_end(&self) -> bool {
        text(self.trigger, "event") == Some("end")
    }

    /// The offset of the trigger: negative before the start or end.
    #[must_use]
    pub fn offset(&self) -> Option<SignedDuration> {
        self.trigger.get("offset").and_then(period)
    }

    /// The event of the calendar.
    #[must_use]
    pub fn event(&self) -> Option<CalendarEvent> {
        self.trigger
            .get("calendar_event")
            .and_then(Value::as_object)
            .and_then(CalendarEvent::from_fields)
    }
}

/// A firing of a `webhook` trigger, from [`Firing::webhook`].
///
/// Home Assistant sends the query and a form's data as Python text, not as JSON; they are in
/// [`Firing::get`]`("query")` and `get("data")` as it sent them, and not read here.
#[derive(Debug, Clone, Copy)]
pub struct WebhookFiring<'a> {
    trigger: &'a Value,
}

impl<'a> WebhookFiring<'a> {
    /// The id of the webhook.
    #[must_use]
    pub fn webhook_id(&self) -> Option<&'a str> {
        text(self.trigger, "webhook_id")
    }

    /// The JSON body, for a request whose content type is JSON (`{}` for an empty one).
    #[must_use]
    pub fn json(&self) -> Option<&'a Value> {
        self.trigger.get("json")
    }
}

/// A firing of an `mqtt` trigger, from [`Firing::mqtt`].
#[derive(Debug, Clone, Copy)]
pub struct MqttFiring<'a> {
    trigger: &'a Value,
}

impl<'a> MqttFiring<'a> {
    /// The topic the message came on.
    #[must_use]
    pub fn topic(&self) -> Option<&'a str> {
        text(self.trigger, "topic")
    }

    /// The payload, as text.
    #[must_use]
    pub fn payload(&self) -> Option<&'a str> {
        text(self.trigger, "payload")
    }

    /// The payload read as JSON, when it is JSON.
    #[must_use]
    pub fn payload_json(&self) -> Option<&'a Value> {
        self.trigger.get("payload_json")
    }

    /// The quality of service it came with.
    #[must_use]
    pub fn qos(&self) -> Option<u8> {
        self.trigger
            .get("qos")
            .and_then(Value::as_u64)
            .and_then(|qos| u8::try_from(qos).ok())
    }
}

/// A firing of a `conversation` trigger, from [`Firing::conversation`].
#[derive(Debug, Clone, Copy)]
pub struct ConversationFiring<'a> {
    trigger: &'a Value,
}

impl<'a> ConversationFiring<'a> {
    /// The sentence as it was said or typed.
    #[must_use]
    pub fn sentence(&self) -> Option<&'a str> {
        text(self.trigger, "sentence")
    }

    /// The value of a `{slot}` of the sentence, such as `"kitchen"` for `{room}`.
    #[must_use]
    pub fn slot(&self, name: &str) -> Option<&'a Value> {
        self.slots()?.get(name)
    }

    /// The values of every slot, by name.
    #[must_use]
    pub fn slots(&self) -> Option<&'a Map<String, Value>> {
        self.trigger.get("slots").and_then(Value::as_object)
    }

    /// The device it was said to, if any.
    #[must_use]
    pub fn device_id(&self) -> Option<&'a str> {
        text(self.trigger, "device_id")
    }

    /// The Assist satellite it was said to, if any.
    #[must_use]
    pub fn satellite_id(&self) -> Option<&'a str> {
        text(self.trigger, "satellite_id")
    }

    /// The language of the sentence, such as `en`.
    #[must_use]
    pub fn language(&self) -> Option<&'a str> {
        self.trigger
            .get("user_input")
            .and_then(|input| text(input, "language"))
    }
}

/// A firing of a `persistent_notification` trigger, from [`Firing::notification`].
#[derive(Debug, Clone, Copy)]
pub struct NotificationFiring<'a> {
    trigger: &'a Value,
}

impl<'a> NotificationFiring<'a> {
    fn field(self, key: &str) -> Option<&'a str> {
        self.trigger
            .get("notification")
            .and_then(|notification| text(notification, key))
    }

    /// What happened to the notification.
    #[must_use]
    pub fn update(&self) -> Option<NotificationUpdate> {
        match text(self.trigger, "update_type")? {
            "added" => Some(NotificationUpdate::Added),
            "removed" => Some(NotificationUpdate::Removed),
            "updated" => Some(NotificationUpdate::Updated),
            "current" => Some(NotificationUpdate::Current),
            _ => None,
        }
    }

    /// Its id.
    #[must_use]
    pub fn notification_id(&self) -> Option<&'a str> {
        self.field("notification_id")
    }

    /// Its title, if it has one.
    #[must_use]
    pub fn title(&self) -> Option<&'a str> {
        self.field("title")
    }

    /// Its message.
    #[must_use]
    pub fn message(&self) -> Option<&'a str> {
        self.field("message")
    }

    /// When it was created.
    #[must_use]
    pub fn created_at(&self) -> Option<Timestamp> {
        self.trigger
            .get("notification")
            .and_then(|notification| time(notification, "created_at"))
    }
}
