//! Errors that stop a conversion, and warnings that do not.

use std::fmt;
use std::path::PathBuf;

/// Why a raw dump or a snapshot could not be read.
#[derive(Debug, thiserror::Error)]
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
}

/// What kind of thing a [`Warning`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WarningKind {
    /// An entity that is disabled in the registry was left out, as designed.
    DisabledEntity,
    /// An entry of a registry, of the states or of the services is not shaped like one, and was left out.
    MalformedEntry,
    /// The same id appears twice in one list; the first one was kept.
    DuplicateId,
    /// An area, floor, device or label id that points at nothing; the reference was dropped.
    DanglingReference,
    /// An attribute that normally has a known shape (a capability list, a unit) has another one; only its
    /// type was recorded.
    UnexpectedAttributeShape,
    /// A value in the configuration has an unexpected type and was left out.
    UnexpectedConfigValue,
    /// A service field has no selector, so nothing is known about its type.
    FieldWithoutSelector,
    /// A selector is not an object with exactly one key; the field was kept without a selector.
    MalformedSelector,
    /// A section inside a section; its fields were left out.
    NestedSection,
    /// A field key appears twice in one service (in two sections, say); the first one was kept.
    DuplicateField,
    /// A `response` description that is not understood.
    UnknownResponseShape,
    /// A key in a service, section or field description that this version does not know, or whose value
    /// has an unexpected type; ignored.
    UnexpectedProperty,
}

impl WarningKind {
    /// A short description, in the plural, for summaries: "disabled entities skipped".
    pub fn summary(self) -> &'static str {
        match self {
            Self::DisabledEntity => "disabled entities skipped",
            Self::MalformedEntry => "malformed entries skipped",
            Self::DuplicateId => "duplicate ids (first kept)",
            Self::DanglingReference => "references to something that does not exist (dropped)",
            Self::UnexpectedAttributeShape => {
                "attributes with an unexpected shape (type recorded only)"
            }
            Self::UnexpectedConfigValue => "configuration values with an unexpected type (skipped)",
            Self::FieldWithoutSelector => "service fields without a selector",
            Self::MalformedSelector => "selectors not understood",
            Self::NestedSection => "sections inside sections (skipped)",
            Self::DuplicateField => "duplicate service fields (first kept)",
            Self::UnknownResponseShape => "service responses not understood",
            Self::UnexpectedProperty => {
                "unknown or oddly typed keys in service descriptions (ignored)"
            }
        }
    }

    fn sentence(self) -> &'static str {
        match self {
            Self::DisabledEntity => "disabled in the entity registry, skipped",
            Self::MalformedEntry => "not shaped as expected, skipped",
            Self::DuplicateId => "appears more than once, the first one was kept",
            Self::DanglingReference => "points at something that does not exist, reference dropped",
            Self::UnexpectedAttributeShape => "has an unexpected shape, only its type was recorded",
            Self::UnexpectedConfigValue => "has an unexpected type, skipped",
            Self::FieldWithoutSelector => "has no selector",
            Self::MalformedSelector => "has a selector that is not understood, kept without one",
            Self::NestedSection => "is a section inside a section, skipped",
            Self::DuplicateField => {
                "appears more than once in this service, the first one was kept"
            }
            Self::UnknownResponseShape => "has a response description that is not understood",
            Self::UnexpectedProperty => "is unknown or has an unexpected type, ignored",
        }
    }
}

/// Something that was skipped or not understood while building a snapshot.
///
/// A warning names *where* (an entity id, a service, an attribute key, a position in a list) and never
/// *what*: no state, attribute or configuration value is ever part of it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Warning {
    /// The kind of problem.
    pub kind: WarningKind,
    /// Where it is: for example `sensor.cellar_humidity`, `light.turn_on.effect` or
    /// `device registry entry 3`.
    pub subject: String,
}

impl Warning {
    pub(crate) fn new(kind: WarningKind, subject: impl Into<String>) -> Self {
        Self {
            kind,
            subject: subject.into(),
        }
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.subject, self.kind.sentence())
    }
}
