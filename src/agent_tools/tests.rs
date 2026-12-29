//! The tools as a provider calls them, with real shells behind them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use agent::events::{PermissionDecision, TranscriptEntry};
use agent::{Consent, ToolAnswer, ToolContent, Toolbox};
use gpui_kit::prelude::*;
use gpui_kit::{Entity, TestAppContext};
use serde_json::{Value, json};
use sessions::NewMessage;
use settings::Settings;
use terminal::Launch;

use super::{serve, toolbox};
use crate::agent_tools::{Owner, Place, TabLink};
use crate::chat::pool;
use crate::chat::store::{ChatStore, HarnessKind, add_project};
use crate::chat::ui::transcript::{ChatRow, build_rows};
use crate::terminals::list;

struct Agents {
    tools: Arc<dyn Toolbox>,
    store: Entity<ChatStore>,
    _folder: assert_fs::TempDir,
}

/// A project whose Claude has the sessions `one` and `two`, each a chat of
/// its own.
fn agents(cx: &mut TestAppContext) -> Agents {
    cx.executor().allow_parking();
    let folder = assert_fs::TempDir::new().expect("temp dir");
    let store = cx.new(|_| ChatStore::new(folder.path().to_path_buf()));
    let (tools, asks) = toolbox();
    store.update(cx, |store, cx| {
        for session in ["one", "two"] {
            store.link_for_test(HarnessKind::Claude, session, &format!("chat-{session}"));
        }
        serve(HarnessKind::Claude, asks, cx);
    });
    Agents {
        tools,
        store,
        _folder: folder,
    }
}

impl Agents {
    /// Calls from another thread, as a provider does, while the app runs.
    fn on_a_thread<T: Send + 'static>(
        &self,
        cx: &mut TestAppContext,
        call: impl FnOnce(&dyn Toolbox) -> T + Send + 'static,
    ) -> T {
        let tools = self.tools.clone();
        let thread = std::thread::spawn(move || call(&*tools));
        let until = Instant::now() + Duration::from_secs(30);
        while !thread.is_finished() {
            assert!(Instant::now() < until, "the tool never answered");
            cx.executor().advance_clock(Duration::from_millis(200));
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(20));
        }
        thread.join().expect("tool call")
    }

    fn call(
        &self,
        session: &'static str,
        tool: &'static str,
        arguments: Value,
        cx: &mut TestAppContext,
    ) -> (bool, String) {
        let answer: ToolAnswer =
            self.on_a_thread(cx, move |tools| tools.call(session, tool, &arguments));
        let text = answer
            .content
            .into_iter()
            .map(|content| match content {
                ToolContent::Text(text) => text,
                ToolContent::Image { mime, .. } => mime.to_owned(),
            })
            .collect();
        (!answer.failed, text)
    }

    fn consent(
        &self,
        session: &'static str,
        tool: &'static str,
        arguments: Value,
        cx: &mut TestAppContext,
    ) -> Consent {
        self.on_a_thread(cx, move |tools| tools.consent(session, tool, &arguments))
    }
}

/// The id at the start of an answer.
fn id_in(text: &str) -> String {
    text.split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned()
}

