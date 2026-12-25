-- openAE's database as a new one starts. Times are Unix milliseconds.

CREATE TABLE projects (
  id         TEXT PRIMARY KEY,
  name       TEXT NOT NULL,
  color      INTEGER,
  -- NULL for the icon found in the project's folder.
  icon_path  TEXT,
  pinned     INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
  position   INTEGER NOT NULL,
  added_at   INTEGER NOT NULL,
  opened_at  INTEGER NOT NULL,
  -- Taken off the list, and back as it was once its folder is added again.
  removed_at INTEGER,
  -- Its chats are being deleted, one after the other, and it goes after them.
  deleting   INTEGER NOT NULL DEFAULT 0 CHECK (deleting IN (0, 1))
) STRICT;
CREATE INDEX projects_deleting ON projects(id) WHERE deleting = 1;

-- The folders a project is worked on in: its main one, and the Git worktrees
-- made for it. Which branch one is on is Git's to say, not kept here.
CREATE TABLE checkouts (
  id          INTEGER PRIMARY KEY,
  project_id  TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  path        TEXT NOT NULL,
  -- The path as this system compares paths.
  path_key    TEXT NOT NULL,
  is_main     INTEGER NOT NULL CHECK (is_main IN (0, 1)),
  -- What a worktree was branched from.
  base_branch TEXT,
  base_commit TEXT,
  -- The branch a worktree was made with, to bring it back after it is gone.
  branch      TEXT,
  -- Whether openAE made the worktree, and so may delete it.
  ours        INTEGER NOT NULL DEFAULT 0 CHECK (ours IN (0, 1)),
  created_at  INTEGER NOT NULL,
  -- The user wants it gone and a program still uses its folder: what they were
  -- told would be lost, so that nothing more is deleted when it is free.
  removal     TEXT CHECK (removal IS NULL OR json_valid(removal)),
  -- The worktree is gone; its chats can still be read.
  removed_at  INTEGER,
  -- Lets a chat name its checkout and its project as one.
  UNIQUE (id, project_id),
  CHECK (is_main = 0 OR (removed_at IS NULL AND ours = 0))
) STRICT;
CREATE INDEX checkouts_project ON checkouts(project_id);
CREATE UNIQUE INDEX checkouts_main ON checkouts(project_id) WHERE is_main = 1;
-- A folder can be used again once its worktree is gone.
CREATE UNIQUE INDEX checkouts_path ON checkouts(path_key) WHERE removed_at IS NULL;

CREATE TRIGGER checkouts_main_stays BEFORE DELETE ON checkouts
WHEN OLD.is_main = 1 AND EXISTS (SELECT 1 FROM projects WHERE id = OLD.project_id)
BEGIN
  SELECT RAISE(ABORT, 'a project keeps its main checkout');
END;
CREATE TRIGGER checkouts_main_is_fixed BEFORE UPDATE OF is_main, project_id ON checkouts
WHEN NEW.is_main IS NOT OLD.is_main OR NEW.project_id IS NOT OLD.project_id
BEGIN
  SELECT RAISE(ABORT, 'a checkout stays what it is');
END;

-- What a project's windows look like, whichever checkout they show.
CREATE TABLE project_views (
  project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
  view       TEXT NOT NULL CHECK (json_valid(view))
) STRICT;

-- The tabs and open folders of one checkout.
CREATE TABLE checkout_layouts (
  checkout_id INTEGER PRIMARY KEY REFERENCES checkouts(id) ON DELETE CASCADE,
  layout      TEXT NOT NULL CHECK (json_valid(layout))
) STRICT;

-- What a project's new worktrees need before an agent can work in them: files
-- Git doesn't have, and a command to run.
CREATE TABLE worktree_setups (
  project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
  -- A list of paths inside the project.
  copy       TEXT NOT NULL CHECK (json_valid(copy)),
  -- Empty for none.
  command    TEXT NOT NULL
) STRICT;

-- Where the window used last was, for the next start. One row.
CREATE TABLE last_window (
  one    INTEGER PRIMARY KEY CHECK (one = 1),
  bounds TEXT NOT NULL CHECK (json_valid(bounds))
) STRICT;

