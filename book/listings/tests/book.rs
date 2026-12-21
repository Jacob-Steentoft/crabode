//! The book's own checks: its Rust is the tested code of this crate, its includes and links lead
//! somewhere, `SUMMARY.md` lists every page, and the house is a snapshot as `crabode-codegen`
//! writes it.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// The languages a code block may have besides `rust`: output, commands and files that are not
/// Rust.
const OTHER_LANGUAGES: &[&str] = &["text", "console", "toml", "sh", "yaml", "json"];

/// The folders of `book/` that a `rust` block may include from.
const LISTINGS: &[&str] = &[
    "listings/src/",
    "listings/examples/",
    "listings/tests/",
    "listings/compile_fail/",
];

/// The pages of `book/src`, by their path relative to it, with `/` between the parts.
#[derive(Clone)]
struct Book {
    pages: BTreeMap<String, String>,
}

impl Book {
    fn read() -> Self {
        let mut pages = BTreeMap::new();
        let mut folders = vec![src()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|extension| extension == "md") {
                    let name = path
                        .strip_prefix(src())
                        .unwrap()
                        .components()
                        .map(|part| part.as_os_str().to_str().unwrap())
                        .collect::<Vec<_>>()
                        .join("/");
                    pages.insert(name, read(&path));
                }
            }
        }
        Self { pages }
    }

    fn page(&mut self, name: &str) -> &mut String {
        self.pages.get_mut(name).expect("a page of the book")
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

fn book() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn src() -> PathBuf {
    book().join("src")
}

/// `path`, relative to the folder of the file `from`, as a path relative to the same root;
/// `None` when it leads out of it.
fn resolve(from: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// A line of a page, numbered from 1, with the info string of the fenced code block it is in
/// and whether it is one of that block's fences.
struct Line<'a> {
    number: usize,
    text: &'a str,
    block: Option<&'a str>,
    fence: Fence,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fence {
    No,
    Opens,
    Closes,
}

/// A code fence, as Markdown has it: at most three spaces, then three or more backticks or
/// tildes; the character, the length of the run and the info string. The info string of a
/// backtick fence has no backtick.
fn fence_of(text: &str) -> Option<(char, usize, &str)> {
    let indent = text.len() - text.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &text[indent..];
    let character = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let length = rest.len() - rest.trim_start_matches(character).len();
    let info = rest[length..].trim();
    (length >= 3 && !(character == '`' && info.contains('`'))).then_some((character, length, info))
}

/// The lines of a page.
fn lines(page: &str) -> Vec<Line<'_>> {
    let mut lines = Vec::new();
    let mut open: Option<(char, usize, &str)> = None;
    for (index, text) in page.lines().enumerate() {
        let fence = fence_of(text);
        let (block, kind) = match (open, fence) {
            (Some((character, length, info)), Some((closing, run, rest)))
                if closing == character && run >= length && rest.is_empty() =>
            {
                open = None;
                (Some(info), Fence::Closes)
            }
            (Some((_, _, info)), _) => (Some(info), Fence::No),
            (None, Some(fence)) => {
                open = Some(fence);
                (Some(fence.2), Fence::Opens)
            }
            (None, None) => (None, Fence::No),
        };
        lines.push(Line {
            number: index + 1,
            text,
            block,
            fence: kind,
        });
    }
    lines
}

/// The words of an info string: its language first, then its attributes.
fn words(info: &str) -> Vec<&str> {
    info.split([',', ' ', '\t'])
        .filter(|word| !word.is_empty())
        .collect()
}

/// An mdBook link such as `{{#include file.rs:anchor}}`, found as mdBook finds them
/// (`\{\{\s*#(\w+)\s+([^}]+)\}\}`, with `\{{#...}}` an escaped one that is left alone).
struct Directive {
    start: usize,
    end: usize,
    kind: String,
    argument: String,
}

fn directives(text: &str) -> Vec<Directive> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(offset) = text[at..].find("{{") {
        let start = at + offset;
        if text[..start].ends_with('\\') && text[start + 2..].starts_with('#') {
            let line_end = text[start..]
                .find('\n')
                .map_or(text.len(), |end| start + end);
            at = text[start..line_end]
                .rfind("}}")
                .map_or(start + 2, |end| start + end + 2);
            continue;
        }
        at = start + 2;
        let rest = &text[at..];
        let after_space = rest.trim_start();
        let Some(named) = after_space.strip_prefix('#') else {
            continue;
        };
        let kind_length = named
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(named.len());
        let (kind, after_kind) = named.split_at(kind_length);
        let argument_start = after_kind.trim_start();
        if kind.is_empty() || argument_start.len() == after_kind.len() {
            continue;
        }
        let argument_length = argument_start.find('}').unwrap_or(argument_start.len());
        let argument = &argument_start[..argument_length];
        if argument.is_empty() || !argument_start[argument_length..].starts_with("}}") {
            continue;
        }
        let end = text.len() - argument_start.len() + argument_length + 2;
        found.push(Directive {
            start,
            end,
            kind: kind.to_owned(),
            argument: argument.trim().to_owned(),
        });
        at = end;
    }
    found
}

