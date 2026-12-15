//! The `ha-codegen` command line tool.

use std::collections::BTreeMap;
use std::fs;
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

// `fetch` and `generate` are added here as further variants, each with its own `Args` struct and a
// function like `snapshot` below.
#[derive(Debug, Subcommand)]
enum Command {
    /// Turn a directory of raw Home Assistant responses into a schema snapshot.
    ///
    /// What entities report depends on the moment (a light that is off, a device that is unavailable),
    /// so the new snapshot is merged with the previous one: what was known stays known.
    Snapshot(SnapshotArgs),
}

#[derive(Debug, Args)]
struct SnapshotArgs {
    /// Directory with config.json, states.json, services.json, the five *_registry.json files and,
    /// optionally, service_translations.json.
    #[arg(long, value_name = "DIR")]
    raw_dir: PathBuf,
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
        Command::Snapshot(args) => snapshot(&args),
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
    let (mut snapshot, warnings) = Snapshot::from_raw(&raw)?;

    let previous_path = if args.fresh {
        None
    } else if let Some(path) = &args.previous {
        Some(path)
    } else {
        Some(&args.out).filter(|out| out.exists())
    };
    if let Some(path) = previous_path {
        let previous = read_snapshot(path).map_err(|source| Error::Previous {
            path: path.clone(),
            source: Box::new(source),
        })?;
        snapshot.merge_previous(&previous);
    }

    fs::write(&args.out, snapshot.to_json_string()).map_err(|source| Error::Io {
        path: args.out.clone(),
        source,
    })?;
    eprint!("{}", summary(&snapshot, &warnings));
    match previous_path {
        Some(path) => eprintln!("merged with the previous snapshot {}", path.display()),
        None => eprintln!("not merged with a previous snapshot"),
    }
    eprintln!("wrote {}", args.out.display());
    Ok(())
}

fn read_snapshot(path: &Path) -> Result<Snapshot, Error> {
    let text = fs::read_to_string(path).map_err(|source| Error::Io {
        path: path.to_owned(),
        source,
    })?;
    Snapshot::from_json_str(&text)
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
