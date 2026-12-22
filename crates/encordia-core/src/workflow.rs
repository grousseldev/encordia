//! Workflow templates (milestone 5, spec #87): [`check`] turns a template's
//! YAML text into the validated [`Template`], or into **every** error it
//! has, each with its line when known (ADR 0007).
//!
//! Pure: no I/O. serde stops at the first error, so a plain
//! `deny_unknown_fields` deserialization cannot list them all. The text is
//! therefore read leniently into a small tree of [`Node`]s, each carrying
//! its position (serde-saphyr's [`Spanned`]), and keys, types and values
//! are then checked by hand, one error per occurrence.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::ops::Range;

use regex::Regex;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_saphyr::{MessageFormatter, Spanned, UserMessageFormatter};
use thiserror::Error;

mod items;
pub(crate) use items::fenced_block;
pub use items::{
    ITEMS_FORMAT_INSTRUCTION, Item, check_items, conflict_instruction, worktree_instruction,
};

/// A validated template: what `.encordia/workflows/<name>.yaml` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub description: Option<String>,
    /// The Start ref (spec #636): the ref a Workflow worktree is created at,
    /// with `{{id}}` markers of `inputs`. `None` when the key is absent.
    pub start_from: Option<String>,
    /// The Workflow inputs the template asks for at launch, in declaration
    /// order (milestone 6i, ADR 0031).
    pub inputs: Vec<WorkflowInput>,
    pub steps: Vec<Step>,
    /// What [`check`] reports on the template without refusing it, in line
    /// order. Always empty for [`check_frozen`].
    pub warnings: Vec<TemplateWarning>,
}

/// A text the user gives once when launching a workflow, which the
/// template asks for with a `question`. Serialized as the API's
/// `WorkflowInput`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct WorkflowInput {
    pub id: String,
    pub question: String,
}

/// One stage of a template, defaults applied. Serialized as the API's
/// `Step`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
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
    /// A repeated step whose items run at the same time (ADR 0013, spec
    /// #138). Only allowed with `for_each`; `false` when the key is absent,
    /// so a Workflow frozen before 6d reads unchanged.
    pub parallel: bool,
    /// The question the user answers at launch (ADR 0011), `null` when the
    /// step asks for none. The text the user gives is the step row's
    /// `input`; it reaches the prompt in place of `{{input}}` or in its own
    /// `## Input` section.
    pub input: Option<String>,
    pub prompt: String,
    pub deliverable: Option<String>,
    /// A regular expression the whole deliverable must match (`^` anchors
    /// it on the start), `null` when the step states none.
    pub deliverable_format: Option<String>,
    pub permissions: Permissions,
    /// The steps whose deliverables this step receives: the listed ones,
    /// or the direct `needs` when the template says nothing.
    pub deliverables_from: Vec<String>,
}

/// A deliverable that does not match the step's `deliverable_format`: its
/// message is the failure reason, naming the pattern and the start of the
/// deliverable.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error(
    "deliverable does not match deliverable_format {pattern:?}: starts with {start:?}{}",
    if *truncated { "…" } else { "" }
)]
pub struct DeliverableFormatMismatch {
    pub pattern: String,
    /// The first 80 characters of the deliverable.
    pub start: String,
    /// Whether the deliverable is longer than `start`.
    pub truncated: bool,
}

impl Step {
    /// `Err` when the step states a `deliverable_format` that `deliverable`
    /// does not match: its message is the failure reason.
    pub fn check_deliverable_format(
        &self,
        deliverable: &str,
    ) -> Result<(), DeliverableFormatMismatch> {
        let Some(pattern) = &self.deliverable_format else {
            return Ok(());
        };
        // The template was validated, so the pattern compiles.
        match Regex::new(pattern) {
            Ok(rule) if !rule.is_match(deliverable) => {}
            _ => return Ok(()),
        }
        Err(DeliverableFormatMismatch {
            pattern: pattern.clone(),
            start: deliverable.chars().take(80).collect(),
            truncated: deliverable.chars().count() > 80,
        })
    }
}

/// The Source a step runs on, named like the CLI's `--source`. Its own
/// type, not [`crate::SourceKind`], which belongs to the session model
/// (and spells oh-my-pi `oh-my-pi`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum StepSource {
    ClaudeCode,
    Omp,
    #[serde(rename = "opencode")]
    OpenCode,
    Copilot,
}

pub(crate) const SOURCES: [(&str, StepSource); 4] = [
    ("claude-code", StepSource::ClaudeCode),
    ("omp", StepSource::Omp),
    ("opencode", StepSource::OpenCode),
    ("copilot", StepSource::Copilot),
];

/// The effort levels both Sources accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    /// The level as templates and both Sources spell it (`--effort`,
    /// `--thinking`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Xhigh => "xhigh",
            Effort::Max => "max",
        }
    }
}

pub(crate) const EFFORTS: [(&str, Effort); 5] = [
    (Effort::Low.as_str(), Effort::Low),
    (Effort::Medium.as_str(), Effort::Medium),
    (Effort::High.as_str(), Effort::High),
    (Effort::Xhigh.as_str(), Effort::Xhigh),
    (Effort::Max.as_str(), Effort::Max),
];

/// How freely a step may act without asking, mapped to each Source's own
/// permission setting when the step runs (ADR 0008).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Permissions {
    /// No permission flag: the Source's own settings apply.
    Default,
    Edits,
    All,
}

pub(crate) const PERMISSIONS: [(&str, Permissions); 3] = [
    ("default", Permissions::Default),
    ("edits", Permissions::Edits),
    ("all", Permissions::All),
];

/// One problem found in a template: `line` is 1-based, `None` when the
/// error belongs to no line (a missing top-level key, say).
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, ts_rs::TS)]
#[error("{message}")]
#[ts(export)]
pub struct TemplateError {
    pub line: Option<u32>,
    pub message: String,
}

/// What `check` reports on a valid template without refusing it (a
/// Template warning): the same shape as a [`TemplateError`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct TemplateWarning {
    pub line: Option<u32>,
    pub message: String,
}

const TOP_LEVEL_KEYS: [&str; 5] = ["version", "description", "start_from", "inputs", "steps"];
const INPUT_KEYS: [&str; 2] = ["id", "question"];
const STEP_KEYS: [&str; 16] = [
    "id",
    "source",
    "model",
    "effort",
    "interactive",
    "input",
    "prompt",
    "skills",
    "needs",
    "gate",
    "for_each",
    "parallel",
    "deliverable",
    "deliverable_format",
    "permissions",
    "deliverables_from",
];

/// One `{{name}}` placeholder of a text (ADR 0011 and 0031): where it is,
/// as a byte range, and the name it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholder {
    pub range: Range<usize>,
    pub name: String,
}

/// Where `text` holds a placeholder, in order: `{{`, optional spaces or
/// tabs, a name that follows the id syntax ([`is_valid_id`]), optional
/// spaces or tabs, `}}`. Case-sensitive, never across a line break;
/// anything else between braces is plain text. The validation and the
/// prompt's substitution both read the placeholders here, so they cannot
/// diverge.
pub fn placeholders(text: &str) -> Vec<Placeholder> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(offset) = text[from..].find("{{") {
        let start = from + offset;
        match placeholder_at(&text[start + 2..]) {
            Some((length, name)) => {
                found.push(Placeholder {
                    range: start..start + 2 + length,
                    name,
                });
                from = start + 2 + length;
            }
            None => from = start + 1,
        }
    }
    found
}

/// `text` with each placeholder replaced, in one pass, by the text of the
/// Workflow input it names in `inputs`; the inserted texts are not scanned
/// again, and a placeholder naming no text stays as written.
pub fn substitute_inputs(text: &str, inputs: &BTreeMap<String, String>) -> String {
    let mut result = String::new();
    let mut from = 0;
    for placeholder in placeholders(text) {
        if let Some(value) = inputs.get(&placeholder.name) {
            result.push_str(&text[from..placeholder.range.start]);
            result.push_str(value);
            from = placeholder.range.end;
        }
    }
    result.push_str(&text[from..]);
    result
}

/// The length of what follows a `{{` up to the end of its `}}` and the
/// name it holds, when it completes a placeholder.
fn placeholder_at(rest: &str) -> Option<(usize, String)> {
    let after_open = rest.trim_start_matches([' ', '\t']);
    let name_length = after_open
        .find(|c: char| !is_id_char(c))
        .unwrap_or(after_open.len());
    let name = &after_open[..name_length];
    if !is_valid_id(name) {
        return None;
    }
    let after_close = after_open[name_length..]
        .trim_start_matches([' ', '\t'])
        .strip_prefix("}}")?;
    Some((rest.len() - after_close.len(), name.to_string()))
}

/// The step id rule, as error messages state it. Template names follow it
/// too.
pub const ID_RULE: &str = "use a-z, 0-9 and \"-\", not starting with \"-\"";

/// Whether `id` follows the step id rule ([`ID_RULE`]): one or more of
/// `a-z`, `0-9` and `-`, not starting with `-`.
pub fn is_valid_id(id: &str) -> bool {
    !id.starts_with('-') && !id.is_empty() && id.chars().all(is_id_char)
}

/// A character the id rule allows: `a-z`, `0-9` or `-`.
fn is_id_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'
}

/// Validates a template's text. A template with any error is invalid as a
/// whole: the result is the template, or every error, sorted by line with
/// the errors that have no line last. `skills` is the set of skill names
/// the repository has: this module never touches the disk.
pub fn check(text: &str, skills: &HashSet<String>) -> Result<Template, Vec<TemplateError>> {
    check_with_shared_skills(text, skills, &SharedSkills::default())
}

/// The Shared skills a project's Includes bring (spec #651): the skill names
/// of each cached Include by alias, and the aliases not fetched yet, whose
/// skills cannot be checked.
#[derive(Debug, Clone, Default)]
pub struct SharedSkills {
    pub fetched: HashMap<String, HashSet<String>>,
    pub not_fetched: HashSet<String>,
}

/// [`check`] with the Shared skills a local template may name as
/// `<alias>/<skill>`.
pub fn check_with_shared_skills(
    text: &str,
    skills: &HashSet<String>,
    shared: &SharedSkills,
) -> Result<Template, Vec<TemplateError>> {
    check_against(text, Some(skills), shared)
}

/// Reads the text of a template that was valid when it was frozen (a
/// Workflow keeps it as it was at launch): every check of [`check`] but
/// the existence of its skills, which belong to the repository as it is
/// now, not as it was.
pub fn check_frozen(text: &str) -> Result<Template, Vec<TemplateError>> {
    check_against(text, None, &SharedSkills::default())
}

