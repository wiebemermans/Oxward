//! One live window at a time. A second would add a second tray icon, and
//! both would write the same settings and window files.
//!
//! The lock is an exclusive lock on a file. The OS drops it when the process
//! ends, a crash included, so there is no stale lock to clean up.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

pub enum Instance {
    /// Nobody else holds the lock. Keep the file for as long as that should
    /// stay true.
    Only(File),
    /// Another Oxward holds it.
    Another,
}

/// Takes the lock on `path`, creating the file and its folder if need be.
pub fn take(path: &Path) -> io::Result<Instance> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Opened for writing, which locking needs on Windows; what's in it is
    // nothing, so it is neither truncated nor written.
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Instance::Only(file)),
        Err(TryLockError::WouldBlock) => Ok(Instance::Another),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_lock_on_the_same_file_fails_until_the_first_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        // The folder doesn't exist yet.
        let path = dir.path().join("Oxward").join("oxward.lock");

        let first = take(&path).unwrap();
        assert!(matches!(first, Instance::Only(_)));
        assert!(matches!(take(&path).unwrap(), Instance::Another));
        // Still held, however often it's asked.
        assert!(matches!(take(&path).unwrap(), Instance::Another));

        drop(first);
        assert!(matches!(take(&path).unwrap(), Instance::Only(_)));
    }

    #[test]
    fn different_files_do_not_lock_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let _a = take(&dir.path().join("a.lock")).unwrap();
        assert!(matches!(
            take(&dir.path().join("b.lock")).unwrap(),
            Instance::Only(_)
        ));
    }
}
