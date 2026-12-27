use ::projects::Registry;

use super::*;
use crate::model::*;

fn new_conversation(id: &str, provider: &str, native: Option<&str>, now: i64) -> NewConversation {
    NewConversation {
        id: id.to_owned(),
        project_id: project().id.0,
        checkout_id: None,
        title: "New chat".to_owned(),
        active_provider: provider.to_owned(),
        active_native_session_id: native.map(str::to_owned),
        agent: None,
        permission: None,
        model: None,
        adopted: false,
        created_at: now,
    }
}

/// The project the conversations of these tests are in.
fn project() -> ::projects::Project {
    let mut registry = Registry::default();
    let id = registry.add(Path::new("/repo"), 1, || 1);
    let mut project = registry.get(&id).expect("project").clone();
    project.id = ::projects::ProjectId("repo".to_owned());
    project
}

/// A database with that project in it.
fn store() -> SessionStore {
    let store = SessionStore::open_in_memory().expect("open");
    store.save_projects(&[(0, project())]).expect("project");
    store
}

fn model(provider: &str, id: &str) -> ModelSpec {
    ModelSpec {
        provider_id: provider.to_owned(),
        model_id: id.to_owned(),
        name: id.to_owned(),
    }
}

const FIRST: schema::Migration = schema::Migration {
    version: 1,
    sql: "CREATE TABLE a (id INTEGER PRIMARY KEY);
          CREATE TABLE b (a INTEGER NOT NULL REFERENCES a(id) ON DELETE CASCADE);
          INSERT INTO a VALUES (1);
          INSERT INTO b VALUES (1);",
};
/// Rebuilds the table the other one refers to.
const REBUILD: schema::Migration = schema::Migration {
    version: 2,
    sql: "CREATE TABLE a2 (id INTEGER PRIMARY KEY, name TEXT);
          INSERT INTO a2 (id) SELECT id FROM a;
          DROP TABLE a;
          ALTER TABLE a2 RENAME TO a;",
};
const LOSES_ROWS: schema::Migration = schema::Migration {
    version: 2,
    sql: "DELETE FROM a;",
};

#[test]
fn an_older_database_is_copied_then_brought_up_to_date_or_left_as_it_was() {
    let dir = assert_fs::TempDir::new().expect("temp dir");
    let path = dir.path().join("openae.db");
    let steps = std::cell::RefCell::new(Vec::new());
    let open = |migrations: &[schema::Migration]| {
        steps.borrow_mut().clear();
        opening::open_with(&path, migrations, &|step| steps.borrow_mut().push(step))
    };
    let rows = |opened: &opening::Opened| -> i64 {
        opened
            .connection
            .query_row("SELECT COUNT(*) FROM b JOIN a ON a.id = b.a", [], |row| {
                row.get(0)
            })
            .expect("count")
    };
    let first = open(&[FIRST]).expect("a new one");
    assert!(steps.borrow().is_empty(), "nothing to tell about a new one");
    let shrinks: i64 = first
        .connection
        .pragma_query_value(None, "auto_vacuum", |row| row.get(0))
        .expect("auto_vacuum");
    assert_eq!(shrinks, 2);
    // It is in use.
    assert!(matches!(open(&[FIRST, REBUILD]), Err(SessionError::InUse)));
    drop(first);

    // An update that loses something is undone, and its copy stays.
    assert!(matches!(
        open(&[FIRST, LOSES_ROWS]),
        Err(SessionError::Astray { tables }) if tables == "b"
    ));
    assert_eq!(rows(&open(&[FIRST]).expect("still at 1")), 1);
    let backup = backups(&path).pop().expect("a copy");

    let updated = open(&[FIRST, REBUILD]).expect("update");
    assert_eq!(
        rows(&updated),
        1,
        "rebuilding a table deletes no rows of others"
    );
    assert_eq!(
        *steps.borrow(),
        [OpenStep::BackingUp, OpenStep::Updating, OpenStep::Checking]
    );
    assert!(restore_backup(&path, &backup).is_err(), "it is in use");
    drop(updated);

    assert!(matches!(
        open(&[FIRST]),
        Err(SessionError::TooNew {
            found: 2,
            newest: 1
        })
    ));
    let aside = restore_backup(&path, &backup).expect("restore");
    assert!(aside.is_file());
    assert_eq!(rows(&open(&[FIRST]).expect("the copy")), 1);
    assert!(matches!(
        open(&[REBUILD]),
        Err(SessionError::InBetween { found: 1 })
    ));
    std::fs::write(&path, "not a database, but long enough to be looked at").expect("write");
    assert!(open(&[FIRST]).is_err());
}

