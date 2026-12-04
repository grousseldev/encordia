//! The Sources' runtime state files (ADR 0005): which session a Source's
//! process is running right now. Not session files and not a public API,
//! so everything here is tolerant: a missing, unreadable, stale or
//! unknown-format file is `None` ("no information this time"), never an
//! error.

use std::path::Path;
use std::time::SystemTime;

use crate::Source;

/// The session a Claude Code state file (`<pid>.json`) names: its string
/// field `sessionId`, whatever else the object holds.
pub fn parse_claude_state(contents: &str) -> Option<String> {
    let state: serde_json::Value = serde_json::from_str(contents).ok()?;
    let session_id = state.get("sessionId")?.as_str()?;
    (!session_id.is_empty()).then(|| session_id.to_string())
}

/// The session an oh-my-pi state file (`<tty>`) names: line 1 is the
/// working directory, line 2 the current session file (`<timestamp>_<id>.jsonl`),
/// further lines are ignored. The id comes from the file name because the
/// file may not exist yet.
pub fn parse_omp_state(contents: &str) -> Option<String> {
    let session_file = contents.lines().nth(1)?.trim();
    let file_name = Path::new(session_file).file_name()?.to_str()?;
    let stem = file_name.strip_suffix(".jsonl")?;
    let (_, session_id) = stem.split_once('_')?;
    (!session_id.is_empty()).then(|| session_id.to_string())
}

/// The name oh-my-pi gives a terminal's state file: the PTY's device path
/// without `/dev/`, `/` replaced by `-` (`/dev/ttys005` is `ttys005`,
/// `/dev/pts/5` is `pts-5`).
pub fn tty_state_name(device: &Path) -> Option<String> {
    let name = device.to_str()?.strip_prefix("/dev/")?;
    (!name.is_empty()).then(|| name.replace('/', "-"))
}

/// The session `source` reports in the state file `path`, unless the file
/// was last modified before `child_started` (pids and tty names are
/// reused, and a Source may leave its file behind).
pub fn read_current_session(
    source: Source,
    path: &Path,
    child_started: SystemTime,
) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    if modified < child_started {
        return None;
    }
    let contents = std::fs::read_to_string(path).ok()?;
    match source {
        Source::ClaudeCode => parse_claude_state(&contents),
        Source::Omp => parse_omp_state(&contents),
        // OpenCode keeps no file that tells which session a client is on
        // (ADR 0025): `Terminal::state_file` never gives it one.
        Source::OpenCode => None,
        // Copilot CLI keeps no file for a process (ADR 0056).
        Source::Copilot => None,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_claude_state_file_names_its_session_by_session_id() {
        let contents = r#"{"pid": 4242, "sessionId": "0a1b2c3d-0000-4000-8000-000000000001",
            "cwd": "/work/demo", "status": "idle", "startedAt": 1780000000000, "extra": [1, 2]}"#;

        assert_eq!(
            parse_claude_state(contents).as_deref(),
            Some("0a1b2c3d-0000-4000-8000-000000000001")
        );
    }

    #[test]
    fn a_claude_state_file_without_a_usable_session_id_names_nothing() {
        for contents in [
            "",
            "not json",
            "[]",
            r#"{"pid": 4242}"#,
            r#"{"sessionId": 42}"#,
            r#"{"sessionId": null}"#,
            r#"{"sessionId": ""}"#,
            r#"{"sessionId": {"id": "x"}}"#,
        ] {
            assert_eq!(parse_claude_state(contents), None, "{contents:?}");
        }
    }

    #[test]
    fn an_omp_state_file_names_its_session_by_the_current_session_file_name() {
        let contents = "/work/demo\n/home/demo/.omp/agent/sessions/-work-demo/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl\n";

        assert_eq!(
            parse_omp_state(contents).as_deref(),
            Some("01a0d900-1a2b-7000-8000-0a0b0c0d0e0f")
        );
    }

    #[test]
    fn an_omp_state_file_ignores_lines_after_the_second() {
        let contents =
            "/work/demo\n/s/2026-09-20T10-00-00-000Z_abc123.jsonl\nsomething else\nand more";

        assert_eq!(parse_omp_state(contents).as_deref(), Some("abc123"));
    }

    #[test]
    fn an_omp_state_file_tolerates_windows_line_ends() {
        let contents = "/work/demo\r\n/s/2026-09-20T10-00-00-000Z_abc123.jsonl\r\n";

        assert_eq!(parse_omp_state(contents).as_deref(), Some("abc123"));
    }

    #[test]
    fn an_omp_state_file_without_a_usable_session_file_name_names_nothing() {
        for contents in [
            "",
            "/work/demo",
            "/work/demo\n",
            "/work/demo\n\n",
            "/work/demo\n/s/no-underscore.jsonl",
            "/work/demo\n/s/2026-09-20T10-00-00-000Z_abc123",
            "/work/demo\n/s/2026-09-20T10-00-00-000Z_.jsonl",
            "/work/demo\n/s/",
        ] {
            assert_eq!(parse_omp_state(contents), None, "{contents:?}");
        }
    }

    #[test]
    fn the_tty_state_name_is_the_device_path_without_dev_and_slashes() {
        assert_eq!(
            tty_state_name(Path::new("/dev/ttys005")).as_deref(),
            Some("ttys005")
        );
        assert_eq!(
            tty_state_name(Path::new("/dev/pts/5")).as_deref(),
            Some("pts-5")
        );
    }

    #[test]
    fn a_device_path_outside_dev_has_no_state_name() {
        assert_eq!(tty_state_name(Path::new("ttys005")), None);
        assert_eq!(tty_state_name(Path::new("/dev/")), None);
    }

    fn state_file(dir: &Path, contents: &str) -> std::path::PathBuf {
        let path = dir.join("state");
        std::fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn a_state_file_written_after_the_child_started_is_read() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = state_file(dir.path(), r#"{"sessionId": "s1"}"#);
        let started = SystemTime::now() - Duration::from_secs(60);

        assert_eq!(
            read_current_session(Source::ClaudeCode, &path, started).as_deref(),
            Some("s1")
        );
    }

    #[test]
    fn a_state_file_modified_before_the_child_started_is_ignored() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = state_file(dir.path(), r#"{"sessionId": "s1"}"#);
        let started = SystemTime::now() + Duration::from_secs(60);

        assert_eq!(
            read_current_session(Source::ClaudeCode, &path, started),
            None
        );
    }

    #[test]
    fn a_missing_state_file_names_nothing() {
        let dir = tempfile::TempDir::new().unwrap();

        assert_eq!(
            read_current_session(
                Source::Omp,
                &dir.path().join("absent"),
                SystemTime::UNIX_EPOCH
            ),
            None
        );
    }

    #[test]
    fn a_state_file_is_read_with_its_own_sources_format() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = state_file(
            dir.path(),
            "/work\n/s/2026-09-20T10-00-00-000Z_omp1.jsonl\n",
        );

        assert_eq!(
            read_current_session(Source::Omp, &path, SystemTime::UNIX_EPOCH).as_deref(),
            Some("omp1")
        );
        assert_eq!(
            read_current_session(Source::ClaudeCode, &path, SystemTime::UNIX_EPOCH),
            None
        );
    }

    #[test]
    fn a_directory_where_a_state_file_should_be_names_nothing() {
        let dir = tempfile::TempDir::new().unwrap();

        assert_eq!(
            read_current_session(Source::Omp, dir.path(), SystemTime::UNIX_EPOCH),
            None
        );
    }
}
