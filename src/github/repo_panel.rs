//! A repo's overview in a tab: description, topics, the facts (visibility,
//! default branch, stars, forks, license, website), its languages, the
//! latest release, what is open now, and the README. Read when opened and
//! on Refresh. Not saved with the layout.

use super::images::{Images, prepare_markdown};
use crate::tab::TabPanel;
use crate::ui::Button;
use forge::{Forge, Readme, Release, RemoteRepo, Repository};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, EventEmitter, FocusHandle, Focusable, Hsla, SharedString,
    Subscription, Window, div,
};

use super::forge_store::{ForgeChanged, ForgeStore};
use super::panel::{Need, explain, since};
use super::pr_panel::{markdown_with, section_title};
use super::reads::{Lane, Reads};
use super::widgets::trouble;
use crate::tab::TabActivated;
use crate::ui::runtime::{self, Appearance};
use crate::ui::tokens;
use crate::ui::{self, chip, color, size, space, text};

#[derive(Clone)]
struct Read {
    repository: Repository,
    languages: Vec<(String, u64)>,
    /// Why the languages section is empty, when its read failed.
    languages_note: Option<SharedString>,
    release: Option<Release>,
    /// Why there is no release line, when its read failed (vs none released).
    release_note: Option<SharedString>,
    readme: Option<Readme>,
    /// Why there is no README, when its read failed (vs simply absent).
    readme_note: Option<SharedString>,
    /// The GitHub repo the README came from, and the client that read it.
    remote: RemoteRepo,
    forge: std::sync::Arc<dyn Forge>,
}

pub struct RepoPanel {
    store: Entity<ForgeStore>,
    read: Option<Read>,
    error: Option<SharedString>,
    reads: Reads,
    /// There was no sign-in to read with: read once there is.
    waiting: bool,
    /// Another number makes README pictures load again after a refresh.
    images_version: u32,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for RepoPanel {}
impl EventEmitter<TabActivated> for RepoPanel {}

impl Focusable for RepoPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for RepoPanel {
    /// Saved in layouts: never change it.
    fn panel_name(&self) -> &'static str {
        "github-repo"
    }

    fn dump(&self, cx: &App) -> PanelState {
        self.store.read(cx).saved_tab(self.panel_name(), None, cx)
    }
}

impl RepoPanel {
    pub fn new(store: Entity<ForgeStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
            // The open counts come from the store's lists.
            cx.subscribe(&store, |this: &mut Self, _, _: &ForgeChanged, cx| {
                if this.waiting {
                    this.refresh(cx);
                }
                cx.notify();
            }),
        ];
        let mut this = Self {
            store,
            read: None,
            error: None,
            reads: Reads::default(),
            waiting: false,
            images_version: 0,
            focus,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    pub fn store(&self) -> &Entity<ForgeStore> {
        &self.store
    }

    /// The tab's label.
    pub fn title(&self, cx: &App) -> SharedString {
        match self.store.read(cx).remote() {
            Some((_, repo)) => repo.full_name().into(),
            None => "Repository".into(),
        }
    }

    const READS: Lane<Self> = Lane {
        reads: |this| &mut this.reads,
        again: Self::refresh,
        done: |_, _| {},
    };

    /// The user asks for it anew: a read that looks stuck is given up.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if Self::READS.give_up(self) {
            self.store.read(cx).reconnect(cx);
        }
        self.error = None;
        self.refresh(cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let client = self.store.read(cx).client(cx);
        self.waiting = client.is_err();
        let (repo, forge) = match client {
            Ok(client) => client,
            Err(note) => {
                self.error = Some(note);
                cx.notify();
                return;
            }
        };
        if !Self::READS.begin(self, cx) {
            return;
        }
        let read_remote = repo.clone();
        let read_forge = std::sync::Arc::clone(&forge);
        Self::READS.read(
            self,
            cx,
            move || {
                std::thread::scope(|scope| {
                    let repository = scope.spawn(|| forge.repository(&repo));
                    let languages = scope.spawn(|| forge.languages(&repo));
                    let release = scope.spawn(|| forge.latest_release(&repo));
                    let readme = scope.spawn(|| forge.readme(&repo));
                    let repository = repository.join().unwrap_or_else(|_| {
                        Err(forge::ForgeError::Decode(
                            "reading the repository failed".to_owned(),
                        ))
                    })?;
                    let decode =
                        || forge::ForgeError::Decode("reading the repository failed".into());
                    let (languages, languages_note) = match languages
                        .join()
                        .unwrap_or_else(|_| Err(decode()))
                    {
                        Ok(languages) => (languages, None),
                        Err(error) => (Vec::new(), Some(explain(&error, Need::Repository).into())),
                    };
                    let (release, release_note) =
                        match release.join().unwrap_or_else(|_| Err(decode())) {
                            Ok(release) => (release, None),
                            Err(error) => (None, Some(explain(&error, Need::Repository).into())),
                        };
                    let (readme, readme_note) =
                        match readme.join().unwrap_or_else(|_| Err(decode())) {
                            Ok(readme) => (readme, None),
                            Err(error) => (None, Some(explain(&error, Need::Repository).into())),
                        };
                    Ok::<_, forge::ForgeError>(Read {
                        repository,
                        languages,
                        languages_note,
                        release,
                        release_note,
                        readme,
                        readme_note,
                        remote: read_remote,
                        forge: read_forge,
                    })
                })
            },
            |this, answer, _| match answer {
                Ok(read) => {
                    this.read = Some(read);
                    this.error = None;
                    this.images_version = this.images_version.wrapping_add(1);
                }
                Err(error) => this.error = Some(explain(&error, Need::Repository).into()),
            },
        );
        cx.notify();
    }

