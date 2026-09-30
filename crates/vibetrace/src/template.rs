//! Workflow templates on disk (milestone 5, spec #87, ticket #89): finds a
//! repository's templates, reads them, runs the pure validation of
//! `vibetrace_core::workflow` on each, and renders `template check`'s
//! report.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use vibetrace_core::workflow::{self, Template, TemplateError};

/// Where a repository keeps its templates, relative to its root.
const WORKFLOWS_DIR: &str = ".vibetrace/workflows";

/// One template file, read and validated.
pub struct TemplateReport {
    /// The file's stem.
    pub name: String,
    pub path: PathBuf,
    pub result: Result<Template, Vec<TemplateError>>,
}

/// What `template check` prints, and whether every template is valid.
pub struct CheckOutcome {
    pub output: String,
    pub all_valid: bool,
}

/// `template check [--project <dir>] [<file>]`. `cwd` is the directory the
/// command runs in. Errors (nothing to check, a missing file) are for the
/// caller to print; a template with errors is not one: it is part of the
/// outcome.
pub fn check(project: Option<PathBuf>, file: Option<PathBuf>, cwd: &Path) -> Result<CheckOutcome> {
    let reports = match file {
        Some(file) => {
            fs::metadata(&file).with_context(|| format!("cannot find {}", file.display()))?;
            vec![check_file(&file)]
        }
        None => {
            let repo = match project {
                Some(project) => project,
                None => working_tree_root(cwd).with_context(|| {
                    format!(
                        "{} is not inside a git working tree; pass --project <dir>",
                        cwd.display()
                    )
                })?,
            };
            let files = list_files(&repo)?;
            if files.is_empty() {
                bail!(
                    "no template found in {}",
                    repo.join(WORKFLOWS_DIR).display()
                );
            }
            files.iter().map(|path| check_file(path)).collect()
        }
    };
    Ok(CheckOutcome {
        output: render(&reports),
        all_valid: reports.iter().all(|report| report.result.is_ok()),
    })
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
/// sorted by file name. No directory, no template.
fn list_files(repo: &Path) -> Result<Vec<PathBuf>> {
    let dir = repo.join(WORKFLOWS_DIR);
    let entries = match fs::read_dir(&dir) {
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
    files.sort_by_key(|path| path.file_name().map(|name| name.to_os_string()));
    Ok(files)
}

/// Reads and validates one file. Its stem is the template's name: it must
/// follow the step id rule, otherwise the template is invalid (its other
/// errors are still reported). A file that cannot be read is invalid with
/// one error without a line.
fn check_file(path: &Path) -> TemplateReport {
    let name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let result = match fs::read_to_string(path) {
        Ok(text) => {
            let result = workflow::check(&text);
            if workflow::is_valid_id(&name) {
                result
            } else {
                let mut errors = result.err().unwrap_or_default();
                errors.push(TemplateError {
                    line: None,
                    message: format!(
                        "malformed template name {name:?}, use a-z, 0-9 and \"-\", not starting with \"-\""
                    ),
                });
                Err(errors)
            }
        }
        Err(err) => Err(vec![TemplateError {
            line: None,
            message: format!("cannot read the file: {err}"),
        }]),
    };
    TemplateReport {
        name,
        path: path.to_path_buf(),
        result,
    }
}

/// One block per template: its name and path, then `ok` with its step
/// count or its errors, one per line; then the summary line.
fn render(reports: &[TemplateReport]) -> String {
    let mut out = String::new();
    for report in reports {
        out.push_str(&format!("{} ({})\n", report.name, report.path.display()));
        match &report.result {
            Ok(template) => {
                let count = template.steps.len();
                let noun = if count == 1 { "step" } else { "steps" };
                out.push_str(&format!("  ok ({count} {noun})\n"));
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
