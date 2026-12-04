//! Copilot CLI adapter.
//!
//! Layout on disk (Copilot CLI 1.x):
//!
//! ```text
//! ~/.copilot/session-state/
//!   <uuid>/
//!     events.jsonl      the only Session file, appended by the CLI
//! ```
//!
//! `session-store.db` is never opened (a search index derived from these
//! files).

mod parse;
pub mod raw;

use std::path::{Path, PathBuf};

use crate::fs_util::{read_dir, relative_file_name};
use crate::model::{Session, SourceKind};
use crate::source::{
    DiscoveredSession, SessionFile, SessionRead, SourceAdapter, SourceError, UserDirs, WatchedPath,
    discover_files, read_files,
};

use parse::{build_main_agent, build_subagent, parse_lines, subagent_starts};
use raw::{EventKind, SessionStart};

const EVENTS_FILE: &str = "events.jsonl";

#[derive(Debug, Default, Clone, Copy)]
pub struct CopilotAdapter;

impl SourceAdapter for CopilotAdapter {
    fn name(&self) -> &'static str {
        "copilot"
    }

    fn default_root(&self, dirs: &UserDirs) -> PathBuf {
        dirs.home.join(".copilot").join("session-state")
    }

    fn watched_paths(&self, root: &Path) -> Vec<WatchedPath> {
        vec![WatchedPath {
            path: root.to_path_buf(),
            recursive: true,
        }]
    }

    fn discover(&self, root: &Path) -> Result<Vec<DiscoveredSession>, SourceError> {
        // A machine without Copilot CLI has no Session store: no session.
        if !root.exists() {
            return Ok(Vec::new());
        }
        let mut mains = Vec::new();
        for dir in read_dir(root)? {
            let events = dir.join(EVENTS_FILE);
            if dir.is_dir() && events.is_file() {
                mains.push(events);
            }
        }
        mains.sort();
        Ok(mains
            .iter()
            .map(|main| discover_files(main, Ok(vec![main.clone()])))
            .collect())
    }

    fn read_session(&self, _root: &Path, reference: &str) -> Result<SessionRead, SourceError> {
        let main = Path::new(reference);
        read_files(main, vec![main.to_path_buf()])
    }

    fn parse_session(&self, files: &[SessionFile]) -> Result<Session, SourceError> {
        let Some(main) = files.first() else {
            return Err(SourceError::NotASession(PathBuf::new()));
        };
        let not_a_session = || SourceError::NotASession(PathBuf::from(main.relative_path.as_str()));
        let label = relative_file_name(&main.relative_path);
        let parsed = parse_lines(&main.content, label);
        let mut issues = parsed.issues;

        let Some(first) = parsed.events.first() else {
            return Err(not_a_session());
        };
        if first.kind != EventKind::SessionStart {
            return Err(not_a_session());
        }
        let start: SessionStart = first.data().unwrap_or_default();
        let session_id = start.session_id.unwrap_or_else(|| {
            // The directory of the file names the session; a bare path has
            // none.
            Path::new(&main.relative_path)
                .parent()
                .and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let cwd = start.context.and_then(|context| context.cwd);

        let mut agents = vec![build_main_agent(
            &session_id,
            &parsed.events,
            label,
            &mut issues,
        )];
        for (id, start) in subagent_starts(&parsed.events) {
            agents.push(build_subagent(
                &id,
                &session_id,
                &start,
                &parsed.events,
                label,
                &mut issues,
            ));
        }

        Ok(Session {
            id: session_id,
            source: SourceKind::Copilot,
            cwd,
            agents,
            issues,
        })
    }
}
