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
    /// Turn a schema snapshot into Rust source: a folder of modules with a constant per entity.
    ///
    /// Reads only the snapshot and always writes the same bytes for the same snapshot. A file whose
    /// content did not change is not written, so it keeps its modification time and nothing is
    /// rebuilt because of it. Generated files that are no longer produced are removed.
    ///
    /// The folder belongs to the generator: it must be empty, not exist yet, or hold nothing but
    /// files that an earlier run wrote. Mount it with `mod generated;`.
    Generate(GenerateArgs),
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

#[derive(Debug, Args)]
struct GenerateArgs {
    /// The schema snapshot, as `fetch` or `snapshot` wrote it.
    #[arg(long, value_name = "FILE")]
    snapshot: PathBuf,
    /// The folder for the generated modules (mod.rs, entities.rs, areas.rs, …). It is created when
    /// it does not exist. A folder with other files in it is refused.
    #[arg(long, value_name = "DIR")]
    out_dir: PathBuf,
    /// The path the generated code names the runtime crate by: it starts with `::` or `crate`.
    #[arg(long, value_name = "PATH", default_value = "::ha_runtime")]
    runtime_crate: String,
    /// Write nothing: list the files that would change, and fail if there are any. For CI.
    #[arg(long)]
    check: bool,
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
        Command::Generate(args) => generate::run(&args),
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
    check_folder(&args.output.out, "--out")?;
    let raw = RawDump::from_dir(&args.raw_dir)?;
    prepare_snapshot(&raw, Vec::new(), &args.output)?.write()
}

/// The directory that a file or a directory is in.
fn folder_of(path: &Path) -> &Path {
    match path.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    }
}

/// Fails when the directory that `path` goes into is not there. Checked before any work is done, so
/// that a mistyped path does not cost a whole fetch.
fn check_folder(path: &Path, option: &str) -> Result<(), Error> {
    let folder = folder_of(path);
    if folder.is_dir() {
        return Ok(());
    }
    Err(Error::Io {
        path: folder.to_owned(),
        source: io::Error::new(
            io::ErrorKind::NotFound,
            format!("the folder for {option} does not exist"),
        ),
    })
}

/// A snapshot that is ready to be written: nothing is on disk or on the terminal yet.
struct Prepared<'a> {
    /// The file as it will be written.
    text: String,
    /// What is said on standard error once it is written.
    report: String,
    out: &'a Path,
}

/// What every command that writes a snapshot does with the raw responses: convert and merge with the
/// previous snapshot. [`Prepared::write`] does the rest. `warnings` are the ones from getting the raw
/// responses; those of the conversion are added.
fn prepare_snapshot<'a>(
    raw: &RawDump,
    mut warnings: Vec<Warning>,
    output: &'a OutputArgs,
) -> Result<Prepared<'a>, Error> {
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

    let mut report = summary(&snapshot, &warnings);
    match previous_path {
        Some(path) => report.push_str(&format!(
            "merged with the previous snapshot {}\n",
            path.display()
        )),
        None => report.push_str("not merged with a previous snapshot\n"),
    }
    Ok(Prepared {
        text: snapshot.to_json_string(),
        report,
        out: &output.out,
    })
}

impl Prepared<'_> {
    /// Writes the file and says on standard error what happened.
    fn write(self) -> Result<(), Error> {
        write_atomically(self.out, &self.text)?;
        eprint!("{}", self.report);
        eprintln!("wrote {}", self.out.display());
        Ok(())
    }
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
    write()
        .and_then(|()| fs::rename(&temporary, path))
        .map_err(|source| {
            let _ = fs::remove_file(&temporary);
            // The temporary file is ours: the error names the file the user asked for.
            Error::Io {
                path: path.to_owned(),
                source,
            }
        })
}

