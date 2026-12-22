//! `.encordia/includes.yaml` (spec #651): the Includes of a project, read
//! and validated strictly like a template (ADR 0007, 0065). Pure: this
//! module never touches the disk or the network.

use std::collections::{HashMap, HashSet};

use serde_saphyr::Spanned;

use crate::workflow::{
    Entry, ID_RULE, Node, TemplateError, describe, describe_as_text, find, invalid_yaml,
    is_valid_id, line_of, parse, text_of,
};

const TOP_LEVEL_KEYS: [&str; 2] = ["version", "includes"];
const INCLUDE_KEYS: [&str; 5] = ["name", "repository", "ref", "templates", "triggers"];

/// A valid `includes.yaml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncludesFile {
    pub includes: Vec<Include>,
}

/// One entry of `includes`: the alias, the Shared repository, the ref, and
/// the templates and Triggers taken from it, by file name without extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Include {
    pub name: String,
    pub repository: String,
    pub reference: String,
    pub templates: Vec<String>,
    pub triggers: Vec<String>,
    /// The line of each name of `templates`, in the same order.
    pub template_lines: Vec<Option<u32>>,
    /// The line of each name of `triggers`, in the same order.
    pub trigger_lines: Vec<Option<u32>>,
}

/// Validates the text of `includes.yaml`: the file, or every error sorted
/// by line (errors without a line last). `local_templates` and
/// `local_triggers` are the names the project already has: a name taken
/// twice (locally or by another Include) is an error at its line.
pub fn check_includes(
    text: &str,
    local_templates: &HashSet<String>,
    local_triggers: &HashSet<String>,
) -> Result<IncludesFile, Vec<TemplateError>> {
    let root = match parse(text) {
        Ok(root) => root,
        Err(err) => return Err(vec![invalid_yaml(&err)]),
    };
    let mut checker = Checker {
        errors: Vec::new(),
        templates: Names::new(local_templates),
        triggers: Names::new(local_triggers),
    };
    let file = checker.file(&root);
    let mut errors = checker.errors;
    match file {
        Some(file) if errors.is_empty() => Ok(file),
        _ => {
            errors.sort_by_key(|error| (error.line.is_none(), error.line));
            Err(errors)
        }
    }
}

/// The names taken so far in one namespace (templates or Triggers): where
/// each Include took it, `None` for a local one.
struct Names {
    taken: HashMap<String, Option<String>>,
}

impl Names {
    fn new(local: &HashSet<String>) -> Names {
        Names {
            taken: local.iter().map(|name| (name.clone(), None)).collect(),
        }
    }
}

struct Checker {
    errors: Vec<TemplateError>,
    templates: Names,
    triggers: Names,
}

impl Checker {
    fn error(&mut self, line: Option<u32>, message: String) {
        self.errors.push(TemplateError { line, message });
    }

    fn file(&mut self, root: &Spanned<Node>) -> Option<IncludesFile> {
        let Node::Map(entries) = &root.value else {
            self.error(
                line_of(&root.referenced),
                format!(
                    "includes.yaml must be a mapping with the keys {}, found {}",
                    TOP_LEVEL_KEYS.join(", "),
                    describe(&root.value)
                ),
            );
            return None;
        };

        match find(entries, "version") {
            None => self.error(None, "missing required key \"version\"".to_string()),
            Some(entry) => {
                if !matches!(entry.value.value, Node::Int(1)) {
                    self.errors.clear();
                    self.error(
                        line_of(&entry.value.referenced),
                        format!(
                            "unsupported version: found {}, only version 1 is supported",
                            describe(&entry.value.value)
                        ),
                    );
                    return None;
                }
            }
        }

        for entry in entries {
            if !TOP_LEVEL_KEYS.contains(&entry.key.value.as_str()) {
                self.error(
                    line_of(&entry.key.referenced),
                    format!(
                        "unknown key {:?} at the top level, expected {}",
                        entry.key.value,
                        TOP_LEVEL_KEYS.join(", ")
                    ),
                );
            }
        }

        let Some(entry) = find(entries, "includes") else {
            self.error(None, "missing required key \"includes\"".to_string());
            return None;
        };
        let Node::Seq(items) = &entry.value.value else {
            self.error(
                line_of(&entry.value.referenced),
                format!(
                    "\"includes\" must be a list of includes, found {}",
                    describe(&entry.value.value)
                ),
            );
            return None;
        };
        let mut aliases: HashMap<String, Option<u32>> = HashMap::new();
        let includes = items
            .iter()
            .enumerate()
            .map(|(index, item)| self.include(index + 1, item, &mut aliases))
            .collect::<Vec<_>>();
        includes
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .map(|includes| IncludesFile { includes })
    }

