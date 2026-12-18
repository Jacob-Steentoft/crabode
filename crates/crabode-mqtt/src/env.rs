//! The broker's address and login from environment variables: [`Broker`].

use std::ffi::OsString;
use std::fmt;
use std::io;

use crate::Options;
use crate::transport::{Connect, Tcp};

/// Where an MQTT broker is and how to log in, read from environment variables.
///
/// For a program that is not an app of the Supervisor (see
/// [`MqttService`](crate::supervisor::MqttService) for that), such as a container with a `.env`
/// file.
///
/// With the prefix `MQTT` the variables are:
///
/// | Variable | Meaning |
/// |---|---|
/// | `MQTT_HOST` | The broker's host name or IP address. Required. |
/// | `MQTT_PORT` | Its port. Default: 1883, or 8883 with `MQTT_TLS`. |
/// | `MQTT_TLS` | `true`/`1`/`yes`/`on` or `false`/`0`/`no`/`off`. Default: `false`. TLS needs the cargo feature `rustls` and trusts the certificate authorities of the operating system. |
/// | `MQTT_USER` | The user name. Default: none. |
/// | `MQTT_PASSWORD` | The password. |
/// | `MQTT_PASSWORD_FILE` | A file that holds the password (a Docker or Kubernetes secret). One trailing line break is removed. Not together with `MQTT_PASSWORD`. |
///
/// A variable that is empty or only white space counts as not set; the host, port and flag are
/// trimmed, the user name and the password are used as they are. A value that is not UTF-8, a
/// password without a user name, an empty password file, and a host with a `:` that is not an
/// IPv6 address (a host and port written together) are refused.
///
/// ```
/// use crabode_mqtt::env::Broker;
///
/// let broker = Broker::from_lookup("MQTT", |name| match name {
///     "MQTT_HOST" => Some("broker.example".into()),
///     "MQTT_USER" => Some("automations".into()),
///     "MQTT_PASSWORD" => Some("secret".into()),
///     _ => None,
/// })?;
/// assert_eq!(broker.address(), "broker.example:1883");
/// // In a program: `Broker::from_env("MQTT")?`, then
/// // `Client::start(broker.connector()?, broker.options("porch-automations"))`.
/// let options = broker.options("porch-automations");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Broker {
    /// The broker's host name or IP address.
    pub host: String,
    /// Its port.
    pub port: u16,
    /// Whether to use TLS.
    pub tls: bool,
    /// The user name, if there is one.
    pub username: Option<String>,
    /// The password, if there is one. Hidden in the `Debug` form.
    pub password: Option<String>,
}