CREATE TABLE chats (
  id                TEXT PRIMARY KEY,
  project_id        TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  -- Where its agent works: always a checkout of its own project.
  checkout_id       INTEGER NOT NULL,
  title             TEXT NOT NULL,
  -- The user named it, so nothing else does.
  title_locked      INTEGER NOT NULL DEFAULT 0 CHECK (title_locked IN (0, 1)),
  active_session_id INTEGER NOT NULL
                    REFERENCES chat_sessions(id) DEFERRABLE INITIALLY DEFERRED,
  status            TEXT NOT NULL DEFAULT 'open'
                    CHECK (status IN ('open', 'snoozed', 'done', 'archived', 'trashed')),
  -- When it got that status. An open chat has none.
  status_at         INTEGER,
  -- NULL while snoozed: until the user brings it back.
  snoozed_until     INTEGER,
  -- Started outside openAE, where its history is.
  adopted           INTEGER NOT NULL DEFAULT 0 CHECK (adopted IN (0, 1)),
  -- The newest turn the user has seen the end of.
  seen_turn_id      INTEGER,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL,
  -- When something was last said or done in it.
  active_at         INTEGER NOT NULL,
  FOREIGN KEY (checkout_id, project_id) REFERENCES checkouts(id, project_id),
  CHECK (snoozed_until IS NULL OR status = 'snoozed'),
  CHECK ((status = 'open') = (status_at IS NULL))
) STRICT;
CREATE INDEX chats_project ON chats(project_id, active_at DESC);
CREATE INDEX chats_checkout ON chats(checkout_id);
CREATE INDEX chats_active_session ON chats(active_session_id);

-- The sessions a chat has had on its agents, and what each was last set to.
CREATE TABLE chat_sessions (
  id             INTEGER PRIMARY KEY,
  chat_id        TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  provider       TEXT NOT NULL,
  -- The agent's own id for it. NULL until the first message makes it.
  native_id      TEXT,
  mode           TEXT,
  effort         TEXT,
  model_provider TEXT,
  model_id       TEXT,
  model_name     TEXT,
  created_at     INTEGER NOT NULL,
  used_at        INTEGER NOT NULL,
  -- What it had used in all when last heard of. The agents tell that and not
  -- always what one turn took, which is the difference.
  usage_total    TEXT CHECK (json_valid(usage_total)),
  -- The chat has moved to another folder since. A session belongs to the
  -- folder it was started in, so the chat never goes on in this one.
  left_behind    INTEGER NOT NULL DEFAULT 0 CHECK (left_behind IN (0, 1)),
  -- What openAE last called it in the agent's own list. NULL when it never
  -- did. When the agent has another title since, somebody renamed it there.
  given_title    TEXT,
  UNIQUE (provider, native_id)
) STRICT;
CREATE INDEX chat_sessions_chat ON chat_sessions(chat_id);

CREATE TABLE turns (
  id         INTEGER PRIMARY KEY,
  chat_id    TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  session_id INTEGER NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
  state      TEXT NOT NULL CHECK (state IN
             ('queued', 'running', 'waiting_input', 'completed', 'failed', 'interrupted')),
  error      TEXT,
  created_at INTEGER NOT NULL,
  started_at INTEGER,
  ended_at   INTEGER,
  -- What it ran with. NULL for the agent's own choice.
  mode           TEXT,
  effort         TEXT,
  model_provider TEXT,
  model_id       TEXT,
  -- What it used. NULL when the agent doesn't tell, or not what was used
  -- before. The input counts what came from the agent's cache too.
  tokens_input       INTEGER,
  tokens_output      INTEGER,
  tokens_cache_read  INTEGER,
  tokens_cache_write INTEGER,
  tokens_reasoning   INTEGER,
  cost_usd           REAL
) STRICT;
CREATE INDEX turns_chat ON turns(chat_id, id);
CREATE INDEX turns_session ON turns(session_id);

CREATE TABLE messages (
  id           INTEGER PRIMARY KEY,
  chat_id      TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  -- Only the order counts. There is room in between for what is found later.
  position     INTEGER NOT NULL,
  session_id   INTEGER REFERENCES chat_sessions(id) ON DELETE SET NULL,
  turn_id      INTEGER REFERENCES turns(id) ON DELETE SET NULL,
  -- Which entry of the session's own history this is.
  provider_key TEXT,
  kind         TEXT NOT NULL CHECK (kind IN ('user', 'assistant', 'tool')),
  text         TEXT NOT NULL,
  tool_name    TEXT,
  tool_ok      INTEGER CHECK (tool_ok IN (0, 1)),
  tool_ref     TEXT,
  created_at   INTEGER NOT NULL,
  UNIQUE (chat_id, position),
  UNIQUE (session_id, provider_key)
) STRICT;
CREATE INDEX messages_turn ON messages(turn_id) WHERE turn_id IS NOT NULL;

-- The pictures messages show, by their names in the folder openAE keeps them
-- in. One that no message shows anymore is deleted.
CREATE TABLE message_files (
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  name       TEXT NOT NULL,
  PRIMARY KEY (message_id, name)
) STRICT, WITHOUT ROWID;
CREATE INDEX message_files_name ON message_files(name);

