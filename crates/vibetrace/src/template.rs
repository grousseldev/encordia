//! Workflow templates on disk (milestone 5, spec #87, ticket #89): finds a
//! repository's templates, reads them, runs the pure validation of
//! `vibetrace_core::workflow` on each, and renders `template check`'s
//! report.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use vibetrace_core::trigger::{self, Edge, TemplateFacts, Trigger};
use vibetrace_core::workflow::{self, Template, TemplateError};

/// Where a repository keeps its templates, relative to its root.
const WORKFLOWS_DIR: &str = ".vibetrace/workflows";

/// Where a repository keeps its triggers, relative to its root (ADR 0044).
const TRIGGERS_DIR: &str = ".vibetrace/triggers";

/// Where a repository keeps its skills, relative to its root, in lookup
/// order.
pub(crate) const SKILLS_DIRS: [&str; 2] = [".agents/skills", ".claude/skills"];

/// One template file, read and validated.
pub struct TemplateReport {
    /// The file's stem.
    pub name: String,
    pub path: PathBuf,
    /// The template's description, also read from an invalid template
    /// when its text still allows it.
    pub description: Option<String>,
    pub result: Result<Template, Vec<TemplateError>>,
    /// The file's text as it was read: what a Workflow freezes. `None`
    /// when the file could not be read.
    pub text: Option<String>,
}

/// Every template of the repository at `repo` (what `template check`
/// checks without `<file>`), in name order, validated against the
/// repository's skills. No templates directory, no template.
pub fn read_templates(repo: &Path) -> Result<Vec<TemplateReport>> {
    let skills = list_skills(repo)?;
    Ok(list_files(repo)?
        .iter()
        .map(|path| check_file(path, &skills))
        .collect())
}

/// What `template check` prints, and whether every template is valid.
pub struct CheckOutcome {
    pub output: String,
    pub all_valid: bool,
}

/// `template check [--project <dir>] [<file>]`. `cwd` is the directory the
/// command runs in. Errors (nothing to check, a missing file) are for the
/// caller to print; a template with errors is not one: it is part of the
/// outcome. Templates (unless `<file>` is given) and skills both come from
/// the repository directory.
pub fn check(project: Option<PathBuf>, file: Option<PathBuf>, cwd: &Path) -> Result<CheckOutcome> {
    if let Some(file) = &file {
        fs::metadata(file).with_context(|| format!("cannot find {}", file.display()))?;
    }
    let repo = match project {
        Some(project) => project,
        None => working_tree_root(cwd).with_context(|| {
            format!(
                "{} is not inside a git working tree; pass --project <dir>",
                cwd.display()
            )
        })?,
    };
    let skills = list_skills(&repo)?;
    let template_files = list_files(&repo)?;
    let trigger_files = list_trigger_files(&repo)?;
    let (templates, triggers) = match file {
        // A file with a top-level `when` is a trigger, any other a template.
        Some(file) => match fs::read_to_string(&file) {
            Ok(text) if trigger::is_trigger(&text) => {
                let context = TriggerContext::read(&template_files, &trigger_files, &skills);
                (Vec::new(), vec![check_trigger_file(&file, &context)])
            }
            _ => (vec![check_file(&file, &skills)], Vec::new()),
        },
        None => {
            if template_files.is_empty() && trigger_files.is_empty() {
                bail!(
                    "no template found in {}",
                    repo.join(WORKFLOWS_DIR).display()
                );
            }
            let context = TriggerContext::read(&template_files, &trigger_files, &skills);
            let triggers = trigger_files
                .iter()
                .map(|path| check_trigger_file(path, &context))
                .collect();
            let templates = template_files
                .iter()
                .map(|path| check_file(path, &skills))
                .collect();
            (templates, triggers)
        }
    };
    let mut output = String::new();
    if !templates.is_empty() {
        output.push_str(&render(&templates));
    }
    if !triggers.is_empty() {
        output.push_str(&render_triggers(&triggers));
    }
    Ok(CheckOutcome {
        output,
        all_valid: templates.iter().all(|report| report.result.is_ok())
            && triggers.iter().all(|report| report.result.is_ok()),
    })
}

