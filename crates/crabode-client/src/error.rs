//! The error and close-reason types.

use std::fmt;

use serde_json::{Map, Value};
use tokio_tungstenite::tungstenite;

/// Why [`Client::connect`](crate::Client::connect) failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConnectError {
    /// The URL is not one this client understands.
    #[error("invalid Home Assistant URL `{url}`: {reason}")]
    InvalidUrl {
        /// The URL as it was given, without a user and password, query or fragment.
        url: String,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// A setting in [`ClientOptions`](crate::ClientOptions) makes no sense. Nothing was sent.
    #[error("invalid client options: {reason}")]
    InvalidOptions {
        /// What is wrong.
        reason: &'static str,
    },
    /// The URL needs TLS (`https://` or `wss://`), and this build has no TLS support.
    #[error("`{url}` needs TLS, but crabode-client was built without its `rustls` feature")]
    TlsNotEnabled {
        /// The URL as it was given, without a user and password, query or fragment.
        url: String,
    },
    /// The TCP connection, the TLS session or the WebSocket handshake failed.
    #[error("could not connect to Home Assistant: {0}")]
    Transport(#[source] TransportError),
    /// Home Assistant rejected the access token (`auth_invalid`).
    #[error("Home Assistant rejected the access token: {message}")]
    AuthInvalid {
        /// The message Home Assistant sent with the rejection.
        message: String,
    },
    /// The peer sent something other than the Home Assistant authentication messages.
    #[error("unexpected message during authentication: {0}")]
    Protocol(String),
    /// The connection closed before authentication finished.
    #[error("the connection closed during authentication")]
    Closed,
    /// [`Client::connect_to_supervisor`](crate::Client::connect_to_supervisor) found neither a
    /// socket in `SUPERVISOR_SOCKET` nor a token in `SUPERVISOR_TOKEN`: the program does not run
    /// as an app (add-on), or its `config.yaml` lacks `homeassistant_api: true`.
    #[error(
        "neither SUPERVISOR_SOCKET nor SUPERVISOR_TOKEN is set: run as an app (add-on) with `homeassistant_api: true`"
    )]
    NoSupervisorToken,
}

/// An error from the transport under the protocol: I/O, TLS or WebSocket framing.
///
/// Opaque, so that the WebSocket library is not part of this crate's API. Use `Display` or
/// [`std::error::Error::source`] to look inside.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct TransportError(Box<tungstenite::Error>);

impl TransportError {
    pub(crate) fn from_websocket(error: tungstenite::Error) -> Self {
        Self(Box::new(error))
    }
}

impl ConnectError {
    pub(crate) fn from_websocket(error: tungstenite::Error) -> Self {
        Self::Transport(TransportError::from_websocket(error))
    }
}

/// Why a [`call`](crate::Client::call) or [`subscribe`](crate::Client::subscribe) failed.
///
/// The variants tell the caller what Home Assistant may have done, which decides whether
/// repeating the command is safe. The client itself never retries.
///
/// To decide whether to repeat the command, ask [`delivery`](Self::delivery): it says what is
/// known about what Home Assistant did, in four cases that cannot be mistaken for each other.
///
/// The enum may grow. Code that matches it needs a `_` arm, and treats a variant it does not
/// know like [`OutcomeUnknown`](Self::OutcomeUnknown):
///
/// ```compile_fail,E0004
/// use crabode_client::CallError;
///
/// fn say(error: &CallError) -> &'static str {
///     match error {
///         CallError::NotSent => "not sent",
///         CallError::OutcomeUnknown => "unknown",
///         CallError::Refused(_) => "refused",
///         CallError::InvalidFields => "invalid fields",
///         CallError::InvalidResult(_) => "invalid result",
///     }
/// }
/// ```
///
/// ```
/// use crabode_client::CallError;
///
/// fn say(error: &CallError) -> &'static str {
///     match error {
///         CallError::NotSent => "not sent",
///         CallError::Refused(_) => "refused",
///         _ => "unknown",
///     }
/// }
/// assert_eq!(say(&CallError::NotSent), "not sent");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CallError {
    /// The connection had already ended. Nothing was sent; Home Assistant did nothing.
    #[error("the command was not sent: the connection is closed")]
    NotSent,
    /// The command was handed to the socket, and the connection ended before the reply.
    /// Home Assistant may or may not have carried it out.
    #[error("the connection ended before the reply: the outcome of the command is unknown")]
    OutcomeUnknown,
    /// Home Assistant answered with `success: false`: the code, the message and, when Home
    /// Assistant has them, the translation fields.
    #[error("Home Assistant refused the command: {0}")]
    Refused(Refusal),
    /// The `fields` argument was neither a JSON object nor `null`, or a typed command could not
    /// be written as one. Nothing was sent.
    #[error("the command fields must be a JSON object or null")]
    InvalidFields,
    /// Home Assistant carried the command out and answered with a `result` that is not of the
    /// shape the [typed command](crate::command) expects. The command was not refused: what it
    /// does has happened. [`Client::call`](crate::Client::call) gives the raw result.
    #[error("Home Assistant carried the command out, but its result could not be read: {0}")]
    InvalidResult(String),
}

