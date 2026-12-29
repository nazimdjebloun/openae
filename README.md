<p align="center">
  <img src="brand/icon.svg" width="120" alt="">
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/wordmark-dark.svg">
    <img src="brand/wordmark-light.svg" height="60" alt="openAE">
  </picture>
</p>

<p align="center">
  <b>The Open Agentic Environment.</b><br>
  An open source, private and secure home for your coding agents.<br>
  <sub>Pre-release · Windows · MIT</sub>
</p>

<p align="center">
  <a href="#run-it">Run it</a> ·
  <a href="#privacy-and-security">Privacy and security</a> ·
  <a href="#connect-github">Connect GitHub</a> ·
  <a href="#keys">Keys</a> ·
  <a href="#contribute">Contribute</a>
</p>

openAE is a native desktop app where **everything is a tab**: agent chats,
terminals, files, diffs, pull requests, issues and CI runs. Open as many as you like and
put them side by side. It runs the Claude Code, Codex, OpenCode, Grok Build and Antigravity
programs you already have, with your own accounts. There is no openAE account
and no openAE server.

> [!WARNING]
> **openAE is a pre-release.** Expect bugs, missing pieces and breaking
> changes. There is no download yet: you build it yourself in four steps, see
> [Run it](#run-it). Keep your work committed when you let agents change it.

## Everything is a tab

Most agent tools give you one chat with panels around it. In openAE, a chat is
a tab like any other, so you arrange your work the way you need it:

- **Several agents at once.** Claude Code in one tab, Codex in the next, each
  with its own conversation.
- **Your work next to the chat.** Keep the diff, the pull request or the
  failing CI log open beside the agent working on it.
- **Drag to arrange.** Drop a tab on the edge of a pane to split the window.
- **It's there tomorrow.** Your tabs and layout come back when you reopen the
  project.

| Opens as a tab | |
| --- | --- |
| **Agents** | Chats with Claude Code, Codex, OpenCode, Grok Build and Antigravity |
| **Terminals** | Yours, and the ones agents open |
| **Browser** | Your dev server or any page, for you and your agents |
| **Code** | Files, diffs, history, merges and rebases |
| **GitHub** | Pull requests and their files, issues, CI runs |

## What it does

- **Chat with agents.** Claude Code, Codex, OpenCode, Grok Build and Antigravity side by side, each
  with its own models and permission modes. You see every tool call, answer
  permission requests in place, send messages while an agent works, follow
  subagents and background tasks and stop them, and can
  hand a conversation from one agent to another.
- **Terminals.** Your own shell in a tab, with the icons prompts use built
  in. Agents can open terminals too, for a dev server or a program that
  needs answers: you see them work, can type in them, and are asked before
  they run anything unless you let the chat do everything. They can't see your terminals unless you share them.
- **Browser.** Open what you build in a tab, at a phone's or a laptop's size,
  with its console. Agents can open pages, read them, click and fill them in,
  and take pictures, to test their own work. You are asked before they visit a
  site that isn't on your computer, unless you let the chat do everything. It has no history, no passwords and no
  accounts; it is there to look and test.
- **Hand a tab to an agent.** Right-click a file, terminal or browser tab and
  add it to a chat, or copy its link and paste it in one. That chat's agent
  works in that very tab, and you can take it back at any time.
- **Ask to see something.** Agents work in the background by default. Ask one to
  show you a file, a diff, a pull request, a CI run or a dev server, and it
  opens it in a tab beside the chat, or stacks tabs one above the other. Links
  to pull requests, issues and CI runs in an answer open there too.
- **Git.** Stage files or single lines, commit, branch, stash, sync, merge,
  rebase, and read history, diffs and blame.
- **GitHub.** Pull requests with reviews and checks, issues, CI runs with
  their logs, and your notifications. Agents can read these, prepare a pull
  request for you to create, and ask to reply or to run CI again.
- **Files.** A fast, syntax-highlighted viewer. Pictures and
  Markdown files show as they look, too, and a changed picture shows before and
  after. Files open read-only for now.
- **Your look.** Dark, light and custom themes, and a command palette.

## Privacy and security

- **No telemetry.** No analytics or crash reports.
- **One automatic check, on by default.** At launch and once a day, openAE asks
  npm for the newest version of Claude Code, Codex and OpenCode, and asks Grok
  Build's own CLI for its newest version. Those services see your IP address
  and that openAE is asking. Turn it off in Settings → Providers. Updates
  install only when you click.
- **No middleman.** openAE has no server. It talks straight to the services
  you connect.
- **Your own GitHub sign-in.** openAE ships no shared GitHub app or key. You
  make your own token, choose what it may do, and can revoke it at any time.
- **Tokens in the system keychain**, never in a file or a log.
- **Your data stays with you.** Conversations, settings and layouts are kept
  in a folder on your computer.
- **You decide what agents may do.** You pick the permission mode for each
  conversation, from the ones its provider has. New chats start in the mode
  that never asks; choose another for each provider in Settings → Providers.
  In every other mode an agent's requests wait for your answer.
- **Open source.** All of the above can be checked in the code.

openAE connects only to your Git remotes, to npm, Grok Build's update check and Antigravity's releases JSON
for the check above, to GitHub once you sign in, to your AI providers' usage
pages if you allow it, and to the pages you or your agents
open in the browser, which you download first if you want it. The agents are separate
programs: what you send them goes to their providers, as it does in a
terminal. Conversations are stored unencrypted in your user folder.

[PRIVACY.md](PRIVACY.md) lists everything that is stored and sent.
[SECURITY.md](SECURITY.md) explains the limits and how to report a problem.

## Run it

openAE is built and tested on **Windows 11**. Windows 10, macOS and Linux are
untested.

### 1. Install what it needs

| | How |
| - | --- |
| **Visual Studio Build Tools** | [Download](https://visualstudio.microsoft.com/visual-cpp-build-tools/) and tick **Desktop development with C++** |
| **Rust 1.100 or newer** | [rustup.rs](https://rustup.rs); run `rustup update` if you already have it |
| **Git** | [git-scm.com](https://git-scm.com/downloads) |
| **An agent**, at least one | [Claude Code](https://code.claude.com), [Codex](https://developers.openai.com/codex), [OpenCode](https://opencode.ai), [Grok Build](https://grok.com/product/build) or [Antigravity](https://antigravity.google), installed and signed in |

### 2. Get the code

```powershell
git clone https://github.com/nazimdjebloun/openae
cd openae
```

### 3. Build it

```powershell
powershell -ExecutionPolicy Bypass -File .\build.ps1 -Release
```

The first build compiles everything and takes several minutes; later ones are
much faster. Keep about 10 GB of disk space free for it.

### 4. Start it

```powershell
.\build\openae.exe
```

Choose a project folder, and open **New chat** with <kbd>Ctrl</kbd>+<kbd>N</kbd>.
You can pin `openae.exe` to the taskbar or make a shortcut to it.

**To update,** run `git pull` and step 3 again. It works while openAE is
open; the new version shows the next time you start it.

**On a Mac** (not tested yet), install Apple's command line tools with
`xcode-select --install` instead of the Visual Studio ones, and build with:

```sh
./build-mac.sh
```

That makes `build/openAE.app` and `build/openAE.dmg`. Open the `.dmg` and drag
openAE to Applications. The app is signed for your own Mac only, so macOS may
ask again for access to the keychain after each build.

**If the build fails** with `link.exe not found`, the C++ tools from step 1
are missing. If it says a package needs a newer `rustc`, run `rustup update`.

## Connect GitHub

This is optional; local Git works without it. Everyone uses their own
sign-in:

1. Open the GitHub panel in openAE and choose **Create a token on GitHub**.
   GitHub opens with the permissions openAE uses already ticked.
2. Untick what you don't want openAE to do, set an expiry and create the token.
3. Back in openAE, choose **Use a personal access token…** and paste it.

The token is kept in Windows Credential Manager, or the keychain on a Mac, and
sent only to GitHub. To remove it, use Settings → GitHub → **Sign out**. While
you are signed out, that page also walks you through these steps.

| Permission | Used for |
| ---------- | -------- |
| `repo` | Pull requests, issues and checks, private repositories included |
| `workflow` | Starting and re-running CI |
| `notifications` | The inbox |
| `read:org` | Teams and organization repositories |

For tighter limits, use a
[fine-grained token](https://github.com/settings/personal-access-tokens/new)
for only the repositories you pick. GitHub doesn't offer notifications to
those, so the inbox stays empty.

**Signing in through the browser instead:** register your own GitHub App with
*Device Flow* enabled, and set `OPENAE_GITHUB_CLIENT_ID` to its client ID
before starting openAE.

## Keys

<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd> opens every command. The main ones:

| Command | Keys |
| ------- | ---- |
| Command palette | Ctrl+Shift+P, Ctrl+P |
| Open folder | Ctrl+O |
| New chat | Ctrl+N, or Ctrl+Shift+N, which also works in a terminal |
| Show chats | Ctrl+Shift+C |
| Show explorer | Ctrl+Shift+E |
| Show source control | Ctrl+Shift+G |
| Toggle sidebar | Ctrl+B |
| Open settings | Ctrl+, |
| Close tab | Ctrl+W |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab |
| Split right / down | Ctrl+\\ / Ctrl+Alt+\\ |
| Focus pane 1, 2, 3 | Ctrl+1, Ctrl+2, Ctrl+3 |

## Settings and data

openAE keeps your settings in one folder. Your projects, their layouts, your
conversations (`openae.db`), the pictures in them and the log (`openae.log`) are
in another:

| | `settings.json` | Everything else |
| - | --- | --- |
| **Windows** | `%APPDATA%\openAE-dev` | `%LOCALAPPDATA%\openAE-dev` |
| **macOS** | `~/Library/Application Support/openAE-dev` | The same folder |
| **Linux** | `~/.config/openAE-dev` | `~/.local/share/openAE-dev` |

`-dev` is for copies you build yourself, so that they never touch what an
installed release keeps in `openAE`. Delete both folders to start over.

| Variable | Meaning |
| -------- | ------- |
| `OPENAE_STATE_DIR` | Use this one folder for all of that |
| `OPENAE_BACKDROP` | The window's material: `blur`, `mica`, `mica-alt`, `transparent` or `opaque` |
| `OPENAE_GITHUB_CLIENT_ID` | Your own GitHub App's client ID, for browser sign-in |

## Not there yet

- Editing files, apart from resolving merge conflicts.
- Moving an agent's full session to another agent: the new one gets the
  messages, with a summary when they don't fit, and can read the rest.
- Instant GitHub updates: openAE asks GitHub on a timer. `relay/` holds an
  optional service for this that nobody hosts today.
- Installers and signed releases.

## Contribute

Bug reports, ideas and pull requests are welcome: start with
[CONTRIBUTING.md](CONTRIBUTING.md).

<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>D</kbd> opens the design system: every
component, live. [`AGENTS.md`](AGENTS.md) has the code map and the rules the
project keeps; it is written for people as much as for agents.

Built with Rust, [GPUI](https://github.com/zed-industries/zed) (Zed's UI
framework) and [GPUI Kit](https://crates.io/crates/gpui-kit).

## License

[MIT](LICENSE). Bundled parts keep their own licenses:
[Lucide](assets/icons/LICENSE-LUCIDE) icons (ISC),
[Material Icon Theme](assets/icons/material/LICENSE) icons (MIT), and the
[Inter](assets/fonts/LICENSE-INTER) and
[JetBrains Mono](assets/fonts/LICENSE-JETBRAINS-MONO) fonts (OFL), and the
[Nerd Fonts](assets/fonts/LICENSE-NERD-FONTS) symbols (MIT; the icon sets in it
keep [their own](https://github.com/ryanoasis/nerd-fonts/blob/master/license-audit.md)). The Claude,
Codex, OpenCode, Grok Build and Antigravity marks belong to their owners and only identify
their products.
