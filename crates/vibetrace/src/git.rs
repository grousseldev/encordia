//! The user's `git` CLI (ADR 0013): the `git` found on a `PATH`, run with
//! one value per argument, never through a shell, its output and stderr
//! captured. A non-zero exit is an error carrying git's stderr.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, anyhow, bail};

use crate::terminal::find_program;

/// What [`Git::merge_no_ff`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merge {
    /// The branch is merged by this merge commit (its sha).
    Merged(String),
    /// The merge stopped on these conflicting files.
    Conflict(Vec<String>),
}

/// The `git` found on `path`, looked up at each call, so installing it
/// while `serve` runs is enough.
#[derive(Debug, Clone)]
pub struct Git {
    path: Option<OsString>,
}

impl Git {
    /// A `git` searched in the directories of `path` (the value of `PATH`;
    /// `serve` gives its own, a test a restricted one).
    pub fn new(path: Option<OsString>) -> Git {
        Git { path }
    }

    /// Whether a `git` is on the `PATH`.
    pub fn is_available(&self) -> bool {
        self.program().is_some()
    }

    /// Whether `dir` is inside a git working tree. An error when `git`
    /// cannot say (not on the `PATH`, not a repository: git's stderr).
    pub fn is_work_tree(&self, dir: &Path) -> Result<bool> {
        let output = self.run(dir, &["rev-parse", "--is-inside-work-tree"])?;
        Ok(output.trim() == "true")
    }

    /// The commit `HEAD` of the working tree `dir` points at, a detached
    /// `HEAD` included.
    pub fn head(&self, dir: &Path) -> Result<String> {
        Ok(self.run(dir, &["rev-parse", "HEAD"])?.trim().to_string())
    }

    /// Creates the worktree `path` of the repository `dir` belongs to, on
    /// the new branch `branch` started from `commit`.
    pub fn add_worktree(&self, dir: &Path, branch: &str, path: &Path, commit: &str) -> Result<()> {
        let path = path_arg(path)?;
        self.run(dir, &["worktree", "add", "-b", branch, path, commit])?;
        Ok(())
    }

    /// Whether `branch` holds a commit the `HEAD` of `dir` lacks.
    pub fn has_new_commits(&self, dir: &Path, branch: &str) -> Result<bool> {
        let range = format!("HEAD..{branch}");
        let count = self.run(dir, &["rev-list", "--count", &range])?;
        Ok(count.trim() != "0")
    }

    /// The files `git status --porcelain` reports in the working tree
    /// `dir`, one path per line of its output: with `untracked` the files
    /// git does not track and does not ignore too, else tracked files only.
    /// Empty when the working tree is clean.
    pub fn uncommitted_files(&self, dir: &Path, untracked: bool) -> Result<Vec<String>> {
        let mode = if untracked {
            "--untracked-files=all"
        } else {
            "--untracked-files=no"
        };
        let status = self.run(dir, &["status", "--porcelain", mode])?;
        Ok(status
            .lines()
            .filter_map(|line| line.get(3..))
            .map(str::to_string)
            .collect())
    }

    /// Merges `branch` into the `HEAD` of `dir` with a merge commit
    /// (`--no-ff`) whose message is `message`: that commit's sha. A merge
    /// that stops on conflicts is not an error: it is left in progress, for
    /// [`Git::merge_abort`], and its conflicting files are returned. Any
    /// other failure (no identity, a hook, an untracked file the merge would
    /// overwrite) is an error carrying git's message.
    pub fn merge_no_ff(&self, dir: &Path, branch: &str, message: &str) -> Result<Merge> {
        let args = ["merge", "--no-ff", "--no-edit", "-m", message, branch];
        let Err(err) = self.run(dir, &args) else {
            return Ok(Merge::Merged(self.head(dir)?));
        };
        let unmerged = self
            .run(dir, &["diff", "--name-only", "--diff-filter=U"])
            .unwrap_or_default();
        let files: Vec<String> = unmerged.lines().map(str::to_string).collect();
        if files.is_empty() {
            return Err(err);
        }
        Ok(Merge::Conflict(files))
    }

    /// Aborts the merge in progress in `dir`, if there is one.
    pub fn merge_abort(&self, dir: &Path) -> Result<()> {
        self.run(dir, &["merge", "--abort"])?;
        Ok(())
    }

    /// Removes the worktree `path` of the repository `dir` belongs to.
    pub fn remove_worktree(&self, dir: &Path, path: &Path) -> Result<()> {
        self.run(dir, &["worktree", "remove", path_arg(path)?])?;
        Ok(())
    }

    /// Deletes `branch`, which must be merged.
    pub fn delete_branch(&self, dir: &Path, branch: &str) -> Result<()> {
        self.run(dir, &["branch", "-d", branch])?;
        Ok(())
    }

    /// Removes the worktree `path` of the repository `dir` belongs to even
    /// when it holds uncommitted changes (`--force`). When its directory is
    /// already gone, git still records it: the records of worktrees whose
    /// directory is gone are then pruned, so that one the user deleted by
    /// hand is no obstacle either. Only then: a prune also forgets the
    /// user's own worktrees that cannot be reached right now.
    pub fn remove_worktree_force(&self, dir: &Path, path: &Path) -> Result<()> {
        if path.exists() {
            self.run(dir, &["worktree", "remove", "--force", path_arg(path)?])?;
        } else {
            self.run(dir, &["worktree", "prune"])?;
        }
        Ok(())
    }

    /// Deletes `branch` even when it is not merged (`-D`): its commits are
    /// on no branch any more. Nothing to do when it does not exist.
    pub fn delete_branch_force(&self, dir: &Path, branch: &str) -> Result<()> {
        let reference = format!("refs/heads/{branch}");
        if self
            .run(dir, &["rev-parse", "--verify", "--quiet", &reference])
            .is_err()
        {
            return Ok(());
        }
        self.run(dir, &["branch", "-D", branch])?;
        Ok(())
    }

    fn program(&self) -> Option<PathBuf> {
        find_program("git", self.path.clone())
    }

    /// Runs `git <args>` in `dir`: its stdout. An error carrying git's
    /// stderr when it exits non-zero.
    fn run(&self, dir: &Path, args: &[&str]) -> Result<String> {
        let program = self
            .program()
            .ok_or_else(|| anyhow!("git was not found on the PATH"))?;
        let output = Command::new(program).args(args).current_dir(dir).output()?;
        if !output.status.success() {
            bail!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// A path as a git argument: git takes text, so a path that is not valid
/// UTF-8 is an error rather than a mangled argument.
fn path_arg(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| anyhow!("{} is not valid UTF-8", path.display()))
}