    fn header(&self, repository: &Repository, cx: &mut Context<Self>) -> AnyElement {
        let url = repository.url.clone();
        let visibility = if repository.private {
            "Private"
        } else {
            "Public"
        };
        // Which remote this repo is read from: a picker when the clone
        // has more than one GitHub remote (it lived in the sidebar
        // before, which no longer shows it).
        let (remotes, current_remote) = {
            let store = self.store.read(cx);
            (
                store.github_remotes(cx),
                store.remote().map(|(name, _)| name.clone()),
            )
        };
        let name_element: AnyElement = if remotes.len() > 1 {
            let picker = self.store.downgrade();
            let current = current_remote.clone();
            Button::new("repo-remote")
                .label(repository.full_name.clone())
                .ghost()
                .small()
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for (name, other) in &remotes {
                        let (picker, name) = (picker.clone(), name.clone());
                        let checked = current.as_deref() == Some(name.as_str());
                        menu = menu.item(
                            PopupMenuItem::new(format!("{name} · {}", other.full_name()))
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    picker
                                        .update(cx, |store, cx| {
                                            store.choose_remote(name.clone(), cx);
                                        })
                                        .ok();
                                }),
                        );
                    }
                    menu
                })
                .into_any_element()
        } else {
            div()
                .text_size(text::lg())
                .text_color(color::text())
                .child(repository.full_name.clone())
                .into_any_element()
        };
        v_flex()
            .gap(space::s2())
            .child(
                h_flex()
                    .gap(space::s2())
                    .items_center()
                    .child(
                        Icon::new(Lucide::Github)
                            .size(size::icon())
                            .text_color(color::text()),
                    )
                    .child(name_element)
                    .child(chip(visibility, color::text_secondary()))
                    .when(repository.archived, |line| {
                        line.child(chip("Archived", color::warning()))
                    })
                    .child(div().flex_1())
                    .when(self.reads.going(), |line| {
                        line.child(
                            div()
                                .text_size(text::xs())
                                .text_color(color::text_tertiary())
                                .child("updating…"),
                        )
                    })
                    .child(
                        ui::icon_menu_button("repo-refresh", Lucide::RefreshCw, "Refresh", cx)
                            .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
                    )
                    .child(
                        ui::icon_button("repo-web", Lucide::ExternalLink, "Open on GitHub")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
            )
            .children(
                repository.description.clone().map(|description| {
                    div().text_color(color::text_secondary()).child(description)
                }),
            )
            .when(!repository.topics.is_empty(), |column| {
                column.child(
                    h_flex().gap(space::s1()).flex_wrap().children(
                        repository
                            .topics
                            .iter()
                            .map(|topic| chip(topic, color::accent())),
                    ),
                )
            })
            .into_any_element()
    }

    fn facts(&self, repository: &Repository, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let open_pulls = store
            .pulls()
            .value()
            .filter(|_| store.pull_state() == forge::ListState::Open)
            .map(|pulls| pulls.len());
        let open_issues = store
            .issues()
            .value()
            .filter(|_| store.issue_state() == forge::ListState::Open)
            .map(|issues| issues.len());
        let mut facts: Vec<(Lucide, String)> = vec![
            (
                Lucide::GitBranch,
                format!("default branch {}", repository.default_branch),
            ),
            (Lucide::Star, format!("{} stars", repository.stars)),
            (Lucide::GitFork, format!("{} forks", repository.forks)),
        ];
        if let Some(pulls) = open_pulls {
            facts.push((
                Lucide::GitPullRequest,
                format!("{pulls} open pull requests"),
            ));
        }
        if let Some(issues) = open_issues {
            facts.push((Lucide::CircleDot, format!("{issues} open issues")));
        }
        if let Some(license) = &repository.license {
            facts.push((Lucide::Scale, license.clone()));
        }
        let access = if repository.is_admin {
            "you administer it"
        } else if repository.can_push {
            "you can push"
        } else {
            "read only for you"
        };
        facts.push((Lucide::Key, access.to_owned()));
        h_flex()
            .gap(space::s4())
            .flex_wrap()
            .text_size(text::sm())
            .text_color(color::text_secondary())
            .children(facts.into_iter().map(|(icon, words)| {
                h_flex()
                    .gap(space::s1())
                    .items_center()
                    .child(
                        Icon::new(icon)
                            .size(size::icon_sm())
                            .text_color(color::text_tertiary()),
                    )
                    .child(words)
            }))
            .children(repository.homepage.clone().map(|homepage| {
                let open = homepage.clone();
                h_flex()
                    .id("repo-homepage")
                    .gap(space::s1())
                    .items_center()
                    .cursor_pointer()
                    .text_color(color::accent())
                    .on_click(move |_, _, cx| cx.open_url(&open))
                    .child(Icon::new(Lucide::Globe).size(size::icon_sm()))
                    .child(homepage)
            }))
            .into_any_element()
    }
}

