//! The `crabode-codegen` program, run as a program.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crabode_codegen::{RawDump, Snapshot};
use serde_json::{Value, json};

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw")
}

/// An empty directory of its own for one test.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(args: &[&Path]) -> (Output, String) {
    run_command("snapshot", args)
}

fn run_command(command: &str, args: &[&Path]) -> (Output, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_crabode-codegen"))
        .arg(command)
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr.clone()).unwrap();
    (output, stderr)
}

fn snapshot_ok(args: &[&Path]) -> String {
    let (output, stderr) = run(args);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(output.stdout, [] as [u8; 0]);
    stderr
}

fn p(text: &str) -> &Path {
    Path::new(text)
}

/// A copy of the fixture dump taken at a worse moment: one entity has no state, another is unavailable
/// and lists its options in another order.
fn worse_moment(dir: &Path) {
    for entry in fs::read_dir(fixture_dir()).unwrap() {
        let path = entry.unwrap().path();
        fs::copy(&path, dir.join(path.file_name().unwrap())).unwrap();
    }
    let states = fs::read_to_string(dir.join("states.json")).unwrap();
    let mut states: Vec<Value> = serde_json::from_str(&states).unwrap();
    states.retain(|state| state["entity_id"] != "sensor.attic_temperature");
    for state in &mut states {
        if state["entity_id"] == "input_select.house_mode" {
            state["attributes"]["options"] = json!(["Night", "Away", "Home"]);
        }
        if state["entity_id"] == "light.porch" {
            state["state"] = json!("unavailable");
            state["attributes"]["brightness"] = json!(null);
            state["attributes"]
                .as_object_mut()
                .unwrap()
                .remove("effect");
        }
    }
    fs::write(
        dir.join("states.json"),
        serde_json::to_string(&states).unwrap(),
    )
    .unwrap();
}

#[test]
fn the_cli_writes_the_same_snapshot_as_the_library_and_a_summary() {
    let dir = scratch("cli-summary");
    let out = dir.join("snapshot.json");
    let stderr = snapshot_ok(&[p("--raw-dir"), &fixture_dir(), p("--out"), &out]);

    let raw = RawDump::from_dir(fixture_dir()).unwrap();
    let (snapshot, _) = Snapshot::from_raw(&raw).unwrap();
    assert_eq!(fs::read_to_string(&out).unwrap(), snapshot.to_json_string());

    for line in [
        "Home Assistant 2026.1.0\n",
        "45 entities in 29 domains\n",
        "  sensor            11\n",
        "13 services in 9 domains\n",
        "6 warnings\n",
        "warning: 1 entity: disabled in the entity registry, skipped\n",
        "warning: acme_heater.boost.expert.raw_payload: has no selector\n",
        "not merged with a previous snapshot\n",
    ] {
        assert!(stderr.contains(line), "{line:?} is not in:\n{stderr}");
    }
    for needle in ["SENTINEL", "31337", "7777", "1999-12-31", "987654"] {
        assert!(!stderr.contains(needle), "{needle} is in:\n{stderr}");
    }
}

