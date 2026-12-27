//! openAE-owned conversation state.
//!
//! This crate is deliberately independent of GPUI and of any provider
//! harness. It owns the canonical conversation identity, the SQLite schema
//! that persists conversations, provider participations, canonical messages,
//! executions, handoffs and discovered provider sessions, and the
//! provider-independent compaction used when a conversation moves between
//! providers.
//!
//! Provider-native sessions never transfer. A conversation keeps one openAE
//! identity and one canonical history; each provider it has run on is a
//! participation with its own native session id. Switching providers prepares
//! a handoff summary now and delivers it with the user's next
//! message, so merely selecting a provider never starts a turn.

pub mod compact;
pub mod model;
pub mod overview;
pub mod reading;
pub mod store;

pub use compact::{
    CompactionInput, build_cut_off_package, build_handoff_package, compact_conversation,
    fits_whole, handoff_budget, has_written_summary, is_handoff_package, summary_request,
    unseen_by,
};
pub use model::{
    ActivityRecord, CanonicalMessage, ChatTitles, ConversationRecord, DelegationRecord,
    DelegationState, DiscoveredSessionInput, DiscoveredSessionRecord, DraftRecord, ExecutionRecord,
    ExecutionState, HandoffFinalize, HandoffRecord, HandoffState, MessageKind, ModelSpec,
    NewConversation, NewDelegation, NewHandoff, NewMessage, OrderedMessage, ProviderParticipation,
    SessionUsage, Tokens,
};
pub use overview::{Overview, overview, short_title};
pub use reading::{Passage, TOOL as READ_TOOL, read_passage};
pub use store::{
    Backup, CLOSED_DURING_SWITCH, CLOSED_DURING_TURN, OpenStep, SavedProjects, SessionError,
    SessionStore, Worktree, WorktreeSetup, backups, new_conversation_id, restore_backup,
};
