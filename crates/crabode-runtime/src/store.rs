//! A small persistent store: typed values by key, in one JSON file, for the little state
//! that must survive a restart of the program (a flag, a timestamp).
//!
//! ```no_run
//! use crabode::store::Store;
//! use crabode::Timestamp;
//!
//! # async fn example() -> Result<(), crabode::store::StoreError> {
//! let store = Store::open("automations.json")?;
//!
//! // Each automation gets a view of its own, so that two cannot use one key.
//! let porch = store.scoped("porch_light");
//! if porch.get::<Timestamp>("last_notified")?.is_none() {
//!     // On disk when `set` returns.
//!     porch.set("last_notified", &Timestamp::now()).await?;
//! }
//! porch.set("armed", &true).await?;
//! assert_eq!(porch.get::<bool>("armed")?, Some(true));
//! porch.remove("armed").await?;
//! # Ok(())
//! # }
//! ```
//!
//! A [`Store`] is a handle: cloning it is cheap, every clone and every
//! [scoped view](Store::scoped) reads and writes the same values, from any thread.
//! [`Store::in_memory`] is the same without a file, for tests.
//!
//! # The file
//!
//! One JSON object, a key per value, sorted, indented, readable and editable by hand
//! (while the program is not running):
//!
//! ```json
//! {
//!   "garage/door_left_open": false,
//!   "porch_light/armed": true,
//!   "porch_light/last_notified": "2026-12-01T06:30:00Z"
//! }
//! ```
//!
//! The key of a value in a scoped view is the name of the view, a `/`, and the key. A `/`
//! or a `%` inside a name or a key is written as `%2F` or `%25`, so that any text can be
//! either and no two are ever the same key.
//!
//! The values are held in memory: [`get`](Store::get) reads from there and never touches the
//! file, which is read once, by [`open`](Store::open).
//!
//! # Writing
//!
//! Every [`set`](Store::set) and [`remove`](Store::remove) writes the whole file anew, and
//! the value is on disk when the call returns. The file is replaced atomically: the new
//! content goes to a temporary file next to it (`<name>.tmp`), which is flushed to the disk
//! and then renamed over the old one, and on Unix the directory is flushed too. A crash or
//! a power cut at any point leaves the old file or the new one, never half of one. A
//! temporary file that a crash left behind is ignored, and overwritten by the next write.
//!
//! On Windows the rename replaces the old file in one step as well, but there is no way
//! from here to flush the directory, so the last write before a power cut may be undone
//! (the old file is then back, whole). None of this has been run on Windows.
//!
//! Flushing a file to the disk takes milliseconds, on a slow card more. So the writing is
//! done on Tokio's thread pool for blocking work, and `set` is `async`: the automations
//! keep running while one of them waits for the disk. Writes are done one after the other,
//! each of the whole file. Reading the file in `open` is plain blocking I/O: it is small and it is
//! read once, before anything runs.
//!
//! When a write fails, the error comes back from the `set` that asked for it, and nothing
//! changed: not the file, and not what [`get`](Store::get) returns. (The one exception is
//! the last step, flushing the directory, failing after the new file is in place: the new
//! value is then both in the file and in memory, and the error says that it may not
//! survive a power cut.)
//!
//! # One program per file
//!
//! Two stores on one file would each write what they hold and undo the other's work. To
//! keep that from happening, `open` takes a lock on a file next to the store
//! (`<name>.lock`, empty, left in place): a second `open` of the same file fails with
//! [`StoreError::Locked`], from another program and from this one, until every handle of
//! the first store is dropped. The operating system drops the lock of a program that
//! dies. Where the file system has no locks, the store works without one, and says so in
//! the log.
//!
//! An automation that runs in dry-run mode next to the one it shadows therefore needs a
//! file of its own.
//!
//! # Limits
//!
//! - A value is stored as JSON. What JSON cannot hold is not kept as it is: a NaN becomes
//!   `null`. A floating-point number with many digits may come back from the file differing
//!   in its last digit, unless `serde_json` is built with its `float_roundtrip` feature;
//!   store whole numbers (milliseconds) or text where that matters.
//! - There is no read-modify-write in one step: two tasks that each `get` a counter and
//!   `set` it one higher can count once.
//! - If the path is a symbolic link, the first write replaces the link with a file.
//!
//! A value is kept as JSON, so its type has to be serialisable and, to be read back,
//! deserialisable. Anything else is refused by the compiler (E0277), and the twin keeps a
//! type that is both:
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use crabode::Store;
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, PartialEq, Debug)]
//! struct Visit { count: u32 }
//!
//! let store = Store::in_memory();
//! store.set("visit", &Visit { count: 1 }).await?;
//! assert_eq!(store.get::<Visit>("visit")?, Some(Visit { count: 1 }));
//! # Ok(())
//! # }
//! ```
//!
//! ```compile_fail,E0277
//! # use crabode::Store;
//! struct Visit { count: u32 }
//!
//! # async fn example(store: &Store) {
//! let _ = store.set("visit", &Visit { count: 1 }); // does not compile
//! # }
//! ```
//!
//! ```compile_fail,E0277
//! # use crabode::Store;
//! struct Visit { count: u32 }
//!
//! # fn example(store: &Store) {
//! let _ = store.get::<Visit>("visit"); // does not compile
//! # }
//! ```

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::future::Future;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Why something with a [`Store`] failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// The directory the file is to be in does not exist (or is not a directory). The
    /// store does not create directories.
    #[error(
        "cannot open the store `{}`: the directory `{}` does not exist",
        path.display(),
        directory.display()
    )]
    MissingDirectory {
        /// The file of the store.
        path: PathBuf,
        /// The directory that is missing.
        directory: PathBuf,
    },
    /// Another store has the file open: in another program, or in this one.
    #[error(
        "the store `{}` is in use by another program, or was opened twice by this one",
        path.display()
    )]
    Locked {
        /// The file of the store.
        path: PathBuf,
    },
    /// The file is there and is not a JSON object. It was left as it is: repair it, or move
    /// it away to start with an empty store.
    #[error(
        "the store `{}` cannot be read as a JSON object ({reason}); the file was left as it is",
        path.display()
    )]
    Corrupt {
        /// The file of the store.
        path: PathBuf,
        /// What the JSON parser said, with the line and the column.
        reason: String,
    },
    /// Reading or writing failed.
    #[error("the store `{}`: could not {action}: {reason}", path.display())]
    Io {
        /// The file of the store.
        path: PathBuf,
        /// What was being done, such as `read the file` or `rename the temporary file`.
        action: &'static str,
        /// The kind of the I/O error.
        kind: io::ErrorKind,
        /// The message of the I/O error.
        reason: String,
    },
    /// The value of a key is not what it was asked as. Only this key is affected.
    #[error("the value of `{key}` in the store is not a `{expected}`: {reason}")]
    Decode {
        /// The key, as it is in the file.
        key: String,
        /// The Rust type that was asked for.
        expected: &'static str,
        /// What the decoder said.
        reason: String,
    },
    /// A value cannot be written as JSON (a map whose keys are not text, for one). Nothing
    /// was stored.
    #[error("the value for `{key}` cannot be stored as JSON: {reason}")]
    Encode {
        /// The key, as it would be in the file.
        key: String,
        /// What the encoder said.
        reason: String,
    },
    /// The write was not finished because the Tokio runtime is shutting down. The value may
    /// or may not be in the file.
    #[error(
        "the store `{}`: the write was cut short because the Tokio runtime is shutting down",
        path.display()
    )]
    Stopped {
        /// The file of the store.
        path: PathBuf,
    },
}