#[test]
fn the_cli_merges_with_the_snapshot_that_is_already_there() {
    let dir = scratch("cli-merge");
    let out = dir.join("snapshot.json");
    let worse = dir.join("raw-at-a-worse-moment");
    fs::create_dir_all(&worse).unwrap();
    worse_moment(&worse);

    snapshot_ok(&[p("--raw-dir"), &fixture_dir(), p("--out"), &out]);
    let first = fs::read(&out).unwrap();

    // The same dump again: the same bytes.
    let stderr = snapshot_ok(&[p("--raw-dir"), &fixture_dir(), p("--out"), &out]);
    assert!(
        stderr.contains("merged with the previous snapshot"),
        "{stderr}"
    );
    assert_eq!(fs::read(&out).unwrap(), first);

    // A dump from a worse moment: still the same bytes, because the file that is there is merged in.
    snapshot_ok(&[p("--raw-dir"), &worse, p("--out"), &out]);
    assert_eq!(fs::read(&out).unwrap(), first);

    // The previous snapshot can also be another file.
    let elsewhere = dir.join("elsewhere.json");
    snapshot_ok(&[
        p("--raw-dir"),
        &worse,
        p("--out"),
        &elsewhere,
        p("--previous"),
        &out,
    ]);
    assert_eq!(fs::read(&elsewhere).unwrap(), first);

    // `--fresh` forgets: only what that moment shows.
    let stderr = snapshot_ok(&[p("--raw-dir"), &worse, p("--out"), &out, p("--fresh")]);
    assert!(
        stderr.contains("not merged with a previous snapshot"),
        "{stderr}"
    );
    let fresh = fs::read_to_string(&out).unwrap();
    assert_ne!(fresh.as_bytes(), first);
    let fresh = Snapshot::from_json_str(&fresh).unwrap();
    let sensor = &fresh.entities["sensor.attic_temperature"];
    assert_eq!(
        (sensor.unit_of_measurement.as_ref(), sensor.state_kind),
        (None, None)
    );
    assert_eq!(
        fresh.entities["input_select.house_mode"].capabilities["options"].as_list(),
        Some(&["Night".to_owned(), "Away".to_owned(), "Home".to_owned()][..])
    );
    assert!(
        !fresh.entities["light.porch"]
            .attributes
            .contains_key("effect")
    );
}

#[test]
fn the_cli_says_what_is_wrong() {
    let dir = scratch("cli-errors");
    let out = dir.join("snapshot.json");

    // No dump.
    let (output, stderr) = run(&[
        p("--raw-dir"),
        &dir.join("no-such-directory"),
        p("--out"),
        &out,
    ]);
    assert!(!output.status.success());
    assert!(stderr.starts_with("error: cannot access "), "{stderr}");
    assert!(!out.exists());

    // A folder for the output that is not there: said before any work, and by its own name.
    let (output, stderr) = run(&[
        p("--raw-dir"),
        &fixture_dir(),
        p("--out"),
        &dir.join("missing").join("snapshot.json"),
    ]);
    assert!(!output.status.success());
    assert!(
        stderr.contains("missing: the folder for --out does not exist"),
        "{stderr}"
    );
    assert!(!stderr.contains(".tmp"), "{stderr}");

    // A previous snapshot that was asked for and is not there, or is not a snapshot.
    let (output, stderr) = run(&[
        p("--raw-dir"),
        &fixture_dir(),
        p("--out"),
        &out,
        p("--previous"),
        &dir.join("missing.json"),
    ]);
    assert!(!output.status.success());
    assert!(
        stderr.contains("cannot use the previous snapshot"),
        "{stderr}"
    );
    assert!(stderr.contains("--fresh"), "{stderr}");
    assert!(!out.exists());

    fs::write(&out, "{\"schema_version\": 99}").unwrap();
    let (output, stderr) = run(&[p("--raw-dir"), &fixture_dir(), p("--out"), &out]);
    assert!(!output.status.success());
    assert!(stderr.contains("schema version 99"), "{stderr}");
    assert_eq!(
        fs::read_to_string(&out).unwrap(),
        "{\"schema_version\": 99}"
    );
    // `--fresh` is the way out.
    snapshot_ok(&[
        p("--raw-dir"),
        &fixture_dir(),
        p("--out"),
        &out,
        p("--fresh"),
    ]);
    assert!(Snapshot::from_json_str(&fs::read_to_string(&out).unwrap()).is_ok());

    // Both at once make no sense.
    let (output, stderr) = run(&[
        p("--raw-dir"),
        &fixture_dir(),
        p("--out"),
        &out,
        p("--fresh"),
        p("--previous"),
        &out,
    ]);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
}

// ---------------------------------------------------------------------------------------------
// generate
// ---------------------------------------------------------------------------------------------

fn fixture_snapshot() -> Snapshot {
    let raw = RawDump::from_dir(fixture_dir()).unwrap();
    Snapshot::from_raw(&raw).unwrap().0
}