#[gpui_kit::test]
async fn an_agent_runs_reads_and_closes_its_own_terminal(cx: &mut TestAppContext) {
    let agents = agents(cx);
    let (ok, text) = agents.call(
        "one",
        "terminal_open",
        json!({ "command": "echo first$(1+1)", "name": "numbers" }),
        cx,
    );
    assert!(ok, "{text}");
    assert!(text.contains("\"numbers\""), "{text}");
    let id = id_in(&text);

    // Waiting for what came with that answer already doesn't wait in vain,
    // and only counts it once.
    if text.contains("first2") {
        let wait = json!({ "terminal": id, "for": "first2", "seconds": 1 });
        let (_, before) = agents.call("one", "terminal_wait", wait.clone(), cx);
        assert!(before.contains("came before"), "{before}");
        let (_, again) = agents.call("one", "terminal_wait", wait, cx);
        assert!(again.contains("did not come"), "{again}");
    } else if cfg!(windows) {
        // On a busy computer PowerShell answers later than a call waits.
        let wait = json!({ "terminal": id, "for": "first2", "seconds": 25 });
        let (_, came) = agents.call("one", "terminal_wait", wait, cx);
        assert!(
            came.contains("first2") && !came.contains("did not come"),
            "{came}"
        );
    }

    let found = agents.call(
        "one",
        "terminal_wait",
        json!({ "terminal": id, "for": "", "seconds": 5 }),
        cx,
    );
    assert!(found.0, "{}", found.1);
    let (_, all) = agents.call(
        "one",
        "terminal_read",
        json!({ "terminal": id, "last": 50 }),
        cx,
    );
    if cfg!(windows) {
        assert!(all.contains("first2"), "{all}");
        // Only what is new comes back after typing.
        let (_, typed) = agents.call(
            "one",
            "terminal_write",
            json!({ "terminal": id, "text": "echo second$(2+2)" }),
            cx,
        );
        assert!(!typed.contains("first2"), "{typed}");
        if !typed.contains("second4") {
            let wait = json!({ "terminal": id, "for": "second4", "seconds": 25 });
            let (_, came) = agents.call("one", "terminal_wait", wait, cx);
            assert!(
                came.contains("second4") && !came.contains("did not come"),
                "{came}"
            );
            assert!(!came.contains("first2"), "{came}");
        }
    }

    // Another chat neither sees it nor can close it.
    let (_, seen) = agents.call("two", "terminal_list", json!({}), cx);
    assert_eq!(seen, "No terminals.");
    assert!(
        !agents
            .call("two", "terminal_close", json!({ "terminal": id }), cx)
            .0
    );

    assert!(
        agents
            .call("one", "terminal_close", json!({ "terminal": id }), cx)
            .0
    );
    assert!(
        !agents
            .call("one", "terminal_read", json!({ "terminal": id }), cx)
            .0
    );
}

#[gpui_kit::test]
async fn the_users_terminal_is_theirs_until_they_share_it(cx: &mut TestAppContext) {
    let agents = agents(cx);
    let root = agents
        .store
        .read_with(cx, |store, _| store.root().to_path_buf());
    let id = cx.update(|cx| {
        let terminal = list::open(root.clone(), Launch::in_folder(root), Owner::User, cx);
        terminal.read(cx).handle()
    });
    let typing = json!({ "terminal": id, "text": "git push" });
    assert!(matches!(
        agents.consent("one", "terminal_write", typing.clone(), cx),
        Consent::Refused(_)
    ));
    let (ok, _) = agents.call("one", "terminal_write", typing.clone(), cx);
    assert!(!ok, "an agent that may do anything still can't reach it");

    cx.update(|cx| {
        let settings = Settings {
            agents_use_terminals: true,
            ..Settings::default()
        };
        list::apply(&settings, cx);
    });
    let Consent::Ask { detail, .. } = agents.consent("one", "terminal_write", typing, cx) else {
        panic!("typing in the user's terminal has to be asked");
    };
    assert_eq!(detail, ["git push", "then press Enter"]);
    assert!(matches!(
        agents.consent("one", "terminal_close", json!({ "terminal": id }), cx),
        Consent::Ask { .. }
    ));
}

#[gpui_kit::test]
async fn a_terminal_sent_to_a_chat_is_for_that_chat_until_taken_back(cx: &mut TestAppContext) {
    let agents = agents(cx);
    let root = root_of(&agents, cx);
    let terminal = cx.update(|cx| {
        let launch = Launch::in_folder(root.clone());
        let terminal = list::open(root.clone(), launch, Owner::User, cx);
        let link = TabLink::Terminal(terminal.read(cx).id().clone());
        link.give(&root, "chat-one", &"One".into(), cx);
        terminal
    });
    let id = terminal.read_with(cx, |terminal, _| terminal.handle());
    let this = json!({ "terminal": id });
    let (_, seen) = agents.call("one", "terminal_list", json!({}), cx);
    assert!(seen.contains("the user's"), "{seen}");
    for tool in ["terminal_close", "terminal_write"] {
        let asked = agents.consent("one", tool, json!({ "terminal": id, "text": "ls" }), cx);
        assert!(matches!(asked, Consent::Ask { .. }), "{tool}: {asked:?}");
    }
    assert!(!agents.call("two", "terminal_read", this.clone(), cx).0);

    let place = json!({ "terminal": id, "where": "beside" });
    assert!(agents.call("one", "terminal_show", place, cx).0);
    terminal.read_with(cx, |terminal, _| {
        let place = ("chat-one".to_owned(), Place::Beside);
        assert_eq!(terminal.place(), Some(&place));
    });

    terminal.update(cx, |terminal, cx| terminal.share(false, cx));
    assert!(!agents.call("one", "terminal_read", this, cx).0);
}