impl StoreError {
    fn io(path: &Path, action: &'static str, error: &io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            action,
            kind: error.kind(),
            reason: error.to_string(),
        }
    }
}

/// A file-backed store of typed values by key. See the [module documentation](self).
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode::Store;
///
/// // `Store::open("state.json")` keeps the values in a file; this one lives in memory.
/// let store = Store::in_memory().scoped("porch");
/// store.set("visits", &3_u32).await?;
/// assert_eq!(store.get::<u32>("visits")?, Some(3));
/// assert!(store.remove("visits").await?);
/// assert_eq!(store.get::<u32>("visits")?, None);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct Store {
    inner: Arc<Inner>,
    /// What is put before every key of this view: empty, or the names of its scopes, each
    /// followed by a `/`.
    prefix: String,
}

#[derive(Debug)]
struct Inner {
    /// What `get` reads. With a file, it changes only once the file has the same.
    memory: Mutex<BTreeMap<String, Value>>,
    /// `None`: a store in memory only.
    file: Option<Backing>,
}

#[derive(Debug)]
struct Backing {
    path: PathBuf,
    /// Held from copying the values to replacing them, by one blocking thread at a time.
    writing: Mutex<()>,
    /// The lock on `<name>.lock`, held for as long as the store lives.
    _lock: Option<File>,
}

