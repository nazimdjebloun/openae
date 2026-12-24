//! The database schema and how older files catch up with it.

use rusqlite::{Connection, params};

use super::{SessionError, now_seconds};

/// A schema migration: `version` is applied once, in order.
pub(super) struct Migration {
    version: i64,
    sql: &'static str,
}

/// Every schema version, oldest first. Never edit an applied migration;
/// append a new one.
pub(super) const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: "
            CREATE TABLE IF NOT EXISTS conversations (
                id TEXT PRIMARY KEY,
                project_root TEXT NOT NULL,
                title TEXT NOT NULL,
                title_locked INTEGER NOT NULL DEFAULT 0,
                active_provider TEXT NOT NULL,
                active_native_session_id TEXT,
                agent TEXT,
                model_provider_id TEXT,
                model_id TEXT,
                model_name TEXT,
                snoozed_until INTEGER,
                archived_at INTEGER,
                deleted_at INTEGER,
                external_origin TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                last_activity_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS conversations_project_activity
                ON conversations (project_root, last_activity_at DESC);
            CREATE INDEX IF NOT EXISTS conversations_project_deleted
                ON conversations (project_root, deleted_at);

            CREATE TABLE IF NOT EXISTS provider_participations (
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                provider_id TEXT NOT NULL,
                native_session_id TEXT NOT NULL,
                agent TEXT,
                model_provider_id TEXT,
                model_id TEXT,
                model_name TEXT,
                first_used_at INTEGER NOT NULL,
                last_used_at INTEGER NOT NULL,
                PRIMARY KEY (conversation_id, provider_id),
                UNIQUE (provider_id, native_session_id)
            );
            CREATE INDEX IF NOT EXISTS participations_conversation
                ON provider_participations (conversation_id, first_used_at);

            CREATE TABLE IF NOT EXISTS executions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                provider_id TEXT NOT NULL,
                native_session_id TEXT,
                state TEXT NOT NULL,
                started_at INTEGER,
                finished_at INTEGER,
                error TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS executions_conversation
                ON executions (conversation_id, id DESC);

            CREATE TABLE IF NOT EXISTS handoffs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                from_provider TEXT NOT NULL,
                to_provider TEXT NOT NULL,
                state TEXT NOT NULL,
                summary TEXT NOT NULL DEFAULT '',
                summary_version INTEGER NOT NULL,
                context_from_seq INTEGER NOT NULL,
                context_to_seq INTEGER NOT NULL,
                destination_limit INTEGER NOT NULL,
                from_native_session_id TEXT,
                to_native_session_id TEXT,
                error TEXT,
                delivered_at INTEGER,
                created_at INTEGER NOT NULL,
                completed_at INTEGER,
                UNIQUE (conversation_id, summary_version)
            );
            CREATE INDEX IF NOT EXISTS handoffs_conversation
                ON handoffs (conversation_id, id DESC);

            CREATE TABLE IF NOT EXISTS canonical_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                seq INTEGER NOT NULL,
                kind TEXT NOT NULL,
                text TEXT NOT NULL,
                tool_name TEXT,
                tool_ok INTEGER,
                tool_ref TEXT,
                provider_id TEXT,
                execution_id INTEGER REFERENCES executions(id) ON DELETE SET NULL,
                handoff_id INTEGER REFERENCES handoffs(id) ON DELETE SET NULL,
                created_at INTEGER NOT NULL,
                UNIQUE (conversation_id, seq)
            );
            CREATE INDEX IF NOT EXISTS messages_conversation_seq
                ON canonical_messages (conversation_id, seq);

            CREATE TABLE IF NOT EXISTS discovered_provider_sessions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_root TEXT NOT NULL,
                provider_id TEXT NOT NULL,
                native_session_id TEXT NOT NULL,
                title TEXT NOT NULL,
                agent TEXT,
                model_provider_id TEXT,
                model_id TEXT,
                model_name TEXT,
                cost_usd REAL,
                tokens_input INTEGER NOT NULL DEFAULT 0,
                tokens_output INTEGER NOT NULL DEFAULT 0,
                tokens_cache_read INTEGER NOT NULL DEFAULT 0,
                tokens_cache_write INTEGER NOT NULL DEFAULT 0,
                tokens_reasoning INTEGER NOT NULL DEFAULT 0,
                updated_unix REAL,
                discovered_at INTEGER NOT NULL,
                UNIQUE (project_root, provider_id, native_session_id)
            );
            CREATE INDEX IF NOT EXISTS discovered_project
                ON discovered_provider_sessions (project_root, provider_id);

            CREATE TABLE IF NOT EXISTS preferences (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
        ",
    },
    Migration {
        version: 2,
        sql: "
            CREATE INDEX IF NOT EXISTS handoffs_conversation_state
                ON handoffs (conversation_id, state);
            CREATE INDEX IF NOT EXISTS executions_conversation_state
                ON executions (conversation_id, state);
            CREATE INDEX IF NOT EXISTS messages_conversation_kind
                ON canonical_messages (conversation_id, kind);
        ",
    },
    Migration {
        version: 3,
        sql: "
            ALTER TABLE canonical_messages ADD COLUMN provider_key TEXT;
            CREATE UNIQUE INDEX IF NOT EXISTS messages_provider_key
                ON canonical_messages (conversation_id, provider_id, provider_key)
                WHERE provider_key IS NOT NULL;
        ",
    },
    Migration {
        version: 4,
        sql: "
            CREATE TABLE IF NOT EXISTS activities (
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                activity_id TEXT NOT NULL,
                provider_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                confidence TEXT NOT NULL DEFAULT 'reported',
                scope TEXT,
                native_id TEXT,
                parent_id TEXT,
                title TEXT NOT NULL DEFAULT '',
                description TEXT,
                prompt TEXT,
                agent_type TEXT,
                model TEXT,
                model_reported INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL,
                started_at_ms INTEGER,
                completed_at_ms INTEGER,
                progress_json TEXT,
                output TEXT NOT NULL DEFAULT '',
                tools_json TEXT NOT NULL DEFAULT '[]',
                error TEXT,
                exit_code INTEGER,
                url TEXT,
                port INTEGER,
                pid INTEGER,
                cwd TEXT,
                command TEXT,
                resources TEXT NOT NULL DEFAULT '',
                can_stop INTEGER NOT NULL DEFAULT 0,
                stop_handle TEXT,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (conversation_id, activity_id)
            );
            CREATE INDEX IF NOT EXISTS activities_conversation
                ON activities (conversation_id, started_at_ms);
        ",
    },
    Migration {
        version: 5,
        sql: "
            ALTER TABLE conversations ADD COLUMN done_at INTEGER;
        ",
    },
    Migration {
        version: 6,
        sql: "
            ALTER TABLE conversations ADD COLUMN effort TEXT;
            ALTER TABLE provider_participations ADD COLUMN effort TEXT;
            ALTER TABLE conversations ADD COLUMN seen_execution_id INTEGER;
            UPDATE conversations SET seen_execution_id =
                (SELECT MAX(id) FROM executions WHERE conversation_id = conversations.id);
        ",
    },
    Migration {
        version: 7,
        sql: "
            CREATE TABLE IF NOT EXISTS drafts (
                conversation_id TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
                text TEXT NOT NULL,
                files_json TEXT NOT NULL DEFAULT '[]',
                updated_at INTEGER NOT NULL
            );
        ",
    },
    Migration {
        version: 8,
        sql: "
            CREATE TABLE IF NOT EXISTS chat_links (
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                linked_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                created_at INTEGER NOT NULL,
                PRIMARY KEY (conversation_id, linked_id)
            );
        ",
    },
    // What the clean-up at launch looks for is nearly always nothing. These
    // hold only the rows it is about, so finding them doesn't take longer as
    // the history grows. Their conditions are those of the queries, word for
    // word: SQLite uses them only then.
    //
    // The other two are for deleting a conversation, which looks for the
    // messages of each of its turns and switches.
    Migration {
        version: 9,
        sql: "
            CREATE INDEX IF NOT EXISTS executions_unfinished ON executions (state)
                WHERE state IN ('queued', 'running', 'waiting_input');
            CREATE INDEX IF NOT EXISTS handoffs_unfinished ON handoffs (state)
                WHERE state = 'preparing';
            CREATE INDEX IF NOT EXISTS activities_unfinished ON activities (status)
                WHERE status IN ('queued', 'starting', 'running', 'waiting');
            CREATE INDEX IF NOT EXISTS messages_execution
                ON canonical_messages (execution_id);
            CREATE INDEX IF NOT EXISTS messages_handoff
                ON canonical_messages (handoff_id);
        ",
    },
];

pub(super) fn apply_migrations(connection: &mut Connection) -> Result<(), SessionError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at INTEGER NOT NULL
         );",
    )?;
    let applied: Vec<i64> = {
        let mut statement = connection.prepare("SELECT version FROM schema_migrations")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        let mut versions = Vec::new();
        for row in rows {
            versions.push(row?);
        }
        versions
    };
    for migration in MIGRATIONS {
        if applied.contains(&migration.version) {
            continue;
        }
        let tx = connection.transaction()?;
        tx.execute_batch(migration.sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            params![migration.version, now_seconds()],
        )?;
        tx.commit()?;
    }
    Ok(())
}