#[test]
fn a_project_has_one_main_folder_and_worktrees_that_leave_their_row() {
    let store = SessionStore::open_in_memory().expect("open");
    let mut registry = Registry::default();
    let id = registry.add(Path::new("/work/app"), 1, || 1);
    let main = registry.get(&id).expect("project").clone();
    store.save_projects(&[(0, main.clone())]).expect("save");
    let worktree = |id| Worktree {
        id,
        project: main.id.clone(),
        path: "/work/app-worktrees/fix".into(),
        base_branch: Some("main".into()),
        base_commit: None,
        ours: true,
        branch: None,
        removal: None,
        created_at: 2,
        removed_at: None,
    };
    store.add_worktree(&worktree(2)).expect("add");
    assert!(store.add_worktree(&worktree(3)).is_err(), "it is in use");
    assert!(store.remove_worktree(2, 5).expect("remove"));
    assert!(!store.remove_worktree(1, 5).expect("the main one stays"));
    store.add_worktree(&worktree(3)).expect("free again");
    let found = store.worktrees(&main.id).expect("read");
    let gone: Vec<_> = found
        .iter()
        .map(|tree| (tree.id, tree.removed_at))
        .collect();
    assert_eq!(gone, [(2, Some(5)), (3, None)]);

    let connection = store.connection.lock();
    for wrong in [
        "DELETE FROM checkouts WHERE id = 1",
        "UPDATE checkouts SET is_main = 0 WHERE id = 1",
        "UPDATE checkouts SET removed_at = 1 WHERE id = 1",
        "INSERT INTO checkouts (id, project_id, path, path_key, is_main, created_at)
         SELECT 9, id, 'x', 'x', 1, 0 FROM projects",
    ] {
        assert!(connection.execute(wrong, []).is_err(), "{wrong}");
    }
    connection
        .execute("DELETE FROM projects", [])
        .expect("the project and all of it");
    let left: i64 = connection
        .query_row("SELECT COUNT(*) FROM checkouts", [], |row| row.get(0))
        .expect("count");
    assert_eq!(left, 0);
}

#[test]
fn done_is_a_state_of_its_own_and_undoable() {
    let store = store();
    store
        .create_conversation(new_conversation("c1", "claude", Some("native-1"), 10))
        .expect("create");
    let done_at = || {
        store
            .conversation("c1")
            .expect("read")
            .expect("row")
            .done_at
    };
    assert!(store.set_done("c1", true, 20).expect("done"));
    assert_eq!(done_at(), Some(20));
    assert!(store.set_done("c1", false, 21).expect("undone"));
    assert_eq!(done_at(), None);
}

fn activity(id: &str, status: &str, updated_at: i64) -> ActivityRecord {
    ActivityRecord {
        id: id.to_owned(),
        provider_id: "claude".to_owned(),
        kind: "subagent".to_owned(),
        confidence: "reported".to_owned(),
        scope: Some("background".to_owned()),
        native_id: Some("task-1".to_owned()),
        parent_id: None,
        title: "Research".to_owned(),
        description: None,
        prompt: Some("Look into it".to_owned()),
        agent_type: Some("general-purpose".to_owned()),
        model: None,
        model_reported: false,
        status: status.to_owned(),
        started_at_ms: Some(1_700_000_000_000),
        completed_at_ms: None,
        progress_json: None,
        output: "working".to_owned(),
        tools_json: "[]".to_owned(),
        error: None,
        exit_code: None,
        url: None,
        port: None,
        pid: None,
        cwd: None,
        command: None,
        resources: String::new(),
        can_stop: false,
        stop_handle: None,
        updated_at,
    }
}

#[test]
fn activities_upsert_and_stale_running_rows_interrupt() {
    let store = store();
    store
        .create_conversation(new_conversation("c1", "claude", Some("n1"), 100))
        .expect("create");
    store
        .upsert_activity("c1", &activity("claude:t1", "running", 200))
        .expect("upsert");
    // A second snapshot replaces the first under the same id.
    store
        .upsert_activity("c1", &activity("claude:t1", "completed", 300))
        .expect("upsert again");
    store
        .upsert_activity("c1", &activity("claude:t2", "running", 400))
        .expect("upsert second");
    let rows = store.activities("c1").expect("read");
    assert_eq!(rows.len(), 2);
    let first = rows.iter().find(|row| row.id == "claude:t1").expect("row");
    assert_eq!(first.status, "completed");
    assert_eq!(first.prompt.as_deref(), Some("Look into it"));
    // A new process lifetime interrupts what was left running.
    assert_eq!(store.interrupt_stale_activities(500).expect("interrupt"), 1);
    let rows = store.activities("c1").expect("read again");
    assert_eq!(
        rows.iter()
            .find(|row| row.id == "claude:t2")
            .expect("row")
            .status,
        "interrupted"
    );
    assert_eq!(
        rows.iter()
            .find(|row| row.id == "claude:t1")
            .expect("row")
            .status,
        "completed"
    );
}

