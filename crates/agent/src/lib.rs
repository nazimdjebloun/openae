//! The agent harness: one universal chat core over local agent backends.
//!
//! openAE drives coding agents (OpenCode, Claude Code, Codex, Grok Build and Antigravity) through each
//! one's official programmatic interface. This crate is the UI-independent
//! half: a universal [`AgentEvent`] stream and a
//! [`Harness`] trait (sessions, prompts, permissions, questions, model
//! and agent selection) that every provider implements. The workspace
//! binds it to GPUI; nothing here may depend on it.
//!
//! The split mirrors the `git` and `files-core` crates: the protocol logic lives
//! here so headless tests never open a window, and the chat panel is
//! written once against the universal shapes rather than per provider.

pub mod account;
pub mod activity;
pub mod antigravity;
pub mod aside;
pub mod asked;
pub mod claude;
pub mod codex;
mod edits;
pub mod events;
pub mod grok;
pub mod harness;
pub mod images;
pub mod opencode;
pub mod titles;
pub mod tools;

pub use account::ProviderAccount;
pub use activity::{
    ActivityConfidence, ActivityInfo, ActivityKind, ActivityProgress, ActivityStatus,
    ActivityToolCall,
};
pub use antigravity::AntigravityHarness;
pub use aside::GiveUp;
pub use claude::ClaudeHarness;
pub use codex::CodexHarness;
pub use events::{
    AgentError, AgentEvent, AgentKindRef, Catalog, ErrorCategory, FormValue, HeldRequest,
    ModeAccess, ModelEfforts, ModelRef, ModelWindow, PermissionDecision, PermissionRequest,
    Question, QuestionField, SessionRef, TokenCounts, TranscriptItem, TurnOutcome, Usage,
    classify_error,
};
pub use grok::GrokHarness;
pub use harness::{Capabilities, Harness, HarnessError, HarnessOptions, SessionSetup};
pub use opencode::OpenCodeHarness;
pub use tools::{Consent, ToolAnswer, ToolContent, ToolSpec, Toolbox};
