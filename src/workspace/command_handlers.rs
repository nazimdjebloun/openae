//! Command handlers for the workspace.

use gpui_kit::component::Placement;
use gpui_kit::component::command::CommandState;
use gpui_kit::prelude::*;
use gpui_kit::{Div, Focusable, Window};

use crate::commands::{
    CloseAllTabs, CloseTab, CollapseFolders, CommandPalette, DismissCommandPalette, FocusPane1,
    FocusPane2, FocusPane3, GoToFile, GoToLine, MoveTabToNextPane, NewBrowserTab, NewChat,
    NewTerminal, NextTab, OpenDesignSystem, OpenDiff, OpenFolder, OpenLatestRun,
    OpenRepositoryOverview, OpenSettings, OpenUsage, PreviousTab, RefreshSourceControl,
    ReopenClosedTab, RevealActiveFile, ShowChats, ShowExplorer, ShowFileHistory, ShowGitHub,
    ShowGitHubCi, ShowHistory, ShowLineCommit, ShowSourceControl, ShowWorktrees, SplitDown,
    SplitRight, StageAll, ToggleDiffMode, ToggleDiffWrap, ToggleInlineBlame, TogglePreview,
    ToggleSidebar, UnstageAll,
};
use crate::git::repo_store::GitWrite;
use crate::github::panel::GitHubTab;
use crate::workspace::Panel;

use super::Workspace;

impl Workspace {
    // Command palette --------------------------------------------------------

