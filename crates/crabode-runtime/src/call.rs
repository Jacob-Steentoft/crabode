//! Sending service calls: [`Caller`], dry-run mode, and telling one's own changes from
//! someone else's.
//!
//! A call is data first (see [`service`](crate::service)); a [`Caller`] sends it over one
//! connection. It is a handle: cloning it is cheap, and every clone shares the connection,
//! the [mode](Mode) and the memory of the calls that were sent.
//!
//! ```no_run
//! use crabode::call::{Caller, Mode, Outcome};
//! use crabode::entity::{EntityId, Light};
//! use crabode::service::ServiceCall;
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let client = crabode_client::Client::connect("http://homeassistant.local:8123", "token").await?;
//! let caller = Caller::new(client, Mode::Live);
//!
//! // A hand-built call. A generated one is sent the same way:
//! // `caller.call(&light::PORCH.turn_on().brightness_pct(50))`.
//! let porch_on = ServiceCall::new("light", "turn_on")
//!     .target(Light::new("light.porch"))
//!     .field("brightness_pct", 50);
//! match caller.call(&porch_on).await? {
//!     Outcome::Sent { context } => println!("sent, context {context:?}"),
//!     Outcome::EmptyTarget => println!("nothing to aim at"),
//!     Outcome::DryRun => println!("only logged"),
//!     _ => {}
//! }
//!
//! // A service that answers. `query` is for the ones that change nothing: it is sent in
//! // dry-run mode too.
//! let forecast = caller
//!     .query(
//!         &ServiceCall::new("weather", "get_forecasts")
//!             .target(EntityId::new("weather.home"))
//!             .field("type", "daily"),
//!     )
//!     .await?;
//! println!("{forecast}");
//! # Ok(())
//! # }
//! ```
//!
//! # What is checked before anything is sent
//!
//! In this order, and the same in both modes:
//!
//! 1. **Fields that are `null`** ([`ServiceCall::null_fields`]): a number that was NaN or
//!    infinite. The call fails with [`ServiceErrorKind::NullFields`], which names them.
//! 2. **An empty target** ([`ServiceCall::has_empty_target`]): the call was aimed at a list
//!    with nothing in it. There is nothing to do: [`Outcome::EmptyTarget`], logged at debug
//!    level. A call that was made *for its answer* cannot be skipped quietly, because there
//!    is no answer to give: it fails with [`ServiceErrorKind::EmptyTarget`].
//!
//! 3. **What the entities support** ([`ServiceCall::check_support`]): a call of a generated
//!    service that needs a feature or a colour mode that an entity named in its target does
//!    not report fails with [`ServiceErrorKind::Unsupported`], which names the entity, the
//!    field and what it lacks. Only a caller that knows the states checks this
//!    ([`with_states`](Caller::with_states)); the runtime gives every automation's caller
//!    its states. [`ServiceCall::unchecked`] is the way around it.
//! 4. **The [call limit](crate::limit)**: a caller that has made too many calls in a short
//!    time fails with [`ServiceErrorKind::RateLimited`]. The call is neither sent nor
//!    delayed, in dry-run mode as well. A caller made by hand has no limit unless it is
//!    given one; the runtime gives every automation one.
//!
//! # Errors, and whether repeating is safe
//!
//! Nothing is ever retried. A [`ServiceError`] names the service and says
//! [what happened](ServiceErrorKind). For the question "may I send it again?" there are
//! three cases:
//!
//! - **Certainly not sent** ([`ServiceError::not_sent`]): the fields were refused here, the
//!   connection had already ended, the call limit was used up, or dry-run mode kept it
//!   back. Home Assistant did nothing.
//! - **Outcome unknown** ([`ServiceError::outcome_unknown`]): the call was handed to the
//!   connection, which ended before the reply. Home Assistant may or may not have carried
//!   it out. Repeating is only safe for a call that is safe to make twice.
//! - **Home Assistant answered with an error** ([`ServiceErrorKind::Refused`]): it got the
//!   call. Mostly that means nothing was done (an unknown service, a field it does not
//!   accept), but a service that fails half-way (the second of three devices does not
//!   answer) reports its error the same way, so "refused" does not prove that nothing
//!   changed.
//!
//! # Services that answer
//!
//! A service says whether it answers with data ([`ResponseKind`]): never, when asked, or
//! always (it then only works when asked). Home Assistant refuses a call that asks a
//! service of the first kind, and one that does not ask a service of the last. Which
//! method is used decides what is asked:
//!
//! | | [`call`](Caller::call) | [`call_for_response`](Caller::call_for_response), [`query`](Caller::query) |
//! |---|---|---|
//! | never answers | sent | **does not compile** |
//! | answers when asked | sent, not asked | sent, asked |
//! | only works when asked | sent, asked, the answer is dropped | sent, asked |
//! | a [`ServiceCall`] built by hand | sent as it was built | sent, asked |
//!
//! "Does not compile" is a check of the service's [`Service::RESPONSE`] in a constant, so it
//! needs no change in generated code. The compiler evaluates it when it builds the program
//! (`cargo build`, `cargo test`, `cargo run`); `cargo check` and `cargo clippy` stop before
//! that and do not report it. Nothing is known about a call built by hand; for that one,
//! Home Assistant's refusal comes back as [`ServiceErrorKind::Refused`].
//!
//! ```
//! use crabode::call::Caller;
//! use crabode::service::{Map, ResponseKind, Service, Target, Value};
//!
//! /// A service that answers when asked.
//! struct GetEvents;
//!
//! impl Service for GetEvents {
//!     const DOMAIN: &'static str = "calendar";
//!     const SERVICE: &'static str = "get_events";
//!     const RESPONSE: ResponseKind = ResponseKind::Optional;
//!
//!     fn target(&self) -> Option<&Target> {
//!         None
//!     }
//!
//!     fn data(&self) -> Map<String, Value> {
//!         Map::new()
//!     }
//! }
//!
//! fn ask(caller: &Caller) {
//!     drop(caller.call_for_response(&GetEvents));
//!     drop(caller.query(&GetEvents));
//!     drop(caller.call(&GetEvents));
//! }
//!
//! // No connection in an example: this only has to build.
//! let caller: Option<Caller> = None;
//! if let Some(caller) = &caller {
//!     ask(caller);
//! }
//! ```
//!
//! The same with a service that never answers does not build (E0080: the check failed, with
//! the message "this service never answers with data"):
//!
//! ```compile_fail,E0080
//! use crabode::call::Caller;
//! use crabode::service::{Map, ResponseKind, Service, Target, Value};
//!
//! /// A service that never answers.
//! struct TurnOn;
//!
//! impl Service for TurnOn {
//!     const DOMAIN: &'static str = "light";
//!     const SERVICE: &'static str = "turn_on";
//!     const RESPONSE: ResponseKind = ResponseKind::None;
//!
//!     fn target(&self) -> Option<&Target> {
//!         None
//!     }
//!
//!     fn data(&self) -> Map<String, Value> {
//!         Map::new()
//!     }
//! }
//!
//! fn ask(caller: &Caller) {
//!     drop(caller.call_for_response(&TurnOn)); // does not compile
//! }
//!
//! let caller: Option<Caller> = None;
//! if let Some(caller) = &caller {
//!     ask(caller);
//! }
//! ```
//!
//! # Dry-run mode
//!
//! In [`Mode::DryRun`] no service call is sent. Each one is logged instead, at info level,
//! with the fields `domain`, `service`, `target` and `data` (both as compact JSON; `target`
//! is left out for a call without one) and `return_response`, so that a log reader can put
//! it next to what the automation it shadows did. [`call`](Caller::call) returns
//! [`Outcome::DryRun`].
//!
//! A call for an answer cannot be answered without being sent:
//! [`call_for_response`](Caller::call_for_response) fails with
//! [`ServiceErrorKind::DryRun`]. For a service that only reads (a weather forecast, the
//! events of a calendar) there is [`query`](Caller::query): the same call, sent in dry-run
//! mode as well. That it changes nothing is the caller's promise; nothing checks it.
//!
//! Two things differ from live mode and cannot be helped. Nothing that was not sent has a
//! context, so in dry-run mode no change is [the program's own](Caller::is_own): what the
//! automation next to it did looks like someone else's doing. And an automation that
//! waits for the effect of its own call waits for the other one's.
//!
//! # Whose change was it?
//!
//! Home Assistant gives every service call a *context* and writes its id into the states
//! the call changes. A `Caller` remembers the context ids of the calls it sent, and
//! [`is_own`](Caller::is_own) asks whether a [`Change`] carries one of them: as the id of
//! its new state's context, or as that context's parent (the entities changed by a script
//! or an automation that the call started, and also by an automation of Home Assistant's
//! that reacted to a change the call made).
//!
//! **The reply and the change race.** The id is made by Home Assistant and is only known
//! here when the reply to the call arrives, and Home Assistant replies when the service
//! has *finished*. A state the service writes while it runs is therefore sent before the
//! reply; a state a device reports afterwards comes after it. Both orders are normal. So:
//!
//! - [`is_own`](Caller::is_own) answers from what is known at that instant. Once a call has
//!   returned, every change it caused is recognised, whenever it arrived. Asked before
//!   that (by another task, or in another branch of a `select!`), it says `false` for a
//!   change of a call that has not returned yet, whichever of the two Home Assistant sent
//!   first.
//! - [`is_own_settled`](Caller::is_own_settled) closes that gap: when it does not know the
//!   context, it waits until every call that had been started before it was asked has got
//!   its reply or failed, and answers then. A call is tracked to its reply even if the
//!   future that made it is dropped (a `select!` that went another way).
//!
//! What neither can do:
//!
//! - A call whose reply never came ([outcome unknown](ServiceError::outcome_unknown)) has no
//!   known context. Changes it caused that arrived before the connection ended are not
//!   recognised.
//! - The memory is bounded: the ids of the last [`CallerOptions::own_contexts`] calls, each
//!   for [`CallerOptions::own_context_lifetime`]. A change that comes later than that (the
//!   end of a long script) is not recognised.
//! - The context on a state is Home Assistant's attribution, not a proof. For a state that a
//!   device reports by itself after a call, Home Assistant keeps the call's context on the
//!   entity for a few seconds (five, at the time of writing): a slow device's change may
//!   come without it, and someone pressing the switch on the wall within those seconds gets
//!   it too.
//! - [`is_own_settled`](Caller::is_own_settled) waits for as long as the slowest call that
//!   was in flight takes. A call to a script answers when the script is done.
//!
//! What is here about Home Assistant's side (when it replies, the five seconds, the parent
//! of a context) describes its behaviour as far as it is known to the authors; it has not
//! been measured against a running Home Assistant.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Poll;
use std::time::Duration;

