//! The Worktree removal (milestone 6n, ADR 0041): the user asking encordia
//! to remove one of a project's worktrees with `git worktree remove`, run
//! from the project's root. The branch is kept. Which path may be removed is
//! the route's business: it only passes one taken from the project's list.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::Result;
use encordia_core::execution::WorkflowStatus;
use encordia_core::repository::parse_status;
use rusqlite::Connection;
use serde::Serialize;

use crate::git::{Git, WorktreeLock};
use crate::terminal::TerminalInfo;
use crate::{archive, workflows, worktree};

/// Why a removal is refused (the body of the route's `409`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum WorktreeRemovalRefusal {
    /// Never forced: the worktree is in use or locked.
    Blocked {
        blockers: Vec<WorktreeRemovalBlocker>,
    },
    /// Forced by an explicit confirmation (`force: true`): removing the
    /// worktree would throw this work away.
    Discardable {
        uncommitted_files: u32,
        unkept_commits: u32,
    },
}

/// One reason a worktree cannot be removed now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum WorktreeRemovalBlocker {
    /// A Terminal still runs in the worktree or under it.
    Terminal { terminal_id: String },
    /// A Workflow in progress runs in the worktree: cancel it first.
    Workflow {
        #[ts(type = "number")]
        workflow_id: i64,
        name: String,
        status: WorkflowStatus,
    },
    /// The worktree is locked (`git worktree lock`), with the reason git
    /// holds. A lock is never lifted.
    Locked { reason: Option<String> },
}

/// A Terminal as the rule sees it: where it runs and whether it still does.
#[derive(Debug, Clone)]
pub struct TerminalUse {
    pub terminal_id: String,
    pub cwd: PathBuf,
    pub running: bool,
}

/// A Workflow of the project as the rule sees it: its status and the
/// directory it runs in.
#[derive(Debug, Clone)]
pub struct WorkflowUse {
    pub workflow_id: i64,
    pub name: String,
    pub status: WorkflowStatus,
    pub directory: PathBuf,
}

/// What uses a worktree, read by the route before it decides.
#[derive(Debug, Clone, Default)]
pub struct WorktreeUse {
    pub terminals: Vec<TerminalUse>,
    pub workflows: Vec<WorkflowUse>,
    pub lock: Option<WorktreeLock>,
}

impl WorktreeUse {
    /// What uses a worktree of the project `project_id`: the `terminals`
    /// given, the project's Workflows read from the Archive (but
    /// `except_workflow_id`, the one whose worktree is being cleaned up) and
    /// the worktree's `lock`.
    pub fn gather(
        conn: &Connection,
        project_id: i64,
        except_workflow_id: Option<i64>,
        terminals: Vec<TerminalInfo>,
        lock: Option<WorktreeLock>,
    ) -> Result<WorktreeUse> {
        let mut workflows = Vec::new();
        for stored in archive::list_workflows(conn, project_id)? {
            if Some(stored.id) == except_workflow_id {
                continue;
            }
            workflows.push(WorkflowUse {
                workflow_id: stored.id,
                name: stored.name.clone(),
                status: workflows::view(&stored)?.status,
                directory: PathBuf::from(&stored.cwd),
            });
        }
        let terminals = terminals
            .into_iter()
            .map(|info| TerminalUse {
                terminal_id: info.id,
                cwd: info.cwd,
                running: info.exit.is_none(),
            })
            .collect();
        Ok(WorktreeUse {
            terminals,
            workflows,
            lock,
        })
    }
}

/// What removing a worktree would throw away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LostWork {
    /// Uncommitted files, as the Repository status counts them.
    pub uncommitted_files: u32,
    /// Commits no branch, tag or remote keeps: only for a detached `HEAD`.
    pub unkept_commits: u32,
}

/// How a removal that is allowed goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    /// `git worktree remove`: nothing is thrown away.
    Plain,
    /// `git worktree remove --force`: the user confirmed the loss.
    Forced,
}

