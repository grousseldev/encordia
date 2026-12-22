//! `encordia template check` (spec #87 / ticket #89), through the real
//! binary: stdout pinned by insta snapshots on `fixtures/templates/`, exit
//! status and stderr asserted separately.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

/// Runs `encordia template check <args>` with `cwd` as working directory.
fn check(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_encordia"))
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
        &[
            "--project",
            "templates",
            "templates/.encordia/workflows/valid.yaml",
        ],
    );

    insta::assert_snapshot!(stdout(&output));
    assert!(output.status.success(), "{}", stderr(&output));
}

/// Spec #387, ticket #390: every template, then every trigger under its
/// `trigger <name>:` heading, one invalid trigger per error family.
#[test]
fn the_trigger_fixture_repository_output_matches_a_snapshot_and_fails() {
    let output = check(&fixtures_dir(), &["--project", "triggers"]);

    insta::assert_snapshot!(stdout(&output));
    assert!(!output.status.success());
}

/// Spec #387, ticket #390: a trigger file given as `<file>` is checked as a
/// trigger because it has a top-level `when`.
#[test]
fn a_valid_trigger_alone_checks_ok_and_succeeds() {
    let output = check(
        &fixtures_dir(),
        &[
            "--project",
            "triggers",
            "triggers/.encordia/triggers/spec-to-impl.yaml",
        ],
    );

    insta::assert_snapshot!(stdout(&output));
    assert!(output.status.success(), "{}", stderr(&output));
}

/// The repository's other triggers are still read for the cycle rule when a
/// single trigger is checked.
#[test]
fn a_single_invalid_trigger_is_checked_against_the_other_triggers_of_the_repository() {
    let output = check(
        &fixtures_dir(),
        &[
            "--project",
            "triggers",
            "triggers/.encordia/triggers/z-cycle-back.yaml",
        ],
    );

    assert_eq!(
        stdout(&output),
        "trigger z-cycle-back:\n  line 4: workflow_end closes a cycle of triggers: feature-impl -> feature-spec -> feature-impl\n1 trigger(s) checked, 1 invalid\n"
    );
    assert!(!output.status.success());
}

/// Spec #387, ticket #391: a cron expression is accepted, or reported on its
/// `cron` line.
#[test]
fn a_cron_trigger_is_checked_alone_and_an_invalid_expression_is_reported_on_its_line() {
    let valid = check(
        &fixtures_dir(),
        &[
            "--project",
            "triggers",
            "triggers/.encordia/triggers/nightly-deps.yaml",
        ],
    );
    assert_eq!(
        stdout(&valid),
        "trigger nightly-deps:\n  ok (cron, launches no-inputs)\n1 trigger(s) checked, 0 invalid\n"
    );
    assert!(valid.status.success(), "{}", stderr(&valid));

    let invalid = check(
        &fixtures_dir(),
        &[
            "--project",
            "triggers",
            "triggers/.encordia/triggers/bad-cron.yaml",
        ],
    );
    assert_eq!(
        stdout(&invalid),
        "trigger bad-cron:\n  line 3: cron: day of the week: names such as \"MON\" are not supported, use numbers\n1 trigger(s) checked, 1 invalid\n"
    );
    assert!(!invalid.status.success());
}