/// What ends up on the terminal after a snapshot: counts and the warnings.
fn summary(snapshot: &Snapshot, warnings: &[Warning]) -> String {
    use std::fmt::Write as _;

    let service_count: usize = snapshot.services.values().map(BTreeMap::len).sum();

    let mut out = entity_summary(snapshot);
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

/// The first lines of every summary: the version, and the entities per domain.
fn entity_summary(snapshot: &Snapshot) -> String {
    use std::fmt::Write as _;

    let mut per_domain: BTreeMap<&str, usize> = BTreeMap::new();
    for entity_id in snapshot.entities.keys() {
        *per_domain.entry(entity_id.domain()).or_default() += 1;
    }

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
    out
}

/// The `generate` subcommand: what is in the output folder, what changes, and the writing.
mod generate {
    use std::collections::{BTreeMap, BTreeSet};
    use std::ffi::OsString;
    use std::fmt::Write as _;
    use std::fs;
    use std::io;
    use std::path::Path;

    use ha_codegen::Snapshot;
    use ha_codegen::generate::{GENERATED_MARKER, Generated, NoteKind, Options, generate};

    use super::{GenerateArgs, check_folder, entity_summary, read_snapshot, write_atomically};

    /// Runs the subcommand. The error is the text for the user.
    pub(super) fn run(args: &GenerateArgs) -> Result<(), String> {
        let snapshot = read_snapshot(&args.snapshot).map_err(|error| error.to_string())?;
        let options = Options {
            runtime_crate: args.runtime_crate.clone(),
        };
        let generated = generate(&snapshot, &options).map_err(|error| error.to_string())?;

        // Everything is known before anything is touched: a folder that is not ours stays as it is.
        let dir = &args.out_dir;
        let on_disk = generated_files_in(dir)?;
        let wanted: BTreeSet<OsString> = generated.files.keys().map(OsString::from).collect();
        let changed: Vec<&String> = generated
            .files
            .iter()
            .filter(|(name, text)| {
                on_disk.get(&OsString::from(name)).map(Vec::as_slice) != Some(text.as_bytes())
            })
            .map(|(name, _)| name)
            .collect();
        let stale: Vec<&OsString> = on_disk
            .keys()
            .filter(|name| !wanted.contains(*name))
            .collect();

        eprint!("{}", summary(&snapshot, &generated));
        if args.check {
            for name in &changed {
                eprintln!("would write {}", dir.join(name).display());
            }
            for name in &stale {
                eprintln!("would remove {}", dir.join(name).display());
            }
            let count = changed.len() + stale.len();
            return match count {
                0 => {
                    eprintln!("{} is up to date", dir.display());
                    Ok(())
                }
                _ => Err(format!(
                    "{} is not up to date with {}: {count} of its files would change (listed \
                     above). Run `ha-codegen generate` without --check",
                    dir.display(),
                    args.snapshot.display()
                )),
            };
        }

        if !dir.exists() {
            check_folder(dir, "--out-dir").map_err(|error| error.to_string())?;
            fs::create_dir(dir).map_err(|error| failure("create", dir, &error))?;
        }
        for (name, text) in &generated.files {
            let path = dir.join(name);
            if changed.contains(&name) {
                write_atomically(&path, text).map_err(|error| error.to_string())?;
                eprintln!("wrote {}", path.display());
            } else {
                eprintln!("unchanged {}", path.display());
            }
        }
        for name in stale {
            let path = dir.join(name);
            fs::remove_file(&path).map_err(|error| failure("remove", &path, &error))?;
            eprintln!("removed {} (no longer generated)", path.display());
        }
        Ok(())
    }

    fn failure(action: &str, path: &Path, error: &io::Error) -> String {
        format!("cannot {action} {}: {error}", path.display())
    }

    /// The generated files that are in the output folder, by name. Nothing when the folder does not
    /// exist yet. An error when it holds anything else: the generator removes files from this
    /// folder, so it only works in a folder that is its own.
    fn generated_files_in(dir: &Path) -> Result<BTreeMap<OsString, Vec<u8>>, String> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(error) => return Err(failure("read the folder", dir, &error)),
        };
        let mut generated = BTreeMap::new();
        let mut foreign = BTreeSet::new();
        for entry in entries {
            let entry = entry.map_err(|error| failure("read the folder", dir, &error))?;
            let path = entry.path();
            // A folder, or anything else that is not a plain file, is not ours either.
            let content = match entry.file_type() {
                Ok(kind) if kind.is_file() => {
                    Some(fs::read(&path).map_err(|error| failure("read", &path, &error))?)
                }
                Ok(_) => None,
                Err(error) => return Err(failure("read", &path, &error)),
            };
            match content {
                Some(content) if content.starts_with(GENERATED_MARKER.as_bytes()) => {
                    generated.insert(entry.file_name(), content);
                }
                _ => {
                    foreign.insert(entry.file_name());
                }
            }
        }
        if foreign.is_empty() {
            return Ok(generated);
        }
        let mut names: Vec<String> = foreign
            .iter()
            .take(3)
            .map(|name| Path::new(name).display().to_string())
            .collect();
        if foreign.len() > names.len() {
            names.push("…".to_owned());
        }
        Err(format!(
            "{dir} holds {count} {things} that ha-codegen did not write ({names}). Nothing was \
             changed. `generate` rewrites its output folder and removes generated files that are no \
             longer produced, so it only works in a folder of its own: one that is empty, does not \
             exist yet, or holds nothing but generated files (they start with \
             `{GENERATED_MARKER}`). Pass another folder with --out-dir, or move the other files away",
            dir = dir.display(),
            count = foreign.len(),
            things = if foreign.len() == 1 {
                "entry"
            } else {
                "entries"
            },
            names = names.join(", "),
        ))
    }

    /// What ends up on the terminal: counts, and the notes of the generator.
    fn summary(snapshot: &Snapshot, generated: &Generated) -> String {
        let mut out = entity_summary(snapshot);
        // Writing to a String cannot fail.
        let _ = writeln!(
            out,
            "{} areas, {} floors, {} labels",
            snapshot.areas.len(),
            snapshot.floors.len(),
            snapshot.labels.len()
        );
        let mut per_kind: BTreeMap<NoteKind, usize> = BTreeMap::new();
        for note in &generated.notes {
            *per_kind.entry(note.kind).or_default() += 1;
        }
        let _ = writeln!(out, "{} notes", generated.notes.len());
        for (kind, count) in &per_kind {
            let _ = writeln!(out, "  {count:>4}  {}", kind.summary());
        }
        for note in &generated.notes {
            let _ = writeln!(out, "note: {note}");
        }
        out
    }
}

