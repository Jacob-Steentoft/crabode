//! Putting [`Generated`] into a folder: which files are the generator's, what changes, the writing.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use super::{GENERATED_MARKER, Generated};
use crate::files::{temporary_file_for, write_atomically};

/// What [`write()`] does with the files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WriteMode {
    /// Write the files that changed and remove the ones that are no longer generated.
    Write,
    /// Change nothing: only say what [`WriteMode::Write`] would do. The folder is read, never
    /// written, and not created.
    Check,
}

/// Why a file was removed (or would be) from the output folder.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RemovalReason {
    /// A generated file that this run does not produce.
    NoLongerGenerated,
    /// A generated file whose name differs from a file of this run only in upper and lower case. Where
    /// the file system treats them as one name, it has to go before the new one is written.
    Respelled {
        /// The name the file has now.
        now: String,
    },
    /// The temporary file of an earlier run that was killed while writing.
    Interrupted,
}

impl fmt::Display for RemovalReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLongerGenerated => f.write_str("no longer generated"),
            Self::Respelled { now } => write!(f, "the file is spelled {now}"),
            Self::Interrupted => f.write_str("left behind by a run that did not finish"),
        }
    }
}

/// A file removed from the output folder, or one that would be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    /// The name of the file in the folder.
    pub file: String,
    /// Why it goes.
    pub reason: RemovalReason,
}

/// What [`write()`] did, or with [`WriteMode::Check`] what it would do.
///
/// The names are those of [`Generated::files`] and of the folder's own files: no path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteReport {
    /// Files written, or to be written: new ones, and ones whose content differs.
    pub changed: Vec<String>,
    /// Files removed, or to be removed.
    pub removed: Vec<Removal>,
    /// Files that already hold what the run produces. They are not touched.
    pub unchanged: Vec<String>,
}

impl WriteReport {
    /// Whether the folder already is what the run produces: nothing to write and nothing to remove.
    #[must_use]
    pub fn is_up_to_date(&self) -> bool {
        self.changed.is_empty() && self.removed.is_empty()
    }

    /// How many files are written and removed, or would be.
    #[must_use]
    pub fn change_count(&self) -> usize {
        self.changed.len() + self.removed.len()
    }
}

/// Why [`write()`] could not finish.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WriteError {
    /// A file or the folder could not be read, created, written or removed.
    #[error("cannot {action} {}: {source}", path.display())]
    Io {
        /// What was being done: `read`, `read the folder`, `create`, `write` or `remove`.
        action: &'static str,
        /// The file or folder.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
    /// The folder holds something that is not the generator's. Nothing was changed.
    #[error("{}", not_ours(dir, entries))]
    NotOurs {
        /// The folder.
        dir: PathBuf,
        /// The names of everything in it that is not a generated file, sorted.
        entries: Vec<OsString>,
    },
    /// The folder does not exist, and neither does the folder it would be created in. Nothing
    /// was changed.
    #[error(
        "cannot create {}: the folder it goes in, {}, does not exist. Nothing was changed",
        dir.display(),
        parent.display()
    )]
    NoParent {
        /// The folder.
        dir: PathBuf,
        /// The folder it would be created in.
        parent: PathBuf,
    },
}

fn not_ours(dir: &Path, entries: &[OsString]) -> String {
    let mut names: Vec<String> = entries
        .iter()
        .take(3)
        .map(|name| Path::new(name).display().to_string())
        .collect();
    if entries.len() > names.len() {
        names.push("…".to_owned());
    }
    format!(
        "{dir} holds {count} {things} that crabode-codegen did not write ({names}). Nothing was \
         changed. The generator rewrites its output folder and removes generated files that are \
         no longer produced, so it only works in a folder of its own: one that is empty, does \
         not exist yet, or holds nothing but generated files (`.rs` files that start with \
         `{GENERATED_MARKER}`). Use another folder, or move the other files away",
        dir = dir.display(),
        count = entries.len(),
        things = if entries.len() == 1 {
            "entry"
        } else {
            "entries"
        },
        names = names.join(", "),
    )
}

