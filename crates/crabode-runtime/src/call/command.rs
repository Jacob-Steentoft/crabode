//! Typed WebSocket commands through a [`Caller`]: see [`Caller::command`] and [`Caller::act`].

use std::future::Future;
use std::task::Poll;

use crabode_client::command::{
    Acts, Command, Observes, ReadOnly, RenderTemplate, SubscribeCommand, TemplateEvent,
    TypedSubscription, read_result,
};
use crabode_client::{CallError, Delivery, ErrorCode, Refusal};
use serde_json::Value;
use tracing::Instrument;

use super::{Caller, Mode};

/// Why a command sent through a [`Caller`] or [`Ha`](crate::Ha) failed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("`{command}`: {kind}")]
pub struct CommandError {
    command: &'static str,
    kind: CommandErrorKind,
}

impl CommandError {
    pub(crate) fn new(command: &'static str, kind: CommandErrorKind) -> Self {
        Self { command, kind }
    }

    pub(crate) fn from_call(command: &'static str, error: CallError) -> Self {
        let kind = match error {
            CallError::NotSent => CommandErrorKind::NotSent,
            CallError::Refused(refusal) => CommandErrorKind::Refused(refusal),
            CallError::InvalidFields => CommandErrorKind::InvalidFields,
            CallError::InvalidResult(problem) => CommandErrorKind::InvalidResult(problem),
            _ => CommandErrorKind::OutcomeUnknown,
        };
        Self::new(command, kind)
    }

    /// The `type` of the command, such as `fire_event`.
    #[must_use]
    pub fn command(&self) -> &'static str {
        self.command
    }

    /// What happened.
    #[must_use]
    pub fn kind(&self) -> &CommandErrorKind {
        &self.kind
    }

    /// The refusal, if Home Assistant refused the command.
    #[must_use]
    pub fn refusal(&self) -> Option<&Refusal> {
        match &self.kind {
            CommandErrorKind::Refused(refusal) => Some(refusal),
            _ => None,
        }
    }

    /// What is known of what Home Assistant did with the command, which is what decides
    /// whether it may be sent again. See [`Delivery`].
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode_client::command::GetConfig;
    /// use crabode::Delivery;
    /// use crabode::call::Caller;
    /// use crabode::limit::CallLimit;
    /// use crabode::testing::FakeHa;
    /// use std::time::Duration;
    ///
    /// let fake = FakeHa::new();
    /// // In a program: `ha.command(&GetConfig)`, with the `ha` an automation is given.
    /// let options = crabode::call::CallerOptions::default()
    ///     .with_limit(CallLimit::new(1, Duration::from_secs(3600)));
    /// let caller = Caller::with_options(fake.connect().await?, options);
    /// caller.command(&GetConfig).await?;
    /// let error = caller.command(&GetConfig).await.expect_err("the limit is used up");
    /// // Over the call limit: it was not sent, so sending it later cannot make it happen twice.
    /// assert_eq!(error.delivery(), Delivery::NotSent);
    /// assert!(error.not_sent() && !error.outcome_unknown());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn delivery(&self) -> Delivery {
        match &self.kind {
            CommandErrorKind::NotSent
            | CommandErrorKind::RateLimited
            | CommandErrorKind::InvalidFields => Delivery::NotSent,
            CommandErrorKind::Refused(refusal) if refusal.code == ErrorCode::Timeout => {
                Delivery::Unknown
            }
            CommandErrorKind::Refused(_) => Delivery::Refused,
            CommandErrorKind::InvalidResult(_) => Delivery::Done,
            CommandErrorKind::OutcomeUnknown => Delivery::Unknown,
        }
    }

    /// Whether the command was certainly not carried out: it was not sent.
    /// [`delivery`](Self::delivery) is [`Delivery::NotSent`].
    #[must_use]
    pub fn not_sent(&self) -> bool {
        self.delivery() == Delivery::NotSent
    }

    /// Whether the command may or may not have been carried out: it was sent, and the
    /// connection ended before the reply, or Home Assistant answered `timeout`.
    /// [`delivery`](Self::delivery) is [`Delivery::Unknown`].
    #[must_use]
    pub fn outcome_unknown(&self) -> bool {
        self.delivery() == Delivery::Unknown
    }
}

