//! The user's `git` CLI (ADR 0013): the `git` found on a `PATH`, run with
//! one value per argument, never through a shell, its output and stderr
//! captured. A non-zero exit is an error carrying git's stderr.

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};

use encordia_core::repository::{
    DefaultBranch, GitOperation, LOCAL_BRANCHES_FORMAT, LastCommit, parse_counts, short_remote_ref,
};

use crate::terminal::{find_program, signal_group};

/// What [`Git::merge_no_ff`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merge {
    /// The branch is merged by this merge commit (its sha).
    Merged(String),
    /// The merge stopped on these conflicting files.
    Conflict(Vec<String>),
}

/// What a directory's reads of the Repository status may take, all its git
/// commands together (ADR 0015).
const READ_BUDGET: Duration = Duration::from_secs(5);

/// The reason a read of the Repository status ran out of its budget.
const TIMEOUT_REASON: &str = "git timed out after 5 s";

/// How long, once `SIGKILL` was sent, a timed-out read waits for git.
const KILL_WAIT: Duration = Duration::from_secs(1);

/// How long [`Git::fetch_branch`] may take.
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);

/// The largest blob [`Git::read_blob`] gives: 1 MiB.
const MAX_BLOB_BYTES: u64 = 1024 * 1024;

/// The time one directory has left for its reads of the Repository status.
#[derive(Debug, Clone, Copy)]
pub struct ReadBudget {
    deadline: Instant,
}

impl ReadBudget {
    fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
}

/// A worktree locked with `git worktree lock`, and the reason it was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeLock {
    pub reason: Option<String>,
}

/// The `git` found on `path`, looked up at each call, so installing it
/// while `serve` runs is enough.
#[derive(Debug, Clone)]
pub struct Git {
    path: Option<OsString>,
    read_budget: Duration,
    /// Every call sets `GIT_TERMINAL_PROMPT=0`: git never asks for a
    /// credential.
    never_prompts: bool,
}

impl Git {
    /// A `git` searched in the directories of `path` (the value of `PATH`;
    /// `serve` gives its own, a test a restricted one).
    pub fn new(path: Option<OsString>) -> Git {
        Git {
            path,
            read_budget: READ_BUDGET,
            never_prompts: false,
        }
    }

    /// This `git` where every call sets `GIT_TERMINAL_PROMPT=0`, so that none
    /// asks for a credential (the Include cache, ADR 0066).
    pub fn never_prompting(self) -> Git {
        Git {
            never_prompts: true,
            ..self
        }
    }

    /// `GIT_TERMINAL_PROMPT=0` when this `git` never prompts.
    fn prompt_env(&self) -> Option<(&'static str, &'static OsStr)> {
        self.never_prompts
            .then_some(("GIT_TERMINAL_PROMPT", OsStr::new("0")))
    }

    /// This `git` with a shorter budget per directory for its reads of the
    /// Repository status, so that a test need not wait 5 s.
    #[cfg(test)]
    pub fn with_read_budget(self, read_budget: Duration) -> Git {
        Git {
            read_budget,
            ..self
        }
    }