impl CallError {
    /// What is known about what Home Assistant did with the command, which is what decides
    /// whether repeating it is safe. See [`Delivery`].
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_client::{CallError, Delivery};
    ///
    /// let error = CallError::OutcomeUnknown;
    /// assert_eq!(error.delivery(), Delivery::Unknown);
    /// assert!(error.outcome_unknown() && !error.not_sent());
    /// ```
    #[must_use]
    pub fn delivery(&self) -> Delivery {
        match self {
            Self::NotSent | Self::InvalidFields => Delivery::NotSent,
            Self::OutcomeUnknown => Delivery::Unknown,
            Self::Refused(refusal) if refusal.code == ErrorCode::Timeout => Delivery::Unknown,
            Self::Refused(_) => Delivery::Refused,
            Self::InvalidResult(_) => Delivery::Done,
        }
    }

    /// Whether the command was certainly not sent, so that sending it again cannot make it
    /// happen twice: [`delivery`](Self::delivery) is [`Delivery::NotSent`].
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

    /// The refusal, if Home Assistant refused the command.
    #[must_use]
    pub fn refusal(&self) -> Option<&Refusal> {
        match self {
            Self::Refused(refusal) => Some(refusal),
            _ => None,
        }
    }

    /// The error code, if Home Assistant refused the command.
    #[must_use]
    pub fn code(&self) -> Option<&ErrorCode> {
        self.refusal().map(|refusal| &refusal.code)
    }
}

/// What is known about what Home Assistant did with a command that failed: the answer to "can
/// I send it again?". From [`CallError::delivery`].
///
/// | | Home Assistant carried it out | Sending it again |
/// |---|---|---|
/// | [`NotSent`](Self::NotSent) | certainly not | safe; after [`CallError::InvalidFields`] it fails the same way |
/// | [`Unknown`](Self::Unknown) | maybe, in part or in full | only if the command is idempotent |
/// | [`Refused`](Self::Refused) | it answered that it failed; with `unknown_error` or `home_assistant_error` it may have done part of it | only if the command is idempotent; a refusal of the request itself comes again unless what it objected to has changed |
/// | [`Done`](Self::Done) | yes | never: it would happen twice |
///
/// A refusal with the code `timeout` is [`Unknown`](Self::Unknown), not `Refused`: Home Assistant
/// sends it when a handler runs out of time (`websocket_api/connection.py`,
/// `async_handle_exception`, a `TimeoutError`), and what the handler had begun may have finished.
///
/// The enum may grow; treat a variant you do not know like [`Unknown`](Self::Unknown). The
/// MQTT crate has a `Delivery` of its own with the same names.
///
/// ```compile_fail,E0004
/// use crabode_client::Delivery;
///
/// fn may_repeat(delivery: Delivery) -> bool {
///     match delivery {
///         Delivery::NotSent => true,
///         Delivery::Unknown | Delivery::Refused | Delivery::Done => false,
///     }
/// }
/// ```
///
/// ```
/// use crabode_client::Delivery;
///
/// fn may_repeat(delivery: Delivery) -> bool {
///     matches!(delivery, Delivery::NotSent)
/// }
/// assert!(may_repeat(Delivery::NotSent) && !may_repeat(Delivery::Unknown));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Delivery {
    /// The command never reached Home Assistant: the connection had ended, or the command
    /// could not be written. Nothing happened.
    NotSent,
    /// The command was handed to the socket and the connection ended before the reply. Home
    /// Assistant may or may not have carried it out.
    Unknown,
    /// Home Assistant answered that the command failed, with any code but `timeout`. For
    /// `unknown_error` and `home_assistant_error` it may have done part of it first; the
    /// others (`invalid_format`, `unauthorized`, `not_found`, ...) refuse the request itself.
    Refused,
    /// Home Assistant carried the command out. The failure is on this side: the result could
    /// not be read.
    Done,
}

