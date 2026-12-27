# Contributing to openAE

Thanks for helping. openAE is a pre-release: things move and break, and small,
focused changes are the easiest to take in.

## Before you start

- **A bug:** open an issue with what you did, what happened, what you
  expected, your system and its version, and the commit you built. Lines from
  `openae.log` help; remove private paths and text first.
- **A small fix:** send a pull request directly.
- **A feature or a larger change:** open an issue first, so nobody builds
  something that doesn't fit.
- **A security problem:** never in public; see [SECURITY.md](SECURITY.md).

## Set up

Follow [Run it](README.md#run-it) in the README once, then:

```powershell
cargo run -- .              # run openAE on the current folder
cargo test --workspace      # logic and headless UI tests
cargo fmt                   # formatting
cargo clippy --workspace    # lints
```

GPUI has no hot reload: rebuild and restart to see a change.

A copy you build keeps everything in folders named `openAE-dev`, apart from an
installed openAE; it starts with a copy of that one's settings. Only packaging
sets `OPENAE_RELEASE` when it compiles, which makes a build a release.

Only one openAE at a time uses a folder. Start the same build again and the open
one comes to the front; start a newer build and it asks whether to close the
open one, which stops the agents working in it.

**Protect your own chats while you test**, if you use the copy you build for
your work too, by giving the test run its own folder:

```powershell
$env:OPENAE_STATE_DIR = "$env:TEMP\openae-dev"
cargo run -- .
```

This doesn't separate the GitHub sign-in, which is one per computer account.
Try out GitHub changes on a repository made for testing.

The relay is its own workspace: `cargo test --manifest-path relay/Cargo.toml`.

## The rules that matter most

[`AGENTS.md`](AGENTS.md) has the code map and all the rules. These come first:

1. **No telemetry, and no new network call the user didn't ask for.** The one
   exception is the check for agent updates, which is on by default and can be
   turned off; it is not a precedent. If a
   change stores or sends something new, update [PRIVACY.md](PRIVACY.md) in
   the same pull request.
2. **No built-in credentials.** No GitHub App, client ID or key, not even for
   convenience.
3. **Tokens only in the system keychain**, never in a file, log or error text.
4. **Keep people's data opening.** `openae.db`, settings and layouts from
   older builds must still load. See
   [Changing the database](#changing-the-database).
5. **Nothing slow on the UI thread.**
6. **Looks come from tokens.** Colors, sizes and spacing live in
   `src/ui/tokens.rs`.

## Changing the database

`crates/sessions/migrations/` holds one SQL file for each version of
`openae.db`. The first makes a new database. An older one is copied to
`backups/`, then the files it lacks are applied in one go; if anything is wrong
afterwards, nothing changed.

openAE is unreleased, so pre-release schema changes live in
[`crates/sessions/migrations/unreleased/`](crates/sessions/migrations/unreleased/README.md).
That readme is the authority for naming, registration and how the files are
folded into the first release migration. In short:

- **Permanent migrations** stay in `crates/sessions/migrations/`. Never edit a
  file that others already have.
- **Unreleased migrations** go in `crates/sessions/migrations/unreleased/` as
  the next numbered file, and are listed in
  `crates/sessions/src/store/schema.rs`.
- **At a release** the baseline and unreleased files become one file that keeps
  the highest number, such as `0002_v0.1.0.sql`. A database at that number just
  opens. One built at a folded intermediate version is refused; delete it, or
  update it with an older build first.
- **After a release** its file never changes, so every release can be updated
  to every later one.

Keep every migration small and quick: write SQL that gives every row a sensible
value, because people wait for it at the start.

A query that runs at the start, on a project switch or while an agent works
must find its rows through an index. Add it to the test
`launching_and_switching_scan_no_table`.

## Pull requests

- One topic each, with a short note on what changes for the user and why.
- Say how you checked it. For visible changes, add a before and after picture.
- `cargo test --workspace` passes and the files you touched are formatted.
- Add a test when you fix a bug that one could have caught.
- New dependencies need a reason, and a license that fits with MIT.
- Used an AI agent? That's welcome here. Read and understand the result before
  you send it: you are its author.

By contributing you agree that your work is released under the
[MIT license](LICENSE), and that you have the right to give it.
