//! OpenCode adapter (OpenCode v2, ADR 0022 and 0023).
//!
//! OpenCode keeps its sessions in a SQLite database, `opencode.db`, in its
//! data directory (`$XDG_DATA_HOME/opencode`, else `~/.local/share/opencode`,
//! macOS included). The adapter opens it read only and reads two tables:
//! `session_v2` (one row per session) and `session_message` (one row per
//! message of a session, in `seq` order).
//!
//! A Session is a root `session_v2` row (no `parent_id`) and every
//! descendant by `parent_id`; a descendant is never a Session of its own. A
//! row whose parent does not exist is a root. Each descendant is a Subagent:
//! its agent hangs under the agent of its `parent_id`, and the parent's
//! `subagent` tool call that names it by `state.metadata.sessionID` gives its
//! spawning Tool call, type and description.
//!
//! Each session of the tree is one Session file, `relative_path` its
//! `ses_…` id, made of one JSON record per row (see `store::record`): the
//! `session_v2` row, then its messages in `seq` order. The file's
//! fingerprint is its number of message rows and the latest `time_updated`
//! of its rows. These files are *rewritten*: OpenCode updates a row in place
//! (an assistant message grows while it streams).

mod parse;
mod raw;
mod store;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::model::{Session, SourceKind};
use crate::source::{
    DiscoveredSession, FileFingerprint, FileKind, Fingerprint, SessionFile, SessionRead,
    SourceAdapter, SourceError, WatchedPath,
};

use raw::RawRecord;
use store::{DB_FILE, Snapshot, session_trees};

#[derive(Debug, Default, Clone, Copy)]
pub struct OpenCodeAdapter;

impl SourceAdapter for OpenCodeAdapter {
    fn name(&self) -> &'static str {
        "opencode"
    }

    fn default_root(&self, home: &Path) -> PathBuf {
        data_dir(std::env::var_os("XDG_DATA_HOME"), home)
    }

    /// The database and its write-ahead log, never the data directory:
    /// `snapshot/` holds churning git repositories and `log/` writes
    /// constantly. OpenCode's background service keeps the database open, so
    /// the file-system events are not what keeps the view live: the 2 s
    /// rescan is.
    fn watched_paths(&self, root: &Path) -> Vec<WatchedPath> {
        [DB_FILE, "opencode.db-wal"]
            .into_iter()
            .map(|name| WatchedPath {
                path: root.join(name),
                recursive: false,
            })
            .collect()
    }

    fn discover(&self, root: &Path) -> Result<Vec<DiscoveredSession>, SourceError> {
        let Some(snapshot) = Snapshot::open(root)? else {
            return Ok(Vec::new());
        };
        let rows = snapshot.session_rows()?;
        let counts = snapshot.message_counts()?;
        Ok(session_trees(&rows)
            .into_iter()
            .map(|tree| DiscoveredSession {
                reference: tree[0].id.clone(),
                files: Ok(tree
                    .iter()
                    .map(|row| {
                        let (size, latest) = counts.get(&row.id).copied().unwrap_or((0, 0));
                        FileFingerprint {
                            relative_path: row.id.clone(),
                            fingerprint: Fingerprint {
                                size,
                                version: latest.max(row.time_updated),
                            },
                        }
                    })
                    .collect()),
            })
            .collect())
    }

    fn read_session(&self, root: &Path, reference: &str) -> Result<SessionRead, SourceError> {
        let Some(snapshot) = Snapshot::open(root)? else {
            return Err(SourceError::Io {
                path: root.join(DB_FILE),
                source: std::io::Error::from(std::io::ErrorKind::NotFound),
            });
        };
        let rows = snapshot.session_rows()?;
        let trees = session_trees(&rows);
        let Some(tree) = trees.iter().find(|tree| tree[0].id == reference) else {
            return Err(snapshot.error(format!("no root session {reference}")));
        };
        let mut files = Vec::with_capacity(tree.len());
        for row in tree {
            let records = snapshot.records(&row.id)?;
            files.push(SessionFile {
                relative_path: row.id.clone(),
                content: records.content.into_bytes(),
                fingerprint: Fingerprint {
                    size: records.size,
                    version: records.version,
                },
                kind: FileKind::Rewritten,
            });
        }
        Ok(SessionRead {
            reference: reference.to_string(),
            files,
            issues: Vec::new(),
        })
    }

    fn parse_session(&self, files: &[SessionFile]) -> Result<Session, SourceError> {
        let Some(main) = files.first() else {
            return Err(SourceError::NotASession(PathBuf::new()));
        };
        let mut issues = Vec::new();
        let records = parse::parse_records(&main.content, &main.relative_path, &mut issues);
        // The root's Session file starts with its `session_v2` row.
        let Some((_, RawRecord::Session(session))) = records.first() else {
            return Err(SourceError::NotASession(PathBuf::from(
                main.relative_path.as_str(),
            )));
        };
        let root = parse::build_agent(
            &session.id,
            None,
            &records,
            &main.relative_path,
            &mut issues,
        );

        // The other files are the root's descendants, in no order a caller
        // can rely on (the Archive gives them by path): each is a Subagent
        // of the agent of its `parent_id`, and `arrange_agents` puts the
        // graph in its own order.
        let mut subagents = Vec::new();
        for file in &files[1..] {
            let records = parse::parse_records(&file.content, &file.relative_path, &mut issues);
            let Some((_, RawRecord::Session(row))) = records.first() else {
                issues.push(parse::issue(
                    &file.relative_path,
                    1,
                    "the file does not start with a session row: its session is left out"
                        .to_string(),
                ));
                continue;
            };
            let parent_id = row.parent_id.as_deref().unwrap_or(&session.id);
            let built = parse::build_agent(
                &row.id,
                Some(parent_id),
                &records,
                &file.relative_path,
                &mut issues,
            );
            subagents.push(parse::Subagent {
                agent: built.agent,
                spawns: built.spawns,
                created: row.time_created.unwrap_or_default(),
            });
        }
        let agents = parse::arrange_agents(root, subagents);

        Ok(Session {
            id: session.id.clone(),
            source: SourceKind::OpenCode,
            cwd: session.directory.clone(),
            agents,
            issues,
        })
    }
}

/// `$XDG_DATA_HOME/opencode` when that variable is set to something, else
/// `<home>/.local/share/opencode`: OpenCode's data directory, on macOS too.
fn data_dir(xdg_data_home: Option<OsString>, home: &Path) -> PathBuf {
    match xdg_data_home.filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir).join("opencode"),
        None => home.join(".local").join("share").join("opencode"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_directory_is_xdg_data_home_else_local_share_even_on_macos() {
        let home = Path::new("/Users/demo");

        assert_eq!(
            data_dir(Some("/data".into()), home),
            Path::new("/data/opencode")
        );
        assert_eq!(
            data_dir(None, home),
            Path::new("/Users/demo/.local/share/opencode")
        );
        assert_eq!(
            data_dir(Some("".into()), home),
            Path::new("/Users/demo/.local/share/opencode"),
            "an empty variable is no variable"
        );
    }

    #[test]
    fn watching_registers_the_database_and_its_wal_not_recursively() {
        let paths = OpenCodeAdapter.watched_paths(Path::new("/data/opencode"));

        assert_eq!(
            paths,
            [
                WatchedPath {
                    path: PathBuf::from("/data/opencode/opencode.db"),
                    recursive: false
                },
                WatchedPath {
                    path: PathBuf::from("/data/opencode/opencode.db-wal"),
                    recursive: false
                },
            ]
        );
    }
}
