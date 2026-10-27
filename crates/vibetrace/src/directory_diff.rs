//! The Directory diff of a session (ADR 0030, spec #298): the changes of the
//! whole git working tree its `cwd` is in, as they are now. Read from git
//! on each request under one 5 s budget, never stored; a diff that cannot
//! be produced is a reason, never an error.

use std::path::Path;

use anyhow::{Result, bail};
use vibetrace_core::diff::{self, DirectoryDiff, DirectoryDiffBase, DirectoryDiffBaseUsed};

use crate::git::Git;

/// Why the Branch base is not offered.
const BRANCH_NOT_AVAILABLE: &str = "the Branch base is not available yet";

/// The Directory diff of the working tree `cwd` is in, against `HEAD` (the
/// Uncommitted base). Runs `git`: call it off the async runtime. The
/// reasons there is no diff, in the order they are checked: the directory
/// is gone, `git` is not on the `PATH`, the directory is not in a git
/// working tree (outside git, or a bare repository), or a git command
/// failed or ran out of its budget (git's message).
pub fn read(git: &Git, cwd: &Path) -> DirectoryDiff {
    read_uncommitted(git, cwd).unwrap_or_else(|reason| {
        unavailable(cwd.to_string_lossy().into_owned(), format!("{reason:#}"))
    })
}

/// A Directory diff of `directory` that could not be produced, for this
/// reason.
pub fn unavailable(directory: String, reason: impl Into<String>) -> DirectoryDiff {
    DirectoryDiff {
        directory,
        base: None,
        available_bases: Vec::new(),
        branch_unavailable: None,
        reason: Some(reason.into()),
        files: Vec::new(),
        additions: 0,
        deletions: 0,
    }
}

fn read_uncommitted(git: &Git, cwd: &Path) -> Result<DirectoryDiff> {
    if !cwd.is_dir() {
        bail!("directory {} does not exist", cwd.display());
    }
    if !git.is_available() {
        bail!("git was not found on the PATH");
    }
    // One budget for every git command of the read.
    let budget = git.read_budget();
    if !git.read_in_work_tree(cwd, &budget)? {
        bail!("not a git working tree");
    }
    let root = git.read_toplevel(cwd, &budget)?;
    let root_path = Path::new(&root);
    let head = git.read_head_commit(root_path, &budget)?;
    let base_tree = match &head {
        Some(commit) => commit.clone(),
        None => git.read_empty_tree(root_path, &budget)?,
    };
    let tree = git.read_snapshot_tree(root_path, &budget)?;
    let text = git.read_diff(root_path, &base_tree, &tree, &budget)?;
    let files = diff::parse(&text);
    Ok(DirectoryDiff {
        directory: root,
        base: Some(DirectoryDiffBaseUsed {
            kind: DirectoryDiffBase::Head,
            reference: "HEAD".to_string(),
            commit: head,
        }),
        available_bases: vec![DirectoryDiffBase::Head],
        branch_unavailable: Some(BRANCH_NOT_AVAILABLE.to_string()),
        reason: None,
        additions: files.iter().map(|file| file.additions).sum(),
        deletions: files.iter().map(|file| file.deletions).sum(),
        files,
    })
}