/// Spec #387, ticket #402: an agent trigger is accepted like a step would be,
/// and each rule a step has for its Source, model, effort, permissions and
/// skills is reported on the line of the trigger.
#[test]
fn an_agent_trigger_is_checked_alone_and_what_a_step_would_refuse_is_reported_on_its_line() {
    let valid = check(
        &fixtures_dir(),
        &[
            "--project",
            "triggers",
            "triggers/.encordia/triggers/rebase-my-prs.yaml",
        ],
    );
    assert_eq!(
        stdout(&valid),
        "trigger rebase-my-prs:\n  ok (agent, launches two-inputs)\n1 trigger(s) checked, 0 invalid\n"
    );
    assert!(valid.status.success(), "{}", stderr(&valid));

    let cases = [
        (
            "bad-agent-source",
            "line 6: agent: unknown source \"gemini\", expected one of claude-code, omp, opencode, copilot",
        ),
        (
            "bad-agent-model",
            "line 7: agent: \"model\" must be \"provider/model\" for an OpenCode agent, found \"haiku\"",
        ),
        (
            "bad-agent-effort",
            "line 8: agent: unknown effort \"lazy\", expected one of low, medium, high, xhigh, max",
        ),
        (
            "bad-agent-permissions",
            "line 9: agent: OpenCode has no \"edits\" permissions, use default or all",
        ),
        (
            "bad-agent-skill",
            "line 10: agent: skill \"ghost\" not found in .agents/skills/ or .claude/skills/",
        ),
    ];
    for (name, expected) in cases {
        let file = format!("triggers/.encordia/triggers/{name}.yaml");
        let invalid = check(&fixtures_dir(), &["--project", "triggers", &file]);
        assert_eq!(
            stdout(&invalid),
            format!("trigger {name}:\n  {expected}\n1 trigger(s) checked, 1 invalid\n"),
            "{name}"
        );
        assert!(!invalid.status.success(), "{name}");
    }
}

#[test]
fn a_file_without_when_is_still_checked_as_a_template() {
    let output = check(
        &fixtures_dir(),
        &[
            "--project",
            "triggers",
            "triggers/.encordia/workflows/broken.yaml",
        ],
    );

    assert!(stdout(&output).contains("1 template(s) checked, 1 invalid"));
    assert!(!output.status.success());
}

#[test]
fn a_step_whose_source_is_copilot_is_accepted() {
    let temp = tempfile::TempDir::new().unwrap();
    let workflows = temp.path().join(".encordia/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::write(
        workflows.join("copilot.yaml"),
        "version: 1\nsteps:\n  - id: a\n    source: copilot\n    model: auto\n    effort: low\n    interactive: true\n    prompt: Do it.\n    permissions: edits\n",
    )
    .unwrap();

    let output = check(temp.path(), &["--project", "."]);

    assert!(output.status.success(), "{}", stdout(&output));
}

#[test]
fn a_repository_with_triggers_and_no_template_checks_them_and_fails() {
    let temp = tempfile::TempDir::new().unwrap();
    let triggers = temp.path().join(".encordia/triggers");
    fs::create_dir_all(&triggers).unwrap();
    fs::write(
        triggers.join("orphan.yaml"),
        "version: 1\nwhen:\n  workflow_end:\n    template: a\ntemplate: b\n",
    )
    .unwrap();

    let output = check(temp.path(), &["--project", "."]);

    assert!(!output.status.success());
    let out = stdout(&output);
    assert!(out.contains("trigger orphan:"), "{out}");
    assert!(out.ends_with("1 trigger(s) checked, 1 invalid\n"), "{out}");
}

#[test]
fn an_invalid_file_outside_the_workflows_directory_is_checked_under_its_own_stem() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(temp.path().join("draft.yaml"), "version: 3\n").unwrap();

    let output = check(temp.path(), &["--project", ".", "draft.yaml"]);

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
    fs::create_dir_all(temp.path().join(".encordia/workflows")).unwrap();

    let output = check(temp.path(), &["--project", temp.path().to_str().unwrap()]);

    assert!(!output.status.success());
    let searched = temp.path().join(".encordia/workflows");
    assert!(stderr(&output).contains(searched.to_str().unwrap()));
}

#[test]
fn a_file_that_is_not_utf8_is_listed_invalid_with_one_error_without_a_line() {
    let temp = tempfile::TempDir::new().unwrap();
    let workflows = temp.path().join(".encordia/workflows");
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
    let workflows = worktree.join(".encordia/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::copy(
        main.join(".encordia/workflows/valid.yaml"),
        workflows.join("only.yaml"),
    )
    .unwrap();
    // Its skills are the worktree's too.
    copy_dir(&main.join(".agents"), &worktree.join(".agents"));
    copy_dir(&main.join(".claude"), &worktree.join(".claude"));
    fs::write(worktree.join(".git"), "gitdir: /nonexistent\n").unwrap();
    fs::create_dir_all(worktree.join("sub")).unwrap();

    let output = check(&worktree.join("sub"), &[]);

    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("only"), "{out}");
    assert!(out.ends_with("1 template(s) checked, 0 invalid\n"), "{out}");
}

