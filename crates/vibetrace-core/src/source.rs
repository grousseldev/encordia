//! The contract every source (Claude Code, oh-my-pi, ...) implements.

use std::fs;
use std::path::{Path, PathBuf};

use crate::model::{ParseIssue, Session};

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

/// One file of a session (the main transcript, a subagent transcript, or a
/// Claude Code `agent-<id>.meta.json`), held in memory. Raw bytes rather
/// than a `String`: a file with invalid UTF-8 is still a session file, and
/// parsing tolerates a bad line instead of failing outright.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFile {
    /// Relative to the main file's directory, `/`-separated; the main
    /// file's own relative path is just its file name.
    pub relative_path: String,
    pub content: Vec<u8>,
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

    /// Absolute paths of every session file of the session whose main file
    /// is `main`: the main file first, then the subagent transcripts and
    /// (Claude Code) the `agent-<id>.meta.json` files that exist, in the
    /// adapter's own canonical order. Only lists directories; reads no
    /// file content.
    fn session_files(&self, main: &Path) -> Result<Vec<PathBuf>, SourceError>;

    /// Builds the `Session` purely from file contents already held in
    /// memory (`files[0]` is the main file); the result does not depend on
    /// the order of the other files. No I/O.
    fn parse_session(&self, files: &[SessionFile]) -> Result<Session, SourceError>;

    /// Reads one session file (and its subagents) into the common model:
    /// the shared default built from `session_files` and `parse_session`,
    /// so no adapter needs its own file-reading code.
    ///
    /// The main file failing to read is an `Io` error, as today. Any other
    /// session file failing to read (e.g. a permission error) is left out
    /// of the files given to `parse_session` and recorded as a
    /// `ParseIssue` instead (file name, line 0, the I/O error): for a
    /// `.meta.json` this is exactly today's behavior (empty metadata plus
    /// an issue).
    fn load_session(&self, path: &Path) -> Result<Session, SourceError> {
        let mut listed = self.session_files(path)?.into_iter();
        let main_path = listed
            .next()
            .ok_or_else(|| SourceError::NotASession(path.to_path_buf()))?;
        let base = main_path.parent().unwrap_or_else(|| Path::new(""));

        let main_content = fs::read(&main_path).map_err(|source| SourceError::Io {
            path: main_path.clone(),
            source,
        })?;
        let mut files = vec![SessionFile {
            relative_path: relative_path_str(&main_path, base),
            content: main_content,
        }];

        let mut extra_issues = Vec::new();
        for file_path in listed {
            match fs::read(&file_path) {
                Ok(content) => files.push(SessionFile {
                    relative_path: relative_path_str(&file_path, base),
                    content,
                }),
                Err(err) => extra_issues.push(ParseIssue {
                    file: file_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    line: 0,
                    message: err.to_string(),
                }),
            }
        }

        // `parse_session` knows nothing of the path it was given, only the
        // relative path of its main file: translate its `NotASession` back
        // to the full path `load_session` was called with, so callers
        // (e.g. `inspect`'s "try --source ...") see the path they passed.
        let mut session = match self.parse_session(&files) {
            Ok(session) => session,
            Err(SourceError::NotASession(_)) => {
                return Err(SourceError::NotASession(path.to_path_buf()));
            }
            Err(err) => return Err(err),
        };
        session.issues.extend(extra_issues);
        Ok(session)
    }
}

/// `path`'s components past `base`, `/`-separated so the result never
/// depends on the platform: the `SessionFile::relative_path` convention,
/// with `base` the main file's directory. Falls back to `path` unchanged
/// when it is not under `base` (should not happen for the adapters' own
/// layouts).
pub fn relative_path_str(path: &Path, base: &Path) -> String {
    let relative = path.strip_prefix(base).unwrap_or(path);
    relative
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_path_of_the_main_file_is_just_its_name() {
        let main = Path::new("/root/project/session.jsonl");
        let base = main.parent().unwrap();
        assert_eq!(relative_path_str(main, base), "session.jsonl");
    }

    #[test]
    fn relative_path_of_a_nested_file_is_slash_separated() {
        let base = Path::new("/root/project");
        let nested = Path::new("/root/project/session/subagents/agent-x.jsonl");
        assert_eq!(
            relative_path_str(nested, base),
            "session/subagents/agent-x.jsonl"
        );
    }
}
