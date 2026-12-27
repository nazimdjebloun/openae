-- Permission modes that are separate from the agent mode (Grok's Ask, Auto
-- and Always-approve), stored alongside the mode of each provider session.
ALTER TABLE chat_sessions ADD COLUMN permission TEXT;
