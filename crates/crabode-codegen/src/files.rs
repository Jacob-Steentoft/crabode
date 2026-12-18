//! Reading and writing the files the crate makes: whole, or not at all.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

/// Writes a file so that it is either the old one or the complete new one, also when the write fails
/// halfway: the text goes to a temporary file in the same directory, which then takes the place of
/// `path`.
pub(crate) fn write_atomically(path: &Path, text: &str) -> io::Result<()> {
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "this is not the name of a file",
        )
    })?;
    // `temporary_file_for` knows this pattern.
    let mut temporary_name = OsString::from(".");
    temporary_name.push(file_name);
    temporary_name.push(format!(".{}.tmp", std::process::id()));
    let temporary = path.with_file_name(temporary_name);

    let write = || {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(text.as_bytes())?;
        // On disk before the rename, so that a crash cannot leave an empty file under the real name.
        file.sync_all()
    };
    write()
        .and_then(|()| fs::rename(&temporary, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&temporary);
        })
}

/// The name of the file that a temporary file of [`write_atomically`] was meant to become, if `name`
/// is the name of such a file: `.entities.rs.1234.tmp` is one for `entities.rs`. A run that is killed
/// at the wrong moment leaves one behind, possibly empty.
pub(crate) fn temporary_file_for(name: &str) -> Option<&str> {
    let (target, process_id) = name
        .strip_prefix('.')?
        .strip_suffix(".tmp")?
        .rsplit_once('.')?;
    let is_process_id = !process_id.is_empty() && process_id.bytes().all(|b| b.is_ascii_digit());
    (is_process_id && !target.is_empty()).then_some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_temporary_file_names_the_file_it_was_for() {
        assert_eq!(
            temporary_file_for(".entities.rs.1234.tmp"),
            Some("entities.rs")
        );
        assert_eq!(temporary_file_for(".a.b.rs.7.tmp"), Some("a.b.rs"));
        for name in [
            "entities.rs",
            ".entities.rs.tmp",
            ".entities.rs.12a.tmp",
            "..1.tmp",
            ".entities.rs.1234",
        ] {
            assert_eq!(temporary_file_for(name), None, "{name}");
        }
    }
}
