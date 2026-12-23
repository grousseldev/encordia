//! The Workflow worktree (milestone 6j, ADR 0032): a git worktree encordia
//! creates, on request, for one Workflow to run in. It is detached at a
//! Start point's commit, in `<workflow worktree root>/<project id>/<slug>`,
//! and no branch is made: the template creates the dev branch. Nothing here
//! merges or removes one but [`discard`], the undo of a launch that fails
//! right after [`create`]: once the Workflow is recorded, the user owns it.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use encordia_core::repository::StartPoint;

use crate::git::Git;
use crate::repository;
use crate::worktree::{self, Refusal as SharedRefusal};

/// Why a Workflow worktree was not created.
#[derive(Debug)]
pub enum Refusal {
    /// The start point asked for is not one of the project's Start points:
    /// `400`.
    UnknownStart(String),
    /// The Start ref is a branch of a remote and the fetch failed: `409`.
    FetchFailed(String),
    /// The Start ref resolves to no commit: `409`.
    UnknownRef(String),
    /// What every worktree of encordia's can be refused for: `422` for the
    /// project or the machine, `409` for a start point that is not clean or
    /// a directory that is taken, `500` for a git failure.
    Shared(SharedRefusal),
}

/// A Workflow worktree [`create`] made: its directory and the Start point
/// it was made at, as read when it was created.
#[derive(Debug)]
pub struct WorkflowWorktree {
    pub dir: PathBuf,
    pub start: StartPoint,
}

/// The name of a Workflow worktree's directory: the UTC time to the second,
/// a `-` and 4 random lowercase hexadecimal digits. It cannot be the
/// Workflow's id, which only exists once the Workflow is recorded.
pub fn slug(now: DateTime<Utc>) -> anyhow::Result<String> {
    let mut bytes = [0u8; 2];
    getrandom::getrandom(&mut bytes)
        .map_err(|err| anyhow::anyhow!("cannot read random bytes: {err}"))?;
    Ok(format!(
        "{}-{:02x}{:02x}",
        worktree::timestamp_slug(now),
        bytes[0],
        bytes[1]
    ))
}

/// The project's root and the Start point `from`, when a Workflow worktree
/// can be made at it: the first three checks of [`create`], in its order
/// and with its refusals, and nothing written. Arming a Trigger in a new
/// Workflow worktree (ADR 0042) asks the same question. Runs `git`: call it
/// off the async runtime.
pub fn check_start<'a>(
    git: &Git,
    root: Option<&'a Path>,
    from: &str,
) -> Result<(&'a Path, StartPoint), Refusal> {
    let root =
        worktree::require_work_tree(git, root, "a Workflow worktree").map_err(Refusal::Shared)?;
    let start = repository::read_start_points(git, root)
        .map_err(|err| Refusal::Shared(SharedRefusal::Failed(err)))?
        .into_iter()
        .find(|point| point.reference == from)
        .ok_or_else(|| {
            Refusal::UnknownStart(format!("{from:?} is not a start point of this project"))
        })?;
    if !start.clean {
        let reason = start.reason.as_deref().unwrap_or("not clean");
        return Err(Refusal::Shared(SharedRefusal::Conflict(format!(
            "the start point {from} is not clean: {reason}"
        ))));
    }
    Ok((root, start))
}

/// Creates the Workflow worktree `slug` of the project `project_id` rooted
/// at `root`, detached at the commit of the Start point `from`. In this
/// order, a refusal is: one of [`worktree::require_work_tree`]'s,
/// the Start points are read again (the route's own listing) and `from` is
/// none of them, it is one that is not clean (with its reason), then the
/// directory is taken (any entry, a symlink included). Every refusal
/// happens before anything is written. The commit checked out is the one
/// just read. Runs `git`: call it off the async runtime.
pub fn create(
    git: &Git,
    root: Option<&Path>,
    workflow_worktree_root: &Path,
    project_id: i64,
    from: &str,
    slug: &str,
) -> Result<WorkflowWorktree, Refusal> {
    let (root, start) = check_start(git, root, from)?;

    let dir =
        worktree::free_dir(workflow_worktree_root, project_id, slug).map_err(Refusal::Shared)?;
    worktree::add(&dir, || {
        git.add_worktree_detached(root, &dir, &start.commit)
    })
    .map_err(Refusal::Shared)?;
    Ok(WorkflowWorktree { dir, start })
}

/// The remote and the branch a Start ref names, when it is
/// `<remote>/<branch>` of one of `remotes` (the longest remote name wins).
fn remote_branch<'a>(reference: &'a str, remotes: &[String]) -> Option<(&'a str, &'a str)> {
    remotes
        .iter()
        .filter_map(|remote| {
            let branch = reference.strip_prefix(remote.as_str())?.strip_prefix('/')?;
            (!branch.is_empty()).then_some((&reference[..remote.len()], branch))
        })
        .max_by_key(|(remote, _)| remote.len())
}

