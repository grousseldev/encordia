//! Workflow templates (milestone 5, spec #87): [`check`] turns a template's
//! YAML text into the validated [`Template`], or into **every** error it
//! has, each with its line when known (ADR 0007).
//!
//! Pure: no I/O. serde stops at the first error, so a plain
//! `deny_unknown_fields` deserialization cannot list them all. The text is
//! therefore read leniently into a small tree of [`Node`]s, each carrying
//! its position (serde-saphyr's [`Spanned`]), and keys, types and values
//! are then checked by hand, one error per occurrence.

use std::fmt;

use serde::Deserialize;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde_saphyr::{MessageFormatter, Spanned, UserMessageFormatter};
use thiserror::Error;

/// A validated template: what `.vibetrace/workflows/<name>.yaml` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub description: Option<String>,
    pub steps: Vec<Step>,
}

/// One stage of a template, defaults applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    pub source: StepSource,
    pub model: String,
    pub effort: Effort,
    pub interactive: bool,
    pub gate: bool,
    pub skills: Vec<String>,
    pub needs: Vec<String>,
    pub for_each: Option<String>,
    pub prompt: String,
    pub deliverable: Option<String>,
}

/// The Source a step runs on, named like the CLI's `--source`. Its own
/// type, not [`crate::SourceKind`], which belongs to the session model
/// (and spells oh-my-pi `oh-my-pi`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepSource {
    ClaudeCode,
    Omp,
}

const SOURCES: [(&str, StepSource); 2] = [
    ("claude-code", StepSource::ClaudeCode),
    ("omp", StepSource::Omp),
];

/// The effort levels both Sources accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

const EFFORTS: [(&str, Effort); 5] = [
    ("low", Effort::Low),
    ("medium", Effort::Medium),
    ("high", Effort::High),
    ("xhigh", Effort::Xhigh),
    ("max", Effort::Max),
];

/// One problem found in a template: `line` is 1-based, `None` when the
/// error belongs to no line (a missing top-level key, say).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct TemplateError {
    pub line: Option<u32>,
    pub message: String,
}

const TOP_LEVEL_KEYS: [&str; 3] = ["version", "description", "steps"];
const STEP_KEYS: [&str; 11] = [
    "id",
    "source",
    "model",
    "effort",
    "interactive",
    "prompt",
    "skills",
    "needs",
    "gate",
    "for_each",
    "deliverable",
];

/// Whether `id` follows the step id rule: one or more of `a-z`, `0-9`
/// and `-`, not starting with `-`. Template names follow it too.
pub fn is_valid_id(id: &str) -> bool {
    !id.starts_with('-')
        && !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Validates a template's text. A template with any error is invalid as a
/// whole: the result is the template, or every error, sorted by line with
/// the errors that have no line last.
pub fn check(text: &str) -> Result<Template, Vec<TemplateError>> {
    let options = serde_saphyr::options! { strict_booleans: true };
    let root = match serde_saphyr::from_str_with_options::<Spanned<Node>>(text, options) {
        Ok(root) => root,
        Err(err) => {
            return Err(vec![TemplateError {
                line: err.location().and_then(|location| line_of(&location)),
                message: format!(
                    "invalid YAML: {}",
                    UserMessageFormatter.format_message(&err)
                ),
            }]);
        }
    };

    let mut checker = Checker::default();
    let template = checker.template(&root);
    let mut errors = checker.errors;
    match template {
        Some(template) if errors.is_empty() => Ok(template),
        _ => {
            // Stable: errors of one line keep the order they were found in.
            errors.sort_by_key(|error| (error.line.is_none(), error.line));
            Err(errors)
        }
    }
}

fn line_of(location: &serde_saphyr::Location) -> Option<u32> {
    u32::try_from(location.line()).ok().filter(|line| *line > 0)
}

/// What a YAML value is, without its meaning for a template. Scalars keep
/// the type YAML gives them (`maybe` is a string, `true` a boolean).
#[derive(Debug)]
enum Node {
    Null,
    Bool(bool),
    Int(i128),
    Float,
    Str(String),
    Seq(Vec<Spanned<Node>>),
    Map(Vec<Entry>),
}

#[derive(Debug)]
struct Entry {
    key: Spanned<String>,
    value: Spanned<Node>,
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NodeVisitor;

        impl<'de> Visitor<'de> for NodeVisitor {
            type Value = Node;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "any YAML value")
            }

            fn visit_unit<E>(self) -> Result<Node, E> {
                Ok(Node::Null)
            }

            fn visit_none<E>(self) -> Result<Node, E> {
                Ok(Node::Null)
            }

            fn visit_bool<E>(self, value: bool) -> Result<Node, E> {
                Ok(Node::Bool(value))
            }

            fn visit_i64<E>(self, value: i64) -> Result<Node, E> {
                Ok(Node::Int(i128::from(value)))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Node, E> {
                Ok(Node::Int(i128::from(value)))
            }

            fn visit_i128<E>(self, value: i128) -> Result<Node, E> {
                Ok(Node::Int(value))
            }

            fn visit_u128<E>(self, value: u128) -> Result<Node, E> {
                Ok(Node::Int(i128::try_from(value).unwrap_or(i128::MAX)))
            }

            fn visit_f64<E>(self, _value: f64) -> Result<Node, E> {
                Ok(Node::Float)
            }

            fn visit_str<E>(self, value: &str) -> Result<Node, E> {
                Ok(Node::Str(value.to_string()))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element::<Spanned<Node>>()? {
                    items.push(item);
                }
                Ok(Node::Seq(items))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
                let mut entries = Vec::new();
                while let Some(key) = map.next_key::<Spanned<String>>()? {
                    let value = map.next_value::<Spanned<Node>>()?;
                    entries.push(Entry { key, value });
                }
                Ok(Node::Map(entries))
            }
        }

        deserializer.deserialize_any(NodeVisitor)
    }
}

