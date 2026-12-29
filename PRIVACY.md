# Privacy policy

*Last updated: 27 December 2026. Applies to the openAE pre-release.*

openAE is a program that runs on your computer. The openAE project does not
collect, receive or sell any data about you. There is no openAE account, no
openAE server, no telemetry and no crash reporting. openAE doesn't check for
updates of itself. It does check for updates of your agents, and that is **on
by default**: see [Agent updates](#what-leaves-your-computer) below.

This page describes what the code does today. openAE is a pre-release and
changes quickly; a change to what is stored or sent must update this page in
the same change, and its history is public.

## What stays on your computer

| What | Where |
| ---- | ----- |
| Conversations: your messages, the agents' answers, records of the tools they used, where a session was compacted, titles, models and times, and for each turn the tokens it used and the cost its agent reported. For a delegated sub-agent, also its parent chat, handle, task, provider, model, effort and access level; its hidden conversation and usage stay here too | `openae.db` |
| For each tool an agent used: the file, command or address it was about, and up to about 4,000 characters of what came of it. That can be lines of your files, what an edit changed in them, what a command printed, or text of a page. The middle of longer results is left out | `openae.db` |
| Messages you typed and haven't sent, with the paths of the files attached to them, until you send or discard them | `openae.db` |
| For each project you open, a list of the sessions its agents already had there: title, model, tokens and cost | `openae.db` |
| Your projects' names and folders, open tabs and window layout. For a terminal, only the folder it was opened in. For a browser tab, its address only when it is on your own computer, such as `localhost:3000`. A project you remove is only hidden, with its chats, and comes back as it was when you add its folder again, unless you tick the box to delete its chats too | `openae.db` |
| The Git worktrees of your projects: their folders, the branch each has, the branch and commit it was made from, and whether openAE made it. For one that is to be deleted once no program uses its folder, the names of the files you were told would be lost. For each project, which files a new worktree gets a copy of and the command to run in it | `openae.db` |
| Your settings and themes, and the usage limits you hid the warning of, until they reset | `settings.json` |
| Copies of `openae.db`, made before an update changes how it is laid out; the three newest are kept. They still hold what you deleted since. If you ever restore one, the file it takes the place of is kept too, as `replaced-…db` | `backups/`, and beside `openae.db` |
| Errors and warnings. They can contain file paths, messages printed by the agents or by Git, and which GitHub address (repository and number, never your token) could not be read or was slow | `openae.log`, and one older copy |
| When openAE is started while it is already open: the folder it was started with, which build it is, and what closing the open one would stop (such as how many agents are working). Deleted within seconds | `running/` |
| Pictures your agents looked at, and pictures you pasted into a message, for as long as a conversation or an unsent message has them | `images/` |
| The browser, Chromium, once you download it: about 300 MB, and nothing about the pages you visit | The cache folder |
| Your GitHub token and the account name it belongs to | The system keychain, never a file |

They are in these folders, which are named `openAE-dev` instead of `openAE` in a
copy you built yourself:

| | `settings.json` | Everything else |
| - | --- | --- |
| Windows | `%APPDATA%\openAE` | `%LOCALAPPDATA%\openAE` |
| macOS | `~/Library/Application Support/openAE` | The same folder |
| Linux | `~/.config/openAE` | `~/.local/share/openAE` |

The cache folder, for the browser alone, is `%LOCALAPPDATA%\openAE\browser`,
`~/Library/Caches/openAE` or `~/.cache/openAE`. All copies of openAE share it. A
copy you built starts with the settings of the installed one, if there is one.

These files are **not encrypted** by openAE. Anyone who can use your computer
account can read them. The token is protected by the system keychain; see
[SECURITY.md](SECURITY.md) for what that does and doesn't cover.

## What openAE reads from your agents

openAE uses the Claude Code, Codex, OpenCode, Grok Build and Antigravity
programs you installed, with the sign-ins they already have. Grok Build is run
with `--no-auto-update`, so its own background update checks stay off while
openAE runs it. Antigravity is run through its official CLI (`agy acp`) and
openAE never extracts or stores its Google OAuth token; Antigravity
interactions and telemetry are governed by Google's Antigravity terms.

- **Settings → Providers** shows which account each agent is signed in with.
  For that, openAE reads the email address, plan and whether a subscription is
  active from the agent's own files or asks the agent (for Grok Build, by
  running `grok about --json`, and for Antigravity by running `agy login --status`). They are shown on screen, not saved or sent.
  Email addresses are hidden (blurred) by default
  until you turn that off or click one to reveal it.
