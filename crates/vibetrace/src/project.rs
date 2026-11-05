//! Project resolution (ticket #65): [`resolve`] takes a session's working
//! directory and returns the **Project** it belongs to (its root, and the
//! worktree name when the directory ran in a git worktree), by walking up
//! the filesystem to the nearest `.git`. It never runs `git`, so it has no
//! dependency on a `git` binary and no process per session during a full
//! index. Attached to sessions by the Archive (`archive::attach_session`,
//! spec #63).

use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::archive::SessionSummary;

/// A working directory resolved to its project: `root` is the git
/// repository's root (worktrees resolve to their main repository, a bare
/// repository's worktree to the bare repository itself), or the working
/// directory itself when it ran outside git. `worktree` is the worktree's
/// name (`.git/worktrees/<name>`) when the directory ran in one, `None`
/// otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub root: PathBuf,
    pub worktree: Option<String>,
}

impl Resolution {
    fn root_only(root: PathBuf) -> Self {
        Resolution {
            root,
            worktree: None,
        }
    }
}

/// Whether `root`, a Project's root, is a git repository and not a plain
/// directory: it holds a `.git` entry, or it is a bare repository itself
/// (what [`resolve`] gives for a bare repository's worktree).
pub fn has_repository(root: &Path) -> bool {
    root.join(".git").exists() || is_bare_repository(root)
}

/// Whether `root` is a bare repository: it holds `HEAD` and `objects/`.
fn is_bare_repository(root: &Path) -> bool {
    root.join("HEAD").is_file() && root.join("objects").is_dir()
}

/// Resolves `cwd` to its project. `cwd` is normalized lexically first
/// (`.`/`..` segments and trailing slashes removed, no symlink
/// resolution), and every path this function returns or reads is
/// normalized the same way.
///
/// Walks up from `cwd` to the first ancestor (`cwd` included) holding a
/// `.git` entry:
/// - a directory: that ancestor is the root, no worktree;
/// - a file (a worktree or a submodule's own `.git`): see
///   [`resolve_git_file`];
/// - neither (or an ancestor whose `.git` cannot be classified, e.g. a
///   permission error): kept walking up.
///
/// `cwd` missing or unreadable, or no `.git` up to the filesystem root,
/// falls back to `cwd` itself, no worktree, no error.
pub fn resolve(cwd: &Path) -> Resolution {
    let cwd = normalize(cwd);
    if std::fs::metadata(&cwd).is_err() {
        return Resolution::root_only(cwd);
    }
    let mut dir = cwd.as_path();
    loop {
        let git_entry = dir.join(".git");
        if let Ok(metadata) = std::fs::metadata(&git_entry) {
            if metadata.is_dir() {
                return Resolution::root_only(dir.to_path_buf());
            }
            if metadata.is_file() {
                return resolve_git_file(dir, &git_entry);
            }
        }
        match dir.parent() {
            Some(parent) => dir = parent,
            None => return Resolution::root_only(cwd),
        }
    }
}

