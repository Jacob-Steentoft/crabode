//! What the automation logged, as data: level, message and fields, with the time of the
//! scenario. Collected by a `tracing` subscriber that lives as long as the [`Run`](crate::Run).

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
