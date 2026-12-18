//! The network step: asks a Home Assistant for everything a snapshot is built from.
//!
//! [`fetch_raw`] only reads. It sends nine commands over a connection that is already open and
//! authenticated, and returns their results untouched as a [`RawDump`]. Connecting, timeouts and
//! where the access token comes from are up to the caller (the `crabode-codegen fetch` command does all
//! three).

use crabode_client::{CallError, Client};
use serde_json::{Value, json};

use crate::error::{Warning, WarningKind};
use crate::raw::RawDump;

/// Why [`fetch_raw`] failed.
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
}

fn code_note(code: Option<&str>) -> String {
    code.map(|code| format!(" (error code `{code}`)"))
        .unwrap_or_default()
}

/// The code Home Assistant sends for a command type it does not have.
const UNKNOWN_COMMAND: &str = "unknown_command";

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
/// [`Snapshot::from_raw`](crate::Snapshot::from_raw) refuses a dump that was taken too early.
///
/// The result contains live values (states, locations, serial numbers). Turn it into a
/// [`Snapshot`](crate::Snapshot) before anything is written where it could be committed.
///
/// # Errors
///
/// [`FetchError::Refused`] if Home Assistant answers a command with an error (other than the
/// unknown command of the three optional ones), [`FetchError::ConnectionLost`] if the connection
/// ends before a command is answered, and [`FetchError::Failed`] for any other failure.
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
