//! The Directory diff of a session (ADR 0030, spec #298): the changes of the
//! whole git working tree its `cwd` is in, as they are now. Read from git
//! on each request under one 5 s budget, never stored; a diff that cannot
//! be produced is a reason, never an error.

use std::path::Path;

use anyhow::{Result, bail};
use vibetrace_core::diff::{self, DirectoryDiff, DirectoryDiffBase, DirectoryDiffBaseUsed};

use crate::git::{Git, ReadBudget};

/// The Directory diff of the working tree `cwd` is in, against `base`
/// (`Branch`: the merge-base of `HEAD` and the Default branch; `Head`: the
/// Uncommitted files only). A `Branch` that is not available (no Default
/// branch, no merge-base, an unborn `HEAD`) is read against `HEAD`, with
/// the reason in `branch_unavailable`. Runs `git`: call it off the async
/// runtime. The reasons there is no diff, in the order they are checked:
/// the directory is gone, `git` is not on the `PATH`, the directory is not
/// in a git working tree (outside git, or a bare repository), or a git
/// command failed or ran out of its budget (git's message).
pub fn read(git: &Git, cwd: &Path, base: DirectoryDiffBase) -> DirectoryDiff {
    read_against(git, cwd, base).unwrap_or_else(|reason| {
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
        untracked: Vec::new(),
        files: Vec::new(),
        additions: 0,
        deletions: 0,
    }
}

/// The Branch base of a working tree: found, or why it is not offered.
enum BranchBase {
    /// The Default branch's ref (`origin/main`) and the merge-base commit.
    Found { reference: String, commit: String },
    /// Why Branch is not offered.
    Unavailable(String),
}

/// The Branch base, or why there is none. The Default branch is read as of
/// the last fetch: nothing is fetched. An error is a git command that failed.
fn branch_base(
    git: &Git,
    root: &Path,
    head: Option<&str>,
    budget: &ReadBudget,
) -> Result<BranchBase> {
    if head.is_none() {
        return Ok(BranchBase::Unavailable(
            "HEAD has no commit yet".to_string(),
        ));
    }
    let Some(full) = git.default_branch_ref(root, budget)? else {
        return Ok(BranchBase::Unavailable(
            "the repository has no Default branch".to_string(),
        ));
    };
    let reference = full.strip_prefix("refs/remotes/").unwrap_or(&full);
    Ok(match git.read_merge_base(root, &full, budget)? {
        Some(commit) => BranchBase::Found {
            reference: reference.to_string(),
            commit,
        },
        None => BranchBase::Unavailable(format!("HEAD shares no commit with {reference}")),
    })
}

fn read_against(git: &Git, cwd: &Path, requested: DirectoryDiffBase) -> Result<DirectoryDiff> {
    if !cwd.is_dir() {
        bail!("directory {} does not exist", cwd.display());
    }
    if !git.is_available() {
        bail!("git was not found on the PATH");
    }
    // One budget for every git command of the read.
    let budget = git.read_budget();
    if !git.read_is_work_tree(cwd, &budget)? {
        bail!("not a git working tree");
    }
    let root = git.read_toplevel(cwd, &budget)?;
    let root_path = Path::new(&root);
    let head = git.read_head_commit(root_path, &budget)?;
    let branch = branch_base(git, root_path, head.as_deref(), &budget)?;
    let (used, available_bases, branch_unavailable) = match (branch, requested) {
        (BranchBase::Found { reference, commit }, DirectoryDiffBase::Branch) => (
            DirectoryDiffBaseUsed {
                kind: DirectoryDiffBase::Branch,
                reference,
                commit: Some(commit),
            },
            vec![DirectoryDiffBase::Branch, DirectoryDiffBase::Head],
            None,
        ),
        (BranchBase::Found { .. }, DirectoryDiffBase::Head) => (
            head_base(&head),
            vec![DirectoryDiffBase::Branch, DirectoryDiffBase::Head],
            None,
        ),
        (BranchBase::Unavailable(reason), _) => (
            head_base(&head),
            vec![DirectoryDiffBase::Head],
            Some(reason),
        ),
    };
    let base_tree = match &used.commit {
        Some(commit) => commit.clone(),
        None => git.read_empty_tree(root_path, &budget)?,
    };
    let tree = git.read_snapshot_tree(root_path, head.is_some(), &budget)?;
    let text = git.read_diff(root_path, &base_tree, &tree, &budget)?;
    let files = diff::parse(&text);
    let untracked = git.read_untracked(root_path, &budget)?;
    Ok(DirectoryDiff {
        directory: root,
        base: Some(used),
        available_bases,
        branch_unavailable,
        reason: None,
        untracked,
        additions: files.iter().map(|file| file.additions).sum(),
        deletions: files.iter().map(|file| file.deletions).sum(),
        files,
    })
}

/// The Uncommitted base: `HEAD`, or the empty tree when it is unborn.
fn head_base(head: &Option<String>) -> DirectoryDiffBaseUsed {
    DirectoryDiffBaseUsed {
        kind: DirectoryDiffBase::Head,
        reference: "HEAD".to_string(),
        commit: head.clone(),
    }
}
