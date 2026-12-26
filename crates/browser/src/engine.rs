//! One running Chromium, with no window of its own.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{Value, json};

use crate::cdp::{Connection, Trouble};
use crate::page::{Page, Signals, Viewport};
use crate::pipe;

/// A running browser. It ends when this is dropped.
pub struct Engine {
    pub(crate) connection: Arc<Connection>,
    /// Every open page, by the browser's id for it.
    pages: Mutex<Vec<Weak<Page>>>,
    child: Mutex<Option<Child>>,
    /// Chromium's last error output, for explaining why it didn't start.
    errors: Arc<Mutex<String>>,
    ended: Arc<AtomicBool>,
    folder: PathBuf,
    /// The most pixels a page can have for each of its points.
    scale: f64,
}

/// Pages that share sign-ins. Everything in it is in memory, and forgotten
/// when the browser ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jar(pub(crate) String);

impl Engine {
    /// Starts `program`. It keeps what it needs while running in `folder`,
    /// which is emptied first and removed at the end. Blocking.
    pub fn start(program: &Path, folder: &Path, scale: f64) -> Result<Arc<Self>, String> {
        let _ = std::fs::remove_dir_all(folder);
        std::fs::create_dir_all(folder)
            .map_err(|error| format!("{}: {error}", folder.display()))?;
        let scale = scale.clamp(1., 4.);
        let mut args: Vec<String> = [
            "--no-first-run",
            "--no-default-browser-check",
            // It talks to the sites it is sent to, and to nobody else.
            "--disable-background-networking",
            "--disable-breakpad",
            "--disable-client-side-phishing-detection",
            "--disable-component-update",
            "--disable-default-apps",
            "--disable-domain-reliability",
            "--disable-sync",
            "--metrics-recording-only",
            "--no-pings",
            "--password-store=basic",
            "--use-mock-keychain",
            "--disable-features=AutofillServerCommunication,MediaRouter,OptimizationHints,Translate",
            // Pages in other tabs go on working.
            "--disable-backgrounding-occluded-windows",
            "--disable-renderer-backgrounding",
        ]
        .map(str::to_owned)
        .into();
        args.push(format!("--force-device-scale-factor={scale}"));
        args.push(format!("--user-data-dir={}", folder.display()));
        let started = pipe::start(program, &args)
            .map_err(|error| format!("Couldn't start the browser: {error}"))?;
        let errors = started.errors.clone();
        let ended = Arc::new(AtomicBool::new(false));
        let engine = Arc::new_cyclic(|engine: &Weak<Self>| {
            let (engine, over) = (engine.clone(), ended.clone());
            let connection = Connection::open(started.commands, started.events, move || {
                over.store(true, Ordering::Release);
                if let Some(engine) = engine.upgrade() {
                    engine.all_gone();
                }
            });
            Self {
                connection,
                pages: Mutex::default(),
                child: Mutex::new(Some(started.child)),
                errors,
                ended,
                folder: folder.to_path_buf(),
                scale,
            }
        });
        let hears = Arc::downgrade(&engine);
        engine.connection.listen(
            "",
            Arc::new(move |event, about| {
                if let Some(engine) = hears.upgrade() {
                    engine.hear(event, about);
                }
            }),
        );
        let ready = smol::block_on(async {
            engine.ask("Browser.getVersion", json!({})).await?;
            engine
                .ask("Target.setDiscoverTargets", json!({ "discover": true }))
                .await
        });
        match ready {
            Ok(_) => Ok(engine),
            Err(error) => {
                let details = last_errors(&engine.errors, &engine.child);
                Err(start_failure(&error, &details))
            }
        }
    }

    /// Whether it stopped, by itself or by accident.
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    /// The most pixels a page can have for each of its points.
    pub fn scale(&self) -> f64 {
        self.scale
    }

    pub(crate) async fn ask(&self, method: &str, params: Value) -> Result<Value, Trouble> {
        self.connection.ask("", method, params).await
    }

    /// A new jar, with nobody signed in anywhere.
    pub async fn jar(&self) -> Result<Jar, Trouble> {
        let made = self
            .ask(
                "Target.createBrowserContext",
                json!({ "disposeOnDetach": true }),
            )
            .await?;
        let jar = made["browserContextId"].as_str().unwrap_or_default();
        // Nothing is saved to the user's folders.
        self.ask(
            "Browser.setDownloadBehavior",
            json!({ "behavior": "deny", "browserContextId": jar, "eventsEnabled": true }),
        )
        .await?;
        Ok(Jar(jar.to_owned()))
    }

    /// Opens an empty page in `jar`.
    pub async fn open(
        self: &Arc<Self>,
        jar: &Jar,
        viewport: Viewport,
    ) -> Result<(Arc<Page>, Signals), Trouble> {
        let made = self
            .ask(
                "Target.createTarget",
                json!({ "url": crate::address::BLANK, "browserContextId": jar.0 }),
            )
            .await?;
        let target = made["targetId"].as_str().unwrap_or_default();
        Page::attach(self, target, viewport).await
    }