/// The blockers of the worktree at `worktree`, in order: Terminals,
/// Workflows, the lock.
fn blockers(worktree: &Path, in_use: &WorktreeUse) -> Vec<WorktreeRemovalBlocker> {
    let mut blockers: Vec<WorktreeRemovalBlocker> = in_use
        .terminals
        .iter()
        .filter(|terminal| terminal.running && terminal.cwd.starts_with(worktree))
        .map(|terminal| WorktreeRemovalBlocker::Terminal {
            terminal_id: terminal.terminal_id.clone(),
        })
        .collect();
    for workflow in &in_use.workflows {
        let in_progress = matches!(
            workflow.status,
            WorkflowStatus::Running | WorkflowStatus::Waiting | WorkflowStatus::Stopped
        );
        if in_progress && workflow.directory == worktree {
            blockers.push(WorktreeRemovalBlocker::Workflow {
                workflow_id: workflow.workflow_id,
                name: workflow.name.clone(),
                status: workflow.status,
            });
        }
    }
    if let Some(lock) = &in_use.lock {
        blockers.push(WorktreeRemovalBlocker::Locked {
            reason: lock.reason.clone(),
        });
    }
    blockers
}

/// Whether [`check`] needs the [`LostWork`] counts: only when nothing blocks
/// and the user has not forced the removal. Read them only then.
pub fn needs_lost_work(worktree: &Path, in_use: &WorktreeUse, force: bool) -> bool {
    !force && blockers(worktree, in_use).is_empty()
}

/// Whether the worktree at `worktree` may be removed given what uses it,
/// `force` and, when [`needs_lost_work`], what removal would throw away:
/// how to remove it, else the refusal. A blocker refuses even with `force`;
/// the counts are ignored when something blocks or `force` is true.
pub fn check(
    worktree: &Path,
    in_use: &WorktreeUse,
    force: bool,
    lost: Option<LostWork>,
) -> Result<Removal, WorktreeRemovalRefusal> {
    let blockers = blockers(worktree, in_use);
    if !blockers.is_empty() {
        return Err(WorktreeRemovalRefusal::Blocked { blockers });
    }
    if force {
        return Ok(Removal::Forced);
    }
    match lost {
        Some(lost) if lost.uncommitted_files > 0 || lost.unkept_commits > 0 => {
            Err(WorktreeRemovalRefusal::Discardable {
                uncommitted_files: lost.uncommitted_files,
                unkept_commits: lost.unkept_commits,
            })
        }
        _ => Ok(Removal::Plain),
    }
}

/// What removing the worktree `path` would throw away: its Uncommitted
/// files (the Repository status's read and rule) and, for a detached `HEAD`
/// only, the commits no branch, tag or remote keeps. Runs `git`: call it off
/// the async runtime.
pub fn read_lost_work(git: &Git, path: &Path) -> anyhow::Result<LostWork> {
    let budget = git.read_budget();
    let report = parse_status(&git.read_status(path, &budget)?);
    let detached = report.head.branch.is_none() && report.head.sha.is_some();
    let unkept_commits = if detached {
        git.read_unkept_commits(path, &budget)?
    } else {
        0
    };
    Ok(LostWork {
        uncommitted_files: u32::try_from(report.files.len()).unwrap_or(u32::MAX),
        unkept_commits,
    })
}

/// Removes the worktree `path` of the repository rooted at `root` (with
/// `--force` for [`Removal::Forced`], never twice, never a prune), then the
/// project's folder `<root>/<project id>` it leaves empty when `path` was
/// directly under the Session worktree root or the Workflow worktree root;
/// the parent of a worktree anywhere else is never touched, and a tidy-up
/// that fails is ignored. No branch is deleted. Runs `git`: call it off the
/// async runtime.
pub fn remove(
    git: &Git,
    root: &Path,
    path: &Path,
    project_id: i64,
    data_roots: [&Path; 2],
    removal: Removal,
) -> anyhow::Result<()> {
    match removal {
        Removal::Plain => git.remove_worktree(root, path)?,
        Removal::Forced => git.remove_worktree_with_changes(root, path)?,
    }
    let project_id = project_id.to_string();
    if data_roots
        .iter()
        .any(|data_root| path.parent() == Some(data_root.join(&project_id).as_path()))
    {
        worktree::remove_empty_project_dir(path);
    }
    Ok(())
}

/// What a Worktree cleanup did; its text is what the Archive records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeCleanup {
    Removed,
    /// Kept, with the reason (one line).
    Kept(String),
}

impl fmt::Display for WorktreeCleanup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorktreeCleanup::Removed => f.write_str("removed"),
            WorktreeCleanup::Kept(reason) => write!(f, "kept: {reason}"),
        }
    }
}