/// Why the environment does not describe a broker. See [`Broker::from_env`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum EnvError {
    /// A required variable is not set (or empty).
    #[error("the environment variable {name} is not set")]
    Missing {
        /// The variable.
        name: String,
    },
    /// A variable has a value that cannot be used.
    #[error("the environment variable {name} is invalid: {reason}")]
    Invalid {
        /// The variable.
        name: String,
        /// What is wrong.
        reason: &'static str,
    },
    /// `<prefix>_PASSWORD_FILE` could not be read.
    #[error("the password file named by {name} could not be read: {source}")]
    PasswordFile {
        /// The variable that names the file.
        name: String,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// TLS is wanted and the crate was built without its `rustls` feature.
    #[error("TLS is wanted, but crabode-mqtt was built without its `rustls` feature")]
    TlsNotEnabled,
    /// The TLS connector could not be made.
    #[cfg(feature = "rustls")]
    #[error(transparent)]
    Tls(#[from] crate::TlsError),
}

impl Broker {
    /// Reads the broker from the environment variables that start with `prefix` (`MQTT` for
    /// `MQTT_HOST`; a trailing `_` in the prefix is ignored). See the [type](Self) for the
    /// names. Reads the password file, if there is one, on the spot.
    ///
    /// # Errors
    ///
    /// [`EnvError`]: no host, a port or flag that cannot be read, a password with no user
    /// name or with both of its variables, or a password file that cannot be read.
    pub fn from_env(prefix: &str) -> Result<Self, EnvError> {
        Self::from_lookup(prefix, |name| std::env::var_os(name))
    }

    /// Like [`from_env`](Self::from_env) with `lookup` in place of the process's environment:
    /// for tests, or for settings that come from somewhere else (a parsed `.env` file).
    ///
    /// # Errors
    ///
    /// As for [`from_env`](Self::from_env).
    pub fn from_lookup(
        prefix: &str,
        lookup: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Self, EnvError> {
        let prefix = prefix.trim_end_matches('_');
        let name = |suffix: &str| format!("{prefix}_{suffix}");
        let invalid = |suffix: &str, reason| EnvError::Invalid {
            name: name(suffix),
            reason,
        };
        let get = |suffix: &str| -> Result<Option<String>, EnvError> {
            match lookup(&name(suffix)) {
                None => Ok(None),
                Some(value) => {
                    let value = value
                        .into_string()
                        .map_err(|_| invalid(suffix, "the value is not UTF-8"))?;
                    Ok((!value.trim().is_empty()).then_some(value))
                }
            }
        };

        let host = get("HOST")?
            .map(|host| host.trim().to_owned())
            .ok_or_else(|| EnvError::Missing { name: name("HOST") })?;
        if host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(invalid(
                "HOST",
                "expected a host name or an IP address without a port (the port is MQTT_PORT)",
            ));
        }
        let tls = match get("TLS")? {
            None => false,
            Some(value) => match value.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => true,
                "false" | "0" | "no" | "off" => false,
                _ => return Err(invalid("TLS", "expected true or false")),
            },
        };
        let port = match get("PORT")? {
            None if tls => 8883,
            None => 1883,
            Some(value) => value
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|port| *port != 0)
                .ok_or_else(|| invalid("PORT", "expected a port from 1 to 65535"))?,
        };
        let username = get("USER")?;
        let password = match (get("PASSWORD")?, get("PASSWORD_FILE")?) {
            (Some(_), Some(_)) => {
                return Err(invalid(
                    "PASSWORD",
                    "set either the password or a password file, not both",
                ));
            }
            (Some(password), None) => Some(password),
            (None, Some(path)) => {
                let text = std::fs::read_to_string(path.trim()).map_err(|source| {
                    EnvError::PasswordFile {
                        name: name("PASSWORD_FILE"),
                        source,
                    }
                })?;
                let text = text.strip_suffix('\n').unwrap_or(&text);
                let text = text.strip_suffix('\r').unwrap_or(text);
                if text.trim().is_empty() {
                    return Err(invalid("PASSWORD_FILE", "the password file is empty"));
                }
                Some(text.to_owned())
            }
            (None, None) => None,
        };
        if password.is_some() && username.is_none() {
            return Err(invalid("USER", "a password needs a user name"));
        }
        Ok(Self {
            host,
            port,
            tls,
            username,
            password,
        })
    }

    /// The broker's address as `host:port` (an IPv6 address in brackets).
    #[must_use]
    pub fn address(&self) -> String {
        crate::supervisor::host_port(&self.host, self.port)
    }

    /// The connector: [`Tcp`], or with `tls` a `Tls` (cargo feature `rustls`) that trusts the
    /// certificate authorities of the operating system and checks the certificate against the
    /// host.
    ///
    /// # Errors
    ///
    /// [`EnvError::TlsNotEnabled`] when TLS is wanted and the `rustls` feature is off; with it,
    /// `EnvError::Tls` when the connector cannot be made.
    pub fn connector(&self) -> Result<Box<dyn Connect>, EnvError> {
        if !self.tls {
            return Ok(Box::new(Tcp::new(self.address())));
        }
        #[cfg(feature = "rustls")]
        {
            Ok(Box::new(crate::Tls::new(self.address())?))
        }
        #[cfg(not(feature = "rustls"))]
        {
            Err(EnvError::TlsNotEnabled)
        }
    }

    /// [`Options`] for `client_id` with the user name and password (an empty password when
    /// there is only a user name).
    #[must_use]
    pub fn options(&self, client_id: impl Into<String>) -> Options {
        let options = Options::new(client_id);
        match &self.username {
            Some(username) => {
                options.credentials(username.clone(), self.password.clone().unwrap_or_default())
            }
            None => options,
        }
    }
}