/// What happened to a command that failed. See [`CommandError`].
///
/// The enum may grow; treat a variant you do not know like
/// [`OutcomeUnknown`](Self::OutcomeUnknown).
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum CommandErrorKind {
    /// The connection had already ended. Nothing was sent.
    #[error("not sent: the connection is closed")]
    NotSent,
    /// The command was sent, and the connection ended before the reply. Home Assistant may or
    /// may not have carried it out.
    #[error("the connection ended before the reply: the command may or may not have happened")]
    OutcomeUnknown,
    /// Home Assistant answered with an error.
    #[error("Home Assistant refused the command: {0}")]
    Refused(Refusal),
    /// The caller has sent calls and commands faster than its [limit](crate::limit) allows.
    /// Nothing was sent.
    #[error("not sent: too many calls too fast (the call limit is used up)")]
    RateLimited,
    /// The command could not be written as a JSON object. Nothing was sent.
    #[error("not sent: the command cannot be written as a JSON object")]
    InvalidFields,
    /// Home Assistant carried the command out, and its result is not of the expected shape.
    #[error("Home Assistant carried the command out, but its result could not be read: {0}")]
    InvalidResult(String),
}

/// What a command that does something came to: carried out, with its result, or only logged in
/// dry-run mode.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CommandOutcome<T> {
    /// Home Assistant carried the command out and answered with this.
    Sent(T),
    /// Dry-run mode: the command was logged and not sent.
    DryRun,
}

impl<T> CommandOutcome<T> {
    /// Whether the command was sent.
    #[must_use]
    pub fn was_sent(&self) -> bool {
        matches!(self, Self::Sent(_))
    }

    /// The result, if the command was sent.
    #[must_use]
    pub fn result(&self) -> Option<&T> {
        match self {
            Self::Sent(result) => Some(result),
            Self::DryRun => None,
        }
    }

    /// The result, if the command was sent.
    #[must_use]
    pub fn into_result(self) -> Option<T> {
        match self {
            Self::Sent(result) => Some(result),
            Self::DryRun => None,
        }
    }
}

fn fields<C: Command + ?Sized>(command: &C) -> Result<Value, CommandError> {
    match serde_json::to_value(command) {
        Ok(fields @ (Value::Object(_) | Value::Null)) => Ok(fields),
        _ => Err(CommandError::new(C::TYPE, CommandErrorKind::InvalidFields)),
    }
}

impl Caller {
    /// Sends a command that only reads or computes, such as
    /// [`GetConfig`](crabode_client::command::GetConfig) or
    /// [`ExtractFromTarget`](crabode_client::command::ExtractFromTarget), and reads its result.
    ///
    /// It is sent **in dry-run mode too**, and counts against the [call limit](crate::limit)
    /// like a service call. The command is written out when this is called; nothing is sent
    /// until the returned future is polled.
    ///
    /// # Errors
    ///
    /// See [`CommandErrorKind`]. Nothing is retried.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: the command is sent when `command` is called, and dropping the future gives
    /// up the result only.
    pub fn command<C: ReadOnly + ?Sized>(
        &self,
        command: &C,
    ) -> impl Future<Output = Result<C::Output, CommandError>> + Send + use<C>
    where
        C::Output: Send,
    {
        let fields = fields(command);
        let caller = self.clone();
        async move {
            let fields = fields?;
            if !caller.limiter.admit() {
                return Err(CommandError::new(C::TYPE, CommandErrorKind::RateLimited));
            }
            tracing::debug!(command = C::TYPE, %fields, "sending command");
            let result = caller
                .client
                .call(C::TYPE, fields)
                .await
                .and_then(read_result::<C>);
            result.map_err(|error| {
                let error = CommandError::from_call(C::TYPE, error);
                tracing::debug!(%error, "command failed");
                error
            })
        }
    }

