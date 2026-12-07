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
    let mut read = JsonlRead {
        events: Vec::new(),
        issues: Vec::new(),
    };
    for (index, line) in lines.enumerate() {
        let line_no = index + 1;
        let text = match line {
            Ok(text) => text,
            Err(err) => {
                read.issues
                    .push(issue(file_label, line_no, err.to_string()));
                continue;
            }
        };
        if text.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<T>(&text) {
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
}
