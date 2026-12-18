//! The network step: asks a Home Assistant for everything a snapshot is built from.
//!
//! [`fetch_snapshot`] only reads. It sends nine commands over a connection that is already open and
//! authenticated, and returns the [`Snapshot`] built from the answers, merged with the previous one if
//! there is one, and checked not to contain the access token. [`fetch_raw`] is the first half of it: the
//! answers untouched as a [`RawDump`], and [`snapshot_from_dump`] the second.
//!
//! Connecting, timeouts and where the access token comes from are up to the caller (the
//! `crabode-codegen fetch` command does all three).

use crabode_client::{CallError, Client};
use serde_json::{Value, json};

use crate::error::{Error, Warning, WarningKind};
use crate::raw::RawDump;
use crate::schema::Snapshot;

/// Why a fetch failed.
///
/// The message names the command and never quotes what Home Assistant answered. The one exception is
/// the error code of a refusal, and only when it is a plain identifier such as `unauthorized`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FetchError {
    /// Home Assistant answered the command with an error.
    #[error("Home Assistant refused the command `{command}`{}", code_note(.code.as_deref()))]
    Refused {
        /// The command, such as `get_states`.
        command: &'static str,
        /// The error code Home Assistant gave, if it is a plain identifier (`[a-z0-9_]+`).
        code: Option<String>,
    },
    /// The connection ended before the command was answered, or had already ended.
    #[error("the connection to Home Assistant ended before the command `{command}` was answered")]
    ConnectionLost {
        /// The command, such as `get_states`.
        command: &'static str,
    },
    /// The command failed in a way this version does not know.
    #[error("the command `{command}` failed")]
    Failed {
        /// The command, such as `get_states`.
        command: &'static str,
    },
    /// Home Assistant had not finished starting when the answers were taken (its state was not
    /// `RUNNING`). Integrations that have not loaded yet have no states, so the snapshot would silently
    /// miss most of what entities can do.
    #[error(
        "Home Assistant had not finished starting when the dump was taken (its state was not RUNNING); \
         fetch again when it is up"
    )]
    NotRunning,
    /// A whole answer has a different shape than Home Assistant sends, so nothing in it can be used.
    #[error("{what}: expected {expected}, found {found}")]
    UnexpectedShape {
        /// Which part of the answers.
        what: &'static str,
        /// The JSON type that was expected.
        expected: &'static str,
        /// The JSON type that was found.
        found: &'static str,
    },
    /// The answers could not be turned into a snapshot, for a reason this version does not know.
    #[error("the answers of Home Assistant cannot be turned into a snapshot")]
    Unreadable,
    /// The server sent the access token back in its answers, which Home Assistant never does: it is
    /// broken, or it is not the Home Assistant that was meant. No snapshot was made.
    #[error(
        "the server sent the access token back in its answers, which Home Assistant never does. \
         No snapshot was made. Check that the address is the right Home Assistant, and replace the \
         token if it is not"
    )]
    TokenInAnswers,
    /// The snapshot would contain the access token, which cannot come from the answers of this
    /// fetch (those were checked): the previous snapshot has it. No snapshot was made.
    #[error(
        "the snapshot would contain the access token (the previous snapshot does). No snapshot was \
         made. Start without the previous snapshot, and replace the token"
    )]
    TokenInSnapshot,
}

/// `Snapshot::from_raw` fails in these two ways, and in no other.
fn unreadable(error: &Error) -> FetchError {
    match *error {
        Error::NotRunning => FetchError::NotRunning,
        Error::UnexpectedShape {
            what,
            expected,
            found,
        } => FetchError::UnexpectedShape {
            what,
            expected,
            found,
        },
        _ => FetchError::Unreadable,
    }
}

fn code_note(code: Option<&str>) -> String {
    code.map(|code| format!(" (error code `{code}`)"))
        .unwrap_or_default()
}

/// The code Home Assistant sends for a command type it does not have.
const UNKNOWN_COMMAND: &str = "unknown_command";

