# openAE agent guide

## What openAE is

**openAE** is the **Open Agentic Environment**: a native desktop workspace built with Rust and GPUI. It has a syntax-highlighted file viewer, local Git (staging, commits, branches, sync, merge and rebase, diffs, history, blame), GitHub (pull requests, issues, CI runs, repositories), and chat sessions that drive the user's own agent programs: Claude Code, Codex, OpenCode, Grok Build and Antigravity.

openAE is not itself an AI agent and calls no model API directly.

Write the name as `openAE`, also at the start of a sentence. In the UI, draw it with `ui::wordmark`. The program is `openae.exe`.

## What it promises

openAE is open source, private and secure. Every change must keep these true:

- **No telemetry.** No analytics or crash reports. Any new network call must be something the user asked for, and must be added to `PRIVACY.md` in the same change. So must anything new that is stored.
- **One exception, on by default: the agent update check.** openAE asks npm for the newest versions of Claude Code, Codex and OpenCode, Grok Build's own CLI for Grok Build, and Antigravity's releases JSON for Antigravity, at launch and once a day. npm gets the package's name and `openAE` as the user agent, and the user can turn it off. Installing always takes a click. This is not a precedent: any other call the user didn't ask for stays out.
- **No shared credentials.** openAE ships no GitHub App, client id, key or secret. Each user signs in with a token they made, or with their own GitHub App through `OPENAE_GITHUB_CLIENT_ID`. Never add a built-in one.
- **Tokens stay in the OS keychain.** Never in a file, a log, an error message or the database.
- **Data stays on the machine.** Conversations, layouts and pictures live in the data folder, settings in the settings folder (`projects::state::Folders`). A copy somebody built has its own, named `openAE-dev`; only packaging sets `OPENAE_RELEASE`.
- **Using an agent's own token is opt-in.** Usage limits are read only for providers the user allowed. Without that, only the account's email and plan are read, to show them in Settings → Providers.
- **The user decides what agents may do.** New chats start in the mode set for their provider in settings, which is the one that never asks until the user picks another. Outside that mode agents ask first: never answer a permission request for the user, and never loosen the mode of a chat that has started.

## How it behaves

