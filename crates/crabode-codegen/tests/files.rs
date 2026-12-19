//! Writing and reading what the crate makes: the generated folder (`generate::write`) and the snapshot
//! file. Every home here is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crabode_codegen::generate::{
    GENERATED_MARKER, Generated, Options, RemovalReason, WriteError, WriteMode, generate, write,
};
use crabode_codegen::schema::{Entity, EntityId, SCHEMA_VERSION, Snapshot};
use crabode_codegen::{Error, WarningKind};
use serde_json::json;

/// An empty directory of its own for one test.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("files-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn home() -> Snapshot {
    let mut snapshot = Snapshot {
        schema_version: SCHEMA_VERSION,
        ha_version: "2026.1.0".to_owned(),
        unit_system: BTreeMap::new(),
        floors: BTreeMap::new(),
        areas: BTreeMap::new(),
        labels: BTreeMap::new(),
        entities: BTreeMap::new(),
        services: BTreeMap::new(),
    };
    for id in ["light.porch", "light.hall", "switch.heater"] {
        snapshot
            .entities
            .insert(EntityId::new(id).unwrap(), Entity::default());
    }
    snapshot
}

fn generated() -> Generated {
    generate(&home(), &Options::default()).unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn header() -> String {
    format!(
        "{GENERATED_MARKER}. Do not edit by hand; regenerate with `crabode-codegen generate`.\n"
    )
}

// ---------------------------------------------------------------------------------------------
// generate::write

#[test]
fn a_new_folder_is_created_and_the_second_run_finds_everything_in_place() {
    let dir = scratch("new").join("generated");
    let generated = generated();
    let files: Vec<String> = generated.files.keys().cloned().collect();

    let first = write(&dir, &generated, WriteMode::Write).unwrap();
    assert_eq!(first.changed, files);
    assert!(first.removed.is_empty() && first.unchanged.is_empty());
    assert!(!first.is_up_to_date());
    assert_eq!(first.change_count(), files.len());
    assert_eq!(names(&dir), files);
    for (name, text) in &generated.files {
        assert_eq!(&fs::read_to_string(dir.join(name)).unwrap(), text);
    }

    let second = write(&dir, &generated, WriteMode::Write).unwrap();
    assert!(second.is_up_to_date());
    assert_eq!(second.change_count(), 0);
    assert_eq!(second.unchanged, files);
    assert_eq!(second.changed, [] as [String; 0]);
}

#[test]
fn a_folder_whose_parent_is_missing_is_refused_by_name_and_nothing_is_made() {
    let base = scratch("no-parent");
    let parent = base.join("src");
    let dir = parent.join("generated");

    let error = write(&dir, &generated(), WriteMode::Write).unwrap_err();
    match &error {
        WriteError::NoParent {
            dir: refused,
            parent: missing,
        } => {
            assert_eq!((refused, missing), (&dir, &parent));
        }
        other => panic!("{other:?}"),
    }
    let message = error.to_string();
    assert!(message.contains(&parent.display().to_string()), "{message}");
    assert!(!parent.exists());

    let check = write(&dir, &generated(), WriteMode::Check).unwrap();
    assert!(!check.is_up_to_date());
    assert!(!parent.exists());
}

#[test]
fn only_the_files_that_differ_are_written() {
    let dir = scratch("differ");
    let generated = generated();
    write(&dir, &generated, WriteMode::Write).unwrap();
    fs::write(dir.join("areas.rs"), format!("{}// edited\n", header())).unwrap();

    let report = write(&dir, &generated, WriteMode::Write).unwrap();
    assert_eq!(report.changed, ["areas.rs"]);
    assert_eq!(report.unchanged.len(), generated.files.len() - 1);
    assert_eq!(
        fs::read_to_string(dir.join("areas.rs")).unwrap(),
        generated.files["areas.rs"]
    );
}

#[test]
fn a_file_with_windows_line_ends_counts_as_unchanged_and_stays_as_it_is() {
    let dir = scratch("crlf");
    let generated = generated();
    write(&dir, &generated, WriteMode::Write).unwrap();
    let crlf = generated.files["entities.rs"].replace('\n', "\r\n");
    fs::write(dir.join("entities.rs"), &crlf).unwrap();

    let report = write(&dir, &generated, WriteMode::Write).unwrap();
    assert!(report.is_up_to_date(), "{report:?}");
    assert_eq!(fs::read_to_string(dir.join("entities.rs")).unwrap(), crlf);
}

#[test]
fn a_check_changes_nothing_and_says_what_a_write_would_do() {
    let dir = scratch("check");
    let generated = generated();
    write(&dir, &generated, WriteMode::Write).unwrap();
    // One file edited, one no longer generated, one temporary file of a run that was killed.
    fs::write(dir.join("areas.rs"), format!("{}// edited\n", header())).unwrap();
    fs::write(dir.join("labels.rs"), format!("{}// old\n", header())).unwrap();
    fs::write(dir.join(".entities.rs.4242.tmp"), "").unwrap();
    let contents = |dir: &Path| -> Vec<(String, String)> {
        names(dir)
            .into_iter()
            .map(|name| {
                let text = fs::read_to_string(dir.join(&name)).unwrap();
                (name, text)
            })
            .collect()
    };
    let before = contents(&dir);

    let report = write(&dir, &generated, WriteMode::Check).unwrap();

    assert_eq!(report.changed, ["areas.rs"]);
    let removed: Vec<(&str, &RemovalReason)> = report
        .removed
        .iter()
        .map(|removal| (removal.file.as_str(), &removal.reason))
        .collect();
    assert_eq!(
        removed,
        [
            ("labels.rs", &RemovalReason::NoLongerGenerated),
            (".entities.rs.4242.tmp", &RemovalReason::Interrupted),
        ]
    );
    assert_eq!(report.change_count(), 3);
    assert_eq!(contents(&dir), before);

    // The same run in write mode does what the check said.
    let done = write(&dir, &generated, WriteMode::Write).unwrap();
    assert_eq!(done, report);
    assert!(
        write(&dir, &generated, WriteMode::Check)
            .unwrap()
            .is_up_to_date()
    );
}

#[test]
fn a_check_does_not_create_the_folder() {
    let dir = scratch("check-missing").join("generated");
    let generated = generated();

    let report = write(&dir, &generated, WriteMode::Check).unwrap();

    assert_eq!(report.changed.len(), generated.files.len());
    assert!(!dir.exists());
    assert_eq!(names(dir.parent().unwrap()), [] as [&str; 0]);
}

#[test]
fn generated_files_that_are_no_longer_produced_are_removed_whatever_they_are_called() {
    let dir = scratch("stale");
    let generated = generated();
    write(&dir, &generated, WriteMode::Write).unwrap();
    fs::write(dir.join("labels.rs"), format!("{}// old\n", header())).unwrap();
    fs::write(dir.join("old_name.RS"), format!("{}// old\n", header())).unwrap();
    fs::write(dir.join(".labels.rs.17.tmp"), "half").unwrap();

    let report = write(&dir, &generated, WriteMode::Write).unwrap();

    assert_eq!(
        names(&dir),
        generated.files.keys().cloned().collect::<Vec<_>>()
    );
    let removed: Vec<&str> = report.removed.iter().map(|r| r.file.as_str()).collect();
    assert_eq!(removed, ["labels.rs", "old_name.RS", ".labels.rs.17.tmp"]);
    assert_eq!(report.removed[0].reason, RemovalReason::NoLongerGenerated);
    assert_eq!(report.removed[2].reason, RemovalReason::Interrupted);
}

#[test]
fn a_file_spelled_in_another_case_is_removed_and_says_so() {
    let dir = scratch("case");
    let generated = generated();
    write(&dir, &generated, WriteMode::Write).unwrap();
    fs::rename(dir.join("entities.rs"), dir.join("Entities.rs")).unwrap();
    if names(&dir).contains(&"entities.rs".to_owned()) {
        // A file system that does not tell the two spellings apart: nothing to test.
        return;
    }

    let report = write(&dir, &generated, WriteMode::Write).unwrap();

    assert_eq!(
        report.removed[0].reason,
        RemovalReason::Respelled {
            now: "entities.rs".to_owned()
        }
    );
    assert_eq!(
        report.removed[0].reason.to_string(),
        "the file is spelled entities.rs"
    );
    assert!(names(&dir).contains(&"entities.rs".to_owned()));
    assert!(!names(&dir).contains(&"Entities.rs".to_owned()));
}

#[test]
fn a_folder_with_something_of_someone_else_is_refused_and_nothing_in_it_changes() {
    let dir = scratch("foreign");
    let generated = generated();
    fs::write(dir.join("main.rs"), "fn main() {}\n").unwrap();
    fs::create_dir(dir.join("nested")).unwrap();
    let old = format!("{}// old\n", header());
    fs::write(dir.join("entities.rs"), &old).unwrap();

    for mode in [WriteMode::Write, WriteMode::Check] {
        let error = write(&dir, &generated, mode).unwrap_err();
        let WriteError::NotOurs {
            dir: named,
            entries,
        } = &error
        else {
            panic!("{error:?}");
        };
        assert_eq!(named, &dir);
        assert_eq!(entries, &["main.rs", "nested"]);
        assert!(
            error
                .to_string()
                .contains("holds 2 entries that crabode-codegen did not write (main.rs, nested)"),
            "{error}"
        );
        assert_eq!(names(&dir), ["entities.rs", "main.rs", "nested"]);
        assert_eq!(fs::read_to_string(dir.join("entities.rs")).unwrap(), old);
    }
}

#[test]
fn a_rust_file_that_only_mentions_the_marker_is_someone_elses() {
    let dir = scratch("marker-lower");
    fs::write(dir.join("mine.rs"), format!("// see below\n{}", header())).unwrap();
    assert!(matches!(
        write(&dir, &generated(), WriteMode::Write).unwrap_err(),
        WriteError::NotOurs { .. }
    ));
}

// ---------------------------------------------------------------------------------------------
// The snapshot file

#[test]
fn a_snapshot_is_written_whole_and_read_again() {
    let dir = scratch("snapshot");
    let path = dir.join("snapshot.json");
    let snapshot = home();

    snapshot.write(&path).unwrap();

    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        snapshot.to_json_string()
    );
    assert_eq!(Snapshot::read(&path).unwrap(), snapshot);
    assert_eq!(names(&dir), ["snapshot.json"]);

    // Writing again replaces it.
    let mut other = snapshot.clone();
    other.ha_version = "2026.2.0".to_owned();
    other.write(&path).unwrap();
    assert_eq!(Snapshot::read(&path).unwrap(), other);
    assert_eq!(names(&dir), ["snapshot.json"]);
}

