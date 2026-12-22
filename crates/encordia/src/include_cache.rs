//! The Include cache (spec #651, ADR 0066 and 0067): one bare clone per
//! Shared repository, keyed by a hash of its URL as written, and one
//! extraction per commit, under `<data dir>/encordia/includes/`. Encordia
//! fetches only when asked to ([`IncludeCache::fetch`]): every read
//! ([`IncludeCache::cached_commit`], [`IncludeCache::extraction`]) stays on
//! the disk.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Result, anyhow, bail};

use crate::git::Git;

/// The cache under `root`, whose git calls go through `git`.
#[derive(Debug, Clone)]
pub struct IncludeCache {
    root: PathBuf,
    git: Git,
}

impl IncludeCache {
    pub fn new(root: PathBuf, git: Git) -> IncludeCache {
        IncludeCache {
            root,
            git: git.never_prompting(),
        }
    }

    /// The directory of a Shared repository: `<root>/<hash of the URL>`.
    fn repository_dir(&self, repository: &str) -> PathBuf {
        self.root.join(url_hash(repository))
    }

    fn git_dir(&self, repository: &str) -> PathBuf {
        self.repository_dir(repository).join("repo.git")
    }

    /// The read-only extraction of `commit` of `repository`; it exists once
    /// [`IncludeCache::fetch`] gave that commit.
    pub fn extraction(&self, repository: &str, commit: &str) -> PathBuf {
        self.repository_dir(repository)
            .join("extractions")
            .join(commit)
    }

    /// The commit `reference` of `repository` resolves to in the cache, with
    /// its extraction present: `None` when it was never fetched. Never
    /// touches the network.
    pub fn cached_commit(&self, repository: &str, reference: &str) -> Option<String> {
        let git_dir = self.git_dir(repository);
        if !git_dir.is_dir() {
            return None;
        }
        let commit = self.git.rev_parse_commit(&git_dir, reference).ok()??;
        self.extraction(repository, &commit)
            .is_dir()
            .then_some(commit)
    }

    /// Fetches `repository` into the cache, resolves `reference` and extracts
    /// that commit: the Include commit. The error is git's message.
    pub fn fetch(&self, repository: &str, reference: &str) -> Result<String> {
        let git_dir = self.git_dir(repository);
        if !git_dir.is_dir() {
            self.git.init_bare(&git_dir)?;
        }
        self.git.fetch_all(&git_dir, repository)?;
        let commit = self
            .git
            .rev_parse_commit(&git_dir, reference)?
            .ok_or_else(|| anyhow!("ref {reference} not found in {repository}"))?;
        self.extract(repository, &commit)?;
        Ok(commit)
    }

    /// The Include commit a launch uses for `reference` (ADR 0066): a branch
    /// is fetched first, so that the Workflow runs its latest texts; a tag
    /// or a SHA already in the cache is not (no network). A failed fetch is
    /// an error with git's message, never a fall back on an older commit.
    pub fn resolve(&self, repository: &str, reference: &str) -> Result<String> {
        let git_dir = self.git_dir(repository);
        let is_branch = git_dir.is_dir() && self.git.branch_exists(&git_dir, reference);
        if !is_branch && let Some(commit) = self.cached_commit(repository, reference) {
            return Ok(commit);
        }
        self.fetch(repository, reference)
    }

    /// Makes sure the extraction of the frozen `commit` is in the cache, for
    /// a Retry or a Resume: it fetches only when the extraction is missing.
    pub fn ensure_commit(&self, repository: &str, commit: &str) -> Result<()> {
        if self.extraction(repository, commit).is_dir() {
            return Ok(());
        }
        let found = self.fetch(repository, commit)?;
        if found == commit {
            Ok(())
        } else {
            bail!("commit {commit} not found in {repository}")
        }
    }

    /// Extracts `commit` unless it already is, through a temporary
    /// directory renamed into place so that a reader never sees half of it.
    fn extract(&self, repository: &str, commit: &str) -> Result<()> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let target = self.extraction(repository, commit);
        if target.is_dir() {
            return Ok(());
        }
        let parent = target.parent().ok_or_else(|| anyhow!("no parent"))?;
        fs::create_dir_all(parent)?;
        let suffix = format!(
            "{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let tar = parent.join(format!(".tmp-{suffix}.tar"));
        let staging = parent.join(format!(".tmp-{suffix}"));
        let result = self.extract_into(repository, commit, &tar, &staging);
        let _ = fs::remove_file(&tar);
        match result.and_then(|()| {
            make_read_only(&staging)?;
            Ok(fs::rename(&staging, &target)?)
        }) {
            Ok(()) => Ok(()),
            // Another fetch extracted the same commit meanwhile.
            Err(_) if target.is_dir() => {
                let _ = fs::remove_dir_all(&staging);
                Ok(())
            }
            Err(err) => {
                let _ = fs::remove_dir_all(&staging);
                Err(err)
            }
        }
    }