/// The number of the line that the byte `offset` of `page` is on.
fn line_number(page: &str, offset: usize) -> usize {
    page[..offset].matches('\n').count() + 1
}

/// Code blocks of a language the book does not allow, indented code blocks, and `rust` blocks
/// with anything but one include of a listing per line: `rustdoc_include` of a file under
/// [`LISTINGS`], or `include` in a `rust,compile_fail` block.
fn rust_blocks(book: &Book) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, page) in &book.pages {
        let lines = lines(page);
        let mut in_list = false;
        let mut after_blank = true;
        for line in &lines {
            let at = format!("{name}:{}", line.number);
            match line.block {
                None => {
                    let indent = line.text.len() - line.text.trim_start().len();
                    let content = line.text.trim_start();
                    if content.is_empty() {
                        after_blank = true;
                        continue;
                    }
                    if indent <= 3 && is_list_item(content) {
                        in_list = true;
                    } else if indent == 0 {
                        in_list = false;
                    }
                    if after_blank && !in_list && (indent >= 4 || line.text.starts_with('\t')) {
                        problems.push(format!(
                            "{at}: an indented code block; write a fenced one (a `rust` block is an include)"
                        ));
                    }
                    after_blank = false;
                }
                Some(info) => {
                    after_blank = false;
                    let words = words(info);
                    let language = words.first().copied().unwrap_or_default();
                    if language == "rust" {
                        if line.fence == Fence::No && !line.text.trim().is_empty() {
                            problems.extend(
                                rust_line(name, line.text, words.contains(&"compile_fail"))
                                    .map(|problem| format!("{at}: {problem}")),
                            );
                        }
                    } else if line.fence == Fence::Opens && !OTHER_LANGUAGES.contains(&language) {
                        problems.push(format!(
                            "{at}: a code block of language {language:?}; Rust is `rust` (an include), \
                             anything else one of {OTHER_LANGUAGES:?}"
                        ));
                    }
                }
            }
        }
    }
    problems
}

fn is_list_item(content: &str) -> bool {
    let bullet = ["- ", "* ", "+ "]
        .iter()
        .any(|marker| content.starts_with(marker));
    let digits = content.len()
        - content
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    bullet
        || (digits > 0
            && [". ", ") "]
                .iter()
                .any(|marker| content[digits..].starts_with(marker)))
}

/// What is wrong with a line of a `rust` block of the page `page`, if anything.
fn rust_line(page: &str, text: &str, compile_fail: bool) -> Option<String> {
    let line = text.trim();
    let found = directives(line);
    let [directive] = found.as_slice() else {
        return Some(format!(
            "a `rust` block holds code that is not an include of a listing: {text}"
        ));
    };
    if directive.start != 0 || directive.end != line.len() {
        return Some(format!(
            "a `rust` block holds code that is not an include of a listing: {text}"
        ));
    }
    match directive.kind.as_str() {
        "rustdoc_include" => {}
        "include" if compile_fail => {}
        "include" => {
            return Some(
                "a `rust` block includes with `include`; use `rustdoc_include`, or mark the block \
                 `rust,compile_fail`"
                    .to_owned(),
            );
        }
        kind => return Some(format!("a `rust` block holds a {{{{#{kind}}}}}")),
    }
    let path = include_path(&directive.argument);
    let in_listings = resolve(&format!("src/{page}"), path)
        .is_some_and(|file| LISTINGS.iter().any(|folder| file.starts_with(folder)));
    (!in_listings).then(|| format!("a `rust` block includes {path}, which is not a listing"))
}