    fn include(
        &mut self,
        number: usize,
        node: &Spanned<Node>,
        aliases: &mut HashMap<String, Option<u32>>,
    ) -> Option<Include> {
        let line = line_of(&node.referenced);
        let Node::Map(entries) = &node.value else {
            self.error(
                line,
                format!(
                    "include #{number} must be a mapping, found {}",
                    describe(&node.value)
                ),
            );
            return None;
        };
        let label = match find(entries, "name").map(|entry| &entry.value.value) {
            Some(Node::Str(name)) => format!("include {name:?}"),
            _ => format!("include #{number}"),
        };

        for entry in entries {
            if !INCLUDE_KEYS.contains(&entry.key.value.as_str()) {
                self.error(
                    line_of(&entry.key.referenced),
                    format!(
                        "{label}: unknown key {:?}, expected {}",
                        entry.key.value,
                        INCLUDE_KEYS.join(", ")
                    ),
                );
            }
        }

        let name = self
            .required_text(entries, "name", &label, line)
            .filter(|name| {
                let name_line = find(entries, "name").and_then(|e| line_of(&e.value.referenced));
                if !is_valid_id(name) {
                    self.error(
                        name_line,
                        format!("{label}: malformed id {name:?}, {ID_RULE}"),
                    );
                    return false;
                }
                match aliases.get(name) {
                    Some(Some(first)) => self.error(
                        name_line,
                        format!("{label}: duplicate include name, already used at line {first}"),
                    ),
                    Some(None) => self.error(name_line, format!("{label}: duplicate include name")),
                    None => {
                        aliases.insert(name.clone(), name_line);
                        return true;
                    }
                }
                false
            });
        let repository = self.required_text(entries, "repository", &label, line);
        let reference = self.required_text(entries, "ref", &label, line);
        let alias = name.clone().unwrap_or_default();
        let templates = self.names(entries, "templates", &label, &alias, true);
        let triggers = self.names(entries, "triggers", &label, &alias, false);
        let (templates, template_lines) = templates?;
        let (triggers, trigger_lines) = triggers?;

        Some(Include {
            name: name?,
            repository: repository?,
            reference: reference?,
            templates,
            triggers,
            template_lines,
            trigger_lines,
        })
    }

    /// A required, non-empty string key of an include.
    fn required_text(
        &mut self,
        entries: &[Entry],
        key: &str,
        label: &str,
        line: Option<u32>,
    ) -> Option<String> {
        let Some(entry) = find(entries, key) else {
            self.error(line, format!("{label}: missing required key {key:?}"));
            return None;
        };
        let value_line = line_of(&entry.value.referenced);
        match text_of(&entry.value.value) {
            Some(text) if text.trim().is_empty() => {
                self.error(value_line, format!("{label}: {key:?} must not be empty"));
                None
            }
            Some(text) => Some(text),
            None => {
                self.error(
                    value_line,
                    format!(
                        "{label}: {key:?} must be a string, found {}",
                        describe_as_text(&entry.value.value)
                    ),
                );
                None
            }
        }
    }