/// How a value is named in a message: `the string "maybe"`, `a list`...
fn describe(node: &Node) -> String {
    match node {
        Node::Null => "an empty value".to_string(),
        Node::Bool(value) => value.to_string(),
        Node::Int(value) => format!("the number {value}"),
        Node::Float => "a number".to_string(),
        Node::Str(text) => {
            let mut shown: String = text.chars().take(40).collect();
            if shown.chars().count() < text.chars().count() {
                shown.push('…');
            }
            format!("the string {shown:?}")
        }
        Node::Seq(_) => "a list".to_string(),
        Node::Map(_) => "a mapping".to_string(),
    }
}

/// A string or an integer, as text: `id: 12` is the id `12`.
fn text_of(node: &Node) -> Option<String> {
    match node {
        Node::Str(text) => Some(text.clone()),
        Node::Int(value) => Some(value.to_string()),
        _ => None,
    }
}

fn find<'a>(entries: &'a [Entry], key: &str) -> Option<&'a Entry> {
    entries.iter().find(|entry| entry.key.value == key)
}

/// Where a step's errors are reported: the step's name in messages and
/// its line.
struct Scope {
    label: String,
    line: Option<u32>,
}

#[derive(Default)]
struct Checker {
    errors: Vec<TemplateError>,
}

impl Checker {
    fn error(&mut self, line: Option<u32>, message: String) {
        self.errors.push(TemplateError { line, message });
    }

    fn template(&mut self, root: &Spanned<Node>) -> Option<Template> {
        let Node::Map(entries) = &root.value else {
            self.error(
                line_of(&root.referenced),
                format!(
                    "a template must be a mapping with the keys {}, found {}",
                    TOP_LEVEL_KEYS.join(", "),
                    describe(&root.value)
                ),
            );
            return None;
        };

        // A future format must not be judged by version 1's rules: an
        // unsupported version is the only error.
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

        let description = match find(entries, "description") {
            None => None,
            Some(entry) => match &entry.value.value {
                Node::Str(text) => Some(text.clone()),
                other => {
                    self.error(
                        line_of(&entry.value.referenced),
                        format!(
                            "\"description\" must be a string, found {}",
                            describe(other)
                        ),
                    );
                    None
                }
            },
        };

        let steps = self.steps(entries);
        Some(Template { description, steps })
    }

