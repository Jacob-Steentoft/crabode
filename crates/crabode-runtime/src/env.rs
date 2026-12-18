//! Where to connect, from environment variables: [`HomeAssistant`].
//!
//! [`RuntimeBuilder::connect_from_env`](crate::runtime::RuntimeBuilder::connect_from_env) reads
//! these. In order:
//!
//! 1. **An app of the Supervisor.** When `SUPERVISOR_TOKEN` is set (the Supervisor sets it for
//!    an app whose `config.yaml` has `homeassistant_api: true`), the program connects through
//!    the Supervisor's proxy ([`SUPERVISOR_URL`](crabode_client::SUPERVISOR_URL)).
//! 2. **Anywhere else**, the variables that Home Assistant's own command-line tool uses:
//!
//! | Variable | Meaning |
//! |---|---|
//! | `HASS_SERVER` | Home Assistant's address, in any of the forms [`Client::connect`](crabode_client::Client::connect) takes (`http://homeassistant.local:8123`). Required. |
//! | `HASS_TOKEN` | A long-lived access token. |
//! | `HASS_TOKEN_FILE` | A file that holds the token (a Docker or Kubernetes secret). One trailing line break is removed. Not together with `HASS_TOKEN`. |
//!
//! A variable that is empty or only white space counts as not set, and a value is trimmed. One of
//! `HASS_TOKEN` and `HASS_TOKEN_FILE` is required. A value that is not UTF-8, both token
//! variables, an empty token file, and a file that cannot be read are refused.

use std::ffi::OsString;
use std::fmt;
use std::io;

pub use crabode_client::SUPERVISOR_TOKEN_VARIABLE;

/// The variable that holds Home Assistant's address: `HASS_SERVER`.
pub const SERVER_VARIABLE: &str = "HASS_SERVER";
/// The variable that holds a long-lived access token: `HASS_TOKEN`.
pub const TOKEN_VARIABLE: &str = "HASS_TOKEN";
/// The variable that names a file that holds the token: `HASS_TOKEN_FILE`.
pub const TOKEN_FILE_VARIABLE: &str = "HASS_TOKEN_FILE";

/// How to reach Home Assistant, as the environment says. See the [module](self) for the
/// variables.
///
/// # Examples
///
/// ```
/// use crabode::env::HomeAssistant;
///
/// // As an app, `SUPERVISOR_TOKEN` is all there is.
/// let app = HomeAssistant::from_lookup(|name| match name {
///     "SUPERVISOR_TOKEN" => Some("app token".into()),
///     _ => None,
/// })?;
/// assert!(matches!(app, HomeAssistant::Supervisor { .. }));
///
/// // Anywhere else, the address and a token.
/// let elsewhere = HomeAssistant::from_lookup(|name| match name {
///     "HASS_SERVER" => Some("http://homeassistant.local:8123".into()),
///     "HASS_TOKEN" => Some("long-lived token".into()),
///     _ => None,
/// })?;
/// assert!(matches!(elsewhere, HomeAssistant::Url { .. }));
/// // In a program: `HomeAssistant::from_env()?`, or `Runtime::builder().connect_from_env()?`.
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HomeAssistant {
    /// The program is an app of the Supervisor, which proxies Home Assistant's WebSocket API at
    /// [`SUPERVISOR_URL`](crabode_client::SUPERVISOR_URL).
    Supervisor {
        /// The app's token. Hidden in the `Debug` form.
        token: String,
    },
    /// Home Assistant at an address, with a long-lived access token.
    Url {
        /// The address.
        url: String,
        /// The token. Hidden in the `Debug` form.
        token: String,
    },
}

/// Why the environment does not say where Home Assistant is. See [`HomeAssistant::from_env`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum EnvError {
    /// A required variable is not set (or empty).
    #[error("the environment variable {name} is not set")]
    Missing {
        /// The variable.
        name: &'static str,
    },
    /// A variable has a value that cannot be used.
    #[error("the environment variable {name} is invalid: {reason}")]
    Invalid {
        /// The variable.
        name: &'static str,
        /// What is wrong.
        reason: &'static str,
    },
    /// The file that `HASS_TOKEN_FILE` names could not be read.
    #[error("the token file named by {name} could not be read: {source}")]
    TokenFile {
        /// The variable that names the file.
        name: &'static str,
        /// Why.
        #[source]
        source: io::Error,
    },
}

impl HomeAssistant {
    /// Reads where Home Assistant is from the process's environment. Reads the token file, if
    /// there is one, on the spot.
    ///
    /// # Errors
    ///
    /// [`EnvError`]: no address or no token, a value that cannot be read, both token
    /// variables, or a token file that cannot be read.
    pub fn from_env() -> Result<Self, EnvError> {
        Self::from_lookup(|name| std::env::var_os(name))
    }

