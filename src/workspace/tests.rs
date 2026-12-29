//! Headless UI tests: the workspace in a test window, driven by key presses and
//! clicks, asserting on its state rather than pixels.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    App, AppContext as _, Entity, FocusHandle, Focusable as _, Render, TestAppContext,
    VisualTestContext, Window,
};

use super::Workspace;
use crate::commands;
use crate::editor::file_panel::FilePanel;
use crate::git::diff_panel::{DiffPanel, DiffSource, DiffTarget};
use crate::git::history_panel::HistoryPanel;
use crate::project_store::ProjectStore;
use crate::settings_store::SettingsStore;
use crate::tab;

/// Where focus is put before each key press.
type FocusTarget = fn(&Workspace, &gpui_kit::App) -> FocusHandle;

/// Opens a window on the view `build` makes, wrapped in the component
/// `Root` exactly as `gpui_kit::open_window` wraps real windows, so the
/// window carries the per-window state dialogs and the command palette
/// need. A bare `add_window_view` window has none, and opening the palette
/// in one panics inside gpui-component.
fn add_rooted_window<V>(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> (Entity<V>, &mut VisualTestContext)
where
    V: Render + 'static,
{
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = build(window, cx);
        *built_in_window.borrow_mut() = Some(view.clone());
        gpui_kit::component::Root::new(view, window, cx)
    });
    let view = built
        .borrow_mut()
        .take()
        .expect("the window build ran its closure");
    (view, cx)
}

/// Registers `root` in fresh in-memory stores and opens a workspace on it.
fn open_workspace_at(
    cx: &mut TestAppContext,
    root: PathBuf,
) -> (Entity<Workspace>, &mut VisualTestContext) {
    let (settings, projects, id) = cx.update(|cx| {
        gpui_kit::init(cx);
        commands::init(cx);
        let settings = cx.new(|_| SettingsStore::in_memory());
        let projects = cx.new(|_| ProjectStore::in_memory());
        let id = projects
            .update(cx, |store, cx| store.add_path(&root, cx))
            .expect("add root");
        (settings, projects, id)
    });
    add_rooted_window(cx, move |window, cx| {
        cx.new(|cx| Workspace::new(settings, projects, Some(id), None, window, cx))
    })
}

fn open_workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext, TempDir) {
    let dir = TempDir::new().expect("temp dir");
    for name in ["a.txt", "b.txt", "c.txt"] {
        dir.child(name).write_str(name).expect("write file");
    }
    let root = dir.path().to_path_buf();
    let (workspace, cx) = open_workspace_at(cx, root);
    cx.run_until_parked();
    (workspace, cx, dir)
}

fn open_files(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, dir: &Path) {
    for name in ["a.txt", "b.txt", "c.txt"] {
        open_file(workspace, cx, &dir.join(name));
    }
}

fn open_file(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, path: &Path) {
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| workspace.open_file(path, window, cx));
    });
    cx.run_until_parked();
}

fn press(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, focus: FocusTarget, key: &str) {
    let key = shortcut(key);
    cx.update(|window, cx| {
        let handle = focus(workspace.read(cx), cx);
        window.focus(&handle, cx);
        window.press(&key, cx);
    });
    cx.run_until_parked();
}

/// A shortcut as it is bound on this platform (`cmd` instead of `ctrl` on Mac).
fn shortcut(key: &str) -> String {
    commands::keys_on(cfg!(target_os = "macos"), key)
}

fn read<T>(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    f: impl FnOnce(&Workspace, &App) -> T,
) -> T {
    cx.update(|_, cx| f(workspace.read(cx), cx))
}

