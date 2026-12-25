//! openAE's local git layer.
//!
//! Everything here works offline and knows nothing about GitHub or any other
//! forge. Reads go through gix; commands that change a repo run the `git`
//! CLI ([`cli`]), so hooks, signing and credential helpers keep working.
//!
//! Every call is a plain blocking function. The app runs them on its
//! background executor; this crate never depends on the UI.

pub mod bisect;
pub mod blame;
pub mod branch;
pub mod checkouts;
pub mod cli;
pub mod commit;
pub mod conflict;
pub mod content;
pub mod diff;
pub mod discover;
pub mod error;
pub mod file_history;
pub mod git_status;
pub mod graph;
pub mod history;
pub mod line_counts;
pub mod lines;
pub mod marks;
pub mod modules;
pub mod operation;
mod paths;
pub mod pick;
pub mod pull_checkout;
pub mod rebase;
pub mod reflog;
pub mod refs;
pub mod remotes;
pub mod repo;
pub mod snapshot;
pub mod stage;
pub mod stash;
pub mod status;
pub mod sync;
pub mod tag;
pub mod worktree;

pub use bisect::{BisectVerdict, BisectWrite, bisect_report, write_bisect};
pub use blame::{
    Blame, BlameCommit, BlameHunk, BlameTarget, HeadBlame, read_blame, read_head_blame,
};
pub use branch::{
    BranchWrite, SwitchTo, branch_name_problem, is_blocked_by_changes, is_unmerged, write_branch,
};
pub use checkouts::{
    AtStake, BranchLeft, FoundBranch, InRoot, MadeWorktree, NotRemoved, WorktreeInRoot,
    WorktreeState, branch_left, copy_files, find_branch, folder_size, folders_of_worktree,
    free_worktree_folder, is_leftover, keep_out_of_git, make_worktree, make_worktree_of, mark_made,
    project_folder_name, read_root, remove_worktree, root_of_worktree, worktree_at_stake,
    worktree_folder, worktree_home, worktree_name, worktree_state, worktrees_root,
};
pub use commit::{CommitOptions, commit};
pub use conflict::{
    Chunk, ConflictFile, ConflictHunk, parse_conflicts, resolve_by_file, restore_conflict,
};
pub use content::{FileVersion, read_file_bytes, read_file_text};
pub use diff::{head_text, unified_patch};
pub use discover::{find_repos, in_repo, repo_inside};
pub use error::GitError;
pub use file_history::{FileHistoryEntry, FileHistoryPage, read_file_history};
pub use git_status::{FileStatus, GitStatus, current_branch};
pub use graph::{Edge, GraphRow, graph};
pub use history::{
    ChangedFile, CommitDetail, CommitSummary, Decoration, DecorationKind, DiffStats, LogCursor,
    LogFilter, LogPage, LogQuery, LogStart, TreeDiff, compare, read_commit, read_log, read_message,
};
pub use line_counts::{LineCount, LineCounts, read_line_counts};
pub use lines::{LineRef, LinesAction, apply_lines};
pub use marks::{branch_label, tree_marks};
pub use modules::{LfsStatus, ModuleWrite, read_lfs, write_module};
pub use operation::{OperationStep, step_operation};
pub use pick::{PickWrite, write_pick};
pub use pull_checkout::{PullCheckout, checkout_pull};
pub use rebase::{RebaseAction, RebaseStep, read_rebase_steps, rebase_plan_problem, run_rebase};
pub use reflog::{ReflogEntry, read_reflog};
pub use refs::{
    AheadBehind, Annotation, Branch, Refs, RemoteBranch, Stash, Submodule, Tag, Upstream,
    WorktreeEntry, read_refs, read_stashes, read_submodules, read_worktrees,
};
pub use remotes::{RemoteWrite, write_remote};
pub use repo::{
    CommitId, Head, Operation, Remote, RemoteUrl, RepoId, RepoInfo, RepoKind, Signature,
    WorktreeId, open,
};
pub use snapshot::{Scope, Snapshot, read_snapshot, read_snapshot_paths};
pub use stage::{discard, stage, stage_all, unstage, unstage_all};
pub use stash::{StashWrite, write_stash};
pub use status::{BlobId, Change, Conflict, FileEntry, WorktreeStatus, read_worktree_status};
pub use sync::{Progress, PullHow, SyncProblem, SyncWrite, run_sync, sync_problem};
pub use tag::{TagWrite, write_tag};
pub use worktree::{WorktreeWrite, is_dirty_worktree, write_worktree};
