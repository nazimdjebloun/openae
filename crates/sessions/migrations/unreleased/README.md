# Unreleased migrations

openAE has not had its first release yet. Database changes made before that
release live here rather than beside the permanent migrations, so they can be
folded into the first release migration without losing the ability of
development builds to open each other's databases.

## Rules

- Name each file `NNNN_what_it_does.sql`, using the next version number after
  every migration listed in `crates/sessions/src/store/schema.rs`.
- List every `.sql` file here in `MIGRATIONS` in
  `crates/sessions/src/store/schema.rs`, with the same number as its filename.
  A file that is not listed is never applied; `unreleased_migrations_are_registered`
  in the store tests fails when one is missing.
- The SQL here is applied verbatim as its own version to existing databases.
  Never edit or renumber a file someone may already have run; add the next file
  instead.
- Keep it an ordinary, small, transactional SQLite migration. Do not refer to
  the filesystem or to another migration file.

## At the first release

Fold `0001_baseline.sql` and every file in this folder into one file in the
parent folder, keeping the highest version number, for example
`0002_v0.1.0.sql`. Delete the folded files from this folder and update
`MIGRATIONS` to point at the release file.

A development database already at that highest version needs no change and
opens as it is. A database at a version that disappeared in the fold is refused
by `SessionError::InBetween`; it must be updated with an older build first, or
set aside and its data restored from the backup openAE keeps before every
migration.

After a release, its migration file never changes. Future changes go in the
parent folder as the next numbered, release-named migration.