- **Usage limits** need the agent's own sign-in token. This is off until you
  allow it for each provider. The token is then used only to ask that provider
  for your limits.
- **Opening a chat** can read that chat's own history from the agent. Claude
  Code keeps it in a file under `~/.claude`, and openAE reads the end of it for
  what Claude did while openAE wasn't running, together with the notes Claude
  keeps there on which of its sessions are running. It is added to openAE's own
  copy of the chat and goes nowhere else.

## What leaves your computer

| To | What | When |
| -- | ---- | ---- |
| Your Git remotes | What Git sends for a fetch, pull or push | When you do one. Git repositories with a remote are also fetched in the background, every 3 minutes unless you change it or turn it off in Settings |
| GitHub | Your token, and requests for the repositories you look at, including the pictures a README, pull request, issue, comment or review links to on GitHub's own image hosts; what you write or change there | Only after you sign in. While signed in, openAE also checks for news about once a minute |
| Anthropic, OpenAI, OpenCode, SpaceXSI or Google, for usage limits | The agent's own sign-in token, or a request through the agent's CLI using its sign-in | Only for providers you allow |
| npm (registry.npmjs.org), for agent updates | A plain request naming the agent's package and openAE. Like any site, npm sees your IP address | **On by default:** when openAE starts and once a day, for each of Claude Code, Codex and OpenCode that is installed and switched on. Also when you press Check now |
| Google, for Antigravity updates | A plain request for `https://antigravity.google/api/releases.json` naming openAE. Like any site, Google sees your IP address | **On by default** with the other agent update checks, when Antigravity is installed and switched on; also when you press Check now |
| SpaceXSI, for Grok Build updates | Grok's own update check, run as `grok --no-auto-update update --check --json` with the sign-in already on this computer | **On by default** with the other agent update checks, when Grok Build is installed and switched on; also when you press Check now |
| The agent's own download servers, for an update | Whatever that agent's updater sends | Only when you press Update |
| Google's download server (storage.googleapis.com) | A plain request for the browser, about 130 MB | Once, when you press Download in a browser tab or in Settings → Browser, and again when a later version of openAE uses a newer one |
| The pages open in browser tabs | What any browser sends | When you open one, or an agent does. In a chat that is allowed everything, which new chats are unless you change it in Settings → Providers, an agent visits sites without asking. In any other, you are asked before it visits one that isn't on your computer |

**Agent updates.** The first check happens the first time openAE starts,
without asking you. Turn the check off in Settings → Providers. An update runs the agent's own update command, such as
`claude update`; openAE downloads nothing itself. For Grok Build it runs
`grok --no-auto-update update --check --json` to ask SpaceXSI for the newest
version and `grok update` when you press Update. Some of those updaters report
more than openAE does: OpenCode's, for example, sends the version you have. The
agents can also check for updates on their own, which their own settings
control; openAE starts Grok with `--no-auto-update` so that does not happen
behind openAE's back. Antigravity updates ask `antigravity.google/api/releases.json`
for the newest CLI version and run `agy update` when you press Update. openAE keeps, in `settings.json`, your choice and any
version you skipped.

**Worktrees.** A worktree is a second folder of your repository, on a branch of
its own. openAE makes one only when you ask, or when you allow an agent to
start a chat in one. It goes in a folder named `openAE-worktrees` in your home
folder, or in the place you choose in Settings → Worktrees, sorted by project.
Files that Git ignores and whose names begin with `.env` are copied into it,
which can include passwords and keys; the copies stay on your computer until
the worktree is removed. You can change which files are copied, and set a
command such as `npm install` to run there, in the Worktrees tab. That command
runs with your account's rights and can use the network. While you are signed
in to GitHub, the Worktrees tab asks it for the pull requests of the branches
it lists. If you choose another place, `settings.json` remembers the ones
before, and the worktrees there stay until you remove them. openAE notes in
Git's own folder about a worktree that it made it. Settings → Worktrees reads
the names and sizes of the files in all of them, on your computer only. If a
chat's worktree is gone and you let the chat go on, there again or in another
folder, its agent starts anew and is sent the messages so far again. When a
worktree can't be deleted because a program uses its folder, openAE asks
Windows which one, to tell you its name; that is kept nowhere. An agent can ask
for a worktree to be removed, and you are always asked before it is.