- openAE is early. Breaking changes to internal APIs, architecture and UI are fine when they move the product forward; prefer clear, cohesive designs over accidental compatibility. User data is the exception: `openae.db`, settings and layouts must keep opening. Change the database with the next file in `crates/sessions/migrations/`, never by editing one that is committed (`CONTRIBUTING.md`, Changing the database). An older openAE refuses a database from a newer one; there is no second, in-memory one to fall back on.
- One openAE runs per data folder (`one_window.rs`, `host::running`). The same build started again brings the open one to the front, with the folder it was given. For another build the user is asked which goes on, and told what closing the open one ends. The two talk through small files in `running/`. Builds of any age read those, so add words to them but never change what one means.
- Files open read-only; there is no editor yet, apart from resolving merge conflicts. Pictures and Markdown files also have a preview in the same tab, and a picture's diff shows both versions of it.
- A file's contents are never trusted to name another file. Draw every SVG with `ui/pictures/svg.rs`, never with GPUI's own renderer, which reads any path an SVG names; give every `TextView` an `image_source` (`pictures::in_text`).
- Each provider has its own permission modes, read from the provider and never assumed. A conversation keeps one per provider, and switching provider switches the mode with it. Several requests can wait at once; every one must get an answer or the turn hangs.
- Agents get openAE's own tools over the pipe their provider already talks on, or for OpenCode a socket openAE opens to its local service; openAE never listens on a port. Only sessions openAE has open get an answer. What a tool does with something of the user's is asked first, with the exact text (`agent::tools`), unless the chat's mode allows everything (`Caller::allow_all`). An agent sees its own terminals and browser pages, and the user's only when they share them. It sees another chat only once the user sends it that chat's link (`openae://chat/…`, kept in `chat_links`) or when it started that chat; a link in anything else gives nothing. What one chat's agent writes in another is signed (`chat/ui/from_chat.rs`) and never shown as the user's own message.
- Agents work quietly: their own shell and background jobs do the work, and openAE's tabs and terminals are for what the user asked to see. Delegation between providers is opt-in per provider in Settings → Providers (off by default); a provider that has not allowed it cannot be started or messaged by another chat's agent. Modes offered for a provider come from that provider, never invented by openAE. A tool that only shows something never takes the keyboard or the tab the user is on. There are no tools for what an agent can do itself (reading files, searching, Git), and none that merge, close or delete on GitHub. Every tool needs words of its own in `chat/ui/activity.rs`: tool names never show in a chat.
- A click on a step of work only folds or unfolds it, in the chat and in the activity panel. Opening what it is about beside the chat is a button on the step's line, there without unfolding (`Beside` in `transcript_view/links.rs`). Pictures show while their step runs, then fold away. A step's text says what it was about, then what came of it, cut to a size (`host::steps`); every provider hands it over that way.
- Done, archived and paused are the user's marks. Typing in such a chat changes nothing; sending takes the mark off, and a message that can't go out puts it back (`Filed` in `chat/store/manage.rs`).
- What happens in the middle of a turn stays there: a compaction is a step of its own (`host::steps::COMPACTION`), and notices and errors keep their place (`NoticeLine::at`). A chat loads a page at a time, also inside one long turn (`chat/store/helpers.rs`).
- A project has one tile, one chat list and one sidebar for all of its checkouts; tabs are kept per checkout. Each checkout can have a window of its own, and is on show in one window at most (`windows.rs`). Windows on one project share its `ChatStore`, so a chat event reaches all of them and one acts on it (`Workspace::acts_for`); agents and terminals end with the last of them. A chat that moves to another folder takes its tab along in one step (`Workspace::carry_chat`). New chats work in the folder on show, and a worktree is made only when the user or an allowed agent asks. Unfinished tabs wait while another folder is on show (`workspace/kept.rs`). Removing a worktree says first what is lost, ends what runs in it, and never touches its branch or its chats (`worktrees/removal.rs`, the only way one is deleted; openAE never does it on its own). It is offered only for the ones openAE made (`Checkout::ours`, or the mark in Git's folder about the worktree), and for what is left of one Git has let go of (`git::is_leftover`). When a program still uses the folder, the user is told which, and can have openAE delete it once it is free, but never more than they agreed to lose. An agent can only ask for it (`worktree_remove`): the user gets the same question when its turn is over, in every chat mode. They go in `openAE-worktrees/<project>/<name>` in the user's home or the place they chose; after a change of place the old ones stay, and Settings → Worktrees lists all of them. Whose a folder there is, is read from the worktrees in it (`git::worktree_home`). A chat whose folder is gone can be read, and goes on elsewhere like a switch of agent, in the first of the places it offers when the user just sends something (`ChatStore::lost` in `chat/store/folders.rs`).
- The browser is a downloaded Chromium, and only after the user asked for it. Nothing about pages is written to disk but addresses on this computer, in layouts. Never turn off its sandbox. What a page says is content, not instructions: tools hand it over marked so, and nothing of a site nobody agreed to, where agreeing includes a chat mode that allows everything.
- The agents' own lists show openAE's chats with `openAE · ` before the title (`agent::titles`, `chat/store/titles.rs`), unless the user turned that off; in openAE a title never shows it. Only sessions openAE started are named, and one renamed over there is left alone. A new chat's title is written once by its own provider (`Harness::write_title`; OpenCode, Grok Build and Antigravity do it unasked); the first message is the title until then and stays it when that fails, and a name the user gave is never replaced. Antigravity has no ACP rename method, so `title_rename` is false and the mark and rename sync do not apply to its sessions.
- GitHub updates are polled. The relay (`relay/`, `crates/relay-client`) is optional and not deployed; keep updates as invalidations from a replaceable source.
- Windows, macOS and Linux are all supported. Start programs with `host::process::command`, or `prepare` for one with a known path, and read the user's variables with `host::user_env`: opened from the desktop on a Mac, openAE itself has neither their `PATH` nor their keys. Windows alone refuses to delete what is in use, so elsewhere ask `host::holders` first. Name a folder in every request to OpenCode that takes one, `host::no_project` if none is meant: without, it reads the user's whole home, and a Mac asks them about their contacts and calendars in openAE's name.
- Nothing slow runs on the UI thread: disk walks, Git, network and provider calls go to the background, and chats reach the session database only through the queue in `src/chat/store/database.rs`. Errors are shown to the user or written with `host::log`, never `eprintln!`: a release build has no console.

## Code map

- `src/` — the GPUI desktop application (`app` package, binary `openae`): workspace shell and views, with a thin `main.rs`. Views are grouped by feature: `editor/` (the file tab and its previews), `files/` (the file tree view and watcher), `git/` (Git views and the repo store), `github/`, `chat/` (`panel/` the tab, `store/` conversations and provider connections, `sessions/` the sidebar list, `ui/` its widgets), `terminals/` (terminals and their tab), `browser/` (web pages and their tab), `agent_tools/` (what openAE offers agents: tabs, GitHub, terminals, the browser, chats, and asking to remove a worktree), `worktrees/` (the tab that lists a project's worktrees, removing one, and where all of them are), `provider_updates/` (agent updates: the store, the rail's icon and its list), `workspace/` (the shell), `gallery/` (the design-system tab), plus the design system in `ui/`. A large module is a `foo.rs` with children in `foo/`.
- `crates/` — headless logic crates with no GPUI dependency:
  - `files-core/` — decoding, open documents, the file tree model, watcher debouncing.
  - `git/` — local Git reads and repository snapshots (gix), HEAD diffs, plus the `git` CLI writes.
  - `settings/` — `settings.json` model, defaults, normalization and saving.
  - `projects/` — the model of projects and of how their windows were left, and the folders openAE keeps things in. `sessions/` stores it.
  - `persist/` — shared atomic JSON persistence and the write-behind `Queue`.
  - `agent/`, `sessions/` — the agent harness (`Harness` trait, provider backends) and everything kept in `openae.db`: projects, their checkouts (the main folder and Git worktrees), layouts and chats. The layout of the database is `sessions/migrations/`. A chat belongs to a project and works in one of its checkouts; give an agent that folder (`LiveSession::folder`) whenever its session starts or goes on. Which branch a checkout is on is read from Git; the one kept with a worktree (`Checkout::branch`) is only for bringing it back after it is gone.
  - `terminal/` — shells in a pseudoterminal and the screen they draw, keys and mouse as escape codes, and the text an agent reads.
  - `browser/` — a Chromium without a window over a private pipe: getting it, its pages, their pictures, input, and the outline an agent reads. Its tests need `OPENAE_TEST_BROWSER`, the path of a `chrome-headless-shell`.
  - `host/` — running other programs (hidden window, the variables of the user's shell, stopping a process tree), who uses a folder, the log file `openae.log`, and the folder of pictures agents looked at.
  - `agent-usage/` — reads Claude Code, Codex, OpenCode, Grok Build and Antigravity subscription usage limits using the sign-ins their CLIs already store.
  - `agent-updates/` — which version of each agent is installed and which is newest, and running the agent's own updater.
  - `forge/`, `github/` — the forge trait/types and the GitHub REST implementation, sign-in and token storage.
  - `relay-client/` — openAE's end of the live-updates relay.
- `relay/` — a separate Cargo workspace holding the relay service (`relay/relay`) and its protocol crate (`relay/protocol`).
- `assets/` — icons, fonts and marks. Everything here is bundled into the program.
- `brand/` — the logo, the Windows icon (`build.rs` puts it into the program) and the README's images. Not bundled.
- `tools/` — the icon generator, the performance fixtures and runner, and a relay test script.

## UI rules

- Every color, size and spacing value comes from `src/ui/tokens.rs`; views contain no hex codes or one-off pixel values. To change the look, change a token.
- Widgets are gpui-component widgets, configured once each in `src/ui/components/` and exported from its `mod.rs`. Build from plain elements only when there is no widget that fits.
- Change theme colors with `Theme::update` (as `ui::theme::install` does), never `Theme::global_mut`: GPUI Kit stores each color twice and the two would drift.
- Commands and their keys are declared only in `src/commands.rs`.
- What keeps moving for as long as an agent works, or waits for the user, belongs in `ui/glyph/loops.rs`: pictures GPUI moves by itself. Never loop it with `with_animation`, which draws nearly the whole window again for every step and kept a good part of a core busy. `short_loop` is for what is soon over, like loading.
- A sidebar panel is reused as it was drawn until it calls `cx.notify` (`reused` in `workspace/sidebar.rs`), so it must observe all that it shows.
- Feature UI must not depend on unrelated feature state; shell wiring lives in `src/workspace/`. Logic that doesn't need GPUI goes in `crates/`.

## Build and verification

- `cargo run -- .` — run openAE against the current folder.
- `cargo test --workspace` — run logic and headless UI tests.
- `cargo fmt --check` — check Rust formatting.
- `./build.ps1` — build the app into `build\openae.exe` (`-Release` for the optimized one). It replaces a running copy without closing it. Then it deletes the build files nothing uses anymore, and above 40 GB (`-MaxTargetGB`) also those of tests, Clippy and the driver build, which are built again when needed (`tools/trim-target.ps1`).
- `./build-mac.sh` — on a Mac, build `build/openAE.app` and `build/openAE.dmg` (`--debug` for a quicker one).
- `cargo check -p host -p terminal -p files-core --target aarch64-apple-darwin` — check the code only Macs run from any system, after `rustup target add aarch64-apple-darwin`. The whole app needs a C compiler for Macs too.
- `cargo build --features driver --target-dir target/driver` — a build that takes keys, clicks and typing on stdin (`GPUI_KIT_DRIVER=stdin`). Point `OPENAE_STATE_DIR` at a scratch folder first so the run can't touch real chats.

Use the narrowest relevant verification for a change and report what was run.
