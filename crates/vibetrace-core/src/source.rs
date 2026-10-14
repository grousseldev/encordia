//! The contract every source (Claude Code, oh-my-pi, ...) implements.
//!
//! A Source hides how it stores its sessions (ADR 0022): the Archive only
//! sees Session references, Session files with their fingerprints, and the
//! paths to watch.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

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
    /// A Session store that cannot be read: a database that cannot be
    /// opened, is busy past its timeout, or lacks the expected table.
    #[error("cannot read the session store {path}: {reason}")]
    Store { path: PathBuf, reason: String },
}

/// What tells whether a Session file changed: a size and a version, both
/// integers the Archive stores (`raw_files.size` and `mtime_ns`) and
/// compares without knowing what they mean. For a transcript the Source
/// only appends to, the size is the content's length in bytes and the
/// version its modification time in nanoseconds since the epoch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fingerprint {
    pub size: i64,
    pub version: i64,
}

/// A Session file's relative path and the fingerprint [`SourceAdapter::discover`]
/// found for it, before any content is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFingerprint {
    pub relative_path: String,
    pub fingerprint: Fingerprint,
}

/// One session found in a Session store: its Session reference (what
/// designates it there: the path of its main file, or the id the Source
/// gives it) and the fingerprints of its Session files, as cheaply as the
/// store allows, so an unchanged session is skipped without being read.
#[derive(Debug)]
pub struct DiscoveredSession {
    pub reference: String,
    /// The files' fingerprints, or why they could not be known (the session
    /// is then skipped, the others go on).
    pub files: Result<Vec<FileFingerprint>, SourceError>,
}

/// How a Session file changes in its Source, which decides how the Archive
/// follows a changed fingerprint (ADR 0022).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FileKind {
    /// A transcript the Source only appends to (Claude Code, oh-my-pi): the
    /// Archive appends the new bytes when its safety check allows it.
    #[default]
    Appended,
    /// Rows the Source updates in place (a database, as OpenCode): an earlier
    /// row can change without the content's length changing, so a changed
    /// fingerprint always means the file is rewritten whole, and an
    /// unchanged one is not touched.
    Rewritten,
}

/// One file of a session (the main transcript, a subagent transcript, a
/// Claude Code `agent-<id>.meta.json`, or one session's rows of a database
/// Session store), held in memory. Raw bytes rather than a `String`: a file
/// with invalid UTF-8 is still a session file, and parsing tolerates a bad
/// line instead of failing outright.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionFile {
    /// Unique within its session and stable across reads, `/`-separated:
    /// for a file-backed Source, relative to the main file's directory (the
    /// main file's own is just its file name); for OpenCode, the session's
    /// `ses_…` id.
    pub relative_path: String,
    pub content: Vec<u8>,
    /// As of the read that gave `content`: what the Archive stores.
    /// `parse_session` never reads it, nor `kind`: a file rebuilt from the
    /// Archive's raw layer carries the defaults.
    pub fingerprint: Fingerprint,
    pub kind: FileKind,
}

/// A path watching registers, and whether it is watched recursively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchedPath {
    pub path: PathBuf,
    pub recursive: bool,
}

/// What [`SourceAdapter::read_session`] returns: the files of one session,
/// main file first, and the issues met reading them.
#[derive(Debug)]
pub struct SessionRead {
    pub reference: String,
    pub files: Vec<SessionFile>,
    /// A session file that failed to read (e.g. a permission error) is left
    /// out of `files` and recorded here (file name, line 0, the I/O error).
    pub issues: Vec<ParseIssue>,
}

impl SessionRead {
    /// The session `adapter` builds from the files read, with the read's
    /// issues added to its own. `parse_session` knows only the relative
    /// path of the main file: its `NotASession` is translated back to the
    /// reference this read was made with, so callers (e.g. `inspect`'s
    /// "try --source ...") see what they passed.
    pub fn parse(self, adapter: &dyn SourceAdapter) -> Result<Session, SourceError> {
        let mut session = match adapter.parse_session(&self.files) {
            Ok(session) => session,
            Err(SourceError::NotASession(_)) => {
                return Err(SourceError::NotASession(PathBuf::from(self.reference)));
            }
            Err(err) => return Err(err),
        };
        session.issues.extend(self.issues);
        Ok(session)
    }
}

/// The user's directories a Source finds its default Session store from.
/// The binary reads them from the environment, so an adapter never does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserDirs {
    /// The home directory.
    pub home: PathBuf,
    /// `$XDG_DATA_HOME`, when it is set and not empty.
    pub data_home: Option<PathBuf>,
}

impl UserDirs {
    /// `home`, with no `$XDG_DATA_HOME`.
    pub fn at_home(home: &Path) -> UserDirs {
        UserDirs {
            home: home.to_path_buf(),
            data_home: None,
        }
    }
}