use crabode_client::{CallError, Client, Delivery, ErrorCode, Refusal};
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::Instant;
use tracing::Instrument;

use crate::cache::Change;
use crate::limit::{CallLimit, Limiter};
use crate::live::LiveStates;
use crate::service::{ResponseKind, Service, ServiceCall, Target, Unsupported};
use crate::state::Context;

mod command;

pub use command::{CommandError, CommandErrorKind, CommandOutcome};

// ---------------------------------------------------------------------------------------------
// What can be called
// ---------------------------------------------------------------------------------------------

mod sealed {
    pub trait Sealed {}
}

/// Something a [`Caller`] can send: a typed service (anything that implements [`Service`],
/// which the generated type of each service does) or a [`ServiceCall`] built by hand.
///
/// There is nothing to implement: the trait is closed.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a service call",
    label = "neither a type that implements `Service` nor a `ServiceCall`",
    note = "pass a generated service (`&light::PORCH.turn_on()`) or a `&ServiceCall`"
)]
pub trait ToServiceCall: sealed::Sealed {
    /// Whether the service answers with data. `None`: not known (a call built by hand).
    #[doc(hidden)]
    const RESPONSE: Option<ResponseKind>;

    /// The call in the form it has on the wire.
    fn to_service_call(&self) -> ServiceCall;
}

