//! Errors that stop a conversion, and warnings that do not.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::path::PathBuf;

/// `one` for a count of 1, `many` otherwise.
pub(crate) fn noun(count: usize, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 { one } else { many }
}

/// The message of [`Error::NotRunning`], and of `FetchError::NotRunning` with the `fetch` feature.
pub(crate) const NOT_RUNNING: &str = "Home Assistant had not finished starting when the dump was taken (its state \
     was not RUNNING); fetch again when it is up";

/// Why a raw dump or a snapshot could not be read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A file could not be read or written.
    #[error("cannot access {}: {source}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// A raw file is not JSON.
    #[error("{} is not valid JSON: {source}", path.display())]
    Json {
        /// The file.
        path: PathBuf,
        /// The underlying error (a position, never file content).
        source: serde_json::Error,
    },
    /// A whole response has a different shape than Home Assistant sends, so nothing in it can be used.
    #[error("{what}: expected {expected}, found {found}")]
    UnexpectedShape {
        /// Which part of the raw dump.
        what: &'static str,
        /// The JSON type that was expected.
        expected: &'static str,
        /// The JSON type that was found.
        found: &'static str,
    },
    /// The dump was taken while Home Assistant was starting or stopping. Integrations that have not
    /// loaded yet have no states, so the snapshot would silently miss most of what entities can do.
    #[error("{}", NOT_RUNNING)]
    NotRunning,
    /// The text is not a snapshot.
    #[error("not a schema snapshot: {0}")]
    Snapshot(#[source] serde_json::Error),
    /// The snapshot was written by a different version of the generator.
    #[error("the snapshot has schema version {found}, but this generator reads version {expected}")]
    UnsupportedSchemaVersion {
        /// The version in the file.
        found: u64,
        /// The version this crate reads and writes.
        expected: u32,
    },
    /// The previous snapshot, which a new one is merged with, could not be used.
    #[error(
        "cannot use the previous snapshot {}: {source} (pass --fresh to start without it)",
        path.display()
    )]
    Previous {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        source: Box<Error>,
    },
}

/// What kind of thing a [`Warning`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WarningKind {
    /// Entities that are disabled in the registry were left out, as designed. One warning with a count.
    DisabledEntities,
    /// An entry of a registry, of the states or of the services is not shaped like one, and was left out.
    MalformedEntry,
    /// The same id appears twice in one list; the first one was kept.
    DuplicateId,
    /// An area, floor, device or label id that points at nothing; the reference was dropped.
    DanglingReference,
    /// An attribute whose value is normally stored (a capability, a unit) does not have the shape it
    /// should have, and was left out.
    UnexpectedAttributeShape,
    /// Attributes whose keys are not plain identifiers (`[a-z][a-z0-9_]*`) were left out: some
    /// integrations use dates, names or addresses as keys. One warning per entity, with a count.
    AttributeKeysSkipped,
    /// A value outside the states has an unexpected type (a unit, the level of a floor) and was left out.
    UnexpectedValue,
    /// The dump has no service translations, so most services have no name or description.
    NoTranslations,
    /// A service field has no selector, so nothing is known about its type.
    FieldWithoutSelector,
    /// A selector is not an object with exactly one key; the field was kept without a selector.
    MalformedSelector,
    /// A section inside a section; its fields were left out.
    NestedSection,
    /// A field key appears twice in one service (in a section and outside, say); one was kept.
    DuplicateField,
    /// A `response` description that is not understood.
    UnknownResponseShape,
    /// Keys in a service, section or field description that this version does not know, or a known key
    /// whose value has an unexpected type; ignored.
    UnexpectedProperty,
    /// Home Assistant does not know one of the optional commands of a fetch (the floor registry, the
    /// label registry or the service translations): an older version. Its result was taken as empty.
    CommandNotSupported,
}