fn io_error(action: &'static str, path: &Path, source: io::Error) -> WriteError {
    WriteError::Io {
        action,
        path: path.to_owned(),
        source,
    }
}

/// Puts the generated files into `dir`, or with [`WriteMode::Check`] says what that would change.
///
/// The folder belongs to the generator. Every `.rs` file in it that starts with [`GENERATED_MARKER`]
/// counts as generated, whatever it is called, and is removed when `generated` does not contain it. So
/// does the temporary file of an earlier run that was killed while writing. The folder may not exist
/// yet (its parent must); it is created, but only by [`WriteMode::Write`].
///
/// - A file whose content did not change is left alone: it keeps its modification time, so nothing is
///   rebuilt because of it.
/// - A file that differs from the new text only by `\r\n` where the text has `\n` (git on Windows
///   checks text files out like that) counts as unchanged.
/// - Each file is written whole or not at all: a temporary file next to it, then a rename.
/// - Everything is looked at before anything is changed, so a folder that is not the generator's is
///   refused with nothing touched.
///
/// # Errors
///
/// [`WriteError::NotOurs`] if the folder holds anything that is not a generated file (another file,
/// a folder, a `.orig` left by a merge). [`WriteError::NoParent`] if the folder does not exist and
/// neither does its parent. [`WriteError::Io`] if the folder or a file cannot be read,
/// created, written or removed. Files that are no longer generated are removed before the new ones
/// are written, so after this error some of them may be gone and some of the new ones written, each
/// of those whole. The next run finds the folder as it is and finishes the job.
///
/// # Examples
///
/// ```
/// use crabode_codegen::generate::{Options, WriteMode, generate, write};
/// use crabode_codegen::schema::{Entity, EntityId, Snapshot};
///
/// let mut snapshot = Snapshot::new("2026.1.0");
/// snapshot.entities.insert(EntityId::new("light.porch").unwrap(), Entity::default());
/// let generated = generate(&snapshot, &Options::default())?;
///
/// // In a program: Path::new("src/generated")
/// let dir = std::env::temp_dir().join(format!("crabode-codegen-doc-{}", std::process::id()));
///
/// // A check changes nothing and says what a run would do.
/// let check = write(&dir, &generated, WriteMode::Check)?;
/// assert!(!check.is_up_to_date());
/// assert!(!dir.exists());
///
/// let first = write(&dir, &generated, WriteMode::Write)?;
/// assert_eq!(first.changed.len(), generated.files.len());
///
/// // The second run finds everything as it should be.
/// let second = write(&dir, &generated, WriteMode::Write)?;
/// assert!(second.is_up_to_date());
/// assert_eq!(second.unchanged.len(), generated.files.len());
///
/// std::fs::remove_dir_all(&dir)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn write(
    dir: &Path,
    generated: &Generated,
    mode: WriteMode,
) -> Result<WriteReport, WriteError> {
    let folder = Folder::read(dir)?;
    let mut report = WriteReport::default();
    for (name, text) in &generated.files {
        let unchanged = folder.generated.contains(name)
            && same_content(&dir.join(name), text)
                .map_err(|error| io_error("read", &dir.join(name), error))?;
        if unchanged {
            report.unchanged.push(name.clone());
        } else {
            report.changed.push(name.clone());
        }
    }
    // Removed before anything is written: where upper and lower case are the same letter to the file
    // system, `Entities.rs` is the very file that `entities.rs` is about to be.
    for name in &folder.generated {
        if !generated.files.contains_key(name) {
            let respelled = generated
                .files
                .keys()
                .find(|wanted| wanted.to_lowercase() == name.to_lowercase());
            let reason = match respelled {
                Some(now) => RemovalReason::Respelled { now: now.clone() },
                None => RemovalReason::NoLongerGenerated,
            };
            report.removed.push(Removal {
                file: name.clone(),
                reason,
            });
        }
    }
    report
        .removed
        .extend(folder.temporary.iter().map(|name| Removal {
            file: name.clone(),
            reason: RemovalReason::Interrupted,
        }));

    if mode == WriteMode::Check {
        return Ok(report);
    }
    if !dir.exists() {
        if let Some(parent) = dir
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty() && !parent.is_dir())
        {
            return Err(WriteError::NoParent {
                dir: dir.to_owned(),
                parent: parent.to_owned(),
            });
        }
        fs::create_dir(dir).map_err(|error| io_error("create", dir, error))?;
    }
    for removal in &report.removed {
        let path = dir.join(&removal.file);
        fs::remove_file(&path).map_err(|error| io_error("remove", &path, error))?;
    }
    for name in &report.changed {
        let path = dir.join(name);
        write_atomically(&path, &generated.files[name])
            .map_err(|error| io_error("write", &path, error))?;
    }
    Ok(report)
}