/// Writes the fixture snapshot into `dir` and returns its path.
fn snapshot_file(dir: &Path) -> PathBuf {
    let path = dir.join("snapshot.json");
    fs::write(&path, fixture_snapshot().to_json_string()).unwrap();
    path
}

fn generate(args: &[&Path]) -> (Output, String) {
    let (output, stderr) = run_command("generate", args);
    assert_eq!(output.stdout, [] as [u8; 0]);
    (output, stderr)
}

fn generate_ok(args: &[&Path]) -> String {
    let (output, stderr) = generate(args);
    assert!(output.status.success(), "{stderr}");
    stderr
}

/// The names of the files in a directory, sorted.
fn file_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

const GENERATED_FILES: [&str; 7] = [
    "areas.rs",
    "entities.rs",
    "floors.rs",
    "labels.rs",
    "mod.rs",
    "prelude.rs",
    "services.rs",
];

#[test]
fn generate_writes_what_the_library_generates_and_a_summary() {
    let dir = scratch("generate-writes");
    let snapshot = snapshot_file(&dir);
    // The folder does not exist yet: it is created.
    let out = dir.join("generated");
    let stderr = generate_ok(&[p("--snapshot"), &snapshot, p("--out-dir"), &out]);

    let generated = crabode_codegen::generate::generate(
        &fixture_snapshot(),
        &crabode_codegen::generate::Options::default(),
    )
    .unwrap();
    assert_eq!(file_names(&out), GENERATED_FILES);
    for (name, text) in &generated.files {
        assert_eq!(fs::read_to_string(out.join(name)).unwrap(), *text, "{name}");
    }
    // The committed files of the fixture are these files.
    let committed = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/generated");
    for name in GENERATED_FILES {
        assert_eq!(
            fs::read(out.join(name)).unwrap(),
            fs::read(committed.join(name)).unwrap()
        );
    }

    for line in [
        "Home Assistant 2026.1.0\n",
        "45 entities in 29 domains\n",
        "  sensor            11\n",
        "7 areas, 3 floors, 2 labels\n",
        "13 services: 5 enums for fields with fixed choices, 9 methods on handles\n",
        "5 notes\n",
        "     4  names changed to be valid Rust\n",
        "     1  service fields that take any JSON value\n",
        "note: `light.all` is `entities::light::ALL_`: the generator uses `ALL` itself in that module\n",
        "entities.rs\n",
    ] {
        assert!(stderr.contains(line), "{line:?} is not in:\n{stderr}");
    }
    assert_eq!(stderr.matches("\nwrote ").count(), 7, "{stderr}");
    // No temporary file is left behind.
    assert_eq!(file_names(&dir), ["generated", "snapshot.json"]);
}

#[test]
fn generate_leaves_a_file_alone_when_its_content_is_the_same() {
    let dir = scratch("generate-unchanged");
    let snapshot = snapshot_file(&dir);
    let out = dir.join("generated");
    generate_ok(&[p("--snapshot"), &snapshot, p("--out-dir"), &out]);
    let modified = |name: &str| fs::metadata(out.join(name)).unwrap().modified().unwrap();
    let before = GENERATED_FILES.map(modified);

    // Long enough for a rewrite to show in the modification time on every file system.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let stderr = generate_ok(&[p("--snapshot"), &snapshot, p("--out-dir"), &out]);
    assert_eq!(GENERATED_FILES.map(modified), before);
    assert_eq!(stderr.matches("\nunchanged ").count(), 7, "{stderr}");
    assert!(!stderr.contains("\nwrote "), "{stderr}");

    // A new entity changes the two files it is in, and only those.
    let mut changed = fixture_snapshot();
    let porch = changed.entities["light.porch"].clone();
    let id = serde_json::from_value(json!("light.porch_step")).unwrap();
    changed.entities.insert(id, porch);
    fs::write(&snapshot, changed.to_json_string()).unwrap();
    let stderr = generate_ok(&[p("--snapshot"), &snapshot, p("--out-dir"), &out]);
    let after = GENERATED_FILES.map(modified);
    for (index, name) in GENERATED_FILES.iter().enumerate() {
        let rewritten = matches!(*name, "areas.rs" | "entities.rs");
        assert_eq!(after[index] != before[index], rewritten, "{name}\n{stderr}");
    }
    assert!(
        fs::read_to_string(out.join("areas.rs"))
            .unwrap()
            .contains("PORCH_STEP")
    );
}