impl<S: Service + ?Sized> sealed::Sealed for S {}

impl<S: Service + ?Sized> ToServiceCall for S {
    const RESPONSE: Option<ResponseKind> = Some(S::RESPONSE);

    /// [`ServiceCall::of`]: the answer is asked for when the service only works that way.
    fn to_service_call(&self) -> ServiceCall {
        ServiceCall::of(self)
    }
}

impl sealed::Sealed for ServiceCall {}

impl ToServiceCall for ServiceCall {
    const RESPONSE: Option<ResponseKind> = None;

    fn to_service_call(&self) -> ServiceCall {
        self.clone()
    }
}

/// Whether `C` can be asked for its answer: everything but a service that never has one.
const fn answers<C: ToServiceCall + ?Sized>() -> bool {
    !matches!(C::RESPONSE, Some(ResponseKind::None))
}

// ---------------------------------------------------------------------------------------------
// Mode, options, outcome, error
// ---------------------------------------------------------------------------------------------

/// Whether service calls are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Mode {
    /// Calls are sent.
    #[default]
    Live,
    /// Calls are logged and not sent, so that an automation can run next to the one it is
    /// to replace. See the [module documentation](self#dry-run-mode).
    DryRun,
}

/// Settings of a [`Caller`]. Start from [`CallerOptions::default`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CallerOptions {
    /// Whether calls are sent. Default: [`Mode::Live`].
    ///
    /// [`RuntimeBuilder::caller_options`](crate::runtime::RuntimeBuilder::caller_options) takes
    /// only `DryRun` from it (like `dry_run(true)`); a `Live` here does not override a dry-run
    /// choice made with the builder.
    pub mode: Mode,
    /// How many context ids of sent calls are remembered, for [`Caller::is_own`]. When
    /// there are more, the oldest is forgotten. Zero: none are remembered. Default: 4096.
    pub own_contexts: usize,
    /// How long the context id of a call is remembered, from its reply on. Default: one
    /// hour.
    pub own_context_lifetime: Duration,
    /// How fast calls may be made. Default: [no limit](CallLimit::unlimited) (the runtime
    /// gives each automation [its own, by default 100 calls and one more per
    /// second](crate::limit)).
    pub limit: CallLimit,
}

impl Default for CallerOptions {
    fn default() -> Self {
        Self {
            mode: Mode::Live,
            own_contexts: 4096,
            own_context_lifetime: Duration::from_secs(60 * 60),
            limit: CallLimit::unlimited(),
        }
    }
}

impl CallerOptions {
    /// Sets [`mode`](Self::mode).
    #[must_use]
    pub fn with_mode(mut self, mode: Mode) -> Self {
        self.mode = mode;
        self
    }

    /// Sets [`own_contexts`](Self::own_contexts).
    #[must_use]
    pub fn with_own_contexts(mut self, own_contexts: usize) -> Self {
        self.own_contexts = own_contexts;
        self
    }

    /// Sets [`own_context_lifetime`](Self::own_context_lifetime).
    #[must_use]
    pub fn with_own_context_lifetime(mut self, lifetime: Duration) -> Self {
        self.own_context_lifetime = lifetime;
        self
    }

    /// Sets [`limit`](Self::limit).
    #[must_use]
    pub fn with_limit(mut self, limit: CallLimit) -> Self {
        self.limit = limit;
        self
    }
}

/// What became of a service call that did not fail. See [`Caller::call`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// Home Assistant carried the call out.
    Sent {
        /// The id of the context Home Assistant gave the call: the states it changes
        /// carry it. `None` if the reply had none, which Home Assistant does not do.
        context: Option<String>,
    },
    /// The call was aimed at a list with nothing in it. Nothing was sent: there was nothing
    /// to do.
    EmptyTarget,
    /// Dry-run mode: the call was logged and not sent.
    DryRun,
}

impl Outcome {
    /// Whether the call was sent and carried out.
    #[must_use]
    pub fn was_sent(&self) -> bool {
        matches!(self, Self::Sent { .. })
    }

    /// The context id of a call that was sent.
    #[must_use]
    pub fn context_id(&self) -> Option<&str> {
        match self {
            Self::Sent { context } => context.as_deref(),
            _ => None,
        }
    }
}

/// Why a service call failed: [which service](Self::service_id), and
/// [what happened](Self::kind).
///
/// See the [module documentation](self#errors-and-whether-repeating-is-safe) for what each
/// case says about repeating the call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{domain}.{service}: {kind}")]
pub struct ServiceError {
    domain: String,
    service: String,
    kind: ServiceErrorKind,
}

/// What a refusal says about whether the call was carried out: Home Assistant answers
/// `timeout` when a handler ran out of time after it had started, so then it is not known.
pub(crate) fn refusal_delivery(refusal: &Refusal) -> Delivery {
    if refusal.code == ErrorCode::Timeout {
        Delivery::Unknown
    } else {
        Delivery::Refused
    }
}

/// Polls `exchange` once, here, so that what it sends goes out in the order of the first polls,
/// and if it is not done then runs it on a task of its own to the end: what it records
/// (the context of a call that was sent) is recorded even if the caller stops waiting.
/// `None` if that task was stopped, with the Tokio runtime.
pub(crate) async fn finish_in_order<F>(exchange: F) -> Option<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let mut exchange = Box::pin(exchange);
    let first = std::future::poll_fn(|cx| Poll::Ready(exchange.as_mut().poll(cx))).await;
    match first {
        Poll::Ready(result) => Some(result),
        Poll::Pending => tokio::spawn(exchange).await.ok(),
    }
}