/// Each pane's tabs, as file names (or "session"), in layout order.
fn layout(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<Vec<String>> {
    read(workspace, cx, |ws, cx| {
        ws.panes(cx)
            .iter()
            .map(|pane| {
                pane.panels
                    .iter()
                    .map(|panel| {
                        let panel = ws.panel(*panel, cx).expect("a held panel");
                        tab::face(&panel, cx).0.to_string()
                    })
                    .collect()
            })
            .collect()
    })
}

fn tab_count(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    layout(workspace, cx).iter().map(Vec::len).sum()
}

/// The active pane's index in layout order, and the index of its displayed tab.
fn active(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<(usize, usize)> {
    read(workspace, cx, |ws, cx| {
        let active = ws.active_pane(cx)?;
        let ix = ws
            .panes(cx)
            .iter()
            .position(|pane| pane.node == active.node)?;
        Some((ix, active.active_ix))
    })
}

/// How many tabs hold the document open at `path`.
fn document_tabs(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, path: &Path) -> usize {
    read(workspace, cx, |ws, cx| {
        let documents = ws.documents.read(cx);
        documents
            .id_for_path(path)
            .and_then(|id| documents.document(id))
            .map_or(0, |document| document.tabs())
    })
}

/// The text each file tab shows, in layout order.
fn shown_texts(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    read(workspace, cx, |ws, cx| {
        ws.panes(cx)
            .iter()
            .flat_map(|pane| pane.panels.clone())
            .filter_map(|panel| {
                let panel = ws.panel(panel, cx)?;
                let file = panel.as_any().downcast_ref::<Entity<FilePanel>>()?;
                file.read(cx).view().read(cx).text(cx)
            })
            .collect()
    })
}

fn run(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, key: &str) {
    press(workspace, cx, workspace_root, key);
}

fn workspace_root(workspace: &Workspace, _: &gpui_kit::App) -> FocusHandle {
    workspace.focus.clone()
}

fn tree(workspace: &Workspace, cx: &gpui_kit::App) -> FocusHandle {
    workspace.tree.read(cx).focus_handle(cx)
}

/// Feeds the workspace one debounced batch of disk changes, as the watcher
/// would.
fn disk_batch(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, paths: Vec<PathBuf>) {
    cx.update(|_, cx| {
        let watcher = workspace.read(cx).watcher.clone();
        watcher.update(cx, |watcher, cx| watcher.flush(paths, cx));
    });
    cx.run_until_parked();
}

fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=openAE",
            "-c",
            "user.email=openae@example.com",
        ])
        .args(["-c", "init.defaultBranch=main", "-c", "core.autocrlf=false"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A workspace on a fresh repo with `files` committed.
fn open_repo_workspace<'a>(
    cx: &'a mut TestAppContext,
    files: &[(&str, &str)],
) -> (Entity<Workspace>, &'a mut VisualTestContext, TempDir) {
    let dir = TempDir::new().expect("temp dir");
    git(dir.path(), &["init", "-q"]);
    for (name, text) in files {
        dir.child(name).write_str(text).expect("write file");
    }
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "first"]);
    let root = dir.path().to_path_buf();
    let (workspace, cx) = open_workspace_at(cx, root);
    cx.run_until_parked();
    (workspace, cx, dir)
}

fn dispatch(cx: &mut VisualTestContext, action: Box<dyn gpui_kit::Action>) {
    cx.update(|window, cx| window.dispatch_action(action, cx));
    cx.run_until_parked();
}

fn open_diff(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, path: &Path) {
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_diff(DiffTarget::new(path, DiffSource::Head), window, cx);
        });
    });
    cx.run_until_parked();
}

