//! Tabs that agents open and arrange.

use super::*;
use crate::agent_tools::{FileNote, Opening, Place, Placing, PullDraft, TabAsk, TabWork, Target};

/// A window with a chat in it, and what its agent asks for.
struct Desk {
    workspace: Entity<Workspace>,
    conversation: String,
    dir: PathBuf,
}

fn desk(cx: &mut TestAppContext) -> (Desk, &mut VisualTestContext, TempDir) {
    let files = [
        ("a.txt", "1\n2\n3\n4\n"),
        ("b.txt", "b\n"),
        ("c.txt", "c\n"),
    ];
    let (workspace, cx, dir) = open_repo_workspace(cx, &files);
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
    let dir_path = read(&workspace, cx, |ws, _| ws.root.clone());
    let desk = Desk {
        workspace,
        conversation,
        dir: dir_path,
    };
    (desk, cx, dir)
}

impl Desk {
    fn ask(&self, work: TabWork, cx: &mut VisualTestContext) -> Result<String, String> {
        let (ask, answer) = TabAsk::new(&self.conversation, work);
        cx.update(|window, cx| {
            self.workspace
                .update(cx, |workspace, cx| workspace.tabs_asked(&ask, window, cx));
        });
        cx.run_until_parked();
        answer.try_recv().expect("an answer")
    }

    /// Opens a file and says what its tab is called.
    fn open(
        &self,
        name: &str,
        place: Option<Place>,
        of: Option<&str>,
        cx: &mut VisualTestContext,
    ) -> String {
        let target = self.file(name, None, Vec::new());
        let to = placing(place, of);
        let said = self
            .ask(TabWork::Open(Opening { target, to }), cx)
            .expect("opened");
        said.trim_start_matches("Open: ")
            .split_whitespace()
            .next()
            .expect("a name")
            .to_owned()
    }

    fn file(&self, name: &str, lines: Option<(u32, u32)>, notes: Vec<FileNote>) -> Target {
        Target::File {
            path: self.dir.join(name),
            lines,
            notes,
        }
    }
}

fn placing(place: Option<Place>, of: Option<&str>) -> Placing {
    Placing {
        place,
        of: of.map(str::to_owned),
    }
}

fn panes(names: &[&[&str]]) -> Vec<Vec<String>> {
    names
        .iter()
        .map(|pane| pane.iter().map(|name| (*name).to_owned()).collect())
        .collect()
}

#[gpui_kit::test]
fn an_agent_opens_files_beside_its_chat_and_stacks_them(cx: &mut TestAppContext) {
    let (desk, cx, _dir) = desk(cx);
    let chat = read(&desk.workspace, cx, |ws, _| ws.active_panel);
    let a = desk.open("a.txt", None, None, cx);
    assert_eq!(layout(&desk.workspace, cx), panes(&[&["Chat"], &["a.txt"]]));
    let b = desk.open("b.txt", Some(Place::Below), Some(&a), cx);
    desk.open("c.txt", Some(Place::Below), Some(&b), cx);
    assert_eq!(
        layout(&desk.workspace, cx),
        panes(&[&["Chat"], &["a.txt"], &["b.txt"], &["c.txt"]])
    );
    // The user never left the chat.
    assert_eq!(read(&desk.workspace, cx, |ws, _| ws.active_panel), chat);

    // One that is open is the same tab, and a tab can go behind another.
    assert_eq!(desk.open("b.txt", None, None, cx), b);
    assert_eq!(tab_count(&desk.workspace, cx), 4);
    let to = placing(Some(Place::Tab), Some(&a));
    desk.ask(TabWork::Move { tab: b.clone(), to }, cx)
        .expect("moved");
    assert_eq!(
        layout(&desk.workspace, cx),
        panes(&[&["Chat"], &["a.txt", "b.txt"], &["c.txt"]])
    );
    assert_eq!(read(&desk.workspace, cx, |ws, _| ws.active_panel), chat);

    let listed = desk.ask(TabWork::List, cx).expect("a list");
    assert!(listed.contains("this chat"), "{listed}");
    assert!(listed.contains(&format!("{a} a.txt")), "{listed}");
    let own = placing(Some(Place::Below), Some(&a));
    assert!(desk.ask(TabWork::Move { tab: a, to: own }, cx).is_err());
}