/// [`check`] and [`check_frozen`]: `skills` `None` does not look for the
/// skills a step lists.
fn check_against(
    text: &str,
    skills: Option<&HashSet<String>>,
    shared: &SharedSkills,
) -> Result<Template, Vec<TemplateError>> {
    let root = match parse(text) {
        Ok(root) => root,
        Err(err) => return Err(vec![invalid_yaml(&err)]),
    };

    let mut checker = Checker {
        strict: skills.is_some(),
        shared: shared.clone(),
        ..Checker::default()
    };
    let template = checker.template(&root, skills);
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

/// The `description` of a template's text, when it can be read even though
/// the template is invalid (a typo in a step does not hide it). `None`
/// for a text that is not YAML, not a mapping, or whose `description` is
/// absent or not a string. Pure, like [`check`].
pub fn description_of(text: &str) -> Option<String> {
    let root = parse(text).ok()?;
    let Node::Map(entries) = &root.value else {
        return None;
    };
    match &find(entries, "description")?.value.value {
        Node::Str(text) => Some(text.clone()),
        _ => None,
    }
}

/// The text read leniently, with booleans only `true` and `false`.
pub(crate) fn parse(text: &str) -> Result<Spanned<Node>, serde_saphyr::Error> {
    let options = serde_saphyr::options! { strict_booleans: true };
    serde_saphyr::from_str_with_options::<Spanned<Node>>(text, options)
}

/// The error for a text serde-saphyr cannot read at all.
pub(crate) fn invalid_yaml(err: &serde_saphyr::Error) -> TemplateError {
    TemplateError {
        line: err.location().and_then(|location| line_of(&location)),
        message: format!("invalid YAML: {}", UserMessageFormatter.format_message(err)),
    }
}

pub(crate) fn line_of(location: &serde_saphyr::Location) -> Option<u32> {
    u32::try_from(location.line()).ok().filter(|line| *line > 0)
}

/// What a YAML value is, without its meaning for a template. Scalars keep
/// the type YAML gives them (`maybe` is a string, `true` a boolean).
#[derive(Debug)]
pub(crate) enum Node {
    Null,
    Bool(bool),
    Int(i128),
    Float,
    Str(String),
    Seq(Vec<Spanned<Node>>),
    Map(Vec<Entry>),
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) key: Spanned<String>,
    pub(crate) value: Spanned<Node>,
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
pub(crate) fn describe(node: &Node) -> String {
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

/// A string's text. A number is not text, even where a string is expected:
/// YAML reads `0x10` as 16 and `007` as 7, so taking it as text would
/// silently change what the template says (ADR 0007).
pub(crate) fn text_of(node: &Node) -> Option<String> {
    match node {
        Node::Str(text) => Some(text.clone()),
        _ => None,
    }
}

/// [`describe`] for a value found where text is expected, with the way
/// out for a number: quoting it.
pub(crate) fn describe_as_text(node: &Node) -> String {
    match node {
        Node::Int(_) | Node::Float => {
            format!("{} (quote it to use it as text)", describe(node))
        }
        other => describe(other),
    }
}

pub(crate) fn find<'a>(entries: &'a [Entry], key: &str) -> Option<&'a Entry> {
    entries.iter().find(|entry| entry.key.value == key)
}

/// Where a step's errors are reported: the step's name in messages and
/// its line.
struct Scope {
    label: String,
    line: Option<u32>,
}

/// A name written in a list (or as `for_each`) and the line it is on.
struct Located {
    name: String,
    line: Option<u32>,
}

/// Where a valid step's references sit, for the checks across steps.
struct Refs {
    needs: Vec<Located>,
    skills: Vec<Located>,
    for_each: Option<Located>,
    /// `None` when the key is absent (the step's direct `needs` apply).
    deliverables_from: Option<Vec<Located>>,
}

/// What the cross-step checks need to know of one entry of `steps`.
struct Parsed {
    /// `step "id"` (or `step #n`), as in the step's own messages.
    label: String,
    line: Option<u32>,
    /// The id when it follows the id rule, even if the step has other
    /// errors: such a step is still a reference target.
    id: Option<String>,
    /// The step, when it has no error of its own; its references are only
    /// checked then.
    step: Option<(Step, Refs)>,
}

#[derive(Default)]
struct Checker {
    errors: Vec<TemplateError>,
    /// Whether the template is checked as the repository holds it
    /// ([`check`]) rather than frozen ([`check_frozen`]): only then are
    /// Template warnings recorded and are a placeholder naming no input and
    /// an input no prompt uses errors (an archived Workflow may hold a
    /// literal `{{foo}}`).
    strict: bool,
    /// The Shared skills a step may name as `<alias>/<skill>`.
    shared: SharedSkills,
    warnings: Vec<TemplateWarning>,
    /// The ids the template declares in `inputs`, with the line of their
    /// entry.
    declared: HashMap<String, Option<u32>>,
    /// The names the `prompt`s of the steps use as placeholders.
    used: HashSet<String>,
}

impl Checker {
    fn error(&mut self, line: Option<u32>, message: String) {
        self.errors.push(TemplateError { line, message });
    }

    fn warning(&mut self, line: Option<u32>, message: String) {
        if self.strict {
            self.warnings.push(TemplateWarning { line, message });
        }
    }

    /// Records `id` in `seen` (with its `line`) on its first use and says
    /// so; a later use is a `duplicate <kind> id` error on its own line,
    /// naming the first one's line when it has one.
    fn first_use(
        &mut self,
        kind: &str,
        id: &str,
        line: Option<u32>,
        label: &str,
        seen: &mut HashMap<String, Option<u32>>,
    ) -> bool {
        match seen.get(id) {
            Some(Some(first)) => self.error(
                line,
                format!("{label}: duplicate {kind} id, already used at line {first}"),
            ),
            Some(None) => self.error(line, format!("{label}: duplicate {kind} id")),
            None => {
                seen.insert(id.to_string(), line);
                return true;
            }
        }
        false
    }

    fn template(
        &mut self,
        root: &Spanned<Node>,
        skills: Option<&HashSet<String>>,
    ) -> Option<Template> {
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

        let inputs = self.inputs(entries);
        let start_from = self.start_from(entries);
        let parsed = self.steps(entries);
        self.unused_inputs();
        self.references(&parsed, skills);
        self.cycles(&parsed);
        let steps = parsed
            .into_iter()
            .filter_map(|parsed| parsed.step.map(|(step, _)| step))
            .collect();
        let mut warnings = std::mem::take(&mut self.warnings);
        warnings.sort_by_key(|warning| (warning.line.is_none(), warning.line));
        Some(Template {
            description,
            start_from,
            inputs,
            steps,
            warnings,
        })
    }

    /// The optional `start_from` string: its markers must be declared
    /// inputs, and each one counts as a use of its input.
    fn start_from(&mut self, entries: &[Entry]) -> Option<String> {
        let entry = find(entries, "start_from")?;
        let line = line_of(&entry.key.referenced);
        let Node::Str(text) = &entry.value.value else {
            self.error(
                line_of(&entry.value.referenced),
                format!(
                    "\"start_from\" must be a string, found {}",
                    describe(&entry.value.value)
                ),
            );
            return None;
        };
        for placeholder in placeholders(text) {
            self.used.insert(placeholder.name.clone());
            if self.strict && !self.declared.contains_key(&placeholder.name) {
                self.error(
                    line,
                    format!(
                        "\"start_from\" uses {{{{{}}}}}, which names no input",
                        placeholder.name
                    ),
                );
            }
        }
        Some(text.clone())
    }

