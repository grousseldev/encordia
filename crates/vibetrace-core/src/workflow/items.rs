//! The items block of a deliverable (ADR 0010): the list a `for_each` step
//! repeats over. [`check_items`] reads it with the template checker's
//! machinery (lenient reader, id rule, unknown-key, duplicate and cycle
//! checks) and reports every error with its line in the block.

use serde_saphyr::Spanned;

use super::{
    Checker, CycleNode, Located, Node, STEP_KEYS, Scope, TemplateError, describe, find,
    invalid_yaml, line_of, parse,
};

/// One item of an items block: a session of the repeated step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    /// Ids of other items of the block that run before this one.
    pub needs: Vec<String>,
    pub prompt: String,
}

const ITEM_KEYS: [&str; 3] = ["id", "needs", "prompt"];

/// What a session is told about the items block its deliverable must hold:
/// the block, its keys and the id rule, with an example. It lives next to
/// [`check_items`] so that what vibetrace asks for and what it accepts
/// cannot diverge.
pub const ITEMS_FORMAT_INSTRUCTION: &str = r#"The deliverable must list the items that the steps repeating over this step will run, one session per item. Put the list in exactly one fenced code block whose info string is `items`, written as a YAML list. Each item has these keys, and no other:

- `id` (required): the item's name; use a-z, 0-9 and "-", not starting with "-". Each id is used once in the block.
- `needs` (optional): the ids of the other items of the block that must run before this one.
- `prompt` (required, not empty): what the session of this item is asked to do.

Items run one at a time, in an order their `needs` allow; the order of the list breaks ties.

Example with two items, the second one needing the first:

```items
- id: t101
  prompt: Implement ticket #101, "Parse the items block".
- id: t102
  needs: [t101]
  prompt: |
    Implement ticket #102, "Run one session per item".
```"#;

/// What the session of an item of a parallel step is told about where it
/// works (ADR 0013): its own git worktree, on `branch`; it commits all its
/// work there and never switches branch or pushes; vibetrace merges the
/// branch into the Workflow's directory once the item is done. It lives next
/// to [`ITEMS_FORMAT_INSTRUCTION`] so that what vibetrace asks of an item and
/// what the engine does with its branch stay together.
pub fn worktree_instruction(branch: &str) -> String {
    format!(
        "## Worktree\n\nYou work in your own git worktree, on the branch `{branch}`. Commit all your work on that branch before you end this session: only committed work is merged. Do not switch branches and do not push. vibetrace merges the branch into the workflow's directory once this item is done."
    )
}

/// The whole message the session of an item receives when its merge
/// conflicted (a Conflict resolution, ADR 0028): merge `commit`, the commit
/// the Workflow's directory was at when the merge conflicted, into its
/// branch, resolve the conflicts in `files` keeping the intent of both
/// sides, commit the merge, stay on its branch and push nothing, and give no
/// deliverable. It lives next to [`worktree_instruction`] so that what
/// vibetrace asks of the session and what the engine checks afterwards stay
/// together.
pub fn conflict_instruction(commit: &str, files: &[String]) -> String {
    let files: Vec<String> = files.iter().map(|file| format!("`{file}`")).collect();
    format!(
        "## Conflict resolution\n\nMerging your branch into the workflow's directory conflicted. In your worktree:\n\n1. Merge the commit `{commit}` into your branch.\n2. Resolve the conflicts in {}, keeping the intent of both sides.\n3. Commit the merge.\n4. Do not switch branches and do not push.\n5. No deliverable is needed.",
        files.join(", ")
    )
}

