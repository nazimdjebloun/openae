//! A real shell in a real pseudoterminal.

use std::time::{Duration, Instant};

use futures::StreamExt as _;
use terminal::{GridSize, Ink, Launch, Reader, SelectBy, Session, Signal, Signals};

/// Long enough for a cold PowerShell on a busy machine.
const PATIENCE: Duration = Duration::from_secs(40);

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < PATIENCE, "gave up waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn start() -> (Session, Signals, assert_fs::TempDir) {
    let folder = assert_fs::TempDir::new().expect("a temp folder");
    let mut launch = Launch::in_folder(folder.path());
    // The user's profile could print or run anything.
    if cfg!(windows) {
        launch.shell = Some("powershell.exe".to_owned());
        launch.args = vec!["-NoLogo".to_owned(), "-NoProfile".to_owned()];
    } else {
        launch.shell = Some("/bin/sh".to_owned());
    }
    let (session, signals) = Session::start(&launch, GridSize::new(100, 30)).expect("a shell");
    wait("a prompt", || !session.lines().is_empty());
    (session, signals, folder)
}

fn has(session: &Session, text: &str) -> bool {
    session.lines().iter().any(|line| line == text)
}

#[test]
fn runs_commands_and_reads_only_new_output() {
    let (session, _signals, _folder) = start();
    session.write(&b"echo one-$(1+1)\r"[..]);
    let first = if cfg!(windows) { "one-2" } else { "one-" };
    wait("the first output", || {
        session
            .lines()
            .iter()
            .any(|line| line.starts_with(first) && !line.contains('$'))
    });
    let mut reader = Reader::default();
    assert!(!reader.read(&session).is_empty());

    session.write(&b"echo second\r"[..]);
    wait("the second output", || has(&session, "second"));
    let new = reader.read(&session);
    assert!(new.iter().any(|line| line == "second"));
    assert!(!new.iter().any(|line| line.starts_with("one-")), "{new:?}");
}

#[test]
fn starts_in_its_folder() {
    let (session, _signals, folder) = start();
    session.write(&b"echo hello > made-here.txt\r"[..]);
    let made = folder.path().join("made-here.txt");
    wait("the file", || made.is_file());
}

#[test]
fn names_the_running_program_and_stops_it() {
    let (session, _signals, _folder) = start();
    assert_eq!(session.running(), None);
    let (command, name) = if cfg!(windows) {
        ("ping -n 60 127.0.0.1\r", "PING")
    } else {
        ("sleep 60\r", "sleep")
    };
    session.write(command.as_bytes());
    wait("the program", || {
        session
            .running()
            .is_some_and(|running| running.eq_ignore_ascii_case(name))
    });
    session.write(&b"\x03"[..]);
    wait("the prompt again", || session.running().is_none());
}

#[test]
fn says_when_the_shell_ends() {
    let (session, mut signals, _folder) = start();
    session.write(&b"exit 3\r"[..]);
    wait("the end", || session.has_exited());
    let mut code = None;
    while let Some(signal) = futures::executor::block_on(signals.next()) {
        if let Signal::Exited(exit) = signal {
            code = exit;
            break;
        }
    }
    assert_eq!(code, Some(3));
}

#[test]
fn follows_a_new_size() {
    let (session, _signals, _folder) = start();
    session.resize(GridSize::new(61, 20));
    let ask = if cfg!(windows) {
        "echo \"w=$([Console]::WindowWidth)\"\r"
    } else {
        "echo w=$(tput cols)\r"
    };
    session.write(ask.as_bytes());
    wait("the width", || has(&session, "w=61"));
}

#[test]
fn draws_colors_wide_characters_and_the_selection() {
    let (session, _signals) = Session::offline(GridSize::new(20, 4));
    session.feed("\x1b[31mred\x1b[0m ok 日本\r\n\x1b[48;2;1;2;3mfill\x1b[0m".as_bytes());
    let frame = session.frame();
    let first = &frame.rows[0];
    assert_eq!(
        (first[0].text.as_str(), first[0].style.ink),
        ("red", Ink::Theme(1))
    );
    assert_eq!((first[1].text.as_str(), first[1].column), (" ok", 3));
    assert!(first[2].wide && first[2].column == 7 && first[3].column == 9);
    assert_eq!(frame.rows[1][0].style.paper, Ink::Exact([1, 2, 3]));
    assert_eq!(
        frame.cursor.map(|cursor| (cursor.column, cursor.row)),
        Some((4, 1))
    );

    session.select(SelectBy::Word, 1, 0, false);
    assert_eq!(session.selected().as_deref(), Some("red"));
    let span = session.frame().selection[0];
    assert_eq!((span.row, span.start, span.end), (0, 0, 3));
}

#[test]
fn a_wrapped_line_reads_as_one() {
    let (session, _signals) = Session::offline(GridSize::new(10, 4));
    session.feed(b"go to https://example.com/page now");
    assert_eq!(session.lines(), ["go to https://example.com/page now"]);
    assert_eq!(
        session.link_at(2, 1).as_deref(),
        Some("https://example.com/page")
    );
}

#[test]
fn scrolls_back_and_returns_when_typing() {
    let (session, _signals) = Session::offline(GridSize::new(10, 3));
    for line in 0..20 {
        session.feed(format!("line {line}\r\n").as_bytes());
    }
    session.scroll(5);
    let frame = session.frame();
    assert_eq!(frame.offset, 5);
    assert!(frame.history >= 17);
    session.write(&b"x"[..]);
    assert_eq!(session.frame().offset, 0);
}