/// The path of an include's argument, without its anchor.
fn include_path(argument: &str) -> &str {
    let spec = argument.split_whitespace().next().unwrap_or_default();
    spec.split_once(':').map_or(spec, |(path, _)| path)
}

/// Includes of a file that does not exist, of an anchor that it does not have, or of line
/// numbers instead of an anchor, and mdBook links of another kind.
fn includes(book: &Book) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, page) in &book.pages {
        for directive in directives(page) {
            let at = format!("{name}:{}", line_number(page, directive.start));
            if directive.kind != "include" && directive.kind != "rustdoc_include" {
                problems.push(format!(
                    "{at}: {{{{#{}}}}} is not a link the book uses",
                    directive.kind
                ));
                continue;
            }
            let spec = directive
                .argument
                .split_whitespace()
                .next()
                .unwrap_or_default();
            let (path, anchor) = spec.split_once(':').unwrap_or((spec, ""));
            let Some(file) = resolve(&format!("src/{name}"), path) else {
                problems.push(format!("{at}: {path} is outside the book"));
                continue;
            };
            let Ok(text) = fs::read_to_string(book_path(&file)) else {
                problems.push(format!("{at}: {path} does not exist"));
                continue;
            };
            if anchor.is_empty() {
                continue;
            }
            if anchor
                .split(':')
                .all(|part| part.chars().all(|c| c.is_ascii_digit()))
            {
                problems.push(format!("{at}: {spec} names lines; name an anchor instead"));
            } else if !has_anchor(&text, anchor) {
                problems.push(format!(
                    "{at}: {path} has no `ANCHOR: {anchor}` with an `ANCHOR_END: {anchor}`"
                ));
            }
        }
    }
    problems
}

fn book_path(relative: &str) -> PathBuf {
    let mut path = book();
    path.extend(
        Path::new(relative)
            .components()
            .filter(|part| matches!(part, Component::Normal(_))),
    );
    path
}

fn has_anchor(text: &str, anchor: &str) -> bool {
    let marked = |marker: &str| {
        text.lines().any(|line| {
            line.split_once(marker)
                .is_some_and(|(_, rest)| rest.split_whitespace().next() == Some(anchor))
        })
    };
    marked("ANCHOR:") && marked("ANCHOR_END:")
}

/// The files of `compile_fail/` that `lib.rs` does not mount with an `include_str!`.
fn unmounted(lib: &str, files: &[String]) -> Vec<String> {
    files
        .iter()
        .filter(|file| !lib.contains(&format!("include_str!(\"../compile_fail/{file}\")")))
        .map(|file| format!("compile_fail/{file} is not an include_str! of src/lib.rs"))
        .collect()
}