/// The `fetch` subcommand: the address and the token, the connection, the timeout.
///
/// Two rules for everything that is printed here. The token is never part of it. And nothing the
/// server sent is quoted in an error, apart from an error code that is a plain word: a server is not
/// always the Home Assistant it was meant to be.
#[cfg(feature = "fetch")]
mod fetch {
    use std::cell::Cell;
    use std::env;
    use std::error::Error as _;
    use std::fs;
    use std::io;
    use std::path::Path;
    use std::time::Duration;

    use ha_client::{Client, ConnectError};
    use ha_codegen::fetch::{FetchError, fetch_raw};
    use ha_codegen::{RawDump, Warning};
    use serde_json::Value;

    use super::{FetchArgs, Prepared, check_folder, prepare_snapshot};

    /// Runs the subcommand. The error is the text for the user.
    pub(super) fn run(args: &FetchArgs) -> Result<(), String> {
        let url = match &args.url {
            Some(url) => url.clone(),
            None => env_text("HA_URL")?.ok_or(
                "no address of Home Assistant: pass --url or set the HA_URL environment variable",
            )?,
        };
        check_url(&url)?;
        // Before connecting: a mistyped path should not cost a whole fetch.
        check_folder(&args.output.out, "--out").map_err(|error| error.to_string())?;
        if let Some(dir) = &args.save_raw {
            check_folder(dir, "--save-raw").map_err(|error| error.to_string())?;
        }
        let token = read_token(args.token_file.as_deref())?;
        // No message below is built from the token, but a server can send it back, as an error
        // code for example. Whatever the message is made of, the token does not get out with it.
        fetch_and_write(args, &url, &token)
            .map_err(|message| message.replace(&token, "<the access token>"))
    }