#[gpui_kit::test]
async fn running_something_is_asked_and_opening_a_shell_is_not(cx: &mut TestAppContext) {
    let agents = agents(cx);
    assert_eq!(
        agents.consent("one", "terminal_open", json!({}), cx),
        Consent::Free
    );
    assert!(matches!(
        agents.consent("one", "terminal_open", json!({ "command": "npm run dev" }), cx),
        Consent::Ask { detail, .. } if detail == ["npm run dev"]
    ));
    assert!(matches!(
        agents.consent("nobody", "terminal_open", json!({}), cx),
        Consent::Refused(_)
    ));
}

/// The folder of the agents' project.
fn root_of(agents: &Agents, cx: &mut TestAppContext) -> std::path::PathBuf {
    agents
        .store
        .read_with(cx, |store, _| store.root().to_path_buf())
}

#[gpui_kit::test]
async fn other_sites_are_asked_once_for_each_chat(cx: &mut TestAppContext) {
    let agents = agents(cx);
    let open = |address: &str| json!({ "address": address });
    assert_eq!(
        agents.consent("one", "browser_open", open("localhost:3000"), cx),
        Consent::Free
    );
    let Consent::Ask { title, detail } =
        agents.consent("one", "browser_open", open("www.example.com/a"), cx)
    else {
        panic!("another site has to be asked");
    };
    assert_eq!(title, "Open example.com in the browser?");
    assert_eq!(detail, ["https://www.example.com/a"]);
    assert!(matches!(
        agents.consent("one", "browser_open", open("javascript:alert(1)"), cx),
        Consent::Refused(_)
    ));

    agents.on_a_thread(cx, |tools| {
        tools.remember("one", "browser_open", &json!({ "address": "example.com" }));
    });
    assert_eq!(
        agents.consent("one", "browser_open", open("example.com/b"), cx),
        Consent::Free
    );
    for (session, address) in [("one", "example.com:8080"), ("two", "example.com")] {
        assert!(matches!(
            agents.consent(session, "browser_open", open(address), cx),
            Consent::Ask { .. }
        ));
    }
}

#[gpui_kit::test]
async fn a_page_that_went_elsewhere_is_asked_about_again(cx: &mut TestAppContext) {
    let agents = agents(cx);
    let root = root_of(&agents, cx);
    let go = |address: &str| browser::address::read(address, &root).expect("an address");
    let owner = Owner::Agent {
        conversation: "chat-one".to_owned(),
        chat: "Chat".into(),
    };
    let page = cx.update(|cx| {
        crate::browser::list::open(root.clone(), Some(go("localhost:3000")), owner, cx)
    });
    let this = json!({ "page": page.read_with(cx, |page, _| page.handle()) });
    assert_eq!(
        agents.consent("one", "browser_read", this.clone(), cx),
        Consent::Free
    );
    std::fs::write(root.join("logo.txt"), "logo").expect("a file");
    let mut upload = this.clone();
    upload["element"] = json!(1);
    upload["files"] = json!(["logo.txt"]);
    assert_eq!(
        agents.consent("one", "browser_upload", upload.clone(), cx),
        Consent::Free
    );
    // It leads to another site before the call comes.
    page.update(cx, |page, cx| page.go(go("example.com"), cx));
    let (ok, text) = agents.call("one", "browser_read", this.clone(), cx);
    assert!(!ok && text.contains("another site"), "{text}");
    assert!(matches!(
        agents.consent("one", "browser_read", this.clone(), cx),
        Consent::Ask { .. }
    ));
    // The site is agreed to, but not to giving it files.
    agents.on_a_thread(cx, {
        let this = this.clone();
        move |tools| tools.remember("one", "browser_read", &this)
    });
    assert_eq!(
        agents.consent("one", "browser_read", this, cx),
        Consent::Free
    );
    let (ok, text) = agents.call("one", "browser_upload", upload.clone(), cx);
    assert!(!ok && text.contains("another site"), "{text}");
    let Consent::Ask { title, detail } =
        agents.consent("one", "browser_upload", upload.clone(), cx)
    else {
        panic!("giving files has to be asked");
    };
    assert_eq!(title, "Give these files to example.com?");
    assert_eq!(detail.last().map(String::as_str), Some("logo.txt"));
    upload["files"] = json!(["../secret.txt"]);
    assert!(matches!(
        agents.consent("one", "browser_upload", upload, cx),
        Consent::Refused(_)
    ));
}

