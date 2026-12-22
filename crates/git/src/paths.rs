//! Path spelling shared by the git readers: a work tree root spelled the way
//! the caller spells paths under it, so joined paths match the caller's
//! paths even when the OS would normalize its own copy differently.

use std::path::{Path, PathBuf};

/// The work tree spelled the way `root` spells it, so joined paths match the
/// paths the file tree uses even if gix normalized its own copy.
pub fn repo_base(workdir: &Path, root: &Path) -> PathBuf {
    if root.starts_with(workdir) {
        return workdir.to_path_buf();
    }
    let (Ok(real_workdir), Ok(real_root)) = (workdir.canonicalize(), root.canonicalize()) else {
        return workdir.to_path_buf();
    };
    match real_root.strip_prefix(&real_workdir) {
        Ok(below) => {
            let mut base = root.to_path_buf();
            for _ in below.components() {
                base.pop();
            }
            base
        }
        Err(_) => workdir.to_path_buf(),
    }
}
