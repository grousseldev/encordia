//! The contract every source (Claude Code, oh-my-pi, ...) implements.

use std::path::{Path, PathBuf};

use crate::model::Session;

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{0} is not a session file")]
    NotASession(PathBuf),
}

/// A source of sessions. Kept deliberately small: one trait, no generics.
pub trait SourceAdapter {
    /// Short name, used in the CLI and the UI (e.g. "claude-code").
    fn name(&self) -> &'static str;

    /// Where this tool stores its sessions by default, relative to the home
    /// directory (e.g. `.claude/projects`).
    fn default_root(&self, home: &Path) -> PathBuf;

    /// Every session file found under `root`.
    fn discover(&self, root: &Path) -> Result<Vec<PathBuf>, SourceError>;

    /// Reads one session file (and its subagents) into the common model.
    fn load_session(&self, path: &Path) -> Result<Session, SourceError>;
}
