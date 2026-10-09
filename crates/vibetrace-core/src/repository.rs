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

/// What `git status --porcelain=v2 --branch -z --untracked-files=normal`
/// reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusReport {
    pub head: Head,
    /// In git's order, a file both staged and modified giving two entries.
    pub files: Vec<UncommittedFile>,
}

/// Reads the output of `git status --porcelain=v2 --branch -z
/// --untracked-files=normal`. Tolerant: a line it does not know is ignored,
/// and an empty output is a clean directory.
pub fn parse_status(output: &str) -> StatusReport {
    let mut report = StatusReport::default();
    let mut records = output.split('\0');
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix("# ") {
            read_header(header, &mut report.head);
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
    report
}

/// A `# branch.oid <sha>|(initial)` or `# branch.head <name>|(detached)`
/// line, without its `# `; any other header is ignored.
fn read_header(header: &str, head: &mut Head) {
    if let Some(oid) = header.strip_prefix("branch.oid ") {
        head.sha = (oid != "(initial)").then(|| oid.to_string());
    } else if let Some(name) = header.strip_prefix("branch.head ") {
        head.branch = (name != "(detached)").then(|| name.to_string());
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

    #[test]
    fn an_empty_output_is_a_clean_directory() {
        assert_eq!(parse_status(""), StatusReport::default());
    }
}