#[test]
fn generate_check_writes_nothing_and_fails_when_something_would_change() {
    let dir = scratch("generate-check");
    let snapshot = snapshot_file(&dir);
    let out = dir.join("generated");
    let args = [
        p("--snapshot"),
        &snapshot,
        p("--out-dir"),
        &out,
        p("--check"),
    ];

    // Nothing there yet: everything would be written, and still nothing is.
    let (output, stderr) = generate(&args);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert_eq!(stderr.matches("\nwould write ").count(), 7, "{stderr}");
    assert!(stderr.contains("7 of its files would change"), "{stderr}");
    assert!(!out.exists());

    generate_ok(&[p("--snapshot"), &snapshot, p("--out-dir"), &out]);
    let stderr = generate_ok(&args);
    assert!(stderr.contains("is up to date\n"), "{stderr}");
    assert!(!stderr.contains("would "), "{stderr}");

    // The snapshot changes: an entity is gone, and the home has no labels any more.
    let before: Vec<Vec<u8>> = GENERATED_FILES
        .map(|name| fs::read(out.join(name)).unwrap())
        .into();
    let mut changed = fixture_snapshot();
    changed
        .entities
        .retain(|id, _| id.as_str() != "light.porch");
    changed.labels.clear();
    for entity in changed.entities.values_mut() {
        entity.labels.clear();
    }
    fs::write(&snapshot, changed.to_json_string()).unwrap();
    let (output, stderr) = generate(&args);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    for (name, action, why) in [
        ("areas.rs", "would write ", ""),
        ("entities.rs", "would write ", ""),
        ("mod.rs", "would write ", ""),
        ("labels.rs", "would remove ", " (no longer generated)"),
    ] {
        let line = format!("{action}{}{why}\n", out.join(name).display());
        assert!(stderr.contains(&line), "{line:?} is not in:\n{stderr}");
    }
    assert!(
        !stderr.contains(&out.join("floors.rs").display().to_string()),
        "{stderr}"
    );
    assert!(stderr.contains("4 of its files would change"), "{stderr}");
    assert!(stderr.contains("without --check"), "{stderr}");
    let after: Vec<Vec<u8>> = GENERATED_FILES
        .map(|name| fs::read(out.join(name)).unwrap())
        .into();
    assert_eq!(after, before);

    // Without --check the same run does it, and removes the file that is no longer generated.
    let stderr = generate_ok(&[p("--snapshot"), &snapshot, p("--out-dir"), &out]);
    assert!(stderr.contains("removed "), "{stderr}");
    assert_eq!(
        file_names(&out),
        [
            "areas.rs",
            "entities.rs",
            "floors.rs",
            "mod.rs",
            "prelude.rs",
            "services.rs"
        ]
    );
    assert!(
        !fs::read_to_string(out.join("mod.rs"))
            .unwrap()
            .contains("labels")
    );
    generate_ok(&args);
}

const HEADER: &str = "// @generated by crabode-codegen. Do not edit by hand; regenerate with `crabode-codegen generate`.\n";

#[test]
fn generate_removes_generated_files_it_no_longer_produces() {
    let dir = scratch("generate-stale");
    let snapshot = snapshot_file(&dir);
    let out = dir.join("generated");
    fs::create_dir(&out).unwrap();
    // From an earlier version of the generator, say. The header decides, not the name: a `.rs` file
    // that starts with it is the generator's, also one it never had a name for.
    fs::write(
        out.join("scenes.rs"),
        format!("{HEADER}\npub const X: u8 = 1;\n"),
    )
    .unwrap();
    fs::write(out.join("custom.rs"), format!("{HEADER}// kept by hand\n")).unwrap();

    let args = [
        p("--snapshot"),
        snapshot.as_path(),
        p("--out-dir"),
        out.as_path(),
    ];
    let (output, stderr) = generate(&[&args[..], &[p("--check")]].concat());
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert_eq!(stderr.matches("\nwould remove ").count(), 2, "{stderr}");
    assert_eq!(file_names(&out), ["custom.rs", "scenes.rs"]);

    let stderr = generate_ok(&args);
    assert_eq!(file_names(&out), GENERATED_FILES);
    assert_eq!(
        stderr.matches("(no longer generated)\n").count(),
        2,
        "{stderr}"
    );
}