    /// The `inputs` list: every entry is checked, the valid ones are
    /// kept in order. Absent means none.
    fn inputs(&mut self, entries: &[Entry]) -> Vec<WorkflowInput> {
        let Some(entry) = find(entries, "inputs") else {
            return Vec::new();
        };
        let Node::Seq(items) = &entry.value.value else {
            self.error(
                line_of(&entry.value.referenced),
                format!(
                    "\"inputs\" must be a list of inputs, found {}",
                    describe(&entry.value.value)
                ),
            );
            return Vec::new();
        };
        let mut first_lines: HashMap<String, Option<u32>> = HashMap::new();
        let kept = items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| self.input(index + 1, item, &mut first_lines))
            .collect();
        self.declared = first_lines;
        kept
    }

    /// One entry of `inputs`, labelled like a step. `first_lines` holds
    /// the line of each id seen so far, for the duplicates.
    fn input(
        &mut self,
        number: usize,
        node: &Spanned<Node>,
        first_lines: &mut HashMap<String, Option<u32>>,
    ) -> Option<WorkflowInput> {
        let line = line_of(&node.referenced);
        let Node::Map(entries) = &node.value else {
            self.error(
                line,
                format!(
                    "input #{number} must be a mapping, found {}",
                    describe(&node.value)
                ),
            );
            return None;
        };

        let label = match find(entries, "id").map(|entry| &entry.value.value) {
            Some(Node::Str(id)) => format!("input {id:?}"),
            _ => format!("input #{number}"),
        };
        let scope = Scope { label, line };

        for entry in entries {
            if !INPUT_KEYS.contains(&entry.key.value.as_str()) {
                self.error(
                    line_of(&entry.key.referenced),
                    format!(
                        "{}: unknown key {:?}, expected {}",
                        scope.label,
                        entry.key.value,
                        INPUT_KEYS.join(", ")
                    ),
                );
            }
        }

        let id = self
            .required_text(entries, "id", &scope)
            .filter(|id| self.check_id(id, entries, &scope))
            .filter(|id| self.check_input_id(id, entries, first_lines, &scope));
        let question = self.required_text(entries, "question", &scope);
        Some(WorkflowInput {
            id: id?,
            question: question?,
        })
    }

    /// Reports the reserved id `input` (it keeps meaning the Step input)
    /// and an id an earlier entry already declared.
    fn check_input_id(
        &mut self,
        id: &str,
        entries: &[Entry],
        first_lines: &mut HashMap<String, Option<u32>>,
        scope: &Scope,
    ) -> bool {
        if id == "input" {
            let line = find(entries, "id").and_then(|entry| line_of(&entry.value.referenced));
            self.error(
                line,
                format!(
                    "{}: the id \"input\" is reserved for the Step input ({{{{input}}}})",
                    scope.label
                ),
            );
            return false;
        }
        self.first_use("input", id, scope.line, &scope.label, first_lines)
    }

    /// Reports each declared input that no step's `prompt` uses, on its
    /// entry's line: the user would be asked a question whose answer goes
    /// nowhere. A placeholder in a `deliverable` is no use.
    fn unused_inputs(&mut self) {
        if !self.strict {
            return;
        }
        let mut unused: Vec<(String, Option<u32>)> = self
            .declared
            .iter()
            .filter(|(id, _)| !self.used.contains(*id))
            .map(|(id, line)| (id.clone(), *line))
            .collect();
        unused.sort_by_key(|(_, line)| *line);
        for (id, line) in unused {
            self.error(line, format!("input {id:?} is used by no step prompt"));
        }
    }

    fn steps(&mut self, entries: &[Entry]) -> Vec<Parsed> {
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
            .map(|(index, item)| self.step(index + 1, item))
            .collect()
    }

    /// One step. Every field is checked even when an earlier one failed;
    /// the step itself is kept only when it has no error.
    fn step(&mut self, number: usize, node: &Spanned<Node>) -> Parsed {
        let line = line_of(&node.referenced);
        let Node::Map(entries) = &node.value else {
            self.error(
                line,
                format!(
                    "step #{number} must be a mapping, found {}",
                    describe(&node.value)
                ),
            );
            return Parsed {
                label: format!("step #{number}"),
                line,
                id: None,
                step: None,
            };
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
        let source = self.choice(entries, "source", &SOURCES, None, &scope);
        let model = self.required_text(entries, "model", &scope);
        let model = match (source, model) {
            (Some(StepSource::OpenCode), Some(model)) => self
                .opencode_model(entries, &model, &scope)
                .then_some(model),
            (_, model) => model,
        };
        let effort = self.choice(entries, "effort", &EFFORTS, None, &scope);
        let interactive = self.boolean(entries, "interactive", None, &scope);
        let prompt = self.required_text(entries, "prompt", &scope);
        let skills = self.list(entries, "skills", &scope);
        let needs = self.list(entries, "needs", &scope);
        let gate = self.boolean(entries, "gate", Some(false), &scope);
        // Ending an interactive step approves it (ADR 0009): a gate would
        // ask for the same decision twice.
        let gate = match (interactive, gate) {
            (Some(true), Some(true)) => {
                let line = find(entries, "gate").and_then(|e| line_of(&e.value.referenced));
                self.error(
                    line,
                    format!(
                        "{}: an interactive step has no \"gate\": ending it approves it, \
                         remove \"gate: true\"",
                        scope.label
                    ),
                );
                None
            }
            _ => gate,
        };
        let for_each = self.optional_text(entries, "for_each", &scope);
        let parallel = self.parallel(entries, &scope);
        let input = self.optional_text(entries, "input", &scope);
        // The Step input is deprecated (spec #314): reported, never refused.
        if matches!(input, Some(Some(_))) {
            let line = find(entries, "input").and_then(|e| line_of(&e.value.referenced));
            self.warning(
                line,
                format!(
                    "{}: \"input\" is deprecated: declare it in \"inputs\" and use {{{{<id>}}}} in the prompt",
                    scope.label
                ),
            );
        }
        let deliverable = self.optional_text(entries, "deliverable", &scope);
        let deliverable_format = self.deliverable_format(entries, &scope);
        let permissions = self.choice(
            entries,
            "permissions",
            &PERMISSIONS,
            Some(Permissions::Default),
            &scope,
        );
        let permissions = match (source, interactive, permissions) {
            (Some(StepSource::OpenCode), Some(interactive), Some(permissions)) => self
                .opencode_permissions(entries, interactive, permissions, &scope)
                .then_some(permissions),
            (_, _, permissions) => permissions,
        };
        // `Some(None)`: absent, the direct `needs` (resolved below).
        let deliverables_from = match find(entries, "deliverables_from") {
            Some(_) => self.list(entries, "deliverables_from", &scope).map(Some),
            None => Some(None),
        };

        // A placeholder nobody fills would reach the session as written.
        if let Some(prompt) = &prompt {
            let line = find(entries, "prompt").and_then(|e| line_of(&e.value.referenced));
            let mut seen: Vec<String> = Vec::new();
            for placeholder in placeholders(prompt) {
                if seen.contains(&placeholder.name) {
                    continue;
                }
                seen.push(placeholder.name.clone());
                self.used.insert(placeholder.name.clone());
                if placeholder.name == "input" {
                    if find(entries, "input").is_none() {
                        self.error(
                            line,
                            format!(
                                "{}: \"prompt\" uses {{{{input}}}} but the step has no \"input\"",
                                scope.label
                            ),
                        );
                    }
                } else if self.strict && !self.declared.contains_key(&placeholder.name) {
                    self.error(
                        line,
                        format!(
                            "{}: \"prompt\" uses {{{{{}}}}}, which names no input",
                            scope.label, placeholder.name
                        ),
                    );
                }
            }
        }

        let for_each_line = find(entries, "for_each").and_then(|e| line_of(&e.value.referenced));
        let step = match (
            id.clone(),
            source,
            model,
            effort,
            interactive,
            gate,
            skills,
            needs,
            for_each,
            parallel,
            input,
            prompt,
            deliverable,
            deliverable_format,
            permissions,
            deliverables_from,
        ) {
            (
                Some(id),
                Some(source),
                Some(model),
                Some(effort),
                Some(interactive),
                Some(gate),
                Some(skills),
                Some(needs),
                Some(for_each),
                Some(parallel),
                Some(input),
                Some(prompt),
                Some(deliverable),
                Some(deliverable_format),
                Some(permissions),
                Some(deliverables_from),
            ) => {
                let names = |located: &[Located]| -> Vec<String> {
                    located.iter().map(|item| item.name.clone()).collect()
                };
                // `for_each` implies the dependency on its step (ADR 0010):
                // appended after the listed needs, once.
                let mut all_needs = names(&needs);
                if let Some(repeated) = &for_each
                    && !all_needs.contains(repeated)
                {
                    all_needs.push(repeated.clone());
                }
                let step = Step {
                    id,
                    source,
                    model,
                    effort,
                    interactive,
                    gate,
                    skills: names(&skills),
                    deliverables_from: match &deliverables_from {
                        Some(listed) => names(listed),
                        None => all_needs.clone(),
                    },
                    needs: all_needs,
                    for_each: for_each.clone(),
                    parallel,
                    input,
                    prompt,
                    deliverable,
                    deliverable_format,
                    permissions,
                };
                let refs = Refs {
                    needs,
                    skills,
                    for_each: for_each.map(|name| Located {
                        name,
                        line: for_each_line,
                    }),
                    deliverables_from,
                };
                Some((step, refs))
            }
            _ => None,
        };
        Parsed {
            label: scope.label,
            line,
            id,
            step,
        }
    }

    /// An OpenCode step's `model` is `provider/model` with no `#` (the
    /// variant comes from `effort`; ADR 0026). Reports it when not.
    fn opencode_model(&mut self, entries: &[Entry], model: &str, scope: &Scope) -> bool {
        let line = find(entries, "model").and_then(|e| line_of(&e.value.referenced));
        match opencode_model_problem(model, "step") {
            Some(problem) => {
                self.error(line, format!("{}: {problem}", scope.label));
                false
            }
            None => true,
        }
    }

    /// OpenCode has no `edits` permissions, and an interactive OpenCode
    /// step takes `default` only (ADR 0026). Reports it when not.
    fn opencode_permissions(
        &mut self,
        entries: &[Entry],
        interactive: bool,
        permissions: Permissions,
        scope: &Scope,
    ) -> bool {
        let line = find(entries, "permissions").and_then(|e| line_of(&e.value.referenced));
        match opencode_permissions_problem(interactive, permissions) {
            Some(problem) => {
                self.error(line, format!("{}: {problem}", scope.label));
                false
            }
            None => true,
        }
    }

    /// Reports `id` when it does not follow the id rule.
    fn check_id(&mut self, id: &str, entries: &[Entry], scope: &Scope) -> bool {
        let valid = is_valid_id(id);
        if !valid {
            let line = find(entries, "id").and_then(|entry| line_of(&entry.value.referenced));
            self.error(
                line,
                format!("{}: malformed id {id:?}, {ID_RULE}", scope.label),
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
                self.error(
                    line_of(&entry.value.referenced),
                    format!(
                        "{}: {key:?} must be a string, found {}",
                        scope.label,
                        describe_as_text(&entry.value.value)
                    ),
                );
                None
            }
        }
    }

    /// The `deliverable_format` key: a text that compiles as a regular
    /// expression. `Some(None)` when absent.
    fn deliverable_format(&mut self, entries: &[Entry], scope: &Scope) -> Option<Option<String>> {
        let format = self.optional_text(entries, "deliverable_format", scope)?;
        let Some(pattern) = &format else {
            return Some(None);
        };
        match Regex::new(pattern) {
            Ok(_) => Some(format),
            Err(err) => {
                let line =
                    find(entries, "deliverable_format").and_then(|e| line_of(&e.value.referenced));
                let reason = err.to_string().replace('\n', " ");
                self.error(
                    line,
                    format!(
                        "{}: \"deliverable_format\" is not a valid regular expression: {reason}",
                        scope.label
                    ),
                );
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

    /// A key whose value is one of `accepted`'s names. `default` is what
    /// an absent key means; `None` makes the key required.
    fn choice<T: Copy>(
        &mut self,
        entries: &[Entry],
        key: &str,
        accepted: &[(&str, T)],
        default: Option<T>,
        scope: &Scope,
    ) -> Option<T> {
        let Some(entry) = find(entries, key) else {
            if default.is_none() {
                self.missing(key, scope);
            }
            return default;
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

    /// `parallel`: a boolean, only on a step with `for_each` (whatever its
    /// value elsewhere). `false` when absent.
    fn parallel(&mut self, entries: &[Entry], scope: &Scope) -> Option<bool> {
        match (find(entries, "parallel"), find(entries, "for_each")) {
            (Some(entry), None) => {
                self.error(
                    line_of(&entry.value.referenced),
                    format!(
                        "{}: \"parallel\" is only allowed on a step with \"for_each\"",
                        scope.label
                    ),
                );
                None
            }
            _ => self.boolean(entries, "parallel", Some(false), scope),
        }
    }

    /// An optional list of non-empty strings, empty when absent. Every bad
    /// item is reported at its own line.
    fn list(&mut self, entries: &[Entry], key: &str, scope: &Scope) -> Option<Vec<Located>> {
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
                Some(text) if !text.trim().is_empty() => values.push(Located { name: text, line }),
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
                            describe_as_text(&item.value)
                        ),
                    );
                }
            }
        }
        valid.then_some(values)
    }
}

