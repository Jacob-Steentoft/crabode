//! The checks that tie the first chapter and the repository's `README.md` to tested code: the
//! README's Rust is a run of the tutorial's program, and the `[dependencies]` that the
//! installation page gives are the ones that program is built with.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn book() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        .replace("\r\n", "\n")
}

fn root(relative: &str) -> String {
    read(&book().join("..").join(relative))
}

fn program() -> String {
    read(&book().join("listings/examples/porch_light.rs"))
}

/// The lines of a block of code of a page, without the indentation and the blank lines.
fn trimmed(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The code blocks of a document that start with the fence `fence`, one `Vec` of lines each.
fn blocks_of(document: &str, fence: &str) -> Vec<Vec<String>> {
    let mut blocks = Vec::new();
    let mut open: Option<Vec<String>> = None;
    for line in document.lines() {
        match (&mut open, line) {
            (None, line) if line == fence => open = Some(Vec::new()),
            (Some(_), "```") => blocks.extend(open.take()),
            (Some(lines), _) => lines.push(line.to_owned()),
            (None, _) => {}
        }
    }
    blocks
}

/// Whether `block` is a run of consecutive lines of `code`, ignoring indentation and blank
/// lines.
fn is_a_run_of(block: &[String], code: &[String]) -> bool {
    let shown = trimmed(&block.join("\n"));
    !shown.is_empty() && code.windows(shown.len()).any(|run| run == shown.as_slice())
}

/// Each `rust` block of the repository's `README.md` is a run of the lines of the tutorial's
/// program, the one that `book/listings/examples/porch_light.rs` compiles and tests: the
/// README shows the automation and its test without the module around the test.
#[test]
fn the_readme_shows_code_that_is_tested() {
    let code = trimmed(&program());
    let blocks = blocks_of(&root("README.md"), "```rust");
    assert_eq!(blocks.len(), 2, "the README's blocks of Rust");
    for block in &blocks {
        assert!(
            is_a_run_of(block, &code),
            "the README shows code that is not tested in examples/porch_light.rs:\n{}",
            block.join("\n")
        );
    }
}

/// The comparison notices a README that leaves out a line, adds one or changes one.
#[test]
fn a_changed_readme_is_not_the_tested_code() {
    let code = trimmed(&program());
    for block in blocks_of(&root("README.md"), "```rust") {
        assert!(is_a_run_of(&block, &code));
        for index in (0..block.len()).filter(|index| !block[*index].trim().is_empty()) {
            let mut changed = block.clone();
            changed[index].push_str(" // changed");
            assert!(!is_a_run_of(&changed, &code), "changing {:?}", block[index]);

            let mut skipped = block.clone();
            skipped.remove(index);
            if index > 0
                && index + 1 < block.len()
                && block[index].chars().any(char::is_alphanumeric)
            {
                assert!(!is_a_run_of(&skipped, &code), "dropping {:?}", block[index]);
            }
        }
        let mut added = block.clone();
        added.insert(1, "use std::fmt::Debug;".to_owned());
        assert!(!is_a_run_of(&added, &code));
    }
}

/// A dependency as a manifest or the page writes it: its name, its version requirement and its
/// features.
#[derive(Debug, PartialEq, Eq)]
struct Dependency {
    name: String,
    version: Option<String>,
    features: BTreeSet<String>,
}

/// The value of `key = "…"` inside `text`, or the whole of a bare `"…"`.
fn quoted_after(text: &str, key: &str) -> Option<String> {
    let rest = text.split_once(key)?.1.trim_start().strip_prefix('=')?;
    let rest = rest.trim_start().strip_prefix('"')?;
    Some(rest.split('"').next()?.to_owned())
}

fn dependency(line: &str) -> Option<Dependency> {
    let (name, value) = line.split_once('=')?;
    let value = value.trim();
    let version = if let Some(bare) = value.strip_prefix('"') {
        Some(bare.split('"').next()?.to_owned())
    } else {
        quoted_after(value, "version")
    };
    let features = value
        .split_once("features")
        .and_then(|(_, rest)| rest.split_once('[')?.1.split_once(']'))
        .map(|(list, _)| {
            list.split(',')
                .map(|feature| feature.trim().trim_matches('"').to_owned())
                .filter(|feature| !feature.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Some(Dependency {
        name: name.trim().to_owned(),
        version,
        features,
    })
}

/// The dependencies in the tables named `section` of a manifest or of the page's block.
fn dependencies(manifest: &str, section: &str) -> Vec<Dependency> {
    let mut found = Vec::new();
    let mut inside = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == format!("[{section}]");
        } else if inside && let Some(dependency) = dependency(line) {
            found.push(dependency);
        }
    }
    found
}

/// Whether the requirement `shown` (`"0.1"`) allows the requirement or version `used`
/// (`"0.1.3"`) that the listings are built with.
fn allows(shown: &str, used: &str) -> bool {
    used == shown || used.starts_with(&format!("{shown}."))
}

/// What is wrong with the `[dependencies]` and `[dev-dependencies]` that `block` shows, set against
/// what the listings' `manifest` builds the program with (`version` is the workspace's).
fn dependency_problems(block: &str, manifest: &str, version: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let used = |name: &str| -> Vec<Dependency> {
        ["dependencies", "dev-dependencies"]
            .into_iter()
            .flat_map(|section| dependencies(manifest, section))
            .filter(|dependency| dependency.name == name)
            .collect()
    };
    for (section, names) in [
        (
            "dependencies",
            ["crabode", "tokio", "tracing", "tracing-subscriber"].as_slice(),
        ),
        ("dev-dependencies", ["crabode"].as_slice()),
    ] {
        let shown = dependencies(block, section);
        let shown_names: Vec<&str> = shown.iter().map(|d| d.name.as_str()).collect();
        if shown_names != *names {
            problems.push(format!(
                "[{section}] shows {shown_names:?}, the program uses {names:?}"
            ));
        }
        for dependency in shown {
            let used = used(&dependency.name);
            if used.is_empty() {
                problems.push(format!("the listings do not use {}", dependency.name));
                continue;
            }
            let features: BTreeSet<_> = used.iter().flat_map(|d| d.features.clone()).collect();
            let needed: &[&str] = match (section, dependency.name.as_str()) {
                ("dependencies", "tokio") => &["macros", "rt-multi-thread"],
                ("dev-dependencies", "crabode") => &["testing"],
                _ => &[],
            };
            for feature in needed {
                if !dependency.features.contains(*feature) {
                    problems.push(format!("{} lacks the feature {feature}", dependency.name));
                }
            }
            for feature in &dependency.features {
                if !features.contains(feature) {
                    problems.push(format!(
                        "{} shows the feature {feature}, which the listings do not use",
                        dependency.name
                    ));
                }
            }
            let Some(shown_version) = &dependency.version else {
                problems.push(format!("{} has no version", dependency.name));
                continue;
            };
            let versions: Vec<&str> = if dependency.name == "crabode" {
                vec![version]
            } else {
                used.iter().filter_map(|d| d.version.as_deref()).collect()
            };
            if !versions.iter().any(|used| allows(shown_version, used)) {
                problems.push(format!(
                    "{} {shown_version} does not match the listings' {versions:?}",
                    dependency.name
                ));
            }
        }
    }
    problems
}

fn installation_block() -> String {
    let page = read(&book().join("src/getting-started/installation.md"));
    let blocks = blocks_of(&page, "```toml");
    let block = blocks
        .iter()
        .find(|block| block.iter().any(|line| line.trim() == "[dependencies]"))
        .expect("the installation page shows the dependencies in a toml block");
    block.join("\n")
}

fn workspace_version() -> String {
    quoted_after(
        root("Cargo.toml")
            .split_once("[workspace.package]")
            .unwrap()
            .1,
        "version",
    )
    .unwrap()
}

/// The dependencies of the installation page are the ones the tutorial's program is built with:
/// `crabode` (and `testing` for the tests), `tokio` with `macros` and `rt-multi-thread` for
/// `#[tokio::main]`, `tracing` for the lines of `hello_house` and `tracing-subscriber` for the log.
#[test]
fn the_dependencies_of_the_installation_page_are_the_ones_used_here() {
    let manifest = read(&book().join("listings/Cargo.toml"));
    assert_eq!(
        dependency_problems(&installation_block(), &manifest, &workspace_version()),
        Vec::<String>::new()
    );
    let program = program();
    for used in [
        "tokio::main",
        "tracing_subscriber::fmt::init",
        "crabode::testkit",
    ] {
        assert!(program.contains(used), "the program does not use {used}");
    }
    let hello = read(&book().join("listings/examples/hello_house.rs"));
    assert!(hello.contains("tracing::info!"));
}

/// The page leaves `test-util` (the paused clock of `start_paused`) to the test kit, whose own
/// dependency on `tokio` turns it on.
#[test]
fn the_test_kit_turns_on_the_paused_clock_of_tokio() {
    let manifest = root("crates/crabode-testkit/Cargo.toml");
    let own = manifest.split("[dev-dependencies]").next().unwrap();
    let tokio = dependencies(own, "dependencies")
        .into_iter()
        .find(|dependency| dependency.name == "tokio")
        .expect("the test kit depends on tokio");
    assert!(tokio.features.contains("test-util"));
    assert!(tokio.features.contains("macros"));
}

/// The comparison of the dependencies notices a block that names another crate, another feature
/// or another version.
#[test]
fn a_changed_dependency_block_is_noticed() {
    let manifest = read(&book().join("listings/Cargo.toml"));
    let block = installation_block();
    let version = workspace_version();
    for (from, to) in [
        ("\"macros\", ", "\"macros\", \"fs\", "),
        (
            "tracing-subscriber = \"0.3\"",
            "tracing-subscriber = \"0.4\"",
        ),
        ("crabode = \"0.1\"", "crabode = \"0.2\""),
        ("features = [\"testing\"]", "features = [\"rustls\"]"),
        ("tracing-subscriber = \"0.3\"\n", ""),
        ("tokio = ", "tokyo = "),
        ("\"macros\", \"rt-multi-thread\"", "\"macros\""),
        ("\"macros\", \"rt-multi-thread\"", "\"rt-multi-thread\""),
        ("features = [\"testing\"]", "features = []"),
    ] {
        assert!(block.contains(from), "the block has {from:?}");
        let changed = block.replacen(from, to, 1);
        assert!(
            !dependency_problems(&changed, &manifest, &version).is_empty(),
            "{from:?} to {to:?} goes unnoticed"
        );
    }
}