    /// The budget of one directory's reads of the Repository status,
    /// starting now: give it to each read of that directory.
    pub fn read_budget(&self) -> ReadBudget {
        ReadBudget {
            deadline: Instant::now() + self.read_budget,
        }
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

    /// Creates the worktree `path` of the repository `dir` belongs to, on
    /// the new branch `branch` started from the ref `reference`, which the
    /// branch does not track (`--no-track`: a Session worktree's branch is
    /// the user's, not a copy of the Default branch).
    pub fn add_worktree_from_ref(
        &self,
        dir: &Path,
        branch: &str,
        path: &Path,
        reference: &str,
    ) -> Result<()> {
        let path = path_arg(path)?;
        let args = [
            "worktree",
            "add",
            "--no-track",
            "-b",
            branch,
            path,
            reference,
        ];
        self.run(dir, &args)?;
        Ok(())
    }

    /// Creates the worktree `path` of the repository `dir` belongs to,
    /// detached at `commit` (`--detach`): no branch is made (a Workflow
    /// worktree's branch, if any, is the template's).
    pub fn add_worktree_detached(&self, dir: &Path, path: &Path, commit: &str) -> Result<()> {
        let path = path_arg(path)?;
        self.run(dir, &["worktree", "add", "--detach", path, commit])?;
        Ok(())
    }

    /// The names of the remotes of the repository `dir` belongs to
    /// (`git remote`).
    pub fn remotes(&self, dir: &Path) -> Result<Vec<String>> {
        let output = self.run(dir, &["remote"])?;
        Ok(output.lines().map(str::to_string).collect())
    }

    /// `git fetch --end-of-options <remote> <branch>`, which never asks for credentials
    /// (`GIT_TERMINAL_PROMPT=0`) and is killed after 60 s. The error is the
    /// first line of git's stderr, or `timed out after 60s`.
    pub fn fetch_branch(&self, dir: &Path, remote: &str, branch: &str) -> Result<(), String> {
        let budget = ReadBudget {
            deadline: Instant::now() + FETCH_TIMEOUT,
        };
        let (status, _, stderr) = self
            .spawn_bounded(
                dir,
                false,
                &["fetch", "--end-of-options", remote, branch],
                &[("GIT_TERMINAL_PROMPT", OsStr::new("0"))],
                &budget,
                "timed out after 60s",
            )
            .map_err(|err| format!("{err:#}"))?;
        if status.success() {
            return Ok(());
        }
        Err(stderr
            .lines()
            .next()
            .unwrap_or("git fetch failed")
            .to_string())
    }

    /// `git init --bare` of the new directory `git_dir`, the first step of
    /// an Include cache entry (ADR 0066).
    pub fn init_bare(&self, git_dir: &Path) -> Result<()> {
        let parent = git_dir
            .parent()
            .ok_or_else(|| anyhow!("{} has no parent", git_dir.display()))?;
        std::fs::create_dir_all(parent)?;
        let target = git_dir.to_string_lossy();
        self.run(parent, &["init", "--bare", "--quiet", "--", &target])?;
        Ok(())
    }

    /// Fetches every branch and tag of the repository `url` into the bare
    /// repository `git_dir`, with the user's git credentials, never asking
    /// for one (on a [`Git::never_prompting`]), killed after 60 s. The error is the
    /// first line of git's stderr, or `timed out after 60s`.
    pub fn fetch_all(&self, git_dir: &Path, url: &str) -> Result<()> {
        let budget = ReadBudget {
            deadline: Instant::now() + FETCH_TIMEOUT,
        };
        let (status, _, stderr) = self.spawn_bounded(
            git_dir,
            false,
            &[
                "fetch",
                "--quiet",
                "--update-head-ok",
                "--end-of-options",
                url,
                "+refs/heads/*:refs/heads/*",
                "+refs/tags/*:refs/tags/*",
            ],
            &[("GIT_TERMINAL_PROMPT", OsStr::new("0"))],
            &budget,
            "timed out after 60s",
        )?;
        if status.success() {
            return Ok(());
        }
        bail!("{}", stderr.lines().next().unwrap_or("git fetch failed"))
    }

    /// Writes the tree of `commit` as a tar archive to `tar_path`
    /// (`git archive`), from the repository `git_dir`.
    pub fn archive(&self, git_dir: &Path, commit: &str, tar_path: &Path) -> Result<()> {
        let output = tar_path.to_string_lossy();
        self.run(
            git_dir,
            &[
                "archive",
                "--format=tar",
                &format!("--output={output}"),
                commit,
            ],
        )?;
        Ok(())
    }

    /// The commit the ref `reference` resolves to (`git rev-parse --verify
    /// --end-of-options <ref>^{commit}`), `None` when it resolves to none.
    pub fn rev_parse_commit(&self, dir: &Path, reference: &str) -> Result<Option<String>> {
        let spec = format!("{reference}^{{commit}}");
        let output = self.output(
            dir,
            &["rev-parse", "--verify", "--end-of-options", &spec],
            &[],
        )?;
        if !output.status.success() {
            return Ok(None);
        }
        Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        ))
    }

    /// Whether the local branch `branch` exists.
    pub fn branch_exists(&self, dir: &Path, branch: &str) -> bool {
        let reference = format!("refs/heads/{branch}");
        self.run(dir, &["rev-parse", "--verify", "--quiet", &reference])
            .is_ok()
    }

    /// Whether `branch` holds a commit the `HEAD` of `dir` lacks.
    pub fn has_new_commits(&self, dir: &Path, branch: &str) -> Result<bool> {
        let range = format!("HEAD..{branch}");
        let count = self.run(dir, &["rev-list", "--count", &range])?;
        Ok(count.trim() != "0")
    }

    /// Whether `commit` is an ancestor of `branch` (`git merge-base
    /// --is-ancestor`, a commit is its own ancestor): exit `0` is yes, exit
    /// `1` is no, anything else (an unknown commit) an error carrying git's
    /// message.
    pub fn is_ancestor(&self, dir: &Path, commit: &str, branch: &str) -> Result<bool> {
        let args = ["merge-base", "--is-ancestor", commit, branch];
        let output = self.output(dir, &args, &[])?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => bail!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        }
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

    /// Like [`Git::remove_worktree`], even when it holds uncommitted changes
    /// (`--force`, once: a lock is never lifted). Unlike
    /// [`Git::remove_worktree_force`], never a prune: when the directory is
    /// already gone, git forgets that worktree alone, never the others.
    pub fn remove_worktree_with_changes(&self, dir: &Path, path: &Path) -> Result<()> {
        self.run(dir, &["worktree", "remove", "--force", path_arg(path)?])?;
        Ok(())
    }

    /// The lock of the worktree `path`, read from the repository `dir`
    /// belongs to: `None` when it is not locked (or not a worktree of the
    /// repository).
    pub fn worktree_lock(&self, dir: &Path, path: &Path) -> Result<Option<WorktreeLock>> {
        let list = self.run(dir, &["worktree", "list", "--porcelain"])?;
        let physical = std::fs::canonicalize(path).ok();
        let mut listed_here = false;
        for line in list.lines() {
            if let Some(listed) = line.strip_prefix("worktree ") {
                let listed = Path::new(listed);
                listed_here = listed == path
                    || physical.as_ref().is_some_and(|physical| {
                        std::fs::canonicalize(listed).ok().as_ref() == Some(physical)
                    });
            } else if listed_here && line == "locked" {
                return Ok(Some(WorktreeLock { reason: None }));
            } else if listed_here && let Some(reason) = line.strip_prefix("locked ") {
                return Ok(Some(WorktreeLock {
                    reason: Some(reason.to_string()),
                }));
            }
        }
        Ok(None)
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
        if !self.branch_exists(dir, branch) {
            return Ok(());
        }
        self.run(dir, &["branch", "-D", branch])?;
        Ok(())
    }

    /// The git tree (its sha) of the working tree `dir` as it is now:
    /// `HEAD` plus the uncommitted changes and the untracked files that are
    /// not ignored (ADR 0014). It is written through a temporary index
    /// outside the repository, deleted afterwards, so only git objects are
    /// written: the user's index, `HEAD`, refs, stash and files are never
    /// touched. `git add -A` is the only command that reads the work tree.
    pub fn snapshot_tree(&self, dir: &Path) -> Result<String> {
        self.snapshot_tree_with_index_in(dir, &std::env::temp_dir())
    }

    /// [`Git::snapshot_tree`], the temporary index living in `index_dir`.
    fn snapshot_tree_with_index_in(&self, dir: &Path, index_dir: &Path) -> Result<String> {
        let index = TemporaryIndex::new(index_dir);
        let env = [("GIT_INDEX_FILE", index.path().as_os_str())];
        // An unborn `HEAD` (no commit yet) starts from an empty index.
        let has_head = self
            .run(dir, &["rev-parse", "--verify", "--quiet", "HEAD"])
            .is_ok();
        let mut tree = String::new();
        for args in snapshot_tree_steps(has_head) {
            tree = self.run_with(dir, args, &env)?;
        }
        Ok(tree.trim().to_string())
    }

    /// The diff of tree `end` against tree `base`, as git writes it: one
    /// fixed command, whatever the user's git configuration says (no color,
    /// no external diff or textconv, unquoted paths, `a/` and `b/` prefixes,
    /// renames detected), for `encordia_core::diff::parse`.
    pub fn diff(&self, dir: &Path, base: &str, end: &str) -> Result<String> {
        self.run(dir, &diff_args(base, end))
    }

    /// The diff of the working tree `dir` as it is now against tree `base`:
    /// [`Git::diff`] from `base` to a tree written by [`Git::snapshot_tree`]
    /// now. One computation for a live Step diff and a frozen one.
    pub fn diff_from(&self, dir: &Path, base: &str) -> Result<String> {
        let end = self.snapshot_tree(dir)?;
        self.diff(dir, base, &end)
    }

    /// [`Git::is_work_tree`] for the Repository status (ADR 0015) and the
    /// Directory diff (ADR 0030): like every read of them, run with
    /// `--no-optional-locks`. A directory outside git and a bare repository
    /// are both `false`, not an error. The question is asked with
    /// `LC_ALL=C`, so that git's "not a git repository" is recognised
    /// whatever the user's language.
    pub fn read_is_work_tree(&self, dir: &Path, budget: &ReadBudget) -> Result<bool> {
        let env = [("LC_ALL", OsStr::new("C"))];
        let args = ["rev-parse", "--is-inside-work-tree"];
        match self.run_read_with(dir, &args, &env, budget) {
            Ok(output) => Ok(output.trim() == "true"),
            Err(err) if err.to_string().contains("not a git repository") => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// The output of `git status --porcelain=v2 --branch -z
    /// --untracked-files=normal` in `dir`, for
    /// `encordia_core::repository::parse_status`.
    pub fn read_status(&self, dir: &Path, budget: &ReadBudget) -> Result<String> {
        let args = [
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=normal",
        ];
        self.run_read(dir, &args, budget)
    }

    /// How many commits reachable from `HEAD` no branch, tag or remote ref
    /// keeps (`git rev-list --count HEAD --not --branches --tags
    /// --remotes`). Call it with a `HEAD` that has a commit.
    pub fn read_unkept_commits(&self, dir: &Path, budget: &ReadBudget) -> Result<u32> {
        let args = [
            "rev-list",
            "--count",
            "HEAD",
            "--not",
            "--branches",
            "--tags",
            "--remotes",
        ];
        let output = self.run_read(dir, &args, budget)?;
        output
            .trim()
            .parse()
            .map_err(|_| anyhow!("git rev-list --count: unexpected output"))
    }

    /// The root of the working tree `dir` is in, as git writes it (a
    /// worktree's own root for a worktree). An error for a bare repository
    /// and for a directory outside git.
    pub fn read_toplevel(&self, dir: &Path, budget: &ReadBudget) -> Result<String> {
        let output = self.run_read(dir, &["rev-parse", "--show-toplevel"], budget)?;
        Ok(output.trim_end_matches('\n').to_string())
    }

    /// The commit `HEAD` points to; `None` for an unborn `HEAD`.
    pub fn read_head_commit(&self, dir: &Path, budget: &ReadBudget) -> Result<Option<String>> {
        let args = ["rev-parse", "--verify", "--quiet", "HEAD"];
        let output = self.probe_read(dir, &args, budget)?;
        Ok(output.map(|sha| sha.trim().to_string()))
    }

    /// The empty tree of the repository `dir` belongs to (its hash depends
    /// on the repository's hash function), what an unborn `HEAD` is
    /// compared with.
    pub fn read_empty_tree(&self, dir: &Path, budget: &ReadBudget) -> Result<String> {
        let output = self.run_read(dir, &["hash-object", "-t", "tree", "--stdin"], budget)?;
        Ok(output.trim().to_string())
    }

    /// [`Git::snapshot_tree`] under `budget`, every command run with
    /// `--no-optional-locks` (ADR 0030): the Directory diff's tree. Only
    /// objects are written. `has_head`: `HEAD` has a commit, as the caller
    /// has just read.
    pub fn read_snapshot_tree(
        &self,
        dir: &Path,
        has_head: bool,
        budget: &ReadBudget,
    ) -> Result<String> {
        let index = TemporaryIndex::new(&std::env::temp_dir());
        let env = [("GIT_INDEX_FILE", index.path().as_os_str())];
        let mut tree = String::new();
        for args in snapshot_tree_steps(has_head) {
            tree = self.run_read_with(dir, args, &env, budget)?;
        }
        Ok(tree.trim().to_string())
    }

    /// The best common ancestor of `HEAD` and `other` (a full ref name);
    /// `None` when they share no commit. Call it with a `HEAD` that has a
    /// commit.
    pub fn read_merge_base(
        &self,
        dir: &Path,
        other: &str,
        budget: &ReadBudget,
    ) -> Result<Option<String>> {
        let args = ["merge-base", "HEAD", other];
        let output = self.probe_read(dir, &args, budget)?;
        Ok(output.map(|sha| sha.trim().to_string()))
    }

    /// The paths of the untracked files that are not ignored, relative to
    /// `dir` (`git ls-files --others --exclude-standard -z`, so a path is
    /// never quoted); run at the working tree's root, the whole tree is
    /// listed. A nested repository, which git lists as `nested/`, is named
    /// `nested`, as its diff entry is.
    pub fn read_untracked(&self, dir: &Path, budget: &ReadBudget) -> Result<Vec<String>> {
        let args = ["ls-files", "--others", "--exclude-standard", "-z"];
        let output = self.run_read(dir, &args, budget)?;
        Ok(output
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(|path| path.strip_suffix('/').unwrap_or(path).to_string())
            .collect())
    }

    /// [`Git::diff`] under `budget`, for the Directory diff.
    pub fn read_diff(
        &self,
        dir: &Path,
        base: &str,
        end: &str,
        budget: &ReadBudget,
    ) -> Result<String> {
        self.run_read(dir, &diff_args(base, end), budget)
    }

    /// The text of the blob `sha` (an abbreviated id is accepted) as `git
    /// cat-file blob` gives it. An error, whose message is the reason, for
    /// an id git cannot resolve (unknown, ambiguous), an object that is not
    /// a blob, a blob over [`MAX_BLOB_BYTES`] (its size is asked first, so
    /// it is never read) and one that is not UTF-8.
    pub fn read_blob(&self, dir: &Path, sha: &str, budget: &ReadBudget) -> Result<String> {
        let kind = self.run_read(dir, &["cat-file", "-t", sha], budget)?;
        let kind = kind.trim();
        if kind != "blob" {
            bail!("{sha} is a {kind}, not a blob");
        }
        let size = self.run_read(dir, &["cat-file", "-s", sha], budget)?;
        let size: u64 = size
            .trim()
            .parse()
            .map_err(|_| anyhow!("git cat-file -s {sha}: unexpected output"))?;
        if size > MAX_BLOB_BYTES {
            bail!("the file is larger than 1 MiB");
        }
        let args = ["cat-file", "blob", sha];
        let (status, stdout, stderr) = self.spawn_read_bytes(dir, &args, &[], budget)?;
        if !status.success() {
            bail!("git {}: {}", args.join(" "), stderr.trim());
        }
        String::from_utf8(stdout).map_err(|_| anyhow!("the file is not UTF-8"))
    }

    /// The git operation left unfinished in `dir`, read from the directory's
    /// own gitdir (a worktree's, for a worktree): file reads only after the
    /// gitdir is known. When several are present the first of rebase,
    /// merge, cherry-pick, revert, bisect wins.
    pub fn read_operation(&self, dir: &Path, budget: &ReadBudget) -> Result<Option<GitOperation>> {
        let output = self.run_read(dir, &["rev-parse", "--absolute-git-dir"], budget)?;
        let git_dir = PathBuf::from(output.trim_end_matches('\n'));
        let operation =
            if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
                Some(GitOperation::Rebase)
            } else if git_dir.join("MERGE_HEAD").exists() {
                Some(GitOperation::Merge)
            } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
                Some(GitOperation::CherryPick)
            } else if git_dir.join("REVERT_HEAD").exists() {
                Some(GitOperation::Revert)
            } else if git_dir.join("BISECT_LOG").exists() {
                Some(GitOperation::Bisect)
            } else {
                None
            };
        Ok(operation)
    }

    /// The commit `HEAD` points to; an error for an unborn `HEAD` (git has
    /// no commit to log), so ask only when the status gave a sha.
    /// `--no-show-signature`: a user's `log.showSignature` would print the
    /// signature check before the formatted line.
    pub fn read_last_commit(&self, dir: &Path, budget: &ReadBudget) -> Result<LastCommit> {
        let args = ["log", "-1", "--no-show-signature", "--format=%H%x00%s"];
        let output = self.run_read(dir, &args, budget)?;
        let (sha, subject) = output
            .trim_end_matches('\n')
            .split_once('\0')
            .ok_or_else(|| anyhow!("git log -1: unexpected output"))?;
        Ok(LastCommit {
            sha: sha.to_string(),
            subject: subject.to_string(),
        })
    }

    /// How far `HEAD` is from the Default branch: `origin/HEAD` when it
    /// names a ref that exists, else `origin/main`, else `origin/master`,
    /// else none (only the remote `origin` is considered). Counts come from
    /// the local remote-tracking ref, as of the last fetch: nothing is
    /// fetched. Call it with a `HEAD` that has a commit.
    pub fn read_default_branch(
        &self,
        dir: &Path,
        budget: &ReadBudget,
    ) -> Result<Option<DefaultBranch>> {
        let Some(full) = self.default_branch_ref(dir, budget)? else {
            return Ok(None);
        };
        let range = format!("HEAD...{full}");
        let output = self.run_read(
            dir,
            &["rev-list", "--left-right", "--count", &range],
            budget,
        )?;
        let (ahead, behind) = parse_counts(&output).ok_or_else(|| {
            anyhow!("git rev-list --left-right --count {range}: unexpected output")
        })?;
        let reference = short_remote_ref(&full);
        Ok(Some(DefaultBranch {
            reference: reference.to_string(),
            ahead,
            behind,
        }))
    }

    /// The full name of the Default branch's ref, when there is one.
    pub fn default_branch_ref(&self, dir: &Path, budget: &ReadBudget) -> Result<Option<String>> {
        let head = ["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"];
        if let Some(target) = self.probe_read(dir, &head, budget)? {
            let target = target.trim_end_matches('\n');
            if target.starts_with("refs/remotes/origin/") && self.ref_exists(dir, target, budget)? {
                return Ok(Some(target.to_string()));
            }
        }
        for candidate in ["refs/remotes/origin/main", "refs/remotes/origin/master"] {
            if self.ref_exists(dir, candidate, budget)? {
                return Ok(Some(candidate.to_string()));
            }
        }
        Ok(None)
    }

    /// The output of `git for-each-ref refs/heads/` in `LOCAL_BRANCHES_FORMAT`,
    /// for `encordia_core::repository::parse_local_branches`.
    pub fn read_local_branches(&self, dir: &Path, budget: &ReadBudget) -> Result<String> {
        let format = format!("--format={LOCAL_BRANCHES_FORMAT}");
        self.run_read(dir, &["for-each-ref", &format, "refs/heads/"], budget)
    }

    /// The commit `full_ref` names; `None` when the ref does not exist.
    pub fn read_ref_commit(
        &self,
        dir: &Path,
        full_ref: &str,
        budget: &ReadBudget,
    ) -> Result<Option<String>> {
        let commit = format!("{full_ref}^{{commit}}");
        let args = ["rev-parse", "--verify", "--quiet", &commit];
        let output = self.probe_read(dir, &args, budget)?;
        Ok(output.map(|sha| sha.trim().to_string()))
    }

    fn ref_exists(&self, dir: &Path, full_ref: &str, budget: &ReadBudget) -> Result<bool> {
        let args = ["rev-parse", "--verify", "--quiet", full_ref];
        Ok(self.probe_read(dir, &args, budget)?.is_some())
    }

    /// A read of the Repository status: `git --no-optional-locks <args>`,
    /// so that git takes no `index.lock` and does not refresh the index,
    /// and the repository gets no write (ADR 0015). Unlike [`Git::run`] it
    /// stops when `budget` runs out: git and what it started are killed
    /// (their whole process group) and the error is `git timed out after
    /// 5 s`.
    fn run_read(&self, dir: &Path, args: &[&str], budget: &ReadBudget) -> Result<String> {
        self.run_read_with(dir, args, &[], budget)
    }

    /// [`Git::run_read`] with these environment variables set for git.
    fn run_read_with(
        &self,
        dir: &Path,
        args: &[&str],
        env: &[(&str, &OsStr)],
        budget: &ReadBudget,
    ) -> Result<String> {
        let (status, stdout, stderr) = self.spawn_read(dir, args, env, budget)?;
        if !status.success() {
            bail!("git {}: {}", args.join(" "), stderr.trim());
        }
        Ok(stdout)
    }

    /// [`Git::run_read`] for a question git answers with an exit status `1`
    /// when the answer is no (`symbolic-ref --quiet`, `rev-parse --verify
    /// --quiet`): `None` for that status, an error for any other failure.
    fn probe_read(&self, dir: &Path, args: &[&str], budget: &ReadBudget) -> Result<Option<String>> {
        let (status, stdout, stderr) = self.spawn_read(dir, args, &[], budget)?;
        if status.success() {
            Ok(Some(stdout))
        } else if status.code() == Some(1) {
            Ok(None)
        } else {
            bail!("git {}: {}", args.join(" "), stderr.trim());
        }
    }

    /// [`Git::spawn_read_bytes`] with stdout read as text (a byte that is
    /// not UTF-8 becomes U+FFFD).
    fn spawn_read(
        &self,
        dir: &Path,
        args: &[&str],
        env: &[(&str, &OsStr)],
        budget: &ReadBudget,
    ) -> Result<(ExitStatus, String, String)> {
        let (status, stdout, stderr) = self.spawn_read_bytes(dir, args, env, budget)?;
        Ok((
            status,
            String::from_utf8_lossy(&stdout).into_owned(),
            stderr,
        ))
    }

    /// Runs `git --no-optional-locks <args>` until it exits or `budget`
    /// runs out: its exit status, stdout (the bytes git wrote) and stderr.
    fn spawn_read_bytes(
        &self,
        dir: &Path,
        args: &[&str],
        env: &[(&str, &OsStr)],
        budget: &ReadBudget,
    ) -> Result<(ExitStatus, Vec<u8>, String)> {
        self.spawn_bounded(dir, true, args, env, budget, TIMEOUT_REASON)
    }

    /// [`Git::spawn_read_bytes`] that, unless `read_only`, takes locks as
    /// git pleases, and whose timeout is the error `timeout_reason`.
    fn spawn_bounded(
        &self,
        dir: &Path,
        read_only: bool,
        args: &[&str],
        env: &[(&str, &OsStr)],
        budget: &ReadBudget,
        timeout_reason: &str,
    ) -> Result<(ExitStatus, Vec<u8>, String)> {
        let program = self
            .program()
            .ok_or_else(|| anyhow!("git was not found on the PATH"))?;
        if budget.remaining().is_zero() {
            bail!("{timeout_reason}");
        }
        let mut command = Command::new(program);
        if read_only {
            command.arg("--no-optional-locks");
        }
        let mut child = command
            .args(args)
            .envs(self.prompt_env())
            .envs(env.iter().copied())
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()?;
        let pid = child.id();
        let stdout = drain(child.stdout.take());
        let stderr = drain(child.stderr.take());
        let (exited_tx, exited_rx) = channel();
        std::thread::spawn(move || {
            let _ = exited_tx.send(child.wait());
        });
        let status = match exited_rx.recv_timeout(budget.remaining()) {
            Ok(status) => status?,
            Err(RecvTimeoutError::Timeout) => {
                signal_group(pid, libc::SIGKILL);
                // A git stuck in uninterruptible I/O (a stale network
                // mount) dies only once that I/O returns: answer anyway,
                // the waiting thread reaps it later.
                let _ = exited_rx.recv_timeout(KILL_WAIT);
                bail!("{timeout_reason}");
            }
            Err(RecvTimeoutError::Disconnected) => bail!("git {}: lost", args.join(" ")),
        };
        Ok((
            status,
            stdout.join().unwrap_or_default(),
            String::from_utf8_lossy(&stderr.join().unwrap_or_default()).into_owned(),
        ))
    }

    fn program(&self) -> Option<PathBuf> {
        find_program("git", self.path.clone())
    }

    /// Runs `git <args>` in `dir`: its stdout. An error carrying git's
    /// stderr when it exits non-zero.
    fn run(&self, dir: &Path, args: &[&str]) -> Result<String> {
        self.run_with(dir, args, &[])
    }

    /// [`Git::run`] with these environment variables set for git.
    fn run_with(&self, dir: &Path, args: &[&str], env: &[(&str, &OsStr)]) -> Result<String> {
        let output = self.output(dir, args, env)?;
        if !output.status.success() {
            bail!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Runs `git <args>` in `dir` with these environment variables set for
    /// git: its whole output, whatever its exit status.
    fn output(&self, dir: &Path, args: &[&str], env: &[(&str, &OsStr)]) -> Result<Output> {
        let program = self
            .program()
            .ok_or_else(|| anyhow!("git was not found on the PATH"))?;
        Ok(Command::new(program)
            .args(args)
            .envs(self.prompt_env())
            .envs(env.iter().copied())
            .current_dir(dir)
            .output()?)
    }
}

/// The path of an index file git may write, in a temporary directory
/// (never in a repository), removed with this value, whatever happened.
struct TemporaryIndex {
    path: PathBuf,
}

impl TemporaryIndex {
    fn new(index_dir: &Path) -> TemporaryIndex {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "encordia-index-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        TemporaryIndex {
            path: index_dir.join(name),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TemporaryIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let mut lock = self.path.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(lock);
    }
}

/// A path as a git argument: git takes text, so a path that is not valid
/// UTF-8 is an error rather than a mangled argument.
fn path_arg(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| anyhow!("{} is not valid UTF-8", path.display()))
}