    pub(super) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return;
        }
        let state = cx.new(|cx| CommandState::new(window, cx));
        let previous = window.focused(cx);
        state.update(cx, |state, cx| state.focus(window, cx));
        self.palette = Some((state, previous));
        cx.notify();
    }

    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((state, previous)) = self.palette.take() else {
            return;
        };
        // Give focus back, unless the command that ran already moved it.
        if state.focus_handle(cx).contains_focused(window, cx) {
            match previous {
                Some(previous) => window.focus(&previous, cx),
                None => window.focus(&self.focus, cx),
            }
        }
        cx.notify();
    }

    // Settings overlay -------------------------------------------------------

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_at(crate::settings_window::Category::General, window, cx);
    }

    pub(super) fn open_settings_at(
        &mut self,
        category: crate::settings_window::Category,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The overlay opens over the pointer, so this window never sees the
        // rail button leave: drop the button's tooltip.
        self.rail_tooltip_key = self.rail_tooltip_key.wrapping_add(1);
        if let Some((panel, previous)) = self.settings_panel.as_ref() {
            let focus = panel.focus_handle(cx);
            let _ = previous;
            window.focus(&focus, cx);
            cx.notify();
            return;
        }
        if self.usage_panel.is_some() {
            self.close_usage(window, cx);
        }
        let previous = window.focused(cx);
        let panel = crate::settings_window::embedded(self.settings.clone(), category, window, cx);
        cx.subscribe_in(
            &panel,
            window,
            |this, _, _: &crate::settings_window::SettingsClosed, window, cx| {
                this.close_settings(window, cx);
            },
        )
        .detach();
        let focus = panel.focus_handle(cx);
        window.focus(&focus, cx);
        self.settings_panel = Some((panel, previous));
        cx.notify();
    }

    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((panel, previous)) = self.settings_panel.take() else {
            return;
        };
        if panel.focus_handle(cx).contains_focused(window, cx) {
            match previous {
                Some(previous) => window.focus(&previous, cx),
                None => window.focus(&self.focus, cx),
            }
        }
        cx.notify();
    }

    // Usage overlay ----------------------------------------------------------

    pub(super) fn open_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rail_tooltip_key = self.rail_tooltip_key.wrapping_add(1);
        if let Some((view, _)) = self.usage_panel.as_ref() {
            let focus = view.focus_handle(cx);
            window.focus(&focus, cx);
            cx.notify();
            return;
        }
        if self.settings_panel.is_some() {
            self.close_settings(window, cx);
        }
        let previous = window.focused(cx);
        let view = crate::usage::embedded(self.settings.clone(), window, cx);
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &crate::usage::UsageEvent, window, cx| match event {
                crate::usage::UsageEvent::Closed => this.close_usage(window, cx),
                crate::usage::UsageEvent::OpenProviders => {
                    this.close_usage(window, cx);
                    this.open_settings_at(crate::settings_window::Category::Providers, window, cx);
                }
            },
        )
        .detach();
        let focus = view.focus_handle(cx);
        window.focus(&focus, cx);
        self.usage_panel = Some((view, previous));
        cx.notify();
    }

    pub(super) fn close_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_view, previous)) = self.usage_panel.take() else {
            return;
        };
        match previous {
            Some(previous) => window.focus(&previous, cx),
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    // Commands ---------------------------------------------------------------

    /// Registers a handler for every command in [`COMMANDS`](crate::commands::COMMANDS).
    pub(super) fn command_handlers(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &CommandPalette, window, cx| {
            this.toggle_palette(window, cx);
        }))
        .on_action(cx.listener(|this, _: &DismissCommandPalette, window, cx| {
            this.close_palette(window, cx);
        }))
        .on_action(cx.listener(|this, _: &GoToFile, window, cx| {
            this.open_quick_open(window, cx);
        }))
        .on_action(cx.listener(|this, _: &GoToFile, window, cx| {
            this.open_quick_open(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
        .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
            this.open_settings(window, cx);
        }))
        .on_action(cx.listener(|this, _: &OpenUsage, window, cx| {
            this.open_usage(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ReopenClosedTab, window, cx| {
            this.reopen_closed_tab(window, cx);
        }))
        .on_action(cx.listener(|this, _: &GoToLine, window, cx| {
            this.go_to_line_prompt(window, cx);
        }))
        .on_action(cx.listener(|this, _: &RevealActiveFile, window, cx| {
            if let Some(path) = this.active_file_path(cx) {
                this.reveal(&path, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ShowExplorer, window, cx| {
            this.show_panel(Panel::Files, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowSourceControl, window, cx| {
            this.show_panel(Panel::SourceControl, window, cx);
        }))
        .on_action(cx.listener(|this, _: &OpenDesignSystem, window, cx| {
            this.open_design_system(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowWorktrees, window, cx| {
            this.open_worktrees(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowChats, window, cx| {
            this.show_panel(Panel::Chats, window, cx);
        }))
        .on_action(cx.listener(|this, _: &NewChat, window, cx| {
            this.new_chat(window, cx);
        }))
        .on_action(cx.listener(|this, _: &NewTerminal, window, cx| {
            this.new_terminal(window, cx);
        }))
        .on_action(cx.listener(|this, _: &NewBrowserTab, window, cx| {
            this.new_page(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowGitHub, window, cx| {
            this.show_panel(Panel::GitHub, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowGitHubCi, window, cx| {
            this.show_panel(Panel::GitHub, window, cx);
            this.selected_repo()
                .github
                .update(cx, |panel, cx| panel.select_tab(GitHubTab::Actions, cx));
        }))
        .on_action(cx.listener(|this, _: &OpenLatestRun, window, cx| {
            let github = this.selected_repo().github.clone();
            if let Some(ci) = github.read(cx).branch_ci(cx) {
                let store = github.read(cx).forge_store();
                this.open_run(&store, ci.id, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &OpenRepositoryOverview, window, cx| {
            let store = this.selected_repo().github.read(cx).forge_store();
            this.open_overview(&store, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowHistory, window, cx| {
            this.open_history(None, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowFileHistory, window, cx| {
            if let Some(path) = this.active_file_path(cx) {
                this.open_file_history(&path, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ShowLineCommit, window, cx| {
            let Some(view) = this.active_file_view(cx) else {
                return;
            };
            // With the inline blame off the blame isn't read yet: wait for it.
            let commit = view.update(cx, |view, cx| view.line_commit_when_ready(cx));
            cx.spawn_in(window, async move |this, cx| {
                if let Some(commit) = commit.await {
                    this.update_in(cx, |this, window, cx| {
                        this.open_history(Some(commit), window, cx);
                    })
                    .ok();
                }
            })
            .detach();
        }))
        .on_action(cx.listener(|this, _: &TogglePreview, window, cx| {
            if let Some(file) = this.active_file(cx) {
                file.update(cx, |file, cx| file.toggle_preview(window, cx));
            } else if let Some(diff) = this.active_diff(cx) {
                diff.update(cx, |diff, cx| diff.toggle_pictures(window, cx));
            }
        }))
        .on_action(cx.listener(|this, _: &ToggleInlineBlame, _, cx| {
            this.toggle_inline_blame(cx);
        }))
        .on_action(cx.listener(|this, _: &OpenFolder, window, cx| {
            this.open_folder(window, cx);
        }))
        .on_action(cx.listener(|this, _: &StageAll, _, cx| {
            this.selected_repo()
                .store
                .update(cx, |repo, cx| repo.write(GitWrite::StageAll, cx));
        }))
        .on_action(cx.listener(|this, _: &UnstageAll, _, cx| {
            this.selected_repo()
                .store
                .update(cx, |repo, cx| repo.write(GitWrite::UnstageAll, cx));
        }))
        .on_action(cx.listener(|this, _: &RefreshSourceControl, window, cx| {
            // A refresh also finds repos cloned into the folder since.
            this.sync_repos(window, cx);
            this.refresh_repos(cx);
        }))
        .on_action(cx.listener(|this, _: &CollapseFolders, _, cx| {
            this.tree.update(cx, |tree, cx| tree.collapse_all(cx));
        }))
        .on_action(cx.listener(|this, _: &CloseTab, window, cx| this.close_tab(window, cx)))
        .on_action(cx.listener(|this, _: &CloseAllTabs, window, cx| {
            if this
                .dock
                .read(cx)
                .is_empty(gpui_kit::component::dock::DockPlacement::Center, cx)
            {
                return;
            }
            let workspace = cx.entity().downgrade();
            crate::ui::confirm(
                window,
                cx,
                "Close all tabs?",
                "This will close every open tab in every pane.",
                "Close all",
                false,
                move |window, cx| {
                    workspace
                        .update(cx, |this, cx| this.close_all_tabs(window, cx))
                        .ok();
                },
            );
        }))
        .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(1, window, cx)))
        .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
            this.cycle_tab(-1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
            this.split(Placement::Right, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
            this.split(Placement::Bottom, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveTabToNextPane, window, cx| {
            this.move_to_next_pane(window, cx);
        }))
        .on_action(cx.listener(|this, _: &FocusPane1, window, cx| this.focus_pane(0, window, cx)))
        .on_action(cx.listener(|this, _: &FocusPane2, window, cx| this.focus_pane(1, window, cx)))
        .on_action(cx.listener(|this, _: &FocusPane3, window, cx| this.focus_pane(2, window, cx)))
        .on_action(cx.listener(|this, _: &OpenDiff, window, cx| {
            this.open_diff_for_current(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleDiffMode, _, cx| {
            if let Some(diff) = this.active_diff(cx) {
                diff.update(cx, |diff, cx| diff.toggle_side_by_side(cx));
            }
        }))
        .on_action(cx.listener(|this, _: &ToggleDiffWrap, _, cx| {
            if let Some(diff) = this.active_diff(cx) {
                diff.update(cx, |diff, cx| diff.toggle_wrap(cx));
            }
        }))
    }
}
