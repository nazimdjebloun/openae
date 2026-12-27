-- Sub-agents delegated by one chat to another provider. A child is a normal
-- conversation row whose session, messages and turns work as any other, but
-- it is hidden from the chat list while its delegation row exists. Deleting
-- the parent stops nothing by itself; deleting its row cascades to the
-- delegation and then to the child.
CREATE TABLE delegations (
  id             TEXT PRIMARY KEY,
  parent_chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  child_chat_id  TEXT NOT NULL UNIQUE REFERENCES chats(id) ON DELETE CASCADE,
  -- What the parent agent calls it, such as d1.
  handle         TEXT NOT NULL,
  -- Order in which the parent asked for its children.
  position       INTEGER NOT NULL,
  -- The parent turn that asked, when it was known.
  parent_turn_id INTEGER REFERENCES turns(id) ON DELETE SET NULL,
  title          TEXT NOT NULL,
  state          TEXT NOT NULL
                 CHECK (state IN ('queued', 'running', 'completed', 'failed', 'cancelled', 'interrupted')),
  provider       TEXT NOT NULL,
  model_provider TEXT,
  model_id       TEXT,
  model_name     TEXT,
  effort         TEXT,
  -- The abstract ModeAccess given to the child, when one was chosen.
  access         TEXT,
  worktree       INTEGER NOT NULL DEFAULT 0 CHECK (worktree IN (0, 1)),
  -- The task given at spawn. Kept so a queued run can start later and so the
  -- detail view can show the brief after a restart.
  task           TEXT NOT NULL,
  error          TEXT,
  created_at     INTEGER NOT NULL,
  started_at     INTEGER,
  ended_at       INTEGER,
  updated_at     INTEGER NOT NULL,
  UNIQUE (parent_chat_id, handle)
) STRICT;
CREATE INDEX delegations_parent ON delegations(parent_chat_id, position);
CREATE INDEX delegations_child ON delegations(child_chat_id);
CREATE INDEX delegations_unfinished ON delegations(parent_chat_id)
  WHERE state IN ('queued', 'running');