impl WarningKind {
    /// A short description for summaries: "malformed entries skipped".
    pub fn summary(self) -> &'static str {
        match self {
            Self::DisabledEntities => "disabled entities skipped (one warning for all of them)",
            Self::MalformedEntry => "malformed entries skipped",
            Self::DuplicateId => "duplicate ids (one kept)",
            Self::DanglingReference => "references to something that does not exist (dropped)",
            Self::UnexpectedAttributeShape => "attributes with an unexpected shape (left out)",
            Self::AttributeKeysSkipped => {
                "entities with attribute keys that may hold values (skipped)"
            }
            Self::UnexpectedValue => "values with an unexpected type (left out)",
            Self::NoTranslations => "no service translations",
            Self::FieldWithoutSelector => "service fields without a selector",
            Self::MalformedSelector => "selectors not understood",
            Self::NestedSection => "sections inside sections (skipped)",
            Self::DuplicateField => "duplicate service fields (one kept)",
            Self::UnknownResponseShape => "service responses not understood",
            Self::UnexpectedProperty => {
                "unknown or oddly typed keys in service descriptions (ignored)"
            }
            Self::CommandNotSupported => {
                "commands this Home Assistant does not know (taken as empty)"
            }
        }
    }

    fn sentence(self) -> &'static str {
        match self {
            Self::DisabledEntities => "disabled in the entity registry, skipped",
            Self::MalformedEntry => "not shaped as expected, skipped",
            Self::DuplicateId => "appears more than once, one was kept",
            Self::DanglingReference => "points at something that does not exist, reference dropped",
            Self::UnexpectedAttributeShape => "has an unexpected shape, left out",
            Self::AttributeKeysSkipped => {
                "skipped, the key is not a plain identifier and may hold a value"
            }
            Self::UnexpectedValue => "has an unexpected type, left out",
            Self::NoTranslations => {
                "not in the dump, so services only have the names Home Assistant sends with them"
            }
            Self::FieldWithoutSelector => "has no selector",
            Self::MalformedSelector => "has a selector that is not understood, kept without one",
            Self::NestedSection => "is a section inside a section, skipped",
            Self::DuplicateField => "appears more than once in this service, one was kept",
            Self::UnknownResponseShape => "has a response description that is not understood",
            Self::UnexpectedProperty => "ignored (not known, or not of the expected type)",
            Self::CommandNotSupported => {
                "not a command this Home Assistant knows (an older version), taken as empty"
            }
        }
    }
}

/// Something that was skipped or not understood while building a snapshot.
///
/// A warning says *where* the problem is and never *what* was there. The only pieces of input it quotes
/// are identifiers that the snapshot stores anyway: entity ids, and the keys of services and their
/// fields when they are plain words (and the names of the commands of a fetch, which are fixed).
/// Everything else is named by its position in a list or by a count.
/// No state, no attribute value, no configuration value and no unknown key is ever part of a warning.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Warning {
    /// The kind of problem.
    pub kind: WarningKind,
    /// Where it is: for example `the area of sensor.cellar_humidity`, `light.turn_on.effect`,
    /// `area registry entry 3` or `373 entities`.
    pub subject: String,
}

impl Warning {
    pub(crate) fn new(kind: WarningKind, subject: impl Into<String>) -> Self {
        Self {
            kind,
            subject: subject.into(),
        }
    }

    /// What a person wants to see of a list of warnings: how many there are, how many of each
    /// [`WarningKind`], then each warning on a line of its own, as lines of text that end in `\n`.
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_codegen::{Warning, WarningKind};
    ///
    /// let warnings = [Warning {
    ///     kind: WarningKind::DuplicateId,
    ///     subject: "light.porch".to_owned(),
    /// }];
    /// let summary = Warning::summarize(&warnings);
    /// assert!(summary.starts_with("1 warning\n"));
    /// assert!(summary.ends_with("warning: light.porch: appears more than once, one was kept\n"));
    /// ```
    #[must_use]
    pub fn summarize(warnings: &[Warning]) -> String {
        let mut per_kind: BTreeMap<WarningKind, usize> = BTreeMap::new();
        for warning in warnings {
            *per_kind.entry(warning.kind).or_default() += 1;
        }
        let mut out = String::new();
        // Writing to a String cannot fail.
        let _ = writeln!(
            out,
            "{} {}",
            warnings.len(),
            noun(warnings.len(), "warning", "warnings")
        );
        for (kind, count) in &per_kind {
            let _ = writeln!(out, "  {count:>4}  {}", kind.summary());
        }
        for warning in warnings {
            let _ = writeln!(out, "warning: {warning}");
        }
        out
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.subject, self.kind.sentence())
    }
}