#[test]
fn conversation_lifecycle_and_snooze_expiry() {
    let store = store();
    store
        .create_conversation(new_conversation("c1", "claude", Some("n1"), 100))
        .expect("create");
    assert!(
        store
            .auto_title_conversation("c1", "Fix tests", 101)
            .expect("auto title")
    );
    assert!(
        store
            .rename_conversation("c1", "My title", 102)
            .expect("rename")
    );
    assert!(
        !store
            .auto_title_conversation("c1", "Provider title", 103)
            .expect("locked title stays")
    );
    assert_eq!(
        store.conversation("c1").expect("read").map(|c| c.title),
        Some("My title".to_owned())
    );

    store.set_snoozed("c1", Some(200), 104).expect("snooze");
    let record = store.conversation("c1").expect("read").expect("exists");
    assert_eq!(record.snoozed_until, Some(200));
    assert!(store.expire_snoozes(199).expect("expire").is_empty());
    assert_eq!(
        store.expire_snoozes(200).expect("expire"),
        vec!["c1".to_owned()]
    );
    assert_eq!(
        store
            .conversation("c1")
            .expect("read")
            .and_then(|c| c.snoozed_until),
        None
    );

    store.set_snoozed("c1", Some(0), 201).expect("indefinite");
    // Someone expired? Indefinite stays until cleared.
    assert!(store.expire_snoozes(i64::MAX).expect("expire").is_empty());
    store.set_archived("c1", true, 202).expect("archive");
    let record = store.conversation("c1").expect("read").expect("exists");
    assert!(record.archived_at.is_some());
    assert!(record.snoozed_until.is_none());
    store.soft_delete_conversation("c1", 203).expect("trash");
    let record = store.conversation("c1").expect("read").expect("exists");
    assert!(record.deleted_at.is_some());
    store.restore_conversation("c1", 204).expect("restore");
    assert!(
        store
            .conversation("c1")
            .expect("read")
            .is_some_and(|c| c.deleted_at.is_none())
    );
    store.purge_conversation("c1").expect("purge");
    assert!(store.conversation("c1").expect("read").is_none());
}

#[test]
fn handoffs_are_kept_and_switch_provider_atomically() {
    let store = store();
    store
        .create_conversation(new_conversation("c1", "claude", Some("claude-1"), 10))
        .expect("create");
    let first = store
        .create_handoff(NewHandoff {
            id: None,
            conversation_id: "c1".to_owned(),
            from_provider: "claude".to_owned(),
            to_provider: "codex".to_owned(),
            state: HandoffState::Preparing,
            context_from_seq: 1,
            context_to_seq: 4,
            destination_limit: 12_000,
            error: None,
            created_at: 20,
            completed_at: None,
        })
        .expect("handoff");
    assert!(
        store
            .fail_handoff(first.id, "codex not installed", 21)
            .expect("fail")
    );
    let second = store
        .create_handoff(NewHandoff {
            id: None,
            conversation_id: "c1".to_owned(),
            from_provider: "claude".to_owned(),
            to_provider: "codex".to_owned(),
            state: HandoffState::Preparing,
            context_from_seq: 1,
            context_to_seq: 4,
            destination_limit: 12_000,
            error: None,
            created_at: 22,
            completed_at: None,
        })
        .expect("handoff");
    let finalize = HandoffFinalize {
        handoff_id: second.id,
        conversation_id: "c1".to_owned(),
        to_provider: "codex".to_owned(),
        summary: "# summary".to_owned(),
        native_session_id: "codex-1".to_owned(),
        model: Some(model("openai", "gpt-5")),
        agent: None,
        permission: None,
        effort: None,
        checkout_id: None,
        now: 23,
    };
    assert!(store.finalize_handoff(finalize.clone()).expect("finalize"));
    // A second finalize (cancelled or raced) does nothing.
    assert!(!store.finalize_handoff(finalize).expect("idempotent"));
    let conversation = store.conversation("c1").expect("read").expect("exists");
    assert_eq!(conversation.active_provider, "codex");
    assert_eq!(
        conversation.active_native_session_id.as_deref(),
        Some("codex-1")
    );
    let histories = store.handoffs("c1").expect("handoffs");
    assert_eq!(histories.len(), 2);
    assert_eq!(histories[0].state, HandoffState::Failed);
    assert_eq!(histories[0].error.as_deref(), Some("codex not installed"));
    assert_eq!(histories[1].state, HandoffState::Completed);
    let participations = store.participations("c1").expect("participations");
    assert_eq!(participations.len(), 2);
    assert_eq!(participations[0].provider_id, "claude");
    assert_eq!(participations[1].provider_id, "codex");
    assert_eq!(
        participations[1]
            .model
            .as_ref()
            .map(|m| m.model_id.as_str()),
        Some("gpt-5")
    );
}