    fn steps(&mut self, entries: &[Entry]) -> Vec<Step> {
        let Some(entry) = find(entries, "steps") else {
            self.error(None, "missing required key \"steps\"".to_string());
            return Vec::new();
        };
        let line = line_of(&entry.value.referenced);
        let Node::Seq(items) = &entry.value.value else {
            self.error(
                line,
                format!(
                    "\"steps\" must be a list of steps, found {}",
                    describe(&entry.value.value)
                ),
            );
            return Vec::new();
        };
        if items.is_empty() {
            self.error(line, "\"steps\" must not be empty".to_string());
        }
        items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| self.step(index + 1, item))
            .collect()
    }

    /// One step. Every field is checked even when an earlier one failed;
    /// the step itself is returned only when it has no error.
    fn step(&mut self, number: usize, node: &Spanned<Node>) -> Option<Step> {
        let line = line_of(&node.referenced);
        let Node::Map(entries) = &node.value else {
            self.error(
                line,
                format!(
                    "step #{number} must be a mapping, found {}",
                    describe(&node.value)
                ),
            );
            return None;
        };

        let label = match find(entries, "id").map(|entry| &entry.value.value) {
            Some(Node::Str(id)) => format!("step {id:?}"),
            _ => format!("step #{number}"),
        };
        let scope = Scope { label, line };

        for entry in entries {
            if !STEP_KEYS.contains(&entry.key.value.as_str()) {
                self.error(
                    line_of(&entry.key.referenced),
                    format!(
                        "{}: unknown key {:?}, expected {}",
                        scope.label,
                        entry.key.value,
                        STEP_KEYS.join(", ")
                    ),
                );
            }
        }

        let id = self
            .required_text(entries, "id", &scope)
            .filter(|id| self.check_id(id, entries, &scope));
        let source = self.choice(entries, "source", &SOURCES, &scope);
        let model = self.required_text(entries, "model", &scope);
        let effort = self.choice(entries, "effort", &EFFORTS, &scope);
        let interactive = self.boolean(entries, "interactive", None, &scope);
        let prompt = self.required_text(entries, "prompt", &scope);
        let skills = self.list(entries, "skills", &scope);
        let needs = self.list(entries, "needs", &scope);
        let gate = self.boolean(entries, "gate", Some(false), &scope);
        let for_each = self.optional_text(entries, "for_each", &scope);
        let deliverable = self.optional_text(entries, "deliverable", &scope);

        Some(Step {
            id: id?,
            source: source?,
            model: model?,
            effort: effort?,
            interactive: interactive?,
            gate: gate?,
            skills: skills?,
            needs: needs?,
            for_each: for_each?,
            prompt: prompt?,
            deliverable: deliverable?,
        })
    }

    /// Reports `id` when it does not follow the id rule.
    fn check_id(&mut self, id: &str, entries: &[Entry], scope: &Scope) -> bool {
        let valid = is_valid_id(id);
        if !valid {
            let line = find(entries, "id").and_then(|entry| line_of(&entry.value.referenced));
            self.error(
                line,
                format!(
                    "{}: malformed id {id:?}, use a-z, 0-9 and \"-\", not starting with \"-\"",
                    scope.label
                ),
            );
        }
        valid
    }

    fn missing(&mut self, key: &str, scope: &Scope) {
        self.error(
            scope.line,
            format!("{}: missing required key {key:?}", scope.label),
        );
    }

    fn wrong_type(&mut self, key: &str, expected: &str, entry: &Entry, scope: &Scope) {
        self.error(
            line_of(&entry.value.referenced),
            format!(
                "{}: {key:?} must be {expected}, found {}",
                scope.label,
                describe(&entry.value.value)
            ),
        );
    }

    /// The text of a present key: a non-empty string. `None` once reported.
    fn text_value(&mut self, key: &str, entry: &Entry, scope: &Scope) -> Option<String> {
        match text_of(&entry.value.value) {
            Some(text) if text.trim().is_empty() => {
                self.error(
                    line_of(&entry.value.referenced),
                    format!("{}: {key:?} must not be empty", scope.label),
                );
                None
            }
            Some(text) => Some(text),
            None => {
                self.wrong_type(key, "a string", entry, scope);
                None
            }
        }
    }

    fn required_text(&mut self, entries: &[Entry], key: &str, scope: &Scope) -> Option<String> {
        match find(entries, key) {
            Some(entry) => self.text_value(key, entry, scope),
            None => {
                self.missing(key, scope);
                None
            }
        }
    }

    /// `Some(None)` when the key is absent, `None` once an error is reported.
    fn optional_text(
        &mut self,
        entries: &[Entry],
        key: &str,
        scope: &Scope,
    ) -> Option<Option<String>> {
        match find(entries, key) {
            Some(entry) => self.text_value(key, entry, scope).map(Some),
            None => Some(None),
        }
    }

    /// A required key whose value is one of `accepted`'s names.
    fn choice<T: Copy>(
        &mut self,
        entries: &[Entry],
        key: &str,
        accepted: &[(&str, T)],
        scope: &Scope,
    ) -> Option<T> {
        let Some(entry) = find(entries, key) else {
            self.missing(key, scope);
            return None;
        };
        let names: Vec<&str> = accepted.iter().map(|(name, _)| *name).collect();
        let Node::Str(text) = &entry.value.value else {
            self.wrong_type(key, &format!("one of {}", names.join(", ")), entry, scope);
            return None;
        };
        let found = accepted
            .iter()
            .find(|(name, _)| name == text)
            .map(|(_, value)| *value);
        if found.is_none() {
            self.error(
                line_of(&entry.value.referenced),
                format!(
                    "{}: unknown {key} {text:?}, expected one of {}",
                    scope.label,
                    names.join(", ")
                ),
            );
        }
        found
    }

    /// A boolean key, `true` or `false` exactly. `default` is what an
    /// absent key means; `None` makes the key required.
    fn boolean(
        &mut self,
        entries: &[Entry],
        key: &str,
        default: Option<bool>,
        scope: &Scope,
    ) -> Option<bool> {
        match find(entries, key) {
            Some(entry) => match entry.value.value {
                Node::Bool(flag) => Some(flag),
                _ => {
                    self.wrong_type(key, "true or false", entry, scope);
                    None
                }
            },
            None => {
                if default.is_none() {
                    self.missing(key, scope);
                }
                default
            }
        }
    }

    /// An optional list of non-empty strings, empty when absent. Every bad
    /// item is reported at its own line.
    fn list(&mut self, entries: &[Entry], key: &str, scope: &Scope) -> Option<Vec<String>> {
        let Some(entry) = find(entries, key) else {
            return Some(Vec::new());
        };
        let Node::Seq(items) = &entry.value.value else {
            self.wrong_type(key, "a list", entry, scope);
            return None;
        };
        let mut values = Vec::new();
        let mut valid = true;
        for item in items {
            let line = line_of(&item.referenced);
            match text_of(&item.value) {
                Some(text) if !text.trim().is_empty() => values.push(text),
                Some(_) => {
                    valid = false;
                    self.error(
                        line,
                        format!("{}: {key:?} must not hold an empty string", scope.label),
                    );
                }
                None => {
                    valid = false;
                    self.error(
                        line,
                        format!(
                            "{}: {key:?} must hold strings, found {}",
                            scope.label,
                            describe(&item.value)
                        ),
                    );
                }
            }
        }
        valid.then_some(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors_of(text: &str) -> Vec<TemplateError> {
        check(text).unwrap_err()
    }

    #[test]
    fn errors_are_sorted_by_line_with_the_errors_without_a_line_last() {
        let text = "\
steps:
  - id: a
    source: omp
    model: m
    effort: low
    interactive: true
    prompt: do
    typo: 1
  - id: b
stray: 1
";
        let errors = errors_of(text);

        // `stray` (line 10) is found before the steps, `version` (no
        // line) before both: the order of the result is not the order
        // they were found in.
        let lines: Vec<Option<u32>> = errors.iter().map(|error| error.line).collect();
        let mut expected = vec![Some(8)];
        expected.extend([Some(9); 5]);
        expected.extend([Some(10), None]);
        assert_eq!(lines, expected);
    }

    #[test]
    fn an_unsupported_version_is_reported_alone() {
        let errors = errors_of("version: 2\nunknown: 1\nsteps: not a list\n");

        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].line, Some(1));
        assert!(errors[0].message.contains("version"), "{}", errors[0]);
    }

    #[test]
    fn a_bad_step_does_not_hide_the_errors_of_the_others() {
        let text = "\
version: 1
steps:
  - id: a
    source: nope
    model: m
    effort: low
    interactive: true
    prompt: do
  - id: b
    source: omp
    model: m
    effort: nope
    interactive: true
    prompt: do
";
        let errors = errors_of(text);

        let lines: Vec<Option<u32>> = errors.iter().map(|error| error.line).collect();
        assert_eq!(lines, vec![Some(4), Some(12)]);
    }

    #[test]
    fn a_valid_template_comes_back_with_its_defaults_applied() {
        let text = "\
version: 1
steps:
  - id: only-step
    source: claude-code
    model: anything
    effort: xhigh
    interactive: false
    prompt: Do it.
";
        let template = check(text).unwrap();

        assert_eq!(template.description, None);
        assert_eq!(
            template.steps,
            vec![Step {
                id: "only-step".to_string(),
                source: StepSource::ClaudeCode,
                model: "anything".to_string(),
                effort: Effort::Xhigh,
                interactive: false,
                gate: false,
                skills: Vec::new(),
                needs: Vec::new(),
                for_each: None,
                prompt: "Do it.".to_string(),
                deliverable: None,
            }]
        );
    }
}