/// A repository in `root` with one template, `t`, whose single step uses `skills`.
fn repository_with_a_step_using(root: &Path, skills: &str) {
    let workflows = root.join(".encordia/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::write(
        workflows.join("t.yaml"),
        format!(
            "version: 1\nsteps:\n  - id: only\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    skills: [{skills}]\n    prompt: Do it.\n"
        ),
    )
    .unwrap();
}

#[test]
fn a_repository_with_neither_skills_directory_reports_every_named_skill() {
    let temp = tempfile::TempDir::new().unwrap();
    repository_with_a_step_using(temp.path(), "one, two");

    let output = check(temp.path(), &["--project", "."]);

    assert!(!output.status.success());
    let out = stdout(&output);
    let errors: Vec<&str> = out.lines().filter(|line| line.contains("skill")).collect();
    assert_eq!(errors.len(), 2, "{out}");
    assert!(errors[0].contains("\"one\""), "{out}");
    assert!(errors[1].contains("\"two\""), "{out}");
}

#[test]
fn only_a_directory_holding_a_skill_md_is_a_skill() {
    let temp = tempfile::TempDir::new().unwrap();
    let root = temp.path();
    repository_with_a_step_using(root, "empty, notes, plain-file, shared, claude-only");
    fs::create_dir_all(root.join(".agents/skills/empty")).unwrap();
    fs::create_dir_all(root.join(".agents/skills/notes")).unwrap();
    fs::write(root.join(".agents/skills/notes/README.md"), "not a skill").unwrap();
    fs::write(
        root.join(".agents/skills/plain-file"),
        "a file, not a directory",
    )
    .unwrap();
    fs::create_dir_all(root.join(".agents/skills/shared")).unwrap();
    fs::write(root.join(".agents/skills/shared/SKILL.md"), "stub").unwrap();
    fs::create_dir_all(root.join(".claude/skills/claude-only")).unwrap();
    fs::write(root.join(".claude/skills/claude-only/SKILL.md"), "stub").unwrap();

    let output = check(temp.path(), &["--project", "."]);

    assert!(!output.status.success());
    let out = stdout(&output);
    let missing: Vec<&str> = out
        .lines()
        .filter(|line| line.contains("skill"))
        .map(|line| line.split('"').nth(3).unwrap_or(line))
        .collect();
    assert_eq!(missing, ["empty", "notes", "plain-file"], "{out}");
}

#[test]
fn a_single_file_has_its_skills_checked_against_the_repository_directory() {
    let output = check(
        &fixtures_dir(),
        &[
            "--project",
            "templates",
            "templates/.encordia/workflows/missing-skill.yaml",
        ],
    );

    insta::assert_snapshot!(stdout(&output));
    assert!(!output.status.success());
}

#[test]
fn a_single_file_outside_any_repository_needs_a_project_for_its_skills() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(temp.path().join("draft.yaml"), "version: 1\n").unwrap();

    let output = check(temp.path(), &["draft.yaml"]);

    assert!(!output.status.success());
    assert!(stdout(&output).is_empty());
    assert!(stderr(&output).contains("--project"), "{}", stderr(&output));
}

/// Seam 2 of spec #87: this repository's own templates (`/feature` and
/// the others), against this repository's own skills. Fails with the
/// error list when either drifts.
#[test]
fn this_repository_s_templates_are_valid_against_its_own_skills() {
    let repo = fixtures_dir().join("..");
    let repo = repo.to_str().unwrap();

    let output = check(&fixtures_dir(), &["--project", repo]);

    assert!(
        output.status.success(),
        "a template of this repository is invalid:\n{}{}",
        stdout(&output),
        stderr(&output)
    );
}