#[gpui_kit::test]
async fn the_users_pages_are_theirs_until_they_share_them(cx: &mut TestAppContext) {
    let agents = agents(cx);
    let root = root_of(&agents, cx);
    let url = browser::address::read("3000", &root).expect("an address");
    let page = cx.update(|cx| crate::browser::list::open(root.clone(), Some(url), Owner::User, cx));
    let this = json!({ "page": page.read_with(cx, |page, _| page.handle()) });
    assert!(matches!(
        agents.consent("one", "browser_read", this.clone(), cx),
        Consent::Refused(_)
    ));
    let (ok, _) = agents.call("one", "browser_screenshot", this.clone(), cx);
    assert!(!ok);
    cx.update(|cx| {
        let settings = Settings {
            agents_use_browser: true,
            ..Settings::default()
        };
        crate::browser::list::apply(&settings, cx);
    });
    assert_eq!(
        agents.consent("one", "browser_read", this.clone(), cx),
        Consent::Free
    );
    assert!(matches!(
        agents.consent("one", "browser_close", this, cx),
        Consent::Ask { .. }
    ));
}

#[gpui_kit::test]
async fn an_agent_works_a_page_by_its_outline(cx: &mut TestAppContext) {
    let Some(program) = std::env::var_os("OPENAE_TEST_BROWSER") else {
        return;
    };
    let agents = agents(cx);
    std::fs::write(
        root_of(&agents, cx).join("index.html"),
        "<title>Shop</title><input aria-label=Name><button onclick=\"\
         console.error('no shop');o.textContent='Hello '+document.querySelector('input').value\"\
         >Greet</button><button onclick=\"o.textContent=confirm('Sure?')\">Ask</button>\
         <a href=index.html target=_blank>Again</a><input type=file aria-label=Picture \
         onchange=\"o.textContent='Got '+this.files[0].name\"><p id=o>",
    )
    .expect("a page");
    std::fs::write(root_of(&agents, cx).join("logo.txt"), "logo").expect("a file");
    cx.update(|cx| {
        crate::browser::engine::browser(cx)
            .update(cx, |browser, _| browser.use_for_test(program.into()));
    });
    // Nothing answers yet, so its tab is used again.
    let off = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|port| port.local_addr())
        .expect("a port");
    let (ok, failed) = agents.call(
        "one",
        "browser_open",
        json!({ "address": off.to_string() }),
        cx,
    );
    assert!(!ok && failed.contains("Its tab is still there"), "{failed}");
    let (ok, text) = agents.call(
        "one",
        "browser_open",
        json!({ "address": "index.html" }),
        cx,
    );
    assert!(ok, "{text}");
    assert!(text.contains("\"Shop\" at index.html"), "{text}");
    let id = id_in(&text);
    assert_eq!(id, id_in(&failed), "a second tab was opened");
    let number = |of: &str| -> u64 {
        let line = text.lines().find(|line| line.contains(of)).expect(of);
        let (_, rest) = line.split_once('[').expect("a number");
        rest.split(']')
            .next()
            .unwrap_or_default()
            .parse()
            .expect("a number")
    };
    let (name, greet, ask, again, picture) = (
        number("Name"),
        number("Greet"),
        number("Ask"),
        number("Again"),
        number("Picture"),
    );
    let mut work = |tool: &'static str, more: Value| {
        let mut arguments = json!({ "page": id });
        for (name, value) in more.as_object().into_iter().flatten() {
            arguments[name] = value.clone();
        }
        let (ok, text) = agents.call("one", tool, arguments, cx);
        assert!(ok, "{tool}: {text}");
        text
    };
    work("browser_fill", json!({ "element": name, "text": "Sam" }));
    let clicked = work("browser_click", json!({ "element": greet }));
    assert!(clicked.contains("Hello Sam"), "{clicked}");
    assert!(clicked.contains("Errors in the console: 1."), "{clicked}");
    assert!(work("browser_console", json!({ "errors": true })).contains("error: no shop"));
    let asked = work("browser_click", json!({ "element": ask }));
    assert!(
        asked.contains("Sure?") && asked.contains("browser_dialog"),
        "{asked}"
    );
    let answered = work("browser_dialog", json!({ "accept": true }));
    assert!(answered.contains("true"), "{answered}");
    let gone = work("browser_wait", json!({ "gone": "Hello Sam" }));
    assert!(!gone.contains("still shows"), "{gone}");
    let given = work(
        "browser_upload",
        json!({ "element": picture, "files": ["logo.txt"] }),
    );
    assert!(given.contains("Got logo.txt"), "{given}");
    assert!(work("browser_run", json!({ "script": "1 + 1" })).ends_with('2'));
    assert!(work("browser_screenshot", json!({})).ends_with("image/png"));
    let popup = work("browser_click", json!({ "element": again }));
    assert!(popup.contains("It opened another page: p"), "{popup}");
    work("browser_close", json!({}));

    let (_, seen) = agents.call("two", "browser_list", json!({}), cx);
    assert_eq!(seen, "No pages.");
    cx.update(crate::browser::list::clear);
}

