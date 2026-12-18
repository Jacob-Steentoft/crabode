//! Typed commands: a struct per command of Home Assistant's WebSocket API, and the type of its
//! result or of its events.
//!
//! [`Client::send`](crate::Client::send) sends a [`Command`] and reads its result;
//! [`Client::subscribe_to`](crate::Client::subscribe_to) sends a [`SubscribeCommand`] and returns
//! a [`TypedSubscription`], a stream of its events that unsubscribes when it is dropped.
//! [`Client::call`](crate::Client::call) and [`Client::subscribe`](crate::Client::subscribe) stay
//! the way to send anything else, as JSON.
//!
//! ```no_run
//! use crabode_client::Client;
//! use crabode_client::command::{GetConfig, RenderTemplate, TemplateEvent};
//!
//! # async fn example(client: Client) -> Result<(), crabode_client::CallError> {
//! let config = client.send(&GetConfig).await?;
//! println!("{:?} runs Home Assistant {:?}", config.location_name, config.version);
//!
//! let mut rendered = client
//!     .subscribe_to(&RenderTemplate::new("{{ states('sensor.porch_temperature') }}"))
//!     .await?;
//! while let Some(event) = rendered.next().await {
//!     // An `Err` says renderings were dropped while this reader was behind; the next one is
//!     // whole again.
//!     if let Ok(TemplateEvent::Rendered { result, .. }) = event {
//!         println!("the porch is at {result}");
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # Which Home Assistant
//!
//! The commands are written against Home Assistant Core 2026.12 (`websocket_api/commands.py` and
//! the components that register the others, at tag `2026.12.2`) and its developer documentation.
//! Every command here exists in 2025.12 and later unless its documentation says from which
//! release; an older Home Assistant answers a newer command with
//! [`ErrorCode::UnknownCommand`](crate::ErrorCode::UnknownCommand). A field that a newer release
//! added is optional in the request and in the result, and its documentation names the release.
//!
//! # Requests and results
//!
//! A request is built from its required fields (`FireEvent::new("doorbell_pressed")`), so a
//! required field cannot be left out; the optional ones are methods. Results are read leniently:
//! a field that Home Assistant adds later is ignored, and one that an older release does not send
//! is empty or `None`. A result that does not fit at all is
//! [`CallError::InvalidResult`](crate::CallError::InvalidResult): the command was carried out.
//!
//! # Admin only
//!
//! Some commands need the token of an administrator (`fire_event`, `execute_script`,
//! `test_condition`, `subscribe_trigger`, the `homeassistant/expose_entity` commands); their
//! documentation says so. For anybody else Home Assistant answers
//! [`ErrorCode::Unauthorized`](crate::ErrorCode::Unauthorized).

use std::fmt;
use std::marker::PhantomData;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};

use futures_util::Stream;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::Subscription;

/// Implements [`Command`] (and a marker such as [`ReadOnly`]) for a command type.
macro_rules! command {
    ($command:ty, $type:literal, $output:ty $(, $marker:ident)?) => {
        impl Command for $command {
            const TYPE: &'static str = $type;
            type Output = $output;
        }
        $(impl $marker for $command {})?
    };
}

mod basic;
mod registry;
mod subscribe;
mod target;

pub use basic::{
    CallService, ConditionTested, Config, Credential, CurrentUser, EntitySource, EntitySourceInfo,
    EntityState, EventFired, ExecuteScript, FireEvent, GetConfig, GetPanels, GetServices,
    GetStates, IntegrationDescriptions, IntegrationSetupInfo, IntegrationWait, IntegrationWaited,
    Manifest, ManifestGet, ManifestList, MfaModule, Panel, ScriptRun, ServiceCalled,
    ServiceDescription, SetupTime, Slug, Slugify, TestCondition, User, ValidateConfig, Validation,
    ValidationIssue, ValidationResults,
};
pub use registry::{
    Assistant, DisplayEntities, DisplayEntity, ExposeEntities, ExposedEntities, ExposureChange,
    ListEntitiesForDisplay, ListExposedEntities,
};
pub use subscribe::{
    ConditionEvent, EntityFilter, FilterPart, HaEvent, Listeners, RenderTemplate,
    SubscribeCondition, SubscribeEntities, SubscribeEvents, SubscribeTrigger, TemplateEvent,
    TriggerEvent,
};
pub use target::{
    Exclusion, ExplainTarget, ExtractFromTarget, ExtractedTarget, GetConditionsForTarget,
    GetServicesForTarget, GetTriggersForTarget, IncludedItem, RemovedItem, TargetExplanation,
    TargetItem, TargetSelector,
};

/// A command with a result: `type`, the fields (this value, serialised), and the type its
/// `result` is read as.
///
/// Implement it for a command of an integration that this crate has no type for; the client fills
/// in `id` and `type`.
pub trait Command: Serialize {
    /// The `type` of the command, such as `get_config`.
    const TYPE: &'static str;
    /// What the `result` is read as.
    type Output: DeserializeOwned;
}

/// A command that changes nothing in Home Assistant: it only reads or computes. The runtime sends
/// these in dry-run mode too.
///
/// That a command changes nothing is the implementer's promise; nothing checks it.
pub trait ReadOnly: Command {}