/// The names of the repository's skills: the directories of
/// `.agents/skills/` and `.claude/skills/` holding a `SKILL.md`. Names
/// are only compared, never turned back into a path.
fn list_skills(repo: &Path) -> Result<HashSet<String>> {
    let mut skills = HashSet::new();
    for location in SKILLS_DIRS {
        let dir = repo.join(location);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(err).with_context(|| format!("cannot read {}", dir.display()));
            }
        };
        for entry in entries {
            let path = entry
                .with_context(|| format!("cannot read {}", dir.display()))?
                .path();
            if path.join("SKILL.md").is_file()
                && let Some(name) = path.file_name().and_then(|name| name.to_str())
            {
                skills.insert(name.to_string());
            }
        }
    }
    Ok(skills)
}

/// The root of the working tree holding `cwd`: the nearest ancestor
/// (`cwd` included) with a `.git` entry, directory or file, so a git
/// worktree's own root is found, not the main repository's.
fn working_tree_root(cwd: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// The `*.yaml` files directly in the repository's templates directory,
/// sorted by name (the file name without `.yaml`). No directory, no template.
fn list_files(repo: &Path) -> Result<Vec<PathBuf>> {
    list_yaml(&repo.join(WORKFLOWS_DIR))
}

/// The `*.yaml` files directly in `dir`, sorted by stem. No directory, no
/// file.
fn list_yaml(dir: &Path) -> Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err).with_context(|| format!("cannot read {}", dir.display())),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry
            .with_context(|| format!("cannot read {}", dir.display()))?
            .path();
        if path.extension().is_some_and(|ext| ext == "yaml") && path.is_file() {
            files.push(path);
        }
    }
    files.sort_by_key(|path| path.file_stem().map(|stem| stem.to_os_string()));
    Ok(files)
}

/// The `*.yaml` files directly in the repository's triggers directory,
/// sorted by name. No directory, no trigger.
fn list_trigger_files(repo: &Path) -> Result<Vec<PathBuf>> {
    list_yaml(&repo.join(TRIGGERS_DIR))
}

/// What the validation of a trigger needs of its repository: its templates
/// and the `workflow_end` edges of its triggers.
struct TriggerContext {
    templates: Vec<TemplateFacts>,
    edges: Vec<Edge>,
}

impl TriggerContext {
    fn read(
        template_files: &[PathBuf],
        trigger_files: &[PathBuf],
        skills: &HashSet<String>,
    ) -> Self {
        let templates = template_files
            .iter()
            .map(|path| check_file(path, skills))
            .map(|report| match &report.result {
                Ok(template) => TemplateFacts::of(&report.name, template),
                Err(_) => TemplateFacts::invalid(&report.name),
            })
            .collect();
        let edges = trigger_files
            .iter()
            .filter_map(|path| {
                let text = fs::read_to_string(path).ok()?;
                trigger::edge_of(&stem_of(path), &text)
            })
            .collect();
        TriggerContext { templates, edges }
    }
}

fn stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// One trigger file, read and validated.
pub struct TriggerReport {
    /// The file's stem.
    pub name: String,
    pub result: Result<Trigger, Vec<TemplateError>>,
}