/// Whether the file holds `text`. A file that differs only in having `\r\n` where the text has
/// `\n` holds it too: that is git checking out a text file on Windows, not a change.
fn same_content(path: &Path, text: &str) -> io::Result<bool> {
    // Before reading it: a file of another size cannot be the same.
    let line_ends = text.bytes().filter(|byte| *byte == b'\n').count();
    let size = fs::metadata(path)?.len();
    let sizes = text.len() as u64..=(text.len() + line_ends) as u64;
    if !sizes.contains(&size) {
        return Ok(false);
    }
    let on_disk = fs::read(path)?;
    if on_disk == text.as_bytes() {
        return Ok(true);
    }
    let mut normalised = Vec::with_capacity(on_disk.len());
    let mut bytes = on_disk.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if !(byte == b'\r' && bytes.peek() == Some(&b'\n')) {
            normalised.push(byte);
        }
    }
    Ok(normalised == text.as_bytes())
}

/// What is in the output folder, as far as it is the generator's.
struct Folder {
    /// The generated files: every `.rs` file that starts with [`GENERATED_MARKER`], whatever it is
    /// called.
    generated: BTreeSet<String>,
    /// Temporary files of earlier runs that were killed while writing a `.rs` file.
    temporary: BTreeSet<String>,
}

impl Folder {
    /// Looks at the folder; it is empty when the folder does not exist yet. An error when it holds
    /// anything that is not the generator's.
    ///
    /// Of each file only the first bytes are read, as many as the marker has.
    fn read(dir: &Path) -> Result<Self, WriteError> {
        let mut folder = Self {
            generated: BTreeSet::new(),
            temporary: BTreeSet::new(),
        };
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(folder),
            Err(error) => return Err(io_error("read the folder", dir, error)),
        };
        let is_rust = |name: &str| {
            Path::new(name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("rs"))
        };
        let mut foreign = BTreeSet::new();
        for entry in entries {
            let entry = entry.map_err(|error| io_error("read the folder", dir, error))?;
            let path = entry.path();
            let name = entry.file_name();
            let is_file = entry
                .file_type()
                .map_err(|error| io_error("read", &path, error))?
                .is_file();
            // A folder, or anything else that is not a plain file, is never ours; nor is a name
            // that is not text.
            let Some(text_name) = name.to_str().filter(|_| is_file) else {
                foreign.insert(name);
                continue;
            };
            if temporary_file_for(text_name).is_some_and(is_rust) {
                folder.temporary.insert(text_name.to_owned());
            } else if is_rust(text_name)
                && starts_with_marker(&path).map_err(|error| io_error("read", &path, error))?
            {
                folder.generated.insert(text_name.to_owned());
            } else {
                foreign.insert(name);
            }
        }
        if foreign.is_empty() {
            return Ok(folder);
        }
        Err(WriteError::NotOurs {
            dir: dir.to_owned(),
            entries: foreign.into_iter().collect(),
        })
    }
}

/// Whether a file starts with [`GENERATED_MARKER`]. Reads no more of it than that.
fn starts_with_marker(path: &Path) -> io::Result<bool> {
    let marker = GENERATED_MARKER.as_bytes();
    let mut start = Vec::with_capacity(marker.len());
    fs::File::open(path)?
        .take(marker.len() as u64)
        .read_to_end(&mut start)?;
    Ok(start == marker)
}
