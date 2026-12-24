-- openAE's database as a new one starts.

CREATE TABLE conversations (
  id                       TEXT PRIMARY KEY,
  project_root             TEXT NOT NULL,
  title                    TEXT NOT NULL,
  title_locked             INTEGER NOT NULL DEFAULT 0,
  active_provider          TEXT NOT NULL,
  active_native_session_id TEXT,
  agent                    TEXT,
  model_provider_id        TEXT,
  model_id                 TEXT,
  model_name               TEXT,
  effort                   TEXT,
  seen_execution_id        INTEGER,
  snoozed_until            INTEGER,
  archived_at              INTEGER,
  done_at                  INTEGER,
  deleted_at               INTEGER,
  external_origin          TEXT,
  created_at               INTEGER NOT NULL,
  updated_at               INTEGER NOT NULL,
  last_activity_at         INTEGER NOT NULL
);
CREATE INDEX conversations_project_activity ON conversations (project_root, last_activity_at DESC);

CREATE TABLE provider_participations (
  conversation_id   TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  provider_id       TEXT NOT NULL,
  native_session_id TEXT NOT NULL,
  agent             TEXT,
  model_provider_id TEXT,
  model_id          TEXT,
  model_name        TEXT,
  effort            TEXT,
  first_used_at     INTEGER NOT NULL,
  last_used_at      INTEGER NOT NULL,
  PRIMARY KEY (conversation_id, provider_id),
  UNIQUE (provider_id, native_session_id)
);

CREATE TABLE executions (
  id                INTEGER PRIMARY KEY AUTOINCREMENT,
  conversation_id   TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  provider_id       TEXT NOT NULL,
  native_session_id TEXT,
  state             TEXT NOT NULL,
  started_at        INTEGER,
  finished_at       INTEGER,
  error             TEXT,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL
);
CREATE INDEX executions_conversation ON executions (conversation_id, id DESC);

CREATE TABLE handoffs (
  id                     INTEGER PRIMARY KEY AUTOINCREMENT,
  conversation_id        TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  from_provider          TEXT NOT NULL,
  to_provider            TEXT NOT NULL,
  state                  TEXT NOT NULL,
  summary                TEXT NOT NULL DEFAULT '',
  summary_version        INTEGER NOT NULL,
  context_from_seq       INTEGER NOT NULL,
  context_to_seq         INTEGER NOT NULL,
  destination_limit      INTEGER NOT NULL,
  from_native_session_id TEXT,
  to_native_session_id   TEXT,
  error                  TEXT,
  delivered_at           INTEGER,
  created_at             INTEGER NOT NULL,
  completed_at           INTEGER,
  UNIQUE (conversation_id, summary_version)
);
CREATE INDEX handoffs_conversation ON handoffs (conversation_id, id DESC);

CREATE TABLE canonical_messages (
  id              INTEGER PRIMARY KEY AUTOINCREMENT,
  conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  seq             INTEGER NOT NULL,
  kind            TEXT NOT NULL,
  text            TEXT NOT NULL,
  tool_name       TEXT,
  tool_ok         INTEGER,
  tool_ref        TEXT,
  provider_id     TEXT,
  provider_key    TEXT,
  execution_id    INTEGER REFERENCES executions(id) ON DELETE SET NULL,
  handoff_id      INTEGER REFERENCES handoffs(id) ON DELETE SET NULL,
  created_at      INTEGER NOT NULL,
  UNIQUE (conversation_id, seq)
);
CREATE UNIQUE INDEX messages_provider_key
  ON canonical_messages (conversation_id, provider_id, provider_key) WHERE provider_key IS NOT NULL;
-- Deleting a conversation looks for the messages of each of its turns and switches.
CREATE INDEX messages_execution ON canonical_messages (execution_id);
CREATE INDEX messages_handoff ON canonical_messages (handoff_id);

CREATE TABLE activities (
  conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  activity_id     TEXT NOT NULL,
  provider_id     TEXT NOT NULL,
  kind            TEXT NOT NULL,
  confidence      TEXT NOT NULL DEFAULT 'reported',
  scope           TEXT,
  native_id       TEXT,
  parent_id       TEXT,
  title           TEXT NOT NULL DEFAULT '',
  description     TEXT,
  prompt          TEXT,
  agent_type      TEXT,
  model           TEXT,
  model_reported  INTEGER NOT NULL DEFAULT 0,
  status          TEXT NOT NULL,
  started_at_ms   INTEGER,
  completed_at_ms INTEGER,
  progress_json   TEXT,
  output          TEXT NOT NULL DEFAULT '',
  tools_json      TEXT NOT NULL DEFAULT '[]',
  error           TEXT,
  exit_code       INTEGER,
  url             TEXT,
  port            INTEGER,
  pid             INTEGER,
  cwd             TEXT,
  command         TEXT,
  resources       TEXT NOT NULL DEFAULT '',
  can_stop        INTEGER NOT NULL DEFAULT 0,
  stop_handle     TEXT,
  updated_at      INTEGER NOT NULL,
  PRIMARY KEY (conversation_id, activity_id)
);

CREATE TABLE drafts (
  conversation_id TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
  text            TEXT NOT NULL,
  files_json      TEXT NOT NULL DEFAULT '[]',
  updated_at      INTEGER NOT NULL
);

CREATE TABLE chat_links (
  conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  linked_id       TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  created_at      INTEGER NOT NULL,
  PRIMARY KEY (conversation_id, linked_id)
);
CREATE INDEX chat_links_linked ON chat_links (linked_id);

CREATE TABLE discovered_provider_sessions (
  id                 INTEGER PRIMARY KEY AUTOINCREMENT,
  project_root       TEXT NOT NULL,
  provider_id        TEXT NOT NULL,
  native_session_id  TEXT NOT NULL,
  title              TEXT NOT NULL,
  agent              TEXT,
  model_provider_id  TEXT,
  model_id           TEXT,
  model_name         TEXT,
  cost_usd           REAL,
  tokens_input       INTEGER NOT NULL DEFAULT 0,
  tokens_output      INTEGER NOT NULL DEFAULT 0,
  tokens_cache_read  INTEGER NOT NULL DEFAULT 0,
  tokens_cache_write INTEGER NOT NULL DEFAULT 0,
  tokens_reasoning   INTEGER NOT NULL DEFAULT 0,
  updated_unix       REAL,
  discovered_at      INTEGER NOT NULL,
  UNIQUE (project_root, provider_id, native_session_id)
);

CREATE TABLE preferences (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

-- What the clean-up at launch looks for is nearly always nothing. These hold
-- only the rows it is about, so finding them takes no longer as the history
-- grows. Their conditions are those of the queries, word for word: SQLite uses
-- them only then.
CREATE INDEX executions_unfinished ON executions (state)
  WHERE state IN ('queued', 'running', 'waiting_input');
CREATE INDEX handoffs_unfinished ON handoffs (state) WHERE state = 'preparing';
CREATE INDEX activities_unfinished ON activities (status)
  WHERE status IN ('queued', 'starting', 'running', 'waiting');
