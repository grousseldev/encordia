//! The Worktree removal (milestone 6n, ADR 0041): the user asking vibetrace
//! to remove one of a project's worktrees with `git worktree remove`, run
//! from the project's root. The branch is kept. Which path may be removed is
//! the route's business: it only passes one taken from the project's list.

use std::path::{Path, PathBuf};

use serde::Serialize;
use vibetrace_core::execution::WorkflowStatus;

use crate::git::{Git, WorktreeLock};
use crate::worktree;

/// Why a removal is refused (the body of the route's `409`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum WorktreeRemovalRefusal {
    /// Never forced: the worktree is in use or locked.
    Blocked {
        blockers: Vec<WorktreeRemovalBlocker>,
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

/// Whether the worktree at `worktree` may be removed given what uses it:
/// `Ok` to remove it, else the refusal.
pub fn check(worktree: &Path, in_use: &WorktreeUse) -> Result<(), WorktreeRemovalRefusal> {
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
    if blockers.is_empty() {
        Ok(())
    } else {
        Err(WorktreeRemovalRefusal::Blocked { blockers })
    }
}

/// Removes the worktree `path` of the repository rooted at `root`, then the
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
) -> anyhow::Result<()> {
    git.remove_worktree(root, path)?;
    let project_id = project_id.to_string();
    if data_roots
        .iter()
        .any(|data_root| path.parent() == Some(data_root.join(&project_id).as_path()))
    {
        worktree::remove_empty_project_dir(path);
    }
    Ok(())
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
        assert_eq!(check(Path::new("/wt"), &WorktreeUse::default()), Ok(()));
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
            check(Path::new("/wt"), &in_use),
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

        assert_eq!(check(Path::new("/wt"), &in_use), Ok(()));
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
                check(Path::new("/wt"), &in_use),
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

        assert_eq!(check(Path::new("/wt"), &in_use), Ok(()));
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
            check(Path::new("/wt"), &in_use),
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
                check(Path::new("/wt"), &in_use),
                Err(WorktreeRemovalRefusal::Blocked {
                    blockers: vec![WorktreeRemovalBlocker::Locked { reason }]
                })
            );
        }
    }
}
