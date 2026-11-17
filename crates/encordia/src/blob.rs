//! The content of a blob of a diff, for the Markdown preview (ADR 0033,
//! spec #338): read by its id with `git cat-file blob` in a directory the
//! Archive gave, on each request, never stored. A blob that cannot be given
//! is a reason, never an error.

use std::path::Path;

use anyhow::{Result, bail};

use crate::git::Git;

/// The text of the blob `sha` (as [`is_blob_id`] checks) in the repository
/// `dir` is in. An error, whose message is the reason there is no content,
/// when the directory is gone, `git` is not on the `PATH`, the directory is
/// not in a git working tree, or the blob cannot be read (`Git::read_blob`).
/// Runs `git`: call it off the async runtime.
pub fn read(git: &Git, dir: &Path, sha: &str) -> Result<String> {
    if !dir.is_dir() {
        bail!("directory {} does not exist", dir.display());
    }
    if !git.is_available() {
        bail!("git was not found on the PATH");
    }
    // One budget for every git command of the read.
    let budget = git.read_budget();
    if !git.read_is_work_tree(dir, &budget)? {
        bail!("not a git working tree");
    }
    git.read_blob(dir, sha, &budget)
}

/// Whether `sha` can name a blob: 4 to 64 hexadecimal characters, so never
/// a path, a ref or an option. 4 is git's shortest abbreviation: a user's
/// `core.abbrev` reaches the `index` line of the fixed diff command.
pub fn is_blob_id(sha: &str) -> bool {
    (4..=64).contains(&sha.len()) && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
}
