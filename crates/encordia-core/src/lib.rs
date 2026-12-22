//! Core of encordia: turns the session files written by AI coding agents
//! (Claude Code, oh-my-pi, OpenCode, Copilot CLI) into one common data model.
//!
//! - [`model`]: the normalized model (session → agents → tool calls).
//! - [`source`]: the [`source::SourceAdapter`] trait every source implements.
//! - [`claude_code`]: the Claude Code adapter.
//! - [`copilot`]: the Copilot CLI adapter.
//! - [`omp`]: the oh-my-pi adapter.
//! - [`opencode`]: the OpenCode adapter (a database, read only).
//! - [`pricing`]: API-equivalent cost from a price table.
//! - [`workflow`]: template parsing and validation.
//! - [`includes`]: `.encordia/includes.yaml`, read and validated.
//! - [`arming`]: the fingerprint and the state of a Trigger's Arming.
//! - [`trigger`]: trigger parsing and validation, and the Next due time.
//! - [`cron`]: the cron rule of a trigger and its next due time.
//! - [`diff`]: the Step diff's shapes and the parsing of git's diff text.
//! - [`execution`]: the rules of a Workflow's execution (startable steps,
//!   Workflow status, step prompt).
//! - [`repository`]: the Repository status's shapes and the parsing of git's
//!   status output.
//! - [`stats`]: pure statistics over parsed sessions (Active time).
//! - [`subscription`]: the Subscription's shapes and the reading of the
//!   state a Source caches of it.

pub mod arming;
pub mod claude_code;
pub mod copilot;
pub mod cron;
pub mod diff;
pub mod execution;
pub mod firing;
mod fs_util;
pub mod includes;
mod jsonl;
pub mod model;
pub mod omp;
pub mod opencode;
pub mod pricing;
pub mod project_context;
pub mod repository;
pub mod source;
pub mod stats;
pub mod subscription;
mod tool_result;
pub mod trigger;
pub mod workflow;

pub use model::{Agent, Session, SourceKind, TimelineEntry, ToolCall, ToolResult, Usage};
pub use source::SourceAdapter;