#[test]
fn retargeting_an_unstarted_conversation_replaces_provider_and_participation() {
    let store = store();
    store
        .create_conversation(new_conversation("c1", "opencode", Some("oc-1"), 10))
        .expect("create");
    let model = model("openai", "gpt-5");

    // A draft pick records the destination and drops the eagerly created
    // empty session's participation when the provider changes.
    assert!(
        store
            .retarget_conversation("c1", "codex", Some(&model), None, 20)
            .expect("retarget")
    );
    let conversation = store.conversation("c1").expect("read").expect("exists");
    assert_eq!(conversation.active_provider, "codex");
    assert!(conversation.active_native_session_id.is_none());
    assert_eq!(
        conversation.model.as_ref().map(|m| m.model_id.as_str()),
        Some("gpt-5")
    );
    assert!(
        store
            .participations("c1")
            .expect("participations")
            .is_empty()
    );

    // Materializing binds the new native session and its participation.
    assert!(
        store
            .retarget_conversation("c1", "codex", Some(&model), Some("codex-1"), 30)
            .expect("materialize")
    );
    let conversation = store.conversation("c1").expect("read").expect("exists");
    assert_eq!(
        conversation.active_native_session_id.as_deref(),
        Some("codex-1")
    );
    let participations = store.participations("c1").expect("participations");
    assert_eq!(participations.len(), 1);
    assert_eq!(participations[0].native_session_id, "codex-1");
    assert_eq!(
        participations[0]
            .model
            .as_ref()
            .map(|m| m.model_id.as_str()),
        Some("gpt-5")
    );
}

#[test]
fn cancelling_prevents_finalize_and_keeps_previous_provider() {
    let store = store();
    store
        .create_conversation(new_conversation("c1", "claude", Some("claude-1"), 10))
        .expect("create");
    let handoff = store
        .create_handoff(NewHandoff {
            id: None,
            conversation_id: "c1".to_owned(),
            from_provider: "claude".to_owned(),
            to_provider: "opencode".to_owned(),
            state: HandoffState::Preparing,
            context_from_seq: 1,
            context_to_seq: 1,
            destination_limit: 14_000,
            error: None,
            created_at: 20,
            completed_at: None,
        })
        .expect("handoff");
    assert!(store.cancel_handoff(handoff.id, 21).expect("cancel"));
    assert!(
        !store
            .finalize_handoff(HandoffFinalize {
                handoff_id: handoff.id,
                conversation_id: "c1".to_owned(),
                to_provider: "opencode".to_owned(),
                summary: "late".to_owned(),
                native_session_id: "oc-1".to_owned(),
                model: None,
                agent: None,
                permission: None,
                effort: None,
                checkout_id: None,
                now: 22,
            })
            .expect("finalize")
    );
    let conversation = store.conversation("c1").expect("read").expect("exists");
    assert_eq!(conversation.active_provider, "claude");
    assert_eq!(store.participations("c1").expect("parts").len(), 1);
}

#[test]
fn executions_track_active_and_terminal_states() {
    let store = store();
    store
        .create_conversation(new_conversation("c1", "codex", Some("codex-1"), 10))
        .expect("create");
    let mut execution = ExecutionRecord::queued(store.new_id(), "c1", "codex", Some("codex-1"), 11);
    store.save_execution(&execution).expect("save");
    assert!(execution.run(Some("codex-1"), 12));
    assert!(!execution.run(Some("codex-1"), 13), "it runs already");
    store.save_execution(&execution).expect("save");
    assert_eq!(execution.started_at, Some(12));
    assert!(execution.wait(15));
    store.save_execution(&execution).expect("save");
    let waiting = store
        .execution(execution.id)
        .expect("read")
        .expect("exists");
    assert_eq!(waiting, execution);
    assert_eq!(waiting.state, ExecutionState::WaitingForInput);
    assert_eq!(waiting.started_at, Some(12));
    assert!(execution.finish(ExecutionState::Failed, Some("boom"), 20));
    store.save_execution(&execution).expect("save");
    store.save_execution(&waiting).expect("a late save");
    let failed = store.latest_execution("c1").expect("read").expect("exists");
    assert_eq!(failed.state, ExecutionState::Failed);
    assert_eq!(failed.finished_at, Some(20));
    assert_eq!(failed.error.as_deref(), Some("boom"));
}