impl Store {
    /// Opens the store in the file `path`. A file that does not exist is an empty store; it
    /// is created by the first write.
    ///
    /// This reads the file with blocking I/O: it is meant to be called once, when the
    /// program starts.
    ///
    /// # Errors
    ///
    /// - [`MissingDirectory`](StoreError::MissingDirectory) if the directory of `path` does
    ///   not exist.
    /// - [`Locked`](StoreError::Locked) if the file is open in another store.
    /// - [`Corrupt`](StoreError::Corrupt) if the file is not a JSON object. The file is
    ///   never replaced or removed because of that.
    /// - [`Io`](StoreError::Io) if it cannot be read.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let given = path.as_ref();
        // Absolute, so that the store does not move when the working directory does.
        let path = std::path::absolute(given)
            .map_err(|error| StoreError::io(given, "resolve the path", &error))?;
        // The given path too: on Windows `absolute` resolves a trailing `..` (to the parent
        // directory, which then looks like a file name), on Unix it keeps it.
        let names_a_file = given.file_name().is_some() && path.file_name().is_some();
        let Some(directory) = path.parent().filter(|_| names_a_file) else {
            let error = io::Error::new(io::ErrorKind::InvalidInput, "the path names no file");
            return Err(StoreError::io(&path, "open the file", &error));
        };
        if !directory.is_dir() {
            return Err(StoreError::MissingDirectory {
                directory: directory.to_path_buf(),
                path,
            });
        }
        let lock = lock(&path)?;
        let values = match fs::read(&path) {
            Ok(bytes) => parse(&path, &bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(StoreError::io(&path, "read the file", &error)),
        };
        Ok(Self::new(
            values,
            Some(Backing {
                path,
                writing: Mutex::new(()),
                _lock: lock,
            }),
        ))
    }

    /// A store without a file: the same in every way, except that nothing outlives it. For
    /// tests.
    #[must_use]
    pub fn in_memory() -> Self {
        Self::new(BTreeMap::new(), None)
    }

    fn new(values: BTreeMap<String, Value>, file: Option<Backing>) -> Self {
        Self {
            inner: Arc::new(Inner {
                memory: Mutex::new(values),
                file,
            }),
            prefix: String::new(),
        }
    }

