//! Browser tabs without a screen. What needs a real Chromium runs when
//! `OPENAE_TEST_BROWSER` names one.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use browser::address;
use gpui_kit::component::dock::{BasePanel as _, PanelInfo};
use gpui_kit::prelude::*;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::engine::browser as the_browser;
use super::live::WebPage;
use super::{BrowserPanel, list};
use crate::agent_tools::Owner;
use crate::tab::TabPanel as _;

/// A tab in a window of its own.
fn tab(
    page: Entity<WebPage>,
    cx: &mut TestAppContext,
) -> (Entity<BrowserPanel>, VisualTestContext) {
    let mut panel = None;
    let window = cx.add_window(|window, cx| {
        let made = cx.new(|cx| BrowserPanel::new(page, window, cx));
        panel = Some(made.clone());
        gpui_kit::component::Root::new(made, window, cx)
    });
    let cx = VisualTestContext::from_window(window.into(), cx);
    (panel.expect("a tab"), cx)
}

fn saved(panel: &Entity<BrowserPanel>, cx: &mut VisualTestContext) -> serde_json::Value {
    let state = panel.read_with(cx, |panel, cx| panel.dump(cx));
    match state.info {
        PanelInfo::Panel(info) => info["address"].clone(),
        _ => panic!("not a tab"),
    }
}

#[gpui_kit::test]
async fn only_addresses_on_this_computer_are_saved(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let folder = assert_fs::TempDir::new().expect("temp dir");
    let root = folder.path().to_path_buf();
    let agent = Owner::Agent {
        conversation: "one".to_owned(),
        chat: "Chat".into(),
    };
    for (typed, owner, kept) in [
        ("3000", Owner::User, true),
        ("example.com/secret?token=1", Owner::User, false),
        ("3000", agent, false),
    ] {
        let url = address::read(typed, &root).expect("an address");
        let page = cx.update(|cx| list::open(root.clone(), Some(url), owner, cx));
        let (panel, mut cx) = tab(page, cx);
        assert_eq!(saved(&panel, &mut cx).is_string(), kept, "{typed}");
    }
}

#[gpui_kit::test]
async fn a_page_opens_draws_and_closes(cx: &mut TestAppContext) {
    let Some(program) = std::env::var_os("OPENAE_TEST_BROWSER").map(PathBuf::from) else {
        return;
    };
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let folder = assert_fs::TempDir::new().expect("temp dir");
    let root = folder.path().to_path_buf();
    std::fs::write(
        root.join("index.html"),
        "<title>Shop</title><body style='background:#204060'>Lamp",
    )
    .expect("a page");
    let url = address::read("index.html", &root).expect("an address");
    let page = cx.update(|cx| {
        the_browser(cx).update(cx, |browser, _| browser.use_for_test(program));
        list::open(root.clone(), Some(url), Owner::User, cx)
    });
    let (panel, mut cx) = tab(page.clone(), cx);
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        let there = page.read_with(&cx, |page, _| {
            page.picture().is_some() && page.state().title == "Shop"
        });
        if there {
            break;
        }
        assert!(Instant::now() < until, "the page never showed");
        std::thread::sleep(Duration::from_millis(20));
    }
    let label = panel.read_with(&cx, |panel, cx| panel.tab_face(cx).0);
    assert_eq!(label, "Shop");
    let id = page.read_with(&cx, |page, _| page.id().clone());
    cx.update(|_, cx| list::end(&page, cx));
    cx.update(|_, cx| {
        assert!(list::find(&id, cx).is_none());
        list::clear(cx);
    });
}