/// Why `model` is no OpenCode model (`provider/model`, no `#`: the variant
/// comes from `effort`, ADR 0026), `None` when it is one. `what` names the
/// session it is for (`step`, `agent`) in the message.
pub(crate) fn opencode_model_problem(model: &str, what: &str) -> Option<String> {
    if model.contains('#') {
        return Some(format!(
            "\"model\" must not contain \"#\" for an OpenCode {what} (the variant comes from \"effort\"), found {model:?}"
        ));
    }
    let valid = model
        .split_once('/')
        .is_some_and(|(provider, name)| !provider.is_empty() && !name.is_empty());
    if valid {
        None
    } else {
        Some(format!(
            "\"model\" must be \"provider/model\" for an OpenCode {what}, found {model:?}"
        ))
    }
}

/// Why `permissions` are none OpenCode takes (no `edits`, and an interactive
/// session takes `default` only, ADR 0026), `None` when it takes them.
pub(crate) fn opencode_permissions_problem(
    interactive: bool,
    permissions: Permissions,
) -> Option<String> {
    match (interactive, permissions) {
        (_, Permissions::Default) => None,
        (true, _) => {
            Some("an interactive OpenCode step only takes permissions \"default\"".to_string())
        }
        (false, Permissions::Edits) => {
            Some("OpenCode has no \"edits\" permissions, use default or all".to_string())
        }
        (false, Permissions::All) => None,
    }
}

/// Every step `id` depends on, directly or through other steps' `needs`.
/// A cycle is tolerated (it is reported elsewhere): `id` itself is an
/// ancestor only when a cycle leads back to it.
fn ancestors_of(id: &str, needs_of: &HashMap<String, Vec<String>>) -> HashSet<String> {
    let mut found = HashSet::new();
    let mut pending: Vec<String> = needs_of.get(id).cloned().unwrap_or_default();
    while let Some(next) = pending.pop() {
        if found.insert(next.clone()) {
            pending.extend(needs_of.get(&next).cloned().unwrap_or_default());
        }
    }
    found
}

impl Checker {
    /// The checks that need the other steps or the repository's skills:
    /// duplicate ids, unknown or repeated names in `needs`, `for_each`,
    /// `skills` and `deliverables_from`, a `deliverables_from` step that is
    /// not an ancestor.
    fn references(&mut self, steps: &[Parsed], skills: Option<&HashSet<String>>) {
        let mut ids: HashMap<String, Option<u32>> = HashMap::new();
        for parsed in steps {
            let Some(id) = &parsed.id else { continue };
            self.first_use("step", id, parsed.line, &parsed.label, &mut ids);
        }

        // The `needs` of the steps that parsed, for the ancestors of a
        // step (`deliverables_from`).
        let needs_of: HashMap<String, Vec<String>> = steps
            .iter()
            .filter_map(|parsed| parsed.step.as_ref())
            .map(|(step, _)| (step.id.clone(), step.needs.clone()))
            .collect();

        // The steps that repeat over another one: the items of a step are
        // listed by a step that runs once.
        let repeated: HashSet<String> = steps
            .iter()
            .filter_map(|parsed| parsed.step.as_ref())
            .filter(|(_, refs)| refs.for_each.is_some())
            .map(|(step, _)| step.id.clone())
            .collect();

        for parsed in steps {
            let Some((step, refs)) = &parsed.step else {
                continue;
            };
            let label = &parsed.label;

            let mut seen = HashSet::new();
            for need in &refs.needs {
                if !seen.insert(need.name.clone()) {
                    self.error(
                        need.line,
                        format!("{label}: \"needs\" lists {:?} twice", need.name),
                    );
                } else if !ids.contains_key(&need.name) {
                    self.error(
                        need.line,
                        format!(
                            "{label}: \"needs\" names {:?}, which is not a step",
                            need.name
                        ),
                    );
                }
            }

            if let Some(for_each) = &refs.for_each {
                if !ids.contains_key(&for_each.name) {
                    self.error(
                        for_each.line,
                        format!(
                            "{label}: \"for_each\" names {:?}, which is not a step",
                            for_each.name
                        ),
                    );
                } else if repeated.contains(&for_each.name) {
                    self.error(
                        for_each.line,
                        format!(
                            "{label}: \"for_each\" names {:?}, which is itself repeated: add a step that needs {:?} and lists the items",
                            for_each.name, for_each.name
                        ),
                    );
                }
            }

            if let Some(deliverables) = &refs.deliverables_from {
                let ancestors = ancestors_of(&step.id, &needs_of);
                let mut seen = HashSet::new();
                for entry in deliverables {
                    if !seen.insert(entry.name.clone()) {
                        self.error(
                            entry.line,
                            format!(
                                "{label}: \"deliverables_from\" lists {:?} twice",
                                entry.name
                            ),
                        );
                    } else if !ids.contains_key(&entry.name) {
                        self.error(
                            entry.line,
                            format!(
                                "{label}: \"deliverables_from\" names {:?}, which is not a step",
                                entry.name
                            ),
                        );
                    } else if !ancestors.contains(&entry.name) {
                        self.error(
                            entry.line,
                            format!(
                                "{label}: \"deliverables_from\" names {:?}, which is not a step this step depends on",
                                entry.name
                            ),
                        );
                    }
                }
            }

            let mut seen = HashSet::new();
            for skill in &refs.skills {
                if !seen.insert(skill.name.clone()) {
                    self.error(
                        skill.line,
                        format!("{label}: \"skills\" lists {:?} twice", skill.name),
                    );
                } else if let Some(problem) =
                    skills.and_then(|skills| self.skill_problem(skills, &skill.name))
                {
                    self.error(skill.line, format!("{label}: {problem}"));
                }
            }
        }
    }

    /// Why `name` is no skill of the repository nor a Shared skill, `None`
    /// when it is one. `<alias>/<skill>` names a Shared skill; an alias not
    /// fetched yet cannot be checked and is reported as such.
    fn skill_problem(&self, skills: &HashSet<String>, name: &str) -> Option<String> {
        let Some((alias, skill)) = name.split_once('/') else {
            return (!skills.contains(name)).then(|| {
                format!("skill {name:?} not found in .agents/skills/ or .claude/skills/")
            });
        };
        if let Some(fetched) = self.shared.fetched.get(alias) {
            return (!fetched.contains(skill))
                .then(|| format!("skill {name:?} not found in the Include {alias:?}"));
        }
        if self.shared.not_fetched.contains(alias) {
            return Some(format!(
                "skill {name:?} cannot be checked: the Include {alias:?} is not fetched"
            ));
        }
        Some(format!(
            "skill {name:?} names the unknown Include {alias:?}"
        ))
    }

    /// One error per dependency cycle among the steps that parsed, naming
    /// its steps from the first of them in template order.
    fn cycles(&mut self, steps: &[Parsed]) {
        let nodes: Vec<CycleNode> = steps
            .iter()
            .filter_map(|parsed| {
                parsed.step.as_ref().map(|(step, _)| CycleNode {
                    id: step.id.clone(),
                    line: parsed.line,
                    needs: step.needs.clone(),
                })
            })
            .collect();
        self.cycles_among(&nodes, "step");
    }

    /// One error per dependency cycle among `nodes` (`what`: "step" or
    /// "item"), naming them from the first of them in order.
    fn cycles_among(&mut self, nodes: &[CycleNode], what: &str) {
        let mut index_of: HashMap<String, usize> = HashMap::new();
        for (index, node) in nodes.iter().enumerate() {
            index_of.entry(node.id.clone()).or_insert(index);
        }
        let edges: Vec<Vec<usize>> = nodes
            .iter()
            .map(|node| {
                let mut targets = Vec::new();
                for need in &node.needs {
                    if let Some(target) = index_of.get(need)
                        && !targets.contains(target)
                    {
                        targets.push(*target);
                    }
                }
                targets
            })
            .collect();

        let mut search = CycleSearch {
            edges,
            state: vec![Visit::New; nodes.len()],
            stack: Vec::new(),
            cycles: Vec::new(),
        };
        for start in 0..nodes.len() {
            search.visit(start);
        }

        for mut cycle in search.cycles {
            let first = cycle.iter().enumerate().min_by_key(|(_, node)| **node);
            if let Some((position, _)) = first {
                cycle.rotate_left(position);
            }
            let mut names: Vec<String> = cycle.iter().map(|node| nodes[*node].id.clone()).collect();
            names.push(names[0].clone());
            self.error(
                nodes[cycle[0]].line,
                format!(
                    "dependency cycle: {} (each {what} needs the next one)",
                    names.join(" -> ")
                ),
            );
        }
    }
}

/// A step or an item, as the cycle search sees it.
struct CycleNode {
    id: String,
    line: Option<u32>,
    needs: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Visit {
    New,
    OnStack,
    Done,
}

/// Depth-first search for the cycles of the `needs` graph: each edge back
/// to a step still on the stack closes one cycle.
struct CycleSearch {
    edges: Vec<Vec<usize>>,
    state: Vec<Visit>,
    stack: Vec<usize>,
    cycles: Vec<Vec<usize>>,
}

impl CycleSearch {
    fn visit(&mut self, node: usize) {
        if self.state[node] != Visit::New {
            return;
        }
        self.state[node] = Visit::OnStack;
        self.stack.push(node);
        for target in self.edges[node].clone() {
            match self.state[target] {
                Visit::New => self.visit(target),
                Visit::OnStack => {
                    if let Some(from) = self.stack.iter().position(|n| *n == target) {
                        self.cycles.push(self.stack[from..].to_vec());
                    }
                }
                Visit::Done => {}
            }
        }
        self.stack.pop();
        self.state[node] = Visit::Done;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors_of(text: &str) -> Vec<TemplateError> {
        check(text, &HashSet::new()).unwrap_err()
    }

    /// A step with every required key valid; `extra` adds lines to it.
    fn step(id: &str, extra: &str) -> String {
        let extra: String = extra.lines().map(|line| format!("    {line}\n")).collect();
        format!(
            "  - id: {id}\n{extra}    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: do\n"
        )
    }

    fn template_of(steps: &[String]) -> String {
        format!("version: 1\nsteps:\n{}", steps.concat())
    }

    fn messages(errors: &[TemplateError]) -> Vec<String> {
        errors
            .iter()
            .map(|error| match error.line {
                Some(line) => format!("{line}: {}", error.message),
                None => error.message.clone(),
            })
            .collect()
    }

    #[test]
    fn a_deliverable_format_that_is_not_a_regular_expression_is_rejected_naming_the_step() {
        let text = template_of(&[step("a", "deliverable_format: '^Statut (OK'")]);

        let errors = messages(&errors_of(&text));

        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0]
                .contains("step \"a\": \"deliverable_format\" is not a valid regular expression"),
            "{errors:?}"
        );
    }