#[test]
fn a_write_that_fails_names_the_file_and_leaves_nothing_behind() {
    let dir = scratch("snapshot-fails");
    // The name is taken by a directory: the temporary file is written, and putting it in place fails.
    let path = dir.join("snapshot.json");
    fs::create_dir(&path).unwrap();

    let error = home().write(&path).unwrap_err();

    assert!(
        matches!(&error, Error::Io { path: named, .. } if named == &path),
        "{error:?}"
    );
    assert_eq!(names(&dir), ["snapshot.json"]);
    assert!(path.is_dir());

    // No folder at all.
    let path = dir.join("missing").join("snapshot.json");
    assert!(matches!(home().write(&path).unwrap_err(), Error::Io { .. }));
    // Not the name of a file.
    assert!(matches!(
        home().write(Path::new("")).unwrap_err(),
        Error::Io { .. }
    ));
}

#[test]
fn reading_says_what_is_wrong_with_the_file() {
    let dir = scratch("snapshot-read");
    let path = dir.join("snapshot.json");

    assert!(matches!(
        Snapshot::read(&path).unwrap_err(),
        Error::Io { .. }
    ));

    fs::write(&path, "not json").unwrap();
    assert!(matches!(
        Snapshot::read(&path).unwrap_err(),
        Error::Snapshot(_)
    ));

    let mut text: serde_json::Value = serde_json::from_str(&home().to_json_string()).unwrap();
    text["schema_version"] = json!(SCHEMA_VERSION + 1);
    fs::write(&path, text.to_string()).unwrap();
    assert!(matches!(
        Snapshot::read(&path).unwrap_err(),
        Error::UnsupportedSchemaVersion { .. }
    ));
}