**Terminals.** What a terminal prints is kept in memory while it is open and
never saved by openAE. Agents can read the terminals they open, and what you
type in those. They can read yours only if you share one, send its tab to a
chat, or turn that on in Settings → Terminal. A tab you send is for that
chat's agent alone, until you press Stop sharing or close it. What an agent
reads goes to its AI provider.

**GitHub and agents.** While you are signed in, an agent can read the pull
requests, issues and CI runs of the project you have open, through openAE and
with your sign-in; it never gets your token, and other repositories are out of
its reach this way. openAE asks you before an agent writes or runs anything on
GitHub this way, unless you let the chat do everything. A pull request form it
fills in sends nothing until you press Create. What an agent does on GitHub
from its own shell, such as opening a pull request with `gh`, uses the sign-in
of that program, and the chat's mode decides whether you are asked. What an
agent reads goes to its AI provider.

**Tabs.** An agent can ask which tabs are open in the project and how they are
arranged: names of files, pages and terminals, and which lines are selected.
Terminals and pages you don't share, and what other chats are about, are left
out.

**Linked chats.** When you send a chat's link to an agent, that agent can look at
that chat, read all its messages and write in it, also when it belongs to another
project. What it reads goes to its own AI provider, which may be another one than
that chat's. It goes one way, and lasts until you press Stop sharing on the link
in the chat or delete either chat. openAE asks you before an agent writes in
another chat, unless you let its chat do everything. A link does nothing
until you send it: one that an agent or a web page wrote gives no access.

**Delegated sub-agents.** When one chat's agent hands work to another provider's agent, openAE stores the task, selected provider, model, effort, access level, and the child's hidden conversation. The task and whatever the child reads or does go to its own provider under that provider's existing sign-in, just as if that agent worked in a chat of its own. Delegation to each provider is off by default: you turn on **Allow other agents to delegate to …** in Settings → Providers for the providers that may receive it. The parent receives only the child's answer; the full transcript stays local and can be read in the sub-agent panel. A child can never be given more access than its parent, and permanently deleting the parent removes the hidden child and its transcript. Answers to a child's permission or question requests are given by you, never by the parent agent.

**Browser.** Browser tabs run in a Chromium of openAE's own, apart from the
browser you use. Its reporting, syncing and background updates are turned off.
Cookies and sign-ins are kept in memory and forgotten when openAE closes; there
is no history, and pages can't save files. Agents have sign-ins of their own
and don't see yours. They can use your tabs only if you share one, send it to a
chat, or turn that on in Settings → Browser. In a tab of yours an agent has your
sign-ins. What an agent reads on a page, and the pictures it
takes, go to its AI provider.

**Previews.** Pictures and Markdown files can be shown in their tab as they
look. The pictures in a Markdown file are read from its project only: nothing
in a Markdown file or an SVG is loaded from the web, or from elsewhere on your
computer. A link to a website opens in your own browser when you click it.
In a GitHub repository's overview, the pictures its README links to from that
same repository are read from GitHub with your sign-in; pictures from other
sites are not fetched. Pull requests, issues, comments and reviews read the
pictures they link to on GitHub's own image hosts with your sign-in too; other
sites' pictures are not fetched there either.

**The agents are separate programs.** What you write to them, and the files
and command output they read, goes to the AI provider behind them. They can
contact their provider as soon as they start, and openAE starts the enabled
ones when you open the chat list. Turn a provider off in Settings → Providers
to stop that. If you switch a conversation to another agent, openAE gives the
new one the messages it hasn't seen, so they go to the second provider too. In
a long chat the agent you leave is first asked for a summary, unless you turn
that off in Settings → General. An agent can also read the earlier messages of
the chat it works in, of chats it started, and of those you link. What was passed on is kept with the
chat, where you can read it. When you start a chat with Claude or Codex, the
beginning of your first message goes to that same provider a second time, in a
small request that writes the chat's title; it counts toward your usage there.
OpenCode and Grok Build write titles themselves. A chat started in openAE is called “openAE · ” and
its title in the agent's own list of sessions, and gets a new title there when
you rename it here. That stays there when you delete the chat in openAE. Turn it
off in Settings → General. Antigravity writes its own titles too, but its ACP
server has no rename method: the “openAE · ” prefix and rename sync do not apply
to Antigravity sessions.