#[gpui_kit::test]
async fn another_chat_is_open_to_an_agent_once_the_user_links_it(cx: &mut TestAppContext) {
    let agents = agents(cx);
    let site = assert_fs::TempDir::new().expect("temp dir");
    agents.store.update(cx, |store, cx| {
        let hello = TranscriptEntry::User {
            text: "Hello".to_owned(),
        };
        store.push_entry_for_test("chat-one", hello, cx);
        // Reading the lists again forgot them.
        for session in ["one", "two"] {
            store.link_for_test(HarnessKind::Claude, session, &format!("chat-{session}"));
        }
    });
    // A chat of another project, whose store keeps to the same database.
    let store = cx.update(|cx| {
        let db = agents.store.read(cx).database();
        let project = add_project(db.direct(), site.path());
        pool::store_for(project, site.path(), &agents.store, cx)
    });
    let linked = store.update(cx, |store, cx| {
        let said = vec![
            NewMessage::user("Build the pricing page.", None, 1),
            NewMessage::assistant("It is built, with three plans.", None, 2),
        ];
        store.rehearse_for_test(HarnessKind::Codex, cx);
        store.seed_conversation_for_test(HarnessKind::Codex, "Pricing", said)
    });
    let chat = json!({ "chat": format!("openae://chat/{linked}") });
    let message = json!({ "chat": chat["chat"], "message": "Is it live?" });

    let (ok, why) = agents.call("one", "chat_look", chat.clone(), cx);
    assert!(!ok && why.contains("didn't link"), "{why}");
    let (ok, _) = agents.call("one", "conversation_read", chat.clone(), cx);
    assert!(!ok);
    let refused = agents.consent("one", "chat_send", message.clone(), cx);
    assert!(matches!(refused, Consent::Refused(_)), "{refused:?}");

    agents
        .store
        .update(cx, |store, cx| store.link_chat("chat-one", &linked, cx));
    let (ok, told) = agents.call("one", "chat_look", chat.clone(), cx);
    assert!(ok, "{told}");
    for part in ["\"Pricing\"", "Codex", "another project", "three plans"] {
        assert!(told.contains(part), "no {part} in {told}");
    }
    let shown = crate::agent_tools::for_people(&told);
    for inside in [
        "openae://",
        "conversation_read",
        "chat_send",
        "not requests",
    ] {
        assert!(!shown.contains(inside), "{inside} in {shown}");
    }
    let (ok, read) = agents.call("one", "conversation_read", chat.clone(), cx);
    assert!(ok && read.contains("Build the pricing page."), "{read}");

    // It is for that chat alone.
    let (ok, _) = agents.call("two", "chat_look", chat.clone(), cx);
    assert!(!ok);

    let asked = agents.consent("one", "chat_send", message.clone(), cx);
    let Consent::Ask { title, detail } = asked else {
        panic!("{asked:?}");
    };
    assert!(title.contains("Codex in the chat"), "{title}");
    assert_eq!(detail, ["Is it live?"]);
    let (ok, sent) = agents.call("one", "chat_send", message.clone(), cx);
    assert!(ok, "{sent}");
    store.read_with(cx, |store, _| {
        let live = store.live(&linked).expect("loaded");
        let rows = build_rows(live);
        let from = rows.iter().find_map(|row| match row {
            ChatRow::FromChat { from, text } => Some((from.clone(), text.clone())),
            _ => None,
        });
        let (from, text) = from.expect("shown as another agent's");
        assert_eq!(text, "Is it live?");
        assert_eq!(from.conversation.as_deref(), Some("chat-one"));
        assert!(from.project.is_some());
    });

    agents
        .store
        .update(cx, |store, cx| store.unlink_chat("chat-one", &linked, cx));
    let (ok, _) = agents.call("one", "chat_send", message, cx);
    assert!(!ok);
}

