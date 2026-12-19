//! What the automation logged, as data: level, message and fields, with the time of the
//! scenario.
//!
//! A [`Run`](crate::Run) collects the log by itself (info and above, on the test's thread; see
//! [`Run::log_lines`](crate::Run::log_lines) and the `expect_log` family in
//! [`expect`](crate::expect)). A test without a scenario, such as a unit test of one function that
//! logs, uses [`capture_log`], which returns a [`LogCapture`] to read from and that collects until it is
//! dropped. Words to look for are a `&str`, or several in an array or a slice; see
//! [`Words`].

use std::cell::Cell;
use std::fmt::{self, Debug, Write as _};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

/// One line of the log.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Line {
    /// The level.
    pub level: Level,
    /// The module that logged it.
    pub target: String,
    /// The message.
    pub message: String,
    /// The other fields, in the order they were written.
    pub fields: Vec<(String, String)>,
    /// How long after the start of the scenario (on the paused clock).
    pub at: Duration,
    pub(crate) claimed: bool,
}

impl Line {
    /// The message and the fields as one text: `message key=value key=value`.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = self.message.clone();
        for (key, value) in &self.fields {
            let _ = write!(text, " {key}={value}");
        }
        text
    }

    /// Whether the message and the fields, as [`text`](Self::text) shows them, contain all of
    /// `words`.
    #[must_use]
    pub fn contains(&self, words: impl Words) -> bool {
        words.found_in(&self.text())
    }

    /// The value of a field.
    #[must_use]
    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:<5} {}  {}",
            self.level,
            crate::format::elapsed(self.at),
            self.text()
        )
    }
}

/// The shared list of lines.
#[derive(Debug, Clone)]
pub(crate) struct Lines(Arc<Mutex<Vec<Line>>>);