/// The active pane's diff tab, if it is showing one.
fn shown_diff(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Option<Entity<DiffPanel>> {
    read(workspace, cx, |ws, cx| {
        let shown = ws.active_pane(cx)?.displayed()?;
        let panel = ws.panel(shown, cx)?;
        panel.as_any().downcast_ref::<Entity<DiffPanel>>().cloned()
    })
}

/// What the active diff tab shows: its patch, or its note in brackets.
fn diff_text(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> String {
    let diff = shown_diff(workspace, cx).expect("a diff tab");
    cx.update(|_, cx| diff.read(cx).showing())
}

/// Opens `root` in a second window as a restart would, with `saved`.
fn reopen<'a>(
    cx: &'a mut VisualTestContext,
    root: &Path,
    saved: projects::state::WorkspaceState,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    let root = root.to_path_buf();
    let (settings, projects, id) = cx.update(|_, cx| {
        let settings = cx.new(|_| SettingsStore::in_memory());
        let projects = cx.new(|_| ProjectStore::in_memory());
        let id = projects
            .update(cx, |store, cx| store.add_path(&root, cx))
            .expect("add root");
        (settings, projects, id)
    });
    let (workspace, cx) = add_rooted_window(cx, move |window, cx| {
        cx.new(|cx| Workspace::new(settings, projects, Some(id), Some(saved), window, cx))
    });
    cx.run_until_parked();
    (workspace, cx)
}

fn saved(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> projects::state::WorkspaceState {
    read(workspace, cx, |ws, cx| ws.saved_state(cx))
}

/// The panel's rows: headers as `# TITLE count`, files as `L path`, stashes
/// as `stash <message>`.
fn scm_rows(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    use crate::git::source_control::Row;
    read(workspace, cx, |ws, cx| {
        ws.source_control
            .read(cx)
            .rows(cx)
            .iter()
            .map(|row| match row {
                Row::Header { group, count, .. } => format!("# {group:?} {count}"),
                Row::File(file) => format!("{} {}", file.letter, file.repo_path),
                Row::Stash(stash) => format!("stash {}", stash.message),
                Row::Tag(tag) => format!("tag {}", tag.name),
                Row::Worktree(worktree) => format!("worktree {}", worktree.name),
                Row::Submodule(module) => format!("submodule {}", module.path),
                Row::Lfs(_) => "lfs".to_owned(),
            })
            .collect()
    })
}

/// Clicks the row reading `row` under the header for `group`, on the tab
/// that shows the group (the Stashes tab has no header).
fn scm_click(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, group: &str, row: &str) {
    use crate::git::source_control::View;
    let view = match group {
        "Stashes" => View::Stashes,
        "Tags" | "Worktrees" | "Submodules" | "Lfs" => View::Repo,
        _ => View::Changes,
    };
    let panel = read(workspace, cx, |ws, _| ws.source_control.clone());
    cx.update(|window, cx| panel.update(cx, |panel, cx| panel.set_view(view, window, cx)));
    cx.run_until_parked();
    let rows = scm_rows(workspace, cx);
    let header = if view == View::Stashes {
        0
    } else {
        rows.iter()
            .position(|text| text.starts_with(&format!("# {group} ")))
            .unwrap_or_else(|| panic!("no {group} group in {rows:?}"))
    };
    let ix = header
        + rows[header..]
            .iter()
            .position(|text| text == row)
            .unwrap_or_else(|| panic!("no {row} under {group} in {rows:?}"));
    // The sidebar opens with an animation; let it finish so the row shows.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, cx| window.click(("scm-row", ix), cx));
    cx.run_until_parked();
}

/// A repo with a.txt staged, b.txt changed, c.txt staged and changed again,
/// new.txt untracked and one stash; the panel on show.
fn scm_workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext, TempDir) {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")];
    let (workspace, cx, dir) = open_repo_workspace(cx, &files);
    dir.child("b.txt")
        .write_str("stashed\n")
        .expect("write file");
    git(dir.path(), &["stash", "push", "-q", "-m", "wip"]);
    dir.child("a.txt").write_str("a1\n").expect("write file");
    dir.child("c.txt").write_str("c1\n").expect("write file");
    git(dir.path(), &["add", "a.txt", "c.txt"]);
    dir.child("b.txt").write_str("b1\n").expect("write file");
    dir.child("c.txt").write_str("c2\n").expect("write file");
    dir.child("new.txt").write_str("n\n").expect("write file");
    dispatch(cx, Box::new(commands::ShowSourceControl));
    // The refresh command reads it all again, as a `.git` change would.
    dispatch(cx, Box::new(commands::RefreshSourceControl));
    (workspace, cx, dir)
}

/// Commits `message` with author and committer dated `at` seconds from now,
/// so the log's order doesn't hang on commits made in the same second.
fn commit_at(dir: &Path, message: &str, at: i64) {
    let date = format!("@{} +0000", crate::when::unix_now() + at);
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=openAE",
            "-c",
            "user.email=openae@example.com",
        ])
        .args(["-c", "commit.gpgsign=false", "commit", "-q", "-m", message])
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The workspace's History tab.
fn history_tab(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<HistoryPanel> {
    read(workspace, cx, |ws, cx| {
        ws.panes(cx)
            .into_iter()
            .flat_map(|pane| pane.panels)
            .find_map(|panel| {
                ws.panel(panel, cx)?
                    .as_any()
                    .downcast_ref::<Entity<HistoryPanel>>()
                    .cloned()
            })
    })
    .expect("a History tab")
}

fn history<T>(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    f: impl FnOnce(&HistoryPanel, &App) -> T,
) -> T {
    let tab = history_tab(workspace, cx);
    cx.update(|_, cx| f(tab.read(cx), cx))
}

/// Lets animations finish and draws a frame, so rows can be clicked and
/// the list can ask for more.
fn settle(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

/// Clicks the commit with `subject`; with `ctrl`, Ctrl+click.
fn history_click(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    subject: &str,
    ctrl: bool,
) {
    let subjects = history(workspace, cx, |tab, cx| tab.subjects(cx));
    let ix = subjects
        .iter()
        .position(|text| text == subject)
        .unwrap_or_else(|| panic!("no {subject} in {subjects:?}"));
    settle(cx);
    cx.update(|window, cx| {
        if ctrl {
            let ctrl = gpui_kit::Modifiers::secondary_key(cx);
            window.click_with_modifiers(("history-commit", ix), ctrl, cx);
        } else {
            window.click(("history-commit", ix), cx);
        }
    });
    cx.run_until_parked();
}

/// Opens the changed file reading `row` (`L path`) in the detail in a
/// diff tab, as its card's menu does.
fn history_file_click(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, row: &str) {
    let detail = history(workspace, cx, |tab, cx| tab.detail_text(cx));
    let ix = detail[1..]
        .iter()
        .position(|text| text == row)
        .unwrap_or_else(|| panic!("no {row} in {detail:?}"));
    let tab = history_tab(workspace, cx);
    cx.update(|_, cx| tab.update(cx, |tab, cx| tab.open_changed_file(ix, cx)));
    cx.run_until_parked();
}

/// The active pane's file tab's view.
fn file_view(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Entity<crate::editor::file_view::FileView> {
    read(workspace, cx, |ws, cx| ws.active_file_view(cx)).expect("a file tab")
}

fn set_caret(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, row: u32) {
    let view = file_view(workspace, cx);
    cx.update(|window, cx| view.update(cx, |view, cx| view.set_caret(row, window, cx)));
    cx.run_until_parked();
}

fn write_error(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<String> {
    read(workspace, cx, |ws, cx| {
        ws.repo
            .read(cx)
            .write_error()
            .map(|error| error.to_string())
    })
}

/// The app's `git` reads the user's own config: pin who commits and turn
/// signing and line-ending conversion off.
fn pin_git_config(dir: &Path) {
    for (key, value) in [
        ("user.name", "openAE"),
        ("user.email", "openae@example.com"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(dir, &["config", key, value]);
    }
}

/// What `git <args>` prints in `dir`.
fn git_out(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[gpui_kit::test]
fn a_file_listed_in_chat_opens_in_a_split_pane_and_close_all_closes_chat_tabs(
    cx: &mut TestAppContext,
) {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")];
    let (workspace, cx, dir) = open_repo_workspace(cx, &files);
    let chats = read(&workspace, cx, |ws, _| ws.chats.clone());
    let conversation_id = cx.update(|_, cx| {
        chats.update(cx, |store, _| {
            store.seed_conversation_for_test(
                crate::chat::store::HarnessKind::OpenCode,
                "Chat",
                Vec::new(),
            )
        })
    });
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_chat_tab(conversation_id.clone(), "Chat".into(), window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(layout(&workspace, cx), [["Chat"]]);

    // Clicking a listed file asks the workspace to open it in a split pane
    // beside the chat.
    let listed = dir.path().join("a.txt");
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_listed_file(conversation_id.clone(), &listed, None, false, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(layout(&workspace, cx), [["Chat"], ["a.txt"]]);
    assert_eq!(document_tabs(&workspace, cx, &listed), 1);

    // The next one joins it there, as another tab.
    let second = dir.path().join("b.txt");
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_listed_file(conversation_id.clone(), &second, None, false, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        layout(&workspace, cx),
        [vec!["Chat"], vec!["a.txt", "b.txt"]]
    );

    // One the agent edited shows what changed in it.
    let edited = dir.path().join("c.txt");
    std::fs::write(&edited, "changed\n").expect("write c.txt");
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_listed_file(conversation_id.clone(), &edited, None, true, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        layout(&workspace, cx),
        [vec!["Chat"], vec!["a.txt", "b.txt", "c.txt · Unstaged"]]
    );

    // "Close all tabs" also removes chat tabs (they are not restorable dock
    // panels and were previously left behind).
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| workspace.close_all_tabs(window, cx));
    });
    cx.run_until_parked();
    assert_eq!(tab_count(&workspace, cx), 0);
}

#[gpui_kit::test]
fn an_agent_puts_pages_beside_its_chat_below_or_behind_it(cx: &mut TestAppContext) {
    use crate::agent_tools::Place;

    let (workspace, cx, _dir) = open_repo_workspace(cx, &[("a.txt", "a\n")]);
    let chats = read(&workspace, cx, |ws, _| ws.chats.clone());
    let conversation = cx.update(|_, cx| {
        chats.update(cx, |store, _| {
            let kind = crate::chat::store::HarnessKind::OpenCode;
            store.seed_conversation_for_test(kind, "Chat", Vec::new())
        })
    });
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_chat_tab(conversation.clone(), "Chat".into(), window, cx);
        });
    });
    cx.run_until_parked();
    let chat = read(&workspace, cx, |ws, _| ws.active_panel);

    // Each page is known by its number, as all have the same name.
    let numbered = |cx: &mut VisualTestContext| -> Vec<Vec<usize>> {
        read(&workspace, cx, |ws, cx| {
            let pages = crate::browser::list::of(&ws.root, cx);
            let number = |panel: &gpui_kit::component::dock::PanelId| {
                pages.iter().position(|page| {
                    let link = crate::agent_tools::TabLink::Page(page.read(cx).id().clone());
                    ws.linked_tab(&link, cx) == Some(*panel)
                })
            };
            ws.panes(cx)
                .iter()
                .map(|pane| {
                    pane.panels
                        .iter()
                        .map(|panel| number(panel).map_or(0, |n| n + 1))
                })
                .map(Iterator::collect)
                .collect()
        })
    };
    let mut open = |place: Place| {
        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                let owner = crate::agent_tools::Owner::Agent {
                    conversation: conversation.clone(),
                    chat: "Chat".into(),
                };
                let root = workspace.root.clone();
                let page = crate::browser::list::open(root, None, owner, cx);
                page.update(cx, |page, _| page.set_place(&conversation, place));
                workspace.adopt_pages(window, cx);
            });
        });
        cx.run_until_parked();
        // The user stays where they were.
        assert_eq!(read(&workspace, cx, |ws, _| ws.active_panel), chat);
        numbered(cx)
    };
    assert_eq!(open(Place::Tab), [vec![0, 1]]);
    // With nothing beside the chat, below is under the chat itself.
    assert_eq!(open(Place::Below), [vec![0, 1], vec![2]]);
    // Beside is still beside, not in that pane.
    assert_eq!(open(Place::Beside), [vec![0, 1], vec![3], vec![2]]);

    // One that is open moves too, and the user still stays.
    let mut show = |number: usize, place: Place| {
        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                let pages = crate::browser::list::of(&workspace.root, cx);
                let id = pages[number - 1].read(cx).id().clone();
                let link = crate::agent_tools::TabLink::Page(id);
                workspace.move_agents_tab(&link, &conversation, place, window, cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(read(&workspace, cx, |ws, _| ws.active_panel), chat);
        numbered(cx)
    };
    assert_eq!(show(2, Place::Beside), [vec![0, 1], vec![3, 2]]);
    assert_eq!(show(1, Place::Below), [vec![0], vec![3, 2], vec![1]]);
    // Asked again, it stays.
    assert_eq!(show(1, Place::Below), [vec![0], vec![3, 2], vec![1]]);
    assert_eq!(show(2, Place::Below), [vec![0], vec![3], vec![1, 2]]);
    assert_eq!(show(1, Place::Beside), [vec![0], vec![3, 1], vec![2]]);
    assert_eq!(show(3, Place::Tab), [vec![0, 3], vec![1], vec![2]]);
    cx.update(|_, cx| crate::browser::list::clear(cx));
}