    #[test]
    fn a_valid_deliverable_format_is_kept_and_checks_the_start_of_the_deliverable() {
        let text = template_of(&[step("a", "deliverable_format: '^Statut : OK'")]);
        let template = check(&text, &HashSet::new()).unwrap();
        let step = &template.steps[0];

        assert_eq!(step.deliverable_format.as_deref(), Some("^Statut : OK"));
        assert_eq!(
            step.check_deliverable_format("Statut : OK — done\n## Rest"),
            Ok(())
        );
        let reason = step
            .check_deliverable_format("Statut : BLOQUÉ — no")
            .unwrap_err()
            .to_string();
        assert!(
            reason.contains("^Statut : OK") && reason.contains("Statut : BLOQUÉ"),
            "{reason}"
        );
    }

    #[test]
    fn several_cycles_are_reported_separately_each_at_its_first_step_in_template_order() {
        // b -> c -> b, then a -> a (a needs itself), then d -> e -> f -> d.
        let text = template_of(&[
            step("b", "needs: [c]"),
            step("c", "needs: [b]"),
            step("a", "needs: [a]"),
            step("f", "needs: [d]"),
            step("d", "needs: [e]"),
            step("e", "needs: [f]"),
        ]);
        let errors = errors_of(&text);

        let cycles: Vec<&TemplateError> = errors
            .iter()
            .filter(|error| error.message.contains("cycle"))
            .collect();
        assert_eq!(cycles.len(), 3, "{errors:?}");
        assert_eq!(cycles[0].line, Some(3), "{cycles:?}");
        assert!(cycles[0].message.contains("b -> c -> b"), "{cycles:?}");
        assert_eq!(cycles[1].line, Some(17), "{cycles:?}");
        assert!(cycles[1].message.contains("a -> a"), "{cycles:?}");
        // Named from the first of its steps in template order: f, not d.
        assert_eq!(cycles[2].line, Some(24), "{cycles:?}");
        assert!(cycles[2].message.contains("f -> d -> e -> f"), "{cycles:?}");
    }

