//! The `ha-codegen` command line tool.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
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
    Snapshot(SnapshotArgs),
}

#[derive(Debug, Args)]
struct SnapshotArgs {
    /// Directory with config.json, states.json, services.json and the five *_registry.json files.
    #[arg(long, value_name = "DIR")]
    raw_dir: PathBuf,
    /// Where to write the snapshot.
    #[arg(long, value_name = "FILE")]
    out: PathBuf,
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
    let (snapshot, warnings) = Snapshot::from_raw(&raw)?;
    fs::write(&args.out, snapshot.to_json_string()).map_err(|source| Error::Io {
        path: args.out.clone(),
        source,
    })?;
    eprint!("{}", summary(&snapshot, &warnings));
    eprintln!("wrote {}", args.out.display());
    Ok(())
}

/// What ends up on the terminal after a snapshot: counts, and the warnings worth reading one by one.
fn summary(snapshot: &Snapshot, warnings: &[Warning]) -> String {
    use std::fmt::Write as _;

    let mut per_domain: BTreeMap<&str, usize> = BTreeMap::new();
    for entity in snapshot.entities.values() {
        *per_domain.entry(&entity.domain).or_default() += 1;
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
    // Disabled entities are skipped by design and can be many: they are only counted.
    for warning in warnings
        .iter()
        .filter(|warning| warning.kind != WarningKind::DisabledEntity)
    {
        let _ = writeln!(out, "warning: {warning}");
    }
    out
}
