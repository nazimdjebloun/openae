//! The tools as a provider calls them, with real shells behind them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use agent::{Consent, ToolAnswer, ToolContent, Toolbox};
use gpui_kit::prelude::*;
use gpui_kit::{Entity, TestAppContext};
use serde_json::{Value, json};
use settings::Settings;
use terminal::Launch;

use super::{serve, toolbox};
use crate::chat::store::{ChatStore, HarnessKind};
use crate::terminals::{Owner, list};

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
        assert!(typed.contains("second4"), "{typed}");
        assert!(!typed.contains("first2"), "{typed}");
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
