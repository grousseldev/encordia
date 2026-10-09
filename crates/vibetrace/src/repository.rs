//! The Repository status of a Project's directories (milestone 6f, spec
//! #191, ADR 0015): read from git each time it is asked for, never stored,
//! never written to the repository. A directory git cannot be read in is
//! `unavailable` with its reason; reading never fails.

use std::path::Path;

use serde::Serialize;
use vibetrace_core::repository::{
    DefaultBranch, GitOperation, Head, LastCommit, UncommittedFile, Upstream, parse_status,
};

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
    /// How far the branch is from its upstream, as of the last fetch: null
    /// when `unavailable`, for a detached `HEAD` and for a branch that
    /// tracks nothing.
    pub upstream: Option<Upstream>,
    /// How far `HEAD` is from the Default branch, as of the last fetch: null
    /// when `unavailable`, for an unborn `HEAD` and when the repository
    /// knows no Default branch.
    pub default_branch: Option<DefaultBranch>,
    /// In git's order; `[]` when `unavailable`.
    pub files: Vec<UncommittedFile>,
    /// The git operation in progress; null when none, and when `unavailable`.
    pub operation: Option<GitOperation>,
    /// Null for an unborn `HEAD`, and when `unavailable`.
    pub last_commit: Option<LastCommit>,
}

impl RepositoryStatus {
    fn unavailable(name: String, path: &Path, reason: String) -> RepositoryStatus {
        RepositoryStatus {
            name,
            path: path.to_string_lossy().into_owned(),
            state: RepositoryState::Unavailable,
            reason: Some(reason),
            head: None,
            upstream: None,
            default_branch: None,
            files: Vec::new(),
            operation: None,
            last_commit: None,
        }
    }
}

/// The Repository status of a Project's `root`, named after the last
/// component of its path. Runs `git`: call it off the async runtime. The
/// reasons it is unavailable, in the order they are checked: the directory
/// is gone, it holds no git repository (no git command is run, so a plain
/// directory nested in a repository never shows the outer one), `git` is
/// not on the `PATH`, it is a bare repository, or a git command failed
/// (git's message).
pub fn read_root(git: &Git, root: &Path) -> RepositoryStatus {
    let name = root
        .file_name()
        .map_or_else(|| root.to_string_lossy(), |name| name.to_string_lossy())
        .into_owned();
    read(git, name, root, true)
}

/// The Repository status of a worktree of a Project, called `name`. Like
/// [`read_root`], except that it does not look for a repository first: a
/// worktree's `.git` file was found when it was listed.
pub fn read_worktree(git: &Git, name: &str, dir: &Path) -> RepositoryStatus {
    read(git, name.to_string(), dir, false)
}

fn read(git: &Git, name: String, dir: &Path, check_repository: bool) -> RepositoryStatus {
    match read_directory(git, dir, check_repository) {
        Ok(directory) => RepositoryStatus {
            name,
            path: dir.to_string_lossy().into_owned(),
            state: RepositoryState::Available,
            reason: None,
            head: Some(directory.head),
            upstream: directory.upstream,
            default_branch: directory.default_branch,
            files: directory.files,
            operation: directory.operation,
            last_commit: directory.last_commit,
        },
        Err(reason) => RepositoryStatus::unavailable(name, dir, reason),
    }
}

/// What git says about an available directory.
struct Directory {
    head: Head,
    upstream: Option<Upstream>,
    default_branch: Option<DefaultBranch>,
    files: Vec<UncommittedFile>,
    operation: Option<GitOperation>,
    last_commit: Option<LastCommit>,
}

fn read_directory(git: &Git, dir: &Path, check_repository: bool) -> Result<Directory, String> {
    if !dir.exists() {
        return Err(format!("directory {} does not exist", dir.display()));
    }
    if check_repository && !project::has_repository(dir) {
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
    let operation = git
        .read_operation(dir, &budget)
        .map_err(|err| format!("{err:#}"))?;
    let last_commit = if report.head.sha.is_some() {
        Some(
            git.read_last_commit(dir, &budget)
                .map_err(|err| format!("{err:#}"))?,
        )
    } else {
        None
    };
    // An unborn `HEAD` has no commit to compare with the Default branch.
    let default_branch = if report.head.sha.is_some() {
        git.read_default_branch(dir, &budget)
            .map_err(|err| format!("{err:#}"))?
    } else {
        None
    };
    Ok(Directory {
        head: report.head,
        upstream: report.upstream,
        default_branch,
        files: report.files,
        operation,
        last_commit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worktree_that_is_gone_is_unavailable_with_its_name_and_path() {
        let temp = tempfile::tempdir().unwrap();
        let gone = temp.path().join("app-gone");

        let status = read_worktree(&Git::new(std::env::var_os("PATH")), "gone", &gone);

        assert_eq!(status.name, "gone");
        assert_eq!(status.path, gone.to_string_lossy());
        assert_eq!(status.state, RepositoryState::Unavailable);
        assert_eq!(
            status.reason,
            Some(format!("directory {} does not exist", gone.display()))
        );
        assert!(status.head.is_none() && status.files.is_empty());
    }
}
