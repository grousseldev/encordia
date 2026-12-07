//! JSONL reading shared by the source adapters.

use std::io;

use serde::de::DeserializeOwned;

use crate::model::ParseIssue;

/// Events read from one JSONL file, with their 1-based line numbers, and the
/// lines that could not be read, both in file order.
#[derive(Debug)]
pub(crate) struct JsonlRead<T> {
    pub events: Vec<(usize, T)>,
    pub issues: Vec<ParseIssue>,
}

/// Reads a JSONL file from its lines (the caller chooses how the content is
/// split into lines). Blank lines are skipped. A line that cannot be read or
/// deserialised is recorded in `issues` and never stops the reading.
pub(crate) fn read_jsonl<T: DeserializeOwned>(
    lines: impl Iterator<Item = io::Result<String>>,
    file_label: &str,
) -> JsonlRead<T> {
    read_with(
        lines.map(|line| line.map_err(|err| err.to_string())),
        file_label,
        |text| text.trim().is_empty(),
        |text| serde_json::from_str(text),
    )
}

/// Reads a JSONL file split on `\n`, each line checked as UTF-8 on its own
/// (the message of a bad line is the UTF-8 error). Blank lines are skipped.
pub(crate) fn read_jsonl_utf8_lines<T: DeserializeOwned>(
    content: &[u8],
    file_label: &str,
) -> JsonlRead<T> {
    read_with(
        content
            .split(|byte| *byte == b'\n')
            .map(|line| std::str::from_utf8(line).map_err(|err| err.to_string())),
        file_label,
        |text| text.trim().is_empty(),
        |text| serde_json::from_str(text),
    )
}

/// Reads a JSONL file split on `\n`, each line deserialised straight from its
/// bytes. Only lines made of ASCII whitespace are skipped.
pub(crate) fn read_jsonl_byte_lines<T: DeserializeOwned>(
    content: &[u8],
    file_label: &str,
) -> JsonlRead<T> {
    read_with(
        content.split(|byte| *byte == b'\n').map(Ok::<_, String>),
        file_label,
        |line| line.iter().all(u8::is_ascii_whitespace),
        |line| serde_json::from_slice(line),
    )
}

fn read_with<L, T>(
    lines: impl Iterator<Item = Result<L, String>>,
    file_label: &str,
    is_blank: impl Fn(&L) -> bool,
    parse: impl Fn(&L) -> serde_json::Result<T>,
) -> JsonlRead<T> {
    let mut read = JsonlRead {
        events: Vec::new(),
        issues: Vec::new(),
    };
    for (index, line) in lines.enumerate() {
        let line_no = index + 1;
        let line = match line {
            Ok(line) => line,
            Err(message) => {
                read.issues.push(issue(file_label, line_no, message));
                continue;
            }
        };
        if is_blank(&line) {
            continue;
        }
        match parse(&line) {
            Ok(event) => read.events.push((line_no, event)),
            Err(err) => read
                .issues
                .push(issue(file_label, line_no, err.to_string())),
        }
    }
    read
}

pub(crate) fn issue(file: &str, line: usize, message: String) -> ParseIssue {
    ParseIssue {
        file: file.to_string(),
        line,
        message,
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufRead;

    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Event {
        n: u32,
    }

    #[test]
    fn events_and_issues_keep_their_one_based_line_numbers() {
        let input = "{\"n\":1}\n\n{not json\n{\"n\":4}";

        let read: JsonlRead<Event> = read_jsonl(input.as_bytes().lines(), "f.jsonl");

        assert_eq!(read.events, vec![(1, Event { n: 1 }), (4, Event { n: 4 })]);
        assert_eq!(read.issues.len(), 1);
        assert_eq!(read.issues[0].file, "f.jsonl");
        assert_eq!(read.issues[0].line, 3);
    }

    #[test]
    fn utf8_lines_report_invalid_utf8_and_skip_blank_and_crlf_lines() {
        let input = b"{\"n\":1}\r\n\xff\n \t\r\n\n{\"n\":5}";

        let read: JsonlRead<Event> = read_jsonl_utf8_lines(input, "f.jsonl");

        assert_eq!(read.events, vec![(1, Event { n: 1 }), (5, Event { n: 5 })]);
        assert_eq!(read.issues.len(), 1);
        assert_eq!(read.issues[0].line, 2);
        assert_eq!(
            read.issues[0].message,
            "invalid utf-8 sequence of 1 bytes from index 0"
        );
    }

    #[test]
    fn byte_lines_skip_ascii_whitespace_and_read_crlf_and_a_missing_final_newline() {
        let input = b"{\"n\":1}\r\n \t\r\n\n{bad\n{\"n\":5}";

        let read: JsonlRead<Event> = read_jsonl_byte_lines(input, "f.jsonl");

        assert_eq!(read.events, vec![(1, Event { n: 1 }), (5, Event { n: 5 })]);
        assert_eq!(read.issues.len(), 1);
        assert_eq!(read.issues[0].line, 4);
    }
}