/// The commands of [`Git::snapshot_tree`], run with a temporary index: from
/// `HEAD` (or an empty index when it is unborn), the work tree added, the
/// tree written. The last one prints the tree's sha.
fn snapshot_tree_steps(has_head: bool) -> Vec<&'static [&'static str]> {
    let mut steps: Vec<&'static [&'static str]> = Vec::new();
    if has_head {
        steps.push(&["read-tree", "HEAD"]);
    }
    steps.push(&["add", "-A"]);
    steps.push(&["write-tree"]);
    steps
}

/// The arguments of [`Git::diff`]: one fixed command, whatever the user's
/// git configuration says.
fn diff_args<'a>(base: &'a str, end: &'a str) -> [&'a str; 11] {
    [
        "-c",
        "core.quotepath=off",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "-M",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        base,
        end,
    ]
}

/// Reads `pipe` to its end on its own thread, so that git never blocks on
/// a full pipe while it is waited for.
fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        bytes
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real repository in a temporary directory, with its own identity and
    /// one commit (`README`).
    fn repo() -> tempfile::TempDir {
        let dir = tempfile::TempDir::new().unwrap();
        git(dir.path(), &["init", "--quiet"]);
        git(dir.path(), &["config", "user.name", "Test"]);
        git(dir.path(), &["config", "user.email", "test@example.com"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.path().join("README"), "readme\n").unwrap();
        git(dir.path(), &["add", "README"]);
        git(dir.path(), &["commit", "--quiet", "-m", "initial"]);
        dir
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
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

    fn real_git() -> Git {
        Git::new(std::env::var_os("PATH"))
    }

    /// The files a tree holds.
    fn files_of(dir: &Path, tree: &str) -> Vec<String> {
        git(dir, &["ls-tree", "-r", "--name-only", tree])
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn a_tree_holds_the_commit_the_uncommitted_changes_and_the_untracked_files_but_not_the_ignored_ones()
     {
        let repo = repo();
        std::fs::write(repo.path().join(".gitignore"), "ignored.txt\n").unwrap();
        git(repo.path(), &["add", ".gitignore"]);
        git(repo.path(), &["commit", "--quiet", "-m", "ignore"]);
        std::fs::write(repo.path().join("README"), "edited\n").unwrap();
        std::fs::write(repo.path().join("new.txt"), "new\n").unwrap();
        std::fs::write(repo.path().join("ignored.txt"), "ignored\n").unwrap();

        let tree = real_git().snapshot_tree(repo.path()).unwrap();

        assert_eq!(
            files_of(repo.path(), &tree),
            [".gitignore", "README", "new.txt"]
        );
        assert_eq!(
            git(repo.path(), &["show", &format!("{tree}:README")]),
            "edited\n"
        );
    }

    /// Everything of the repository writing a tree must leave alone.
    fn observed(dir: &Path) -> (Vec<u8>, String, String, String, String) {
        (
            std::fs::read(dir.join(".git/index")).unwrap(),
            git(dir, &["rev-parse", "HEAD"]),
            git(dir, &["for-each-ref"]),
            git(dir, &["stash", "list"]),
            git(dir, &["status", "--porcelain", "--untracked-files=all"]),
        )
    }

    fn files_in(dir: &Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect()
    }

    #[test]
    fn writing_a_tree_leaves_the_index_head_refs_stash_and_files_alone_and_no_temporary_index_behind()
     {
        let repo = repo();
        std::fs::write(repo.path().join("README"), "edited\n").unwrap();
        std::fs::write(repo.path().join("new.txt"), "new\n").unwrap();
        git(repo.path(), &["add", "new.txt"]);
        std::fs::write(repo.path().join("untracked.txt"), "x\n").unwrap();
        let before = observed(repo.path());

        let index_dir = tempfile::TempDir::new().unwrap();
        real_git()
            .snapshot_tree_with_index_in(repo.path(), index_dir.path())
            .unwrap();

        assert_eq!(observed(repo.path()), before);
        assert_eq!(files_in(index_dir.path()), Vec::<std::path::PathBuf>::new());
    }

    #[test]
    fn a_failed_tree_write_leaves_no_temporary_index_behind() {
        let not_a_repository = tempfile::TempDir::new().unwrap();

        let index_dir = tempfile::TempDir::new().unwrap();
        let err = real_git()
            .snapshot_tree_with_index_in(not_a_repository.path(), index_dir.path())
            .unwrap_err();

        assert!(err.to_string().contains("not a git repository"), "{err:#}");
        assert_eq!(files_in(index_dir.path()), Vec::<std::path::PathBuf>::new());
    }

    #[test]
    fn a_repository_whose_head_is_unborn_gives_a_tree_of_its_files() {
        let dir = tempfile::TempDir::new().unwrap();
        git(dir.path(), &["init", "--quiet"]);
        std::fs::write(dir.path().join("first.txt"), "first\n").unwrap();

        let tree = real_git().snapshot_tree(dir.path()).unwrap();

        assert_eq!(files_of(dir.path(), &tree), ["first.txt"]);
    }

    #[test]
    fn what_was_in_the_directory_at_the_base_is_not_in_the_diff_against_a_later_tree() {
        let repo = repo();
        std::fs::write(repo.path().join("README"), "mine\n").unwrap();
        std::fs::write(repo.path().join("mine.txt"), "mine\n").unwrap();
        let base = real_git().snapshot_tree(repo.path()).unwrap();
        std::fs::write(repo.path().join("step.txt"), "step\n").unwrap();
        git(repo.path(), &["add", "step.txt"]);
        git(repo.path(), &["commit", "--quiet", "-m", "step"]);
        std::fs::write(repo.path().join("README"), "mine\nand the step\n").unwrap();
        let end = real_git().snapshot_tree(repo.path()).unwrap();

        let diff = real_git().diff(repo.path(), &base, &end).unwrap();

        let files: Vec<&str> = diff
            .lines()
            .filter_map(|line| line.strip_prefix("diff --git "))
            .collect();
        assert_eq!(files, ["a/README b/README", "a/step.txt b/step.txt"]);
        assert!(diff.contains("+and the step"), "{diff}");
    }

    #[test]
    fn the_diff_text_is_the_same_whatever_the_users_git_configuration_says() {
        let repo = repo();
        let base = real_git().snapshot_tree(repo.path()).unwrap();
        std::fs::write(repo.path().join("README"), "readme\nmore\n").unwrap();
        std::fs::write(repo.path().join("héllo wörld.txt"), "hi\n").unwrap();
        let end = real_git().snapshot_tree(repo.path()).unwrap();
        let plain = real_git().diff(repo.path(), &base, &end).unwrap();

        for (key, value) in [
            ("color.ui", "always"),
            ("diff.external", "false"),
            ("core.quotepath", "true"),
            ("diff.noprefix", "true"),
            ("diff.mnemonicPrefix", "true"),
            ("diff.renames", "false"),
        ] {
            git(repo.path(), &["config", key, value]);
        }
        let hostile = real_git().diff(repo.path(), &base, &end).unwrap();

        assert_eq!(hostile, plain);
        assert!(plain.contains("diff --git a/README b/README"), "{plain}");
        assert!(plain.contains("héllo wörld.txt"), "{plain}");
        assert!(!plain.contains('\u{1b}'), "{plain}");
    }

    #[test]
    fn reading_the_status_leaves_a_stale_index_byte_identical_and_takes_no_lock() {
        let repo = repo();
        // A tracked file whose stat data differs from the index's: a plain
        // `git status` refreshes the index and rewrites it.
        let readme = std::fs::File::options()
            .write(true)
            .open(repo.path().join("README"))
            .unwrap();
        readme
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
            .unwrap();
        drop(readme);
        let index = repo.path().join(".git/index");
        let before = std::fs::read(&index).unwrap();

        let git = real_git();
        let budget = git.read_budget();
        assert!(git.read_is_work_tree(repo.path(), &budget).unwrap());
        let status = git.read_status(repo.path(), &budget).unwrap();

        assert!(status.starts_with("# branch.oid "), "{status:?}");
        assert_eq!(std::fs::read(&index).unwrap(), before);
        assert!(!repo.path().join(".git/index.lock").exists());
    }

    /// Like [`git`], for a command that is expected to stop on a conflict.
    fn git_stops(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(!output.status.success(), "git {args:?} did not stop");
    }

    fn commit_file(dir: &Path, file: &str, content: &str) {
        std::fs::write(dir.join(file), content).unwrap();
        git(dir, &["add", file]);
        git(
            dir,
            &["commit", "--quiet", "-m", &format!("{file}: {content}")],
        );
    }

    /// A repository whose current branch and `other` both changed `shared`
    /// after their fork, so merging, rebasing or cherry-picking one onto the
    /// other conflicts. Also the current branch's name.
    fn conflicting_branches() -> (tempfile::TempDir, String) {
        let repo = repo();
        commit_file(repo.path(), "shared", "base\n");
        let main = git(repo.path(), &["rev-parse", "--abbrev-ref", "HEAD"]);
        git(repo.path(), &["checkout", "--quiet", "-b", "other"]);
        commit_file(repo.path(), "shared", "other\n");
        git(repo.path(), &["checkout", "--quiet", main.trim()]);
        commit_file(repo.path(), "shared", "main\n");
        (repo, main.trim().to_string())
    }

    fn operation_of(dir: &Path) -> Option<GitOperation> {
        let git = real_git();
        git.read_operation(dir, &git.read_budget()).unwrap()
    }

    #[test]
    fn a_commit_is_an_ancestor_of_a_branch_that_holds_it_not_of_one_that_does_not_and_an_unknown_sha_is_an_error()
     {
        let (repo, main) = conflicting_branches();
        let main_head = git(repo.path(), &["rev-parse", "HEAD"]);
        let other_head = git(repo.path(), &["rev-parse", "other"]);
        let fork = git(repo.path(), &["merge-base", "other", &main]);
        let git_ = real_git();

        // The fork point is behind both branches; each tip is behind itself.
        assert!(git_.is_ancestor(repo.path(), fork.trim(), "other").unwrap());
        assert!(
            git_.is_ancestor(repo.path(), other_head.trim(), "other")
                .unwrap()
        );
        // The two tips are on diverging branches.
        assert!(
            !git_
                .is_ancestor(repo.path(), main_head.trim(), "other")
                .unwrap()
        );
        let unknown = "0123456789abcdef0123456789abcdef01234567";
        // An unknown commit is neither yes nor no.
        assert!(git_.is_ancestor(repo.path(), unknown, "other").is_err());
    }

    #[test]
    fn no_operation_is_in_progress_in_a_quiet_repository() {
        let repo = repo();

        assert_eq!(operation_of(repo.path()), None);
    }

    #[test]
    fn a_conflicting_merge_left_unresolved_is_a_merge_in_progress() {
        let (repo, _) = conflicting_branches();
        git_stops(repo.path(), &["merge", "other"]);

        assert_eq!(operation_of(repo.path()), Some(GitOperation::Merge));
    }

    #[test]
    fn a_conflicting_rebase_is_a_rebase_in_progress() {
        let (repo, main) = conflicting_branches();
        git(repo.path(), &["checkout", "--quiet", "other"]);
        git_stops(repo.path(), &["rebase", &main]);

        assert_eq!(operation_of(repo.path()), Some(GitOperation::Rebase));
    }

    #[test]
    fn a_conflicting_cherry_pick_is_a_cherry_pick_in_progress() {
        let (repo, _) = conflicting_branches();
        git_stops(repo.path(), &["cherry-pick", "other"]);

        assert_eq!(operation_of(repo.path()), Some(GitOperation::CherryPick));
    }

    #[test]
    fn a_conflicting_revert_is_a_revert_in_progress() {
        let repo = repo();
        commit_file(repo.path(), "shared", "one\n");
        let first = git(repo.path(), &["rev-parse", "HEAD"]);
        commit_file(repo.path(), "shared", "two\n");
        git_stops(repo.path(), &["revert", "--no-edit", first.trim()]);

        assert_eq!(operation_of(repo.path()), Some(GitOperation::Revert));
    }

    #[test]
    fn a_started_bisect_is_a_bisect_in_progress() {
        let repo = repo();
        git(repo.path(), &["bisect", "start"]);

        assert_eq!(operation_of(repo.path()), Some(GitOperation::Bisect));
    }

    #[test]
    fn the_operation_of_a_linked_worktree_is_read_from_its_own_gitdir() {
        let (repo, _) = conflicting_branches();
        let outside = tempfile::TempDir::new().unwrap();
        let worktree = outside.path().join("wt");
        git(
            repo.path(),
            &[
                "worktree",
                "add",
                "--quiet",
                worktree.to_str().unwrap(),
                "-b",
                "wt-branch",
            ],
        );
        // Make the worktree's branch conflict with `other`.
        commit_file(&worktree, "shared", "worktree\n");
        git_stops(&worktree, &["merge", "other"]);

        assert_eq!(operation_of(&worktree), Some(GitOperation::Merge));
        assert_eq!(operation_of(repo.path()), None);
    }

    #[test]
    fn the_last_commit_is_its_full_sha_and_subject() {
        let repo = repo();
        let git = real_git();

        let last = git
            .read_last_commit(repo.path(), &git.read_budget())
            .unwrap();

        let sha = self::git(repo.path(), &["rev-parse", "HEAD"]);
        assert_eq!(
            last,
            LastCommit {
                sha: sha.trim().to_string(),
                subject: "initial".to_string(),
            }
        );
    }

    #[test]
    fn the_last_commit_is_read_alone_when_the_user_shows_signatures() {
        let repo = repo();
        let keys = tempfile::TempDir::new().unwrap();
        let key = keys.path().join("key");
        let generated = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .unwrap();
        assert!(generated.success());
        let public_key = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        let allowed = keys.path().join("allowed_signers");
        std::fs::write(&allowed, format!("test@example.com {public_key}")).unwrap();
        let key_pub = key.with_extension("pub");
        for (name, value) in [
            ("gpg.format", "ssh"),
            ("user.signingkey", key_pub.to_str().unwrap()),
            ("gpg.ssh.allowedSignersFile", allowed.to_str().unwrap()),
            ("log.showSignature", "true"),
        ] {
            git(repo.path(), &["config", name, value]);
        }
        git(
            repo.path(),
            &["commit", "--quiet", "--allow-empty", "-S", "-m", "signed"],
        );
        let git = real_git();

        let last = git
            .read_last_commit(repo.path(), &git.read_budget())
            .unwrap();

        let sha = self::git(repo.path(), &["rev-parse", "HEAD"]);
        assert_eq!(
            last,
            LastCommit {
                sha: sha.trim().to_string(),
                subject: "signed".to_string(),
            }
        );
    }

    #[test]
    fn the_status_counts_the_commits_ahead_of_and_behind_the_upstream_as_of_the_last_fetch() {
        use encordia_core::repository::{Upstream, parse_status};
        let origin = tempfile::TempDir::new().unwrap();
        git(origin.path(), &["init", "--quiet", "--bare"]);
        let repo = repo();
        let branch = git(repo.path(), &["rev-parse", "--abbrev-ref", "HEAD"]);
        let branch = branch.trim();
        let url = origin.path().to_str().unwrap();
        git(repo.path(), &["remote", "add", "origin", url]);
        git(repo.path(), &["push", "--quiet", "-u", "origin", branch]);
        // A second clone pushes two commits this repository has not fetched.
        let other = tempfile::TempDir::new().unwrap();
        git(
            other.path(),
            &["clone", "--quiet", "--branch", branch, url, "."],
        );
        git(other.path(), &["config", "user.name", "Other"]);
        git(other.path(), &["config", "user.email", "other@example.com"]);
        git(other.path(), &["config", "commit.gpgsign", "false"]);
        commit_file(other.path(), "theirs-1", "x\n");
        commit_file(other.path(), "theirs-2", "x\n");
        git(other.path(), &["push", "--quiet", "origin", branch]);
        commit_file(repo.path(), "mine", "x\n");
        let runner = real_git();
        let upstream = || {
            let status = runner
                .read_status(repo.path(), &runner.read_budget())
                .unwrap();
            parse_status(&status).upstream
        };
        let expected = |gone, ahead, behind| {
            Some(Upstream {
                reference: format!("origin/{branch}"),
                gone,
                ahead,
                behind,
            })
        };

        // Nothing fetched yet: the remote-tracking ref is where the push left it.
        assert_eq!(upstream(), expected(false, Some(1), Some(0)));

        git(repo.path(), &["fetch", "--quiet"]);
        assert_eq!(upstream(), expected(false, Some(1), Some(2)));

        // The remote-tracking ref is gone, as after a prune.
        git(
            repo.path(),
            &["update-ref", "-d", &format!("refs/remotes/origin/{branch}")],
        );
        assert_eq!(upstream(), expected(true, None, None));
    }

    #[test]
    fn the_default_branch_is_origin_head_then_origin_main_then_origin_master_then_none() {
        use encordia_core::repository::DefaultBranch;
        let origin = tempfile::TempDir::new().unwrap();
        git(origin.path(), &["init", "--quiet", "--bare"]);
        let repo = repo();
        git(repo.path(), &["branch", "-M", "trunk"]);
        let url = origin.path().to_str().unwrap();
        git(repo.path(), &["remote", "add", "origin", url]);
        git(repo.path(), &["push", "--quiet", "origin", "trunk:main"]);
        // A second clone pushes two commits this repository fetches.
        let other = tempfile::TempDir::new().unwrap();
        // The bare repository's own HEAD may name a branch that does not exist.
        git(
            other.path(),
            &["clone", "--quiet", "--branch", "main", url, "."],
        );
        git(other.path(), &["config", "user.name", "Other"]);
        git(other.path(), &["config", "user.email", "other@example.com"]);
        git(other.path(), &["config", "commit.gpgsign", "false"]);
        commit_file(other.path(), "theirs-1", "x\n");
        commit_file(other.path(), "theirs-2", "x\n");
        git(other.path(), &["push", "--quiet", "origin", "HEAD:main"]);
        commit_file(repo.path(), "mine", "x\n");
        git(repo.path(), &["fetch", "--quiet"]);
        let runner = real_git();
        let default_branch = || {
            runner
                .read_default_branch(repo.path(), &runner.read_budget())
                .unwrap()
        };
        let expected = |reference: &str| {
            Some(DefaultBranch {
                reference: reference.to_string(),
                ahead: 1,
                behind: 2,
            })
        };

        // `origin/HEAD` names the Default branch, whatever its name.
        git(repo.path(), &["remote", "set-head", "origin", "main"]);
        assert_eq!(default_branch(), expected("origin/main"));

        // Without `origin/HEAD`, `origin/main`.
        git(
            repo.path(),
            &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
        );
        assert_eq!(default_branch(), expected("origin/main"));

        // Then `origin/master`.
        git(
            repo.path(),
            &[
                "update-ref",
                "refs/remotes/origin/master",
                "refs/remotes/origin/main",
            ],
        );
        git(
            repo.path(),
            &["update-ref", "-d", "refs/remotes/origin/main"],
        );
        assert_eq!(default_branch(), expected("origin/master"));

        // An `origin/HEAD` whose target is gone names no Default branch: the
        // fallbacks apply.
        git(
            repo.path(),
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/develop",
            ],
        );
        assert_eq!(default_branch(), expected("origin/master"));

        // Then none.
        git(
            repo.path(),
            &["update-ref", "-d", "refs/remotes/origin/master"],
        );
        assert_eq!(default_branch(), None);
    }

    #[test]
    fn a_remote_not_named_origin_gives_no_default_branch() {
        let repo = repo();
        let head = git(repo.path(), &["rev-parse", "HEAD"]);
        git(
            repo.path(),
            &["update-ref", "refs/remotes/upstream/main", head.trim()],
        );
        let runner = real_git();

        let default_branch = runner
            .read_default_branch(repo.path(), &runner.read_budget())
            .unwrap();

        assert_eq!(default_branch, None);
    }

    /// A directory holding an executable `git` that is this shell script.
    fn fake_git(script: &str) -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let program = dir.path().join("git");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    fn process_is_gone(pid_file: &Path) -> bool {
        let pid: libc::pid_t = std::fs::read_to_string(pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        for _ in 0..100 {
            // SAFETY: signal 0 only checks that the process exists.
            if unsafe { libc::kill(pid, 0) } != 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn a_git_that_outlives_the_budget_is_killed_with_everything_it_started() {
        let bin = fake_git("echo $$ > shell.pid\nsleep 30 &\necho $! > sleep.pid\nwait");
        let dir = tempfile::TempDir::new().unwrap();
        let git = Git::new(Some(bin.path().as_os_str().to_owned()))
            .with_read_budget(std::time::Duration::from_millis(1500));

        let started = std::time::Instant::now();
        let err = git
            .read_is_work_tree(dir.path(), &git.read_budget())
            .unwrap_err();

        assert_eq!(err.to_string(), "git timed out after 5 s");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert!(process_is_gone(&dir.path().join("shell.pid")));
        assert!(process_is_gone(&dir.path().join("sleep.pid")));
    }

    #[test]
    fn the_budget_of_a_directory_is_shared_by_its_commands() {
        // The fake git answers at once and counts its calls: how long a
        // command takes under load no longer matters.
        let bin = fake_git("echo call >> calls\necho true");
        let dir = tempfile::TempDir::new().unwrap();
        let calls = || {
            std::fs::read_to_string(dir.path().join("calls"))
                .unwrap()
                .lines()
                .count()
        };
        let budget_length = std::time::Duration::from_secs(2);
        let git = Git::new(Some(bin.path().as_os_str().to_owned())).with_read_budget(budget_length);
        let budget = git.read_budget();

        assert!(git.read_is_work_tree(dir.path(), &budget).unwrap());
        assert_eq!(calls(), 1);
        std::thread::sleep(budget_length + std::time::Duration::from_millis(100));
        let err = git.read_is_work_tree(dir.path(), &budget).unwrap_err();

        assert_eq!(err.to_string(), "git timed out after 5 s");
        assert_eq!(calls(), 1, "git was spawned after the budget was spent");
        // A new directory gets a new budget.
        assert!(
            git.read_is_work_tree(dir.path(), &git.read_budget())
                .unwrap()
        );
        assert_eq!(calls(), 2);
    }
}