impl Render for RepoPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(read) = self.read.clone() else {
            let line = trouble(
                self.error.clone(),
                self.reads.slow(),
                cx.listener(|this, _, _, cx| this.restart(cx)),
            );
            let reading = line.is_none().then(|| ui::note("Reading the repo…"));
            return div()
                .size_full()
                .track_focus(&self.focus)
                .children(line)
                .children(reading)
                .into_any_element();
        };
        div()
            .id("repo-scroll")
            .size_full()
            .track_focus(&self.focus)
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .p(space::s4())
                    .gap(space::s4())
                    .max_w(tokens::github::REPO_PAGE)
                    .children(trouble(
                        self.error.clone(),
                        false,
                        cx.listener(|this, _, _, cx| this.restart(cx)),
                    ))
                    .child(self.header(&read.repository, cx))
                    .child(self.facts(&read.repository, cx))
                    .when(!read.languages.is_empty(), |column| {
                        column.child(languages(&read.languages))
                    })
                    .children(read.languages_note.clone().map(ui::note_line))
                    .children(read.release.as_ref().map(release))
                    .children(read.release_note.clone().map(ui::note_line))
                    .child(match read.readme.clone() {
                        Some(readme) => {
                            let images = Images::new(
                                read.forge.clone(),
                                read.remote.clone(),
                                readme.path.clone(),
                                Some(read.repository.default_branch.clone()),
                                self.images_version,
                            );
                            let dark = runtime::palette().appearance == Appearance::Dark;
                            let body = prepare_markdown(&readme.markdown, dark);
                            v_flex()
                                .gap(space::s1())
                                .child(section_title("README".to_owned()))
                                .child(markdown_with("repo-readme", body, move |address| {
                                    images.source(address)
                                }))
                                .into_any_element()
                        }
                        None => match &read.readme_note {
                            Some(note) => ui::note_line(note.clone()).into_any_element(),
                            None => ui::note("No README").into_any_element(),
                        },
                    }),
            )
            .into_any_element()
    }
}