/// Asks Home Assistant for its schema and returns it as a [`Snapshot`], ready to be committed.
///
/// This is [`fetch_raw`] and then [`snapshot_from_dump`]: the commands are read-only, and nothing in
/// Home Assistant changes. What a fetch shows depends on the moment (a light that is off, a device that
/// is unavailable), so pass the snapshot from the last run as `previous`: what it knew stays known
/// ([`Snapshot::merge_previous`]). `token` is the access token that `client` logged in with. A
/// snapshot is meant to be committed, so this refuses to return one that contains it.
///
/// The warnings are those of the fetch (commands an older Home Assistant does not know) followed by
/// those of the conversion; [`Warning::summarize`] shows them.
///
/// # Errors
///
/// Everything [`fetch_raw`] says, [`FetchError::NotRunning`] if Home Assistant had not finished
/// starting, [`FetchError::UnexpectedShape`] if an answer is not shaped like Home Assistant sends it,
/// and [`FetchError::TokenInAnswers`] or [`FetchError::TokenInSnapshot`] if `token` is in the answers
/// or would be in the snapshot.
///
/// # Cancel safety
///
/// Cancel safe, as [`fetch_raw`]: nothing in Home Assistant changes, and what is lost is the answers.
/// Call it again.
///
/// # Examples
///
/// ```no_run
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_client::Client;
/// use crabode_codegen::fetch::fetch_snapshot;
/// use crabode_codegen::{Error, Snapshot};
///
/// let token = "long-lived access token";
/// let client = Client::connect("http://homeassistant.local:8123", token).await?;
///
/// // The snapshot from the last run, if there is one.
/// // A missing file is no previous snapshot; any other failure is not hidden.
/// let previous = match Snapshot::read("snapshot.json") {
///     Ok(snapshot) => Some(snapshot),
///     Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => None,
///     Err(error) => return Err(error.into()),
/// };
/// let (snapshot, warnings) = fetch_snapshot(&client, token, previous.as_ref()).await?;
///
/// snapshot.write("snapshot.json")?;
/// eprint!("{}{}", snapshot.summary(), crabode_codegen::Warning::summarize(&warnings));
/// # Ok(())
/// # }
/// ```
pub async fn fetch_snapshot(
    client: &Client,
    token: &str,
    previous: Option<&Snapshot>,
) -> Result<(Snapshot, Vec<Warning>), FetchError> {
    let (raw, warnings) = fetch_raw(client).await?;
    snapshot_from_dump(&raw, warnings, token, previous)
}

