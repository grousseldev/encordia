//! The shapes of a directory's Repository status and the parsing of git's
//! status output (milestone 6f, spec #191, ADR 0015). Pure: text in, values
//! out, no git and no disk, on the precedent of [`crate::diff`].

use serde::Serialize;

/// Which kind of Uncommitted file a path is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum UncommittedKind {
    Staged,
    Modified,
    Untracked,
    Conflicted,
}

/// A file no commit has recorded yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct UncommittedFile {
    /// As git wrote it (the new path of a rename), non-ASCII included.
    pub path: String,
    pub kind: UncommittedKind,
}

/// Where `HEAD` points.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Head {
    /// The branch name; null for a detached `HEAD`.
    pub branch: Option<String>,
    /// The commit's full sha; null for an unborn `HEAD` (no commit yet).
    pub sha: Option<String>,
}

/// A git operation left unfinished in a directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum GitOperation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    Bisect,
}

/// The commit `HEAD` points to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct LastCommit {
    /// The full sha.
    pub sha: String,
    pub subject: String,
}

/// How far a branch is from the upstream it tracks, as of the repository's
/// last fetch: git compares with the local remote-tracking ref.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Upstream {
    /// The short name of the upstream, e.g. `origin/feat`.
    #[serde(rename = "ref")]
    #[ts(rename = "ref")]
    pub reference: String,
    /// The upstream is configured but its ref no longer exists.
    pub gone: bool,
    /// Commits the branch has that the upstream has not; null for a gone
    /// upstream and for an unborn `HEAD`.
    pub ahead: Option<u32>,
    /// Commits the upstream has that the branch has not; null as `ahead`.
    pub behind: Option<u32>,
}

/// How far `HEAD` is from the **Default branch**, as of the repository's
/// last fetch: `origin/HEAD`, else `origin/main`, else `origin/master`,
/// compared as the local remote-tracking ref.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DefaultBranch {
    /// The short name of the Default branch, e.g. `origin/main`.
    #[serde(rename = "ref")]
    #[ts(rename = "ref")]
    pub reference: String,
    /// Commits `HEAD` has that the Default branch has not.
    pub ahead: u32,
    /// Commits the Default branch has that `HEAD` has not.
    pub behind: u32,
}

/// Reads the output of `git rev-list --left-right --count HEAD...<ref>`:
/// `<ahead>\t<behind>`. Anything else is `None`.
pub fn parse_counts(output: &str) -> Option<(u32, u32)> {
    let (ahead, behind) = output.trim_end_matches('\n').split_once('\t')?;
    Some((ahead.parse().ok()?, behind.parse().ok()?))
}

/// What `git status --porcelain=v2 --branch -z --untracked-files=normal`
/// reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusReport {
    pub head: Head,
    /// Null for a detached `HEAD` and for a branch that tracks nothing.
    pub upstream: Option<Upstream>,
    /// In git's order, a file both staged and modified giving two entries.
    pub files: Vec<UncommittedFile>,
}

/// The `# branch.upstream` and `# branch.ab` lines, until the whole output
/// is read.
#[derive(Default)]
struct Tracking {
    reference: Option<String>,
    /// Whether a `# branch.ab` line was there (git omits it for a gone
    /// upstream), and the counts it held.
    ab_line: bool,
    counts: Option<(u32, u32)>,
}

/// Reads the output of `git status --porcelain=v2 --branch -z
/// --untracked-files=normal`. Tolerant: a line it does not know is ignored,
/// and an empty output is a clean directory.
pub fn parse_status(output: &str) -> StatusReport {
    let mut report = StatusReport::default();
    let mut tracking = Tracking::default();
    let mut records = output.split('\0');
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix("# ") {
            read_header(header, &mut report.head, &mut tracking);
        } else if record.starts_with("2 ") {
            // A rename or a copy: the next record is its original path.
            records.next();
            read_changed(record, 10, &mut report.files);
        } else if record.starts_with("1 ") {
            read_changed(record, 9, &mut report.files);
        } else if let Some(rest) = record.strip_prefix("u ") {
            // `u <XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>`
            if let Some(path) = rest.splitn(10, ' ').nth(9) {
                report.files.push(UncommittedFile {
                    path: path.to_string(),
                    kind: UncommittedKind::Conflicted,
                });
            }
        } else if let Some(path) = record.strip_prefix("? ") {
            report.files.push(UncommittedFile {
                path: path.to_string(),
                kind: UncommittedKind::Untracked,
            });
        }
    }
    // A detached `HEAD` tracks nothing; an unborn one has no commit to count
    // from; git omits the counts when the upstream ref no longer exists.
    if let (Some(_), Some(reference)) = (&report.head.branch, tracking.reference) {
        let unborn = report.head.sha.is_none();
        report.upstream = Some(Upstream {
            reference,
            gone: !unborn && !tracking.ab_line,
            ahead: tracking.counts.map(|(ahead, _)| ahead),
            behind: tracking.counts.map(|(_, behind)| behind),
        });
    }
    report
}