/// The `error` of a `result` with `success: false`: why Home Assistant refused a command.
///
/// Home Assistant (`websocket_api/messages.py` `error_message`, 2026.12) always sends `code` and
/// `message`; when the error it raised has a translation key it adds `translation_key`,
/// `translation_domain` and `translation_placeholders`, which are in
/// [`translation`](Self::translation).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Refusal {
    /// The error code, such as [`ErrorCode::NotFound`] or [`ErrorCode::Unauthorized`].
    pub code: ErrorCode,
    /// The human-readable message, in English.
    pub message: String,
    /// What a user interface needs to show the message in the user's language.
    pub translation: Option<Box<Translation>>,
}

impl Refusal {
    /// A refusal with this code and message and no translation.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_client::{ErrorCode, Refusal, Translation};
    ///
    /// let refusal = Refusal::new(ErrorCode::NotFound, "Service light.turn_up not found.")
    ///     .with_translation(Translation::new("homeassistant", "service_not_found"));
    /// assert_eq!(refusal.code, ErrorCode::NotFound);
    /// assert_eq!(refusal.to_string(), "Service light.turn_up not found. (not_found)");
    /// ```
    pub fn new(code: impl Into<ErrorCode>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            translation: None,
        }
    }

    /// The same refusal with a translation.
    #[must_use]
    pub fn with_translation(mut self, translation: Translation) -> Self {
        self.translation = Some(Box::new(translation));
        self
    }

    /// Reads the `error` object of a result. Missing or mistyped fields are empty.
    pub(crate) fn from_error(error: &Value) -> Self {
        let text = |key: &str| error.get(key).and_then(Value::as_str).map(str::to_owned);
        let translation = text("translation_key").map(|key| {
            Box::new(Translation {
                key,
                domain: text("translation_domain"),
                placeholders: error
                    .get("translation_placeholders")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default(),
            })
        });
        Self {
            code: ErrorCode::from(text("code").unwrap_or_default().as_str()),
            message: text("message").unwrap_or_default(),
            translation,
        }
    }

    /// The `error` object as Home Assistant writes it.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut error = Map::new();
        error.insert("code".to_owned(), self.code.as_str().into());
        error.insert("message".to_owned(), self.message.clone().into());
        if let Some(translation) = &self.translation {
            error.insert("translation_key".to_owned(), translation.key.clone().into());
            error.insert(
                "translation_placeholders".to_owned(),
                Value::Object(translation.placeholders.clone()),
            );
            error.insert(
                "translation_domain".to_owned(),
                translation.domain.clone().into(),
            );
        }
        Value::Object(error)
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

/// The translation fields of a [`Refusal`]: the key of the message in the translations of
/// `domain`, and the values to fill into it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Translation {
    /// `translation_key`, such as `service_not_found`.
    pub key: String,
    /// `translation_domain`: the integration whose translations have the key, such as
    /// `homeassistant`. Home Assistant may send `null`.
    pub domain: Option<String>,
    /// `translation_placeholders`: the values to fill into the message. Empty when Home Assistant
    /// sends `null`.
    pub placeholders: Map<String, Value>,
}

impl Translation {
    /// A translation key of `domain`, without placeholders.
    pub fn new(domain: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            domain: Some(domain.into()),
            placeholders: Map::new(),
        }
    }

    /// The same translation with one more placeholder.
    #[must_use]
    pub fn placeholder(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.placeholders.insert(name.into(), value.into());
        self
    }
}

