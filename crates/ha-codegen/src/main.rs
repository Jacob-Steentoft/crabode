//! The `ha-codegen` command line tool.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use ha_codegen::{Error, RawDump, Snapshot, Warning, WarningKind};

/// Generates typed Rust for the entities and services of a Home Assistant instance.
#[derive(Debug, Parser)]
#[command(name = "ha-codegen", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

// `generate` is added here as a further variant, with its own `Args` struct and a function like
// `snapshot` below.
#[derive(Debug, Subcommand)]
enum Command {
    /// Turn a directory of raw Home Assistant responses into a schema snapshot.
    ///
    /// What entities report depends on the moment (a light that is off, a device that is unavailable),
    /// so the new snapshot is merged with the previous one: what was known stays known.
    Snapshot(SnapshotArgs),
    /// Read the entities and services of a running Home Assistant and write a schema snapshot.
    ///
    /// Only reads: the configuration, the states, the services, the registries and the English names
    /// of the services. Nothing in Home Assistant is changed. The snapshot holds the schema and no
    /// live values, and is merged with the previous one, as `snapshot` does.
    ///
    /// The access token is read from --token-file or, without it, from the HA_TOKEN environment
    /// variable. There is deliberately no --token argument: arguments show up in process lists and in
    /// the shell history. The token is never printed.
    #[cfg(feature = "fetch")]
    Fetch(FetchArgs),
}

#[derive(Debug, Args)]
struct SnapshotArgs {
    /// Directory with config.json, states.json, services.json, the five *_registry.json files and,
    /// optionally, service_translations.json.
    #[arg(long, value_name = "DIR")]
    raw_dir: PathBuf,
    #[command(flatten)]
    output: OutputArgs,
}

#[cfg(feature = "fetch")]
#[derive(Debug, Args)]
struct FetchArgs {
    /// Address of Home Assistant, such as http://homeassistant.local:8123 [default: the HA_URL
    /// environment variable].
    #[arg(long, value_name = "URL")]
    url: Option<String>,
    /// File that holds a long-lived access token and nothing else [default: the token in the HA_TOKEN
    /// environment variable].
    ///
    /// There is no --token argument, on purpose: arguments show up in process lists and in the shell
    /// history.
    #[arg(long, value_name = "PATH")]
    token_file: Option<PathBuf>,
    #[command(flatten)]
    output: OutputArgs,
    /// Also write the nine raw responses to this directory, as `snapshot --raw-dir` reads them. They
    /// contain live values (states, locations, serial numbers): never commit that directory.
    #[arg(long, value_name = "DIR")]
    save_raw: Option<PathBuf>,
    /// Give up when connecting and fetching together take longer than this.
    #[arg(
        long,
        value_name = "SECONDS",
        default_value_t = 30,
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    timeout: u64,
}