    pub(crate) fn remember(&self, page: &Arc<Page>) {
        let mut pages = self.pages.lock();
        pages.retain(|page| page.strong_count() > 0);
        pages.push(Arc::downgrade(page));
    }

    fn page(&self, target: &str) -> Option<Arc<Page>> {
        self.pages
            .lock()
            .iter()
            .filter_map(Weak::upgrade)
            .find(|page| page.target() == target)
    }

    /// What the browser itself says, on the thread that reads the pipe.
    fn hear(self: &Arc<Self>, event: &str, about: &Value) {
        let info = &about["targetInfo"];
        match event {
            "Target.targetCreated" => {
                // A page opened another one, as a link to a new tab does.
                let opener = info["openerId"].as_str().and_then(|id| self.page(id));
                if let (Some(opener), "page", Some(target)) = (
                    opener,
                    info["type"].as_str().unwrap_or_default(),
                    info["targetId"].as_str(),
                ) {
                    opener.opening.fetch_add(1, Ordering::AcqRel);
                    let (engine, target) = (self.clone(), target.to_owned());
                    smol::spawn(async move { opener.opened(&engine, &target).await }).detach();
                }
            }
            "Target.targetInfoChanged" => {
                if let Some(page) = info["targetId"].as_str().and_then(|id| self.page(id)) {
                    page.titled(info["title"].as_str().unwrap_or_default());
                }
            }
            "Target.targetDestroyed" => {
                if let Some(page) = about["targetId"].as_str().and_then(|id| self.page(id)) {
                    page.gone();
                }
            }
            _ => {}
        }
    }

    fn all_gone(&self) {
        let pages: Vec<_> = self.pages.lock().drain(..).collect();
        for page in pages.iter().filter_map(Weak::upgrade) {
            page.gone();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Chromium ends when its pipe closes; the wait is not for the UI.
        self.connection.close();
        let (child, folder) = (self.child.lock().take(), self.folder.clone());
        let clean_up = move || {
            if let Some(mut child) = child {
                let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
                while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < until {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                if matches!(child.try_wait(), Ok(None)) {
                    host::process::kill_tree(&mut child);
                }
            }
            let _ = std::fs::remove_dir_all(folder);
        };
        let _ = std::thread::Builder::new()
            .name("openae-browser-end".to_owned())
            .spawn(clean_up);
    }
}

/// Waits briefly for Chromium's error stream to arrive and gives what it had
/// to say.
fn last_errors(errors: &Mutex<String>, child: &Mutex<Option<Child>>) -> String {
    let until = Instant::now() + Duration::from_millis(400);
    loop {
        let text = errors.lock().trim().to_owned();
        if !text.is_empty() {
            return text;
        }
        let exited = child
            .lock()
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten())
            .is_some();
        if exited || Instant::now() >= until {
            // Let the reader thread finish its last chunk after the exit.
            std::thread::sleep(Duration::from_millis(30));
            return errors.lock().trim().to_owned();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The reason a start failed, with Chromium's own words when it gave any and
/// advice for the AppArmor restriction on Ubuntu.
fn start_failure(error: &Trouble, details: &str) -> String {
    let lower = details.to_ascii_lowercase();
    if lower.contains("no usable sandbox") || lower.contains("apparmor") {
        return "Couldn't start the browser: Chromium's sandbox was blocked by this computer. \
                On Ubuntu 23.10 and newer, AppArmor blocks downloaded browsers until the \
                openAE Chromium profile is installed; run `./build-linux.sh --install` and \
                try again."
            .to_owned();
    }
    let message = format!("Couldn't start the browser: {error}");
    let detail = details
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty());
    match detail {
        Some(line) => {
            let line: String = line.chars().take(300).collect();
            format!("{message} ({line})")
        }
        None => message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocked_sandbox_names_the_apparmor_fix() {
        let error = Trouble::Gone;
        let said = start_failure(
            &error,
            "FATAL:zygote_host_impl_linux.cc:145] No usable sandbox! If you are running on Ubuntu ...",
        );
        assert!(said.contains("AppArmor"), "{said}");
        assert!(said.contains("--install"), "{said}");
        assert!(!said.contains("No usable sandbox"), "{said}");
    }

    #[test]
    fn other_start_failures_keep_the_last_error_line() {
        let said = start_failure(&Trouble::Gone, "first line\nfatal: something specific\n");
        assert_eq!(
            said,
            "Couldn't start the browser: the browser stopped (fatal: something specific)"
        );
        assert_eq!(
            start_failure(&Trouble::Gone, ""),
            "Couldn't start the browser: the browser stopped"
        );
    }
}