/// Builds a [`Snapshot`] from a dump that was just fetched, merges it with `previous`, and refuses a
/// result that contains `token`.
///
/// `warnings` are those of the fetch; the ones of the conversion are added. A `token` that is empty
/// is not looked for (nothing can log in with it, and every text contains it). Every other token is
/// looked for as it is, however short: a token of one or two characters is in nearly every text, so
/// every snapshot is refused. Home Assistant's long-lived tokens are over a hundred characters.
///
/// Two checks, because a snapshot is meant to be committed: the answers must not contain the token
/// anywhere (in a text or in the key of an object), and neither may the snapshot (looked at as
/// values, so a token with a quote or a control character is found too) or any warning.
/// The second can fail only because of `previous`.
///
/// # Errors
///
/// [`FetchError::TokenInAnswers`] and [`FetchError::TokenInSnapshot`] as above;
/// [`FetchError::NotRunning`] and [`FetchError::UnexpectedShape`] as [`Snapshot::from_raw`] says.
///
/// # Examples
///
/// ```
/// use crabode_codegen::fetch::{FetchError, snapshot_from_dump};
/// use crabode_codegen::RawDump;
/// use serde_json::json;
///
/// // An answer that does not even have the shape of Home Assistant's.
/// let dump = RawDump {
///     config: json!([]),
///     states: json!([]),
///     services: json!({}),
///     entity_registry: json!([]),
///     device_registry: json!([]),
///     area_registry: json!([]),
///     floor_registry: json!([]),
///     label_registry: json!([]),
///     service_translations: None,
/// };
/// let error = snapshot_from_dump(&dump, Vec::new(), "secret-token", None).unwrap_err();
/// assert!(matches!(error, FetchError::UnexpectedShape { .. }));
/// ```
pub fn snapshot_from_dump(
    raw: &RawDump,
    mut warnings: Vec<Warning>,
    token: &str,
    previous: Option<&Snapshot>,
) -> Result<(Snapshot, Vec<Warning>), FetchError> {
    let guarded = !token.is_empty();
    if guarded
        && raw
            .files()
            .into_iter()
            .filter_map(|(_, response)| response)
            .any(|response| mentions(response, token))
    {
        return Err(FetchError::TokenInAnswers);
    }
    let (mut snapshot, converting) = Snapshot::from_raw(raw).map_err(|error| unreadable(&error))?;
    warnings.extend(converting);
    if let Some(previous) = previous {
        snapshot.merge_previous(previous);
    }
    if guarded
        && (serde_json::to_value(&snapshot).map_or(true, |value| mentions(&value, token))
            || warnings
                .iter()
                .any(|warning| warning.to_string().contains(token)))
    {
        return Err(FetchError::TokenInSnapshot);
    }
    Ok((snapshot, warnings))
}