/// A source of sessions. Kept deliberately small: one trait, no generics.
pub trait SourceAdapter {
    /// Short name, used in the CLI and the UI (e.g. "claude-code").
    fn name(&self) -> &'static str;

    /// Where this tool keeps its sessions by default, found from the user's
    /// directories (e.g. `<home>/.claude/projects`): its Session store.
    fn default_root(&self, dirs: &UserDirs) -> PathBuf;

    /// The paths watching registers for `root`, and whether each is watched
    /// recursively. Watching skips one that does not exist.
    fn watched_paths(&self, root: &Path) -> Vec<WatchedPath>;

    /// Every session found in the Session store at `root`, with the
    /// fingerprints of its Session files. Reads no file content.
    fn discover(&self, root: &Path) -> Result<Vec<DiscoveredSession>, SourceError>;

    /// Reads the session designated by `reference` (found by `discover`
    /// under `root`): its Session files with their contents, the main file
    /// first, each with its fingerprint as of the read.
    ///
    /// The main file failing to read is an `Io` error. Any other session
    /// file failing to read is left out and recorded in the result's
    /// `issues`.
    fn read_session(&self, root: &Path, reference: &str) -> Result<SessionRead, SourceError>;

    /// Builds the `Session` purely from file contents already held in
    /// memory (`files[0]` is the main file); the result does not depend on
    /// the order of the other files. No I/O.
    fn parse_session(&self, files: &[SessionFile]) -> Result<Session, SourceError>;
}

/// A file's modification time as nanoseconds since the Unix epoch. A time
/// before the epoch (a clock oddity, or a copied file with a bogus
/// timestamp) still yields a comparable, negative value instead of
/// panicking.
fn mtime_ns(mtime: std::time::SystemTime) -> i64 {
    match mtime.duration_since(UNIX_EPOCH) {
        Ok(since_epoch) => since_epoch.as_nanos() as i64,
        Err(before_epoch) => -(before_epoch.duration().as_nanos() as i64),
    }
}

/// What `fs::metadata` gives of `path`: its length and modification time.
fn stat(path: &Path) -> Result<Fingerprint, SourceError> {
    let io_error = |source| SourceError::Io {
        path: path.to_path_buf(),
        source,
    };
    let meta = fs::metadata(path).map_err(io_error)?;
    Ok(Fingerprint {
        size: meta.len() as i64,
        version: mtime_ns(meta.modified().map_err(io_error)?),
    })
}

/// For a Source whose Session store is a directory of files: the
/// [`DiscoveredSession`] of the session whose main file is `main` and whose
/// files are `listed` (main first), by `stat`ing each. Any `stat` failure
/// leaves the whole session unknown: a half-known set of fingerprints would
/// make the Archive's change detection unreliable.
pub fn discover_files(main: &Path, listed: Result<Vec<PathBuf>, SourceError>) -> DiscoveredSession {
    let base = main.parent().unwrap_or_else(|| Path::new(""));
    let files = listed.and_then(|paths| {
        paths
            .iter()
            .map(|path| {
                Ok(FileFingerprint {
                    relative_path: relative_path_str(path, base),
                    fingerprint: stat(path)?,
                })
            })
            .collect()
    });
    DiscoveredSession {
        reference: main.to_string_lossy().into_owned(),
        files,
    }
}

/// For a Source whose Session store is a directory of files: reads the
/// session whose main file is `main` and whose files are `listed` (main
/// first). Each file is `stat`ed, then read, so a file that grows during
/// the read is stored with the older version and read again next time. The
/// size is the length of the content read. A file other than the main one
/// that cannot be `stat`ed or read is left out and recorded as a
/// `ParseIssue`.
pub fn read_files(main: &Path, listed: Vec<PathBuf>) -> Result<SessionRead, SourceError> {
    let base = main.parent().unwrap_or_else(|| Path::new(""));
    let mut files = Vec::with_capacity(listed.len());
    let mut issues = Vec::new();
    for (index, path) in listed.iter().enumerate() {
        let read = stat(path).and_then(|fingerprint| {
            let content = fs::read(path).map_err(|source| SourceError::Io {
                path: path.clone(),
                source,
            })?;
            Ok(SessionFile {
                relative_path: relative_path_str(path, base),
                fingerprint: Fingerprint {
                    size: content.len() as i64,
                    ..fingerprint
                },
                content,
                kind: FileKind::Appended,
            })
        });
        match read {
            Ok(file) => files.push(file),
            Err(err) if index == 0 => return Err(err),
            Err(err) => issues.push(ParseIssue {
                file: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                line: 0,
                message: match err {
                    SourceError::Io { source, .. } => source.to_string(),
                    other => other.to_string(),
                },
            }),
        }
    }
    Ok(SessionRead {
        reference: main.to_string_lossy().into_owned(),
        files,
        issues,
    })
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