#[test]
fn generate_cleans_up_after_a_run_that_was_killed() {
    let dir = scratch("generate-temporary");
    let snapshot = snapshot_file(&dir);
    let out = dir.join("generated");
    let args = [
        p("--snapshot"),
        snapshot.as_path(),
        p("--out-dir"),
        out.as_path(),
    ];
    generate_ok(&args);
    // Killed between creating the temporary file and writing to it, and once while writing.
    fs::write(out.join(".entities.rs.1234.tmp"), "").unwrap();
    fs::write(out.join(".mod.rs.99999.tmp"), "// @generated by ha-cod").unwrap();
    let before = fs::metadata(out.join("entities.rs"))
        .unwrap()
        .modified()
        .unwrap();

    // The folder is not what a run leaves, so --check fails and says why.
    let (output, stderr) = generate(&[&args[..], &[p("--check")]].concat());
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert_eq!(
        stderr
            .matches("(left behind by a run that did not finish)\n")
            .count(),
        2,
        "{stderr}"
    );

    let stderr = generate_ok(&args);
    assert_eq!(file_names(&out), GENERATED_FILES);
    assert_eq!(stderr.matches("\nremoved ").count(), 2, "{stderr}");
    assert!(!stderr.contains("\nwrote "), "{stderr}");
    assert_eq!(
        fs::metadata(out.join("entities.rs"))
            .unwrap()
            .modified()
            .unwrap(),
        before
    );

    // Only the generator's own temporary files: one for something that is no `.rs` file is not.
    fs::write(out.join(".notes.txt.1234.tmp"), "").unwrap();
    let (output, stderr) = generate(&args);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("did not write (.notes.txt.1234.tmp)"),
        "{stderr}"
    );
}

#[test]
fn generate_takes_a_file_with_windows_line_ends_as_unchanged() {
    let dir = scratch("generate-crlf");
    let snapshot = snapshot_file(&dir);
    let out = dir.join("generated");
    let args = [
        p("--snapshot"),
        snapshot.as_path(),
        p("--out-dir"),
        out.as_path(),
    ];
    generate_ok(&args);
    // What git does to text files on a Windows machine with `core.autocrlf`.
    for name in GENERATED_FILES {
        let text = fs::read_to_string(out.join(name)).unwrap();
        fs::write(out.join(name), text.replace('\n', "\r\n")).unwrap();
    }
    let read = || GENERATED_FILES.map(|name| fs::read(out.join(name)).unwrap());
    let modified =
        || GENERATED_FILES.map(|name| fs::metadata(out.join(name)).unwrap().modified().unwrap());
    let (before, before_modified) = (read(), modified());
    assert!(before[0].windows(2).any(|pair| pair == b"\r\n"));

    let stderr = generate_ok(&[&args[..], &[p("--check")]].concat());
    assert!(stderr.contains("is up to date\n"), "{stderr}");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let stderr = generate_ok(&args);
    assert_eq!(stderr.matches("\nunchanged ").count(), 7, "{stderr}");
    assert!(read() == before, "a file was rewritten");
    assert_eq!(modified(), before_modified);

    // A real difference is still one, whatever the line ends: a lone `\r`, or a changed character.
    let entities = out.join("entities.rs");
    let text = fs::read_to_string(&entities).unwrap();
    for different in [
        text.replacen("\r\n", "\r", 1),
        text.replacen("PORCH", "PORCh", 1),
    ] {
        fs::write(&entities, different).unwrap();
        let (output, stderr) = generate(&[&args[..], &[p("--check")]].concat());
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains("1 of its files would change"), "{stderr}");
    }
    generate_ok(&args);
    assert!(!fs::read_to_string(&entities).unwrap().contains('\r'));
}