/// Where the snapshot goes and what it is merged with: the same for every command that writes one.
#[derive(Debug, Args)]
struct OutputArgs {
    /// Where to write the snapshot.
    #[arg(long, value_name = "FILE")]
    out: PathBuf,
    /// The snapshot to merge with [default: the --out file, if it exists].
    #[arg(long, value_name = "FILE", conflicts_with = "fresh")]
    previous: Option<PathBuf>,
    /// Do not merge with a previous snapshot: describe only what Home Assistant shows right now.
    #[arg(long)]
    fresh: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Snapshot(args) => snapshot(&args).map_err(|error| error.to_string()),
        #[cfg(feature = "fetch")]
        Command::Fetch(args) => fetch::run(&args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn snapshot(args: &SnapshotArgs) -> Result<(), Error> {
    let raw = RawDump::from_dir(&args.raw_dir)?;
    write_snapshot(&raw, Vec::new(), &args.output)
}

/// What every command that writes a snapshot does with the raw responses: convert, merge with the
/// previous snapshot, write, and say on standard error what happened. `warnings` are the ones from
/// getting the raw responses; those of the conversion are added.
fn write_snapshot(
    raw: &RawDump,
    mut warnings: Vec<Warning>,
    output: &OutputArgs,
) -> Result<(), Error> {
    let (mut snapshot, converting) = Snapshot::from_raw(raw)?;
    warnings.extend(converting);

    let previous_path = if output.fresh {
        None
    } else if let Some(path) = &output.previous {
        Some(path)
    } else {
        Some(&output.out).filter(|out| out.exists())
    };
    if let Some(path) = previous_path {
        let previous = read_snapshot(path).map_err(|source| Error::Previous {
            path: path.clone(),
            source: Box::new(source),
        })?;
        snapshot.merge_previous(&previous);
    }

    write_atomically(&output.out, &snapshot.to_json_string())?;
    eprint!("{}", summary(&snapshot, &warnings));
    match previous_path {
        Some(path) => eprintln!("merged with the previous snapshot {}", path.display()),
        None => eprintln!("not merged with a previous snapshot"),
    }
    eprintln!("wrote {}", output.out.display());
    Ok(())
}

fn read_snapshot(path: &Path) -> Result<Snapshot, Error> {
    let text = fs::read_to_string(path).map_err(|source| Error::Io {
        path: path.to_owned(),
        source,
    })?;
    Snapshot::from_json_str(&text)
}

/// Writes a file so that it is either the old one or the complete new one, also when the write fails
/// halfway: the text goes to a temporary file in the same directory, which then takes the place of
/// `path`.
fn write_atomically(path: &Path, text: &str) -> Result<(), Error> {
    let file_name = path.file_name().ok_or_else(|| Error::Io {
        path: path.to_owned(),
        source: io::Error::new(
            io::ErrorKind::InvalidInput,
            "this is not the name of a file",
        ),
    })?;
    let mut temporary_name = OsString::from(".");
    temporary_name.push(file_name);
    temporary_name.push(format!(".{}.tmp", std::process::id()));
    let temporary = path.with_file_name(temporary_name);

    let write = || {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(text.as_bytes())?;
        // On disk before the rename, so that a crash cannot leave an empty file under the real name.
        file.sync_all()
    };
    let written = write()
        .map_err(|source| (temporary.as_path(), source))
        .and_then(|()| fs::rename(&temporary, path).map_err(|source| (path, source)));
    written.map_err(|(failed, source)| {
        let _ = fs::remove_file(&temporary);
        Error::Io {
            path: failed.to_owned(),
            source,
        }
    })
}

/// What ends up on the terminal after a snapshot: counts and the warnings.
fn summary(snapshot: &Snapshot, warnings: &[Warning]) -> String {
    use std::fmt::Write as _;

    let mut per_domain: BTreeMap<&str, usize> = BTreeMap::new();
    for entity_id in snapshot.entities.keys() {
        *per_domain.entry(entity_id.domain()).or_default() += 1;
    }
    let service_count: usize = snapshot.services.values().map(BTreeMap::len).sum();

    let mut out = String::new();
    // Writing to a String cannot fail.
    let _ = writeln!(out, "Home Assistant {}", snapshot.ha_version);
    let _ = writeln!(
        out,
        "{} entities in {} domains",
        snapshot.entities.len(),
        per_domain.len()
    );
    let width = per_domain
        .keys()
        .map(|domain| domain.len())
        .max()
        .unwrap_or(0);
    for (domain, count) in &per_domain {
        let _ = writeln!(out, "  {domain:<width$}  {count:>4}");
    }
    let _ = writeln!(
        out,
        "{service_count} services in {} domains",
        snapshot.services.len()
    );

    let mut per_kind: BTreeMap<WarningKind, usize> = BTreeMap::new();
    for warning in warnings {
        *per_kind.entry(warning.kind).or_default() += 1;
    }
    let _ = writeln!(out, "{} warnings", warnings.len());
    for (kind, count) in &per_kind {
        let _ = writeln!(out, "  {count:>4}  {}", kind.summary());
    }
    for warning in warnings {
        let _ = writeln!(out, "warning: {warning}");
    }
    out
}

/// The `fetch` subcommand: the address and the token, the connection, the timeout.
#[cfg(feature = "fetch")]
mod fetch {
    use std::cell::Cell;
    use std::env;
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    use ha_client::{Client, ConnectError};
    use ha_codegen::fetch::{FetchError, fetch_raw};
    use ha_codegen::{RawDump, Warning};

    use super::{FetchArgs, write_snapshot};

    /// Runs the subcommand. The error is the text for the user.
    pub(super) fn run(args: &FetchArgs) -> Result<(), String> {
        let url = match &args.url {
            Some(url) => url.clone(),
            None => env_text("HA_URL")?.ok_or(
                "no address of Home Assistant: pass --url or set the HA_URL environment variable",
            )?,
        };
        let token = read_token(args.token_file.as_deref())?;
        // No message below is built from the token. This is for the day a library underneath
        // starts quoting what it sent.
        fetch_and_write(args, &url, &token)
            .map_err(|message| message.replace(&token, "<the access token>"))
    }

    fn fetch_and_write(args: &FetchArgs, url: &str, token: &str) -> Result<(), String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("cannot start the async runtime: {error}"))?;
        let limit = Duration::from_secs(args.timeout);
        let (raw, warnings) = runtime.block_on(connect_and_fetch(url, token, limit))?;
        drop(runtime);

        let saved = match &args.save_raw {
            Some(dir) => raw.write_dir(dir),
            None => Ok(()),
        };
        let result = saved.and_then(|()| write_snapshot(&raw, warnings, &args.output));
        // Last, so that it is not lost above a long summary; and also after a failure, because raw
        // responses are on disk either way.
        if let Some(dir) = &args.save_raw {
            eprintln!(
                "warning: {} now holds the raw responses of Home Assistant, with live values \
                 (states, locations, serial numbers). Do not commit that directory.",
                dir.display()
            );
        }
        result.map_err(|error| error.to_string())
    }