    /// The optional `templates` or `triggers` list: file names that follow
    /// the id rule, each taken once across the project and the Includes.
    fn names(
        &mut self,
        entries: &[Entry],
        key: &str,
        label: &str,
        alias: &str,
        templates: bool,
    ) -> Option<(Vec<String>, Vec<Option<u32>>)> {
        let Some(entry) = find(entries, key) else {
            return Some((Vec::new(), Vec::new()));
        };
        let Node::Seq(items) = &entry.value.value else {
            self.error(
                line_of(&entry.value.referenced),
                format!(
                    "{label}: {key:?} must be a list, found {}",
                    describe(&entry.value.value)
                ),
            );
            return None;
        };
        let kind = if templates { "template" } else { "trigger" };
        let mut kept = Vec::new();
        let mut lines = Vec::new();
        let mut valid = true;
        for item in items {
            let item_line = line_of(&item.referenced);
            let Some(name) = text_of(&item.value) else {
                self.error(
                    item_line,
                    format!(
                        "{label}: {key:?} must hold strings, found {}",
                        describe_as_text(&item.value)
                    ),
                );
                valid = false;
                continue;
            };
            if !is_valid_id(&name) {
                self.error(
                    item_line,
                    format!("{label}: malformed {kind} name {name:?}, {ID_RULE}"),
                );
                valid = false;
                continue;
            }
            let names = if templates {
                &mut self.templates
            } else {
                &mut self.triggers
            };
            match names.taken.get(&name).cloned() {
                Some(owner) => {
                    let by = match owner {
                        Some(other) => format!("the include {other:?}"),
                        None => "the project".to_string(),
                    };
                    self.error(
                        item_line,
                        format!("{label}: the {kind} {name:?} is already taken by {by}"),
                    );
                    valid = false;
                }
                None => {
                    names.taken.insert(name.clone(), Some(alias.to_string()));
                    kept.push(name);
                    lines.push(item_line);
                }
            }
        }
        valid.then_some((kept, lines))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> HashSet<String> {
        HashSet::new()
    }

    fn errors_of(text: &str) -> Vec<String> {
        check_includes(text, &none(), &none())
            .unwrap_err()
            .into_iter()
            .map(|error| match error.line {
                Some(line) => format!("line {line}: {}", error.message),
                None => error.message,
            })
            .collect()
    }

    #[test]
    fn a_valid_file_is_read_with_its_includes_in_order() {
        let text = "version: 1\nincludes:\n  - name: shared\n    repository: https://example.com/shared.git\n    ref: main\n    templates: [feature-spec]\n    triggers: [nightly]\n  - name: other\n    repository: file:///x\n    ref: v1\n";
        let file = check_includes(text, &none(), &none()).unwrap();
        assert_eq!(
            file.includes,
            vec![
                Include {
                    name: "shared".into(),
                    repository: "https://example.com/shared.git".into(),
                    reference: "main".into(),
                    templates: vec!["feature-spec".into()],
                    triggers: vec!["nightly".into()],
                    template_lines: vec![Some(6)],
                    trigger_lines: vec![Some(7)],
                },
                Include {
                    name: "other".into(),
                    repository: "file:///x".into(),
                    reference: "v1".into(),
                    templates: vec![],
                    triggers: vec![],
                    template_lines: vec![],
                    trigger_lines: vec![],
                },
            ]
        );
    }

    #[test]
    fn a_missing_or_unsupported_version_is_reported() {
        assert_eq!(
            errors_of("includes: []\n"),
            ["missing required key \"version\""]
        );
        assert_eq!(
            errors_of("version: 2\nincludes: 3\n"),
            ["line 1: unsupported version: found the number 2, only version 1 is supported"]
        );
    }

    #[test]
    fn unknown_and_missing_keys_are_reported_on_their_lines() {
        assert_eq!(
            errors_of(
                "version: 1\nextra: 1\nincludes:\n  - name: a\n    repository: r\n    branch: main\n"
            ),
            [
                "line 2: unknown key \"extra\" at the top level, expected version, includes",
                "line 4: include \"a\": missing required key \"ref\"",
                "line 6: include \"a\": unknown key \"branch\", expected name, repository, ref, templates, triggers",
            ]
        );
    }

    #[test]
    fn a_malformed_alias_a_duplicate_alias_and_bad_types_are_reported() {
        assert_eq!(
            errors_of(
                "version: 1\nincludes:\n  - name: Bad_Name\n    repository: r\n    ref: 1.5\n  - name: a\n    repository: r\n    ref: main\n  - name: a\n    repository: \"\"\n    ref: main\n    templates: x\n  - just text\n"
            ),
            [
                "line 3: include \"Bad_Name\": malformed id \"Bad_Name\", use a-z, 0-9 and \"-\", not starting with \"-\"",
                "line 5: include \"Bad_Name\": \"ref\" must be a string, found a number (quote it to use it as text)",
                "line 9: include \"a\": duplicate include name, already used at line 6",
                "line 10: include \"a\": \"repository\" must not be empty",
                "line 12: include \"a\": \"templates\" must be a list, found the string \"x\"",
                "line 13: include #4 must be a mapping, found the string \"just text\"",
            ]
        );
    }

    #[test]
    fn a_name_taken_locally_or_by_another_include_is_reported_at_its_line() {
        let local: HashSet<String> = ["feature-spec".to_string()].into();
        let text = "version: 1\nincludes:\n  - name: a\n    repository: r\n    ref: main\n    templates: [feature-spec, shared]\n    triggers: [Bad Name]\n  - name: b\n    repository: r\n    ref: main\n    templates: [shared]\n";
        let errors: Vec<String> = check_includes(text, &local, &none())
            .unwrap_err()
            .into_iter()
            .map(|e| format!("line {}: {}", e.line.unwrap(), e.message))
            .collect();
        assert_eq!(
            errors,
            [
                "line 6: include \"a\": the template \"feature-spec\" is already taken by the project",
                "line 7: include \"a\": malformed trigger name \"Bad Name\", use a-z, 0-9 and \"-\", not starting with \"-\"",
                "line 11: include \"b\": the template \"shared\" is already taken by the include \"a\"",
            ]
        );
    }
}