mod agents;
mod blame;
mod commit_box;
mod diffs;
mod disk;
mod git_status;
mod history;
mod line_staging;
mod panes;
mod restore;
mod shortcuts;
mod source_control;
mod status_bar;

#[gpui_kit::test]
fn the_picked_session_filter_is_kept_in_the_settings(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_workspace(cx);
    let picked = settings::SessionFilter::AllProviderSessions;
    cx.update(|_, cx| {
        let chats = workspace.read(cx).chats.clone();
        chats.update(cx, |store, cx| store.set_session_filter(picked, cx));
    });
    cx.run_until_parked();
    let kept = read(&workspace, cx, |workspace, cx| {
        workspace.settings.read(cx).settings().session_filter
    });
    assert_eq!(kept, picked);
}

#[gpui_kit::test]
fn file_tree_open_beside_splits_the_active_pane(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    open_files(&workspace, cx, dir.path());
    let path = dir.path().join("a.txt");
    cx.update(|_, cx| {
        let tree = workspace.read(cx).tree.clone();
        tree.update(cx, |_, cx| {
            cx.emit(crate::files::file_tree::FileTreeEvent::OpenBeside(path));
        });
    });
    cx.run_until_parked();
    assert_eq!(layout(&workspace, cx).len(), 2);
}

#[gpui_kit::test]
fn reopen_closed_tab_opens_the_last_closed_file(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    open_files(&workspace, cx, dir.path());
    assert_eq!(tab_count(&workspace, cx), 3);
    dispatch(cx, Box::new(crate::commands::CloseTab));
    assert_eq!(tab_count(&workspace, cx), 2);
    dispatch(cx, Box::new(crate::commands::ReopenClosedTab));
    assert_eq!(tab_count(&workspace, cx), 3);
    assert!(layout(&workspace, cx)[0].contains(&"c.txt".to_owned()));
}