#[test]
fn discovery_replaces_per_provider_and_hides_linked_sessions() {
    let store = store();
    store
        .create_conversation(new_conversation("c1", "claude", Some("claude-linked"), 10))
        .expect("create");
    let sessions = vec![
        DiscoveredSessionInput {
            provider_id: "claude".to_owned(),
            native_session_id: "claude-linked".to_owned(),
            title: "Linked".to_owned(),
            agent: None,
            model: None,
            cost_usd: Some(0.25),
            tokens_input: 100,
            tokens_output: 50,
            tokens_cache_read: 10,
            tokens_cache_write: 5,
            tokens_reasoning: 2,
            updated_unix: Some(1_700_000_100.),
        },
        DiscoveredSessionInput {
            provider_id: "claude".to_owned(),
            native_session_id: "claude-external".to_owned(),
            title: "External".to_owned(),
            agent: Some("plan".to_owned()),
            model: Some(model("anthropic", "sonnet")),
            cost_usd: None,
            tokens_input: 10,
            tokens_output: 5,
            tokens_cache_read: 0,
            tokens_cache_write: 0,
            tokens_reasoning: 0,
            updated_unix: Some(1_700_000_200.),
        },
    ];
    store
        .replace_discovered_sessions(1, "claude", &sessions, 100)
        .expect("discover");
    // Finding the same again writes nothing.
    let before = store.connection.lock().total_changes();
    store
        .replace_discovered_sessions(1, "claude", &sessions, 105)
        .expect("discover again");
    assert_eq!(store.connection.lock().total_changes(), before);
    let unlinked = store
        .unlinked_discovered_sessions("repo")
        .expect("unlinked");
    assert_eq!(unlinked.len(), 1);
    assert_eq!(unlinked[0].native_session_id, "claude-external");
    assert_eq!(
        store
            .conversation_for_native_session("claude", "claude-linked")
            .expect("linked"),
        Some("c1".to_owned())
    );
    // Replacing one provider never touches another provider's rows.
    store
        .replace_discovered_sessions(
            1,
            "codex",
            &[DiscoveredSessionInput {
                provider_id: "codex".to_owned(),
                native_session_id: "codex-external".to_owned(),
                title: "Codex external".to_owned(),
                agent: None,
                model: None,
                cost_usd: None,
                tokens_input: 0,
                tokens_output: 0,
                tokens_cache_read: 0,
                tokens_cache_write: 0,
                tokens_reasoning: 0,
                updated_unix: None,
            }],
            101,
        )
        .expect("discover codex");
    assert_eq!(
        store
            .unlinked_discovered_sessions("repo")
            .expect("unlinked")
            .len(),
        2
    );
    // Even a trashed conversation keeps its link, so the provider
    // session is not offered as a duplicate external row.
    store.soft_delete_conversation("c1", 102).expect("trash");
    assert!(
        store
            .unlinked_discovered_sessions("repo")
            .expect("unlinked")
            .iter()
            .all(|session| session.native_session_id != "claude-linked")
    );
    // Purging the openAE row makes the provider session discoverable again.
    store.purge_conversation("c1").expect("purge");
    assert!(
        store
            .unlinked_discovered_sessions("repo")
            .expect("unlinked")
            .iter()
            .any(|session| session.native_session_id == "claude-linked")
    );
}

#[test]
fn canonical_messages_keep_their_order() {
    let store = store();
    store
        .create_conversation(new_conversation("c1", "claude", Some("n1"), 10))
        .expect("create");
    let first = store
        .append_message(
            "c1",
            NewMessage::user("First", Some("claude".to_owned()), 11),
        )
        .expect("message");
    let second = store
        .append_message(
            "c1",
            NewMessage::assistant("Reply", Some("claude".to_owned()), 12),
        )
        .expect("message");
    assert!(first.seq < second.seq);
    assert_eq!(store.max_seq("c1").expect("seq"), second.seq);
    let after = store.messages_after("c1", first.seq).expect("after");
    assert_eq!(after, [second]);
    let conversation = store.conversation("c1").expect("read").expect("exists");
    assert_eq!(conversation.last_activity_at, 12);
}