    /// A view of this store in which every key belongs to `name`: what is stored through it
    /// cannot collide with a key of the store itself or of a view with another name. Give
    /// each automation its own.
    ///
    /// The view is a handle of the same store, as cheap as a clone. Views nest:
    /// `store.scoped("garage").scoped("door")`. Two views with the same name (of the same
    /// store or view) are the same view.
    #[must_use]
    pub fn scoped(&self, name: &str) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            prefix: format!("{}{}/", self.prefix, escape(name)),
        }
    }

    /// The file of this store. `None` for a store in memory.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.inner.file.as_ref().map(|file| file.path.as_path())
    }

    /// Reads the value of `key` as a `T`. `None` if there is no such key.
    ///
    /// This reads from memory and does not wait.
    ///
    /// # Errors
    ///
    /// [`Decode`](StoreError::Decode) if the value is not a `T`: the key was written as
    /// another type, or the file was edited. The value stays as it is, and every other key
    /// reads as before. (A value of `null` is a value like any other: it is `Some(None)` as
    /// an `Option<T>` and an error as a `bool`.)
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, StoreError> {
        let key = self.key(key);
        let memory = self.inner.memory();
        let Some(value) = memory.get(&key) else {
            return Ok(None);
        };
        match T::deserialize(value) {
            Ok(value) => Ok(Some(value)),
            Err(error) => Err(StoreError::Decode {
                key,
                expected: std::any::type_name::<T>(),
                reason: error.to_string(),
            }),
        }
    }

    /// Whether there is a value for `key`.
    #[must_use]
    pub fn contains(&self, key: &str) -> bool {
        self.inner.memory().contains_key(&self.key(key))
    }

    /// Stores `value` under `key`, in place of what was there. When this returns `Ok`, the
    /// value is on disk.
    ///
    /// Nothing happens until the returned future is polled. It does not borrow `key` or
    /// `value`. If it is dropped after it was polled, the value is stored all the same, in
    /// the file and in memory shortly after.
    ///
    /// Must be polled from within a Tokio runtime (a store in memory needs none).
    ///
    /// # Errors
    ///
    /// - [`Encode`](StoreError::Encode) if the value cannot be written as JSON. Nothing
    ///   changed.
    /// - [`Io`](StoreError::Io) if the file could not be written. Nothing changed: the
    ///   file and [`get`](Self::get) have the old value.
    /// - [`Stopped`](StoreError::Stopped) if the Tokio runtime shut down meanwhile.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, but not undone: once the future was polled, the value is stored all the
    /// same. Dropping it before the first poll stores nothing.
    pub fn set<T: Serialize + ?Sized>(
        &self,
        key: &str,
        value: &T,
    ) -> impl Future<Output = Result<(), StoreError>> + Send + use<T> {
        let key = self.key(key);
        let value = serde_json::to_value(value);
        let inner = Arc::clone(&self.inner);
        async move {
            let value = match value {
                Ok(value) => value,
                Err(error) => {
                    let reason = error.to_string();
                    return Err(StoreError::Encode { key, reason });
                }
            };
            Inner::change(inner, move |values| {
                if values.get(&key) == Some(&value) {
                    return false;
                }
                values.insert(key, value);
                true
            })
            .await
            .map(|_| ())
        }
    }

    /// Removes `key` and its value. Returns whether it was there. When this returns `Ok`,
    /// the file no longer has it.
    ///
    /// Like [`set`](Self::set) in every other way.
    ///
    /// # Errors
    ///
    /// [`Io`](StoreError::Io) and [`Stopped`](StoreError::Stopped), as for
    /// [`set`](Self::set): the key is then still there.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe in the way of [`set`](Self::set): once polled, the removal happens all the same.
    pub fn remove(
        &self,
        key: &str,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send + use<> {
        let key = self.key(key);
        let inner = Arc::clone(&self.inner);
        async move { Inner::change(inner, move |values| values.remove(&key).is_some()).await }
    }

    /// The key as it is in the file.
    fn key(&self, key: &str) -> String {
        format!("{}{}", self.prefix, escape(key))
    }
}

/// A name or a key as a part of a key in the file: without a `/`, which separates the
/// parts.
fn escape(part: &str) -> Cow<'_, str> {
    if part.contains(['/', '%']) {
        Cow::Owned(part.replace('%', "%25").replace('/', "%2F"))
    } else {
        Cow::Borrowed(part)
    }
}

