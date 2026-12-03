//! Scratch directories for the Windows unit tests (from LanRing):
//! `%TEMP%\airring-dev\win-tests-<pid>\<name>`, removed on drop together
//! with the per-process parent once that is empty.

// No unit test needs a scratch directory yet; kept for the next one
// (it is the shared helper of the sibling projects).
#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// A scratch directory, deleted on drop.
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    /// Creates (or empties) the directory `name`.
    pub(crate) fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir()
            .join("airring-dev")
            .join(format!("win-tests-{}", std::process::id()))
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    /// The directory.
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        if let Some(parent) = self.0.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
}
