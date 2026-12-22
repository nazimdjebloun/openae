//! Terminals in a test window, with a real shell.

use std::time::{Duration, Instant};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use terminal::Launch;

use super::{TerminalPanel, list};
use crate::agent_tools::Owner;

/// Lets the app and the shell work until `done`.
fn wait(
    what: &str,
    cx: &mut VisualTestContext,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < until, "gave up waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn text(panel: &Entity<TerminalPanel>, cx: &mut VisualTestContext) -> String {
    panel.read_with(cx, |panel, cx| {
        let terminal = panel.terminal().read(cx);
        terminal
            .session()
            .map(|session| session.lines().join("\n"))
            .unwrap_or_default()
    })
}

#[gpui_kit::test]
async fn typing_reaches_the_shell_and_exit_closes_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let folder = assert_fs::TempDir::new().expect("temp dir");
    let root = folder.path().to_path_buf();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::commands::init(cx);
    });
    let terminal = cx.update(|cx| {
        let launch = Launch::in_folder(root.clone());
        list::open(root.clone(), launch, Owner::User, cx)
    });
    let shown = terminal.clone();
    let (panel, cx) = cx.add_window_view(move |window, cx| TerminalPanel::new(shown, window, cx));
    cx.update(|window, cx| {
        let focus = panel.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    // A prompt can look like anything.
    wait("the prompt", cx, |cx| !text(&panel, cx).is_empty());

    cx.simulate_input("echo open$(1+1)ae");
    cx.update(|window, cx| window.press("enter", cx));
    if cfg!(windows) {
        wait("the answer", cx, |cx| text(&panel, cx).contains("open2ae"));
    }

    cx.simulate_input("exit");
    cx.update(|window, cx| window.press("enter", cx));
    wait("the end", cx, |cx| {
        terminal.read_with(cx, |terminal, _| terminal.exit() == Some(Some(0)))
    });
    cx.update(|_, cx| list::clear(cx));
}
