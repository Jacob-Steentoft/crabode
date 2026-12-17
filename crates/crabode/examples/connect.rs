//! Connecting to Home Assistant: the address and the access token come from the environment, a
//! missing one is an error that says what to do, and the program only logs its service calls
//! until `DRY_RUN=false` is set.
//!
//! - `HA_URL`: the address, for example `http://homeassistant.local:8123`.
//! - `HA_TOKEN`: a long-lived access token (profile page, Security, in Home Assistant).
//! - `DRY_RUN`: `true` (the default) or `false`.
//!
//! The automation is a small one: the porch light is turned off when it has been on for eight
//! hours. The entity is written by hand, in a made-up home. A real project generates them with
//! `crabode-codegen`.
//!
//! `HA_URL=... HA_TOKEN=... cargo run -p crabode --example connect`

use std::fmt;
use std::process::ExitCode;

use crabode::prelude::*;

pub(crate) const PORCH: Light = Light::new("light.porch");

pub(crate) const LIMIT: Duration = Duration::from_secs(8 * 3600);

pub(crate) fn turn_off() -> ServiceCall {
    ServiceCall::new("light", "turn_off").target(PORCH)
}

pub(crate) async fn lights_out(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(PORCH.on()).for_at_least(LIMIT).await;
        ha.call(&turn_off()).await?;
        ha.wait_until(PORCH.off()).await;
    }
}

/// What the program needs to know before it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) url: String,
    pub(crate) token: String,
    pub(crate) dry_run: bool,
}

/// Why the settings are not usable. `Display` says what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SettingsError {
    Missing(&'static str),
    DryRun(String),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing("HA_URL") => f.write_str(
                "HA_URL is not set: give the address of Home Assistant, \
                 for example http://homeassistant.local:8123",
            ),
            Self::Missing(name) => write!(
                f,
                "{name} is not set: make a long-lived access token on your profile page in \
                 Home Assistant (Security) and set {name} to it"
            ),
            Self::DryRun(value) => {
                write!(f, "DRY_RUN is {value:?}: use true or false")
            }
        }
    }
}

impl std::error::Error for SettingsError {}

impl Settings {
    pub(crate) fn from_env() -> Result<Self, SettingsError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    pub(crate) fn from_lookup(
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, SettingsError> {
        let required = |name: &'static str| {
            lookup(name)
                .filter(|value| !value.trim().is_empty())
                .ok_or(SettingsError::Missing(name))
        };
        let dry_run = match lookup("DRY_RUN").as_deref() {
            None | Some("true") => true,
            Some("false") => false,
            Some(other) => return Err(SettingsError::DryRun(other.to_owned())),
        };
        Ok(Self {
            url: required("HA_URL")?,
            token: required("HA_TOKEN")?,
            dry_run,
        })
    }
}

async fn run(settings: Settings) -> Result<(), BoxError> {
    Runtime::builder()
        .connect_to(settings.url, settings.token)
        .automation("lights_out", lights_out)
        .dry_run(settings.dry_run)
        .build()?
        .run()
        .await?;
    Ok(())
}

#[tokio::main]
#[allow(clippy::print_stderr)]
async fn main() -> ExitCode {
    let settings = match Settings::from_env() {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };
    match run(settings).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
