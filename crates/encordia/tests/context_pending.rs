//! `context-pending.sh` with `glab` (spec #578 / ticket #585) and `gh`, through
//! the real script with a stubbed CLI on the `PATH`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const SCRIPT: &str = "../../.agents/skills/project-context/context-pending.sh";

const MERGE_REQUESTS: &str = r#"[
  {"iid":10,"title":"feat: covered by its number","merged_at":"2026-12-02T10:00:00Z","author":{"username":"ana"},"labels":[]},
  {"iid":11,"title":"feat: covered by a closed issue","merged_at":"2026-12-02T11:00:00Z","author":{"username":"ana"},"labels":[]},
  {"iid":12,"title":"feat: missing","merged_at":"2026-12-03T10:00:00Z","author":{"username":"ana"},"labels":["bug"]},
  {"iid":13,"title":"feat: by a bot","merged_at":"2026-12-03T10:00:00Z","author":{"username":"project_1_bot_abc123"},"labels":[]},
  {"iid":14,"title":"feat: opted out","merged_at":"2026-12-03T10:00:00Z","author":{"username":"ana"},"labels":["no-context"]},
  {"iid":15,"title":"chore(deps): bump serde","merged_at":"2026-12-03T10:00:00Z","author":{"username":"ana"},"labels":[]},
  {"iid":16,"title":"feat: too old","merged_at":"2026-11-20T10:00:00Z","author":{"username":"ana"},"labels":[]},
  {"iid":17,"title":"feat: missing too","merged_at":"2026-12-04T10:00:00Z","author":{"username":"bob"},"labels":[]}
]"#;

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    /// A context with `tools.md` saying `cli` (none when `None`), an entry
    /// referencing `PR#10` and `issue#5`, and a `glab` stub (when `glab`)
    /// that lists `MERGE_REQUESTS`, MR 11 closing issue 5.
    fn new(cli: Option<&str>, glab: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let entries = dir.path().join("context/entries");
        fs::create_dir_all(&entries).unwrap();
        fs::write(
            entries.join("2026-12-01-first.md"),
            "---\nrefs: [PR#10, issue#5]\n---\nFirst.\n",
        )
        .unwrap();
        if let Some(cli) = cli {
            fs::write(
                dir.path().join("context/tools.md"),
                format!("- CLI: {cli}\n"),
            )
            .unwrap();
        }
        fs::create_dir_all(dir.path().join("bin")).unwrap();
        fs::write(dir.path().join("mrs.json"), MERGE_REQUESTS).unwrap();
        let fixture = Self { dir };
        if let Some(body) = glab {
            fixture.write_stub("glab", body);
        }
        fixture
    }

    /// An executable `name` on the `PATH` of the script, running `body`.
    fn write_stub(&self, name: &str, body: &str) {
        let path = self.dir.path().join("bin").join(name);
        fs::write(&path, format!("#!/usr/bin/env bash\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        let path = format!("{}:/usr/bin:/bin", self.dir.path().join("bin").display());
        Command::new("bash")
            .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(SCRIPT))
            .args(["--since", "2026-12-01"])
            .args(args)
            .env("PATH", path)
            .env("PROJECT_CONTEXT_DIR", self.dir.path().join("context"))
            .output()
            .unwrap()
    }
}

fn stub(root: &Path) -> String {
    let json = root.join("mrs.json");
    format!(
        r#"case "$1 $2" in
  "mr list") if [ "$(echo "$@" | grep -c -- '--page 1')" = 1 ]; then cat '{}'; else echo '[]'; fi ;;
  "api projects/:id/merge_requests/11/closes_issues?per_page=100") echo '[{{"iid":5}}]' ;;
  "api "*) echo '[]' ;;
  *) exit 1 ;;
esac"#,
        json.display()
    )
}