-- A chat moving from one agent to another.
CREATE TABLE switches (
  id                   INTEGER PRIMARY KEY,
  chat_id              TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  from_provider        TEXT NOT NULL,
  to_provider          TEXT NOT NULL,
  -- The session it went on in.
  to_session_id        INTEGER REFERENCES chat_sessions(id) ON DELETE SET NULL,
  state                TEXT NOT NULL CHECK (state IN
                       ('preparing', 'completed', 'failed', 'cancelled')),
  error                TEXT,
  -- What the next agent hadn't seen. NULL for the first: from the start.
  first_message_id     INTEGER REFERENCES messages(id) ON DELETE SET NULL,
  last_message_id      INTEGER REFERENCES messages(id) ON DELETE SET NULL,
  -- What it was given, and the message that went with.
  summary              TEXT NOT NULL DEFAULT '',
  summary_limit        INTEGER NOT NULL,
  delivered_message_id INTEGER REFERENCES messages(id) ON DELETE SET NULL,
  created_at           INTEGER NOT NULL,
  ended_at             INTEGER,
  delivered_at         INTEGER
) STRICT;
CREATE INDEX switches_chat ON switches(chat_id, id);
CREATE INDEX switches_session ON switches(to_session_id) WHERE to_session_id IS NOT NULL;
-- Deleting a chat looks for each of its messages here.
CREATE INDEX switches_first ON switches(first_message_id) WHERE first_message_id IS NOT NULL;
CREATE INDEX switches_last ON switches(last_message_id) WHERE last_message_id IS NOT NULL;
CREATE INDEX switches_delivered ON switches(delivered_message_id)
  WHERE delivered_message_id IS NOT NULL;

-- What agents have running beside their turns: subagents, servers, commands.
CREATE TABLE activities (
  chat_id    TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  id         TEXT NOT NULL,
  provider   TEXT NOT NULL,
  kind       TEXT NOT NULL,
  status     TEXT NOT NULL,
  native_id  TEXT,
  parent_id  TEXT,
  title      TEXT NOT NULL,
  started_at INTEGER,
  ended_at   INTEGER,
  updated_at INTEGER NOT NULL,
  output     TEXT NOT NULL,
  -- Everything else about it that is only ever shown.
  details    TEXT NOT NULL CHECK (json_valid(details)),
  PRIMARY KEY (chat_id, id)
) STRICT;

-- What was typed and not sent.
CREATE TABLE drafts (
  chat_id    TEXT PRIMARY KEY REFERENCES chats(id) ON DELETE CASCADE,
  text       TEXT NOT NULL,
  -- A list of paths.
  files      TEXT NOT NULL CHECK (json_valid(files)),
  updated_at INTEGER NOT NULL
) STRICT;

-- The chats an agent may look at because the user linked to them.
CREATE TABLE chat_links (
  chat_id    TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  linked_id  TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (chat_id, linked_id),
  CHECK (chat_id <> linked_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX chat_links_linked ON chat_links(linked_id);

-- Sessions the agents have for a checkout's folder, started here or not.
CREATE TABLE found_sessions (
  checkout_id        INTEGER NOT NULL REFERENCES checkouts(id) ON DELETE CASCADE,
  provider           TEXT NOT NULL,
  native_id          TEXT NOT NULL,
  title              TEXT NOT NULL,
  mode               TEXT,
  model_provider     TEXT,
  model_id           TEXT,
  model_name         TEXT,
  cost_usd           REAL,
  tokens_input       INTEGER NOT NULL,
  tokens_output      INTEGER NOT NULL,
  tokens_cache_read  INTEGER NOT NULL,
  tokens_cache_write INTEGER NOT NULL,
  tokens_reasoning   INTEGER NOT NULL,
  updated_at         INTEGER,
  found_at           INTEGER NOT NULL,
  PRIMARY KEY (checkout_id, provider, native_id)
) STRICT, WITHOUT ROWID;

-- What the clean-up at launch looks for is nearly always nothing. These hold
-- only the rows it is about, so finding them takes no longer as the history
-- grows. Their conditions are those of the queries, word for word: SQLite uses
-- them only then.
CREATE INDEX turns_unfinished ON turns(state)
  WHERE state IN ('queued', 'running', 'waiting_input');
CREATE INDEX switches_unfinished ON switches(state) WHERE state = 'preparing';
CREATE INDEX activities_unfinished ON activities(status)
  WHERE status IN ('queued', 'starting', 'running', 'waiting');
