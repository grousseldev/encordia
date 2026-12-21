//! OpenCode on the command line (milestone 9a, ADR 0024), through the real
//! binary: `index` reads OpenCode's database like the other Sources.

use std::path::PathBuf;
use std::process::{Command, Output};

use rusqlite::Connection;
use tempfile::TempDir;

/// A `HOME` and an `XDG_DATA_HOME` of their own, so the binary never reads
/// the real sessions of the machine, and an Archive file to write to.
struct Machine {
    dir: TempDir,
}

impl Machine {
    fn new() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
        }
    }

    fn data_dir(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn opencode_dir(&self) -> PathBuf {
        self.data_dir().join("opencode")
    }

    /// An `opencode.db` filled from the SQL fixture (WAL mode, as OpenCode's).
    fn install_fixture_database(&self) {
        let sql = std::fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/opencode/session-tree.sql"),
        )
        .unwrap();
        self.install_database(&sql);
    }

    fn install_database(&self, sql: &str) {
        std::fs::create_dir_all(self.opencode_dir()).unwrap();
        let conn = Connection::open(self.opencode_dir().join("opencode.db")).unwrap();
        conn.pragma_update(None, "journal_mode", "wal").unwrap();
        conn.execute_batch(sql).unwrap();
    }

    fn encordia(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_encordia"))
            .args(args)
            .env("HOME", self.dir.path().join("home"))
            .env("XDG_DATA_HOME", self.data_dir())
            .env("ENCORDIA_NO_UPDATE_CHECK", "1")
            .output()
            .unwrap()
    }

    fn index(&self, extra: &[&str]) -> Output {
        let archive = self.dir.path().join("archive.db");
        let mut args = vec!["index", "--db", archive.to_str().unwrap()];
        args.extend_from_slice(extra);
        self.encordia(&args)
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

fn line_starting<'a>(text: &'a str, prefix: &str) -> &'a str {
    text.lines()
        .find(|line| line.starts_with(prefix))
        .unwrap_or_else(|| panic!("no line starting with {prefix:?} in:\n{text}"))
}

#[test]
fn index_restricted_to_opencode_indexes_its_sessions_and_a_second_run_finds_them_unchanged() {
    let machine = Machine::new();
    machine.install_fixture_database();

    let first = machine.index(&["--source", "opencode"]);
    let second = machine.index(&["--source", "opencode"]);

    assert!(first.status.success(), "{}", stderr(&first));
    assert_eq!(
        stdout(&first).lines().next(),
        Some("opencode: 6 new, 0 updated, 0 unchanged, 0 skipped")
    );
    assert!(second.status.success(), "{}", stderr(&second));
    assert_eq!(
        stdout(&second).lines().next(),
        Some("opencode: 0 new, 0 updated, 6 unchanged, 0 skipped")
    );
    assert!(
        !stdout(&first).contains("omp:") && !stdout(&first).contains("claude-code:"),
        "--source opencode reads OpenCode alone: {}",
        stdout(&first)
    );
}

#[test]
fn index_without_source_indexes_the_three_sources() {
    let machine = Machine::new();
    machine.install_fixture_database();

    let output = machine.index(&[]);

    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert_eq!(
        line_starting(&out, "opencode:"),
        "opencode: 6 new, 0 updated, 0 unchanged, 0 skipped"
    );
    // The other two have no session directory on this machine: zero counts.
    assert_eq!(
        line_starting(&out, "omp:"),
        "omp: 0 new, 0 updated, 0 unchanged, 0 skipped"
    );
    assert_eq!(
        line_starting(&out, "claude-code:"),
        "claude-code: 0 new, 0 updated, 0 unchanged, 0 skipped"
    );
}

#[test]
fn a_machine_without_opencode_indexes_nothing_and_warns_of_nothing() {
    let machine = Machine::new();

    let output = machine.index(&["--source", "opencode"]);

    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        stdout(&output).lines().next(),
        Some("opencode: 0 new, 0 updated, 0 unchanged, 0 skipped")
    );
    assert_eq!(stderr(&output), "");
}

#[test]
fn a_data_directory_without_a_database_is_no_session_and_no_warning() {
    let machine = Machine::new();
    std::fs::create_dir_all(machine.opencode_dir()).unwrap();

    let output = machine.index(&["--source", "opencode"]);

    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
}

#[test]
fn a_database_without_the_v2_table_warns_once_and_never_stops_index() {
    let machine = Machine::new();
    machine.install_database("CREATE TABLE session (id text PRIMARY KEY);");

    let output = machine.index(&[]);

    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    assert_eq!(err.matches("no session_v2 table").count(), 1, "{err}");
    assert_eq!(
        line_starting(&stdout(&output), "opencode:"),
        "opencode: 0 new, 0 updated, 0 unchanged, 0 skipped"
    );
}

#[test]
fn a_file_that_is_not_a_database_warns_and_never_stops_index() {
    let machine = Machine::new();
    std::fs::create_dir_all(machine.opencode_dir()).unwrap();
    std::fs::write(machine.opencode_dir().join("opencode.db"), "not sqlite").unwrap();

    let output = machine.index(&["--source", "opencode"]);

    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stderr(&output).contains("opencode"), "{}", stderr(&output));
}

#[test]
fn indexing_never_writes_to_the_opencode_database() {
    let machine = Machine::new();
    machine.install_fixture_database();
    let db = machine.opencode_dir().join("opencode.db");
    let before = std::fs::read(&db).unwrap();

    let output = machine.index(&["--source", "opencode"]);

    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(std::fs::read(&db).unwrap(), before);
}

#[test]
fn index_and_serve_list_opencode_and_copilot_among_their_sources() {
    let machine = Machine::new();

    for command in ["index", "serve"] {
        let help = String::from_utf8(machine.encordia(&[command, "--help"]).stdout).unwrap();
        assert!(
            help.contains("[possible values: omp, claude-code, opencode, copilot]"),
            "{command}: {help}"
        );
    }
}

#[test]
fn sessions_and_inspect_are_retired_and_the_help_lists_the_other_commands() {
    let machine = Machine::new();

    for command in ["sessions", "inspect"] {
        let output = machine.encordia(&[command]);
        assert!(!output.status.success());
        assert!(
            stderr(&output).contains("unrecognized subcommand"),
            "{command}: {}",
            stderr(&output)
        );
    }

    let help = String::from_utf8(machine.encordia(&["--help"]).stdout).unwrap();
    let listed: Vec<&str> = help
        .lines()
        .skip_while(|line| !line.starts_with("Commands:"))
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .collect();
    for name in ["serve", "index", "template", "token", "prices"] {
        assert!(listed.contains(&name), "{name} missing from {listed:?}");
    }
    for name in ["sessions", "inspect"] {
        assert!(!listed.contains(&name), "{name} still listed: {listed:?}");
    }
}