// ---------------------------------------------------------------------------------------------
// The summaries

#[test]
fn the_summary_of_a_snapshot() {
    let mut snapshot = home();
    snapshot.services.entry("light".to_owned()).or_default();
    assert_eq!(
        snapshot.summary(),
        "Home Assistant 2026.1.0\n\
         3 entities in 2 domains\n\
         \x20 light      2\n\
         \x20 switch     1\n\
         0 services in 1 domain\n\
         0 areas, 0 floors, 0 labels\n"
    );
}

#[test]
fn the_summary_of_what_was_generated_counts_the_notes() {
    let mut snapshot = home();
    snapshot
        .entities
        .insert(EntityId::new("light.all").unwrap(), Entity::default());
    let generated = generate(&snapshot, &Options::default()).unwrap();
    assert_eq!(
        generated.summary(),
        "0 services: 0 enums for fields with fixed choices, 0 methods on handles\n\
         1 note\n\
         \x20    1  names changed to be valid Rust\n\
         note: `light.all` is `entities::light::ALL_`: the generator uses `ALL` itself in that module\n"
    );
}

#[test]
fn the_summary_of_warnings_counts_them_by_kind() {
    use crabode_codegen::Warning;
    let warnings = [
        Warning {
            kind: WarningKind::DuplicateId,
            subject: "light.porch".to_owned(),
        },
        Warning {
            kind: WarningKind::DuplicateId,
            subject: "light.hall".to_owned(),
        },
        Warning {
            kind: WarningKind::NoTranslations,
            subject: "the dump".to_owned(),
        },
    ];
    assert_eq!(
        Warning::summarize(&warnings),
        "3 warnings\n\
         \x20    2  duplicate ids (one kept)\n\
         \x20    1  no service translations\n\
         warning: light.porch: appears more than once, one was kept\n\
         warning: light.hall: appears more than once, one was kept\n\
         warning: the dump: not in the dump, so services only have the names Home Assistant sends with them\n"
    );
    assert_eq!(Warning::summarize(&[]), "0 warnings\n");
}

#[test]
fn a_summary_says_one_and_many_by_the_count() {
    let mut snapshot = Snapshot::new("2026.1.0");
    snapshot
        .entities
        .insert(EntityId::new("light.porch").unwrap(), Entity::default());
    let text = snapshot.summary();
    assert!(text.contains("1 entity in 1 domain\n"), "{text}");
    assert!(text.contains("0 services in 0 domains\n"), "{text}");
    assert!(home().summary().contains("3 entities in 2 domains\n"));
}