impl Inner {
    /// The values are whole after every statement that changes them, so a panic elsewhere
    /// while they were locked did not break them.
    fn memory(&self) -> MutexGuard<'_, BTreeMap<String, Value>> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the values, and returns what `change` returned: whether it changed anything.
    /// With a file, the new values are written first, and only a write that succeeded
    /// changes what `get` reads: a failure leaves the file and the memory as they were.
    async fn change(
        inner: Arc<Self>,
        change: impl FnOnce(&mut BTreeMap<String, Value>) -> bool + Send + 'static,
    ) -> Result<bool, StoreError> {
        let Some(file) = &inner.file else {
            return Ok(change(&mut inner.memory()));
        };
        // The disk is slow next to everything else here: the write happens on a thread that
        // may block, and is carried through there even if nobody waits for it any more.
        let path = file.path.clone();
        match tokio::task::spawn_blocking(move || inner.change_blocking(change)).await {
            Ok(changed) => changed,
            Err(_) => Err(StoreError::Stopped { path }),
        }
    }

    /// Blocks.
    fn change_blocking(
        &self,
        change: impl FnOnce(&mut BTreeMap<String, Value>) -> bool,
    ) -> Result<bool, StoreError> {
        let Some(file) = &self.file else {
            return Ok(false);
        };
        // One writer at a time, so that nobody changes the values between the copy and the
        // replacement.
        let _writing = file.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut values = self.memory().clone();
        if !change(&mut values) {
            return Ok(false);
        }
        match replace(&file.path, encode(&values).as_bytes(), &|_| Ok(())) {
            Ok(()) => {}
            // The new file is in place and only making that last failed: what is in the file
            // is what is in memory, and the error is still reported.
            Err((action, error)) => {
                if action == Step::FlushDirectory.action() {
                    *self.memory() = values;
                }
                return Err(StoreError::io(&file.path, action, &error));
            }
        }
        *self.memory() = values;
        Ok(true)
    }
}

/// The file's content: the values as an indented JSON object, keys sorted, with a line end
/// after it.
fn encode(values: &BTreeMap<String, Value>) -> String {
    // Built in the order of the keys, so sorted whatever kind of map `serde_json` has.
    let object: serde_json::Map<String, Value> = values
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    format!("{:#}\n", Value::Object(object))
}

fn parse(path: &Path, bytes: &[u8]) -> Result<BTreeMap<String, Value>, StoreError> {
    // An editor on Windows may have put a byte order mark in front.
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    serde_json::from_slice(bytes).map_err(|error| StoreError::Corrupt {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })
}

/// `path` with `suffix` after its file name.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Takes the lock that says a store has `path` open. `None` where the file system has no
/// locks.
fn lock(path: &Path) -> Result<Option<File>, StoreError> {
    let lock_path = beside(path, ".lock");
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|error| StoreError::io(path, "create the lock file", &error))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Err(StoreError::Locked {
            path: path.to_path_buf(),
        }),
        Err(TryLockError::Error(error)) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "the store's file cannot be locked: nothing keeps a second program from using it"
            );
            Ok(None)
        }
    }
}

/// The steps of replacing the file, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Create,
    Write,
    Flush,
    Rename,
    FlushDirectory,
}

impl Step {
    fn action(self) -> &'static str {
        match self {
            Self::Create => "create the temporary file",
            Self::Write => "write the temporary file",
            Self::Flush => "flush the temporary file to the disk",
            Self::Rename => "rename the temporary file over the file",
            Self::FlushDirectory => "flush the directory to the disk",
        }
    }
}

/// Replaces the content of `path` with `content`, so that at every instant, and after a
/// crash at any instant, `path` holds the old content or the new.
///
/// `before` is called before each step and can fail it: the tests use that to stop
/// half-way. On an error, what is called the action is the step that failed.
fn replace(
    path: &Path,
    content: &[u8],
    before: &dyn Fn(Step) -> io::Result<()>,
) -> Result<(), (&'static str, io::Error)> {
    let temporary = beside(path, ".tmp");
    let mut step = Step::Create;
    let mut written = || -> io::Result<()> {
        before(step)?;
        // A file a crash left here is overwritten.
        let mut file = File::create(&temporary)?;
        keep_permissions(path, &file)?;
        step = Step::Write;
        before(step)?;
        file.write_all(content)?;
        step = Step::Flush;
        before(step)?;
        file.sync_all()?;
        // Closed before it is renamed: Windows wants that.
        drop(file);
        step = Step::Rename;
        before(step)?;
        fs::rename(&temporary, path)
    };
    if let Err(error) = written() {
        // The old file is untouched. The half-made one is in the way of nothing, but there
        // is no reason to leave it.
        let _ = fs::remove_file(&temporary);
        return Err((step.action(), error));
    }
    // The new content is in place; what is left is to make the rename itself last.
    step = Step::FlushDirectory;
    before(step)
        .and_then(|()| flush_directory(path))
        .map_err(|error| (step.action(), error))
}