    fn fetch_and_write(args: &FetchArgs, url: &str, token: &str) -> Result<(), String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("cannot start the async runtime: {error}"))?;
        let limit = Duration::from_secs(args.timeout);
        let fetched = runtime.block_on(connect_and_fetch(url, token, limit));
        // Not a plain drop: that waits for the threads tokio runs blocking work on, and a name
        // lookup that hangs sits in one of them, long after the timeout has given up on it.
        runtime.shutdown_background();
        let (raw, warnings) = fetched?;

        // A Home Assistant has no reason to send the token back. A server that does is broken or
        // is not Home Assistant, and the token must not end up in a file that gets committed, nor
        // on the terminal with the summary.
        let echoed = raw
            .files()
            .into_iter()
            .filter_map(|(_, response)| response)
            .any(|response| mentions(response, token));
        if echoed {
            return Err(format!(
                "the server at {url} sent the access token back in its answers, which Home \
                 Assistant never does. Nothing was written. Check that the URL is your Home \
                 Assistant, and replace the token if it is not"
            ));
        }
        let prepared = prepare_snapshot(&raw, warnings, &args.output);
        if let Ok(prepared) = &prepared
            && (prepared.text.contains(token) || prepared.report.contains(token))
        {
            return Err(
                "the snapshot would contain the access token (it is in the previous snapshot). \
                 Nothing was written. Use --fresh to start without the previous snapshot"
                    .to_owned(),
            );
        }

        // The raw responses are kept also when no snapshot can be made of them: that is when they
        // are needed most.
        let mut saved = Ok(());
        let mut raw_note = None;
        if let Some(dir) = &args.save_raw {
            saved = raw.write_dir(dir);
            let holds = match saved {
                Ok(()) => "now holds the raw responses",
                Err(_) => "may hold some of the raw responses",
            };
            raw_note = Some((dir, holds));
        }
        let result = saved
            .and(prepared)
            .and_then(Prepared::write)
            .map_err(|error| error.to_string());
        // Last, so that it is not lost above a long summary.
        if let Some((dir, holds)) = raw_note {
            eprintln!(
                "warning: {} {holds} of Home Assistant, with live values (states, locations, \
                 serial numbers). Do not commit that directory.",
                dir.display()
            );
        }
        result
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

    /// Refuses an address with a user name or password in it (`http://user:password@host`). It would
    /// be repeated in every message about the connection, and the token is the only credential.
    fn check_url(url: &str) -> Result<(), String> {
        let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
        let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        if host.contains('@') {
            return Err(
                "the address of Home Assistant must not contain a user name or a password (the \
                 part before the `@`). Pass the plain address, such as http://host:8123: the access \
                 token is the only credential"
                    .to_owned(),
            );
        }
        Ok(())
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

    /// Connects, authenticates, fetches and closes the connection, all within `limit`.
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
            // Say goodbye properly: `close` only asks for it, and nothing runs the connection any
            // more once this function has returned. When `closed` resolves, the connection task
            // has handed its close frame to the socket.
            client.close();
            client.closed().await;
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

    /// What went wrong while connecting, and what to check, in words of our own: what the server
    /// sent is never quoted.
    fn connect_failure(url: &str, error: &ConnectError) -> String {
        match error {
            // Nothing was sent yet, and these say exactly what is wrong with the address.
            ConnectError::InvalidUrl { .. } | ConnectError::InvalidOptions { .. } => {
                error.to_string()
            }
            ConnectError::TlsNotEnabled { .. } => format!(
                "{url} needs TLS, and this ha-codegen was built without it. Build it with the \
                 `rustls` cargo feature"
            ),
            ConnectError::AuthInvalid { .. } => format!(
                "Home Assistant at {url} rejected the access token. Check the token (--token-file or \
                 HA_TOKEN): it must be a long-lived access token of this Home Assistant, made on your \
                 profile page under Security"
            ),
            ConnectError::Closed => format!(
                "{url} closed the connection before the login was done. Check the URL, and whether \
                 Home Assistant has finished starting"
            ),
            _ => match local_cause(error) {
                Some(cause) => format!(
                    "could not connect to Home Assistant at {url}: {cause}. Check the URL, and that \
                     Home Assistant is running and can be reached from this machine"
                ),
                None => format!(
                    "{url} did not answer like Home Assistant. Check the URL (the address and the \
                     port), and whether Home Assistant has finished starting"
                ),
            },
        }
    }

    /// Why no connection came about, if this machine can say so: the words of the operating system
    /// for an error of its own (connection refused, host not found), or else the kind of the error.
    /// `None` when the failure lies in what the server sent.
    fn local_cause(error: &ConnectError) -> Option<String> {
        let mut cause = error.source();
        while let Some(error) = cause {
            if let Some(error) = error.downcast_ref::<io::Error>() {
                return Some(match error.raw_os_error() {
                    Some(_) => error.to_string(),
                    None => error.kind().to_string(),
                });
            }
            cause = error.source();
        }
        None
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