/// The `code` of a refusal: the codes of Home Assistant's `websocket_api/const.py` (2026.12), and
/// [`Other`](Self::Other) for any other code an integration sends.
///
/// The enum may grow; a code that becomes a variant is no longer `Other`, so match on the
/// variants and treat `Other` as "a code this version does not know".
/// Two codes are equal when their names are: `Other("not_found")` is [`NotFound`](Self::NotFound).
///
/// # Examples
///
/// ```
/// use crabode_client::ErrorCode;
///
/// let code = ErrorCode::from("service_validation_error");
/// assert_eq!(code, ErrorCode::ServiceValidationError);
/// assert_eq!(ErrorCode::from("an_integrations_own_code").as_str(), "an_integrations_own_code");
/// assert_eq!(ErrorCode::Other("not_found".to_owned()), ErrorCode::NotFound);
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ErrorCode {
    /// `id_reuse`: the command's id is not higher than the one before.
    IdReuse,
    /// `invalid_format`: the command does not match its schema.
    InvalidFormat,
    /// `not_allowed`.
    NotAllowed,
    /// `not_found`: an unknown service, subscription, integration, …
    NotFound,
    /// `not_supported`.
    NotSupported,
    /// `home_assistant_error`: the command failed in Home Assistant.
    HomeAssistantError,
    /// `service_validation_error`: a service refused what it was given.
    ServiceValidationError,
    /// `unknown_command`: this Home Assistant has no such command (it is older, or the
    /// integration that adds it is not loaded).
    UnknownCommand,
    /// `unknown_error`: an unexpected exception in Home Assistant.
    UnknownError,
    /// `unauthorized`: the user of the token may not do this (most often: not an admin).
    Unauthorized,
    /// `timeout`.
    Timeout,
    /// `template_error`: a template did not render.
    TemplateError,
    /// Any other code, as it was sent.
    Other(String),
}

impl ErrorCode {
    /// The code as Home Assistant writes it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::IdReuse => "id_reuse",
            Self::InvalidFormat => "invalid_format",
            Self::NotAllowed => "not_allowed",
            Self::NotFound => "not_found",
            Self::NotSupported => "not_supported",
            Self::HomeAssistantError => "home_assistant_error",
            Self::ServiceValidationError => "service_validation_error",
            Self::UnknownCommand => "unknown_command",
            Self::UnknownError => "unknown_error",
            Self::Unauthorized => "unauthorized",
            Self::Timeout => "timeout",
            Self::TemplateError => "template_error",
            Self::Other(code) => code,
        }
    }
}

impl PartialEq for ErrorCode {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for ErrorCode {}

impl std::hash::Hash for ErrorCode {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialOrd for ErrorCode {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ErrorCode {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl From<&str> for ErrorCode {
    fn from(code: &str) -> Self {
        match code {
            "id_reuse" => Self::IdReuse,
            "invalid_format" => Self::InvalidFormat,
            "not_allowed" => Self::NotAllowed,
            "not_found" => Self::NotFound,
            "not_supported" => Self::NotSupported,
            "home_assistant_error" => Self::HomeAssistantError,
            "service_validation_error" => Self::ServiceValidationError,
            "unknown_command" => Self::UnknownCommand,
            "unknown_error" => Self::UnknownError,
            "unauthorized" => Self::Unauthorized,
            "timeout" => Self::Timeout,
            "template_error" => Self::TemplateError,
            other => Self::Other(other.to_owned()),
        }
    }
}

impl From<String> for ErrorCode {
    fn from(code: String) -> Self {
        Self::from(code.as_str())
    }
}

impl PartialEq<str> for ErrorCode {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for ErrorCode {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why the connection ended. See [`Client::closed`](crate::Client::closed).
///
/// The enum may grow; match it with a `_` arm.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CloseReason {
    /// [`Client::close`](crate::Client::close) was called, or every handle was dropped.
    #[error("the connection was closed on request")]
    Requested,
    /// Home Assistant closed the connection, with or without a closing handshake.
    #[error("Home Assistant closed the connection")]
    PeerClosed,
    /// Reading from or writing to the socket failed.
    #[error("connection lost: {0}")]
    Io(String),
    /// The peer sent something that is not valid WebSocket or not valid JSON.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// After a `ping`, nothing arrived from Home Assistant within
    /// [`ClientOptions::pong_timeout`](crate::ClientOptions).
    #[error("Home Assistant did not answer a ping in time")]
    HeartbeatTimeout,
}

impl CloseReason {
    pub(crate) fn from_websocket(error: tungstenite::Error) -> Self {
        use tungstenite::Error;
        use tungstenite::error::ProtocolError;
        match error {
            Error::ConnectionClosed
            | Error::AlreadyClosed
            | Error::Protocol(ProtocolError::ResetWithoutClosingHandshake) => Self::PeerClosed,
            Error::Io(error) => Self::Io(error.to_string()),
            other => Self::Protocol(other.to_string()),
        }
    }
}