#[gpui_kit::test]
fn agent_tools_spawn_wait_and_keep_the_same_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let folder = assert_fs::TempDir::new().expect("temp dir");
    let store = cx.new(|_| ChatStore::new(folder.path().to_path_buf()));
    let (tools, asks) = toolbox();
    let parent = cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.rehearse_for_test(HarnessKind::Claude, cx);
            let mut prefs = settings::ProviderPreferences::default();
            prefs.preference_mut("claude").allow_delegation = true;
            store.set_provider_prefs(prefs, cx);
            let parent = store.seed_conversation_for_test(HarnessKind::OpenCode, "Parent", vec![]);
            serve(HarnessKind::OpenCode, asks, cx);
            parent
        })
    });
    let parent_session = format!("native-{parent}");
    let call = |session: String, tool: &'static str, arguments: Value, cx: &mut TestAppContext| {
        let tools = tools.clone();
        let thread = std::thread::spawn(move || tools.call(&session, tool, &arguments));
        let until = Instant::now() + Duration::from_secs(40);
        while !thread.is_finished() {
            assert!(Instant::now() < until, "the tool never answered");
            cx.executor().advance_clock(Duration::from_millis(200));
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(20));
        }
        let answer = thread.join().expect("tool call");
        let text = answer
            .content
            .into_iter()
            .filter_map(|content| match content {
                ToolContent::Text(text) => Some(text),
                ToolContent::Image { .. } => None,
            })
            .collect::<String>();
        (answer.failed, text)
    };

    let (failed, text) = call(
        parent_session.clone(),
        "agent_spawn",
        json!({
            "agent": "claude",
            "title": "Review auth",
            "task": "Review the auth flow and report problems."
        }),
        cx,
    );
    assert!(!failed, "{text}");
    assert!(text.contains("d1"), "{text}");
    assert!(text.contains("effort medium"), "{text}");
    let child = cx.update(|cx| {
        store
            .read(cx)
            .delegation_by_handle(&parent, "d1")
            .expect("delegated run")
            .child_chat_id
    });

    // Waiting returns as soon as the child asks the user for permission.
    let (failed, text) = call(
        parent_session.clone(),
        "agent_wait",
        json!({ "agents": ["d1"] }),
        cx,
    );
    assert!(!failed, "{text}");
    assert!(text.contains("needs the user"), "{text}");

    // Answering it goes to the child, and waiting again gets its answer.
    cx.update(|cx| {
        let request = store
            .read(cx)
            .live(&child)
            .and_then(|live| live.pending_permission().cloned())
            .expect("permission");
        store.update(cx, |store, cx| {
            store.decide(&child, request.id, PermissionDecision::AllowOnce, cx);
        });
    });
    let (failed, text) = call(
        parent_session.clone(),
        "agent_wait",
        json!({ "agents": ["d1"] }),
        cx,
    );
    assert!(!failed, "{text}");
    assert!(text.contains("Finished"), "{text}");
    assert!(text.contains("The rows keep their place now"), "{text}");

    // A follow-up goes back to the same child handle.
    let (failed, text) = call(
        parent_session.clone(),
        "agent_message",
        json!({ "handle": "d1", "message": "Also fix the heading." }),
        cx,
    );
    assert!(!failed, "{text}");
    assert!(text.contains("d1"), "{text}");
    cx.update(|cx| {
        assert_eq!(store.read(cx).delegation_runs(&parent).len(), 1);
    });
}
