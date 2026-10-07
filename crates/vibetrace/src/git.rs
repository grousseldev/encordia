//! The user's `git` CLI (ADR 0013): the `git` found on a `PATH`, run with
//! one value per argument, never through a shell, its output and stderr
//! captured. A non-zero exit is an error carrying git's stderr.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, anyhow, bail};

use crate::terminal::find_program;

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
