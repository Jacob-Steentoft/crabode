//! The `ha-codegen` program, run as a program.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ha_codegen::{RawDump, Snapshot};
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
    let output = Command::new(env!("CARGO_BIN_EXE_ha-codegen"))
        .arg("snapshot")
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr.clone()).unwrap();
    (output, stderr)
}

fn snapshot_ok(args: &[&Path]) -> String {
    let (output, stderr) = run(args);
    assert!(output.status.success(), "{stderr}");
    assert!(output.stdout.is_empty());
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
        "43 entities in 29 domains\n",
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