/// The directory of the git worktree `cwd` ran in: the nearest ancestor
/// (`cwd` included, normalized like [`resolve`]) whose `.git` is a file
/// that [`resolve_git_file`] reads as a worktree's. `None` when that
/// nearest `.git` is a directory (the main checkout), a submodule's file,
/// or when there is none, which is also what a worktree directory that no
/// longer exists gives: a directory holding a `.git` entry exists by
/// construction, and a missing worktree's ancestors hold no such file.
pub fn worktree_dir(cwd: &Path) -> Option<PathBuf> {
    let mut dir = normalize(cwd);
    loop {
        let git_entry = dir.join(".git");
        if let Ok(metadata) = std::fs::metadata(&git_entry) {
            if metadata.is_dir() {
                return None;
            }
            if metadata.is_file() {
                return resolve_git_file(&dir, &git_entry).worktree.map(|_| dir);
            }
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// A worktree the repository's registry knows: `name` is its entry's
/// directory name (`.git/worktrees/<name>`), `dir` the directory the entry's
/// `gitdir` file points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredWorktree {
    pub name: String,
    pub dir: PathBuf,
}

/// The git dir of the repository whose root is `root`: its `.git` directory,
/// the directory its `.git` file names (`gitdir: <path>`, relative to `root`;
/// a submodule's own checkout), or `root` itself for a bare repository.
/// `None` for a plain directory and an unreadable or malformed `.git` file.
fn root_git_dir(root: &Path) -> Option<PathBuf> {
    let git_entry = root.join(".git");
    if let Ok(metadata) = std::fs::metadata(&git_entry) {
        if metadata.is_dir() {
            return Some(git_entry);
        }
        let content = std::fs::read_to_string(&git_entry).ok()?;
        let target = content
            .lines()
            .find_map(|line| line.strip_prefix("gitdir:"))
            .map(str::trim)
            .filter(|target| !target.is_empty())?;
        return Some(normalize_joined(root, target));
    }
    is_bare_repository(root).then(|| root.to_path_buf())
}

/// The worktrees registered by the repository at `root` (ADR 0029): one per
/// `worktrees/<name>/gitdir` file of its git dir ([`root_git_dir`]: a regular
/// repository, a bare one or a root whose `.git` is a file), read as files,
/// never through `git`. `locked` and `prunable` entries are listed like the
/// others; a directory that does not exist any more, an entry without a
/// readable or well-formed `gitdir` file, a git dir without `worktrees/` and
/// a plain directory give nothing, never an error.
pub fn registered_worktrees(root: &Path) -> Vec<RegisteredWorktree> {
    let Some(git_dir) = root_git_dir(root) else {
        return Vec::new();
    };
    let registry = git_dir.join("worktrees");
    let Ok(entries) = std::fs::read_dir(&registry) else {
        return Vec::new();
    };
    let mut worktrees = Vec::new();
    for entry in entries.flatten() {
        let entry_dir = entry.path();
        let Ok(content) = std::fs::read_to_string(entry_dir.join("gitdir")) else {
            continue;
        };
        // `gitdir` holds the path of the worktree's `.git` file, absolute or
        // relative to the entry.
        let git_file = normalize_joined(&entry_dir, content.trim_end_matches(['\r', '\n']));
        if git_file.file_name().is_none_or(|name| name != ".git") {
            continue;
        }
        let Some(dir) = git_file.parent() else {
            continue;
        };
        if !dir.is_dir() {
            continue;
        }
        worktrees.push(RegisteredWorktree {
            name: entry.file_name().to_string_lossy().into_owned(),
            dir: dir.to_path_buf(),
        });
    }
    worktrees
}

/// Resolves a `.git` file found in `dir` (its path is `git_file`):
/// reads its `gitdir: <path>` line (relative paths resolved against
/// `dir`) and, when the target directory holds a `commondir` file,
/// treats `dir` as a worktree (the worktree name is the target
/// directory's last segment); otherwise (a submodule, whose own
/// `gitdir` has no `commondir`) or when the `.git` file cannot be read
/// or parsed, `dir` is its own project root, no worktree — the nearest
/// repository wins.
fn resolve_git_file(dir: &Path, git_file: &Path) -> Resolution {
    let Ok(content) = std::fs::read_to_string(git_file) else {
        return Resolution::root_only(dir.to_path_buf());
    };
    let Some(target) = content
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|target| !target.is_empty())
    else {
        return Resolution::root_only(dir.to_path_buf());
    };
    let git_dir = normalize_joined(dir, target);

    let commondir_file = git_dir.join("commondir");
    let Ok(commondir_content) = std::fs::read_to_string(&commondir_file) else {
        // No `commondir`: a submodule, not a worktree. The nearest
        // repository (`dir`) is its own project.
        return Resolution::root_only(dir.to_path_buf());
    };
    let commondir = commondir_content.trim();
    let common_dir = normalize_joined(&git_dir, commondir);

    let root = if common_dir.file_name().is_some_and(|name| name == ".git") {
        common_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or(common_dir)
    } else {
        // A bare repository: it has no `.git` subdirectory, it is its
        // own git dir.
        common_dir
    };
    let worktree = git_dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());

    Resolution { root, worktree }
}