impl ServiceError {
    pub(crate) fn new(call: &ServiceCall, kind: ServiceErrorKind) -> Self {
        Self {
            domain: call.domain().to_owned(),
            service: call.service().to_owned(),
            kind,
        }
    }

    /// What happened.
    #[must_use]
    pub fn kind(&self) -> &ServiceErrorKind {
        &self.kind
    }

    /// The domain of the service: `light` in `light.turn_on`.
    #[must_use]
    pub fn domain(&self) -> &str {
        &self.domain
    }

    /// The name of the service: `turn_on` in `light.turn_on`.
    #[must_use]
    pub fn service(&self) -> &str {
        &self.service
    }

    /// The service as Home Assistant writes it: `light.turn_on`.
    #[must_use]
    pub fn service_id(&self) -> String {
        format!("{}.{}", self.domain, self.service)
    }

    /// What is known of what Home Assistant did with the call, which is what decides whether
    /// it may be sent again. See [`Delivery`].
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode::Delivery;
    /// use crabode::call::{Caller, Mode};
    /// use crabode::service::ServiceCall;
    /// use crabode::testing::FakeHa;
    ///
    /// let fake = FakeHa::new();
    /// // In a program: `Caller::new(client, Mode::DryRun)`, or `ha.caller()` in an automation.
    /// let caller = Caller::new(fake.connect().await?, Mode::DryRun);
    /// let forecast = ServiceCall::new("weather", "get_forecasts");
    /// let error = caller.call_for_response(&forecast).await.expect_err("dry run has no answer");
    /// // Dry-run mode kept it back, so sending it again cannot make it happen twice.
    /// assert_eq!(error.delivery(), Delivery::NotSent);
    /// assert!(error.not_sent() && !error.outcome_unknown());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn delivery(&self) -> Delivery {
        match &self.kind {
            ServiceErrorKind::NullFields { .. }
            | ServiceErrorKind::Unsupported(_)
            | ServiceErrorKind::NotSent
            | ServiceErrorKind::DryRun
            | ServiceErrorKind::EmptyTarget
            | ServiceErrorKind::RateLimited => Delivery::NotSent,
            ServiceErrorKind::Refused(refusal) => refusal_delivery(refusal),
            ServiceErrorKind::NoResponse | ServiceErrorKind::Unreadable(_) => Delivery::Done,
            ServiceErrorKind::OutcomeUnknown => Delivery::Unknown,
        }
    }

    /// Whether it is certain that Home Assistant never got the call, so that sending it
    /// again cannot make it happen twice: [`delivery`](Self::delivery) is
    /// [`Delivery::NotSent`].
    #[must_use]
    pub fn not_sent(&self) -> bool {
        self.delivery() == Delivery::NotSent
    }

    /// Whether the call may or may not have been carried out: it was sent, and the
    /// connection ended before the reply, or Home Assistant answered `timeout` (its service
    /// ran out of time, with the work possibly done). [`delivery`](Self::delivery) is
    /// [`Delivery::Unknown`].
    #[must_use]
    pub fn outcome_unknown(&self) -> bool {
        self.delivery() == Delivery::Unknown
    }
}

/// What happened to a service call that failed. See [`ServiceError`].
///
/// The enum may grow. Code that decides whether to repeat a call should treat a variant it
/// does not know like [`OutcomeUnknown`](Self::OutcomeUnknown).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ServiceErrorKind {
    /// Fields of the call are `null`: a number that was NaN or infinite (JSON has no such
    /// number), or a `null` that was put there. Nothing was sent.
    #[error("not sent: {} not a number (NaN or infinite) or null", field_list(.fields))]
    NullFields {
        /// The keys of the fields.
        fields: Vec<String>,
    },
    /// The call needs a feature or a colour mode that an entity named in its target does not
    /// report: the entity, the field (or the service itself) and what it lacks. Nothing was
    /// sent. [`ServiceCall::unchecked`] sends it all the same.
    #[error("not sent: {0}")]
    Unsupported(Box<Unsupported>),
    /// The connection had already ended. Nothing was sent.
    #[error("not sent: the connection is closed")]
    NotSent,
    /// The call was sent, and the connection ended before the reply. Home Assistant may or
    /// may not have carried it out.
    #[error("the connection ended before the reply: the call may or may not have happened")]
    OutcomeUnknown,
    /// Home Assistant answered with an error, such as `not_found`,
    /// `service_validation_error` or `home_assistant_error`.
    #[error("Home Assistant refused the call: {0}")]
    Refused(Refusal),
    /// Dry-run mode: the call was logged and not sent, and it was made for its answer,
    /// which there is none of. See [`Caller::query`] for services that only read.
    #[error("not sent (dry run), so there is no answer")]
    DryRun,
    /// The call was made for its answer and was aimed at a list with nothing in it.
    /// Nothing was sent.
    #[error("not sent: the target is empty, so there is no answer")]
    EmptyTarget,
    /// The caller has made calls faster than its [limit](crate::limit) allows. The call
    /// was not sent and not delayed: it is the loop that has to wait.
    #[error("not sent: too many service calls too fast (the call limit is used up)")]
    RateLimited,
    /// Home Assistant carried the call out, and its reply had no response data.
    #[error("Home Assistant carried the call out, but its reply has no response data")]
    NoResponse,
    /// Home Assistant carried the call out, and its answer is not in the shape it gives this
    /// service. See [`answer`](crate::answer).
    #[error("Home Assistant carried the call out, but {0}")]
    Unreadable(crate::answer::Unreadable),
}

