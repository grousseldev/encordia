//! `vibetrace template check` (spec #87 / ticket #89), through the real
//! binary: stdout pinned by insta snapshots on `fixtures/templates/`, exit
//! status and stderr asserted separately.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

/// Runs `vibetrace template check <args>` with `cwd` as working directory.
fn check(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vibetrace"))
        .args(["template", "check"])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// Copies `from` into `to` (created), recursively.
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn the_fixture_repository_output_matches_a_snapshot_and_fails() {
    let output = check(&fixtures_dir(), &["--project", "templates"]);

    insta::assert_snapshot!(stdout(&output));
    assert!(!output.status.success());
}

#[test]
fn a_valid_template_alone_checks_ok_and_succeeds() {
    let output = check(
        &fixtures_dir(),
        &["templates/.vibetrace/workflows/valid.yaml"],
    );

    insta::assert_snapshot!(stdout(&output));
    assert!(output.status.success(), "{}", stderr(&output));
}

#[test]
fn an_invalid_file_outside_the_workflows_directory_is_checked_under_its_own_stem() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(temp.path().join("draft.yaml"), "version: 3\n").unwrap();

    let output = check(temp.path(), &["draft.yaml"]);

    insta::assert_snapshot!(stdout(&output));
    assert!(!output.status.success());
}

#[test]
fn a_missing_file_fails_and_names_it() {
    let output = check(&fixtures_dir(), &["templates/nope.yaml"]);

    assert!(!output.status.success());
    assert!(stdout(&output).is_empty());
    assert!(stderr(&output).contains("templates/nope.yaml"));
}

#[test]
fn a_repository_without_a_template_fails_and_names_the_directory_searched() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::create_dir_all(temp.path().join(".vibetrace/workflows")).unwrap();

    let output = check(temp.path(), &["--project", temp.path().to_str().unwrap()]);

    assert!(!output.status.success());
    let searched = temp.path().join(".vibetrace/workflows");
    assert!(stderr(&output).contains(searched.to_str().unwrap()));
}

#[test]
fn a_file_that_is_not_utf8_is_listed_invalid_with_one_error_without_a_line() {
    let temp = tempfile::TempDir::new().unwrap();
    let workflows = temp.path().join(".vibetrace/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::write(workflows.join("binary.yaml"), [0xff, 0xfe, 0x00]).unwrap();

    let output = check(temp.path(), &["--project", "."]);

    assert!(!output.status.success());
    let out = stdout(&output);
    let block: Vec<&str> = out
        .lines()
        .skip_while(|line| !line.starts_with("binary"))
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .collect();
    assert_eq!(block.len(), 1, "{out}");
    assert!(!block[0].trim_start().starts_with("line "), "{out}");
    assert!(out.ends_with("1 template(s) checked, 1 invalid\n"), "{out}");
}

#[test]
fn from_a_subdirectory_the_working_tree_root_is_found() {
    let temp = tempfile::TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    copy_dir(&fixtures_dir().join("templates"), &root);
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::create_dir_all(root.join("src/deep")).unwrap();

    let output = check(&root.join("src/deep"), &[]);

    // Same report as `--project`, modulo the repository's path.
    let from_project = check(&fixtures_dir(), &["--project", "templates"]);
    let expected = stdout(&from_project).replace("templates/", &format!("{}/", root.display()));
    assert!(expected.contains("valid"), "{expected}");
    assert_eq!(stdout(&output), expected);
    assert!(!output.status.success());
}

#[test]
fn from_a_worktree_the_worktree_s_own_root_is_checked_not_the_main_repository() {
    let temp = tempfile::TempDir::new().unwrap();
    let main = fs::canonicalize(temp.path()).unwrap();
    copy_dir(&fixtures_dir().join("templates"), &main);
    fs::create_dir_all(main.join(".git")).unwrap();
    // A worktree: its `.git` is a file, and it holds a single template.
    let worktree = main.join("wt");
    let workflows = worktree.join(".vibetrace/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::copy(
        main.join(".vibetrace/workflows/valid.yaml"),
        workflows.join("only.yaml"),
    )
    .unwrap();
    fs::write(worktree.join(".git"), "gitdir: /nonexistent\n").unwrap();
    fs::create_dir_all(worktree.join("sub")).unwrap();

    let output = check(&worktree.join("sub"), &[]);

    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("only"), "{out}");
    assert!(out.ends_with("1 template(s) checked, 0 invalid\n"), "{out}");
}