fn compile_fail_files() -> Vec<String> {
    let mut files: Vec<String> = fs::read_dir(book().join("listings/compile_fail"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    files
}

/// The targets of the links of a page outside code: inline links `[text](target)` and
/// reference definitions `[name]: target`, with their line numbers.
fn links(page: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for line in lines(page) {
        if line.block.is_some() {
            continue;
        }
        let text = without_inline_code(line.text);
        let trimmed = text.trim_start();
        if trimmed.starts_with('[')
            && let Some((_, target)) = trimmed.split_once("]: ")
        {
            found.push((
                line.number,
                target
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
            ));
        }
        let mut rest = text.as_str();
        while let Some(start) = rest.find("](") {
            let after = &rest[start + 2..];
            let end = after.find(')').unwrap_or(after.len());
            let target = after[..end].split_whitespace().next().unwrap_or_default();
            found.push((line.number, target.to_owned()));
            rest = &after[end..];
        }
    }
    found
}

fn without_inline_code(line: &str) -> String {
    line.split('`')
        .enumerate()
        .filter(|(index, _)| index % 2 == 0)
        .map(|(_, part)| part)
        .collect::<Vec<_>>()
        .join("")
}

/// The ids of the headings of a page, as mdBook makes them: a heading's own `{#id}`, or its
/// text in lower case with spaces as `-` and anything but letters, digits, `-` and `_` left
/// out; a repeated id gets `-1`, `-2`, and so on.
fn heading_ids(page: &str) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for line in lines(page) {
        if line.block.is_some() || !line.text.starts_with('#') {
            continue;
        }
        let text = line.text.trim_start_matches('#');
        if !text.starts_with(' ') {
            continue;
        }
        let text = text.trim();
        if let Some((_, custom)) = text.rsplit_once("{#") {
            ids.insert(custom.trim_end_matches('}').trim().to_owned());
            continue;
        }
        let shown = link_texts(text);
        let id: String = shown
            .chars()
            .filter_map(|c| {
                if c.is_alphanumeric() || c == '_' || c == '-' {
                    Some(c.to_lowercase().next().unwrap_or(c))
                } else if c.is_whitespace() {
                    Some('-')
                } else {
                    None
                }
            })
            .collect();
        let count = seen.entry(id.clone()).or_default();
        ids.insert(if *count == 0 {
            id
        } else {
            format!("{id}-{count}")
        });
        *count += 1;
    }
    ids
}

/// A heading's text with each `[text](target)` as its text.
fn link_texts(text: &str) -> String {
    let mut shown = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("](") {
        let after = &rest[start + 2..];
        let end = after.find(')').map_or(after.len(), |end| end + 1);
        shown.push_str(&rest[..start].replace('[', ""));
        rest = &after[end..];
    }
    shown.push_str(&rest.replace('[', ""));
    shown
}

fn is_external(target: &str) -> bool {
    target.starts_with('/')
        || target.split_once(':').is_some_and(|(scheme, _)| {
            !scheme.is_empty()
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        })
}

/// Relative links to a page that is not in the book or to a heading that the page does not
/// have, and relative links to other files that do not exist.
fn dead_links(book: &Book) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, page) in &book.pages {
        for (number, target) in links(page) {
            if target.is_empty() || is_external(&target) {
                continue;
            }
            let at = format!("{name}:{number}");
            let (path, heading) = target.split_once('#').unwrap_or((&target, ""));
            let linked = if path.is_empty() {
                name.clone()
            } else {
                let Some(linked) = resolve(name, path) else {
                    problems.push(format!("{at}: {target} leads out of the book"));
                    continue;
                };
                linked
            };
            if Path::new(&linked)
                .extension()
                .is_some_and(|extension| extension == "md")
            {
                let Some(linked_page) = book.pages.get(&linked) else {
                    problems.push(format!("{at}: {target}: the book has no page {linked}"));
                    continue;
                };
                if !heading.is_empty() && !heading_ids(linked_page).contains(heading) {
                    problems.push(format!(
                        "{at}: {target}: {linked} has no heading #{heading}"
                    ));
                }
            } else if !src().join(&linked).exists() {
                problems.push(format!("{at}: {target} does not exist"));
            }
        }
    }
    problems
}

/// Pages that `SUMMARY.md` does not list, and entries of it that are not pages.
fn summary(book: &Book) -> Vec<String> {
    let mut problems = Vec::new();
    let mut listed = BTreeSet::new();
    for (_, target) in links(&book.pages["SUMMARY.md"]) {
        match resolve("SUMMARY.md", &target) {
            _ if target.is_empty() => {
                problems.push("SUMMARY.md: an entry without a page".to_owned());
            }
            Some(page) if book.pages.contains_key(&page) => {
                listed.insert(page);
            }
            _ => problems.push(format!("SUMMARY.md: {target} is not a page of the book")),
        }
    }
    for name in book.pages.keys() {
        if name != "SUMMARY.md" && !listed.contains(name) {
            problems.push(format!("{name} is not in SUMMARY.md"));
        }
    }
    problems
}

