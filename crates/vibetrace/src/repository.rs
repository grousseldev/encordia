//! The Repository status of a Project's directories (milestone 6f, spec
//! #191, ADR 0015): read from git each time it is asked for, never stored,
//! never written to the repository. A directory git cannot be read in is
//! `unavailable` with its reason; reading never fails.

use std::path::Path;

use serde::Serialize;
use vibetrace_core::repository::{Head, UncommittedFile, parse_status};

use crate::git::Git;
use crate::project;

/// Whether a directory's Repository status could be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum RepositoryState {
    Available,
    Unavailable,
}

/// Where the repository stands in one directory of a Project: one element
/// of what `GET /api/projects/{project_id}/repository` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RepositoryStatus {
    /// The last component of the directory's path.
    pub name: String,
    pub path: String,
    pub state: RepositoryState,
    /// Why the directory cannot be read: set when `unavailable`.
    pub reason: Option<String>,
    /// Null when `unavailable`.
    pub head: Option<Head>,
    /// In git's order; `[]` when `unavailable`.
    pub files: Vec<UncommittedFile>,
}

impl RepositoryStatus {
    fn unavailable(name: String, path: &Path, reason: String) -> RepositoryStatus {
        RepositoryStatus {
            name,
            path: path.to_string_lossy().into_owned(),
            state: RepositoryState::Unavailable,
            reason: Some(reason),
            head: None,
            files: Vec::new(),
        }
    }
}

/// The Repository status of a Project's `root`. Runs `git`: call it off the
/// async runtime. The reasons it is unavailable, in the order they are
/// checked: the directory is gone, it holds no git repository (no git
/// command is run, so a plain directory nested in a repository never shows
/// the outer one), `git` is not on the `PATH`, it is a bare repository, or
/// a git command failed (git's message).
pub fn read_root(git: &Git, root: &Path) -> RepositoryStatus {
    let name = root
        .file_name()
        .map_or_else(|| root.to_string_lossy(), |name| name.to_string_lossy())
        .into_owned();
    match read_directory(git, root) {
        Ok((head, files)) => RepositoryStatus {
            name,
            path: root.to_string_lossy().into_owned(),
            state: RepositoryState::Available,
            reason: None,
            head: Some(head),
            files,
        },
        Err(reason) => RepositoryStatus::unavailable(name, root, reason),
    }
}

fn read_directory(git: &Git, dir: &Path) -> Result<(Head, Vec<UncommittedFile>), String> {
    if !dir.exists() {
        return Err(format!("directory {} does not exist", dir.display()));
    }
    if !project::has_repository(dir) {
        return Err("no git repository".to_string());
    }
    if !git.is_available() {
        return Err("git was not found on the PATH".to_string());
    }
    // One budget for every git command of the directory.
    let budget = git.read_budget();
    let is_work_tree = git
        .read_is_work_tree(dir, &budget)
        .map_err(|err| format!("{err:#}"))?;
    if !is_work_tree {
        return Err("not a git working tree".to_string());
    }
    let status = git
        .read_status(dir, &budget)
        .map_err(|err| format!("{err:#}"))?;
    let report = parse_status(&status);
    Ok((report.head, report.files))
}
