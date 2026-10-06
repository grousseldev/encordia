//! The local repository's branch and sync status, for the front's header:
//! `git status --porcelain=v2 --branch` run in the directory `serve` was
//! started from. [`parse`] is pure; [`read`] is the only code that runs git.

use std::path::Path;
use std::process::Command;

use serde::Serialize;

/// Where the repository stands: `branch` is `None` when HEAD is detached,
/// `upstream` is `None` when the branch tracks nothing (`ahead` and
/// `behind` are then 0), `dirty` is true when any file is modified,
/// staged or untracked.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RepoStatus {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub dirty: bool,
}

/// Runs git in `dir`; `None` when `dir` is not in a repository or git
/// cannot run.
pub fn read(dir: &Path) -> Option<RepoStatus> {
    let output = Command::new("git")
        .args(["status", "--porcelain=v2", "--branch"])
        .current_dir(dir)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(parse(&String::from_utf8_lossy(&output.stdout)))
}

/// Reads the `# branch.*` header lines of `git status --porcelain=v2
/// --branch`; any other line is a changed file.
pub fn parse(output: &str) -> RepoStatus {
    let mut status = RepoStatus {
        branch: None,
        upstream: None,
        ahead: 0,
        behind: 0,
        dirty: false,
    };
    for line in output.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            if head != "(detached)" {
                status.branch = Some(head.to_string());
            }
        } else if let Some(upstream) = line.strip_prefix("# branch.upstream ") {
            status.upstream = Some(upstream.to_string());
        } else if let Some(counts) = line.strip_prefix("# branch.ab ") {
            let mut parts = counts.split_whitespace();
            status.ahead = count(parts.next(), '+');
            status.behind = count(parts.next(), '-');
        } else if !line.starts_with('#') && !line.is_empty() {
            status.dirty = true;
        }
    }
    status
}

fn count(part: Option<&str>, sign: char) -> u32 {
    part.and_then(|p| p.strip_prefix(sign))
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ahead_and_behind() {
        let status = parse(
            "# branch.oid abc\n# branch.head feat\n# branch.upstream origin/feat\n# branch.ab +2 -3\n",
        );
        assert_eq!(status.branch.as_deref(), Some("feat"));
        assert_eq!(status.upstream.as_deref(), Some("origin/feat"));
        assert_eq!((status.ahead, status.behind, status.dirty), (2, 3, false));
    }

    #[test]
    fn no_upstream_and_dirty() {
        let status = parse(
            "# branch.oid abc\n# branch.head main\n1 .M N... 100644 100644 100644 a b f.rs\n",
        );
        assert_eq!(status.upstream, None);
        assert_eq!((status.ahead, status.behind, status.dirty), (0, 0, true));
    }

    #[test]
    fn detached_head_has_no_branch() {
        let status = parse("# branch.oid abc\n# branch.head (detached)\n");
        assert_eq!(status.branch, None);
    }
}