/// `target` resolved against `base` (absolute paths ignore `base`) and
/// normalized lexically.
fn normalize_joined(base: &Path, target: &str) -> PathBuf {
    let target = Path::new(target);
    if target.is_absolute() {
        normalize(target)
    } else {
        normalize(&base.join(target))
    }
}

/// Lexical normalization: `.` segments are dropped, `..` segments
/// consume the previous normal segment when there is one (otherwise
/// kept, for a relative path that walks above its starting point), and
/// a trailing slash never leaves a trailing empty segment. No
/// filesystem access, so no symlink is ever resolved.
fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match result.components().next_back() {
                Some(Component::Normal(_)) => {
                    result.pop();
                }
                _ => result.push(".."),
            },
            other => result.push(other.as_os_str()),
        }
    }
    result
}

/// A git worktree of a project: `name` is the worktree name stored for its
/// sessions, `path` the directory holding its `.git` file.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Worktree {
    pub name: String,
    pub path: String,
}

/// The directories a Terminal may run in besides the project root, the one
/// list of `ProjectDetail.worktrees`, "New session", the Run dialog, the
/// accepted `cwd` and the Repository section (ADR 0029): the worktrees the
/// project's sessions ran in (for each session attached with a worktree
/// name, the directory holding its worktree's `.git` file,
/// [`worktree_dir`], under the Archive's name), then those the
/// repository at `root` registers ([`registered_worktrees`], files
/// only, named after their registry entry) that no session gave. Only
/// directories that still exist, one entry per path, sorted by name (then
/// path). An Item worktree, anything under `item_worktrees` (ADR 0013), is
/// never one: vibetrace removes it once its item is merged. Paths come from
/// the repository and the Archive only. Reads the filesystem, so it runs in
/// `spawn_blocking`.
pub fn project_worktrees(
    root: Option<&Path>,
    sessions: &[SessionSummary],
    item_worktrees: &Path,
) -> Vec<Worktree> {
    let mut worktrees: Vec<Worktree> = Vec::new();
    // A Source records the physical directory it ran in.
    let physical_root = std::fs::canonicalize(item_worktrees).ok();
    let is_item_worktree = |dir: &Path| {
        dir.starts_with(item_worktrees)
            || physical_root
                .as_ref()
                .is_some_and(|root| dir.starts_with(root))
    };
    for session in sessions {
        let Some(name) = session
            .project
            .as_ref()
            .and_then(|project| project.worktree.clone())
        else {
            continue;
        };
        let Some(dir) = session
            .cwd
            .as_deref()
            .and_then(|cwd| worktree_dir(Path::new(cwd)))
        else {
            continue;
        };
        if is_item_worktree(&dir) {
            continue;
        }
        let path = dir.to_string_lossy().into_owned();
        if worktrees.iter().all(|known| known.path != path) {
            worktrees.push(Worktree { name, path });
        }
    }
    for registered in root.map(registered_worktrees).unwrap_or_default() {
        if is_item_worktree(&registered.dir) {
            continue;
        }
        let path = registered.dir.to_string_lossy().into_owned();
        if worktrees.iter().all(|known| known.path != path) {
            worktrees.push(Worktree {
                name: registered.name,
                path,
            });
        }
    }
    worktrees.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.path.cmp(&b.path)));
    worktrees
}