**Antigravity and Google.** Antigravity is a separate Google program governed by
the [Google Antigravity Additional Terms of Service](https://antigravity.google/terms/),
the [Google Terms of Service](https://policies.google.com/terms) and the
[Google Privacy Policy](https://policies.google.com/privacy). openAE runs the
official `agy` CLI through its ACP server and never extracts or stores
Antigravity's Google OAuth token. Antigravity records user data, interaction
data and related metadata while it runs; Google may use Interactions to improve
Google/Alphabet products and machine learning unless you opt out in Antigravity
settings, and Google employees and contractors may access, view, review and use
Interactions. Turning Antigravity telemetry off still allows Google to process
data to provide the service and keep Antigravity safe. Certain advanced
third-party models (for example Claude on consumer plans) require
telemetry/logging, are not eligible for Zero Data Retention and have a 30-day
safety retention period. openAE never changes your Antigravity account-level
telemetry setting. Settings → Providers has a separate switch, **Disable
Antigravity telemetry for openAE sessions** (off by default), that passes
`--disable-telemetry` to the `agy acp` processes openAE launches for new
sessions (`agy models` does not accept this flag, so the model list may still
show models that are unavailable in telemetry-off sessions); disabling telemetry
may hide third-party models that require logging or retention. Settings →
Providers also has an off-by-default switch, **Auto-approve Antigravity tool
permissions (--dangerously-skip-permissions)**, that passes Antigravity's own
`--dangerously-skip-permissions` flag to new `agy acp` sessions openAE launches
without changing Antigravity's config files. It applies only to sessions started
after the change and cannot be switched mid-chat; explicit Antigravity deny rules
and organization/admin policies still apply. openAE never sends prompts to
Antigravity on your behalf without
your request, and agents of other providers can prompt Antigravity only when
you enable delegation to it in Settings → Providers.

What these services do with your data is covered by their own policies:
[GitHub](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement),
[Anthropic](https://www.anthropic.com/legal/privacy),
[OpenAI](https://openai.com/policies/privacy-policy/),
[OpenCode](https://opencode.ai/legal/privacy-policy),
[SpaceXSI](https://spacexsi.com/legal/privacy-policy),
[Google Antigravity Terms](https://antigravity.google/terms/),
[Google Terms of Service](https://policies.google.com/terms) and
[Google Privacy Policy](https://policies.google.com/privacy). For OpenCode, the model provider you chose
has its own policy as well.

**The relay.** The code contains an optional service for instant GitHub
updates. No build uses it unless you set `OPENAE_RELAY_URL` to one yourself;
whoever runs that relay can then see which repositories you follow in openAE.

## Deleting your data

- **An unsent message:** discard the draft, or clear what you typed. A picture
  you pasted into it goes at the first start after a day.
- **One conversation:** move it to the trash, then delete it there. Its
  messages are removed from `openae.db` and overwritten there, and so are the
  pictures no other conversation shows. One kept less than a minute before
  goes at the first start after a day. A copy in `backups/` can hold the
  messages until three newer ones have taken its place.
  The agent keeps its own copy, which you delete with the agent.
- **A project's conversations:** remove the project and tick **Also delete its
  chats**. They are deleted the same way, one after the other in the
  background; if you close openAE meanwhile, it goes on at the next start.
- **A worktree:** remove it in the Worktrees tab, Settings → Worktrees or the
  Git panel. openAE never removes one you didn't agree to, also not with its
  project. If you let it finish once the folder is free, it does so by itself. Its
  folder is deleted with everything in it, the copied files too. Its branch and
  its chats stay.
- **The GitHub token:** Settings → GitHub → **Sign out** removes it from this
  computer. To make it useless everywhere, delete it at
  [github.com/settings/tokens](https://github.com/settings/tokens).
- **Everything:** remove the worktrees you no longer need, sign out of GitHub,
  close openAE and delete the folders above. Worktrees you keep stay in their
  `openAE-worktrees` folder, which is yours: it can hold work you haven't
  committed.

The project holds no data about you, so there is nothing for it to look up,
export or delete.

## Questions

Open an issue in this repository. Issues are public, so leave private details
out. To report a security problem, follow [SECURITY.md](SECURITY.md).