impl fmt::Debug for Broker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Broker")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .finish()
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
    fn only_the_host_is_needed() {
        let broker = Broker::from_lookup("MQTT", lookup(&[("MQTT_HOST", "broker")])).unwrap();
        assert_eq!(broker.address(), "broker:1883");
        assert!(!broker.tls && broker.username.is_none() && broker.password.is_none());
    }

    #[test]
    fn a_missing_host_is_named() {
        let error = Broker::from_lookup("MQTT", lookup(&[("MQTT_HOST", "  ")])).unwrap_err();
        assert!(matches!(error, EnvError::Missing { name } if name == "MQTT_HOST"));
    }

    #[test]
    fn tls_changes_the_default_port_and_a_port_wins() {
        let tls = lookup(&[("A_HOST", "h"), ("A_TLS", "Yes")]);
        assert_eq!(Broker::from_lookup("A_", tls).unwrap().address(), "h:8883");
        let both = lookup(&[("A_HOST", "h"), ("A_TLS", "1"), ("A_PORT", "9000")]);
        assert_eq!(Broker::from_lookup("A", both).unwrap().port, 9000);
    }

    #[test]
    fn nonsense_is_refused_by_name() {
        for (variable, value) in [
            ("TLS", "maybe"),
            ("PORT", "0"),
            ("PORT", "70000"),
            ("PORT", "x"),
        ] {
            let name = format!("A_{variable}");
            let error =
                Broker::from_lookup("A", lookup(&[("A_HOST", "h"), (name.as_str(), value)]))
                    .unwrap_err();
            assert!(
                matches!(&error, EnvError::Invalid { name: n, .. } if *n == name),
                "{error}"
            );
        }
        let lonely = lookup(&[("A_HOST", "h"), ("A_PASSWORD", "p")]);
        assert!(matches!(
            Broker::from_lookup("A", lonely),
            Err(EnvError::Invalid { .. })
        ));
        let twice = lookup(&[
            ("A_HOST", "h"),
            ("A_USER", "u"),
            ("A_PASSWORD", "p"),
            ("A_PASSWORD_FILE", "f"),
        ]);
        assert!(matches!(
            Broker::from_lookup("A", twice),
            Err(EnvError::Invalid { .. })
        ));
    }

    #[test]
    fn the_password_can_come_from_a_file() {
        let path = std::env::temp_dir().join(format!("crabode-mqtt-secret-{}", std::process::id()));
        std::fs::write(&path, "s3cret\r\n").unwrap();
        let path_text = path.to_str().unwrap();
        let broker = Broker::from_lookup(
            "A",
            lookup(&[
                ("A_HOST", "h"),
                ("A_USER", "u"),
                ("A_PASSWORD_FILE", path_text),
            ]),
        )
        .unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(broker.password.as_deref(), Some("s3cret"));
        assert!(!format!("{broker:?}").contains("s3cret"));
        let gone = Broker::from_lookup(
            "A",
            lookup(&[
                ("A_HOST", "h"),
                ("A_USER", "u"),
                ("A_PASSWORD_FILE", path_text),
            ]),
        );
        assert!(matches!(gone, Err(EnvError::PasswordFile { .. })));
    }

    #[test]
    fn an_ipv6_host_is_in_brackets() {
        let broker = Broker::from_lookup("A", lookup(&[("A_HOST", "fd00::1")])).unwrap();
        assert_eq!(broker.address(), "[fd00::1]:1883");
    }

    #[test]
    fn options_carry_the_login() {
        let broker = Broker::from_lookup(
            "A",
            lookup(&[("A_HOST", "h"), ("A_USER", "u"), ("A_PASSWORD", "p")]),
        )
        .unwrap();
        assert_eq!(
            broker.options("me").credentials,
            Some(("u".into(), "p".into()))
        );
        assert!(broker.connector().is_ok());
    }

    #[test]
    fn a_host_with_a_port_in_it_is_refused() {
        let error = Broker::from_lookup("A", lookup(&[("A_HOST", "broker:1883")])).unwrap_err();
        assert!(matches!(error, EnvError::Invalid { name, .. } if name == "A_HOST"));
    }

    #[test]
    fn an_empty_password_file_is_refused() {
        for (index, content) in ["", "\n", "  \r\n"].into_iter().enumerate() {
            let path = std::env::temp_dir()
                .join(format!("crabode-mqtt-empty-{}-{index}", std::process::id()));
            std::fs::write(&path, content).unwrap();
            let result = Broker::from_lookup(
                "A",
                lookup(&[
                    ("A_HOST", "h"),
                    ("A_USER", "u"),
                    ("A_PASSWORD_FILE", path.to_str().unwrap()),
                ]),
            );
            std::fs::remove_file(&path).unwrap();
            assert!(
                matches!(result, Err(EnvError::Invalid { ref name, .. }) if name == "A_PASSWORD_FILE"),
                "{content:?}: {result:?}"
            );
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_value_that_is_not_utf8_is_refused() {
        #[cfg(unix)]
        let bad = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![0x70, 0xff, 0x71])
        };
        #[cfg(windows)]
        let bad = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[0x70, 0xd800, 0x71])
        };
        let error = Broker::from_lookup("A", |name| match name {
            "A_HOST" => Some("h".into()),
            "A_USER" => Some("u".into()),
            "A_PASSWORD" => Some(bad.clone()),
            _ => None,
        })
        .unwrap_err();
        assert!(matches!(error, EnvError::Invalid { name, .. } if name == "A_PASSWORD"));
    }
}