/// What is wrong with a snapshot file: it does not read, or `crabode-codegen` writes it
/// differently.
fn snapshot_problem(file: &str) -> Option<String> {
    match crabode_codegen::Snapshot::from_json_str(file) {
        Err(error) => Some(format!("the house does not read as a snapshot: {error}")),
        Ok(snapshot) => (snapshot.to_json_string() != file)
            .then(|| "crabode-codegen writes the house differently".to_owned()),
    }
}

fn house() -> String {
    read(&book().join("home/snapshot.json"))
}

fn assert_none(problems: &[String]) {
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn the_rust_of_the_book_is_included_from_the_listings() {
    assert_none(&rust_blocks(&Book::read()));
}

#[test]
fn every_include_names_a_file_and_an_anchor_that_exist() {
    assert_none(&includes(&Book::read()));
}

#[test]
fn every_compile_fail_listing_is_a_doctest() {
    let lib = read(&book().join("listings/src/lib.rs"));
    assert_none(&unmounted(&lib, &compile_fail_files()));
}

#[test]
fn every_link_inside_the_book_leads_to_a_page_and_a_heading() {
    assert_none(&dead_links(&Book::read()));
}

#[test]
fn the_summary_lists_every_page_and_only_pages() {
    assert_none(&summary(&Book::read()));
}

/// The house is written by hand; it is in the form that `crabode-codegen fetch` writes, so that
/// the book's generated code is what a reader's own snapshot would give.
#[test]
fn the_house_is_a_snapshot_as_crabode_codegen_writes_it() {
    assert_eq!(snapshot_problem(&house()), None);
}

const PAGE: &str = "getting-started/hello-house.md";

fn with_text(text: &str) -> Book {
    let mut book = Book::read();
    book.page(PAGE).push_str(text);
    book
}

#[test]
fn rust_written_into_a_page_is_noticed() {
    for (block, what) in [
        ("```rust\nlet x = 1;\n```", "a rust block"),
        ("~~~rust\nlet x = 1;\n~~~", "a tilde fence"),
        (
            "```rust,no_run\n{{#rustdoc_include ../../listings/examples/hello_house.rs:hello_house}}\nlet x = 1;\n```",
            "code after an include",
        ),
        ("```\nlet x = 1;\n```", "a block without a language"),
        (
            "~~~~\n~~~rust\n~~~~",
            "a block without a language around a fence",
        ),
        ("Some text.\n\n    let x = 1;", "an indented code block"),
        (
            "```rust\n{{#playground ../../listings/examples/hello_house.rs}}\n```",
            "a playground",
        ),
    ] {
        let book = with_text(&format!("\n{block}\n"));
        assert_eq!(rust_blocks(&book).len(), 1, "{what}");
    }
    for (block, what) in [
        (
            "````text\n```rust\nlet x = 1;\n```\n````",
            "a fence inside a longer one",
        ),
        (
            "~~~text\n```rust\nlet x = 1;\n```\n~~~",
            "a backtick fence inside a tilde one",
        ),
        (
            "``` `rust` ```\n\nlet x = 1;",
            "inline code at the start of a line",
        ),
        (
            "- an item\n\n    more of the item",
            "a list item's second paragraph",
        ),
    ] {
        let book = with_text(&format!("\n{block}\n"));
        assert!(rust_blocks(&book).is_empty(), "{what}");
    }
}

#[test]
fn a_rust_block_includes_only_listings() {
    for (block, what) in [
        (
            "```rust\n{{#rustdoc_include ../../../README.md}}\n```",
            "a file outside the listings",
        ),
        (
            "```rust\n{{#rustdoc_include ../../listings/Cargo.toml}}\n```",
            "the manifest",
        ),
        (
            "```rust\n{{#include ../../listings/examples/hello_house.rs:hello_house}}\n```",
            "`include` outside a compile_fail block",
        ),
    ] {
        let book = with_text(&format!("\n{block}\n"));
        assert_eq!(rust_blocks(&book).len(), 1, "{what}");
    }
    let book = with_text(
        "\n```rust,compile_fail\n{{#include ../../listings/compile_fail/brightness_percent.rs:brightness_percent}}\n```\n",
    );
    assert_none(&rust_blocks(&book));
}

#[test]
fn a_compile_fail_listing_that_is_no_doctest_is_noticed() {
    let lib = read(&book().join("listings/src/lib.rs"));
    let files = compile_fail_files();
    let without = lib.replace(
        &format!("include_str!(\"../compile_fail/{}\")", files[0]),
        "\"\"",
    );
    assert_eq!(unmounted(&without, &files).len(), 1);
}

#[test]
fn an_include_of_a_missing_file_or_anchor_is_noticed() {
    let mut book = Book::read();
    let page = book.page(PAGE);
    *page = page.replacen(":hello_house}}", ":hello_home}}", 1);
    assert_eq!(includes(&book).len(), 1);

    for text in [
        "{{#include ../../listings/examples/no_such_file.rs:hello_house}}",
        "{{#rustdoc_include ../../listings/examples/hello_house.rs:3:5}}",
        "{{ #include ../../listings/examples/no_such_file.rs }}",
        "{{#include\n../../listings/examples/no_such_file.rs}}",
        "In prose: {{#include ../../listings/examples/no_such_file.rs}}",
        "{{#title Another title}}",
    ] {
        let book = with_text(&format!("\n{text}\n"));
        assert_eq!(includes(&book).len(), 1, "{text}");
    }

    let book = with_text("\n\\{{#include ../../listings/examples/no_such_file.rs}}\n");
    assert_none(&includes(&book));
}

#[test]
fn a_dead_link_is_noticed() {
    for link in [
        "[a page](no-such-page.md)",
        "[a page](../concepts/no-such-page.md)",
        "[a heading](installation.md#no-such-heading)",
        "[a heading here](#no-such-heading)",
        "[a file](no-such-picture.png)",
        "[outside](../../../README.md)",
    ] {
        let book = with_text(&format!("\nSee {link}.\n"));
        assert_eq!(dead_links(&book).len(), 1, "{link}");
    }
    let book = with_text(
        "\n## A heading, with `code`\n\nSee [it](#a-heading-with-code) and [there](installation.md), and `[not a link](nowhere.md)`.\n",
    );
    assert_none(&dead_links(&book));
}

#[test]
fn a_page_missing_from_the_summary_is_noticed() {
    let mut book = Book::read();
    let summary_page = book.page("SUMMARY.md");
    *summary_page =
        summary_page.replace("  - [Hello, house](getting-started/hello-house.md)\n", "");
    assert_eq!(summary(&book), [format!("{PAGE} is not in SUMMARY.md")]);

    let mut book = Book::read();
    book.page("SUMMARY.md")
        .push_str("[Appendix G: Nowhere](appendices/nowhere.md)\n");
    assert_eq!(summary(&book).len(), 1);

    let mut book = Book::read();
    let summary_page = book.page("SUMMARY.md");
    *summary_page = summary_page.replace("(introduction.md)", "(./introduction.md)");
    assert_none(&summary(&book));
}

#[test]
fn a_house_that_crabode_codegen_writes_differently_is_noticed() {
    let file = house();
    let reordered = file.replacen(
        "      \"name\": \"Back door\",\n      \"area_id\": \"kitchen\",",
        "      \"area_id\": \"kitchen\",\n      \"name\": \"Back door\",",
        1,
    );
    let extra = file.replacen(
        "      \"name\": \"Back door\",",
        "      \"name\": \"Back door\",\n      \"colour\": \"red\",",
        1,
    );
    let broken = file.replacen('{', "[", 1);
    for changed in [reordered, extra, broken] {
        assert_ne!(changed, file);
        assert!(snapshot_problem(&changed).is_some());
    }
}
