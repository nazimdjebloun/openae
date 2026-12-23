use super::*;
use crate::agent_tools::TabLink;

/// The display name of the provider a handoff targets.
pub(super) fn destination_label(provider_id: &str) -> String {
    HarnessKind::from_id(provider_id)
        .map(|kind| kind.label().to_owned())
        .unwrap_or_else(|| provider_id.to_owned())
}

/// A file or folder riding along with the next message: its chip, and the
/// line that tells the agent about it.
#[derive(Clone)]
pub(crate) struct Attached {
    pub(super) chip: chat_ui::composer::Attachment,
    pub(super) line: String,
    /// The open tab it is, when it isn't a file.
    pub(super) tab: Option<TabLink>,
}

impl Attached {
    /// The chip for a path just picked, before the disk was asked about it.
    pub(crate) fn named(path: std::path::PathBuf) -> Self {
        use chat_ui::composer::{Attachment, AttachmentKind};
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        Self {
            line: format!("- {}", path.display()),
            tab: None,
            chip: Attachment {
                name: name.into(),
                detail: SharedString::default(),
                kind: AttachmentKind::from_path(&path),
                path,
            },
        }
    }

    /// What its chip says.
    pub(crate) fn name(&self) -> &str {
        &self.chip.name
    }

    /// The file or folder it is, unless it is an open tab.
    pub(crate) fn file(&self) -> Option<&std::path::Path> {
        self.tab.is_none().then_some(&*self.chip.path)
    }

    /// The chip for an open tab of the project at `root`, which `link` names.
    /// `None` when it isn't open there.
    pub(super) fn tab(link: TabLink, root: &std::path::Path, cx: &App) -> Option<Self> {
        use chat_ui::composer::{Attachment, AttachmentKind};
        let tab = link.open_tab(root, cx)?;
        let kind = if tab.page {
            AttachmentKind::Page
        } else {
            AttachmentKind::Terminal
        };
        let detail = if tab.signed_in {
            "Page, with your sign-ins"
        } else {
            kind.label()
        };
        Some(Self {
            line: chat_ui::sent::tab_line(&tab.handle, kind, &tab.name),
            chip: Attachment {
                path: link.to_string().into(),
                name: tab.name.into(),
                detail: detail.into(),
                kind,
            },
            tab: Some(link),
        })
    }

    /// [`Self::named`] with its size, or for a folder what is inside: the
    /// line then lists its first files. Reads the disk.
    pub(super) fn read(path: std::path::PathBuf) -> Self {
        use chat_ui::composer::AttachmentKind;
        let mut this = Self::named(path);
        let path = &this.chip.path;
        if path.is_dir() {
            let folder = Folder::walk(path);
            let count = folder.count();
            this.chip.kind = AttachmentKind::Folder;
            this.chip.detail = format!("{count} files · {}", human_size(folder.bytes)).into();
            this.line = format!("- {} (folder, {count} files total)", path.display());
            for file in folder.files.iter().take(LISTED) {
                this.line.push_str(&format!("\n  - {}", file.display()));
            }
            let rest = folder.files.len().saturating_sub(LISTED);
            if rest > 0 {
                this.line.push_str(&format!("\n  - …and {rest} more"));
            }
        } else {
            let bytes = std::fs::metadata(path).map_or(0, |meta| meta.len());
            this.chip.detail = human_size(bytes).into();
            this.line = format!(
                "- {} ({}, {})",
                path.display(),
                this.chip.kind.label(),
                this.chip.detail
            );
        }
        this
    }
}

/// Files of an attached folder named to the agent.
const LISTED: usize = 50;
/// Files counted, and folders looked into, at most.
const WALKED: usize = 1000;

/// What an attached folder holds, up to [`WALKED`] files.
struct Folder {
    files: Vec<std::path::PathBuf>,
    bytes: u64,
    /// There was more than was walked.
    more: bool,
}

impl Folder {
    fn walk(root: &std::path::Path) -> Self {
        let mut this = Self {
            files: Vec::new(),
            bytes: 0,
            more: false,
        };
        let mut folders = 0usize;
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            folders += 1;
            if folders > WALKED {
                this.more = true;
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                // Links and junctions aren't followed: one can lead back up.
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    stack.push(entry.path());
                } else if this.files.len() == WALKED {
                    this.more = true;
                } else {
                    this.bytes += entry.metadata().map_or(0, |meta| meta.len());
                    this.files.push(entry.path());
                }
            }
            if this.more {
                break;
            }
        }
        this.files.sort();
        this
    }

    /// `12`, or `1000+` when there are more than were counted.
    fn count(&self) -> String {
        let more = if self.more { "+" } else { "" };
        format!("{}{more}", self.files.len())
    }
}

/// `52mb` / `44kb` / `812b`: the compact size the chips show.
pub(super) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["b", "kb", "mb", "gb"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}b")
    } else if value.fract() == 0.0 {
        format!("{value:.0}{}", UNITS[unit])
    } else {
        format!("{value:.1}{}", UNITS[unit])
    }
}