/// "the field `a` is", "the fields `a`, `b` are".
fn field_list(fields: &[String]) -> String {
    let names: Vec<String> = fields.iter().map(|field| format!("`{field}`")).collect();
    match names.as_slice() {
        [one] => format!("the field {one} is"),
        many => format!("the fields {} are", many.join(", ")),
    }
}

// ---------------------------------------------------------------------------------------------
// The caller
// ---------------------------------------------------------------------------------------------

/// Sends service calls over one connection. See the [module documentation](self).
///
/// A `Caller` is a handle: cloning it is cheap, and every clone shares the connection, the
/// mode, the [call limit](crate::limit) and the memory of the calls that were sent.
/// [`with_mode`](Self::with_mode) and [`with_limit`](Self::with_limit) make a clone that
/// differs in one of those.
#[derive(Debug, Clone)]
pub struct Caller {
    client: Client,
    mode: Mode,
    own: Arc<Own>,
    limiter: Arc<Limiter>,
    /// The states calls are checked against: what the entities support.
    states: Option<LiveStates>,
}

/// What a call that was not refused here came to.
enum Done {
    Sent(Reply),
    EmptyTarget,
    DryRun,
}

/// What is read from the `result` of a `call_service` command.
struct Reply {
    context: Option<String>,
    response: Option<Value>,
}

impl Reply {
    fn read(result: Value) -> Self {
        // `{"context": {"id": .., "parent_id": .., "user_id": ..}, "response": ..}`. The
        // short form of a context (the id alone) is what states have; it is read too.
        let context = match result.get("context") {
            Some(Value::String(id)) => Some(id.clone()),
            Some(context) => context.get("id").and_then(Value::as_str).map(str::to_owned),
            None => None,
        };
        let response = match result {
            Value::Object(mut result) => result.remove("response"),
            _ => None,
        };
        Self { context, response }
    }
}

/// The target of a call as compact JSON, for a log line.
struct TargetJson<'a>(&'a Target);

impl fmt::Display for TargetJson<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Value::Object(self.0.to_json()), f)
    }
}

/// The target of a call for a log line: nothing for a call without one.
fn log_target(call: &ServiceCall) -> Option<tracing::field::DisplayValue<TargetJson<'_>>> {
    call.target_ref()
        .filter(|target| !target.is_empty())
        .map(|target| tracing::field::display(TargetJson(target)))
}

impl Caller {
    /// A caller on `client`, with the default settings but for the mode.
    #[must_use]
    pub fn new(client: Client, mode: Mode) -> Self {
        Self::with_options(client, CallerOptions::default().with_mode(mode))
    }

    /// A caller on `client`.
    #[must_use]
    #[expect(clippy::needless_pass_by_value)]
    pub fn with_options(client: Client, options: CallerOptions) -> Self {
        Self {
            client,
            mode: options.mode,
            own: Arc::new(Own::new(options.own_contexts, options.own_context_lifetime)),
            limiter: Limiter::new(None, options.limit),
            states: None,
        }
    }

    /// A caller on another connection that keeps the mode, the limit and the memory of
    /// this one's calls: after a reconnect, the states that this program changed before it
    /// are still [its own](Self::is_own_context).
    #[must_use]
    pub fn with_client(&self, client: Client) -> Self {
        Self {
            client,
            ..self.clone()
        }
    }

    /// A caller in another mode on the same connection, with the same memory of the
    /// program's own calls and the same call limit (and the same bucket of it).
    ///
    /// That is how one automation runs in [dry-run mode](Mode::DryRun) next to others that
    /// are live: what each of them sent is still [the program's own](Self::is_own) for all.
    #[must_use]
    pub fn with_mode(&self, mode: Mode) -> Self {
        Self {
            mode,
            ..self.clone()
        }
    }

    /// A caller with another [limit](crate::limit), and a new, full bucket of its own; the
    /// connection, the mode and the memory of the program's own calls stay shared.
    #[must_use]
    pub fn with_limit(&self, limit: CallLimit) -> Self {
        Self {
            limiter: Limiter::new(None, limit),
            ..self.clone()
        }
    }

    /// A caller that checks calls against `states` before it sends them: a call of a generated
    /// service that needs a feature or a colour mode that an entity named in it does not report
    /// is refused with [`ServiceErrorKind::Unsupported`] (see
    /// [`ServiceCall::check_support`]). A caller without states checks nothing of the kind.
    /// The runtime gives the caller of every automation the states of its connection.
    #[must_use]
    pub fn with_states(&self, states: LiveStates) -> Self {
        Self {
            states: Some(states),
            ..self.clone()
        }
    }

    /// A caller that takes its calls out of `limiter`, which belongs to an automation.
    pub(crate) fn with_limiter(&self, limiter: Arc<Limiter>) -> Self {
        Self {
            limiter,
            ..self.clone()
        }
    }

    /// Whether calls are sent.
    #[must_use]
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Whether this caller is in [dry-run mode](Mode::DryRun).
    #[must_use]
    pub fn is_dry_run(&self) -> bool {
        self.mode == Mode::DryRun
    }