/// Whether `dir` is the project's root or one of its `worktrees` (the ones
/// [`project_worktrees`] lists), compared as exact paths: where a Terminal
/// or a Workflow may run.
pub fn is_allowed_dir(root: Option<&str>, worktrees: &[Worktree], dir: &Path) -> bool {
    root.into_iter()
        .chain(worktrees.iter().map(|worktree| worktree.path.as_str()))
        .any(|allowed| Path::new(allowed) == dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Creates a regular (non-bare) repository at `dir`: just its
    /// `.git` directory, enough for [`resolve`], which never reads its
    /// contents.
    fn init_repo(dir: &Path) {
        fs::create_dir_all(dir.join(".git")).unwrap();
    }

    /// Creates a worktree of the repository at `repo` (already
    /// initialized with [`init_repo`], possibly bare): the
    /// `.git/worktrees/<name>` directory with its `commondir` file, and
    /// the worktree directory itself with a `.git` file pointing at it.
    /// `repo_git_dir` is the repository's own git dir (`repo/.git` for
    /// a regular repository, `repo` itself for a bare one).
    fn add_worktree(repo_git_dir: &Path, worktree_dir: &Path, name: &str, absolute_gitdir: bool) {
        let wt_git_dir = repo_git_dir.join("worktrees").join(name);
        fs::create_dir_all(&wt_git_dir).unwrap();
        fs::write(wt_git_dir.join("commondir"), "../..\n").unwrap();

        fs::create_dir_all(worktree_dir).unwrap();
        let gitdir_target = if absolute_gitdir {
            wt_git_dir.to_string_lossy().into_owned()
        } else {
            // Every test puts `worktree_dir` and `repo_git_dir` under
            // the same parent directory: the relative `gitdir` is `..`
            // then `repo_git_dir`'s path from that shared parent.
            let shared_parent = worktree_dir.parent().unwrap();
            let from_shared = wt_git_dir.strip_prefix(shared_parent).unwrap();
            Path::new("..")
                .join(from_shared)
                .to_string_lossy()
                .into_owned()
        };
        fs::write(
            worktree_dir.join(".git"),
            format!("gitdir: {gitdir_target}\n"),
        )
        .unwrap();
    }

    #[test]
    fn a_repository_at_the_working_directory_resolves_to_itself() {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        init_repo(&repo);

        let resolution = resolve(&repo);

        assert_eq!(resolution.root, repo);
        assert_eq!(resolution.worktree, None);
    }

    #[test]
    fn a_subdirectory_of_a_repository_resolves_to_the_repository_s_root() {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let subdir = repo.join("src").join("nested");
        fs::create_dir_all(&subdir).unwrap();

        let resolution = resolve(&subdir);

        assert_eq!(resolution.root, repo);
        assert_eq!(resolution.worktree, None);
    }

    #[test]
    fn a_worktree_with_a_relative_gitdir_resolves_to_the_main_repository_and_its_name() {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let worktree = temp.path().join("repo-feature");
        add_worktree(&repo.join(".git"), &worktree, "feature", false);

        let resolution = resolve(&worktree);

        assert_eq!(resolution.root, repo);
        assert_eq!(resolution.worktree, Some("feature".to_string()));
    }

    #[test]
    fn a_worktree_with_an_absolute_gitdir_resolves_the_same_way() {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let worktree = temp.path().join("repo-feature");
        add_worktree(&repo.join(".git"), &worktree, "feature", true);

        let resolution = resolve(&worktree);

        assert_eq!(resolution.root, repo);
        assert_eq!(resolution.worktree, Some("feature".to_string()));
    }

    #[test]
    fn a_worktree_of_a_bare_repository_resolves_to_the_bare_repository_itself() {
        let temp = tempfile::TempDir::new().unwrap();
        // A bare repository has no `.git` subdirectory: the directory
        // itself is the git dir.
        let bare = temp.path().join("bare.git");
        fs::create_dir_all(&bare).unwrap();
        let worktree = temp.path().join("bare-feature");
        add_worktree(&bare, &worktree, "feature", true);

        let resolution = resolve(&worktree);

        assert_eq!(resolution.root, bare);
        assert_eq!(resolution.worktree, Some("feature".to_string()));
    }

    #[test]
    fn a_submodule_resolves_to_its_own_directory_not_the_parent_repository_s() {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let submodule = repo.join("lib");
        fs::create_dir_all(&submodule).unwrap();
        // The submodule's real git dir, inside the parent's `.git`, has
        // no `commondir`: it is not a worktree.
        let submodule_git_dir = repo.join(".git").join("modules").join("lib");
        fs::create_dir_all(&submodule_git_dir).unwrap();
        fs::write(submodule.join(".git"), "gitdir: ../.git/modules/lib\n").unwrap();

        let resolution = resolve(&submodule);

        assert_eq!(resolution.root, submodule);
        assert_eq!(resolution.worktree, None);
    }

    #[test]
    fn a_repository_nested_inside_another_resolves_to_the_nearest_one() {
        let temp = tempfile::TempDir::new().unwrap();
        let outer = temp.path().join("outer");
        init_repo(&outer);
        let inner = outer.join("vendor").join("inner");
        init_repo(&inner);
        let deep = inner.join("src");
        fs::create_dir_all(&deep).unwrap();

        let resolution = resolve(&deep);

        assert_eq!(resolution.root, inner);
        assert_eq!(resolution.worktree, None);
    }

    #[test]
    fn a_malformed_git_file_falls_back_to_the_directory_holding_it() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("repo");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".git"), "not a gitdir line\n").unwrap();

        let resolution = resolve(&dir);

        assert_eq!(resolution.root, dir);
        assert_eq!(resolution.worktree, None);
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_git_file_falls_back_to_the_directory_holding_it() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("repo");
        fs::create_dir_all(&dir).unwrap();
        let git_file = dir.join(".git");
        fs::write(&git_file, "gitdir: /somewhere\n").unwrap();
        fs::set_permissions(&git_file, fs::Permissions::from_mode(0o000)).unwrap();

        let resolution = resolve(&dir);

        fs::set_permissions(&git_file, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(resolution.root, dir);
        assert_eq!(resolution.worktree, None);
    }

    #[test]
    fn no_git_up_to_the_filesystem_root_falls_back_to_the_working_directory_itself() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("plain").join("dir");
        fs::create_dir_all(&dir).unwrap();

        let resolution = resolve(&dir);

        assert_eq!(resolution.root, dir);
        assert_eq!(resolution.worktree, None);
    }

    #[test]
    fn a_missing_working_directory_falls_back_to_itself_no_error() {
        let temp = tempfile::TempDir::new().unwrap();
        let missing = temp.path().join("does-not-exist").join("deeper");

        let resolution = resolve(&missing);

        assert_eq!(resolution.root, missing);
        assert_eq!(resolution.worktree, None);
    }

    #[test]
    fn paths_are_normalized_lexically_dot_dot_and_trailing_slash() {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let subdir = repo.join("src");
        fs::create_dir_all(&subdir).unwrap();

        // `src/../src/` normalizes to `src`, and the repository root
        // itself is found unchanged.
        let messy = repo.join("src").join("..").join("src").join("");

        let resolution = resolve(&messy);

        assert_eq!(resolution.root, repo);
        assert_eq!(resolution.worktree, None);

        // A directory with no `.git` anywhere above it (unlike `repo`)
        // returns its own normalized path, `.` segment and trailing
        // slash removed, not the messy input.
        let plain = temp.path().join("plain");
        fs::create_dir_all(&plain).unwrap();
        let messy_plain = temp.path().join("plain").join(".").join("");

        let plain_resolution = resolve(&messy_plain);

        assert_eq!(plain_resolution.root, plain);
        assert_eq!(plain_resolution.worktree, None);
    }
}