/// Gives the new file the permissions of the old one, if there is one: what replaces a file
/// that only its owner may read is to be no more readable than that.
#[cfg(unix)]
fn keep_permissions(old: &Path, new: &File) -> io::Result<()> {
    match fs::metadata(old) {
        Ok(old) => new.set_permissions(old.permissions()),
        Err(_) => Ok(()),
    }
}

/// On Windows a new file gets its permissions from the directory, as the old one did.
#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps)]
fn keep_permissions(_old: &Path, _new: &File) -> io::Result<()> {
    Ok(())
}

/// Flushes the directory of `path` to the disk, so that a rename in it survives a power
/// cut.
#[cfg(unix)]
fn flush_directory(path: &Path) -> io::Result<()> {
    let Some(directory) = path.parent() else {
        return Ok(());
    };
    match File::open(directory).and_then(|directory| directory.sync_all()) {
        // Some file systems have no such thing for a directory. That is not a failed write.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
            ) =>
        {
            Ok(())
        }
        other => other,
    }
}

/// Windows has no way to flush a directory that the standard library offers.
#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps)]
fn flush_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    use serde_json::json;

    use super::{Step, beside, encode, escape, parse, replace};

    /// A directory of its own for one test, removed afterwards.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!(
                "crabode-runtime-store-unit-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let path = std::env::temp_dir().join(name);
            fs::create_dir_all(&path).expect("a scratch directory");
            Self(path)
        }

        fn file(&self) -> PathBuf {
            self.0.join("store.json")
        }

        /// The names of the files in the directory, sorted.
        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0)
                .expect("the scratch directory")
                .map(|entry| {
                    entry
                        .expect("an entry")
                        .file_name()
                        .into_string()
                        .expect("a name")
                })
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[expect(clippy::unnecessary_wraps)]
    fn never(_: Step) -> io::Result<()> {
        Ok(())
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).expect("the file")
    }

    #[test]
    fn a_part_of_a_key_has_no_slash() {
        assert_eq!(escape("porch_light"), "porch_light");
        assert_eq!(escape(""), "");
        assert_eq!(escape("a/b"), "a%2Fb");
        assert_eq!(escape("50%"), "50%25");
        // Not the same as a `/` that was escaped once.
        assert_eq!(escape("a%2Fb"), "a%252Fb");
        assert_eq!(escape("Küche / Flur"), "Küche %2F Flur");
    }

    #[test]
    fn the_file_is_an_indented_object_with_sorted_keys() {
        let values = [
            ("porch/armed".to_owned(), json!(true)),
            ("attic".to_owned(), json!({"b": 1, "a": [1, 2]})),
        ]
        .into_iter()
        .collect();
        let content = encode(&values);
        assert_eq!(
            content,
            "{\n  \"attic\": {\n    \"a\": [\n      1,\n      2\n    ],\n    \"b\": 1\n  },\n  \"porch/armed\": true\n}\n"
        );
        assert_eq!(
            parse(Path::new("x"), content.as_bytes()).expect("parsed"),
            values
        );
        assert_eq!(encode(&std::collections::BTreeMap::default()), "{}\n");
        // With a byte order mark in front.
        let marked = [b"\xEF\xBB\xBF".as_slice(), content.as_bytes()].concat();
        assert_eq!(parse(Path::new("x"), &marked).expect("parsed"), values);
    }

    #[test]
    fn replacing_creates_and_then_replaces_the_file() {
        let scratch = Scratch::new();
        let path = scratch.file();
        replace(&path, b"one\n", &never).expect("created");
        assert_eq!(read(&path), "one\n");
        replace(&path, b"two\n", &never).expect("replaced");
        assert_eq!(read(&path), "two\n");
        // A shorter content leaves nothing of the longer one.
        replace(&path, b"3", &never).expect("replaced");
        assert_eq!(read(&path), "3");
        assert_eq!(scratch.names(), ["store.json"]);
    }

    #[test]
    fn a_failure_at_any_step_before_the_rename_leaves_the_old_file() {
        for failing in [Step::Create, Step::Write, Step::Flush, Step::Rename] {
            let scratch = Scratch::new();
            let path = scratch.file();
            replace(&path, b"old\n", &never).expect("created");

            let fail = |step: Step| {
                if step == failing {
                    Err(io::Error::other("the disk is full"))
                } else {
                    Ok(())
                }
            };
            let (action, error) = replace(&path, b"new\n", &fail).expect_err("it fails");
            assert_eq!(action, failing.action());
            assert_eq!(error.to_string(), "the disk is full");
            assert_eq!(read(&path), "old\n", "after a failure at {failing:?}");
            // Nothing is left of the attempt.
            assert_eq!(
                scratch.names(),
                ["store.json"],
                "after a failure at {failing:?}"
            );

            // And the next write goes through.
            replace(&path, b"new\n", &never).expect("replaced");
            assert_eq!(read(&path), "new\n");
        }
    }

    #[test]
    fn a_failure_before_the_first_write_leaves_no_file() {
        let scratch = Scratch::new();
        let path = scratch.file();
        let fail = |step: Step| match step {
            Step::Flush => Err(io::Error::other("the disk is gone")),
            _ => Ok(()),
        };
        replace(&path, b"new\n", &fail).expect_err("it fails");
        assert_eq!(scratch.names(), [] as [String; 0]);
    }

    #[test]
    fn a_failure_after_the_rename_is_an_error_with_the_new_content_in_place() {
        let scratch = Scratch::new();
        let path = scratch.file();
        replace(&path, b"old\n", &never).expect("created");
        let fail = |step: Step| match step {
            Step::FlushDirectory => Err(io::Error::other("the disk is gone")),
            _ => Ok(()),
        };
        // Not durable for certain, so not a success; but nothing is half-written.
        let (action, _) = replace(&path, b"new\n", &fail).expect_err("it fails");
        assert_eq!(action, "flush the directory to the disk");
        assert_eq!(read(&path), "new\n");
        assert_eq!(scratch.names(), ["store.json"]);
    }

    #[test]
    fn what_a_crash_left_in_the_temporary_file_is_overwritten() {
        let scratch = Scratch::new();
        let path = scratch.file();
        replace(&path, b"old\n", &never).expect("created");
        // A crash between writing and renaming: half of a longer content.
        fs::write(beside(&path, ".tmp"), b"{\"half\": \"of a much longer con").expect("written");

        replace(&path, b"new\n", &never).expect("replaced");
        assert_eq!(read(&path), "new\n");
        assert_eq!(scratch.names(), ["store.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_new_file_is_as_private_as_the_old_one() {
        use std::os::unix::fs::PermissionsExt;

        let scratch = Scratch::new();
        let path = scratch.file();
        replace(&path, b"old\n", &never).expect("created");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("set");
        replace(&path, b"new\n", &never).expect("replaced");
        let mode = fs::metadata(&path).expect("the file").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn the_files_beside_the_store_are_named_after_it() {
        assert_eq!(
            beside(Path::new("/data/store.json"), ".tmp"),
            Path::new("/data/store.json.tmp")
        );
        assert_eq!(
            beside(Path::new("/data/store"), ".lock"),
            Path::new("/data/store.lock")
        );
    }
}
