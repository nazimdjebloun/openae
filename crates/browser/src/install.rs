//! Getting Chromium: one exact build, from Google's own "Chrome for Testing"
//! downloads, kept only when its contents are the ones expected here.

use std::fs::File;
use std::io::{BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest as _, Sha256};

/// The build openAE uses. A new one comes with new sizes and checksums
/// below.
pub const VERSION: &str = "159.0.8154.112";

/// The download for one kind of computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Build {
    platform: &'static str,
    /// How much is downloaded, in bytes.
    pub size: u64,
    sha256: &'static str,
}

const BUILDS: [(&str, &str, Build); 6] = [
    (
        "linux",
        "aarch64",
        Build {
            platform: "linux-arm64",
            size: 130_065_932,
            sha256: "c9133d3f2ab193c266b6b5611e65d30813c8168896e15d00440df4030757bd00",
        },
    ),
    (
        "linux",
        "x86_64",
        Build {
            platform: "linux64",
            size: 131_970_436,
            sha256: "698e182d4e1144476a76e1453057a7cd8b4a5532270ff8813942df620b02a802",
        },
    ),
    (
        "macos",
        "aarch64",
        Build {
            platform: "mac-arm64",
            size: 105_866_992,
            sha256: "8f64b835cbc04ab0a6f6cf014fcf5b1acd97bc386045e96d5e3d8fddc9714a54",
        },
    ),
    (
        "macos",
        "x86_64",
        Build {
            platform: "mac-x64",
            size: 112_225_692,
            sha256: "07deeee4d25bd2e561f7c5c215dd777e0d691f2088956f73d473323a8d3075a8",
        },
    ),
    (
        "windows",
        "x86_64",
        Build {
            platform: "win64",
            size: 130_120_919,
            sha256: "7ad3b156ffc0c19e6cb6ecb2767c00b4d97496425d1792688e1a98bed58e8ccd",
        },
    ),
    // Windows on ARM runs programs made for x64.
    (
        "windows",
        "aarch64",
        Build {
            platform: "win64",
            size: 130_120_919,
            sha256: "7ad3b156ffc0c19e6cb6ecb2767c00b4d97496425d1792688e1a98bed58e8ccd",
        },
    ),
];

/// The build for this computer.
pub fn build() -> Option<Build> {
    BUILDS
        .iter()
        .find(|(system, chip, _)| {
            *system == std::env::consts::OS && *chip == std::env::consts::ARCH
        })
        .map(|(.., build)| *build)
}

impl Build {
    fn address(&self) -> String {
        let platform = self.platform;
        format!(
            "https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/{platform}/chrome-headless-shell-{platform}.zip"
        )
    }

    fn program(&self, folder: &Path) -> PathBuf {
        folder
            .join(VERSION)
            .join(format!("chrome-headless-shell-{}", self.platform))
            .join(format!(
                "chrome-headless-shell{}",
                std::env::consts::EXE_SUFFIX
            ))
    }
}

/// Chromium's program in `folder`, when it was installed there.
pub fn installed(folder: &Path) -> Option<PathBuf> {
    let program = build()?.program(folder);
    program.is_file().then_some(program)
}

/// Downloads Chromium into `folder` and gives its program. `progress` hears
/// how many bytes have come. Setting `stop` ends it early. Blocking.
pub fn install(
    folder: &Path,
    stop: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<PathBuf, String> {
    let build = build().ok_or("There is no Chromium for this kind of computer.")?;
    if let Some(program) = installed(folder) {
        return Ok(program);
    }
    let failed = |what: &str, error: &dyn std::fmt::Display| format!("{what}: {error}");
    std::fs::create_dir_all(folder)
        .map_err(|error| failed("Couldn't make the browser's folder", &error))?;
    let archive = folder.join(format!("{VERSION}.zip"));
    let unpacked = folder.join(format!("{VERSION}.new"));
    let result = download(&build, &archive, stop, progress).and_then(|()| {
        let _ = std::fs::remove_dir_all(&unpacked);
        unpack(&archive, &unpacked)
            .map_err(|error| failed("Couldn't unpack the browser", &error))?;
        let done = folder.join(VERSION);
        let _ = std::fs::remove_dir_all(&done);
        std::fs::rename(&unpacked, &done)
            .map_err(|error| failed("Couldn't put the browser in place", &error))
    });
    let _ = std::fs::remove_file(&archive);
    if let Err(error) = result {
        let _ = std::fs::remove_dir_all(&unpacked);
        return Err(error);
    }
    remove_older(folder);
    installed(folder).ok_or_else(|| "The download has no browser in it.".to_owned())
}

fn download(
    build: &Build,
    archive: &Path,
    stop: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<(), String> {
    let failed = |error: &dyn std::fmt::Display| format!("Couldn't download the browser: {error}");
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .build()
        .into();
    let mut answer = agent
        .get(build.address())
        .header("User-Agent", "openAE")
        .call()
        .map_err(|error| failed(&error))?;
    let mut from = answer.body_mut().with_config().limit(build.size).reader();
    let mut file = File::create(archive).map_err(|error| failed(&error))?;
    let mut hash = Sha256::new();
    let mut chunk = vec![0; 1 << 18];
    let mut got = 0;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err("The download was stopped.".to_owned());
        }
        let count = from.read(&mut chunk).map_err(|error| failed(&error))?;
        if count == 0 {
            break;
        }
        hash.update(&chunk[..count]);
        file.write_all(&chunk[..count])
            .map_err(|error| failed(&error))?;
        got += count as u64;
        progress(got);
    }
    file.flush().map_err(|error| failed(&error))?;
    let sum: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if got == build.size && sum == build.sha256 {
        Ok(())
    } else {
        Err("The download isn't the browser openAE expects, so it was thrown away.".to_owned())
    }
}

fn unpack(archive: &Path, into: &Path) -> Result<(), zip::result::ZipError> {
    // Keeps to `into`, and keeps which files are programs.
    zip::ZipArchive::new(BufReader::new(File::open(archive)?))?.extract(into)
}

/// Removes every build in `folder`. One that is just ending is waited for.
/// Blocking.
pub fn remove(folder: &Path) -> std::io::Result<()> {
    let mut tries = 20;
    loop {
        match std::fs::remove_dir_all(folder) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) if tries > 0 => {
                tries -= 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            done => return done,
        }
    }
}

/// Removes the builds earlier versions of openAE used.
fn remove_older(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let is_build = name.starts_with(|ch: char| ch.is_ascii_digit());
        if is_build && name != VERSION && entry.path().is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}