/// Reads the items block of a deliverable. The deliverable must hold
/// exactly one fenced block whose opening fence is three or more backticks
/// with the info string `items` (spaces around it tolerated), closed by a
/// line of at least as many backticks; a block inside another fenced block
/// does not count. The result is the items in block order, or **every**
/// error, sorted by line, with the errors that have no line (about the
/// block itself) last. Lines are counted inside the block: line 1 is the
/// first line after the opening fence.
pub fn check_items(deliverable: &str) -> Result<Vec<Item>, Vec<TemplateError>> {
    let content = fenced_block(deliverable, "items").map_err(|message| {
        vec![TemplateError {
            line: None,
            message,
        }]
    })?;

    if content.trim().is_empty() {
        return Err(vec![TemplateError {
            line: None,
            message: "the ```items block is empty, expected a list of at least one item"
                .to_string(),
        }]);
    }
    let root = parse(&content).map_err(|err| vec![invalid_yaml(&err)])?;

    let mut checker = Checker::default();
    let items = checker.items(&root);
    let mut errors = checker.errors;
    match items {
        Some(items) if errors.is_empty() => Ok(items),
        _ => {
            // Stable: errors of one line keep the order they were found in.
            errors.sort_by_key(|error| (error.line.is_none(), error.line));
            Err(errors)
        }
    }
}

/// An opening or closing fence: a line of three or more backticks, then an
/// info string (empty for a closing fence), surrounding spaces ignored.
fn fence(line: &str) -> Option<(usize, &str)> {
    let line = line.trim();
    let ticks = line.chars().take_while(|c| *c == '`').count();
    (ticks >= 3).then(|| (ticks, line[ticks..].trim()))
}

/// The text of the one block of `deliverable` whose info string is `info`
/// (`items`, `occurrences`), or what is wrong with the blocks it has.
pub(crate) fn fenced_block(deliverable: &str, info: &str) -> Result<String, String> {
    // Each block found, with whether it was closed.
    let mut blocks: Vec<(String, usize, bool)> = Vec::new();
    // The fence being read: its backtick count and whether it is the wanted one.
    let mut open: Option<(usize, bool)> = None;
    let mut content = String::new();
    for line in deliverable.lines() {
        match open {
            None => {
                if let Some((ticks, found)) = fence(line) {
                    open = Some((ticks, found == info));
                    content.clear();
                }
            }
            Some((ticks, is_wanted)) => {
                if let Some((closing, "")) = fence(line)
                    && closing >= ticks
                {
                    if is_wanted {
                        blocks.push((std::mem::take(&mut content), ticks, true));
                    }
                    open = None;
                } else if is_wanted {
                    content.push_str(line);
                    content.push('\n');
                }
            }
        }
    }
    if let Some((ticks, true)) = open {
        blocks.push((content, ticks, false));
    }

    match blocks.len() {
        0 => Err(format!("no ```{info} block found in the deliverable")),
        1 => {
            let (content, ticks, closed) = blocks.remove(0);
            if closed {
                Ok(content)
            } else {
                Err(format!(
                    "the ```{info} block is never closed, end it with a line of at least {ticks} backticks"
                ))
            }
        }
        count => Err(format!(
            "found {count} ```{info} blocks, expected exactly one"
        )),
    }
}

/// What the cross-item checks need to know of one entry of the block.
struct ParsedItem {
    /// `item "id"` (or `item #n`), as in the item's own messages.
    label: String,
    line: Option<u32>,
    /// The id when it follows the id rule, even if the item has other
    /// errors: such an item is still a reference target.
    id: Option<String>,
    /// The item, when it has no error of its own, with where its needs sit.
    item: Option<(Item, Vec<Located>)>,
}