/// Creates the Workflow worktree `slug` of the project `project_id` rooted
/// at `root`, detached at the commit the Start ref `reference` resolves to
/// (ADR 0061). In this order, a refusal is: one of
/// [`worktree::require_work_tree`]'s, a ref that is empty or starts with `-`,
/// or a `<remote>/<branch>` whose branch starts with `-`
/// ([`Refusal::UnknownStart`]), a fetch that failed
/// ([`Refusal::FetchFailed`]), a ref that resolves to no commit
/// ([`Refusal::UnknownRef`]), a directory that is taken. The fetch only
/// happens for `<remote>/<branch>` of a configured remote, and fetches that
/// branch. Nothing is written before the last refusal passed but what the
/// fetch brings. The Start point is the ref and the commit it resolved to.
/// Runs `git`: call it off the async runtime.
pub fn create_at_ref(
    git: &Git,
    root: Option<&Path>,
    workflow_worktree_root: &Path,
    project_id: i64,
    reference: &str,
    slug: &str,
) -> Result<WorkflowWorktree, Refusal> {
    let root =
        worktree::require_work_tree(git, root, "a Workflow worktree").map_err(Refusal::Shared)?;
    if reference.is_empty() || reference.starts_with('-') {
        return Err(Refusal::UnknownStart(format!(
            "the start ref {reference:?} must not be empty or start with \"-\""
        )));
    }
    let failed = |err| Refusal::Shared(SharedRefusal::Failed(err));
    let remotes = git.remotes(root).map_err(failed)?;
    if let Some((remote, branch)) = remote_branch(reference, &remotes) {
        if branch.starts_with('-') {
            return Err(Refusal::UnknownStart(format!(
                "the start ref {reference:?} must not have a branch that starts with \"-\""
            )));
        }
        git.fetch_branch(root, remote, branch).map_err(|reason| {
            Refusal::FetchFailed(format!("fetch {remote} {branch} failed: {reason}"))
        })?;
    }
    let commit = git
        .rev_parse_commit(root, reference)
        .map_err(failed)?
        .ok_or_else(|| Refusal::UnknownRef(format!("unknown ref {reference}")))?;

    let dir =
        worktree::free_dir(workflow_worktree_root, project_id, slug).map_err(Refusal::Shared)?;
    worktree::add(&dir, || git.add_worktree_detached(root, &dir, &commit))
        .map_err(Refusal::Shared)?;
    let start = StartPoint {
        reference: reference.to_string(),
        commit,
        clean: true,
        reason: None,
    };
    Ok(WorkflowWorktree { dir, start })
}

/// Removes the Workflow worktree `worktree`, as [`create`] returned it:
/// only for a launch that failed after [`create`] and before its Workflow
/// was recorded, so that it leaves nothing behind. Nothing else removes a
/// Workflow worktree. There is no branch to delete. A removal that fails is
/// logged, never returned: the launch's own error is the answer. Runs `git`:
/// call it off the async runtime.
pub fn discard(git: &Git, root: &Path, worktree: &WorkflowWorktree) {
    if let Err(err) = git.remove_worktree_force(root, &worktree.dir) {
        tracing::warn!(
            "cannot remove the Workflow worktree {}: {err:#}",
            worktree.dir.display()
        );
    }
    worktree::remove_empty_project_dir(&worktree.dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// A repository whose `main` is pushed to a bare `origin`.
    fn repository_with_origin(temp: &Path) -> PathBuf {
        let origin = temp.join("origin.git");
        git(
            temp,
            &["init", "--bare", "--quiet", origin.to_str().unwrap()],
        );
        let repo = temp.join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "--quiet", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        git(
            &repo,
            &["commit", "--quiet", "--allow-empty", "-m", "initial"],
        );
        git(
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(&repo, &["push", "--quiet", "-u", "origin", "main"]);
        repo
    }

    #[test]
    fn a_directory_that_exists_even_as_a_dangling_symlink_is_a_conflict_that_writes_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let temp = std::fs::canonicalize(temp.path()).unwrap();
        let repo = repository_with_origin(&temp);
        let root = temp.join("workflow-worktrees");
        let project_dir = root.join("7");
        std::fs::create_dir_all(&project_dir).unwrap();
        let taken = project_dir.join("20260101-120000-ab12");
        std::os::unix::fs::symlink(temp.join("nowhere"), &taken).unwrap();

        let refusal = create(
            &Git::new(std::env::var_os("PATH")),
            Some(&repo),
            &root,
            7,
            "origin/main",
            "20260101-120000-ab12",
        )
        .unwrap_err();

        let Refusal::Shared(SharedRefusal::Conflict(message)) = refusal else {
            panic!("not a conflict: {refusal:?}");
        };
        assert!(message.contains(&taken.display().to_string()), "{message}");
        assert_eq!(
            git(&repo, &["worktree", "list", "--porcelain"])
                .matches("worktree ")
                .count(),
            1
        );
        assert!(taken.symlink_metadata().is_ok(), "the entry is untouched");
    }

    #[test]
    fn the_slug_is_the_utc_time_and_four_lowercase_hex_digits() {
        let now = "2026-10-30T09:08:07Z".parse().unwrap();

        let slug = slug(now).unwrap();

        let (time, suffix) = slug.split_at("20261030-090807-".len());
        assert_eq!(time, "20261030-090807-");
        assert!(
            suffix.len() == 4
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{slug}"
        );
    }
}