/// The Worktree cleanup (ADR 0061): removes the Workflow worktree `path` of
/// the repository rooted at `root` when nothing can be lost, never with
/// `--force` and never deleting a branch. The result is what the Archive
/// records ([`WorktreeCleanup`]): removed, or kept with a reason when the worktree is in use,
/// locked, holds Uncommitted files or commits no branch keeps, or when a
/// git command fails. It never fails. Runs `git`: call it off the async
/// runtime.
pub fn cleanup(git: &Git, root: &Path, path: &Path, in_use: &WorktreeUse) -> WorktreeCleanup {
    let lost = if needs_lost_work(path, in_use, false) {
        match read_lost_work(git, path) {
            Ok(lost) => Some(lost),
            Err(err) => return kept(&format!("{err:#}")),
        }
    } else {
        None
    };
    match check(path, in_use, false, lost) {
        Ok(_) => match git.remove_worktree(root, path) {
            Ok(()) => {
                worktree::remove_empty_project_dir(path);
                WorktreeCleanup::Removed
            }
            Err(err) => kept(&format!("{err:#}")),
        },
        Err(refusal) => kept(&refusal_reason(&refusal)),
    }
}

pub(crate) fn kept(reason: &str) -> WorktreeCleanup {
    WorktreeCleanup::Kept(reason.lines().next().unwrap_or("unknown error").to_string())
}