/// Spec #328, ticket #335: the repository's templates run in a Workflow
/// worktree (a detached `HEAD` at the Start point) as well as at the root.
/// The `branch` step branches from the current `HEAD`, never from `main`,
/// and the cleanup step tells a linked worktree from the root. Both rules
/// live in the skills the steps load (`start-branch`, `cleanup-after-merge`).
/// ADR 0061: the cleanup step never removes the Workflow worktree, it
/// detaches it at `origin/main` and leaves it to the Worktree cleanup.
#[test]
fn this_repository_s_templates_branch_from_head_and_clean_up_inside_a_linked_worktree() {
    let repo = fixtures_dir().join("..");
    let skills = fs::read_dir(repo.join(".agents/skills"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let step_skills = |template: &str, step: &str| -> Vec<String> {
        let path = repo
            .join(".encordia/workflows")
            .join(format!("{template}.yaml"));
        let text = fs::read_to_string(path).unwrap();
        let template = encordia_core::workflow::check(&text, &skills).unwrap();
        template
            .steps
            .iter()
            .find(|candidate| candidate.id == step)
            .unwrap()
            .skills
            .clone()
    };
    let skill_file =
        |path: &str| fs::read_to_string(repo.join(".agents/skills").join(path)).unwrap();

    for template in ["feature-impl", "bugfix"] {
        let skills = step_skills(template, "branch");
        assert!(
            skills.contains(&"start-branch".to_string()),
            "{template}: {skills:?}"
        );
    }
    let start_branch = skill_file("start-branch/SKILL.md");
    assert!(
        start_branch.contains("from the current HEAD"),
        "{start_branch}"
    );
    assert!(
        start_branch.contains("do not switch to `main` first"),
        "{start_branch}"
    );

    for (template, step) in [("bugfix", "cleanup"), ("feature-impl", "wrap-up")] {
        let skills = step_skills(template, step);
        assert!(
            skills.contains(&"cleanup-after-merge".to_string()),
            "{template}: {skills:?}"
        );
    }
    let cleanup = skill_file("cleanup-after-merge/cleanup.sh");
    for needle in [
        "--git-dir",
        "--git-common-dir",
        "switch --quiet --detach origin/main",
        "git switch --quiet main",
        "git pull --quiet --ff-only",
        "git fetch --quiet --prune",
        "git branch -d",
        "git worktree prune",
    ] {
        assert!(cleanup.contains(needle), "cleanup.sh: {needle}");
    }
    assert!(
        !cleanup.contains("git worktree remove"),
        "cleanup.sh must leave the worktree to the Worktree cleanup"
    );
}

fn check_template_text(text: &str) -> Output {
    let temp = tempfile::TempDir::new().unwrap();
    let workflows = temp.path().join(".encordia/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::write(workflows.join("start.yaml"), text).unwrap();
    check(temp.path(), &["--project", "."])
}

const START_FROM_STEP: &str = "steps:\n  - id: a\n    source: claude-code\n    model: auto\n    effort: low\n    interactive: true\n    prompt: Do it.\n    permissions: edits\n";

#[test]
fn a_start_from_built_from_declared_inputs_is_accepted() {
    let output = check_template_text(&format!(
        "version: 1\nstart_from: \"origin/{{{{source}}}}\"\ninputs:\n  - id: source\n    question: Which branch?\n{START_FROM_STEP}"
    ));

    assert!(output.status.success(), "{}", stdout(&output));
}

#[test]
fn a_start_from_marker_naming_no_input_is_reported_on_the_line_of_the_key() {
    let output = check_template_text(&format!(
        "version: 1\ninputs:\n  - id: other\n    question: Which?\n  \nstart_from: \"origin/{{{{source}}}}\"\n{START_FROM_STEP}"
    ));

    assert!(!output.status.success());
    let out = stdout(&output);
    assert!(
        out.contains("line 6")
            && out.contains("\"start_from\" uses {{source}}, which names no input"),
        "{out}"
    );
}

#[test]
fn an_input_used_only_in_start_from_is_not_reported_unused() {
    let output = check_template_text(&format!(
        "version: 1\nstart_from: \"origin/{{{{source}}}}\"\ninputs:\n  - id: source\n    question: Which branch?\n{START_FROM_STEP}"
    ));

    assert!(
        !stdout(&output).contains("used by no step prompt"),
        "{}",
        stdout(&output)
    );
    assert!(output.status.success());
}

/// Spec #651, ticket #652: `.encordia/includes.yaml` is validated strictly,
/// each error on its line.
#[test]
fn an_invalid_includes_file_is_reported_with_its_lines_and_fails() {
    let output = check(&fixtures_dir(), &["--project", "includes"]);

    insta::assert_snapshot!(stdout(&output));
    assert!(!output.status.success());
}

#[test]
fn a_valid_includes_file_checks_ok_alone_and_succeeds() {
    let dir = std::env::temp_dir().join(format!("encordia-includes-ok-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join(".encordia")).unwrap();
    let file = dir.join(".encordia/includes.yaml");
    fs::write(
        &file,
        "version: 1\nincludes:\n  - name: shared\n    repository: file:///tmp/shared.git\n    ref: v1\n    templates: [feature-spec]\n",
    )
    .unwrap();

    let output = check(
        &dir,
        &[file.to_str().unwrap(), "--project", dir.to_str().unwrap()],
    );

    assert_eq!(
        stdout(&output),
        format!(
            "includes ({})\n  ok (1 include)\n  include \"shared\": not fetched, its templates are not checked\n",
            file.display()
        )
    );
    assert!(output.status.success(), "{}", stderr(&output));
    fs::remove_dir_all(&dir).unwrap();
}

/// Spec #651, ticket #654: a Shared skill of an Include that is not in the
/// Include cache is reported as not fetched, never as unknown.
#[test]
fn a_shared_skill_of_an_include_not_fetched_is_reported_as_such_and_fails() {
    let dir = std::env::temp_dir().join(format!("encordia-shared-skill-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let project = dir.join("project");
    fs::create_dir_all(project.join(".encordia/workflows")).unwrap();
    fs::write(
        project.join(".encordia/includes.yaml"),
        "version: 1\nincludes:\n  - name: team\n    repository: file:///nonexistent/shared.git\n    ref: main\n",
    )
    .unwrap();
    fs::write(
        project.join(".encordia/workflows/local.yaml"),
        "version: 1\nsteps:\n  - id: only\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Do it\n    skills: [team/tdd]\n",
    )
    .unwrap();
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_encordia"))
        .args(["template", "check", "--project", project.to_str().unwrap()])
        .current_dir(&project)
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join("data"))
        .output()
        .unwrap();

    assert!(
        stdout(&output)
            .contains("skill \"team/tdd\" cannot be checked: the Include \"team\" is not fetched"),
        "{}",
        stdout(&output)
    );
    assert!(!output.status.success());
    fs::remove_dir_all(&dir).unwrap();
}

/// Spec #651, ticket #656: the templates an Include selects cannot be checked
/// while the Include is not in the Include cache; `check` says so in a note
/// that does not fail it, instead of reading the network.
#[test]
fn the_templates_of_an_include_not_fetched_are_reported_as_not_fetched() {
    let temp = tempfile::TempDir::new().unwrap();
    fs::create_dir_all(temp.path().join(".encordia")).unwrap();
    fs::write(
        temp.path().join(".encordia/includes.yaml"),
        "version: 1\nincludes:\n  - name: team\n    repository: file:///nonexistent/shared.git\n    ref: main\n    templates: [feature-spec, feature-impl]\n",
    )
    .unwrap();
    let home = temp.path().join("home");
    fs::create_dir_all(&home).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_encordia"))
        .args(["template", "check", "--project", "."])
        .current_dir(temp.path())
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join("data"))
        .output()
        .unwrap();

    insta::assert_snapshot!(stdout(&output));
    assert!(output.status.success(), "{}", stderr(&output));
}

/// A Shared repository as a temporary git repository reached over `file://`,
/// and a project whose Include cache is filled the way `Fetch includes` fills
/// it (a bare clone and the extraction of the commit), under a home of its
/// own: `template check` reads the cache only (ADR 0066).
struct SharedProject {
    temp: tempfile::TempDir,
}

impl SharedProject {
    /// A project holding `includes` as `.encordia/includes.yaml` (`URL` is
    /// replaced by the Shared repository's) and the `local` files, whose
    /// Shared repository holds `shared` and is cached when `fetched`.
    fn new(includes: &str, local: &[(&str, &str)], shared: &[(&str, &str)], fetched: bool) -> Self {
        let project = SharedProject {
            temp: tempfile::tempdir().unwrap(),
        };
        let repository = project.temp.path().join("shared");
        fs::create_dir_all(&repository).unwrap();
        git(&repository, &["init", "--quiet", "--initial-branch=main"]);
        for (path, text) in shared {
            let file = repository.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        git(&repository, &["add", "."]);
        git(&repository, &["commit", "--quiet", "-m", "shared"]);
        let url = format!("file://{}", repository.display());

        let root = project.root();
        fs::create_dir_all(root.join(".encordia")).unwrap();
        fs::write(
            root.join(".encordia/includes.yaml"),
            includes.replace("URL", &url),
        )
        .unwrap();
        for (path, text) in local {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        if fetched {
            project.fill_cache(&repository, &url);
        }
        project
    }

    fn root(&self) -> PathBuf {
        self.temp.path().join("project")
    }

    fn home(&self) -> PathBuf {
        self.temp.path().join("home")
    }

    /// `<data dir>/encordia/includes`, where the binary looks for the cache.
    fn cache_root(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.home()
                .join("Library/Application Support/encordia/includes")
        } else {
            self.home().join("data/encordia/includes")
        }
    }

    /// The layout of the Include cache: `<hash of the URL>/repo.git`, a bare
    /// clone, and `<hash>/extractions/<commit>`, the tree of the commit.
    fn fill_cache(&self, repository: &Path, url: &str) {
        let entry = self.cache_root().join(url_hash(url));
        fs::create_dir_all(&entry).unwrap();
        let bare = entry.join("repo.git");
        git(
            &entry,
            &["clone", "--quiet", "--bare", url, bare.to_str().unwrap()],
        );
        let commit = git(repository, &["rev-parse", "HEAD"]);
        let extraction = entry.join("extractions").join(&commit);
        fs::create_dir_all(&extraction).unwrap();
        let tar = entry.join("tree.tar");
        git(
            &bare,
            &[
                "archive",
                "--format=tar",
                &format!("--output={}", tar.display()),
                &commit,
            ],
        );
        let status = Command::new("tar")
            .args([
                "-xf",
                tar.to_str().unwrap(),
                "-C",
                extraction.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(status.success());
        fs::remove_file(tar).unwrap();
    }

    /// The output of `check` with the short commit of the Shared repository,
    /// which changes at each run, replaced by `<commit>`.
    fn stable(&self, output: &Output) -> String {
        let commit = git(&self.temp.path().join("shared"), &["rev-parse", "HEAD"]);
        stdout(output).replace(&commit[..7], "<commit>")
    }

    /// `encordia template check --project .` at the project's root.
    fn check(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_encordia"))
            .args(["template", "check", "--project", "."])
            .current_dir(self.root())
            .env("HOME", self.home())
            .env("XDG_DATA_HOME", self.home().join("data"))
            .output()
            .unwrap()
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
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
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// The name of a Shared repository's directory in the Include cache: the
/// FNV-1a 64 of its URL as written (`include_cache::url_hash`).
fn url_hash(url: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in url.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

const TEAM_INCLUDE: &str =
    "version: 1\nincludes:\n  - name: team\n    repository: URL\n    ref: main\n";
const TEAM_SKILL: (&str, &str) = (".agents/skills/tdd/SKILL.md", "# tdd\n");

/// A local template whose only step lists `skills`.
fn template_with_skills(skills: &str) -> String {
    format!(
        "version: 1\nsteps:\n  - id: only\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Do it\n    skills: [{skills}]\n"
    )
}

#[test]
fn a_local_template_with_a_shared_skill_of_a_fetched_include_checks_ok() {
    let project = SharedProject::new(
        TEAM_INCLUDE,
        &[(
            ".encordia/workflows/local.yaml",
            &template_with_skills("team/tdd"),
        )],
        &[TEAM_SKILL],
        true,
    );

    let output = project.check();

    insta::assert_snapshot!(stdout(&output));
    assert!(output.status.success(), "{}", stderr(&output));
}

#[test]
fn a_shared_skill_of_an_unknown_alias_is_reported_and_fails() {
    let project = SharedProject::new(
        TEAM_INCLUDE,
        &[(
            ".encordia/workflows/local.yaml",
            &template_with_skills("other/tdd"),
        )],
        &[TEAM_SKILL],
        true,
    );

    let output = project.check();

    insta::assert_snapshot!(stdout(&output));
    assert!(!output.status.success());
}

#[test]
fn an_unknown_shared_skill_of_a_fetched_include_is_reported_and_fails() {
    let project = SharedProject::new(
        TEAM_INCLUDE,
        &[(
            ".encordia/workflows/local.yaml",
            &template_with_skills("team/nope"),
        )],
        &[TEAM_SKILL],
        true,
    );

    let output = project.check();

    insta::assert_snapshot!(stdout(&output));
    assert!(!output.status.success());
}

const SHARED_TEMPLATE: (&str, &str) = (
    ".encordia/workflows/feature-spec.yaml",
    "version: 1\nsteps:\n  - id: only\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Do it\n    skills: [tdd]\n",
);
const SHARED_TRIGGER: (&str, &str) = (
    ".encordia/triggers/weekly.yaml",
    "version: 1\nwhen:\n  cron: \"0 4 * * 1\"\ntemplate: feature-spec\n",
);

#[test]
fn the_included_templates_and_triggers_of_a_fetched_include_are_checked_from_the_cache() {
    let project = SharedProject::new(
        "version: 1\nincludes:\n  - name: team\n    repository: URL\n    ref: main\n    templates: [feature-spec]\n    triggers: [weekly]\n",
        &[(
            ".encordia/workflows/local.yaml",
            &template_with_skills("team/tdd"),
        )],
        &[TEAM_SKILL, SHARED_TEMPLATE, SHARED_TRIGGER],
        true,
    );

    let output = project.check();

    insta::assert_snapshot!(project.stable(&output));
    assert!(output.status.success(), "{}", stderr(&output));
}

#[test]
fn a_selected_name_missing_from_the_shared_repository_is_reported_at_its_line_and_fails() {
    let project = SharedProject::new(
        "version: 1\nincludes:\n  - name: team\n    repository: URL\n    ref: main\n    templates: [feature-spec, renamed]\n    triggers: [weekly, gone]\n",
        &[],
        &[TEAM_SKILL, SHARED_TEMPLATE, SHARED_TRIGGER],
        true,
    );

    let output = project.check();

    insta::assert_snapshot!(project.stable(&output));
    assert!(!output.status.success());
}

#[test]
fn an_included_template_using_a_skill_only_the_project_has_is_reported_invalid_and_fails() {
    let project = SharedProject::new(
        "version: 1\nincludes:\n  - name: team\n    repository: URL\n    ref: main\n    templates: [feature-spec, needs-local]\n",
        &[(".agents/skills/grilling/SKILL.md", "# grilling\n")],
        &[
            TEAM_SKILL,
            SHARED_TEMPLATE,
            (
                ".encordia/workflows/needs-local.yaml",
                &template_with_skills("grilling"),
            ),
        ],
        true,
    );

    let output = project.check();

    insta::assert_snapshot!(project.stable(&output));
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
}