    /// The connection.
    #[must_use]
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Sends a service call and waits until Home Assistant has carried it out.
    ///
    /// `call` is a typed service or a [`ServiceCall`]. The outcome is one of three:
    /// [sent](Outcome::Sent), with the id of its context; [skipped](Outcome::EmptyTarget),
    /// because its target was an empty list; or, in dry-run mode,
    /// [only logged](Outcome::DryRun).
    ///
    /// An answer of the service is not asked for, except where the service only works that
    /// way, and is dropped then: see [`call_for_response`](Self::call_for_response).
    ///
    /// Nothing happens until the returned future is polled. It does not borrow `call`.
    /// Calls are sent in the order their futures are first polled. Dropping the future
    /// does not take back a call that was sent, and its context is still remembered when
    /// the reply comes.
    ///
    /// # Errors
    ///
    /// See [`ServiceErrorKind`]. Nothing is retried.
    ///
    /// # Panics
    ///
    /// If the future is polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, and not undone once sent: the call is sent on the first poll. Dropped before
    /// that, nothing is sent; after it, dropping the future gives up only the answer. What it
    /// caused is still the program's own.
    pub fn call<C: ToServiceCall + ?Sized>(
        &self,
        call: &C,
    ) -> impl Future<Output = Result<Outcome, ServiceError>> + Send + use<C> {
        let call = call.to_service_call();
        let caller = self.clone();
        async move {
            match caller.dispatch(&call, false).await? {
                Done::Sent(reply) => Ok(Outcome::Sent {
                    context: reply.context,
                }),
                Done::EmptyTarget => Ok(Outcome::EmptyTarget),
                Done::DryRun => Ok(Outcome::DryRun),
            }
        }
    }

    /// Sends a service call, asks for the data the service answers with, and returns it.
    ///
    /// For a service of an entity, Home Assistant's answer is an object with a key per
    /// entity.
    ///
    /// A service that never answers is not accepted: for a typed service that is an error
    /// when the program is built, for a [`ServiceCall`] Home Assistant refuses it. See the
    /// [module documentation](self#services-that-answer).
    ///
    /// Otherwise like [`call`](Self::call).
    ///
    /// # Errors
    ///
    /// See [`ServiceErrorKind`]. Where [`call`](Self::call) has an outcome without an
    /// answer, this has an error: [`DryRun`](ServiceErrorKind::DryRun) in dry-run mode (use
    /// [`query`](Self::query) for a service that only reads), and
    /// [`EmptyTarget`](ServiceErrorKind::EmptyTarget) for a target with nothing in it.
    ///
    /// # Panics
    ///
    /// If the future is polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: the call is sent on the first poll. Dropped before that, nothing is sent;
    /// after it, dropping the future gives up only the data.
    pub fn call_for_response<C: ToServiceCall + ?Sized>(
        &self,
        call: &C,
    ) -> impl Future<Output = Result<Value, ServiceError>> + Send + use<C> {
        const {
            assert!(
                answers::<C>(),
                "this service never answers with data: send it with `call`"
            );
        }
        self.respond(call.to_service_call(), false)
    }

    /// Like [`call_for_response`](Self::call_for_response), and sent **in dry-run mode
    /// too**: for a service that only reads, such as a weather forecast or the events of a
    /// calendar, which an automation needs in order to decide anything at all.
    ///
    /// That the service changes nothing is the caller's promise. Nothing checks it: a
    /// service that does act, called through here, acts in dry-run mode.
    ///
    /// # Errors
    ///
    /// As [`call_for_response`](Self::call_for_response), without the dry-run error.
    ///
    /// # Panics
    ///
    /// If the future is polled outside a Tokio runtime.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: the call is sent on the first poll. Dropped before that, nothing is sent;
    /// after it, dropping the future gives up only the data.
    pub fn query<C: ToServiceCall + ?Sized>(
        &self,
        call: &C,
    ) -> impl Future<Output = Result<Value, ServiceError>> + Send + use<C> {
        const {
            assert!(
                answers::<C>(),
                "this service never answers with data: it is not a query"
            );
        }
        self.respond(call.to_service_call(), true)
    }

    /// Whether a change was caused by a call this caller sent, as far as is known at this
    /// instant: the context of its new state, or the parent of that context, is one of the
    /// remembered ones. False for a removal.
    ///
    /// The reply to a call can arrive after the change the call caused; until it has, this
    /// says `false`. See the [module documentation](self#whose-change-was-it) for that and
    /// for the other limits, and [`is_own_settled`](Self::is_own_settled) for the answer
    /// that waits.
    #[must_use]
    pub fn is_own(&self, change: &Change) -> bool {
        change
            .new
            .as_ref()
            .is_some_and(|state| self.is_own_context(&state.context))
    }

    /// Whether a context is that of a call this caller sent, or a child of one. Like
    /// [`is_own`](Self::is_own), for a context from anywhere:
    /// [`RawState::context`](crate::RawState).
    #[must_use]
    pub fn is_own_context(&self, context: &Context) -> bool {
        self.own.state().knows(context, self.own.lifetime)
    }

    /// Whether a change was caused by a call this caller sent, once that can be said: like
    /// [`is_own`](Self::is_own), but when the context is not a known one, it first waits
    /// until every call that had been started before this was asked has got its reply (or
    /// has failed).
    ///
    /// It returns at once when the context is known or when no call is in flight. It can
    /// wait for as long as the slowest of those calls takes. A call that is started while
    /// it waits does not hold it up.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits, and dropping it changes nothing.
    pub async fn is_own_settled(&self, change: &Change) -> bool {
        match &change.new {
            Some(state) => self.is_own_context_settled(&state.context).await,
            None => false,
        }
    }

    /// [`is_own_settled`](Self::is_own_settled) for a context from anywhere.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits, and dropping it changes nothing. See
    /// [`is_own_settled`](Self::is_own_settled).
    pub async fn is_own_context_settled(&self, context: &Context) -> bool {
        // Subscribed before the first look: nothing that settles after it is missed.
        let mut settled = self.own.settled.subscribe();
        let mut horizon = None;
        loop {
            {
                let state = self.own.state();
                if state.knows(context, self.own.lifetime) {
                    return true;
                }
                // Only the calls that were started before the question was asked can have
                // caused a change that was already there to ask about.
                let horizon = *horizon.get_or_insert(state.next_flight);
                if state
                    .in_flight
                    .first()
                    .is_none_or(|&oldest| oldest >= horizon)
                {
                    return false;
                }
            }
            if settled.changed().await.is_err() {
                // The sender lives in `self.own`: this cannot happen.
                return false;
            }
        }
    }