    fn extract_into(
        &self,
        repository: &str,
        commit: &str,
        tar: &Path,
        staging: &Path,
    ) -> Result<()> {
        self.git.archive(&self.git_dir(repository), commit, tar)?;
        fs::create_dir_all(staging)?;
        let output = Command::new("tar")
            .arg("-xf")
            .arg(tar)
            .arg("-C")
            .arg(staging)
            .output()?;
        if !output.status.success() {
            bail!("tar: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(())
    }
}

/// Removes the write bits of every file under `dir`. Directories stay
/// writable, so that the cache can still be deleted.
fn make_read_only(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            make_read_only(&entry.path())?;
        } else if file_type.is_file() {
            let mode = entry.metadata()?.permissions().mode();
            fs::set_permissions(entry.path(), fs::Permissions::from_mode(mode & !0o222))?;
        }
    }
    Ok(())
}

/// FNV-1a 64 of the URL as written, in 16 hex digits: stable across
/// versions and toolchains, so two projects that include the same
/// repository share its entry.
fn url_hash(url: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in url.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A git repository in a temporary directory with the files of
    /// `commits`, one commit per entry, reached over `file://`.
    pub(crate) struct SharedRepo {
        pub dir: tempfile::TempDir,
    }

    impl SharedRepo {
        pub fn new() -> SharedRepo {
            let repo = SharedRepo {
                dir: tempfile::tempdir().unwrap(),
            };
            repo.git(&["init", "--quiet", "--initial-branch=main"]);
            repo
        }

        pub fn url(&self) -> String {
            format!("file://{}", self.dir.path().display())
        }

        pub fn git(&self, args: &[&str]) -> String {
            let output = Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.com",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(self.dir.path())
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}: {output:?}");
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }

        /// Writes `path` and commits it: the new commit's sha.
        pub fn commit(&self, path: &str, text: &str) -> String {
            let file = self.dir.path().join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
            self.git(&["add", "."]);
            self.git(&["commit", "--quiet", "-m", path]);
            self.git(&["rev-parse", "HEAD"])
        }
    }

    fn cache(temp: &Path) -> IncludeCache {
        IncludeCache::new(temp.join("includes"), Git::new(std::env::var_os("PATH")))
    }

    #[test]
    fn nothing_is_cached_before_a_fetch() {
        let shared = SharedRepo::new();
        shared.commit("a.txt", "one");
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());

        assert_eq!(cache.cached_commit(&shared.url(), "main"), None);
    }

    #[test]
    fn a_fetch_gives_the_commit_of_a_branch_and_extracts_it_read_only() {
        let shared = SharedRepo::new();
        let first = shared.commit("skills/s/SKILL.md", "skill text");
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());

        let commit = cache.fetch(&shared.url(), "main").unwrap();

        assert_eq!(commit, first);
        assert_eq!(
            cache.cached_commit(&shared.url(), "main"),
            Some(first.clone())
        );
        let file = cache
            .extraction(&shared.url(), &first)
            .join("skills/s/SKILL.md");
        assert_eq!(fs::read_to_string(&file).unwrap(), "skill text");
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o222, 0);
    }

    #[test]
    fn a_new_commit_is_seen_only_after_the_next_fetch() {
        let shared = SharedRepo::new();
        let first = shared.commit("a.txt", "one");
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());
        cache.fetch(&shared.url(), "main").unwrap();
        let second = shared.commit("a.txt", "two");

        assert_eq!(
            cache.cached_commit(&shared.url(), "main"),
            Some(first.clone())
        );
        assert_eq!(cache.fetch(&shared.url(), "main").unwrap(), second);
        assert_eq!(cache.cached_commit(&shared.url(), "main"), Some(second));
        // The first commit stays extracted, for a Retry.
        assert!(cache.extraction(&shared.url(), &first).is_dir());
    }

    #[test]
    fn a_tag_and_a_sha_are_resolved_in_the_cache() {
        let shared = SharedRepo::new();
        let first = shared.commit("a.txt", "one");
        shared.git(&["tag", "v1"]);
        shared.commit("a.txt", "two");
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());

        assert_eq!(cache.fetch(&shared.url(), "v1").unwrap(), first);
        assert_eq!(cache.fetch(&shared.url(), &first).unwrap(), first);
    }

    #[test]
    fn an_unknown_ref_or_repository_is_an_error_with_git_s_message() {
        let shared = SharedRepo::new();
        shared.commit("a.txt", "one");
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());

        let unknown_ref = cache.fetch(&shared.url(), "nope").unwrap_err().to_string();
        assert!(unknown_ref.contains("nope"), "{unknown_ref}");
        let missing = cache
            .fetch(&format!("file://{}/missing", temp.path().display()), "main")
            .unwrap_err()
            .to_string();
        assert!(!missing.is_empty());
    }

    #[test]
    fn a_launch_fetches_a_branch_but_not_a_tag_or_a_sha_already_cached() {
        let shared = SharedRepo::new();
        let first = shared.commit("a.txt", "one");
        shared.git(&["tag", "v1"]);
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());
        assert_eq!(cache.resolve(&shared.url(), "main").unwrap(), first);
        assert_eq!(cache.resolve(&shared.url(), "v1").unwrap(), first);
        let second = shared.commit("a.txt", "two");
        shared.git(&["tag", "-f", "v1"]);

        assert_eq!(
            cache.resolve(&shared.url(), "v1").unwrap(),
            first,
            "no fetch"
        );
        assert_eq!(
            cache.resolve(&shared.url(), &first).unwrap(),
            first,
            "no fetch"
        );
        assert_eq!(
            cache.resolve(&shared.url(), "main").unwrap(),
            second,
            "fetched"
        );
    }

    #[test]
    fn a_failed_fetch_at_launch_is_not_hidden_by_an_older_cached_commit() {
        let shared = SharedRepo::new();
        shared.commit("a.txt", "one");
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());
        cache.resolve(&shared.url(), "main").unwrap();
        fs::remove_dir_all(shared.dir.path().join(".git")).unwrap();

        assert!(cache.resolve(&shared.url(), "main").is_err());
    }

    #[test]
    fn a_frozen_commit_is_fetched_only_when_its_extraction_is_missing() {
        let shared = SharedRepo::new();
        let first = shared.commit("a.txt", "one");
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());
        cache.fetch(&shared.url(), "main").unwrap();
        fs::remove_dir_all(shared.dir.path().join(".git")).unwrap();
        cache.ensure_commit(&shared.url(), &first).unwrap();

        let lost = cache.extraction(&shared.url(), &first);
        make_writable(&lost);
        fs::remove_dir_all(&lost).unwrap();
        assert!(cache.ensure_commit(&shared.url(), &first).is_err());
    }

    fn make_writable(dir: &Path) {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                make_writable(&path);
            }
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode | 0o700)).unwrap();
        }
    }

    /// A `git` that logs the `GIT_TERMINAL_PROMPT` and the arguments of each
    /// call, then runs the real one. Gives its directory, to put first on a
    /// `PATH`, and the log.
    fn recording_git(temp: &Path) -> (PathBuf, PathBuf) {
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("git"))
            .find(|path| path.is_file())
            .unwrap();
        let bin = temp.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let log = temp.join("git-calls.log");
        let script = bin.join("git");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\necho \"prompt=${{GIT_TERMINAL_PROMPT-unset}} $*\" >> '{}'\nexec '{}' \"$@\"\n",
                log.display(),
                real.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        (bin, log)
    }

    #[test]
    fn no_git_call_of_the_cache_may_ask_for_credentials() {
        let shared = SharedRepo::new();
        shared.commit("a.txt", "one");
        shared.git(&["tag", "v1"]);
        let temp = tempfile::tempdir().unwrap();
        let (bin, log) = recording_git(temp.path());
        let path = std::env::join_paths(
            std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let cache = IncludeCache::new(temp.path().join("includes"), Git::new(Some(path)));

        cache.fetch(&shared.url(), "main").unwrap();
        cache.resolve(&shared.url(), "main").unwrap();
        cache.resolve(&shared.url(), "v1").unwrap();
        cache.cached_commit(&shared.url(), "main");

        let calls = fs::read_to_string(&log).unwrap();
        for subcommand in ["init", "fetch", "rev-parse", "archive"] {
            assert!(
                calls.lines().any(|line| line.contains(subcommand)),
                "no {subcommand} call in {calls}"
            );
        }
        for line in calls.lines() {
            assert!(line.starts_with("prompt=0 "), "{line}");
        }
    }

    #[test]
    fn two_urls_have_two_entries_and_the_same_url_shares_one() {
        assert_ne!(url_hash("file:///a"), url_hash("file:///b"));
        assert_eq!(url_hash("file:///a"), url_hash("file:///a"));
        assert_eq!(url_hash("file:///a").len(), 16);
    }
}