fn refusal_reason(refusal: &WorktreeRemovalRefusal) -> String {
    match refusal {
        WorktreeRemovalRefusal::Blocked { blockers } => blockers
            .iter()
            .map(|blocker| match blocker {
                WorktreeRemovalBlocker::Terminal { terminal_id } => {
                    format!("Terminal {terminal_id} is running in it")
                }
                WorktreeRemovalBlocker::Workflow {
                    workflow_id, name, ..
                } => format!("Workflow #{workflow_id} {name} is in progress in it"),
                WorktreeRemovalBlocker::Locked {
                    reason: Some(reason),
                } => {
                    format!("it is locked ({reason})")
                }
                WorktreeRemovalBlocker::Locked { reason: None } => "it is locked".to_string(),
            })
            .collect::<Vec<_>>()
            .join("; "),
        WorktreeRemovalRefusal::Discardable {
            uncommitted_files,
            unkept_commits,
        } => {
            let mut reasons = Vec::new();
            if *uncommitted_files > 0 {
                reasons.push(format!("{uncommitted_files} uncommitted file(s)"));
            }
            if *unkept_commits > 0 {
                reasons.push(format!("{unkept_commits} commit(s) no branch keeps"));
            }
            reasons.join("; ")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(id: &str, cwd: &str, running: bool) -> TerminalUse {
        TerminalUse {
            terminal_id: id.to_string(),
            cwd: PathBuf::from(cwd),
            running,
        }
    }

    fn workflow(id: i64, status: WorkflowStatus, directory: &str) -> WorkflowUse {
        WorkflowUse {
            workflow_id: id,
            name: format!("flow {id}"),
            status,
            directory: PathBuf::from(directory),
        }
    }

    fn workflow_blocker(id: i64, status: WorkflowStatus) -> WorktreeRemovalBlocker {
        WorktreeRemovalBlocker::Workflow {
            workflow_id: id,
            name: format!("flow {id}"),
            status,
        }
    }

    fn blocked_by(terminal_ids: &[&str]) -> WorktreeRemovalRefusal {
        WorktreeRemovalRefusal::Blocked {
            blockers: terminal_ids
                .iter()
                .map(|id| WorktreeRemovalBlocker::Terminal {
                    terminal_id: id.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_worktree_nothing_uses_is_removed() {
        assert_eq!(
            check(Path::new("/wt"), &WorktreeUse::default(), false, None),
            Ok(Removal::Plain)
        );
    }

    #[test]
    fn a_running_terminal_in_the_worktree_or_under_it_blocks_in_the_order_given() {
        let in_use = WorktreeUse {
            terminals: vec![
                terminal("t1", "/wt", true),
                terminal("t2", "/wt/src/deep", true),
            ],
            workflows: Vec::new(),
            lock: None,
        };

        assert_eq!(
            check(Path::new("/wt"), &in_use, false, None),
            Err(blocked_by(&["t1", "t2"]))
        );
    }

    #[test]
    fn a_finished_terminal_or_one_elsewhere_does_not_block() {
        let in_use = WorktreeUse {
            terminals: vec![
                terminal("done", "/wt", false),
                terminal("sibling", "/wt-other", true),
                terminal("parent", "/", true),
            ],
            workflows: Vec::new(),
            lock: None,
        };

        assert_eq!(
            check(Path::new("/wt"), &in_use, false, None),
            Ok(Removal::Plain)
        );
    }

    #[test]
    fn a_workflow_in_progress_in_the_worktree_blocks_with_its_status() {
        for status in [
            WorkflowStatus::Running,
            WorkflowStatus::Waiting,
            WorkflowStatus::Stopped,
        ] {
            let in_use = WorktreeUse {
                terminals: Vec::new(),
                workflows: vec![workflow(7, status, "/wt")],
                lock: None,
            };

            assert_eq!(
                check(Path::new("/wt"), &in_use, false, None),
                Err(WorktreeRemovalRefusal::Blocked {
                    blockers: vec![workflow_blocker(7, status)]
                }),
                "{status:?}"
            );
        }
    }

    #[test]
    fn a_finished_or_cancelled_workflow_or_one_elsewhere_does_not_block() {
        let mut workflows: Vec<WorkflowUse> = [
            WorkflowStatus::Done,
            WorkflowStatus::Failed,
            WorkflowStatus::Cancelled,
        ]
        .into_iter()
        .map(|status| workflow(1, status, "/wt"))
        .collect();
        workflows.push(workflow(2, WorkflowStatus::Running, "/wt-other"));
        // A Workflow in a sub-directory is not a Workflow of the worktree.
        workflows.push(workflow(3, WorkflowStatus::Running, "/wt/src"));
        let in_use = WorktreeUse {
            terminals: Vec::new(),
            workflows,
            lock: None,
        };

        assert_eq!(
            check(Path::new("/wt"), &in_use, false, None),
            Ok(Removal::Plain)
        );
    }

    #[test]
    fn the_blockers_come_terminals_first_then_workflows_then_the_lock() {
        let in_use = WorktreeUse {
            terminals: vec![terminal("t1", "/wt", true)],
            workflows: vec![
                workflow(5, WorkflowStatus::Waiting, "/wt"),
                workflow(4, WorkflowStatus::Stopped, "/wt"),
            ],
            lock: Some(WorktreeLock {
                reason: Some("usb stick".to_string()),
            }),
        };

        assert_eq!(
            check(Path::new("/wt"), &in_use, false, None),
            Err(WorktreeRemovalRefusal::Blocked {
                blockers: vec![
                    WorktreeRemovalBlocker::Terminal {
                        terminal_id: "t1".to_string()
                    },
                    workflow_blocker(5, WorkflowStatus::Waiting),
                    workflow_blocker(4, WorkflowStatus::Stopped),
                    WorktreeRemovalBlocker::Locked {
                        reason: Some("usb stick".to_string())
                    },
                ]
            })
        );
    }

    #[test]
    fn a_locked_worktree_is_refused_with_or_without_a_reason() {
        for reason in [None, Some("on a usb stick".to_string())] {
            let in_use = WorktreeUse {
                lock: Some(WorktreeLock {
                    reason: reason.clone(),
                }),
                ..WorktreeUse::default()
            };

            assert_eq!(
                check(Path::new("/wt"), &in_use, false, None),
                Err(WorktreeRemovalRefusal::Blocked {
                    blockers: vec![WorktreeRemovalBlocker::Locked { reason }]
                })
            );
        }
    }

    fn lost(uncommitted_files: u32, unkept_commits: u32) -> Option<LostWork> {
        Some(LostWork {
            uncommitted_files,
            unkept_commits,
        })
    }

    fn busy() -> WorktreeUse {
        WorktreeUse {
            terminals: vec![terminal("t1", "/wt", true)],
            ..WorktreeUse::default()
        }
    }

    #[test]
    fn work_that_would_be_lost_is_refused_with_its_counts_when_nothing_blocks() {
        for (files, commits) in [(3, 0), (0, 2), (1, 1)] {
            assert_eq!(
                check(
                    Path::new("/wt"),
                    &WorktreeUse::default(),
                    false,
                    lost(files, commits)
                ),
                Err(WorktreeRemovalRefusal::Discardable {
                    uncommitted_files: files,
                    unkept_commits: commits
                })
            );
        }
    }

    #[test]
    fn nothing_to_lose_removes_the_worktree_without_force() {
        assert_eq!(
            check(Path::new("/wt"), &WorktreeUse::default(), false, lost(0, 0)),
            Ok(Removal::Plain)
        );
    }

    #[test]
    fn force_removes_with_force_whatever_the_counts() {
        for counts in [None, lost(0, 0), lost(4, 2)] {
            assert_eq!(
                check(Path::new("/wt"), &WorktreeUse::default(), true, counts),
                Ok(Removal::Forced)
            );
        }
    }

    #[test]
    fn a_blocker_wins_over_the_counts_with_or_without_force() {
        for force in [false, true] {
            assert_eq!(
                check(Path::new("/wt"), &busy(), force, lost(5, 5)),
                Err(blocked_by(&["t1"])),
                "force {force}"
            );
        }
    }

    #[test]
    fn the_counts_are_needed_only_when_nothing_blocks_and_force_is_false() {
        let wt = Path::new("/wt");
        assert!(needs_lost_work(wt, &WorktreeUse::default(), false));
        assert!(!needs_lost_work(wt, &WorktreeUse::default(), true));
        assert!(!needs_lost_work(wt, &busy(), false));
        assert!(!needs_lost_work(wt, &busy(), true));
    }

    fn run_git(dir: &Path, args: &[&str]) -> String {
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

    #[test]
    fn a_forced_removal_of_a_vanished_worktree_forgets_it_alone() {
        let repo = tempfile::TempDir::new().unwrap();
        let root = repo.path();
        run_git(root, &["init", "--quiet"]);
        run_git(root, &["config", "user.name", "Test"]);
        run_git(root, &["config", "user.email", "test@example.com"]);
        run_git(root, &["config", "commit.gpgsign", "false"]);
        run_git(
            root,
            &["commit", "--quiet", "--allow-empty", "-m", "initial"],
        );
        let elsewhere = tempfile::TempDir::new().unwrap();
        let gone = elsewhere.path().join("gone");
        let other = elsewhere.path().join("other");
        for (dir, branch) in [(&gone, "gone"), (&other, "other")] {
            run_git(
                root,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "-b",
                    branch,
                    dir.to_str().unwrap(),
                ],
            );
            std::fs::remove_dir_all(dir).unwrap();
        }
        let git = Git::new(std::env::var_os("PATH"));
        let data_root = elsewhere.path().join("data");

        let result = remove(
            &git,
            root,
            &gone,
            1,
            [&data_root, &data_root],
            Removal::Forced,
        );

        result.unwrap();
        let list = run_git(root, &["worktree", "list", "--porcelain"]);
        assert!(!list.contains("/gone\n"), "{list}");
        assert!(list.contains("/other\n"), "{list}");
    }

    // --- The Worktree cleanup (ADR 0061), on a temporary repository.

    struct Repo {
        _repo: tempfile::TempDir,
        _elsewhere: tempfile::TempDir,
        root: PathBuf,
        worktree: PathBuf,
        git: Git,
    }

    /// A repository with one commit and a Workflow worktree detached at it.
    fn repo_with_workflow_worktree() -> Repo {
        let repo = tempfile::TempDir::new().unwrap();
        let root = repo.path().to_path_buf();
        run_git(&root, &["init", "--quiet"]);
        run_git(&root, &["config", "user.name", "Test"]);
        run_git(&root, &["config", "user.email", "test@example.com"]);
        run_git(&root, &["config", "commit.gpgsign", "false"]);
        run_git(
            &root,
            &["commit", "--quiet", "--allow-empty", "-m", "initial"],
        );
        let elsewhere = tempfile::TempDir::new().unwrap();
        let project_dir = elsewhere.path().join("1");
        std::fs::create_dir_all(&project_dir).unwrap();
        let worktree = project_dir.join("20261101-aaaa");
        run_git(
            &root,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                worktree.to_str().unwrap(),
                "HEAD",
            ],
        );
        Repo {
            _repo: repo,
            _elsewhere: elsewhere,
            root,
            worktree,
            git: Git::new(std::env::var_os("PATH")),
        }
    }

    fn clean_up(repo: &Repo, in_use: &WorktreeUse) -> WorktreeCleanup {
        let mut in_use = in_use.clone();
        in_use.lock = repo.git.worktree_lock(&repo.root, &repo.worktree).unwrap();
        cleanup(&repo.git, &repo.root, &repo.worktree, &in_use)
    }

    #[test]
    fn cleanup_removes_a_worktree_with_nothing_to_lose_and_keeps_its_project_folder_tidy() {
        let repo = repo_with_workflow_worktree();

        let result = clean_up(&repo, &WorktreeUse::default());

        assert_eq!(result, WorktreeCleanup::Removed);
        assert!(!repo.worktree.exists());
        assert!(
            !repo.worktree.parent().unwrap().exists(),
            "the empty project folder goes too"
        );
    }

    #[test]
    fn cleanup_keeps_a_worktree_with_an_uncommitted_file() {
        let repo = repo_with_workflow_worktree();
        std::fs::write(repo.worktree.join("notes.txt"), "work").unwrap();

        let result = clean_up(&repo, &WorktreeUse::default());

        assert_eq!(
            result,
            WorktreeCleanup::Kept("1 uncommitted file(s)".to_string())
        );
        assert!(repo.worktree.exists());
    }

    #[test]
    fn cleanup_keeps_a_worktree_with_a_modified_tracked_file() {
        let repo = repo_with_workflow_worktree();
        std::fs::write(repo.root.join("a.txt"), "1").unwrap();
        run_git(&repo.root, &["add", "a.txt"]);
        run_git(&repo.root, &["commit", "--quiet", "-m", "a"]);
        let other = repo.worktree.parent().unwrap().join("other");
        run_git(
            &repo.root,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                other.to_str().unwrap(),
                "HEAD",
            ],
        );
        std::fs::write(other.join("a.txt"), "2").unwrap();

        let result = cleanup(&repo.git, &repo.root, &other, &WorktreeUse::default());

        assert_eq!(
            result,
            WorktreeCleanup::Kept("1 uncommitted file(s)".to_string())
        );
        assert!(other.exists());
    }

    #[test]
    fn cleanup_keeps_a_worktree_with_a_commit_no_branch_keeps() {
        let repo = repo_with_workflow_worktree();
        run_git(
            &repo.worktree,
            &["commit", "--quiet", "--allow-empty", "-m", "lonely"],
        );

        let result = clean_up(&repo, &WorktreeUse::default());

        assert_eq!(
            result,
            WorktreeCleanup::Kept("1 commit(s) no branch keeps".to_string())
        );
        assert!(repo.worktree.exists());
    }

    #[test]
    fn cleanup_removes_a_worktree_whose_commit_a_branch_keeps_and_keeps_that_branch() {
        let repo = repo_with_workflow_worktree();
        run_git(&repo.worktree, &["switch", "--quiet", "-c", "dev"]);
        run_git(
            &repo.worktree,
            &["commit", "--quiet", "--allow-empty", "-m", "work"],
        );

        let result = clean_up(&repo, &WorktreeUse::default());

        assert_eq!(result, WorktreeCleanup::Removed);
        let branches = run_git(&repo.root, &["branch", "--list", "dev"]);
        assert!(branches.contains("dev"), "{branches}");
    }

    #[test]
    fn cleanup_keeps_a_locked_worktree() {
        let repo = repo_with_workflow_worktree();
        run_git(
            &repo.root,
            &[
                "worktree",
                "lock",
                "--reason",
                "usb",
                repo.worktree.to_str().unwrap(),
            ],
        );

        let result = clean_up(&repo, &WorktreeUse::default());

        assert_eq!(
            result,
            WorktreeCleanup::Kept("it is locked (usb)".to_string())
        );
        assert!(repo.worktree.exists());
    }

    #[test]
    fn cleanup_keeps_a_worktree_a_running_terminal_uses() {
        let repo = repo_with_workflow_worktree();
        let in_use = WorktreeUse {
            terminals: vec![TerminalUse {
                terminal_id: "t1".to_string(),
                cwd: repo.worktree.join("sub"),
                running: true,
            }],
            ..WorktreeUse::default()
        };

        let result = clean_up(&repo, &in_use);

        assert_eq!(
            result,
            WorktreeCleanup::Kept("Terminal t1 is running in it".to_string())
        );
        assert!(repo.worktree.exists());
    }

    #[test]
    fn cleanup_keeps_a_worktree_another_workflow_in_progress_uses() {
        let repo = repo_with_workflow_worktree();
        let in_use = WorktreeUse {
            workflows: vec![WorkflowUse {
                workflow_id: 9,
                name: "review".to_string(),
                status: WorkflowStatus::Running,
                directory: repo.worktree.clone(),
            }],
            ..WorktreeUse::default()
        };

        let result = clean_up(&repo, &in_use);

        assert_eq!(
            result,
            WorktreeCleanup::Kept("Workflow #9 review is in progress in it".to_string())
        );
        assert!(repo.worktree.exists());
    }

    #[test]
    fn cleanup_records_a_git_error_as_kept_and_never_forces() {
        let repo = repo_with_workflow_worktree();
        let missing = repo.worktree.parent().unwrap().join("never-made");

        let result = cleanup(&repo.git, &repo.root, &missing, &WorktreeUse::default());

        let text = result.to_string();
        assert!(text.starts_with("kept: "), "{text}");
        assert!(!text.contains('\n'));
    }
}
