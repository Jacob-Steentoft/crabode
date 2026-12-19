//! The code of `docs/getting-started.md`, compiled and run against the generator's fixture home,
//! and a check that the document shows exactly this code.

#![allow(
    dead_code,
    clippy::expect_used,
    clippy::print_stderr,
    clippy::unwrap_used,
    clippy::panic
)]

#[path = "../../crabode-codegen/tests/fixtures/generated/mod.rs"]
mod generated;

use crabode::prelude::*;
use generated::entities::{binary_sensor, light};
use generated::prelude::*;

const PORCH: Light = light::PORCH;
const MOTION: BinarySensor = binary_sensor::PORCH_MOTION;

async fn porch_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(MOTION.on()).await;
        ha.call(&PORCH.turn_on().brightness_pct(80)).await?;
        ha.wait_until(MOTION.off())
            .for_at_least(Duration::from_secs(120))
            .await;
        ha.call(&PORCH.turn_off()).await?;
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    if let Err(error) = run().await {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), BoxError> {
    let live = std::env::var("LIVE_AUTOMATIONS").unwrap_or_default();
    Runtime::builder()
        .connect_from_env()?
        .automation("porch_light", porch_light)
        .dry_run_except(live.split(',').filter(|name| !name.is_empty()))
        .build()?
        .run()
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crabode::testkit::{Scenario, off, on};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_porch_light_follows_motion() {
        let run = Scenario::new()
            .state(MOTION, off())
            .state(PORCH, off())
            .automation("porch_light", porch_light)
            .start()
            .await;

        run.set(MOTION, on()).await;
        run.expect_call(&PORCH.turn_on().brightness_pct(80));

        run.set(MOTION, off()).await;
        run.expect_nothing_for(Duration::from_secs(119)).await;
        run.advance(Duration::from_secs(2)).await;
        run.expect_call(&PORCH.turn_off());

        run.finish().await;
    }
}

const NOTE: &str = "<!-- The code of this block is `crates/crabode/tests/getting_started.rs`, compiled and run there. -->";

/// This file without its `#[path]` line, the one difference the document has: it has the
/// generated code next to it.
fn this_file() -> Vec<&'static str> {
    include_str!("getting_started.rs")
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.starts_with("#[path = "))
        .collect()
}

/// The `rust` blocks of the document, each with the line above it.
fn blocks_of(document: &str) -> Vec<(String, Vec<String>)> {
    let mut blocks = Vec::new();
    let mut previous = "";
    let mut open: Option<(String, Vec<String>)> = None;
    for line in document.lines() {
        match (&mut open, line) {
            (None, "```rust") => open = Some((previous.to_owned(), Vec::new())),
            (Some(_), "```") => blocks.extend(open.take()),
            (Some((_, lines)), _) => lines.push(line.trim_end().to_owned()),
            (None, _) => {}
        }
        previous = line;
    }
    blocks
}

/// The code of this file that the document shows: from `mod generated;` to the end of the
/// tests, without the `#[path]` line.
fn tested_code() -> Vec<String> {
    let file = this_file();
    let start = file
        .iter()
        .position(|line| *line == "mod generated;")
        .expect("the generated module");
    let tests = file
        .iter()
        .position(|line| *line == "#[cfg(test)]")
        .expect("the tests");
    let end = tests
        + file[tests..]
            .iter()
            .position(|line| *line == "}")
            .expect("the end of the tests");
    file[start..=end]
        .iter()
        .map(|line| (*line).to_owned())
        .collect()
}

/// What the document shows: its `rust` blocks, one after the other with a blank line between.
fn shown(blocks: &[(String, Vec<String>)]) -> Vec<String> {
    let mut lines = Vec::new();
    for (_, block) in blocks {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.extend(block.iter().cloned());
    }
    lines
}

/// The `rust` blocks of the document are this file's code from `mod generated;` to the end of
/// the tests, line for line (the file has one more line, the `#[path]` that points at the
/// generated code next to it). So what the document shows is what compiled above, with
/// nothing left out in between or at either end. Each block says so in a comment above it.
#[test]
fn the_document_shows_the_code_that_is_tested() {
    let blocks = blocks_of(include_str!("../../../docs/getting-started.md"));
    assert_eq!(blocks.len(), 2);
    for (note, _) in &blocks {
        assert_eq!(
            note, NOTE,
            "a block of Rust in the document says that this file tests it"
        );
    }
    assert_eq!(
        shown(&blocks),
        tested_code(),
        "the document and this file differ"
    );
}

/// The comparison above notices a document that leaves out a line, adds one or changes one.
#[test]
fn a_changed_document_is_not_the_tested_code() {
    let code = tested_code();
    let blocks = blocks_of(include_str!("../../../docs/getting-started.md"));
    let lines = shown(&blocks);
    assert_eq!(lines, code);

    for index in (0..lines.len()).filter(|index| !lines[*index].is_empty()) {
        let mut without = lines.clone();
        without.remove(index);
        assert_ne!(without, code, "dropping {:?} goes unnoticed", lines[index]);

        let mut changed = lines.clone();
        changed[index].push_str(" // changed");
        assert_ne!(changed, code, "changing {:?} goes unnoticed", lines[index]);
    }
    let mut extra = lines.clone();
    extra.insert(3, "use std::fmt::Debug;".to_owned());
    assert_ne!(extra, code);
}

/// The dependencies of step 1 are the ones this crate's tests are built with: `tokio` with
/// `macros` and `rt-multi-thread` (`#[tokio::main]`), `tracing-subscriber`, and `crabode`
/// with `testing` for the tests, whose test kit supplies `test-util` (`start_paused`) by itself.
#[test]
fn the_dependencies_of_the_document_are_the_ones_used_here() {
    let document = include_str!("../../../docs/getting-started.md");
    let block: Vec<&str> = document
        .split("```toml\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .unwrap()
        .lines()
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(
        block,
        [
            "[dependencies]".to_owned(),
            "crabode = \"0.1\"".to_owned(),
            "tokio = { version = \"1\", features = [\"macros\", \"rt-multi-thread\"] }".to_owned(),
            "tracing-subscriber = \"0.3\"".to_owned(),
            "[dev-dependencies]".to_owned(),
            "crabode = { version = \"0.1\", features = [\"testing\"] }".to_owned(),
        ]
    );
}

/// Each `rust` block of the repository's `README.md` is a run of this file's tested code, line for
/// line, with the indentation left out: the README shows the automation and its test without the
/// module around them.
#[test]
fn the_readme_shows_code_that_is_tested() {
    let code: Vec<String> = tested_code()
        .iter()
        .map(|line| line.trim().to_owned())
        .collect();
    let blocks = blocks_of(include_str!("../../../README.md"));
    assert_eq!(blocks.len(), 2, "the README's blocks of Rust");
    for (_, block) in &blocks {
        let shown: Vec<String> = block.iter().map(|line| line.trim().to_owned()).collect();
        assert!(
            code.windows(shown.len()).any(|run| run == shown.as_slice()),
            "the README shows code that is not tested here:\n{}",
            block.join("\n")
        );
    }
}