/// A `# branch.oid <sha>|(initial)`, `# branch.head <name>|(detached)`,
/// `# branch.upstream <ref>` or `# branch.ab +<A> -<B>` line, without its
/// `# `; any other header is ignored.
fn read_header(header: &str, head: &mut Head, tracking: &mut Tracking) {
    if let Some(oid) = header.strip_prefix("branch.oid ") {
        head.sha = (oid != "(initial)").then(|| oid.to_string());
    } else if let Some(name) = header.strip_prefix("branch.head ") {
        head.branch = (name != "(detached)").then(|| name.to_string());
    } else if let Some(reference) = header.strip_prefix("branch.upstream ") {
        tracking.reference = Some(reference.to_string());
    } else if let Some(counts) = header.strip_prefix("branch.ab ") {
        tracking.ab_line = true;
        tracking.counts = counts
            .split_once(" -")
            .and_then(|(ahead, behind)| Some((ahead.strip_prefix('+')?, behind)))
            .and_then(|(ahead, behind)| Some((ahead.parse().ok()?, behind.parse().ok()?)));
    }
}

/// An ordinary (`1 <XY> …`) or renamed (`2 <XY> …`) entry, whose path is
/// its `fields`-th space-separated field: its staged and its modified
/// halves, each when the `XY` letter is not `.`.
fn read_changed(record: &str, fields: usize, files: &mut Vec<UncommittedFile>) {
    let parts: Vec<&str> = record.splitn(fields, ' ').collect();
    if parts.len() != fields {
        return;
    }
    let (xy, path) = (parts[1], parts[fields - 1]);
    let mut letters = xy.chars();
    for (letter, kind) in [
        (letters.next(), UncommittedKind::Staged),
        (letters.next(), UncommittedKind::Modified),
    ] {
        if letter.is_some_and(|letter| letter != '.') {
            files.push(UncommittedFile {
                path: path.to_string(),
                kind,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, kind: UncommittedKind) -> UncommittedFile {
        UncommittedFile {
            path: path.to_string(),
            kind,
        }
    }

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    /// The `-z` form: every line ends with a NUL.
    fn z(lines: &[&str]) -> String {
        lines.iter().map(|line| format!("{line}\0")).collect()
    }

    #[test]
    fn a_branch_head_gives_its_name_and_sha() {
        let output = z(&[
            &format!("# branch.oid {SHA}"),
            "# branch.head feat/x",
            "# branch.upstream origin/feat/x",
            "# branch.ab +2 -1",
        ]);

        let report = parse_status(&output);

        assert_eq!(report.head.branch.as_deref(), Some("feat/x"));
        assert_eq!(report.head.sha.as_deref(), Some(SHA));
        assert_eq!(report.files, []);
    }

    #[test]
    fn a_detached_head_has_a_sha_and_no_branch() {
        let output = z(&[&format!("# branch.oid {SHA}"), "# branch.head (detached)"]);

        let report = parse_status(&output);

        assert_eq!(report.head.branch, None);
        assert_eq!(report.head.sha.as_deref(), Some(SHA));
    }

    #[test]
    fn an_unborn_head_has_a_branch_and_no_sha() {
        let output = z(&["# branch.oid (initial)", "# branch.head main"]);

        let report = parse_status(&output);

        assert_eq!(report.head.branch.as_deref(), Some("main"));
        assert_eq!(report.head.sha, None);
    }

    #[test]
    fn each_kind_of_entry_gives_its_uncommitted_file_in_gits_order() {
        let output = z(&[
            "# branch.oid (initial)",
            "# branch.head main",
            "1 A. N... 000000 100644 100644 0000000000000000000000000000000000000000 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 added.txt",
            "1 .M N... 100644 100644 100644 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 src/edited.rs",
            "u UU N... 100644 100644 100644 100644 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 clash.txt",
            "? notes.txt",
            "? generated/",
        ]);

        let report = parse_status(&output);

        assert_eq!(
            report.files,
            [
                file("added.txt", UncommittedKind::Staged),
                file("src/edited.rs", UncommittedKind::Modified),
                file("clash.txt", UncommittedKind::Conflicted),
                file("notes.txt", UncommittedKind::Untracked),
                file("generated/", UncommittedKind::Untracked),
            ]
        );
    }

    #[test]
    fn a_file_both_staged_and_modified_gives_two_entries() {
        let output = z(&[
            "1 MM N... 100644 100644 100644 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 both.rs",
        ]);

        let report = parse_status(&output);

        assert_eq!(
            report.files,
            [
                file("both.rs", UncommittedKind::Staged),
                file("both.rs", UncommittedKind::Modified),
            ]
        );
    }

    #[test]
    fn a_rename_keeps_its_new_path_and_its_original_path_is_not_an_entry() {
        let output = z(&[
            "2 R. N... 100644 100644 100644 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 R100 new name.rs",
            "old name.rs",
            "? after.txt",
        ]);

        let report = parse_status(&output);

        assert_eq!(
            report.files,
            [
                file("new name.rs", UncommittedKind::Staged),
                file("after.txt", UncommittedKind::Untracked),
            ]
        );
    }

    #[test]
    fn paths_with_spaces_and_non_ascii_characters_come_through_as_they_are() {
        let output = z(&["? my notes.txt", "? héllo wörld/日本語.md"]);

        let report = parse_status(&output);

        assert_eq!(
            report.files,
            [
                file("my notes.txt", UncommittedKind::Untracked),
                file("héllo wörld/日本語.md", UncommittedKind::Untracked),
            ]
        );
    }

    #[test]
    fn an_unknown_header_or_entry_line_is_ignored() {
        let output = z(&[
            "# branch.oid (initial)",
            "# branch.head main",
            "# stash 3",
            "! ignored.log",
            "X something new",
            "? kept.txt",
        ]);

        let report = parse_status(&output);

        assert_eq!(report.head.branch.as_deref(), Some("main"));
        assert_eq!(report.files, [file("kept.txt", UncommittedKind::Untracked)]);
    }

    fn upstream(reference: &str, gone: bool, counts: Option<(u32, u32)>) -> Option<Upstream> {
        Some(Upstream {
            reference: reference.to_string(),
            gone,
            ahead: counts.map(|(ahead, _)| ahead),
            behind: counts.map(|(_, behind)| behind),
        })
    }

    #[test]
    fn an_upstream_with_its_counts_gives_its_ref_ahead_and_behind() {
        let output = z(&[
            &format!("# branch.oid {SHA}"),
            "# branch.head feat/x",
            "# branch.upstream origin/feat/x",
            "# branch.ab +2 -1",
        ]);

        let report = parse_status(&output);

        assert_eq!(
            report.upstream,
            upstream("origin/feat/x", false, Some((2, 1)))
        );
    }

    #[test]
    fn a_branch_with_no_upstream_line_has_no_upstream() {
        let output = z(&[&format!("# branch.oid {SHA}"), "# branch.head main"]);

        assert_eq!(parse_status(&output).upstream, None);
    }

    #[test]
    fn an_upstream_line_with_no_counts_is_a_gone_upstream_that_keeps_its_name() {
        let output = z(&[
            &format!("# branch.oid {SHA}"),
            "# branch.head feat/x",
            "# branch.upstream origin/feat/x",
        ]);

        let report = parse_status(&output);

        assert_eq!(report.upstream, upstream("origin/feat/x", true, None));
    }

    #[test]
    fn an_unborn_head_reports_its_configured_upstream_with_no_counts() {
        let output = z(&[
            "# branch.oid (initial)",
            "# branch.head main",
            "# branch.upstream origin/main",
        ]);

        let report = parse_status(&output);

        assert_eq!(report.upstream, upstream("origin/main", false, None));
    }

    #[test]
    fn a_detached_head_has_no_upstream() {
        let output = z(&[
            &format!("# branch.oid {SHA}"),
            "# branch.head (detached)",
            "# branch.upstream origin/main",
            "# branch.ab +0 -0",
        ]);

        assert_eq!(parse_status(&output).upstream, None);
    }

    #[test]
    fn an_empty_output_is_a_clean_directory() {
        assert_eq!(parse_status(""), StatusReport::default());
    }

    #[test]
    fn a_rev_list_count_line_gives_the_commits_ahead_and_behind() {
        assert_eq!(parse_counts("5\t3\n"), Some((5, 3)));
        assert_eq!(parse_counts("0\t0"), Some((0, 0)));
    }

    #[test]
    fn rev_list_output_it_cannot_read_gives_none() {
        assert_eq!(parse_counts(""), None);
        assert_eq!(parse_counts("5\n"), None);
        assert_eq!(parse_counts("5\t3\t1\n"), None);
        assert_eq!(parse_counts("five\tthree\n"), None);
        assert_eq!(parse_counts("-1\t3\n"), None);
    }
}
