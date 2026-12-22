//! Which shell a terminal runs, and how it is started.

use std::collections::HashMap;
use std::path::PathBuf;

use alacritty_terminal::tty;

/// What a terminal starts with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    /// The folder the shell starts in.
    pub folder: PathBuf,
    /// The shell to run. `None` is the user's own: PowerShell on Windows,
    /// `$SHELL` elsewhere.
    pub shell: Option<String>,
    /// Arguments for [`Launch::shell`]. Without any it gets the ones it
    /// usually needs.
    pub args: Vec<String>,
    /// How many lines are kept above the screen, when not as many as usual.
    pub scrollback: Option<usize>,
}

impl Launch {
    /// The user's own shell, in `folder`.
    pub fn in_folder(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            ..Self::default()
        }
    }

    /// The program's short name, such as `pwsh` or `zsh`: a tab's title
    /// until the shell sets one.
    pub fn shell_name(&self) -> String {
        self.shell
            .clone()
            .or_else(|| default_shell().map(|(program, _)| program))
            .or_else(|| std::env::var("SHELL").ok())
            .as_deref()
            .map(std::path::Path::new)
            .and_then(|path| path.file_stem())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Terminal".to_owned())
    }

    pub(crate) fn options(&self) -> tty::Options {
        let shell = match &self.shell {
            Some(program) if self.args.is_empty() => Some((program.clone(), usual_args(program))),
            Some(program) => Some((program.clone(), self.args.clone())),
            None => default_shell(),
        };
        let mut env = HashMap::from([
            ("COLORTERM".to_owned(), "truecolor".to_owned()),
            ("TERM_PROGRAM".to_owned(), "openAE".to_owned()),
        ]);
        if cfg!(not(windows)) {
            env.insert("TERM".to_owned(), "xterm-256color".to_owned());
        }
        tty::Options {
            shell: shell.map(|(program, args)| tty::Shell::new(command_word(program), args)),
            working_directory: Some(self.folder.clone()).filter(|folder| folder.is_dir()),
            drain_on_exit: true,
            env,
            #[cfg(target_os = "windows")]
            escape_args: true,
        }
    }
}

/// `program` as the first word of a command line: Windows starts programs
/// from one string, so a path with a space in it needs quotes.
fn command_word(program: String) -> String {
    if cfg!(windows) && program.contains(' ') && !program.starts_with('"') {
        format!("\"{program}\"")
    } else {
        program
    }
}

/// What a shell is started with to be used by hand: PowerShell without its
/// banner, and Git Bash as a login shell, or it finds none of its programs.
fn usual_args(program: &str) -> Vec<String> {
    let name = std::path::Path::new(program)
        .file_stem()
        .map(|name| name.to_string_lossy().to_ascii_lowercase());
    let args: &[&str] = match name.as_deref() {
        Some("pwsh" | "powershell") => &["-NoLogo"],
        Some("bash") if cfg!(windows) => &["--login", "-i"],
        _ => &[],
    };
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

/// The newest PowerShell on this machine.
#[cfg(windows)]
fn default_shell() -> Option<(String, Vec<String>)> {
    ["pwsh", "powershell"]
        .into_iter()
        .find_map(host::process::find_program)
        .map(|path| {
            let program = path.to_string_lossy().into_owned();
            let args = usual_args(&program);
            (program, args)
        })
}

/// The login shell, which the pseudoterminal looks up itself.
#[cfg(not(windows))]
fn default_shell() -> Option<(String, Vec<String>)> {
    None
}