impl Checker {
    fn items(&mut self, root: &Spanned<Node>) -> Option<Vec<Item>> {
        let line = line_of(&root.referenced);
        let Node::Seq(nodes) = &root.value else {
            self.error(
                line,
                format!(
                    "the ```items block must be a list of items, found {}",
                    describe(&root.value)
                ),
            );
            return None;
        };
        if nodes.is_empty() {
            self.error(
                line,
                "the ```items block must hold at least one item".to_string(),
            );
            return None;
        }
        let parsed: Vec<ParsedItem> = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| self.item(index + 1, node))
            .collect();
        self.item_references(&parsed);
        let nodes: Vec<CycleNode> = parsed
            .iter()
            .filter_map(|parsed| {
                parsed.item.as_ref().map(|(item, _)| CycleNode {
                    id: item.id.clone(),
                    line: parsed.line,
                    needs: item.needs.clone(),
                })
            })
            .collect();
        self.cycles_among(&nodes, "item");
        Some(
            parsed
                .into_iter()
                .filter_map(|parsed| parsed.item.map(|(item, _)| item))
                .collect(),
        )
    }

    /// One item. Every field is checked even when an earlier one failed;
    /// the item itself is kept only when it has no error.
    fn item(&mut self, number: usize, node: &Spanned<Node>) -> ParsedItem {
        let line = line_of(&node.referenced);
        let Node::Map(entries) = &node.value else {
            self.error(
                line,
                format!(
                    "item #{number} must be a mapping, found {}",
                    describe(&node.value)
                ),
            );
            return ParsedItem {
                label: format!("item #{number}"),
                line,
                id: None,
                item: None,
            };
        };

        let label = match find(entries, "id").map(|entry| &entry.value.value) {
            Some(Node::Str(id)) => format!("item {id:?}"),
            _ => format!("item #{number}"),
        };
        let scope = Scope { label, line };

        for entry in entries {
            let key = entry.key.value.as_str();
            if ITEM_KEYS.contains(&key) {
                continue;
            }
            // A model's output never chooses what a session may do (ADR 0008).
            let message = if STEP_KEYS.contains(&key) {
                format!(
                    "{}: {key:?} is not allowed in an item, expected {}",
                    scope.label,
                    ITEM_KEYS.join(", ")
                )
            } else {
                format!(
                    "{}: unknown key {key:?}, expected {}",
                    scope.label,
                    ITEM_KEYS.join(", ")
                )
            };
            self.error(line_of(&entry.key.referenced), message);
        }

        let id = self
            .required_text(entries, "id", &scope)
            .filter(|id| self.check_id(id, entries, &scope));
        let prompt = self.required_text(entries, "prompt", &scope);
        let needs = self.list(entries, "needs", &scope);

        let item = match (id.clone(), prompt, needs) {
            (Some(id), Some(prompt), Some(needs)) => {
                let item = Item {
                    id,
                    needs: needs.iter().map(|need| need.name.clone()).collect(),
                    prompt,
                };
                Some((item, needs))
            }
            _ => None,
        };
        ParsedItem {
            label: scope.label,
            line,
            id,
            item,
        }
    }

    /// Duplicate ids, then unknown or repeated names in `needs`.
    fn item_references(&mut self, items: &[ParsedItem]) {
        let mut ids: Vec<(String, Option<u32>)> = Vec::new();
        for parsed in items {
            let Some(id) = &parsed.id else { continue };
            match ids.iter().find(|(known, _)| known == id) {
                Some((_, Some(first))) => self.error(
                    parsed.line,
                    format!(
                        "{}: duplicate item id, already used at line {first}",
                        parsed.label
                    ),
                ),
                Some((_, None)) => {
                    self.error(parsed.line, format!("{}: duplicate item id", parsed.label))
                }
                None => ids.push((id.clone(), parsed.line)),
            }
        }

        for parsed in items {
            let Some((_, needs)) = &parsed.item else {
                continue;
            };
            let mut seen: Vec<&str> = Vec::new();
            for need in needs {
                if seen.contains(&need.name.as_str()) {
                    self.error(
                        need.line,
                        format!("{}: \"needs\" lists {:?} twice", parsed.label, need.name),
                    );
                } else {
                    seen.push(&need.name);
                    if !ids.iter().any(|(known, _)| *known == need.name) {
                        self.error(
                            need.line,
                            format!(
                                "{}: \"needs\" names {:?}, which is not an item of the block",
                                parsed.label, need.name
                            ),
                        );
                    }
                }
            }
        }
    }
}
