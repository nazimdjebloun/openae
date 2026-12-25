//! Which programs have something in a folder open, so that the user can be
//! told what keeps it from being deleted.
//!
//! Only Windows refuses that. Elsewhere a folder goes whoever uses it, and
//! nobody is named.

use std::collections::BTreeSet;
use std::path::Path;

/// A program that has something open.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Holder {
    /// What it is called: `node.exe`.
    pub name: String,
    /// Its process.
    pub pid: u32,
}

/// The programs that keep the folder at `folder` from being deleted: they have
/// something in it open, or work in it. Blocking, and looks no longer than a few seconds: of a very
/// large folder it may miss some.
pub fn of_folder(folder: &Path) -> Vec<Holder> {
    let found: BTreeSet<Holder> = system::users_of(folder)
        .into_iter()
        .map(|pid| Holder {
            name: system::name_of(pid).unwrap_or_else(|| format!("process {pid}")),
            pid,
        })
        .collect();
    found.into_iter().collect()
}

/// The names of `holders`, each once: `node.exe and cargo.exe`. `None` when
/// there are none.
pub fn names(holders: &[Holder]) -> Option<String> {
    let names: BTreeSet<&str> = holders.iter().map(|one| one.name.as_str()).collect();
    let names: Vec<&str> = names.into_iter().collect();
    match names.as_slice() {
        [] => None,
        [one] => Some((*one).to_owned()),
        [some @ .., last] => Some(format!("{} and {last}", some.join(", "))),
    }
}

#[cfg(windows)]
mod system {
    use std::collections::BTreeSet;
    use std::ffi::c_void;
    use std::fs::{self, OpenOptions};
    use std::os::windows::ffi::OsStringExt as _;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    /// `DELETE`: asking for the right to delete it, without doing so.
    const TO_DELETE: u32 = 0x0001_0000;
    /// How long is looked for them.
    const LONGEST: Duration = Duration::from_secs(4);
    /// `FILE_READ_ATTRIBUTES`: asking about a file, without using it.
    const ONLY_ASK: u32 = 0x80;
    /// `FILE_FLAG_BACKUP_SEMANTICS`, for folders, and
    /// `FILE_FLAG_OPEN_REPARSE_POINT`, to stay at a link.
    const FOLDERS_TOO: u32 = 0x0200_0000 | 0x0020_0000;
    /// `FileProcessIdsUsingFileInformation`.
    const PROCESSES_USING: u32 = 47;
    /// `PROCESS_QUERY_LIMITED_INFORMATION`.
    const ONLY_NAME: u32 = 0x1000;

    #[repr(C)]
    struct IoStatus {
        status: usize,
        written: usize,
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationFile(
            file: *mut c_void,
            io: *mut IoStatus,
            into: *mut c_void,
            length: u32,
            class: u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn QueryFullProcessImageNameW(
            process: *mut c_void,
            flags: u32,
            name: *mut u16,
            length: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    pub(super) fn users_of(folder: &Path) -> BTreeSet<u32> {
        let until = Instant::now() + LONGEST;
        let mut users = BTreeSet::new();
        let mut folders = vec![folder.to_path_buf()];
        // A program that works in a folder has that one open, so folders are
        // looked at before the files in them.
        let mut files: Vec<PathBuf> = Vec::new();
        while let Some(dir) = folders.pop() {
            if refuses_to_go(&dir) {
                users.extend(using(&dir));
            }
            for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => folders.push(entry.path()),
                    Ok(kind) if kind.is_file() => files.push(entry.path()),
                    _ => {}
                }
            }
            if Instant::now() > until {
                return users;
            }
        }
        for file in files {
            users.extend(using(&file));
            if Instant::now() > until {
                break;
            }
        }
        users
    }

    /// Whether somebody has the folder open in a way that keeps it. Programs
    /// that only watch it let it go, and are in nobody's way. A file says so
    /// only when it is deleted: a program that runs can be opened like this.
    fn refuses_to_go(dir: &Path) -> bool {
        OpenOptions::new()
            .access_mode(TO_DELETE)
            .share_mode(7)
            .custom_flags(FOLDERS_TOO)
            .open(dir)
            .is_err()
    }

    /// The processes that have the file or folder at `path` open.
    fn using(path: &Path) -> Vec<u32> {
        /// Room for a count and some hundred processes.
        const ROOM: usize = 512;
        let opened = OpenOptions::new()
            .access_mode(ONLY_ASK)
            .share_mode(7)
            .custom_flags(FOLDERS_TOO)
            .open(path);
        let Ok(file) = opened else {
            return Vec::new();
        };
        let mut found = [0_usize; ROOM];
        let mut io = IoStatus {
            status: 0,
            written: 0,
        };
        // SAFETY: the handle is open for the whole call, and `found` and `io`
        // are ours to write in, `found` at least as long as is said.
        let status = unsafe {
            NtQueryInformationFile(
                file.as_raw_handle(),
                &raw mut io,
                found.as_mut_ptr().cast(),
                u32::try_from(size_of_val(&found)).unwrap_or(0),
                PROCESSES_USING,
            )
        };
        if status < 0 {
            return Vec::new();
        }
        // The count is 32 bits wide, the ids after it as wide as a pointer.
        let count = (found[0] & 0xffff_ffff).min(ROOM - 1);
        let own = std::process::id();
        found[1..=count]
            .iter()
            .filter_map(|pid| u32::try_from(*pid).ok())
            // This one asks, and so has it open as well.
            .filter(|pid| *pid != own)
            .collect()
    }

    pub(super) fn name_of(pid: u32) -> Option<String> {
        // SAFETY: takes plain numbers and gives a handle or null.
        let process = unsafe { OpenProcess(ONLY_NAME, 0, pid) };
        if process.is_null() {
            return None;
        }
        let mut name = [0_u16; 1024];
        let mut length = u32::try_from(name.len()).unwrap_or(0);
        // SAFETY: the handle is open, and `name` is as long as `length` says.
        let known =
            unsafe { QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &raw mut length) };
        // SAFETY: the handle was opened above and isn't used after this.
        unsafe { CloseHandle(process) };
        if known == 0 {
            return None;
        }
        let length = usize::try_from(length).unwrap_or(0).min(name.len());
        let path = PathBuf::from(std::ffi::OsString::from_wide(&name[..length]));
        Some(path.file_name()?.to_string_lossy().into_owned())
    }
}

#[cfg(not(windows))]
mod system {
    use std::collections::BTreeSet;
    use std::path::Path;

    pub(super) fn users_of(_: &Path) -> BTreeSet<u32> {
        BTreeSet::new()
    }

    pub(super) fn name_of(_: u32) -> Option<String> {
        None
    }
}