    #[test]
    fn a_step_with_errors_still_provides_its_id_and_does_not_hide_reference_errors_elsewhere() {
        let text = template_of(&[
            // Bad effort, but a valid id: `b` may need it.
            step("a", "effort: nope").replace("    effort: low\n", ""),
            step("b", "needs: [a, ghost]"),
        ]);
        let errors = errors_of(&text);

        let found = messages(&errors);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains("unknown effort"), "{found:?}");
        assert!(
            found[1].contains("ghost") && !found[1].contains("\"a\""),
            "{found:?}"
        );
    }

    #[test]
    fn a_step_with_an_invalid_id_does_not_provide_a_reference_target() {
        let text = template_of(&[step("Bad Id", ""), step("b", "needs: [\"Bad Id\"]")]);
        let errors = errors_of(&text);

        let found = messages(&errors);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains("malformed id"), "{found:?}");
        assert!(
            found[1].contains("\"Bad Id\"") && found[1].contains("not a step"),
            "{found:?}"
        );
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
    fn an_unquoted_number_in_a_text_field_is_a_type_error_never_rewritten() {
        // YAML reads `0x10` as 16 and `12` as 12: taken as text, the step
        // would silently run model "16" (ADR 0007).
        let text = template_of(&[
            step("a", "").replace("model: m", "model: 0x10"),
            step("12", "needs: [a]"),
            step("b", "needs: [7]").replace("prompt: do", "prompt: 42"),
        ]);
        let errors = errors_of(&text);

        let found = messages(&errors);
        assert_eq!(found.len(), 4, "{found:?}");
        for (error, key) in found.iter().zip(["model", "id", "needs", "prompt"]) {
            assert!(
                error.contains(&format!("{key:?} must"))
                    && error.contains("the number")
                    && error.contains("quote it"),
                "{found:?}"
            );
        }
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
        let template = check(text, &HashSet::new()).unwrap();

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
                parallel: false,
                input: None,
                prompt: "Do it.".to_string(),
                deliverable: None,
                deliverable_format: None,
                permissions: Permissions::Default,
                deliverables_from: Vec::new(),
            }]
        );
    }

    fn shared(fetched: bool) -> SharedSkills {
        let mut shared = SharedSkills::default();
        if fetched {
            shared
                .fetched
                .insert("team".to_string(), HashSet::from(["tdd".to_string()]));
        } else {
            shared.not_fetched.insert("team".to_string());
        }
        shared
    }

    fn shared_skill_errors(skill: &str, shared: &SharedSkills) -> Vec<String> {
        let text = template_of(&[step("a", &format!("skills: [{skill}]"))]);
        match check_with_shared_skills(&text, &HashSet::new(), shared) {
            Ok(_) => Vec::new(),
            Err(errors) => errors.into_iter().map(|error| error.message).collect(),
        }
    }

    #[test]
    fn a_shared_skill_of_a_cached_include_is_accepted() {
        assert_eq!(
            shared_skill_errors("team/tdd", &shared(true)),
            Vec::<String>::new()
        );
    }

    #[test]
    fn an_unknown_alias_is_an_error() {
        let errors = shared_skill_errors("other/tdd", &shared(true));
        assert_eq!(errors.len(), 1);
        assert!(
            errors[0].contains("unknown Include \"other\""),
            "{errors:?}"
        );
    }

    #[test]
    fn an_unknown_skill_of_a_cached_include_is_an_error() {
        let errors = shared_skill_errors("team/nope", &shared(true));
        assert_eq!(errors.len(), 1);
        assert!(
            errors[0].contains("not found in the Include \"team\""),
            "{errors:?}"
        );
    }

    #[test]
    fn a_skill_of_an_include_not_fetched_is_reported_as_not_fetched() {
        let errors = shared_skill_errors("team/tdd", &shared(false));
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("is not fetched"), "{errors:?}");
    }

    #[test]
    fn a_frozen_template_is_read_without_the_repository_having_its_skills() {
        let text = template_of(&[step("a", "skills: [tdd, grilling]")]);

        assert_eq!(errors_of(&text).len(), 2, "skills the repository lacks");
        let frozen = check_frozen(&text).unwrap();
        assert_eq!(frozen.steps[0].skills, vec!["tdd", "grilling"]);
    }

    #[test]
    fn a_frozen_template_still_reports_its_other_errors() {
        let text = template_of(&[step("a", "needs: [missing]")]);

        let errors = check_frozen(&text).unwrap_err();

        assert_eq!(errors.len(), 1, "{errors:?}");
    }

    /// A step that is interactive; `extra` adds lines to it.
    fn interactive_step(id: &str, extra: &str) -> String {
        step(id, extra).replace("interactive: false", "interactive: true")
    }

    #[test]
    fn a_gate_on_an_interactive_step_is_an_error_on_the_gate_line() {
        let text = template_of(&[interactive_step("a", "gate: true")]);

        assert_eq!(
            messages(&errors_of(&text)),
            vec![
                "4: step \"a\": an interactive step has no \"gate\": ending it approves it, \
                 remove \"gate: true\""
            ]
        );
    }

    #[test]
    fn an_interactive_step_with_gate_false_or_no_gate_is_accepted() {
        for extra in ["gate: false", ""] {
            let text = template_of(&[interactive_step("a", extra)]);
            let step = only_step_of(&text);
            assert!(step.interactive && !step.gate, "{extra:?}");
        }
    }

    #[test]
    fn a_gate_on_an_autonomous_step_is_still_accepted() {
        let step = only_step_of(&template_of(&[step("a", "gate: true")]));

        assert!(!step.interactive && step.gate);
    }

    /// A repeated step (`for_each: a`) after the step it repeats over.
    fn repeated_template(extra: &str, interactive: bool) -> String {
        let repeated = format!("for_each: a\n{extra}");
        let repeated = if interactive {
            interactive_step("b", &repeated)
        } else {
            step("b", &repeated)
        };
        template_of(&[step("a", ""), repeated])
    }

    #[test]
    fn parallel_is_accepted_on_a_repeated_step_interactive_ones_included() {
        for interactive in [false, true] {
            let template = check(
                &repeated_template("parallel: true", interactive),
                &HashSet::new(),
            )
            .unwrap();

            assert!(template.steps[1].parallel, "interactive: {interactive}");
            assert!(!template.steps[0].parallel);
        }
    }

    #[test]
    fn a_repeated_step_is_not_parallel_unless_it_says_so() {
        for extra in ["", "parallel: false"] {
            let template = check(&repeated_template(extra, false), &HashSet::new()).unwrap();

            assert!(!template.steps[1].parallel, "{extra:?}");
        }
    }

    #[test]
    fn parallel_on_a_step_without_for_each_is_an_error_on_the_parallel_line_whatever_its_value() {
        for value in ["true", "false", "maybe"] {
            let text = template_of(&[step("x", &format!("parallel: {value}"))]);

            assert_eq!(
                messages(&errors_of(&text)),
                vec!["4: step \"x\": \"parallel\" is only allowed on a step with \"for_each\""],
                "{value}"
            );
        }
    }

    #[test]
    fn a_non_boolean_parallel_is_an_error_on_its_line() {
        let text = repeated_template("parallel: maybe", false);

        assert_eq!(
            messages(&errors_of(&text)),
            vec!["11: step \"b\": \"parallel\" must be true or false, found the string \"maybe\""]
        );
    }

    #[test]
    fn a_frozen_template_without_the_key_reads_as_not_parallel() {
        let text = repeated_template("", false);

        assert!(!check_frozen(&text).unwrap().steps[1].parallel);
    }

    #[test]
    fn a_frozen_template_refuses_a_gate_on_an_interactive_step_too() {
        let text = template_of(&[interactive_step("a", "gate: true")]);

        let errors = check_frozen(&text).unwrap_err();

        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].line, Some(4));
    }

    /// An OpenCode step with every other key valid; `extra` adds lines
    /// after its prompt (line 9 on).
    fn opencode_step(model: &str, interactive: bool, extra: &str) -> String {
        let extra: String = extra.lines().map(|line| format!("    {line}\n")).collect();
        format!(
            "  - id: x\n    source: opencode\n    model: {model}\n    effort: low\n    interactive: {interactive}\n    prompt: do\n{extra}"
        )
    }

    #[test]
    fn an_opencode_step_with_a_provider_and_a_model_is_valid_even_with_slashes_in_the_model() {
        for model in ["anthropic/claude-sonnet-5-5", "openrouter/anthropic/claude"] {
            for interactive in [false, true] {
                let text = format!(
                    "version: 1\nsteps:\n{}",
                    opencode_step(model, interactive, "")
                );

                let step = only_step_of(&text);

                assert_eq!(step.model, model);
                assert_eq!(step.permissions, Permissions::Default);
            }
        }
    }

    #[test]
    fn an_opencode_model_that_is_not_provider_slash_model_is_an_error_on_the_model_line() {
        for model in ["claude-sonnet-5-5", "/model", "provider/"] {
            let text = template_of(&[opencode_step(model, false, "")]);

            assert_eq!(
                messages(&errors_of(&text)),
                vec![format!(
                    "5: step \"x\": \"model\" must be \"provider/model\" for an OpenCode step, found {model:?}"
                )],
                "{model}"
            );
        }
    }

    #[test]
    fn a_hash_anywhere_in_an_opencode_model_is_one_error_on_the_model_line() {
        for model in ["p/m#high", "p#v/m", "m#high"] {
            let text = template_of(&[opencode_step(&format!("\"{model}\""), false, "")]);

            assert_eq!(
                messages(&errors_of(&text)),
                vec![format!(
                    "5: step \"x\": \"model\" must not contain \"#\" for an OpenCode step (the variant comes from \"effort\"), found {model:?}"
                )],
                "{model}"
            );
        }
    }

    #[test]
    fn other_sources_keep_their_models_unchecked_for_the_opencode_shape() {
        for source in ["claude-code", "omp"] {
            let text = template_of(&[format!(
                "  - id: x\n    source: {source}\n    model: \"plain#model\"\n    effort: low\n    interactive: false\n    prompt: do\n"
            )]);

            assert_eq!(only_step_of(&text).model, "plain#model", "{source}");
        }
    }

    #[test]
    fn edits_on_an_autonomous_opencode_step_is_an_error_on_the_permissions_line_naming_default_and_all()
     {
        let text = template_of(&[opencode_step("p/m", false, "permissions: edits")]);

        assert_eq!(
            messages(&errors_of(&text)),
            vec!["9: step \"x\": OpenCode has no \"edits\" permissions, use default or all"]
        );
    }

    #[test]
    fn an_autonomous_opencode_step_takes_default_and_all() {
        for (name, expected) in [("default", Permissions::Default), ("all", Permissions::All)] {
            let text = template_of(&[opencode_step("p/m", false, &format!("permissions: {name}"))]);

            assert_eq!(only_step_of(&text).permissions, expected, "{name}");
        }
    }

    #[test]
    fn an_interactive_opencode_step_takes_default_only_with_one_error_for_all_and_for_edits() {
        for name in ["all", "edits"] {
            let text = template_of(&[opencode_step("p/m", true, &format!("permissions: {name}"))]);

            assert_eq!(
                messages(&errors_of(&text)),
                vec![
                    "9: step \"x\": an interactive OpenCode step only takes permissions \"default\""
                ],
                "{name}"
            );
        }
        let text = template_of(&[opencode_step("p/m", true, "permissions: default")]);
        assert!(check(&text, &HashSet::new()).is_ok());
    }

    #[test]
    fn claude_code_and_omp_steps_keep_edits_interactive_or_not() {
        for source in ["claude-code", "omp"] {
            for interactive in [false, true] {
                let text = template_of(&[format!(
                    "  - id: x\n    source: {source}\n    model: m\n    effort: low\n    interactive: {interactive}\n    prompt: do\n    permissions: edits\n"
                )]);

                assert_eq!(only_step_of(&text).permissions, Permissions::Edits);
            }
        }
    }

    /// A Copilot CLI step with every other key valid; `extra` adds lines
    /// after its prompt (line 9 on).
    fn copilot_step(model: &str, interactive: bool, extra: &str) -> String {
        let extra: String = extra.lines().map(|line| format!("    {line}\n")).collect();
        format!(
            "  - id: x\n    source: copilot\n    model: {model}\n    effort: low\n    interactive: {interactive}\n    prompt: do\n{extra}"
        )
    }

    #[test]
    fn a_copilot_step_takes_any_non_empty_model_auto_included_and_the_three_permissions() {
        for model in ["gpt-5", "auto", "provider/with/slashes#and-hash"] {
            for interactive in [false, true] {
                for (name, permissions) in [
                    ("default", Permissions::Default),
                    ("edits", Permissions::Edits),
                    ("all", Permissions::All),
                ] {
                    let text = template_of(&[copilot_step(
                        &format!("\"{model}\""),
                        interactive,
                        &format!("permissions: {name}"),
                    )]);

                    let step = only_step_of(&text);

                    assert_eq!(step.source, StepSource::Copilot);
                    assert_eq!(step.model, model);
                    assert_eq!(step.permissions, permissions);
                }
            }
        }
    }

    #[test]
    fn a_copilot_step_with_an_empty_model_is_an_error_on_the_model_line() {
        let text = template_of(&[copilot_step("\"\"", false, "")]);

        assert_eq!(
            messages(&errors_of(&text)),
            vec!["5: step \"x\": \"model\" must not be empty"]
        );
    }

    #[test]
    fn an_opencode_step_still_needs_an_effort() {
        let text = template_of(&[
            "  - id: x\n    source: opencode\n    model: p/m\n    interactive: false\n    prompt: do\n"
                .to_string(),
        ]);

        assert_eq!(
            messages(&errors_of(&text)),
            vec!["3: step \"x\": missing required key \"effort\""]
        );
    }

    #[test]
    fn check_frozen_applies_the_opencode_rules() {
        let text = template_of(&[opencode_step("claude", false, "permissions: edits")]);

        let errors = check_frozen(&text).unwrap_err();

        assert_eq!(
            messages(&errors),
            vec![
                "5: step \"x\": \"model\" must be \"provider/model\" for an OpenCode step, found \"claude\"",
                "9: step \"x\": OpenCode has no \"edits\" permissions, use default or all",
            ]
        );
    }

    fn only_step_of(text: &str) -> Step {
        let template = check(text, &HashSet::new()).unwrap();
        template.steps.into_iter().next().unwrap()
    }

    #[test]
    fn permissions_default_when_absent_and_each_accepted_value_is_read() {
        assert_eq!(
            only_step_of(&template_of(&[step("a", "")])).permissions,
            Permissions::Default
        );
        for (name, expected) in [
            ("default", Permissions::Default),
            ("edits", Permissions::Edits),
            ("all", Permissions::All),
        ] {
            let text = template_of(&[step("a", &format!("permissions: {name}"))]);
            assert_eq!(only_step_of(&text).permissions, expected, "{name}");
        }
    }

    #[test]
    fn an_unknown_or_non_string_permissions_lists_the_accepted_values() {
        let text = template_of(&[
            step("a", "permissions: root"),
            step("b", "permissions: 3"),
            step("c", "permissions: [all]"),
        ]);
        let found = messages(&errors_of(&text));

        assert_eq!(
            found,
            vec![
                "4: step \"a\": unknown permissions \"root\", expected one of default, edits, all",
                "11: step \"b\": \"permissions\" must be one of default, edits, all, found the number 3",
                "18: step \"c\": \"permissions\" must be one of default, edits, all, found a list",
            ]
        );
    }

    #[test]
    fn deliverables_from_defaults_to_the_direct_needs() {
        let text = template_of(&[
            step("a", ""),
            step("b", "needs: [a]"),
            step("c", "needs: [b, a]"),
        ]);
        let template = check(&text, &HashSet::new()).unwrap();

        assert_eq!(template.steps[0].deliverables_from, Vec::<String>::new());
        assert_eq!(template.steps[1].deliverables_from, vec!["a"]);
        assert_eq!(template.steps[2].deliverables_from, vec!["b", "a"]);
    }

    #[test]
    fn an_empty_deliverables_from_means_no_deliverable_even_with_needs() {
        let text = template_of(&[
            step("a", ""),
            step("b", "needs: [a]\ndeliverables_from: []"),
        ]);
        let template = check(&text, &HashSet::new()).unwrap();

        assert_eq!(template.steps[1].needs, vec!["a"]);
        assert_eq!(template.steps[1].deliverables_from, Vec::<String>::new());
    }

    #[test]
    fn deliverables_from_accepts_an_ancestor_through_several_needs() {
        let text = template_of(&[
            step("a", ""),
            step("b", "needs: [a]"),
            step("c", "needs: [b]"),
            step("d", "needs: [c]\ndeliverables_from: [c, a]"),
        ]);
        let template = check(&text, &HashSet::new()).unwrap();

        assert_eq!(template.steps[3].deliverables_from, vec!["c", "a"]);
    }

    #[test]
    fn deliverables_from_rejects_a_step_that_is_not_an_ancestor_at_its_own_line() {
        // `side` exists but `b` does not depend on it; a step is no
        // ancestor of itself; a descendant is not one either.
        let text = template_of(&[
            step("a", ""),
            step("side", ""),
            step(
                "b",
                "needs: [a]\ndeliverables_from:\n  - a\n  - side\n  - b\n  - c",
            ),
            step("c", "needs: [b]"),
        ]);
        let found = messages(&errors_of(&text));

        assert_eq!(
            found,
            vec![
                "19: step \"b\": \"deliverables_from\" names \"side\", which is not a step this step depends on",
                "20: step \"b\": \"deliverables_from\" names \"b\", which is not a step this step depends on",
                "21: step \"b\": \"deliverables_from\" names \"c\", which is not a step this step depends on",
            ]
        );
    }

    #[test]
    fn deliverables_from_rejects_an_unknown_step_with_its_own_message() {
        let text = template_of(&[
            step("a", ""),
            step("b", "needs: [a]\ndeliverables_from: [ghost]"),
        ]);
        let found = messages(&errors_of(&text));

        assert_eq!(
            found,
            vec!["11: step \"b\": \"deliverables_from\" names \"ghost\", which is not a step"]
        );
    }

    #[test]
    fn deliverables_from_rejects_the_same_step_twice_at_the_second_entry() {
        let text = template_of(&[
            step("a", ""),
            step("b", "needs: [a]\ndeliverables_from:\n  - a\n  - a"),
        ]);
        let found = messages(&errors_of(&text));

        assert_eq!(
            found,
            vec!["13: step \"b\": \"deliverables_from\" lists \"a\" twice"]
        );
    }

    #[test]
    fn deliverables_from_must_be_a_list_of_strings() {
        let text = template_of(&[
            step("a", ""),
            step("b", "needs: [a]\ndeliverables_from: a"),
            step("c", "needs: [a]\ndeliverables_from: [7]"),
        ]);
        let found = messages(&errors_of(&text));

        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found[0].contains("\"deliverables_from\" must be a list, found the string \"a\""),
            "{found:?}"
        );
        assert!(
            found[1].contains("\"deliverables_from\" must hold strings, found the number 7"),
            "{found:?}"
        );
    }

    #[test]
    fn for_each_is_appended_to_the_needs_after_the_listed_ones() {
        let text = template_of(&[
            step("a", ""),
            step("b", ""),
            step("c", "needs: [b]\nfor_each: a"),
        ]);
        let template = check(&text, &HashSet::new()).unwrap();

        assert_eq!(template.steps[2].needs, vec!["b", "a"]);
        assert_eq!(template.steps[2].for_each.as_deref(), Some("a"));
    }

    #[test]
    fn for_each_alone_is_the_only_need() {
        let text = template_of(&[step("a", ""), step("b", "for_each: a")]);
        let template = check(&text, &HashSet::new()).unwrap();

        assert_eq!(template.steps[1].needs, vec!["a"]);
    }

    #[test]
    fn for_each_listed_in_needs_too_is_valid_and_counted_once() {
        let text = template_of(&[
            step("a", ""),
            step("b", ""),
            step("c", "needs: [a, b]\nfor_each: a"),
        ]);
        let template = check(&text, &HashSet::new()).unwrap();

        assert_eq!(template.steps[2].needs, vec!["a", "b"]);
        assert_eq!(template.steps[2].deliverables_from, vec!["a", "b"]);
    }

    #[test]
    fn the_default_deliverables_from_includes_the_for_each_step() {
        let text = template_of(&[
            step("a", ""),
            step("b", ""),
            step("c", "needs: [b]\nfor_each: a"),
        ]);
        let template = check(&text, &HashSet::new()).unwrap();

        assert_eq!(template.steps[2].deliverables_from, vec!["b", "a"]);
    }

    #[test]
    fn deliverables_from_accepts_an_ancestor_reached_through_a_for_each() {
        // `c` depends on `b` only through its `for_each`; `a` is behind `b`.
        let text = template_of(&[
            step("a", ""),
            step("b", "needs: [a]"),
            step("c", "for_each: b\ndeliverables_from: [b, a]"),
        ]);
        let template = check(&text, &HashSet::new()).unwrap();

        assert_eq!(template.steps[2].deliverables_from, vec!["b", "a"]);
    }

    #[test]
    fn a_cycle_through_a_for_each_is_reported() {
        // `a` repeats over `b`, which needs `a`.
        let text = template_of(&[step("a", "for_each: b"), step("b", "needs: [a]")]);
        let found = messages(&errors_of(&text));

        assert_eq!(
            found,
            vec!["3: dependency cycle: a -> b -> a (each step needs the next one)"]
        );
    }

    #[test]
    fn a_for_each_naming_no_step_is_still_an_error_at_its_line() {
        let text = template_of(&[step("a", ""), step("b", "needs: [a]\nfor_each: ghost")]);
        let found = messages(&errors_of(&text));

        assert_eq!(
            found,
            vec!["11: step \"b\": \"for_each\" names \"ghost\", which is not a step"]
        );
    }

    #[test]
    fn a_for_each_naming_a_repeated_step_is_an_error_at_its_line() {
        // `b` repeats over `a`, so `c` cannot repeat over `b`: an
        // intermediate step that needs `b` has to list the items.
        let text = template_of(&[
            step("a", ""),
            step("b", "for_each: a"),
            step("c", "for_each: b"),
        ]);
        let found = messages(&errors_of(&text));

        assert_eq!(
            found,
            vec![
                "17: step \"c\": \"for_each\" names \"b\", which is itself repeated: add a step that needs \"b\" and lists the items"
            ]
        );
    }

    #[test]
    fn a_for_each_naming_a_step_that_runs_once_is_valid_even_when_it_needs_a_repeated_step() {
        let text = template_of(&[
            step("a", ""),
            step("b", "for_each: a"),
            step("list", "needs: [b]"),
            step("c", "for_each: list"),
        ]);

        assert!(check(&text, &HashSet::new()).is_ok());
    }

    #[test]
    fn a_frozen_template_with_for_each_listed_in_needs_is_read_unchanged() {
        let text = template_of(&[step("a", ""), step("b", "needs: [a]\nfor_each: a")]);
        let template = check_frozen(&text).unwrap();

        assert_eq!(template.steps[1].needs, vec!["a"]);
    }

    /// A one-step template whose step has `prompt` and `extra` lines.
    fn step_with_prompt(prompt: &str, extra: &str) -> String {
        format!(
            "version: 1\nsteps:\n  - id: a\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: {prompt}\n{extra}"
        )
    }

    #[test]
    fn a_step_reads_its_input_and_none_when_absent() {
        let asked = only_step_of(&step_with_prompt("do", "    input: The idea\n"));
        assert_eq!(asked.input.as_deref(), Some("The idea"));
        assert_eq!(only_step_of(&template_of(&[step("a", "")])).input, None);
    }

    #[test]
    fn a_frozen_template_keeps_the_input_of_its_steps() {
        let template = check_frozen(&step_with_prompt("do", "    input: The idea\n")).unwrap();
        assert_eq!(template.steps[0].input.as_deref(), Some("The idea"));
    }

    #[test]
    fn a_blank_or_non_text_input_is_reported_on_the_line_of_its_value() {
        for (value, found) in [
            ("\"  \"", "\"input\" must not be empty"),
            (
                "42",
                "\"input\" must be a string, found the number 42 (quote it to use it as text)",
            ),
            ("[a]", "\"input\" must be a string, found a list"),
            ("{q: idea}", "\"input\" must be a string, found a mapping"),
        ] {
            let text = step_with_prompt("do", &format!("    input: {value}\n"));
            assert_eq!(
                messages(&errors_of(&text)),
                vec![format!("9: step \"a\": {found}")],
                "{value}"
            );
        }
    }

    #[test]
    fn a_placeholder_in_the_prompt_of_a_step_without_input_is_reported_on_the_prompt_line() {
        let text = step_with_prompt("\"Go on {{input}}.\"", "");
        assert_eq!(
            messages(&errors_of(&text)),
            vec!["8: step \"a\": \"prompt\" uses {{input}} but the step has no \"input\""]
        );
    }

    #[test]
    fn the_placeholder_tolerates_spaces_and_tabs_and_nothing_else_is_one() {
        for prompt in ["{{ input }}", "{{\tinput\t}}", "{{  input}}"] {
            let text = step_with_prompt(&format!("\"go {prompt}\""), "");
            assert_eq!(errors_of(&text).len(), 1, "{prompt}");
            let asked = step_with_prompt(&format!("\"go {prompt}\""), "    input: Q\n");
            assert!(check(&asked, &HashSet::new()).is_ok(), "{prompt}");
        }
        for prompt in [
            "{{Input}}",
            "{{in put}}",
            "{{ x y }}",
            "{input}",
            "{{\\ninput}}",
        ] {
            let text = step_with_prompt(&format!("\"go {prompt}\""), "");
            assert!(check(&text, &HashSet::new()).is_ok(), "{prompt}");
        }
    }

    #[test]
    fn a_frozen_template_applies_the_placeholder_rule_too() {
        let text = step_with_prompt("\"Go on {{input}}.\"", "");
        assert_eq!(check_frozen(&text).unwrap_err().len(), 1);
    }

    #[test]
    fn a_blank_input_and_a_placeholder_are_not_reported_twice() {
        let text = step_with_prompt("\"Go on {{input}}.\"", "    input: \"\"\n");
        assert_eq!(
            messages(&errors_of(&text)),
            vec!["9: step \"a\": \"input\" must not be empty"]
        );
    }

    #[test]
    fn a_step_input_is_a_template_warning_on_its_input_line_in_line_order() {
        let text = template_of(&[
            step("first", "input: The idea"),
            step("quiet", ""),
            step("second", "input: The branch"),
        ]);

        let template = check(&text, &HashSet::new()).unwrap();

        let warnings: Vec<(Option<u32>, &str)> = template
            .warnings
            .iter()
            .map(|warning| (warning.line, warning.message.as_str()))
            .collect();
        assert_eq!(
            warnings,
            vec![
                (
                    Some(4),
                    "step \"first\": \"input\" is deprecated: declare it in \"inputs\" and use {{<id>}} in the prompt"
                ),
                (
                    Some(17),
                    "step \"second\": \"input\" is deprecated: declare it in \"inputs\" and use {{<id>}} in the prompt"
                ),
            ]
        );
    }

    #[test]
    fn a_template_without_a_step_input_has_no_warning() {
        let template = check(&template_of(&[step("a", "")]), &HashSet::new()).unwrap();
        assert!(template.warnings.is_empty());
    }

    #[test]
    fn a_frozen_template_never_has_warnings() {
        let text = step_with_prompt("do", "    input: The idea\n");
        assert!(check_frozen(&text).unwrap().warnings.is_empty());
    }

    /// A template with the `inputs` text (the lines after `inputs:`, which
    /// starts at line 3) and one valid step `a` after it, whose `prompt`
    /// uses every well-formed id the text declares (the unused-input rule
    /// is no business of the structure tests).
    fn with_inputs(inputs: &str) -> String {
        let used: Vec<String> = inputs
            .lines()
            .filter_map(|line| line.trim().strip_prefix("- id: "))
            .filter(|id| is_valid_id(id) && *id != "input")
            .map(|id| format!("{{{{{id}}}}}"))
            .collect();
        let prompt = if used.is_empty() {
            "do".to_string()
        } else {
            format!("\"{}\"", used.join(" "))
        };
        format!(
            "version: 1\ninputs:\n{inputs}steps:\n  - id: a\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: {prompt}\n"
        )
    }

    /// The errors of `text` for `check` and for `check_frozen`: the
    /// structure rules of `inputs` apply to both.
    fn inputs_errors_of_both(text: &str) -> Vec<String> {
        let checked = messages(&errors_of(text));
        let frozen = messages(&check_frozen(text).unwrap_err());
        assert_eq!(checked, frozen);
        checked
    }

    #[test]
    fn declared_inputs_are_kept_in_order_by_check_and_check_frozen() {
        let text = with_inputs(
            "  - id: idea\n    question: The feature to build\n  - id: branch\n    question: The branch to start from\n",
        );
        let expected = vec![
            WorkflowInput {
                id: "idea".to_string(),
                question: "The feature to build".to_string(),
            },
            WorkflowInput {
                id: "branch".to_string(),
                question: "The branch to start from".to_string(),
            },
        ];

        assert_eq!(check(&text, &HashSet::new()).unwrap().inputs, expected);
        assert_eq!(check_frozen(&text).unwrap().inputs, expected);
    }

    #[test]
    fn no_inputs_key_and_an_empty_list_are_valid_and_declare_nothing() {
        let none = template_of(&[step("a", "")]);
        let empty = "version: 1\ninputs: []\nsteps:\n  - id: a\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: do\n";

        for text in [none.as_str(), empty] {
            assert!(check(text, &HashSet::new()).unwrap().inputs.is_empty());
            assert!(check_frozen(text).unwrap().inputs.is_empty());
        }
    }

    #[test]
    fn an_input_and_a_step_may_share_an_id() {
        let text = with_inputs("  - id: a\n    question: Q\n");

        let template = check(&text, &HashSet::new()).unwrap();
        assert_eq!(template.inputs[0].id, "a");
        assert_eq!(template.steps[0].id, "a");
    }

    #[test]
    fn an_input_with_an_unknown_or_missing_key_is_reported_on_its_line() {
        let text = with_inputs(
            "  - id: branch\n    question: Q\n    hint: x\n  - id: idea\n  - question: Q\n",
        );

        assert_eq!(
            inputs_errors_of_both(&text),
            vec![
                "5: input \"branch\": unknown key \"hint\", expected id, question",
                "6: input \"idea\": missing required key \"question\"",
                "7: input #3: missing required key \"id\"",
            ]
        );
    }

    #[test]
    fn a_malformed_or_reserved_input_id_is_reported_on_the_id_line() {
        let text = with_inputs(
            "  - id: Bad Id\n    question: Q\n  - id: input\n    question: Q\n  - id: -x\n    question: Q\n",
        );

        assert_eq!(
            inputs_errors_of_both(&text),
            vec![
                format!("3: input \"Bad Id\": malformed id \"Bad Id\", {ID_RULE}"),
                "5: input \"input\": the id \"input\" is reserved for the Step input ({{input}})"
                    .to_string(),
                format!("7: input \"-x\": malformed id \"-x\", {ID_RULE}"),
            ]
        );
    }

    #[test]
    fn a_duplicate_input_id_is_reported_on_the_second_entry() {
        let text = with_inputs(
            "  - id: branch\n    question: Q\n  - id: idea\n    question: Q\n  - id: branch\n    question: Q\n",
        );

        assert_eq!(
            inputs_errors_of_both(&text),
            vec!["7: input \"branch\": duplicate input id, already used at line 3"]
        );
    }

    #[test]
    fn a_blank_or_non_text_question_is_reported_on_its_line() {
        let text = with_inputs(
            "  - id: a\n    question: \"  \"\n  - id: b\n    question: 42\n  - id: c\n    question:\n      ask: x\n",
        );

        assert_eq!(
            inputs_errors_of_both(&text),
            vec![
                "4: input \"a\": \"question\" must not be empty",
                "6: input \"b\": \"question\" must be a string, found the number 42 (quote it to use it as text)",
                "9: input \"c\": \"question\" must be a string, found a mapping",
            ]
        );
    }

    #[test]
    fn inputs_that_is_not_a_list_and_an_entry_that_is_not_a_mapping_are_errors() {
        let not_a_list = "version: 1\ninputs: branch\nsteps:\n  - id: a\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: do\n";
        assert_eq!(
            inputs_errors_of_both(not_a_list),
            vec!["2: \"inputs\" must be a list of inputs, found the string \"branch\""]
        );

        let entry = with_inputs("  - just text\n  - [a]\n");
        assert_eq!(
            inputs_errors_of_both(&entry),
            vec![
                "3: input #1 must be a mapping, found the string \"just text\"",
                "4: input #2 must be a mapping, found a list",
            ]
        );
    }

    #[test]
    fn substitute_inputs_replaces_once_and_leaves_unknown_names() {
        let inputs = BTreeMap::from([
            ("a".to_string(), "{{b}}".to_string()),
            ("b".to_string(), "B".to_string()),
        ]);
        assert_eq!(
            substitute_inputs("x {{a}} {{ b }} {{c}} {d}", &inputs),
            "x {{b}} B {{c}} {d}"
        );
    }

    /// A template with the inputs `ids` (each asked as "Q") and one step
    /// `a` whose `prompt` is `prompt` (a YAML scalar) and whose
    /// `deliverable` is `deliverable`. Lines: `inputs:` is 2, the first
    /// entry 3 and 4, and so on two lines per input.
    fn with_placeholders(ids: &[&str], prompt: &str, deliverable: &str) -> String {
        let inputs: String = ids
            .iter()
            .map(|id| format!("  - id: {id}\n    question: Q\n"))
            .collect();
        format!(
            "version: 1\ninputs:\n{inputs}steps:\n  - id: a\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: {prompt}\n    deliverable: {deliverable}\n"
        )
    }

    #[test]
    fn a_placeholder_naming_no_input_is_an_error_of_check_on_the_prompt_line_only() {
        // `inputs:` 2, `branch` 3-4, `steps:` 5, `- id: a` 6, `prompt:` 11.
        let text = with_placeholders(&["branch"], "\"{{branch}} {{brnach}} {{brnach}}\"", "d");

        assert_eq!(
            messages(&errors_of(&text)),
            vec!["11: step \"a\": \"prompt\" uses {{brnach}}, which names no input"]
        );
        assert!(check_frozen(&text).is_ok());
    }

    #[test]
    fn every_unknown_placeholder_of_a_prompt_is_named_once_in_order() {
        let text = with_placeholders(&["x"], "\"{{x}} {{zeta}} {{alpha}} {{zeta}}\"", "d");

        assert_eq!(
            messages(&errors_of(&text)),
            vec![
                "11: step \"a\": \"prompt\" uses {{zeta}}, which names no input",
                "11: step \"a\": \"prompt\" uses {{alpha}}, which names no input",
            ]
        );
    }

    #[test]
    fn a_declared_input_no_prompt_uses_is_an_error_of_check_on_its_line_only() {
        // `idea` is declared at line 5.
        let text = with_placeholders(&["branch", "idea"], "\"on {{branch}}\"", "d");

        assert_eq!(
            messages(&errors_of(&text)),
            vec!["5: input \"idea\" is used by no step prompt"]
        );
        assert!(check_frozen(&text).is_ok());
    }

    #[test]
    fn a_placeholder_in_a_deliverable_is_neither_checked_nor_a_use() {
        let text = with_placeholders(&["branch"], "do", "\"{{branch}} and {{ghost}}\"");

        assert_eq!(
            messages(&errors_of(&text)),
            vec!["3: input \"branch\" is used by no step prompt"]
        );
        assert!(check_frozen(&text).is_ok());
    }

    #[test]
    fn one_prompt_may_use_several_inputs_and_one_input_several_times_with_inner_spaces() {
        let text = with_placeholders(
            &["branch", "idea"],
            "\"{{ branch }} {{\\tidea\\t}} {{branch}}\"",
            "d",
        );

        assert!(check(&text, &HashSet::new()).is_ok());
    }

    #[test]
    fn an_input_used_by_any_step_is_used() {
        // Only the first of the two steps uses it.
        let text = format!(
            "version: 1\ninputs:\n  - id: branch\n    question: Q\nsteps:\n{}{}",
            step("a", ""),
            step("b", "")
        )
        .replacen("prompt: do", "prompt: \"{{branch}}\"", 1);

        assert!(check(&text, &HashSet::new()).is_ok());
    }

    #[test]
    fn braces_that_are_not_an_id_stay_text() {
        for prompt in [
            "{{ x y }}",
            "{{x y}}",
            "{{\\\"a\\\": 1}}",
            "{\\\"a\\\": {\\\"b\\\": 1}}",
            "{{Branch}}",
            "{{-x}}",
            "{{}}",
            "{{ }}",
            "{{\\nx}}",
        ] {
            let text = step_with_prompt(&format!("\"go {prompt}\""), "");
            assert!(check(&text, &HashSet::new()).is_ok(), "{prompt}");
        }
    }

    #[test]
    fn a_placeholder_naming_input_keeps_its_own_message_next_to_unknown_names() {
        let text = step_with_prompt("\"{{input}} {{typo}}\"", "");

        assert_eq!(
            messages(&errors_of(&text)),
            vec![
                "8: step \"a\": \"prompt\" uses {{input}} but the step has no \"input\"",
                "8: step \"a\": \"prompt\" uses {{typo}}, which names no input",
            ]
        );
    }

    #[test]
    fn a_frozen_template_keeps_its_literal_placeholders_readable() {
        let text = step_with_prompt("\"Write {{foo}} literally.\"", "");

        assert!(check_frozen(&text).is_ok());
    }

    const TEMPLATE_REFERENCE: &str =
        include_str!("../../../.agents/skills/encordia-template/REFERENCE.md");

    /// The first `yaml` block of the reference: its annotated example.
    fn reference_example() -> &'static str {
        let after_fence = TEMPLATE_REFERENCE
            .split_once("```yaml\n")
            .expect("the reference holds a yaml block")
            .1;
        after_fence
            .split_once("\n```")
            .expect("the yaml block is closed")
            .0
    }

    #[test]
    fn the_template_reference_example_is_valid_and_names_every_key() {
        let example = reference_example();
        let skills: HashSet<String> = check_frozen(example)
            .unwrap_or_else(|errors| panic!("the example is not valid: {errors:?}"))
            .steps
            .iter()
            .flat_map(|step| step.skills.clone())
            .collect();
        let template = check(example, &skills)
            .unwrap_or_else(|errors| panic!("the example is not valid: {errors:?}"));

        for (name, source) in SOURCES {
            assert!(
                template.steps.iter().any(|step| step.source == source),
                "no step of the example runs on {name}"
            );
        }
        for key in TOP_LEVEL_KEYS.into_iter().chain(STEP_KEYS) {
            assert!(
                TEMPLATE_REFERENCE.contains(&format!("`{key}`")),
                "the reference never names the key `{key}`"
            );
            assert!(
                example.lines().any(|line| {
                    let line = line.trim_start();
                    let line = line.strip_prefix("- ").unwrap_or(line);
                    line.starts_with(&format!("{key}:"))
                }),
                "the example never uses the key `{key}`"
            );
        }
    }
}
