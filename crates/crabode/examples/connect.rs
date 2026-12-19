//! Connecting to Home Assistant, and choosing which automations act for real.
//!
//! Where Home Assistant is comes from the environment, through
//! `RuntimeBuilder::connect_from_env`:
//!
//! - on a computer, `HASS_SERVER` (for example `http://homeassistant.local:8123`) and a
//!   long-lived access token in `HASS_TOKEN` or in the file named by `HASS_TOKEN_FILE`;
//! - as an app of the Supervisor, `SUPERVISOR_SOCKET` or `SUPERVISOR_TOKEN`, which the Supervisor
//!   sets. Pass `--app` to ask for the Supervisor on purpose (`connect_to_supervisor`).
//!
//! Every automation only logs its service calls (dry run) until `LIVE_AUTOMATIONS` names it:
//! a comma-separated list, passed to `dry_run_except`. A name that no automation has is refused
//! when the runtime is built, with the names there are.
//!
//! The automation is a small one: the porch light is turned off when it has been on for eight
//! hours. The entity is written by hand, in a made-up home. A real project generates them with
//! `crabode-codegen`.
//!
//! `HASS_SERVER=... HASS_TOKEN=... cargo run -p crabode --example connect`

use std::process::ExitCode;

use crabode::prelude::*;
use crabode::runtime::{BuildError, RuntimeBuilder};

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

/// The names in `LIVE_AUTOMATIONS`, comma-separated; empty when it is not set.
pub(crate) fn live_automations(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The runtime with its automations, and the ones named in `live` acting for real.
pub(crate) fn runtime(builder: RuntimeBuilder, live: Vec<String>) -> Result<Runtime, BuildError> {
    builder
        .automation("lights_out", lights_out)
        .dry_run_except(live)
        .build()
}

async fn run() -> Result<(), BoxError> {
    let builder = if std::env::args().any(|argument| argument == "--app") {
        Runtime::builder().connect_to_supervisor()
    } else {
        Runtime::builder().connect_from_env()?
    };
    let live = live_automations(std::env::var("LIVE_AUTOMATIONS").ok().as_deref());
    runtime(builder, live)?.run().await?;
    Ok(())
}

#[tokio::main]
#[allow(clippy::print_stderr)]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