impl Lines {
    pub(crate) fn with<T>(&self, f: impl FnOnce(&mut Vec<Line>) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

pub(crate) struct Capture {
    lines: Lines,
    start: Instant,
    next_span: AtomicU64,
}

/// Starts collecting on this thread until the guard is dropped. Info and above.
pub(crate) fn capture(start: Instant) -> (Lines, tracing::subscriber::DefaultGuard) {
    let lines = Lines(Arc::new(Mutex::new(Vec::new())));
    let subscriber = Capture {
        lines: lines.clone(),
        start,
        next_span: AtomicU64::new(1),
    };
    (lines, tracing::subscriber::set_default(subscriber))
}

#[derive(Default)]
struct Collect {
    message: String,
    fields: Vec<(String, String)>,
}

impl Visit for Collect {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.push(field, value.to_owned());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        self.push(field, format!("{value:?}"));
    }
}

impl Collect {
    fn push(&mut self, field: &Field, value: String) {
        if field.name() == "message" {
            self.message = value;
        } else {
            self.fields.push((field.name().to_owned(), value));
        }
    }
}

impl Subscriber for Capture {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() <= Level::INFO
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(self.next_span.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut collected = Collect::default();
        event.record(&mut collected);
        let line = Line {
            level: *event.metadata().level(),
            target: event.metadata().target().to_owned(),
            message: collected.message,
            fields: collected.fields,
            at: Instant::now().saturating_duration_since(self.start),
            claimed: false,
        };
        self.lines.with(|lines| lines.push(line));
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

/// Words that a log line must contain, all of them, in its message or its fields: one `&str` or
/// `String`, or a slice, array or `Vec` of them.
///
/// Matching is case-sensitive and every word must be found, in any order. An empty `&str`
/// matches every line.
///
/// ```
/// use crabode::testkit::log::Words;
///
/// assert!("the lamp is slow room=hall".found_in("the lamp is slow room=hall"));
/// assert!(["lamp", "room=hall"].found_in("the lamp is slow room=hall"));
/// assert!(!["lamp", "porch"].found_in("the lamp is slow room=hall"));
/// assert!(!"Lamp".found_in("the lamp is slow room=hall"));
/// assert!(vec![String::from("lamp")].found_in("the lamp is slow room=hall"));
/// ```
///
/// # Panics
///
/// `found_in` panics on an empty list of words, since a list that matches everything is never
/// what a test means: a test that wants every line uses `""`.
pub trait Words {
    /// Whether every word is in `text`.
    fn found_in(&self, text: &str) -> bool;

    /// The words, for a failure message.
    fn describe(&self) -> String;
}

impl Words for str {
    fn found_in(&self, text: &str) -> bool {
        text.contains(self)
    }

    fn describe(&self) -> String {
        format!("`{self}`")
    }
}

impl Words for String {
    fn found_in(&self, text: &str) -> bool {
        self.as_str().found_in(text)
    }

    fn describe(&self) -> String {
        self.as_str().describe()
    }
}

impl<S: AsRef<str>> Words for [S] {
    fn found_in(&self, text: &str) -> bool {
        assert!(
            !self.is_empty(),
            "an empty list of words matches nothing sensible: give at least one, or `\"\"` for every line"
        );
        self.iter().all(|word| text.contains(word.as_ref()))
    }

    fn describe(&self) -> String {
        match self {
            [one] => format!("`{}`", one.as_ref()),
            _ => format!(
                "all of {}",
                self.iter()
                    .map(|word| format!("`{}`", word.as_ref()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

impl<S: AsRef<str>, const N: usize> Words for [S; N] {
    fn found_in(&self, text: &str) -> bool {
        self.as_slice().found_in(text)
    }

    fn describe(&self) -> String {
        self.as_slice().describe()
    }
}

impl<S: AsRef<str>> Words for Vec<S> {
    fn found_in(&self, text: &str) -> bool {
        self.as_slice().found_in(text)
    }

    fn describe(&self) -> String {
        self.as_slice().describe()
    }
}

impl<T: Words + ?Sized> Words for &T {
    fn found_in(&self, text: &str) -> bool {
        (**self).found_in(text)
    }

    fn describe(&self) -> String {
        (**self).describe()
    }
}

thread_local! {
    /// How many [`LogCapture`]s are alive on this thread.
    pub(crate) static CAPTURES: Cell<usize> = const { Cell::new(0) };
}

/// What a test without a [`Scenario`](crate::Scenario) logged: the lines, as data. From
/// [`capture_log`]. The capture ends when this is dropped.
#[derive(Debug)]
#[must_use = "the capture ends when this is dropped: keep it for as long as the test reads the log"]
pub struct LogCapture {
    lines: Lines,
    _guard: tracing::subscriber::DefaultGuard,
}

impl LogCapture {
    /// Every line logged so far at info or above.
    #[must_use]
    pub fn lines(&self) -> Vec<Line> {
        self.lines.with(|lines| lines.clone())
    }

    /// The lines that contain all of `words` (in the message or the fields), of any level.
    #[must_use]
    pub fn lines_with(&self, words: impl Words) -> Vec<Line> {
        self.lines.matching(None, &words)
    }

    /// The lines at `level` that contain all of `words`: the lines [`count`](Self::count) counts.
    #[must_use]
    pub fn lines_at(&self, level: Level, words: impl Words) -> Vec<Line> {
        self.lines.matching(Some(level), &words)
    }

    /// How many lines at `level` contain all of `words`.
    #[must_use]
    pub fn count(&self, level: Level, words: impl Words) -> usize {
        self.lines.matching(Some(level), &words).len()
    }
}

impl Drop for LogCapture {
    fn drop(&mut self) {
        CAPTURES.with(|captures| captures.set(captures.get().saturating_sub(1)));
    }
}

/// Collects what the code under test logs on this thread until the returned [`LogCapture`] is
/// dropped.
///
/// For a test that has no [`Scenario`](crate::Scenario), such as a unit test of one function.
/// It collects info and above. Lines carry their time since this call, on Tokio's clock.
///
/// ```
/// use crabode::testkit::{Level, capture_log};
///
/// let log = capture_log();
/// tracing::warn!(room = "hall", "the lamp is slow");
/// assert_eq!(log.count(Level::WARN, ["lamp", "room=hall"]), 1);
/// assert_eq!(log.lines_with("slow")[0].field("room"), Some("hall"));
/// ```
///
/// # Panics
///
/// If a [`Run`](crate::Run) is alive on this thread: it collects the log by itself, and a
/// second capture would take lines from it that `finish` is strict about. Read those with
/// [`Run::log_lines`](crate::Run::log_lines). [`Scenario::start`](crate::Scenario::start)
/// panics in turn while a capture is alive.
#[track_caller]
pub fn capture_log() -> LogCapture {
    assert!(
        !crate::run::ACTIVE.with(Cell::get),
        "`capture_log` was called while a `Run` is alive on this thread: the run collects the log \
         itself, and a second capture would take lines from it that `finish` checks. Read them \
         with `run.log_lines()` and `run.expect_log(..)`."
    );
    let (lines, guard) = capture(Instant::now());
    CAPTURES.with(|captures| captures.set(captures.get() + 1));
    LogCapture {
        lines,
        _guard: guard,
    }
}

impl Lines {
    /// The lines of `level` (any, for `None`) that contain all of `words`.
    pub(crate) fn matching(&self, level: Option<Level>, words: &impl Words) -> Vec<Line> {
        self.with(|lines| {
            lines
                .iter()
                .filter(|line| {
                    level.is_none_or(|level| line.level == level) && line.contains(words)
                })
                .cloned()
                .collect()
        })
    }
}