/// Where upper and lower case are the same letter to the file system (Windows, macOS), `Entities.rs`
/// is the file that `entities.rs` is written to: removing it afterwards as "no longer generated"
/// would remove the new file. Where they are two files, the old one is simply removed. Either way
/// the folder ends up with `entities.rs`, spelled like that, with the new content.
#[test]
fn generate_replaces_a_file_whose_name_differs_only_in_case() {
    let dir = scratch("generate-case");
    let snapshot = snapshot_file(&dir);
    let out = dir.join("generated");
    fs::create_dir(&out).unwrap();
    fs::write(out.join("Entities.rs"), format!("{HEADER}// old\n")).unwrap();
    fs::write(out.join("MOD.RS"), HEADER).unwrap();
    let args = [
        p("--snapshot"),
        snapshot.as_path(),
        p("--out-dir"),
        out.as_path(),
    ];

    let (output, stderr) = generate(&[&args[..], &[p("--check")]].concat());
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("Entities.rs (the file is spelled entities.rs)\n"),
        "{stderr}"
    );
    assert!(stderr.contains("9 of its files would change"), "{stderr}");

    let stderr = generate_ok(&args);
    assert!(
        stderr.contains("MOD.RS (the file is spelled mod.rs)\n"),
        "{stderr}"
    );
    assert_eq!(file_names(&out), GENERATED_FILES);
    let generated = crabode_codegen::generate::generate(
        &fixture_snapshot(),
        &crabode_codegen::generate::Options::default(),
    )
    .unwrap();
    for (name, text) in &generated.files {
        assert_eq!(fs::read_to_string(out.join(name)).unwrap(), *text, "{name}");
    }
    generate_ok(&[&args[..], &[p("--check")]].concat());
}

#[test]
fn generate_refuses_a_folder_with_files_of_someone_else() {
    let dir = scratch("generate-foreign");
    let snapshot = snapshot_file(&dir);
    let out = dir.join("src");
    fs::create_dir(&out).unwrap();
    fs::write(out.join("main.rs"), "fn main() {}\n").unwrap();
    // A generated file next to it must stay as it is too.
    let old = "// @generated by crabode-codegen. Do not edit by hand; regenerate with `crabode-codegen generate`.\n// old\n";
    fs::write(out.join("entities.rs"), old).unwrap();

    for check in [false, true] {
        let mut args = vec![
            p("--snapshot"),
            snapshot.as_path(),
            p("--out-dir"),
            out.as_path(),
        ];
        if check {
            args.push(p("--check"));
        }
        let (output, stderr) = generate(&args);
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        for part in [
            "holds 1 entry that crabode-codegen did not write (main.rs)",
            "Nothing was changed",
            "a folder of its own",
            "// @generated by crabode-codegen",
            "--out-dir",
        ] {
            assert!(stderr.contains(part), "{part:?} is not in:\n{stderr}");
        }
        assert_eq!(file_names(&out), ["entities.rs", "main.rs"]);
        assert_eq!(
            fs::read_to_string(out.join("main.rs")).unwrap(),
            "fn main() {}\n"
        );
        assert_eq!(fs::read_to_string(out.join("entities.rs")).unwrap(), old);
    }

    // A folder inside it is not the generator's either, and a file that only mentions the marker
    // further down is not a generated file.
    fs::remove_file(out.join("main.rs")).unwrap();
    fs::create_dir(out.join("nested")).unwrap();
    fs::write(out.join("notes.txt"), format!("see below\n{old}")).unwrap();
    let (output, stderr) = generate(&[p("--snapshot"), &snapshot, p("--out-dir"), &out]);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("holds 2 entries that crabode-codegen did not write (nested, notes.txt)"),
        "{stderr}"
    );
    assert_eq!(file_names(&out), ["entities.rs", "nested", "notes.txt"]);

    // The header alone does not make a file the generator's: it must be a `.rs` file. What a merge
    // or an editor leaves next to one is someone else's, and stays.
    fs::remove_dir(out.join("nested")).unwrap();
    fs::remove_file(out.join("notes.txt")).unwrap();
    for name in ["entities.rs.orig", "entities.rs~", "areas.rs.rej"] {
        fs::write(out.join(name), old).unwrap();
    }
    let (output, stderr) = generate(&[p("--snapshot"), &snapshot, p("--out-dir"), &out]);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("did not write (areas.rs.rej, entities.rs.orig, entities.rs~)"),
        "{stderr}"
    );
    assert!(stderr.contains("`.rs` files that start with"), "{stderr}");
    for name in [
        "entities.rs",
        "entities.rs.orig",
        "entities.rs~",
        "areas.rs.rej",
    ] {
        assert_eq!(fs::read_to_string(out.join(name)).unwrap(), old, "{name}");
    }
    // Nor is a `.rs` file without the header, of course.
    for name in ["entities.rs.orig", "entities.rs~", "areas.rs.rej"] {
        fs::remove_file(out.join(name)).unwrap();
    }
    fs::write(out.join("custom.rs"), "// mine\n").unwrap();
    let (output, stderr) = generate(&[p("--snapshot"), &snapshot, p("--out-dir"), &out]);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("did not write (custom.rs)"), "{stderr}");
    assert_eq!(
        fs::read_to_string(out.join("custom.rs")).unwrap(),
        "// mine\n"
    );

    // An empty folder is fine.
    fs::remove_file(out.join("custom.rs")).unwrap();
    fs::remove_file(out.join("entities.rs")).unwrap();
    generate_ok(&[p("--snapshot"), &snapshot, p("--out-dir"), &out]);
    assert_eq!(file_names(&out), GENERATED_FILES);
}

