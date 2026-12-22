//! Telling whether another running openAE uses the same data.
//!
//! Every running openAE holds a shared lock on one file. The first one can take
//! it exclusively for a moment, which proves nobody else is running; the
//! system drops the lock when a process ends, however it ends, so a crash
//! leaves nothing stale behind.

use std::fs::{File, OpenOptions};
use std::path::Path;

/// This process's claim on the data beside `path`; dropping it ends it.
#[derive(Debug)]
pub struct Claim {
    _file: File,
    first: bool,
}

impl Claim {
    /// Claims the lock file at `path`, creating it when needed.
    pub fn take(path: &Path) -> std::io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        let first = file.try_lock().is_ok();
        if first {
            file.unlock()?;
        }
        // Shared from here on, so later processes see that someone is
        // running. Only the moment above is ever exclusive.
        file.lock_shared()?;
        Ok(Self { _file: file, first })
    }

    /// Whether no other process held a claim when this one was taken.
    pub fn is_first(&self) -> bool {
        self.first
    }
}

#[cfg(test)]
mod tests {
    use assert_fs::TempDir;

    use super::Claim;

    #[test]
    fn only_the_first_claim_is_first_until_all_are_gone() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = TempDir::new()?;
        let path = dir.path().join("openae.lock");
        let one = Claim::take(&path)?;
        let two = Claim::take(&path)?;
        assert!(one.is_first());
        assert!(!two.is_first());
        drop(one);
        assert!(!Claim::take(&path)?.is_first());
        drop(two);
        assert!(Claim::take(&path)?.is_first());
        Ok(())
    }
}