#[gpui_kit::test]
fn an_agent_closes_only_the_tabs_it_opened(cx: &mut TestAppContext) {
    let (desk, cx, dir) = desk(cx);
    let mine = desk.open("a.txt", None, None, cx);
    open_file(&desk.workspace, cx, &dir.path().join("b.txt"));
    let users = desk.open("b.txt", None, None, cx);
    assert!(desk.ask(TabWork::Close(users), cx).is_err());
    desk.ask(TabWork::Close(mine.clone()), cx).expect("closed");
    assert!(desk.ask(TabWork::Close(mine), cx).is_err());
    let left: Vec<String> = layout(&desk.workspace, cx).concat();
    assert!(left.contains(&"b.txt".to_owned()), "{left:?}");
    assert!(!left.contains(&"a.txt".to_owned()), "{left:?}");
}

#[gpui_kit::test]
fn lines_and_notes_of_a_file_are_pointed_out(cx: &mut TestAppContext) {
    let (desk, cx, _dir) = desk(cx);
    let target = desk.file("a.txt", Some((2, 3)), Vec::new());
    let to = Placing::default();
    let said = desk
        .ask(TabWork::Open(Opening { target, to }), cx)
        .expect("opened");
    assert!(said.contains("a.txt"), "{said}");
    let listed = desk.ask(TabWork::List, cx).expect("a list");
    assert!(listed.contains("lines 2 to 3 selected"), "{listed}");

    let note = |line, text: &str| FileNote {
        line,
        text: text.to_owned(),
    };
    let target = desk.file("a.txt", None, vec![note(4, "why"), note(1, "how")]);
    let to = Placing::default();
    desk.ask(TabWork::Open(Opening { target, to }), cx)
        .expect("noted");
    let listed = desk.ask(TabWork::List, cx).expect("a list");
    assert!(!listed.contains("selected"), "{listed}");
}

#[gpui_kit::test]
fn what_is_put_beside_a_chat_leaves_that_chat_on_show(cx: &mut TestAppContext) {
    let (desk, cx, dir) = desk(cx);
    let chat = read(&desk.workspace, cx, |ws, _| ws.active_panel).expect("the chat");
    open_file(&desk.workspace, cx, &dir.path().join("b.txt"));
    cx.update(|window, cx| {
        desk.workspace.update(cx, |workspace, cx| {
            workspace.select(chat, window, cx);
            let pane = workspace.pane_of(chat, cx).map(|pane| pane.node);
            let panel = workspace.file_panel(&dir.path().join("a.txt"), window, cx);
            workspace.put_beside(panel, pane, window, cx);
        });
    });
    cx.run_until_parked();
    let shown = read(&desk.workspace, cx, |ws, cx| {
        ws.pane_of(chat, cx).and_then(|pane| pane.displayed())
    });
    assert_eq!(shown, Some(chat));
    assert_eq!(
        layout(&desk.workspace, cx),
        panes(&[&["Chat", "b.txt"], &["a.txt"]])
    );
}

#[gpui_kit::test]
fn a_pull_request_an_agent_prepares_is_a_form_the_user_owns(cx: &mut TestAppContext) {
    let (desk, cx, _dir) = desk(cx);
    let chat = read(&desk.workspace, cx, |ws, _| ws.active_panel);
    let form = |title: &str| {
        let draft = PullDraft {
            head: "topic".to_owned(),
            title: title.to_owned(),
            body: "Why".to_owned(),
            base: Some("main".to_owned()),
            draft: true,
        };
        TabWork::Open(Opening {
            target: Target::NewPull(draft),
            to: Placing::default(),
        })
    };
    desk.ask(form("One"), cx).expect("opened");
    desk.ask(form("Two"), cx).expect("filled in again");
    assert_eq!(tab_count(&desk.workspace, cx), 2);
    assert_eq!(read(&desk.workspace, cx, |ws, _| ws.active_panel), chat);
}