/// A command that does something in Home Assistant and answers with the [`Context`] it did it in.
///
/// Such commands are `fire_event`, `execute_script` and `call_service`. The states and events
/// they cause carry that context, so a program can tell its own doing from someone else's.
pub trait Acts: Command {
    /// The context in the result.
    fn context(output: &Self::Output) -> Option<&Context>;
}

/// A command that subscribes: `type`, the fields (this value, serialised), and the type its
/// events are read as.
pub trait SubscribeCommand: Serialize {
    /// The `type` of the command, such as `subscribe_events`.
    const TYPE: &'static str;
    /// What each event is read as.
    type Event: FromEvent;
}

/// A [`SubscribeCommand`] that changes nothing in Home Assistant: it only watches.
///
/// The runtime sends these in dry-run mode too, and outside its call limit; a subscription that
/// acts (such as `assist_pipeline/run`) must not have it.
///
/// That a subscription changes nothing is the implementer's promise; nothing checks it.
pub trait Observes: SubscribeCommand {}

/// Reads the `event` of an event message. It never fails: what does not fit is kept as it came
/// (an `Unknown` variant, or a field that holds the raw value).
pub trait FromEvent: Sized {
    /// Reads one event.
    fn from_event(event: Value) -> Self;
}

impl FromEvent for Value {
    fn from_event(event: Value) -> Self {
        event
    }
}

/// Who or what caused something: the context Home Assistant attaches to every state, event and
/// command result.
///
/// A command and the states and events it causes share one id, so a program can tell its own
/// doing from someone else's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Context {
    /// The id, a ULID. Home Assistant always sends one; `None` only for a context built without.
    #[serde(default)]
    pub id: Option<String>,
    /// The context that led to this one, such as the automation run behind a script.
    #[serde(default)]
    pub parent_id: Option<String>,
    /// The Home Assistant user who acted, if a user did.
    #[serde(default)]
    pub user_id: Option<String>,
}

impl Context {
    /// A context with this id and nothing else.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: Some(id.into()),
            parent_id: None,
            user_id: None,
        }
    }

    /// The same, caused in the context `parent_id`.
    #[must_use]
    pub fn with_parent(mut self, parent_id: impl Into<String>) -> Self {
        self.parent_id = Some(parent_id.into());
        self
    }

    /// The same, with `user_id` as the user who acted.
    #[must_use]
    pub fn with_user(mut self, user_id: impl Into<String>) -> Self {
        self.user_id = Some(user_id.into());
        self
    }
}

/// The events of a [`SubscribeCommand`], each read as its
/// [`Event`](SubscribeCommand::Event) type: a [`Subscription`] with types.
///
/// Like a [`Subscription`]: the events arrive in order, a reader that falls behind by the
/// queue's limit gets a [`Lagged`](crate::Lagged) where events were dropped, the stream ends
/// when the connection ends, and dropping it sends `unsubscribe_events`.
pub struct TypedSubscription<E> {
    events: Subscription,
    event: PhantomData<fn() -> E>,
}

impl<E: FromEvent> TypedSubscription<E> {
    pub(crate) fn new(events: Subscription) -> Self {
        Self {
            events,
            event: PhantomData,
        }
    }

    /// Waits for the next event: `Err` where events were dropped (see
    /// [`Subscription::next`]), `None` when the connection has ended. Cancel-safe.
    pub async fn next(&mut self) -> Option<Result<E, crate::Lagged>> {
        self.events
            .next()
            .await
            .map(|event| event.map(E::from_event))
    }

    /// The subscription underneath, whose events are JSON.
    #[must_use]
    pub fn into_raw(self) -> Subscription {
        self.events
    }
}

impl<E> fmt::Debug for TypedSubscription<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedSubscription")
            .field("events", &self.events)
            .finish()
    }
}

impl<E: FromEvent> Stream for TypedSubscription<E> {
    type Item = Result<E, crate::Lagged>;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<E, crate::Lagged>>> {
        Pin::new(&mut self.events)
            .poll_next(cx)
            .map(|event| event.map(|event| event.map(E::from_event)))
    }
}

/// Reads the `result` of `C` as its [`Output`](Command::Output): what
/// [`Client::send`](crate::Client::send) does after [`Client::call`](crate::Client::call).
///
/// # Errors
///
/// [`CallError::InvalidResult`](crate::CallError::InvalidResult) if the result does not fit. The
/// message names the command and does not quote the result.
pub fn read_result<C: Command + ?Sized>(result: Value) -> Result<C::Output, crate::CallError> {
    serde_json::from_value(result).map_err(|error| {
        crate::CallError::InvalidResult(format!(
            "the result of `{}`: {}",
            C::TYPE,
            describe(&error)
        ))
    })
}

/// Says why a result does not fit, without quoting any of it.
pub(crate) fn describe(error: &serde_json::Error) -> String {
    let text = error.to_string();
    if text.contains('"') {
        "a value of another type than expected".to_owned()
    } else {
        text
    }
}

/// A list that Home Assistant may also write as one string.
pub(crate) fn one_or_many<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
        Nothing(()),
    }
    Ok(match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(one) => vec![one],
        OneOrMany::Many(many) => many,
        OneOrMany::Nothing(()) => Vec::new(),
    })
}

/// `null` as the default of the type.
pub(crate) fn null_is_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}