/// Reads and validates one trigger file. Its stem is the trigger's name: it
/// must follow the id rule, otherwise the trigger is invalid (its other
/// errors are still reported). A file that cannot be read is invalid with one
/// error without a line.
fn check_trigger_file(path: &Path, context: &TriggerContext) -> TriggerReport {
    let name = stem_of(path);
    let result = match fs::read_to_string(path) {
        Ok(text) => {
            let result = trigger::check(&name, &text, &context.templates, &context.edges);
            if workflow::is_valid_id(&name) {
                result
            } else {
                let mut errors = result.err().unwrap_or_default();
                errors.push(TemplateError {
                    line: None,
                    message: format!("malformed trigger name {name:?}, {}", workflow::ID_RULE),
                });
                Err(errors)
            }
        }
        Err(err) => Err(vec![TemplateError {
            line: None,
            message: format!("cannot read the file: {err}"),
        }]),
    };
    TriggerReport { name, result }
}

/// Reads and validates one file. Its stem is the template's name: it must
/// follow the step id rule, otherwise the template is invalid (its other
/// errors are still reported). A file that cannot be read is invalid with
/// one error without a line.
fn check_file(path: &Path, skills: &HashSet<String>) -> TemplateReport {
    let name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let read = fs::read_to_string(path);
    let (description, result) = match &read {
        Ok(text) => {
            let result = workflow::check(text, skills);
            let description = match &result {
                Ok(template) => template.description.clone(),
                Err(_) => workflow::description_of(text),
            };
            if workflow::is_valid_id(&name) {
                (description, result)
            } else {
                let mut errors = result.err().unwrap_or_default();
                errors.push(TemplateError {
                    line: None,
                    message: format!("malformed template name {name:?}, {}", workflow::ID_RULE),
                });
                (description, Err(errors))
            }
        }
        Err(err) => (
            None,
            Err(vec![TemplateError {
                line: None,
                message: format!("cannot read the file: {err}"),
            }]),
        ),
    };
    TemplateReport {
        name,
        path: path.to_path_buf(),
        description,
        result,
        text: read.ok(),
    }
}

/// One block per template: its name and path, then `ok` with its step
/// count and its warnings, or its errors, one per line; then the summary
/// line.
fn render(reports: &[TemplateReport]) -> String {
    let mut out = String::new();
    for report in reports {
        out.push_str(&format!("{} ({})\n", report.name, report.path.display()));
        match &report.result {
            Ok(template) => {
                let count = template.steps.len();
                let noun = if count == 1 { "step" } else { "steps" };
                out.push_str(&format!("  ok ({count} {noun})\n"));
                for warning in &template.warnings {
                    match warning.line {
                        Some(line) => {
                            out.push_str(&format!("  line {line}: warning: {}\n", warning.message))
                        }
                        None => out.push_str(&format!("  warning: {}\n", warning.message)),
                    }
                }
            }
            Err(errors) => {
                for error in errors {
                    match error.line {
                        Some(line) => out.push_str(&format!("  line {line}: {}\n", error.message)),
                        None => out.push_str(&format!("  {}\n", error.message)),
                    }
                }
            }
        }
    }
    let invalid = reports
        .iter()
        .filter(|report| report.result.is_err())
        .count();
    out.push_str(&format!(
        "{} template(s) checked, {invalid} invalid\n",
        reports.len()
    ));
    out
}

/// One block per trigger under a `trigger <name>:` heading: `ok` with its
/// kind and the template it launches, or its errors, one per line; then the
/// summary line.
fn render_triggers(reports: &[TriggerReport]) -> String {
    let mut out = String::new();
    for report in reports {
        out.push_str(&format!("trigger {}:\n", report.name));
        match &report.result {
            Ok(trigger) => out.push_str(&format!(
                "  ok ({}, launches {})\n",
                trigger.kind(),
                trigger.template
            )),
            Err(errors) => {
                for error in errors {
                    match error.line {
                        Some(line) => out.push_str(&format!("  line {line}: {}\n", error.message)),
                        None => out.push_str(&format!("  {}\n", error.message)),
                    }
                }
            }
        }
    }
    let invalid = reports
        .iter()
        .filter(|report| report.result.is_err())
        .count();
    out.push_str(&format!(
        "{} trigger(s) checked, {invalid} invalid\n",
        reports.len()
    ));
    out
}