fn working_glab() -> Fixture {
    let fixture = Fixture::new(Some("glab"), None);
    fixture.write_stub("glab", &stub(fixture.dir.path()));
    fixture
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn glab_lists_the_merge_requests_with_no_entry() {
    let output = working_glab().run(&[]);
    assert!(output.status.success());
    assert!(
        text(&output.stdout).contains("missing PRs: 12 17\n"),
        "{}",
        text(&output.stdout)
    );
}

#[test]
fn glab_occurrence_reports_the_missing_numbers_in_prs() {
    let output = working_glab().run(&["--occurrence"]);
    assert!(output.status.success());
    let line = text(&output.stdout);
    assert!(
        line.starts_with(r#"{"key":"context@"#)
            && line
                .trim_end()
                .ends_with(r#","subject":"context","values":{"prs":"12 17"}}"#),
        "{line}"
    );
}

#[test]
fn glab_missing_from_the_path_is_unavailable() {
    let fixture = Fixture::new(Some("glab"), None);
    let output = fixture.run(&[]);
    assert!(output.status.success());
    assert!(text(&output.stdout).contains("missing PRs: unavailable"));
}

#[test]
fn a_failing_glab_prints_no_partial_list() {
    let fixture = Fixture::new(Some("glab"), Some("exit 1"));
    let output = fixture.run(&[]);
    assert!(output.status.success());
    let out = text(&output.stdout);
    assert!(out.contains("missing PRs: unavailable"), "{out}");
    assert!(out.contains("entries not in state.md yet"), "{out}");
}

#[test]
fn a_glab_failing_after_the_list_prints_no_partial_list() {
    let fixture = Fixture::new(Some("glab"), None);
    let body = stub(fixture.dir.path()).replace(r#""api "*) echo '[]'"#, r#""api "*) exit 1"#);
    fixture.write_stub("glab", &body);
    let out = text(&fixture.run(&[]).stdout);
    assert!(out.contains("missing PRs: unavailable"), "{out}");
}

#[test]
fn gh_lists_the_pull_requests_with_no_entry() {
    let fixture = Fixture::new(Some("gh"), None);
    fixture.write_stub(
        "gh",
        r#"case "$1 $2" in "pr list") printf '10\n12 7\n' ;; *) exit 1 ;; esac"#,
    );
    let output = fixture.run(&[]);
    assert!(output.status.success());
    let out = text(&output.stdout);
    assert!(out.contains("missing PRs: 12\n"), "{out}");
}

#[test]
fn a_failing_gh_is_unavailable() {
    let fixture = Fixture::new(Some("gh"), None);
    fixture.write_stub("gh", "exit 1");
    let output = fixture.run(&[]);
    assert!(output.status.success());
    let out = text(&output.stdout);
    assert!(out.contains("missing PRs: unavailable"), "{out}");
}

#[test]
fn a_range_past_the_page_cap_is_unavailable() {
    let fixture = working_glab();
    let page: Vec<String> = (100..200)
        .map(|iid| {
            format!(
                r#"{{"iid":{iid},"title":"feat: recent","merged_at":"2026-12-05T10:00:00Z","author":{{"username":"ana"}},"labels":["no-context"]}}"#
            )
        })
        .collect();
    fs::write(
        fixture.dir.path().join("mrs.json"),
        format!("[{}]", page.join(",")),
    )
    .unwrap();
    fixture.write_stub(
        "glab",
        &format!(
            "case \"$1 $2\" in\n  \"mr list\") cat '{}' ;;\n  *) echo '[]' ;;\nesac",
            fixture.dir.path().join("mrs.json").display()
        ),
    );
    let out = text(&fixture.run(&[]).stdout);
    assert!(out.contains("missing PRs: unavailable"), "{out}");
}

#[test]
fn without_glab_in_tools_the_stub_is_not_called() {
    for cli in [Some("none"), Some("unknown"), None] {
        let fixture = Fixture::new(cli, Some(r#"touch "$(dirname "$0")/called"; exit 1"#));
        let out = text(&fixture.run(&[]).stdout);
        assert!(!fixture.dir.path().join("bin/called").exists(), "{cli:?}");
        assert!(out.contains("missing PRs: unavailable"), "{cli:?}: {out}");
    }
}
