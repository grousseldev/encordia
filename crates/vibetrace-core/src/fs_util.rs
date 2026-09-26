//! Small filesystem helpers shared by the source adapters.

use std::fs;
use std::path::{Path, PathBuf};

use crate::source::SourceError;

/// Every entry directly inside `dir` (files and directories), unsorted.
pub(crate) fn read_dir(dir: &Path) -> Result<Vec<PathBuf>, SourceError> {
    let io_error = |source| SourceError::Io {
        path: dir.to_path_buf(),
        source,
    };
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).map_err(io_error)? {
        paths.push(entry.map_err(io_error)?.path());
    }
    Ok(paths)
}

/// File name without its last extension, as an owned `String`
/// (`a/b/agent-x.jsonl` → `agent-x`).
pub(crate) fn file_stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
