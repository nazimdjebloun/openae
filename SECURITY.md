# Security policy

openAE is a **pre-release**. It has had no independent security audit, and
builds are not signed. Don't rely on it where a mistake would be serious.

## Supported versions

Only the newest code on the main branch gets security fixes. There are no
releases yet.

## Report a vulnerability

**Please don't open a public issue.** On this repository's page, open
**Security → Advisories → Report a vulnerability**. Only the maintainers see
it.

If that button is missing, open an issue that says only that you want to
report a security problem, with no details, and a maintainer will arrange a
private way.

Please include:

- what an attacker could do, and what they need first;
- the steps to repeat it, and the commit you used;
- your system, and the agent and its version if one is involved.

**Remove tokens and private code first.** If a real token was exposed, revoke
it right away.

This is a small open source project, so there is no guaranteed response time
and no bounty. Reports are handled as quickly as we can. Please give us a fair
chance to fix the problem before you publish it; we will credit you if you
want.

## How openAE protects you

- **The GitHub token is in the system keychain:** Windows Credential Manager,
  macOS Keychain or the Secret Service on Linux. It is never written to a file
  or a log, and is sent only to GitHub, over HTTPS.
- **No shared secrets.** The program contains no key, client secret or GitHub
  App of its own.
- **You choose how much an agent may do without asking.** New conversations
  start in the mode that never asks, so the agent can edit files and run
  commands on its own. Pick another mode for a conversation in its composer,
  or for every new one in Settings → Providers. In a mode that asks, requests
  wait for your answer; openAE never answers one for you.
- **Agents use openAE's terminals over a private connection**, not a port
  another program could reach. For OpenCode, that is a socket openAE opens to
  its local service, and sessions openAE hasn't open are refused. You are
  shown the exact text before it is typed, unless the conversation is in a
  mode that doesn't ask.
- **The browser is kept apart.** Pages run in Chromium's own sandbox, which
  openAE never turns off, and it is worked over a private pipe. openAE checks
  what it downloads against a checksum in its code. Pages open only web
  addresses and files of the project. You are asked for each site an agent
  visits, except on your own computer; if a page leads to another site, the
  agent gets nothing from it until you agree.
- **Few connections.** [PRIVACY.md](PRIVACY.md) lists every one.

## What it does not protect against

- **Other programs running as you.** Once you are signed in to Windows, a
  program running under your account can ask Credential Manager for the token,
  as it could for any app's. On a company network, Windows may also carry the
  token to other computers you sign in to. Give the token only the access you
  need, and an expiry date.
- **What you allow an agent to do.** Agents run with your permissions and are
  not sandboxed by openAE. Text in a repository, an issue or a web page can
  try to mislead them. Keep an asking mode for code you don't trust.
- **Repositories you don't trust.** Git's own hooks and settings apply when
  openAE runs Git, as in a terminal.
- **Someone with access to your computer account.** Conversations are stored
  unencrypted.

## In scope

For example: a token or private data ending up in a file, a log or the wrong
service; an agent acting without the approval its mode requires; a repository,
pull request or agent answer that makes openAE run something by itself.

Problems in Claude Code, Codex, OpenCode, Git or GitHub belong to those
projects, unless openAE uses them in an unsafe way.