/// A bar of the languages' shares, then each by name and percent.
fn languages(languages: &[(String, u64)]) -> AnyElement {
    let total: u64 = languages.iter().map(|(_, bytes)| bytes).sum::<u64>().max(1);
    // The top few by name; the rest as one.
    let mut shown: Vec<(String, f32)> = languages
        .iter()
        .take(6)
        .map(|(name, bytes)| (name.clone(), *bytes as f32 / total as f32))
        .collect();
    let rest: f32 = 1. - shown.iter().map(|(_, share)| share).sum::<f32>();
    if rest > 0.001 {
        shown.push(("Other".to_owned(), rest));
    }
    let tints: Vec<Hsla> = shown
        .iter()
        .enumerate()
        .map(|(ix, (name, _))| language_tint(name, ix))
        .collect();
    v_flex()
        .gap(space::s2())
        .child(section_title("Languages".to_owned()))
        .child(
            h_flex()
                .h(tokens::github::LANGUAGE)
                .w_full()
                .rounded(crate::ui::tokens::radius::MD)
                .overflow_hidden()
                .children(shown.iter().zip(&tints).map(|((_, share), tint)| {
                    div().h_full().w(gpui_kit::relative(*share)).bg(*tint)
                })),
        )
        .child(
            h_flex()
                .gap(space::s4())
                .flex_wrap()
                .text_size(text::sm())
                .text_color(color::text_secondary())
                .children(shown.iter().zip(&tints).map(|((name, share), tint)| {
                    h_flex()
                        .gap(space::s1())
                        .items_center()
                        .child(
                            div()
                                .size(tokens::github::LANGUAGE)
                                .rounded_full()
                                .bg(*tint),
                        )
                        .child(format!("{name} {:.1}%", share * 100.))
                })),
        )
        .into_any_element()
}

/// GitHub's own language colours where known; a quiet rotation otherwise.
fn language_tint(name: &str, ix: usize) -> Hsla {
    const KNOWN: &[(&str, u32)] = &[
        ("Rust", 0xdea584),
        ("Python", 0x3572a5),
        ("JavaScript", 0xf1e05a),
        ("TypeScript", 0x3178c6),
        ("Go", 0x00add8),
        ("Java", 0xb07219),
        ("C", 0x555555),
        ("C++", 0xf34b7d),
        ("C#", 0x178600),
        ("Ruby", 0x701516),
        ("Shell", 0x89e051),
        ("HTML", 0xe34c26),
        ("CSS", 0x663399),
        ("Lua", 0x2c2d72),
        ("Nix", 0x5277c3),
        ("Makefile", 0x427819),
        ("Dockerfile", 0x384d54),
        ("Zig", 0xec915c),
        ("Swift", 0xf05138),
        ("Kotlin", 0xa97bff),
        ("PHP", 0x4f5d95),
        ("Vue", 0x41b883),
        ("Other", 0x9ca3af),
    ];
    if let Some((_, rgb)) = KNOWN.iter().find(|(known, _)| *known == name) {
        return gpui_kit::rgb(*rgb).into();
    }
    const TINTS: [u32; 7] = [
        0x60a5fa, 0xf59e0b, 0x34d399, 0xf472b6, 0xa78bfa, 0xf87171, 0x9ca3af,
    ];
    gpui_kit::rgb(TINTS[ix % TINTS.len()]).into()
}

fn release(release: &Release) -> AnyElement {
    let url = release.url.clone();
    v_flex()
        .gap(space::s1())
        .child(section_title("Latest release".to_owned()))
        .child(
            h_flex()
                .id("repo-release")
                .gap(space::s2())
                .items_center()
                .cursor_pointer()
                .on_click(move |_, _, cx| cx.open_url(&url))
                .child(
                    Icon::new(Lucide::Tag)
                        .size(size::icon_sm())
                        .text_color(color::success()),
                )
                .child(div().text_color(color::text()).child(release.name.clone()))
                .when(release.name != release.tag, |line| {
                    line.child(
                        div()
                            .text_color(color::text_tertiary())
                            .child(release.tag.clone()),
                    )
                })
                .when(release.prerelease, |line| {
                    line.child(chip("Pre-release", color::warning()))
                })
                .child(
                    div()
                        .text_size(text::sm())
                        .text_color(color::text_tertiary())
                        .child(since(release.published_at)),
                ),
        )
        .into_any_element()
}

impl TabPanel for RepoPanel {
    fn tab_face(&self, cx: &App) -> (SharedString, AnyElement) {
        let icon = crate::tab::tab_icon(gpui_kit::assets::IconName::Github);
        (self.title(cx), icon.into_any_element())
    }
}
