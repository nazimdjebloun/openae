use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

use super::*;

/// A pull request the tab could be showing, all parts read.
fn fake_read() -> Read {
    Read {
        pull: PullRequest {
            number: 7,
            title: "Overhaul the panel".into(),
            state: PrState::Open,
            draft: false,
            author: "me".into(),
            base: "main".into(),
            head: "app/panel".into(),
            head_branch: "app/panel".into(),
            head_sha: "0123456789abcdef".into(),
            labels: Vec::new(),
            reviewers: Vec::new(),
            assignees: Vec::new(),
            milestone: None,
            body: Some("It changes the panel.".into()),
            merge_state: Some("clean".into()),
            commits: Some(1),
            additions: Some(2),
            deletions: Some(1),
            changed_files: Some(1),
            comments: Some(0),
            created_at: None,
            updated_at: None,
            url: "https://github.com/a/b/pull/7".into(),
        },
        files: Part::Ready(Vec::new()),
        comments: Part::Ready(Vec::new()),
        reviews: Part::Ready(Vec::new()),
        review_comments: Part::Ready(Vec::new()),
        commits: Part::Ready(vec![PrCommit {
            sha: "0123456789abcdef".into(),
            title: "The only commit".into(),
            author: "me".into(),
            authored_at: None,
            url: "https://github.com/a/b/commit/0123456".into(),
        }]),
        checks: Part::Ready(CheckSummary::default()),
        check_runs: Part::Ready(Vec::new()),
        threads: Vec::new(),
        head_gone: false,
        pull_landed: true,
    }
}

#[gpui_kit::test]
fn the_commits_tab_draws_unselected_rows(cx: &mut TestAppContext) {
    // Unselected rows get one hover style. A second one inside the same
    // element trips GPUI's "hover style already set" debug assertion.
    cx.update(|cx| {
        gpui_kit::init(cx);
    });
    let built = std::rc::Rc::new(std::cell::RefCell::new(None));
    let captured = built.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let repo_store = cx.new(|cx| crate::git::repo_store::RepoStore::new(".".into(), cx));
        let store = cx.new(|cx| super::super::forge_store::ForgeStore::new(repo_store, cx));
        let mut panel = PullRequestPanel::new(store, 7, window, cx);
        panel.read = Some(fake_read());
        panel.tab = PrTab::Commits;
        let entity = cx.entity();
        *captured.borrow_mut() = Some(entity);
        panel
    });
    let _panel = built.borrow_mut().take().expect("the build ran");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| window.render_frame(cx));
}