    /// Like [`from_env`](Self::from_env) with `lookup` in place of the process's environment:
    /// for tests, or for settings that come from somewhere else (a parsed `.env` file).
    ///
    /// # Errors
    ///
    /// As for [`from_env`](Self::from_env).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<OsString>) -> Result<Self, EnvError> {
        let get = |name: &'static str| -> Result<Option<String>, EnvError> {
            match lookup(name) {
                None => Ok(None),
                Some(value) => {
                    let value = value.into_string().map_err(|_| EnvError::Invalid {
                        name,
                        reason: "the value is not UTF-8",
                    })?;
                    let value = value.trim();
                    Ok((!value.is_empty()).then(|| value.to_owned()))
                }
            }
        };
        if let Some(token) = get(SUPERVISOR_TOKEN_VARIABLE)? {
            return Ok(Self::Supervisor { token });
        }
        let url = get(SERVER_VARIABLE)?.ok_or(EnvError::Missing {
            name: SERVER_VARIABLE,
        })?;
        let token = match (get(TOKEN_VARIABLE)?, get(TOKEN_FILE_VARIABLE)?) {
            (Some(_), Some(_)) => {
                return Err(EnvError::Invalid {
                    name: TOKEN_VARIABLE,
                    reason: "set either the token or a token file, not both",
                });
            }
            (Some(token), None) => token,
            (None, Some(path)) => {
                let text =
                    std::fs::read_to_string(&path).map_err(|source| EnvError::TokenFile {
                        name: TOKEN_FILE_VARIABLE,
                        source,
                    })?;
                let token = text.trim();
                if token.is_empty() {
                    return Err(EnvError::Invalid {
                        name: TOKEN_FILE_VARIABLE,
                        reason: "the token file is empty",
                    });
                }
                token.to_owned()
            }
            (None, None) => {
                return Err(EnvError::Missing {
                    name: TOKEN_VARIABLE,
                });
            }
        };
        Ok(Self::Url { url, token })
    }
}

impl fmt::Debug for HomeAssistant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Supervisor { .. } => f.debug_struct("Supervisor").field("token", &"***").finish(),
            Self::Url { url, .. } => f
                .debug_struct("Url")
                .field("url", url)
                .field("token", &"***")
                .finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), OsString::from(*value)))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn the_supervisor_comes_first() {
        let found = HomeAssistant::from_lookup(lookup(&[
            ("SUPERVISOR_TOKEN", " app "),
            ("HASS_SERVER", "http://porch.example:8123"),
            ("HASS_TOKEN", "long"),
        ]))
        .unwrap();
        assert_eq!(
            found,
            HomeAssistant::Supervisor {
                token: "app".to_owned()
            }
        );
    }

    #[test]
    fn an_empty_supervisor_token_counts_as_not_set() {
        let found = HomeAssistant::from_lookup(lookup(&[
            ("SUPERVISOR_TOKEN", "  "),
            ("HASS_SERVER", "http://porch.example:8123"),
            ("HASS_TOKEN", "long"),
        ]))
        .unwrap();
        assert!(matches!(found, HomeAssistant::Url { .. }));
    }

    #[test]
    fn the_address_and_the_token_are_trimmed() {
        let found = HomeAssistant::from_lookup(lookup(&[
            ("HASS_SERVER", " http://porch.example:8123 "),
            ("HASS_TOKEN", "long\n"),
        ]))
        .unwrap();
        assert_eq!(
            found,
            HomeAssistant::Url {
                url: "http://porch.example:8123".to_owned(),
                token: "long".to_owned()
            }
        );
    }

    #[test]
    fn what_is_missing_is_named() {
        let error = HomeAssistant::from_lookup(lookup(&[("HASS_TOKEN", "long")])).unwrap_err();
        assert!(matches!(
            error,
            EnvError::Missing {
                name: "HASS_SERVER"
            }
        ));
        let error = HomeAssistant::from_lookup(lookup(&[("HASS_SERVER", "http://porch.example")]))
            .unwrap_err();
        assert!(matches!(error, EnvError::Missing { name: "HASS_TOKEN" }));
    }

    #[test]
    fn a_token_and_a_token_file_together_are_refused() {
        let error = HomeAssistant::from_lookup(lookup(&[
            ("HASS_SERVER", "http://porch.example"),
            ("HASS_TOKEN", "long"),
            ("HASS_TOKEN_FILE", "token"),
        ]))
        .unwrap_err();
        assert!(matches!(error, EnvError::Invalid { .. }), "{error}");
    }

    #[test]
    fn the_token_can_come_from_a_file() {
        let path =
            std::env::temp_dir().join(format!("crabode-runtime-token-{}", std::process::id()));
        std::fs::write(&path, "from-a-file\r\n").unwrap();
        let path_text = path.to_str().unwrap();
        let found = HomeAssistant::from_lookup(lookup(&[
            ("HASS_SERVER", "http://porch.example"),
            ("HASS_TOKEN_FILE", path_text),
        ]));
        std::fs::write(&path, "\n").unwrap();
        let empty = HomeAssistant::from_lookup(lookup(&[
            ("HASS_SERVER", "http://porch.example"),
            ("HASS_TOKEN_FILE", path_text),
        ]));
        std::fs::remove_file(&path).unwrap();
        let gone = HomeAssistant::from_lookup(lookup(&[
            ("HASS_SERVER", "http://porch.example"),
            ("HASS_TOKEN_FILE", path_text),
        ]));
        assert_eq!(
            found.unwrap(),
            HomeAssistant::Url {
                url: "http://porch.example".to_owned(),
                token: "from-a-file".to_owned()
            }
        );
        assert!(matches!(
            empty,
            Err(EnvError::Invalid {
                name: "HASS_TOKEN_FILE",
                ..
            })
        ));
        assert!(matches!(gone, Err(EnvError::TokenFile { .. })));
    }

    #[test]
    fn the_debug_form_hides_the_token() {
        let found = HomeAssistant::from_lookup(lookup(&[
            ("HASS_SERVER", "http://porch.example"),
            ("HASS_TOKEN", "do-not-print"),
        ]))
        .unwrap();
        let text = format!("{found:?}");
        assert!(
            text.contains("porch.example") && !text.contains("do-not-print"),
            "{text}"
        );
        let app = HomeAssistant::Supervisor {
            token: "do-not-print".to_owned(),
        };
        assert!(!format!("{app:?}").contains("do-not-print"));
    }
}
