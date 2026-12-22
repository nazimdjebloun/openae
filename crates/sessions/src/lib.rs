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
//! a versioned handoff summary now and delivers it with the user's next
//! message, so merely selecting a provider never starts a turn.

pub mod compact;
pub mod model;
pub mod store;

pub use compact::{
    CompactionInput, build_handoff_package, compact_conversation, summary_budget_for_provider,
};
pub use model::{
    ActivityRecord, CanonicalMessage, ConversationRecord, DiscoveredSessionInput,
    DiscoveredSessionRecord, ExecutionRecord, ExecutionState, HandoffFinalize, HandoffRecord,
    HandoffState, MessageKind, ModelSpec, NewConversation, NewHandoff, NewMessage, OrderedMessage,
    ProviderParticipation, SessionFilter,
};
pub use store::{SessionError, SessionStore, new_conversation_id};