/// Whether a text is somewhere in a response: in a string or in the key of an object.
fn mentions(value: &Value, text: &str) -> bool {
    match value {
        Value::String(string) => string.contains(text),
        Value::Array(items) => items.iter().any(|item| mentions(item, text)),
        Value::Object(object) => object
            .iter()
            .any(|(key, value)| key.contains(text) || mentions(value, text)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// Runs the read-only commands a snapshot needs, all at once, and returns their results as they came.
///
/// The commands are `get_config`, `get_states`, `get_services`, the `list` command of the entity,
/// device, area, floor and label registries, and `frontend/get_translations` for the English service
/// texts. Nothing in Home Assistant is changed.
///
/// An older Home Assistant does not have the floor registry, the label registry or the service
/// translations. When it refuses one of those three as an unknown command, the result is taken as
/// empty and a [`WarningKind::CommandNotSupported`] warning says so. Every other failure is an error.
///
/// Whether Home Assistant had finished starting is not checked here:
/// [`Snapshot::from_raw`] refuses a dump that was taken too early.
///
/// The result contains live values (states, locations, serial numbers). Turn it into a
/// [`Snapshot`] before anything is written where it could be committed, with
/// [`snapshot_from_dump`].
///
/// # Errors
///
/// [`FetchError::Refused`] if Home Assistant answers a command with an error (other than the
/// unknown command of the three optional ones), [`FetchError::ConnectionLost`] if the connection
/// ends before a command is answered, and [`FetchError::Failed`] for any other failure.
///
/// # Cancel safety
///
/// Cancel safe: the commands only read, so nothing in Home Assistant changes. They are sent when the
/// future is first polled, and what is lost when it is dropped is the answers. Call it again.
///
/// # Examples
///
/// ```no_run
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_client::Client;
/// use crabode_codegen::fetch::fetch_raw;
///
/// let client = Client::connect("http://homeassistant.local:8123", "long-lived access token").await?;
/// let (dump, warnings) = fetch_raw(&client).await?;
///
/// // Live values (states, locations, serial numbers): for looking into a problem, never for a commit.
/// dump.write_dir("raw")?;
/// assert!(warnings.is_empty());
/// # Ok(())
/// # }
/// ```
pub async fn fetch_raw(client: &Client) -> Result<(RawDump, Vec<Warning>), FetchError> {
    const FLOORS: &str = "config/floor_registry/list";
    const LABELS: &str = "config/label_registry/list";
    const TRANSLATIONS: &str = "frontend/get_translations";

    // Every command is queued before the first reply is awaited, so Home Assistant works on them
    // together. All replies are awaited even when one fails: which error is reported then depends on
    // the order below and not on timing.
    let (
        config,
        states,
        services,
        entity_registry,
        device_registry,
        area_registry,
        floor_registry,
        label_registry,
        service_translations,
    ) = tokio::join!(
        required(client, "get_config"),
        required(client, "get_states"),
        required(client, "get_services"),
        required(client, "config/entity_registry/list"),
        required(client, "config/device_registry/list"),
        required(client, "config/area_registry/list"),
        optional(client, FLOORS, Value::Null),
        optional(client, LABELS, Value::Null),
        optional(
            client,
            TRANSLATIONS,
            json!({"language": "en", "category": "services"}),
        ),
    );

    let mut warnings = Vec::new();
    let mut or_warn = |result: Option<Value>, subject: &str| {
        if result.is_none() {
            warnings.push(Warning::new(WarningKind::CommandNotSupported, subject));
        }
        result
    };
    let no_entries = || Value::Array(Vec::new());
    let raw = RawDump {
        config: config?,
        states: states?,
        services: services?,
        entity_registry: entity_registry?,
        device_registry: device_registry?,
        area_registry: area_registry?,
        floor_registry: or_warn(floor_registry?, &format!("the floor registry ({FLOORS})"))
            .unwrap_or_else(no_entries),
        label_registry: or_warn(label_registry?, &format!("the label registry ({LABELS})"))
            .unwrap_or_else(no_entries),
        service_translations: or_warn(
            service_translations?,
            &format!("the service translations ({TRANSLATIONS})"),
        ),
    };
    Ok((raw, warnings))
}

/// A command without fields that every Home Assistant has.
async fn required(client: &Client, command: &'static str) -> Result<Value, FetchError> {
    client
        .call(command, Value::Null)
        .await
        .map_err(|error| failure(command, error))
}

/// A command that an older Home Assistant may not have: `None` if it says so.
async fn optional(
    client: &Client,
    command: &'static str,
    fields: Value,
) -> Result<Option<Value>, FetchError> {
    match client.call(command, fields).await {
        Ok(result) => Ok(Some(result)),
        Err(CallError::Refused(refusal)) if refusal.code == UNKNOWN_COMMAND => Ok(None),
        Err(error) => Err(failure(command, error)),
    }
}

fn failure(command: &'static str, error: CallError) -> FetchError {
    match error {
        // The message of a refusal is free text from Home Assistant: it is not passed on.
        CallError::Refused(refusal) => FetchError::Refused {
            command,
            code: Some(refusal.code.as_str().to_owned()).filter(|code| is_plain_identifier(code)),
        },
        CallError::NotSent | CallError::OutcomeUnknown => FetchError::ConnectionLost { command },
        _ => FetchError::Failed { command },
    }
}

/// Whether a code can be shown: the codes of Home Assistant are short words like `not_found`.
fn is_plain_identifier(code: &str) -> bool {
    (1..=64).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crabode_client::Refusal;

    fn refused(code: &str) -> FetchError {
        failure(
            "get_states",
            CallError::Refused(Refusal::new(code, "SENTINEL_MESSAGE")),
        )
    }

    #[test]
    fn a_refusal_names_the_command_and_shows_only_a_plain_code() {
        assert_eq!(
            refused("unknown_error").to_string(),
            "Home Assistant refused the command `get_states` (error code `unknown_error`)"
        );
        for code in ["", "Not A Code", "sentinel-31337", &"a".repeat(65)] {
            assert_eq!(
                refused(code).to_string(),
                "Home Assistant refused the command `get_states`"
            );
        }
    }

    #[test]
    fn a_lost_connection_names_the_command() {
        for error in [CallError::NotSent, CallError::OutcomeUnknown] {
            assert_eq!(
                failure("get_services", error),
                FetchError::ConnectionLost {
                    command: "get_services"
                }
            );
        }
    }
}