    /// Sends a command that does something, such as
    /// [`FireEvent`](crabode_client::command::FireEvent) or
    /// [`ExecuteScript`](crabode_client::command::ExecuteScript), and reads its result.
    ///
    /// In dry-run mode it is logged and not sent: [`CommandOutcome::DryRun`]. Otherwise the
    /// context of its result is remembered as the program's own, as for a service call, so
    /// [`is_own`](Self::is_own) knows the states and events it causes; that happens even if the
    /// returned future is dropped before the reply. It counts against the
    /// [call limit](crate::limit).
    ///
    /// # Errors
    ///
    /// See [`CommandErrorKind`]. Nothing is retried.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, and not undone: the command is sent when `act` is called, and dropping the
    /// future gives up the result only. In the runtime's own memory the command stays recorded
    /// as its own.
    pub fn act<C: Acts + ?Sized + 'static>(
        &self,
        command: &C,
    ) -> impl Future<Output = Result<CommandOutcome<C::Output>, CommandError>> + Send + use<C>
    where
        C::Output: Send + 'static,
    {
        let fields = fields(command);
        let caller = self.clone();
        async move {
            let fields = fields?;
            if !caller.limiter.admit() {
                return Err(CommandError::new(C::TYPE, CommandErrorKind::RateLimited));
            }
            if caller.mode == Mode::DryRun {
                tracing::info!(command = C::TYPE, %fields, "dry run: command not sent");
                return Ok(CommandOutcome::DryRun);
            }
            tracing::debug!(command = C::TYPE, %fields, "sending command");
            caller.exchange::<C>(fields).await.map(CommandOutcome::Sent)
        }
    }

    /// Renders a template once and returns what it rendered to: text, or a number, a list or an
    /// object when the text looks like one. Sent in dry-run mode too, and counts against the
    /// [call limit](crate::limit). Errors are always [reported](RenderTemplate::report_errors), so
    /// a template that fails does not leave this waiting; warnings are skipped.
    ///
    /// # Errors
    ///
    /// A template that does not compile or fails while rendering, or whose first rendering takes
    /// longer than its [timeout](RenderTemplate::timeout), is [refused](CommandErrorKind::Refused)
    /// with [`ErrorCode::TemplateError`] and the message of Home Assistant. See
    /// [`CommandErrorKind`] for the rest.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: dropping it drops the subscription, which is then cancelled. The command
    /// counts against the call limit once it was admitted.
    pub async fn render_template(&self, template: &RenderTemplate) -> Result<Value, CommandError> {
        const TYPE: &str = <RenderTemplate as SubscribeCommand>::TYPE;
        if !self.limiter.admit() {
            return Err(CommandError::new(TYPE, CommandErrorKind::RateLimited));
        }
        let mut rendered = self
            .subscribe_to(&template.clone().report_errors())
            .await?
            .skip_lagged("rendered templates");
        loop {
            let kind = match rendered.next().await {
                Some(TemplateEvent::Rendered { result, .. }) => return Ok(result),
                Some(TemplateEvent::Error { level, .. }) if level.as_deref() == Some("WARNING") => {
                    continue;
                }
                Some(TemplateEvent::Error { error, .. }) => {
                    CommandErrorKind::Refused(Refusal::new(ErrorCode::TemplateError, error))
                }
                Some(_) => CommandErrorKind::InvalidResult(
                    "an event of render_template that is neither a result nor an error".to_owned(),
                ),
                None => CommandErrorKind::OutcomeUnknown,
            };
            return Err(CommandError::new(TYPE, kind));
        }
    }

    /// Sends a subscribing command, such as
    /// [`SubscribeEvents`](crabode_client::command::SubscribeEvents), and returns its events.
    /// Dropping the stream unsubscribes. Only a subscription that changes nothing
    /// ([`Observes`]) is taken: it works in dry-run mode and does not count against the call
    /// limit. Send one that acts with [`Client::subscribe`](crabode_client::Client::subscribe).
    ///
    /// # Errors
    ///
    /// See [`CommandErrorKind`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: dropping it before it returns drops the subscription, which is then cancelled.
    pub async fn subscribe_to<C: Observes + ?Sized>(
        &self,
        command: &C,
    ) -> Result<TypedSubscription<C::Event>, CommandError> {
        self.client
            .subscribe_to(command)
            .await
            .map_err(|error| CommandError::from_call(C::TYPE, error))
    }

    async fn exchange<C: Acts + ?Sized + 'static>(
        &self,
        fields: Value,
    ) -> Result<C::Output, CommandError>
    where
        C::Output: Send + 'static,
    {
        let client = self.client.clone();
        let flight = self.own.take_off();
        let exchange = async move {
            match client
                .call(C::TYPE, fields)
                .await
                .and_then(read_result::<C>)
            {
                Ok(output) => {
                    let context = C::context(&output).and_then(|context| context.id.as_deref());
                    flight.land(context);
                    tracing::debug!(command = C::TYPE, context, "command carried out");
                    Ok(output)
                }
                Err(error) => {
                    drop(flight);
                    let error = CommandError::from_call(C::TYPE, error);
                    tracing::debug!(%error, "command failed");
                    Err(error)
                }
            }
        };
        let mut exchange = Box::pin(exchange.in_current_span());
        let first = std::future::poll_fn(|cx| Poll::Ready(exchange.as_mut().poll(cx))).await;
        match first {
            Poll::Ready(result) => result,
            Poll::Pending => match tokio::spawn(exchange).await {
                Ok(result) => result,
                Err(_) => Err(CommandError::new(C::TYPE, CommandErrorKind::OutcomeUnknown)),
            },
        }
    }
}