    /// The token from the file or, without one, from `HA_TOKEN`. Never from an argument.
    fn read_token(token_file: Option<&Path>) -> Result<String, String> {
        let (text, source) = match token_file {
            Some(path) => {
                // The error of the operating system: it says nothing about what is in the file.
                let text = fs::read_to_string(path).map_err(|error| {
                    format!("cannot read the token file {}: {error}", path.display())
                })?;
                (text, format!("the token file {}", path.display()))
            }
            None => {
                let text = env_text("HA_TOKEN")?.ok_or(
                    "no access token: pass --token-file <PATH> or set the HA_TOKEN environment \
                     variable (there is no --token argument, on purpose: arguments show up in process \
                     lists and in the shell history)",
                )?;
                (text, "the HA_TOKEN environment variable".to_owned())
            }
        };
        // Files written by Windows tools may start with a byte order mark.
        let token = text.trim_start_matches('\u{feff}').trim();
        if token.is_empty() {
            return Err(format!("{source} is empty: it must hold the access token"));
        }
        if token.contains(char::is_whitespace) {
            return Err(format!(
                "{source} must hold the access token and nothing else (it has spaces or several lines)"
            ));
        }
        Ok(token.to_owned())
    }

    /// An environment variable; `None` when it is not set or empty.
    fn env_text(name: &str) -> Result<Option<String>, String> {
        match env::var(name) {
            Ok(text) if text.trim().is_empty() => Ok(None),
            Ok(text) => Ok(Some(text)),
            Err(env::VarError::NotPresent) => Ok(None),
            Err(env::VarError::NotUnicode(_)) => {
                Err(format!("the {name} environment variable is not valid text"))
            }
        }
    }

    /// Connects, authenticates and fetches, all within `limit`.
    async fn connect_and_fetch(
        url: &str,
        token: &str,
        limit: Duration,
    ) -> Result<(RawDump, Vec<Warning>), String> {
        let connected = Cell::new(false);
        let work = async {
            let client = Client::connect(url, token)
                .await
                .map_err(|error| connect_failure(url, &error))?;
            connected.set(true);
            let fetched = fetch_raw(&client).await;
            client.close();
            fetched.map_err(|error| fetch_failure(&error))
        };
        match tokio::time::timeout(limit, work).await {
            Ok(result) => result,
            Err(_) => {
                let seconds = limit.as_secs();
                Err(if connected.get() {
                    format!(
                        "Home Assistant at {url} did not answer everything within {seconds} s. It may \
                         be busy or still starting: try again, or allow more time with --timeout"
                    )
                } else {
                    format!(
                        "no connection to Home Assistant at {url} within {seconds} s. Check the URL, \
                         and that Home Assistant is running and can be reached from this machine"
                    )
                })
            }
        }
    }

    /// What went wrong while connecting, and what to check. Never quotes what the server sent.
    fn connect_failure(url: &str, error: &ConnectError) -> String {
        match error {
            ConnectError::AuthInvalid { .. } => format!(
                "Home Assistant at {url} rejected the access token. Check the token (--token-file or \
                 HA_TOKEN): it must be a long-lived access token of this Home Assistant, made on your \
                 profile page under Security"
            ),
            ConnectError::Transport(_) => format!(
                "{error} ({url}). Check the URL, and that Home Assistant is running and can be \
                 reached from this machine"
            ),
            ConnectError::Protocol(_) | ConnectError::Closed => format!(
                "{url} did not answer like Home Assistant ({error}). Check the URL, and whether Home \
                 Assistant has finished starting"
            ),
            ConnectError::TlsNotEnabled { .. } => format!(
                "{url} needs TLS, and this ha-codegen was built without it. Build it with the \
                 `rustls` cargo feature"
            ),
            // The address or the options are wrong: these say exactly what.
            _ => error.to_string(),
        }
    }

    fn fetch_failure(error: &FetchError) -> String {
        let advice = match error {
            FetchError::ConnectionLost { .. } => {
                "Check that Home Assistant is still running (it may be restarting), then try again"
            }
            _ => "Check that Home Assistant has finished starting, then try again",
        };
        format!("{error}. {advice}")
    }
}