    /// A call for its answer.
    fn respond(
        &self,
        call: ServiceCall,
        even_in_dry_run: bool,
    ) -> impl Future<Output = Result<Value, ServiceError>> + Send + use<> {
        let call = call.return_response(true);
        let caller = self.clone();
        async move {
            let kind = match caller.dispatch(&call, even_in_dry_run).await? {
                Done::Sent(Reply {
                    response: Some(response),
                    ..
                }) => return Ok(response),
                Done::Sent(_) => ServiceErrorKind::NoResponse,
                Done::EmptyTarget => ServiceErrorKind::EmptyTarget,
                Done::DryRun => ServiceErrorKind::DryRun,
            };
            Err(ServiceError::new(&call, kind))
        }
    }

    /// The checks, the mode, and then the connection.
    async fn dispatch(
        &self,
        call: &ServiceCall,
        even_in_dry_run: bool,
    ) -> Result<Done, ServiceError> {
        let null_fields = call.null_fields();
        if !null_fields.is_empty() {
            let fields = null_fields.into_iter().map(str::to_owned).collect();
            let error = ServiceError::new(call, ServiceErrorKind::NullFields { fields });
            tracing::debug!(
                domain = call.domain(),
                service = call.service(),
                %error,
                "service call not sent: a field is null"
            );
            return Err(error);
        }
        if call.has_empty_target() {
            tracing::debug!(
                domain = call.domain(),
                service = call.service(),
                data = %call.service_data(),
                "service call skipped: its target is empty"
            );
            return Ok(Done::EmptyTarget);
        }
        if let Some(states) = &self.states
            && let Err(unsupported) = states.read(|cache| call.check_support(cache))
        {
            let error =
                ServiceError::new(call, ServiceErrorKind::Unsupported(Box::new(unsupported)));
            tracing::debug!(
                domain = call.domain(),
                service = call.service(),
                %error,
                "service call not sent: an entity does not support it"
            );
            return Err(error);
        }
        // After the checks above: what they turn away would not have been sent.
        if !self.limiter.admit() {
            return Err(ServiceError::new(call, ServiceErrorKind::RateLimited));
        }
        if self.mode == Mode::DryRun && !even_in_dry_run {
            tracing::info!(
                domain = call.domain(),
                service = call.service(),
                target = log_target(call),
                data = %call.service_data(),
                return_response = call.returns_response(),
                "dry run: service call not sent"
            );
            return Ok(Done::DryRun);
        }
        tracing::debug!(
            domain = call.domain(),
            service = call.service(),
            target = log_target(call),
            data = %call.service_data(),
            return_response = call.returns_response(),
            "calling service"
        );
        self.send(call).await.map(Done::Sent)
    }