#[test]
fn opening_a_database_file_reconciles_in_flight_work_from_a_previous_run() {
    let path = std::env::temp_dir().join(format!("app-sessions-test-{}.db", new_conversation_id()));
    let store = SessionStore::open(&path).expect("open");
    store.save_projects(&[(0, project())]).expect("project");
    store
        .create_conversation(new_conversation("c1", "claude", Some("n1"), 100))
        .expect("create");
    let mut execution = ExecutionRecord::queued(store.new_id(), "c1", "claude", Some("n1"), 101);
    execution.run(Some("n1"), 102);
    store.save_execution(&execution).expect("running");
    let handoff = store
        .create_handoff(NewHandoff {
            id: None,
            conversation_id: "c1".to_owned(),
            from_provider: "claude".to_owned(),
            to_provider: "codex".to_owned(),
            state: HandoffState::Preparing,
            context_from_seq: 1,
            context_to_seq: 1,
            destination_limit: 12_000,
            error: None,
            created_at: 103,
            completed_at: None,
        })
        .expect("handoff");
    drop(store);
    let reopened = SessionStore::open(&path).expect("reopen");
    let execution = reopened
        .execution(execution.id)
        .expect("read")
        .expect("execution kept");
    assert_eq!(execution.state, ExecutionState::Interrupted);
    assert!(execution.finished_at.is_some());
    assert!(
        execution
            .error
            .as_deref()
            .unwrap_or("")
            .contains("openAE closed")
    );
    let handoff = reopened
        .handoff(handoff.id)
        .expect("read")
        .expect("handoff kept");
    assert_eq!(handoff.state, HandoffState::Failed);
    assert!(
        handoff
            .error
            .as_deref()
            .unwrap_or("")
            .contains("openAE closed")
    );
    // The conversation itself and its provider participation are intact.
    assert_eq!(
        reopened
            .conversation("c1")
            .expect("read")
            .map(|conversation| conversation.active_provider),
        Some("claude".to_owned())
    );
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

#[test]
fn ordered_replacement_keeps_ids_and_sets_keys() {
    let store = store();
    store
        .create_conversation(new_conversation("c1", "opencode", Some("ses_1"), 1))
        .expect("conversation");
    let first = store
        .append_message(
            "c1",
            NewMessage::assistant("answer", Some("opencode".to_owned()), 2),
        )
        .expect("assistant");
    let second = store
        .append_message(
            "c1",
            NewMessage::user("question", Some("opencode".to_owned()), 1),
        )
        .expect("user");
    let ordered = vec![
        OrderedMessage::Existing {
            id: second.id,
            provider_key: Some("m1:user".to_owned()),
            refresh: None,
        },
        OrderedMessage::Existing {
            id: first.id,
            provider_key: Some("m1:part:0".to_owned()),
            refresh: None,
        },
        OrderedMessage::New(
            NewMessage::assistant("external", Some("opencode".to_owned()), 3)
                .with_provider_key(Some("m2:part:0".to_owned())),
        ),
    ];
    let messages = store
        .replace_ordered_messages("c1", &ordered)
        .expect("replace");
    assert_eq!(messages.len(), 3);
    assert_eq!(
        messages
            .iter()
            .map(|message| (message.id, message.text.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (second.id, "question"),
            (first.id, "answer"),
            (messages[2].id, "external"),
        ]
    );
    assert_eq!(
        messages
            .iter()
            .map(|message| message.provider_key.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("m1:user"), Some("m1:part:0"), Some("m2:part:0")]
    );
    // The unique provider key index rejects the same key on a second row.
    let duplicate = store.append_message(
        "c1",
        NewMessage::user("again", Some("opencode".to_owned()), 4)
            .with_provider_key(Some("m1:user".to_owned())),
    );
    assert!(duplicate.is_err());
}

#[test]
fn new_ids_only_go_up_and_stay_above_the_stored_ones() {
    let path = std::env::temp_dir().join(format!("app-sessions-test-{}.db", new_conversation_id()));
    let store = SessionStore::open(&path).expect("open");
    store.save_projects(&[(0, project())]).expect("project");
    let ids: Vec<i64> = (0..1000).map(|_| store.new_id()).collect();
    assert!(ids.is_sorted_by(|a, b| a < b));
    store
        .create_conversation(new_conversation("c1", "claude", Some("n1"), 100))
        .expect("create");
    // From a computer whose clock was a century ahead.
    let ahead = ids[0] * 2;
    let mut message = NewMessage::user("Hello", None, 100);
    message.id = Some(ahead);
    let stored = store.append_message("c1", message).expect("append");
    assert_eq!(stored.id, ahead);
    drop(store);
    let reopened = SessionStore::open(&path).expect("reopen");
    assert!(reopened.new_id() > ahead);
    drop(reopened);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn putting_messages_in_order_writes_only_those_that_moved() {
    let store = store();
    store
        .create_conversation(new_conversation("c1", "opencode", Some("n1"), 100))
        .expect("create");
    let same = |id, key: &str| OrderedMessage::Existing {
        id,
        provider_key: Some(key.to_owned()),
        refresh: None,
    };
    let ids: Vec<i64> = ["one", "two", "three"]
        .into_iter()
        .map(|key| {
            let message = NewMessage::user(key, Some("opencode".to_owned()), 100)
                .with_provider_key(Some(key.to_owned()));
            store.append_message("c1", message).expect("append").id
        })
        .collect();
    let writes = |ordered: &[OrderedMessage]| {
        let before = store.connection.lock().total_changes();
        let messages = store
            .replace_ordered_messages("c1", ordered)
            .expect("replace");
        let texts: Vec<String> = messages.into_iter().map(|message| message.text).collect();
        (store.connection.lock().total_changes() - before, texts)
    };

    let as_it_was = [
        same(ids[0], "one"),
        same(ids[1], "two"),
        same(ids[2], "three"),
    ];
    assert_eq!(writes(&as_it_was).0, 0);
    // The last two trade places, keys and all.
    let swapped = [
        same(ids[0], "one"),
        same(ids[2], "two"),
        same(ids[1], "three"),
    ];
    let (count, texts) = writes(&swapped);
    assert_eq!(count, 4);
    assert_eq!(texts, ["one", "three", "two"]);
}

/// What runs at launch and on every project switch must not read more as the
/// other projects' history grows.
#[test]
fn launching_and_switching_scan_no_table() {
    let store = store();
    let connection = store.connection.lock();
    let queries = [
        "UPDATE turns SET state = 'interrupted'
         WHERE state IN ('queued', 'running', 'waiting_input')",
        "UPDATE switches SET state = 'failed' WHERE state = 'preparing'",
        "UPDATE activities SET status = 'interrupted'
         WHERE status IN ('queued', 'starting', 'running', 'waiting')",
        "DELETE FROM messages WHERE turn_id = 1",
        "DELETE FROM chats WHERE id = 'c1'",
        &super::conversations::conversations_of_project(),
        &super::conversations::participations_of_project(),
        &super::conversations::latest_executions(),
        &super::conversations::latest_handoffs(),
    ];
    for query in queries {
        let mut statement = connection
            .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
            .expect("prepare");
        let given = vec![rusqlite::types::Null; statement.parameter_count()];
        let steps: Vec<String> = statement
            .query_map(rusqlite::params_from_iter(given), |row| row.get(3))
            .expect("explain")
            .collect::<Result<_, _>>()
            .expect("steps");
        for step in steps {
            assert!(
                !step.starts_with("SCAN") || step.contains("_unfinished"),
                "{query}\nreads a whole table: {step}"
            );
        }
    }
}

#[test]
fn a_chat_works_in_a_checkout_of_its_own_project() {
    let store = store();
    let worktree = |id| Worktree {
        id,
        project: project().id,
        path: format!("/repo-worktrees/{id}").into(),
        base_branch: None,
        base_commit: None,
        ours: true,
        branch: None,
        removal: None,
        created_at: 2,
        removed_at: None,
    };
    store.add_worktree(&worktree(2)).expect("worktree");
    let mut other = project();
    other.id = ::projects::ProjectId("other".to_owned());
    (other.path, other.main_checkout) = ("/other".into(), 3);
    store.save_projects(&[(1, other)]).expect("another");

    let main = store
        .create_conversation(new_conversation("c1", "claude", None, 10))
        .expect("in the main folder");
    let folder = project().path.to_string_lossy().into_owned();
    assert_eq!((main.checkout_id, &main.folder), (1, &folder));
    let in_checkout = |id: &str, checkout| {
        let mut chat = new_conversation(id, "claude", None, 11);
        chat.checkout_id = Some(checkout);
        store.create_conversation(chat)
    };
    let beside = in_checkout("c2", 2).expect("in the worktree");
    assert_eq!(beside.folder, "/repo-worktrees/2");
    assert_eq!(beside.project_root, folder);
    assert!(in_checkout("c3", 3).is_err(), "that is another project's");

    // The worktree goes, its chat stays.
    assert!(store.remove_worktree(2, 20).expect("remove"));
    let listed = store.conversations_for_project("repo").expect("list");
    let ids: Vec<_> = listed.iter().map(|chat| chat.id.as_str()).collect();
    assert_eq!(ids, ["c2", "c1"]);

    let connection = store.connection.lock();
    assert!(
        connection
            .execute("DELETE FROM checkouts WHERE id = 2", [])
            .is_err(),
        "a chat still names it"
    );
    connection
        .execute("DELETE FROM projects WHERE id = 'repo'", [])
        .expect("the project with its chats");
}

#[test]
fn unreleased_migrations_have_a_readme_and_are_registered() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("migrations")
        .join("unreleased");
    let migrations = super::schema::MIGRATIONS;
    assert!(
        dir.join("README.md").is_file(),
        "migrations/unreleased/README.md explains the pre-release rules"
    );
    for entry in std::fs::read_dir(&dir).expect("read unreleased migrations") {
        let path = entry.expect("migration entry").path();
        if path.extension().and_then(std::ffi::OsStr::to_str) != Some("sql") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("");
        let version: i64 = name
            .split('_')
            .next()
            .and_then(|number| number.parse().ok())
            .unwrap_or_else(|| panic!("migration {name} must begin with its version number"));
        assert!(
            migrations
                .iter()
                .any(|migration| migration.version == version),
            "unreleased migration {name} is not listed in MIGRATIONS"
        );
    }
    assert!(
        migrations
            .windows(2)
            .all(|pair| pair[0].version < pair[1].version),
        "MIGRATIONS must be ordered by increasing version"
    );
}

#[test]
fn separate_permission_mode_round_trips_through_the_database() {
    let store = SessionStore::open_in_memory().expect("open");
    store.save_projects(&[(0, project())]).expect("project");
    let mut chat = new_conversation("c1", "grok", Some("grok-1"), 10);
    chat.agent = Some("plan".to_owned());
    chat.permission = Some("always-approve".to_owned());
    let record = store.create_conversation(chat).expect("create");
    assert_eq!(record.agent.as_deref(), Some("plan"));
    assert_eq!(record.permission.as_deref(), Some("always-approve"));

    assert!(
        store
            .set_conversation_permission("c1", Some("auto"), 20)
            .expect("store")
    );
    let record = store.conversation("c1").expect("read").expect("present");
    assert_eq!(record.permission.as_deref(), Some("auto"));
    let participation = store
        .participations("c1")
        .expect("participations")
        .into_iter()
        .next()
        .expect("one");
    assert_eq!(participation.permission.as_deref(), Some("auto"));

    // Retargeting an unsent chat clears the old provider's modes.
    assert!(
        store
            .retarget_conversation("c1", "claude", None, None, 30)
            .expect("retarget")
    );
    let record = store.conversation("c1").expect("read").expect("present");
    assert_eq!(record.agent, None);
    assert_eq!(record.permission, None);
}

#[test]
fn delegated_child_is_marked_hidden_and_cascades_with_its_parent() {
    let store = store();
    store
        .create_conversation(new_conversation("parent", "opencode", None, 10))
        .expect("parent");
    store
        .create_conversation(new_conversation("child", "claude", None, 11))
        .expect("child");
    let wanted = NewDelegation {
        id: "dg-1".to_owned(),
        parent_chat_id: "parent".to_owned(),
        child_chat_id: "child".to_owned(),
        handle: "d1".to_owned(),
        position: 1,
        parent_turn_id: None,
        title: "Review auth".to_owned(),
        state: DelegationState::Running,
        provider: "claude".to_owned(),
        model: Some(model("anthropic", "sonnet")),
        effort: Some("high".to_owned()),
        access: Some("edits".to_owned()),
        worktree: false,
        task: "Review the auth flow".to_owned(),
        created_at: 12,
    };
    let made = store.create_delegation(&wanted).expect("delegation");
    assert_eq!(made.handle, "d1");
    assert_eq!(made.state, DelegationState::Running);
    assert_eq!(made.started_at, Some(12));

    assert!(!store.conversation("parent").unwrap().unwrap().delegated);
    assert!(store.conversation("child").unwrap().unwrap().delegated);
    let all = store
        .delegations_for_project("repo")
        .expect("project delegations");
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].child_chat_id, "child");

    assert!(
        store
            .set_delegation_state("dg-1", DelegationState::Completed, None, 20)
            .expect("finish")
    );
    let made = store.delegation("dg-1").unwrap().unwrap();
    assert_eq!(made.state, DelegationState::Completed);
    assert_eq!(made.ended_at, Some(20));

    assert!(store.reopen_delegation("dg-1", 21).expect("reopen"));
    let made = store.delegation("dg-1").unwrap().unwrap();
    assert_eq!(made.state, DelegationState::Running);
    assert_eq!(made.ended_at, None);
    assert_eq!(made.started_at, Some(12));

    // Deleting the parent removes both the delegation and the hidden child.
    assert!(store.purge_conversation("parent").expect("delete parent"));
    assert!(store.conversation("parent").unwrap().is_none());
    assert!(store.conversation("child").unwrap().is_none());
    assert!(store.delegation("dg-1").unwrap().is_none());
}