#[test]
fn generate_says_what_is_wrong() {
    let dir = scratch("generate-errors");
    let snapshot = snapshot_file(&dir);
    let out = dir.join("generated");

    // No snapshot, or a file that is not one.
    let (output, stderr) = generate(&[
        p("--snapshot"),
        &dir.join("missing.json"),
        p("--out-dir"),
        &out,
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr.starts_with("error: cannot access "), "{stderr}");
    let not_one = dir.join("not-a-snapshot.json");
    fs::write(&not_one, "{\"schema_version\": 99}").unwrap();
    let (output, stderr) = generate(&[p("--snapshot"), &not_one, p("--out-dir"), &out]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr.contains("schema version 99"), "{stderr}");

    // A path for the runtime crate that would not mean the same in every module.
    let (output, stderr) = generate(&[
        p("--snapshot"),
        &snapshot,
        p("--out-dir"),
        &out,
        p("--runtime-crate"),
        p("super::ha"),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr.contains("`super::ha` cannot be used as the path of the runtime crate"),
        "{stderr}"
    );

    // Also when the parser of paths would let it through: an error of the user, not of the generator.
    let (output, stderr) = generate(&[
        p("--snapshot"),
        &snapshot,
        p("--out-dir"),
        &out,
        p("--runtime-crate"),
        p("crate::Self"),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr.contains("`crate::Self` cannot be used as the path of the runtime crate"),
        "{stderr}"
    );
    assert!(!stderr.contains("bug"), "{stderr}");

    // The folder above the output folder is not made up.
    let deep = dir.join("missing").join("generated");
    let (output, stderr) = generate(&[p("--snapshot"), &snapshot, p("--out-dir"), &deep]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr.contains("missing: the folder for --out-dir does not exist"),
        "{stderr}"
    );
    assert!(!out.exists() && !dir.join("missing").exists());

    // And the other path works.
    generate_ok(&[
        p("--snapshot"),
        &snapshot,
        p("--out-dir"),
        &out,
        p("--runtime-crate"),
        p("crate::ha"),
    ]);
    assert!(
        fs::read_to_string(out.join("floors.rs"))
            .unwrap()
            .contains("use crate::ha::FloorId;")
    );
}