    /// Sends the command and waits for its reply.
    async fn send(&self, call: &ServiceCall) -> Result<Reply, ServiceError> {
        let command = call.to_command();
        let client = self.client.clone();
        let flight = self.own.take_off();
        // What a failure is called, and what the log lines say.
        let failed = ServiceError::new(call, ServiceErrorKind::OutcomeUnknown);
        let exchange = async move {
            let result = client.call("call_service", command).await;
            let (domain, service) = (failed.domain.as_str(), failed.service.as_str());
            match result {
                Ok(result) => {
                    let reply = Reply::read(result);
                    // In one step: the context is known, and the call is no longer in flight.
                    flight.land(reply.context.as_deref());
                    tracing::debug!(
                        domain,
                        service,
                        context = reply.context.as_deref(),
                        "service call carried out"
                    );
                    Ok(reply)
                }
                Err(error) => {
                    drop(flight);
                    let kind = match error {
                        CallError::NotSent | CallError::InvalidFields => ServiceErrorKind::NotSent,
                        CallError::Refused(refusal) => ServiceErrorKind::Refused(refusal),
                        // `OutcomeUnknown`, and whatever the client may tell apart one day:
                        // without knowing better, the call may have happened. (The fields
                        // are always an object, so `InvalidFields` does not come up.)
                        _ => ServiceErrorKind::OutcomeUnknown,
                    };
                    let error = ServiceError { kind, ..failed };
                    tracing::debug!(
                        domain = error.domain,
                        service = error.service,
                        %error,
                        "service call failed"
                    );
                    Err(error)
                }
            }
        };
        // Commands reach the connection in the order the calls were first polled. The task
        // is stopped only with the Tokio runtime, after the command was sent.
        match finish_in_order(exchange.in_current_span()).await {
            Some(result) => result,
            None => Err(ServiceError::new(call, ServiceErrorKind::OutcomeUnknown)),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The contexts of the calls that were sent
// ---------------------------------------------------------------------------------------------

/// The memory of a [`Caller`] and its clones.
#[derive(Debug)]
struct Own {
    state: Mutex<OwnState>,
    /// Told whenever a call stops being in flight.
    settled: watch::Sender<()>,
    capacity: usize,
    lifetime: Duration,
}

#[derive(Debug, Default)]
struct OwnState {
    /// The context ids of the calls that were sent, with the time each became known.
    known: HashMap<Arc<str>, Instant>,
    /// The same, oldest first: each id of `known` once.
    order: VecDeque<(Instant, Arc<str>)>,
    /// The number the next call gets. Calls are numbered in the order they are sent.
    next_flight: u64,
    /// The calls that were sent and have no reply yet.
    in_flight: BTreeSet<u64>,
}

impl Own {
    fn new(capacity: usize, lifetime: Duration) -> Self {
        Self {
            state: Mutex::new(OwnState::default()),
            settled: watch::Sender::new(()),
            capacity,
            lifetime,
        }
    }

    /// The state is whole after every statement that changes it, so a panic elsewhere
    /// while it was locked did not break it.
    fn state(&self) -> MutexGuard<'_, OwnState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that a call is about to be sent.
    fn take_off(self: &Arc<Self>) -> Flight {
        let mut state = self.state();
        let number = state.next_flight;
        state.next_flight += 1;
        state.in_flight.insert(number);
        drop(state);
        Flight {
            own: Arc::clone(self),
            number,
        }
    }
}

impl OwnState {
    fn knows(&self, context: &Context, lifetime: Duration) -> bool {
        let now = Instant::now();
        [&context.id, &context.parent_id]
            .into_iter()
            .flatten()
            .any(|id| {
                self.known
                    .get(id.as_str())
                    .is_some_and(|known_at| now.duration_since(*known_at) < lifetime)
            })
    }

    fn remember(&mut self, id: &str, capacity: usize, lifetime: Duration) {
        let now = Instant::now();
        while let Some((known_at, _)) = self.order.front() {
            if now.duration_since(*known_at) < lifetime {
                break;
            }
            if let Some((_, expired)) = self.order.pop_front() {
                self.known.remove(&expired);
            }
        }
        if capacity == 0 {
            return;
        }
        let id: Arc<str> = Arc::from(id);
        if self.known.insert(Arc::clone(&id), now).is_some() {
            // Home Assistant does not give two calls one context. If something else does,
            // the id counts from now, and stays once in the order.
            self.order.retain(|(_, known)| *known != id);
        }
        self.order.push_back((now, id));
        while self.order.len() > capacity {
            if let Some((_, oldest)) = self.order.pop_front() {
                self.known.remove(&oldest);
            }
        }
    }
}

/// A call between being sent and its reply. However it ends (a reply, an error, the task
/// being stopped), the call stops being in flight and whoever waits for that is told.
struct Flight {
    own: Arc<Own>,
    number: u64,
}

impl Flight {
    /// The reply came: remembers its context, and the call is no longer in flight.
    fn land(self, context: Option<&str>) {
        if let Some(context) = context {
            let mut state = self.own.state();
            state.remember(context, self.own.capacity, self.own.lifetime);
            state.in_flight.remove(&self.number);
        }
        // Dropping does the rest.
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.own.state().in_flight.remove(&self.number);
        self.own.settled.send_replace(());
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{OwnState, field_list};
    use crate::state::Context;

    const HOUR: Duration = Duration::from_secs(3600);

    fn context(id: &str) -> Context {
        Context::new(id)
    }

    #[test]
    fn fields_are_listed_as_a_sentence() {
        assert_eq!(field_list(&["a".to_owned()]), "the field `a` is");
        assert_eq!(
            field_list(&["a".to_owned(), "b".to_owned()]),
            "the fields `a`, `b` are"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_memory_holds_each_id_once_and_no_more_than_its_capacity() {
        let mut state = OwnState::default();
        for id in ["a", "b", "a", "c", "a"] {
            state.remember(id, 2, HOUR);
            assert_eq!(state.known.len(), state.order.len());
        }
        // `a` was refreshed last, `c` before it; `b` was the oldest.
        assert!(state.knows(&context("a"), HOUR));
        assert!(state.knows(&context("c"), HOUR));
        assert!(!state.knows(&context("b"), HOUR));
        assert_eq!(state.order.len(), 2);

        // No capacity: nothing is kept.
        let mut state = OwnState::default();
        state.remember("a", 0, HOUR);
        assert!(!state.knows(&context("a"), HOUR));
        assert!(state.known.is_empty() && state.order.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn an_expired_id_is_dropped_when_the_next_one_comes() {
        let mut state = OwnState::default();
        state.remember("a", 8, HOUR);
        tokio::time::advance(HOUR.checked_sub(Duration::from_secs(1)).unwrap()).await;
        state.remember("b", 8, HOUR);
        assert!(state.knows(&context("a"), HOUR));

        tokio::time::advance(Duration::from_secs(1)).await;
        // Not known any more, though still stored until the next id comes.
        assert!(!state.knows(&context("a"), HOUR));
        assert!(state.knows(&context("b"), HOUR));
        assert_eq!(state.known.len(), 2);
        state.remember("c", 8, HOUR);
        assert_eq!(state.known.len(), 2);
        assert!(!state.known.contains_key("a"));
    }
}

#[cfg(test)]
mod delivery_tests {
    use crabode_client::{Delivery, ErrorCode, Refusal};

    use super::{ServiceCall, ServiceError, ServiceErrorKind};

    #[test]
    fn every_kind_of_failure_has_one_delivery() {
        let refused = |code: ErrorCode| ServiceErrorKind::Refused(Refusal::new(code, "made up"));
        let cases = [
            (
                ServiceErrorKind::NullFields {
                    fields: vec!["brightness".to_owned()],
                },
                Delivery::NotSent,
            ),
            (ServiceErrorKind::NotSent, Delivery::NotSent),
            (ServiceErrorKind::DryRun, Delivery::NotSent),
            (ServiceErrorKind::EmptyTarget, Delivery::NotSent),
            (ServiceErrorKind::RateLimited, Delivery::NotSent),
            (ServiceErrorKind::OutcomeUnknown, Delivery::Unknown),
            (refused(ErrorCode::Timeout), Delivery::Unknown),
            (refused(ErrorCode::NotFound), Delivery::Refused),
            (refused(ErrorCode::HomeAssistantError), Delivery::Refused),
            (ServiceErrorKind::NoResponse, Delivery::Done),
        ];
        let call = ServiceCall::new("light", "turn_on");
        for (kind, delivery) in cases {
            let error = ServiceError::new(&call, kind.clone());
            assert_eq!(error.delivery(), delivery, "{kind:?}");
            assert_eq!(error.not_sent(), delivery == Delivery::NotSent, "{kind:?}");
            assert_eq!(
                error.outcome_unknown(),
                delivery == Delivery::Unknown,
                "{kind:?}"
            );
        }
    }
}
