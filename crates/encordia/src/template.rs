//! Workflow templates on disk (milestone 5, spec #87, ticket #89): finds a
//! repository's templates, reads them, runs the pure validation of
//! `encordia_core::workflow` on each, and renders `template check`'s
//! report.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use encordia_core::arming::ArmingText;
use encordia_core::includes;
use encordia_core::trigger::{self, Edge, TemplateFacts, Trigger, TriggerKind, When};
use encordia_core::workflow::{self, SharedSkills, Template, TemplateError};

use crate::archive::{FrozenInclude, IncludeUse};
use crate::include_cache::IncludeCache;
use crate::workflows;

/// Where a repository keeps its templates, relative to its root.
const WORKFLOWS_DIR: &str = ".encordia/workflows";

/// Where a repository declares its Includes, relative to its root (ADR 0065).
const INCLUDES_FILE: &str = ".encordia/includes.yaml";

/// Where a repository keeps its triggers, relative to its root (ADR 0044).
const TRIGGERS_DIR: &str = ".encordia/triggers";

/// Where a repository keeps its skills, relative to its root, in lookup
/// order.
pub(crate) const SKILLS_DIRS: [&str; 2] = [".agents/skills", ".claude/skills"];

/// Where a template of the project's list comes from (spec #651, ADR 0065).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum TemplateOrigin {
    /// A file of the project's own `.encordia/workflows/`.
    Local,
    /// A template of the Include `include`, read at its cached `commit`.
    Included { include: String, commit: String },
    /// A template an Include selects, whose Include is not in the cache.
    NotFetched { include: String },
}

/// One template file, read and validated.
pub struct TemplateReport {
    pub origin: TemplateOrigin,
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

/// Every template of the repository at `repo`, in name order, validated
/// against the repository's skills; a template may name Shared skills
/// (`<alias>/<skill>`), checked against the Include cache (it reads only).
/// No templates directory, no template.
pub fn read_templates_with_shared_skills(
    repo: &Path,
    cache: &IncludeCache,
) -> Result<Vec<TemplateReport>> {
    let skills = list_skills(repo)?;
    let shared = shared_skills(repo, cache)?;
    Ok(list_files(repo)?
        .iter()
        .map(|path| check_file_with_shared_skills(path, &skills, &shared))
        .collect())
}

/// What a launch of the template `name` of `repo` freezes (ADR 0066): the
/// Include commit of each Include whose Shared skills the template uses.
/// The ref is resolved by the cache, which fetches for a branch ref or a
/// commit it lacks. An alias `includes.yaml` does not declare is left out:
/// the template's check reports it. The error is git's message.
pub fn freeze_includes(
    repo: &Path,
    name: &str,
    cache: &IncludeCache,
) -> Result<BTreeMap<String, FrozenInclude>> {
    let Some(path) = list_files(repo)?
        .into_iter()
        .find(|path| path.file_stem().is_some_and(|stem| stem == name))
    else {
        return freeze_included_template(repo, name, cache);
    };
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(BTreeMap::new());
    };
    let Ok(template) = workflow::check_frozen(&text) else {
        return Ok(BTreeMap::new());
    };
    let aliases = workflows::shared_aliases(&template.steps);
    if aliases.is_empty() {
        return Ok(BTreeMap::new());
    }
    let Some(Ok(file)) = read_includes(repo)? else {
        return Ok(BTreeMap::new());
    };
    let mut frozen = BTreeMap::new();
    for include in file.includes.iter().filter(|i| aliases.contains(&i.name)) {
        let commit = cache
            .resolve(&include.repository, &include.reference)
            .with_context(|| format!("include {}", include.name))?;
        frozen.insert(
            include.name.clone(),
            FrozenInclude::new(include, commit, Vec::new()),
        );
    }
    Ok(frozen)
}

/// What a launch of the Included template `name` freezes: the Include that
/// selects it, marked as the template's own. Nothing when no Include does.
fn freeze_included_template(
    repo: &Path,
    name: &str,
    cache: &IncludeCache,
) -> Result<BTreeMap<String, FrozenInclude>> {
    let Some(Ok(file)) = read_includes(repo)? else {
        return Ok(BTreeMap::new());
    };
    let Some(include) = file
        .includes
        .iter()
        .find(|include| include.templates.iter().any(|template| template == name))
    else {
        return Ok(BTreeMap::new());
    };
    let commit = cache
        .resolve(&include.repository, &include.reference)
        .with_context(|| format!("include {}", include.name))?;
    let frozen = FrozenInclude::new(include, commit, vec![IncludeUse::Template]);
    Ok(BTreeMap::from([(include.name.clone(), frozen)]))
}

/// [`read_templates_with_shared_skills`] plus the Included templates the project's Includes
/// select, read from the Include cache only (never fetched, ADR 0066), in name
/// order. A template of an Include is validated against the skills of its
/// Shared repository only; one whose Include is not cached, or that the Shared
/// repository does not have, is listed invalid. An invalid `includes.yaml`
/// brings none.
pub fn read_templates_with_includes(
    repo: &Path,
    cache: &IncludeCache,
) -> Result<Vec<TemplateReport>> {
    let mut reports = read_templates_with_shared_skills(repo, cache)?;
    let Some(Ok(file)) = read_includes(repo)? else {
        return Ok(reports);
    };
    for include in &file.includes {
        let fetched = cache
            .cached_commit(&include.repository, &include.reference)
            .map(|commit| {
                let extraction = cache.extraction(&include.repository, &commit);
                (commit, extraction)
            });
        for name in &include.templates {
            let origin = match &fetched {
                Some((commit, _)) => TemplateOrigin::Included {
                    include: include.name.clone(),
                    commit: commit.clone(),
                },
                None => TemplateOrigin::NotFetched {
                    include: include.name.clone(),
                },
            };
            let report = match &fetched {
                Some((_, extraction)) => {
                    let path = template_file(extraction, name);
                    if path.is_file() {
                        let mut report = check_file(&path, &list_skills(extraction)?);
                        report.name = name.clone();
                        report.origin = origin;
                        report
                    } else {
                        invalid_included(name, path, origin, missing_template(name))
                    }
                }
                None => invalid_included(
                    name,
                    PathBuf::new(),
                    origin,
                    format!("the Include {:?} is not fetched", include.name),
                ),
            };
            reports.push(report);
        }
    }
    reports.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(reports)
}

/// The file of the template `name` in the tree `root` (a repository or an
/// extraction).
fn template_file(root: &Path, name: &str) -> PathBuf {
    root.join(WORKFLOWS_DIR).join(format!("{name}.yaml"))
}

fn missing_template(name: &str) -> String {
    format!("the template {name:?} is not in the Shared repository")
}

fn missing_trigger(name: &str) -> String {
    format!("the trigger {name:?} is not in the Shared repository")
}

fn invalid_included(
    name: &str,
    path: PathBuf,
    origin: TemplateOrigin,
    message: String,
) -> TemplateReport {
    TemplateReport {
        origin,
        name: name.to_string(),
        path,
        description: None,
        result: Err(vec![TemplateError {
            line: None,
            message,
        }]),
        text: None,
    }
}

/// One trigger file as an Arming sees it: what the validation says of it and
/// the texts an Arming of it would accept now.
pub struct TriggerFile {
    /// The file's stem.
    pub name: String,
    pub description: Option<String>,
    /// The kind `when` names, read even from an invalid file.
    pub kind: Option<TriggerKind>,
    /// The template it names, read even from an invalid file.
    pub template: Option<String>,
    /// The validated trigger; `None` when the file has errors.
    pub trigger: Option<Trigger>,
    /// The validation's errors; empty for a valid trigger.
    pub errors: Vec<TemplateError>,
    /// The Include an Arming of it freezes, at its cached commit, by alias:
    /// the one an Included trigger comes from, or the one a local trigger's
    /// Included template comes from; empty otherwise.
    pub includes: BTreeMap<String, FrozenInclude>,
    /// In order: the trigger file, the launched template, then the
    /// `SKILL.md` of each skill of its steps (once each) followed by the other
    /// text files of its directory in path order (`skill-file`), each with its
    /// path relative to the repository. A text that cannot be read is left out
    /// and is an error.
    pub texts: Vec<ArmingText>,
}

impl TriggerFile {
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Every trigger of the repository at `repo`, in name order, validated as
/// `template check` validates them: its own, then those its Includes select
/// (Included triggers), read from the Include cache only (never fetched, ADR
/// 0068). No triggers directory, no trigger.
pub fn read_triggers(repo: &Path, cache: &IncludeCache) -> Result<Vec<TriggerFile>> {
    let skills = list_skills(repo)?;
    let template_files = list_files(repo)?;
    let shared = shared_skills(repo, cache)?;
    let set = ProjectTriggers::read(repo, cache, &skills, &template_files, &shared)?;
    Ok(set
        .entries
        .iter()
        .map(|entry| trigger_file(repo, &set, &template_files, &skills, entry))
        .collect())
}

/// One Include of the project as the reading of triggers sees it.
struct IncludeScope {
    include: includes::Include,
    /// Its cached commit and the extraction of it; `None` when not fetched.
    cached: Option<(String, PathBuf)>,
    /// The names of the skills of the extraction.
    skills: HashSet<String>,
}

impl IncludeScope {
    fn extraction(&self) -> Option<&Path> {
        self.cached
            .as_ref()
            .map(|(_, extraction)| extraction.as_path())
    }

    /// The Include as an Arming or a launch freezes it, for a trigger whose
    /// template comes from it (`trigger`: and the trigger itself).
    fn frozen(&self, trigger: bool) -> Option<FrozenInclude> {
        let mut uses = vec![IncludeUse::Template];
        if trigger {
            uses.push(IncludeUse::Trigger);
        }
        self.frozen_for(uses)
    }

    /// The Include at its cached commit for these `uses`; `None` when not
    /// fetched.
    fn frozen_for(&self, uses: Vec<IncludeUse>) -> Option<FrozenInclude> {
        let (commit, _) = self.cached.as_ref()?;
        Some(FrozenInclude::new(&self.include, commit.clone(), uses))
    }

    /// The selected template `name`, read in the extraction.
    fn template(&self, name: &str) -> Option<TemplateReport> {
        let path = template_file(self.extraction()?, name);
        path.is_file().then(|| {
            let mut report = check_file(&path, &self.skills);
            report.name = name.to_string();
            report
        })
    }

    /// What the validation of a trigger needs of the selected templates.
    fn template_facts(&self) -> Vec<TemplateFacts> {
        self.include
            .templates
            .iter()
            .filter_map(|name| self.template(name))
            .map(|report| match &report.result {
                Ok(template) => TemplateFacts::of(&report.name, template),
                Err(_) => TemplateFacts::invalid(&report.name),
            })
            .collect()
    }
}

/// One trigger of a project: a file of its own, or one an Include selects.
struct TriggerEntry {
    name: String,
    /// The file; `None` when an Included trigger cannot be read (`problem`).
    path: Option<PathBuf>,
    /// The index in [`ProjectTriggers::scopes`] of the Include it comes from.
    scope: Option<usize>,
    problem: Option<String>,
}

/// The triggers of a project and what their validation needs.
struct ProjectTriggers {
    scopes: Vec<IncludeScope>,
    /// In name order.
    entries: Vec<TriggerEntry>,
    /// For a trigger of the project: its templates and the selected templates
    /// of the cached Includes.
    local: TriggerContext,
    /// For an Included trigger, by scope: only the templates its Include
    /// selects, and the skills of its Shared repository.
    scoped: Vec<TriggerContext>,
    /// The Shared skills of the cached Includes, for the local templates.
    shared: SharedSkills,
}

impl ProjectTriggers {
    fn read(
        repo: &Path,
        cache: &IncludeCache,
        skills: &HashSet<String>,
        template_files: &[PathBuf],
        shared: &SharedSkills,
    ) -> Result<ProjectTriggers> {
        let trigger_files = list_trigger_files(repo)?;
        let mut scopes = Vec::new();
        if let Some(Ok(file)) = read_includes(repo)? {
            for include in file.includes {
                let cached = cache
                    .cached_commit(&include.repository, &include.reference)
                    .map(|commit| {
                        let extraction = cache.extraction(&include.repository, &commit);
                        (commit, extraction)
                    });
                let skills = match &cached {
                    Some((_, extraction)) => list_skills(extraction)?,
                    None => HashSet::new(),
                };
                scopes.push(IncludeScope {
                    include,
                    cached,
                    skills,
                });
            }
        }
        let mut entries: Vec<TriggerEntry> = trigger_files
            .iter()
            .map(|path| TriggerEntry {
                name: stem_of(path),
                path: Some(path.clone()),
                scope: None,
                problem: None,
            })
            .collect();
        let mut included_edges = Vec::new();
        for (index, scope) in scopes.iter().enumerate() {
            for name in &scope.include.triggers {
                let path = scope
                    .extraction()
                    .map(|extraction| extraction.join(TRIGGERS_DIR).join(format!("{name}.yaml")));
                let problem = match &path {
                    None => Some(format!(
                        "the Include {:?} is not fetched",
                        scope.include.name
                    )),
                    Some(path) if !path.is_file() => Some(missing_trigger(name)),
                    Some(_) => None,
                };
                if problem.is_none()
                    && let Some(path) = &path
                    && let Ok(text) = fs::read_to_string(path)
                    && let Some(edge) = trigger::edge_of(name, &text)
                {
                    included_edges.push(edge);
                }
                entries.push(TriggerEntry {
                    name: name.clone(),
                    path: path.filter(|_| problem.is_none()),
                    scope: Some(index),
                    problem,
                });
            }
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let mut local = TriggerContext::read(template_files, &trigger_files, skills, shared);
        local
            .templates
            .extend(scopes.iter().flat_map(IncludeScope::template_facts));
        local.edges.extend(included_edges);
        let scoped = scopes
            .iter()
            .map(|scope| TriggerContext {
                templates: scope.template_facts(),
                edges: local.edges.clone(),
                skills: scope.skills.clone(),
            })
            .collect();
        Ok(ProjectTriggers {
            scopes,
            entries,
            local,
            scoped,
            shared: shared.clone(),
        })
    }

    fn context(&self, entry: &TriggerEntry) -> &TriggerContext {
        match entry.scope {
            Some(index) => &self.scoped[index],
            None => &self.local,
        }
    }

    /// The entry as `template check` reports it.
    fn check_entry(&self, entry: &TriggerEntry) -> TriggerReport {
        match (&entry.path, &entry.problem) {
            (Some(path), _) => check_trigger_file(path, self.context(entry)),
            (None, problem) => TriggerReport {
                name: entry.name.clone(),
                result: Err(vec![TemplateError {
                    line: None,
                    message: problem.clone().unwrap_or_default(),
                }]),
            },
        }
    }
}

/// One entry as an Arming sees it. The texts of an Included trigger and of
/// what it uses, read in the extraction, have their path prefixed with
/// `<alias>/`.
fn trigger_file(
    repo: &Path,
    set: &ProjectTriggers,
    template_files: &[PathBuf],
    skills: &HashSet<String>,
    entry: &TriggerEntry,
) -> TriggerFile {
    let report = set.check_entry(entry);
    let scope = entry.scope.map(|index| &set.scopes[index]);
    let prefix = scope
        .map(|scope| format!("{}/", scope.include.name))
        .unwrap_or_default();
    let text = entry
        .path
        .as_ref()
        .and_then(|path| fs::read_to_string(path).ok());
    let peek = text.as_deref().map(trigger::peek);
    let template = peek.as_ref().and_then(|peek| peek.template.clone());
    let mut includes = BTreeMap::new();
    let mut texts = Vec::new();
    if let Some(text) = text {
        texts.push(ArmingText {
            role: "trigger".to_string(),
            path: format!("{prefix}{TRIGGERS_DIR}/{}.yaml", report.name),
            text,
        });
    }
    if let Some(scope) = scope
        && let Some(frozen) = scope.frozen(true)
    {
        includes.insert(scope.include.name.clone(), frozen);
    }
    let (trigger, mut errors) = match report.result {
        Ok(trigger) => (Some(trigger), Vec::new()),
        Err(errors) => (None, errors),
    };
    if let Some(name) = &template {
        let (found, unreadable) = match scope {
            Some(scope) => included_template_texts(scope, name),
            None => {
                let local = template_files.iter().any(|file| stem_of(file) == *name);
                let included = set.scopes.iter().find(|scope| {
                    scope.extraction().is_some() && scope.include.templates.contains(name)
                });
                match included.filter(|_| !local) {
                    Some(scope) => {
                        includes.insert(
                            scope.include.name.clone(),
                            scope.frozen(false).expect("a cached Include"),
                        );
                        included_template_texts(scope, name)
                    }
                    None => {
                        let extractions = freeze_shared_skills(
                            set,
                            &shared_aliases_of(template_files, name),
                            &mut includes,
                            &mut errors,
                        );
                        template_texts(
                            repo,
                            "",
                            name,
                            (template_files, skills),
                            (&set.shared, &extractions),
                        )
                    }
                }
            }
        };
        texts.extend(found);
        // A text that cannot be read cannot be shown, so it cannot be
        // armed: the trigger is invalid.
        errors.extend(unreadable);
    }
    match &trigger {
        Some(Trigger {
            when: When::Command { run, .. },
            ..
        }) => match scope.and_then(IncludeScope::extraction) {
            // A script of the Shared repository is read in the extraction;
            // the arguments are words of the project.
            Some(extraction) => {
                texts.extend(script_texts(extraction, &prefix, run, Words::Program));
                texts.extend(script_texts(repo, "", run, Words::Arguments));
            }
            None => texts.extend(script_texts(repo, "", run, Words::All)),
        },
        Some(Trigger {
            when: When::Agent { skills: agent, .. },
            ..
        }) => {
            let (found, unreadable) = match scope.and_then(IncludeScope::extraction) {
                Some(extraction) => skill_texts(extraction, &prefix, true, agent, &texts),
                None => skill_texts(repo, "", false, agent, &texts),
            };
            texts.extend(found);
            errors.extend(unreadable);
        }
        _ => {}
    }
    TriggerFile {
        name: report.name,
        description: peek.as_ref().and_then(|peek| peek.description.clone()),
        kind: peek.as_ref().and_then(|peek| peek.kind),
        template,
        trigger,
        errors,
        includes,
        texts,
    }
}

/// The aliases of the Shared skills the local template `name` lists; none
/// for a template that is not a file or does not parse.
fn shared_aliases_of(template_files: &[PathBuf], name: &str) -> BTreeSet<String> {
    let Some(file) = template_files.iter().find(|file| stem_of(file) == name) else {
        return BTreeSet::new();
    };
    let Ok(text) = fs::read_to_string(file) else {
        return BTreeSet::new();
    };
    match workflow::check_frozen(&text) {
        Ok(template) => workflows::shared_aliases(&template.steps),
        Err(_) => BTreeSet::new(),
    }
}

/// Freezes, in `includes`, the Include of each of `aliases` at its cached
/// commit (an Arming never fetches), and gives their extractions by alias. An
/// Include that is declared but not fetched is an error: its Shared skills
/// cannot be armed. An alias the project does not declare is left to the
/// template's check.
fn freeze_shared_skills(
    set: &ProjectTriggers,
    aliases: &BTreeSet<String>,
    includes: &mut BTreeMap<String, FrozenInclude>,
    errors: &mut Vec<TemplateError>,
) -> workflows::SharedExtractions {
    let mut extractions = workflows::SharedExtractions::new();
    for alias in aliases {
        let Some(scope) = set.scopes.iter().find(|scope| scope.include.name == *alias) else {
            continue;
        };
        match (scope.frozen_for(Vec::new()), scope.extraction()) {
            (Some(frozen), Some(extraction)) => {
                includes.insert(alias.clone(), frozen);
                extractions.insert(alias.clone(), extraction.to_path_buf());
            }
            _ => errors.push(TemplateError {
                line: None,
                message: format!(
                    "the Include {alias:?} is not fetched: its Shared skills cannot be armed"
                ),
            }),
        }
    }
    extractions
}

/// The texts of the template `name` an Include selects, and of its skills,
/// read in the extraction.
fn included_template_texts(
    scope: &IncludeScope,
    name: &str,
) -> (Vec<ArmingText>, Vec<TemplateError>) {
    let Some(extraction) = scope.extraction() else {
        return (Vec::new(), Vec::new());
    };
    let files = list_yaml(&extraction.join(WORKFLOWS_DIR)).unwrap_or_default();
    template_texts(
        extraction,
        &format!("{}/", scope.include.name),
        name,
        (&files, &scope.skills),
        (&SharedSkills::default(), &own_extractions(extraction, true)),
    )
}

/// Which words of a command trigger's `run` [`script_texts`] looks at.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Words {
    All,
    /// The program, when it holds a `/`.
    Program,
    /// The words after the program.
    Arguments,
}

/// The scripts of the repository a command trigger runs (ADR 0045), as its
/// Arming accepts them: the program when it holds a `/` (a path relative to
/// the project root), and any other word of `run` that names a file of the
/// repository. Each is a text with its path relative to the repository, under
/// `prefix`. A word that names no file, a file outside the repository (a link
/// out of it included) and a file that is not text (a compiled program) are
/// left out.
fn script_texts(repo: &Path, prefix: &str, run: &[String], words: Words) -> Vec<ArmingText> {
    let mut texts: Vec<ArmingText> = Vec::new();
    let Ok(root) = fs::canonicalize(repo) else {
        return texts;
    };
    for (index, word) in run.iter().enumerate() {
        if index == 0 && !word.contains('/') {
            continue;
        }
        if (words == Words::Program && index > 0) || (words == Words::Arguments && index == 0) {
            continue;
        }
        let Ok(real) = fs::canonicalize(repo.join(word)) else {
            continue;
        };
        let Some(mut text) = repo_text(&root, &real, "script") else {
            continue;
        };
        text.path = format!("{prefix}{}", text.path);
        if texts.iter().any(|known| known.path == text.path) {
            continue;
        }
        texts.push(text);
    }
    texts
}

/// The text of the canonical file `real` as a text of `role`, with its path
/// relative to the canonical repository `root`; `None` for a file outside the
/// repository or that is not text.
fn repo_text(root: &Path, real: &Path, role: &str) -> Option<ArmingText> {
    let relative = real.strip_prefix(root).ok()?;
    let text = fs::read_to_string(real).ok()?;
    Some(ArmingText {
        role: role.to_string(),
        path: relative.to_string_lossy().into_owned(),
        text,
    })
}

/// The other text files found recursively under the skill directory `dir`
/// (relative to the repository), in path order, as `skill-file` texts. A file
/// or link resolving outside the repository and a file that is not text are
/// left out, like for `script_texts`; the `SKILL.md` is read apart.
fn skill_file_texts(repo: &Path, dir: &Path) -> Vec<ArmingText> {
    let Ok(root) = fs::canonicalize(repo) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = Vec::new();
    let mut visited: Vec<PathBuf> = Vec::new();
    collect_files(&root, &repo.join(dir), &mut visited, &mut files);
    let mut texts: Vec<ArmingText> = Vec::new();
    let skill_md = fs::canonicalize(repo.join(dir).join("SKILL.md")).ok();
    for real in files {
        if skill_md.as_ref() == Some(&real) {
            continue;
        }
        texts.extend(repo_text(&root, &real, "skill-file"));
    }
    texts.sort_by(|a, b| a.path.cmp(&b.path));
    texts.dedup_by(|a, b| a.path == b.path);
    texts
}

/// The canonical paths of the files under `dir` that stay inside `root`.
fn collect_files(root: &Path, dir: &Path, visited: &mut Vec<PathBuf>, files: &mut Vec<PathBuf>) {
    let Ok(real_dir) = fs::canonicalize(dir) else {
        return;
    };
    if !real_dir.starts_with(root) || visited.contains(&real_dir) {
        return;
    }
    visited.push(real_dir.clone());
    let Ok(entries) = fs::read_dir(&real_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(real) = fs::canonicalize(entry.path()) else {
            continue;
        };
        if !real.starts_with(root) {
            continue;
        }
        if real.is_dir() {
            collect_files(root, &real, visited, files);
        } else if real.is_file() {
            files.push(real);
        }
    }
}

/// The texts of the template `name` and of the skills of its steps, as the
/// Arming of a trigger that launches it accepts them, and one error for each
/// `SKILL.md` that is there and cannot be read. Nothing for a template that
/// has no file; only the template for one that is invalid (its skills are
/// not known, and it is reported as invalid on its own). `root` is where the
/// template and its local skills are read (the repository, or the extraction
/// of an Include) and `prefix` is put before each path (`<alias>/` for an
/// Include). `files` and `skills` are the template files and the skill names
/// of `root`. `extractions` say where the other skills are read: the Shared
/// repository's own skills ([`workflows::OWN_SKILLS`], for a template of an
/// Include) and the Shared skills `<alias>/<skill>` of the cached Includes,
/// whose texts have the path `<alias>/<path in the Shared repository>`;
/// `shared` is what the template is checked against.
fn template_texts(
    root: &Path,
    prefix: &str,
    name: &str,
    (template_files, skills): (&[PathBuf], &HashSet<String>),
    (shared, extractions): (&SharedSkills, &workflows::SharedExtractions),
) -> (Vec<ArmingText>, Vec<TemplateError>) {
    let mut texts = Vec::new();
    let mut unreadable = Vec::new();
    let Some(file) = template_files.iter().find(|file| stem_of(file) == name) else {
        return (texts, unreadable);
    };
    let report = check_file_with_shared_skills(file, skills, shared);
    let Some(template_text) = report.text else {
        return (texts, unreadable);
    };
    texts.push(ArmingText {
        role: "template".to_string(),
        path: format!("{prefix}{WORKFLOWS_DIR}/{name}.yaml"),
        text: template_text,
    });
    let Ok(template) = report.result else {
        return (texts, unreadable);
    };
    let Ok(skill_paths) = workflows::step_skill_paths_with(root, &template.steps, extractions)
    else {
        return (texts, unreadable);
    };
    for step in &template.steps {
        for path in skill_paths.get(&step.id).into_iter().flatten() {
            let (skill_root, skill_prefix) = skill_location(root, prefix, path, extractions);
            read_skill(
                &skill_root,
                &skill_prefix,
                &relative_in(&skill_root, path),
                &mut texts,
                &mut unreadable,
            );
        }
    }
    (texts, unreadable)
}

/// The extractions a read of the skills of `root` looks in: its own when
/// `own` (the extraction of a Shared repository), none otherwise.
fn own_extractions(root: &Path, own: bool) -> workflows::SharedExtractions {
    if own {
        BTreeMap::from([(workflows::OWN_SKILLS.to_string(), root.to_path_buf())])
    } else {
        BTreeMap::new()
    }
}

/// Where the skill at `path` is read and what its texts' paths start with:
/// the extraction and `<alias>/` of a Shared skill (its path is in the
/// extraction of its alias), else `root` and `prefix`.
fn skill_location(
    root: &Path,
    prefix: &str,
    path: &str,
    extractions: &workflows::SharedExtractions,
) -> (PathBuf, String) {
    extractions
        .iter()
        .find(|(alias, extraction)| {
            alias.as_str() != workflows::OWN_SKILLS && Path::new(path).starts_with(extraction)
        })
        .map(|(alias, extraction)| (extraction.clone(), format!("{alias}/")))
        .unwrap_or_else(|| (root.to_path_buf(), prefix.to_string()))
}

/// `path` relative to `root` when it is under it (an own skill of an
/// extraction has an absolute path), else as it is.
fn relative_in(root: &Path, path: &str) -> String {
    Path::new(path)
        .strip_prefix(root)
        .map(|relative| relative.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string())
}

/// The `SKILL.md` of the skill at `path` (relative to `root`) added to
/// `texts` under `prefix` unless it is there already, or an error when it
/// cannot be read.
fn read_skill(
    root: &Path,
    prefix: &str,
    path: &str,
    texts: &mut Vec<ArmingText>,
    unreadable: &mut Vec<TemplateError>,
) {
    let shown = format!("{prefix}{path}");
    if texts.iter().any(|text| text.path == shown) {
        return;
    }
    match fs::read_to_string(root.join(path)) {
        Ok(text) => {
            texts.push(ArmingText {
                role: "skill".to_string(),
                path: shown,
                text,
            });
            if let Some(dir) = Path::new(path).parent() {
                for mut file in skill_file_texts(root, dir) {
                    file.path = format!("{prefix}{}", file.path);
                    if !texts.iter().any(|known| known.path == file.path) {
                        texts.push(file);
                    }
                }
            }
        }
        Err(err) => unreadable.push(TemplateError {
            line: None,
            message: format!("cannot read {path}: {err}"),
        }),
    }
}

/// The `SKILL.md` of each skill an agent trigger reads, as its Arming
/// accepts them (those already in `known` are left out), and one error for
/// each that is there and cannot be read. See [`template_texts`] for `root`,
/// `prefix` and `own`.
fn skill_texts(
    root: &Path,
    prefix: &str,
    own: bool,
    skills: &[String],
    known: &[ArmingText],
) -> (Vec<ArmingText>, Vec<TemplateError>) {
    let mut texts: Vec<ArmingText> = known.to_vec();
    let mut unreadable = Vec::new();
    match workflows::skill_paths_with(root, skills, &own_extractions(root, own)) {
        Ok(paths) => {
            for path in &paths {
                read_skill(
                    root,
                    prefix,
                    &relative_in(root, path),
                    &mut texts,
                    &mut unreadable,
                );
            }
        }
        Err(message) => unreadable.push(TemplateError {
            line: None,
            message,
        }),
    }
    (texts.split_off(known.len()), unreadable)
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
pub fn check(
    project: Option<PathBuf>,
    file: Option<PathBuf>,
    cwd: &Path,
    cache: &IncludeCache,
) -> Result<CheckOutcome> {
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
    let shared = shared_skills(&repo, cache)?;
    let template_files = list_files(&repo)?;
    let trigger_files = list_trigger_files(&repo)?;
    let set = ProjectTriggers::read(&repo, cache, &skills, &template_files, &shared)?;
    let includes_path = repo.join(INCLUDES_FILE);
    let check_includes_file = |path: &Path, templates: &[PathBuf], triggers: &[PathBuf]| {
        check_includes_against_cache(check_includes_file(path, templates, triggers), cache)
    };
    let (templates, triggers, includes_report) = match file {
        Some(file) if file.file_name().is_some_and(|name| name == "includes.yaml") => (
            Vec::new(),
            Vec::new(),
            Some(check_includes_file(&file, &template_files, &trigger_files)),
        ),
        // A file with a top-level `when` is a trigger, any other a template.
        Some(file) => match fs::read_to_string(&file) {
            Ok(text) if trigger::is_trigger(&text) => (
                Vec::new(),
                vec![check_trigger_file(&file, &set.local)],
                None,
            ),
            _ => (
                vec![check_file_with_shared_skills(&file, &skills, &shared)],
                Vec::new(),
                None,
            ),
        },
        None => {
            let includes_report = includes_path
                .is_file()
                .then(|| check_includes_file(&includes_path, &template_files, &trigger_files));
            if template_files.is_empty() && set.entries.is_empty() && includes_report.is_none() {
                bail!(
                    "no template found in {}",
                    repo.join(WORKFLOWS_DIR).display()
                );
            }
            let triggers = set
                .entries
                .iter()
                .map(|entry| set.check_entry(entry))
                .collect();
            let mut templates: Vec<TemplateReport> = template_files
                .iter()
                .map(|path| check_file_with_shared_skills(path, &skills, &shared))
                .collect();
            templates.extend(fetched_included_templates(&repo, cache)?);
            (templates, triggers, includes_report)
        }
    };
    let mut output = String::new();
    if !templates.is_empty() {
        output.push_str(&render(&templates));
    }
    if !triggers.is_empty() {
        output.push_str(&render_triggers(&triggers));
    }
    if let Some(report) = &includes_report {
        output.push_str(&render_includes(report));
    }
    Ok(CheckOutcome {
        output,
        all_valid: includes_report
            .as_ref()
            .is_none_or(|report| report.result.is_ok())
            && templates.iter().all(|report| report.result.is_ok())
            && triggers.iter().all(|report| report.result.is_ok()),
    })
}

/// The templates the fetched Includes select, read and validated as the
/// template list does ([`read_templates_with_includes`]). A name the Shared
/// repository lacks is left out, `includes.yaml`'s check reports it at its
/// line; so is an Include not fetched, which the check only notes.
fn fetched_included_templates(repo: &Path, cache: &IncludeCache) -> Result<Vec<TemplateReport>> {
    Ok(read_templates_with_includes(repo, cache)?
        .into_iter()
        .filter(|report| matches!(report.origin, TemplateOrigin::Included { .. }))
        .filter(|report| report.path.is_file())
        .collect())
}

/// The Shared skills of the project's Includes, read from the Include cache
/// only: the skills of the extraction of a cached Include, or the alias of
/// one not fetched. An invalid `includes.yaml` brings none (it is reported
/// on its own).
fn shared_skills(repo: &Path, cache: &IncludeCache) -> Result<SharedSkills> {
    let mut shared = SharedSkills::default();
    let Some(Ok(file)) = read_includes(repo)? else {
        return Ok(shared);
    };
    for include in file.includes {
        match cache.cached_commit(&include.repository, &include.reference) {
            Some(commit) => {
                let extraction = cache.extraction(&include.repository, &commit);
                shared
                    .fetched
                    .insert(include.name, list_skills(&extraction)?);
            }
            None => {
                shared.not_fetched.insert(include.name);
            }
        }
    }
    Ok(shared)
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
    /// The names of the repository's skills.
    skills: HashSet<String>,
}

impl TriggerContext {
    fn read(
        template_files: &[PathBuf],
        trigger_files: &[PathBuf],
        skills: &HashSet<String>,
        shared: &SharedSkills,
    ) -> Self {
        let templates = template_files
            .iter()
            .map(|path| check_file_with_shared_skills(path, skills, shared))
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
        TriggerContext {
            templates,
            edges,
            skills: skills.clone(),
        }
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
            let result = trigger::check(
                &name,
                &text,
                &context.templates,
                &context.edges,
                &context.skills,
            );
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
    check_file_with_shared_skills(path, skills, &SharedSkills::default())
}

/// [`check_file`] with the Shared skills of the project's cached Includes.
fn check_file_with_shared_skills(
    path: &Path,
    skills: &HashSet<String>,
    shared: &SharedSkills,
) -> TemplateReport {
    let name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let read = fs::read_to_string(path);
    let (description, result) = match &read {
        Ok(text) => {
            let result = workflow::check_with_shared_skills(text, skills, shared);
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
        origin: TemplateOrigin::Local,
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
        match &report.origin {
            TemplateOrigin::Included { include, commit } => out.push_str(&format!(
                "{} ({include} @ {})\n",
                report.name,
                commit.get(..7).unwrap_or(commit)
            )),
            _ => out.push_str(&format!("{} ({})\n", report.name, report.path.display())),
        }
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

/// `includes.yaml`, read and validated.
struct IncludesReport {
    path: PathBuf,
    /// Lines printed after an `ok`: what could not be checked offline.
    notes: Vec<String>,
    result: Result<includes::IncludesFile, Vec<TemplateError>>,
}

/// Reads and validates `includes.yaml` against the project's own template
/// and Trigger names. A file that cannot be read is invalid with one error
/// without a line.
fn check_includes_file(
    path: &Path,
    template_files: &[PathBuf],
    trigger_files: &[PathBuf],
) -> IncludesReport {
    let stems = |files: &[PathBuf]| files.iter().map(|file| stem_of(file)).collect();
    let result = match fs::read_to_string(path) {
        Ok(text) => includes::check_includes(&text, &stems(template_files), &stems(trigger_files)),
        Err(err) => Err(vec![TemplateError {
            line: None,
            message: format!("cannot read the file: {err}"),
        }]),
    };
    IncludesReport {
        path: path.to_path_buf(),
        notes: Vec::new(),
        result,
    }
}

/// The report of `includes.yaml` with, for each Include in the cache, an error
/// at the line of each selected template or trigger the Shared repository
/// does not have;
/// an Include that is not in the cache is a note, not an error (offline is
/// normal).
fn check_includes_against_cache(
    mut report: IncludesReport,
    cache: &IncludeCache,
) -> IncludesReport {
    let Ok(file) = &report.result else {
        return report;
    };
    let mut errors = Vec::new();
    for include in &file.includes {
        match cache.cached_commit(&include.repository, &include.reference) {
            Some(commit) => {
                let extraction = cache.extraction(&include.repository, &commit);
                for (name, line) in include.templates.iter().zip(&include.template_lines) {
                    if !template_file(&extraction, name).is_file() {
                        errors.push(TemplateError {
                            line: *line,
                            message: format!(
                                "include {:?}: {}",
                                include.name,
                                missing_template(name)
                            ),
                        });
                    }
                }
                for (name, line) in include.triggers.iter().zip(&include.trigger_lines) {
                    let file = extraction.join(TRIGGERS_DIR).join(format!("{name}.yaml"));
                    if !file.is_file() {
                        errors.push(TemplateError {
                            line: *line,
                            message: format!(
                                "include {:?}: {}",
                                include.name,
                                missing_trigger(name)
                            ),
                        });
                    }
                }
            }
            None if !include.templates.is_empty() => report.notes.push(format!(
                "include {:?}: not fetched, its templates are not checked",
                include.name
            )),
            None => {}
        }
    }
    if !errors.is_empty() {
        report.result = Err(errors);
    }
    report
}

/// The Includes `repo` declares in `.encordia/includes.yaml`: `None` when it
/// has no such file, else the file as [`check_includes_file`] reads it
/// (valid, or its errors).
pub fn read_includes(
    repo: &Path,
) -> Result<Option<Result<includes::IncludesFile, Vec<TemplateError>>>> {
    let path = repo.join(INCLUDES_FILE);
    if !path.is_file() {
        return Ok(None);
    }
    Ok(Some(
        check_includes_file(&path, &list_files(repo)?, &list_trigger_files(repo)?).result,
    ))
}

/// The block of `includes.yaml`: its path, then `ok` with its Include
/// count, or its errors, one per line.
fn render_includes(report: &IncludesReport) -> String {
    let mut out = format!("includes ({})\n", report.path.display());
    match &report.result {
        Ok(file) => {
            let count = file.includes.len();
            let noun = if count == 1 { "include" } else { "includes" };
            out.push_str(&format!("  ok ({count} {noun})\n"));
            for note in &report.notes {
                out.push_str(&format!("  {note}\n"));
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
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::Git;
    use crate::include_cache::tests::SharedRepo;

    fn project(skill: &str, includes: Option<&str>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let workflows = dir.path().join(WORKFLOWS_DIR);
        fs::create_dir_all(&workflows).unwrap();
        fs::write(
            workflows.join("local.yaml"),
            format!(
                "version: 1\nsteps:\n  - id: only\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Do it\n    skills: [{skill}]\n"
            ),
        )
        .unwrap();
        if let Some(includes) = includes {
            fs::write(dir.path().join(INCLUDES_FILE), includes).unwrap();
        }
        dir
    }

    fn includes_of(shared: &SharedRepo) -> String {
        format!(
            "version: 1\nincludes:\n  - name: team\n    repository: {}\n    ref: main\n",
            shared.url()
        )
    }

    fn cache_in(dir: &Path) -> IncludeCache {
        IncludeCache::new(dir.join("cache"), Git::new(std::env::var_os("PATH")))
    }

    fn report_of(project: &tempfile::TempDir, cache: &IncludeCache) -> String {
        let outcome = check(
            Some(project.path().to_path_buf()),
            None,
            project.path(),
            cache,
        )
        .unwrap();
        outcome.output
    }

    fn shared_with_tdd() -> SharedRepo {
        let shared = SharedRepo::new();
        shared.commit(".agents/skills/tdd/SKILL.md", "tdd");
        shared
    }

    #[test]
    fn a_shared_skill_of_a_fetched_include_is_accepted() {
        let shared = shared_with_tdd();
        let project = project("team/tdd", Some(&includes_of(&shared)));
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = cache_in(cache_dir.path());
        cache.fetch(&shared.url(), "main").unwrap();

        let output = report_of(&project, &cache);

        assert!(output.contains("  ok (1 step)\n"), "{output}");
    }

    #[test]
    fn an_unknown_skill_of_a_fetched_include_is_an_error() {
        let shared = shared_with_tdd();
        let project = project("team/nope", Some(&includes_of(&shared)));
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = cache_in(cache_dir.path());
        cache.fetch(&shared.url(), "main").unwrap();

        let output = report_of(&project, &cache);

        assert!(
            output.contains(
                "  line 9: step \"only\": skill \"team/nope\" not found in the Include \"team\"\n"
            ),
            "{output}"
        );
    }

    #[test]
    fn an_unknown_alias_is_an_error() {
        let shared = shared_with_tdd();
        let project = project("other/tdd", Some(&includes_of(&shared)));
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = cache_in(cache_dir.path());
        cache.fetch(&shared.url(), "main").unwrap();

        let output = report_of(&project, &cache);

        assert!(
            output.contains("skill \"other/tdd\" names the unknown Include \"other\""),
            "{output}"
        );
    }

    #[test]
    fn an_include_not_fetched_is_reported_as_not_fetched() {
        let shared = shared_with_tdd();
        let project = project("team/tdd", Some(&includes_of(&shared)));
        let cache_dir = tempfile::tempdir().unwrap();

        let output = report_of(&project, &cache_in(cache_dir.path()));

        assert!(
            output.contains(
                "skill \"team/tdd\" cannot be checked: the Include \"team\" is not fetched"
            ),
            "{output}"
        );
    }
    const TEMPLATE: &str = "version: 1\nsteps:\n  - id: only\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Do it\n";

    #[test]
    fn an_included_trigger_launches_only_a_template_its_include_selects() {
        let shared = SharedRepo::new();
        shared.commit(".encordia/workflows/feature-spec.yaml", TEMPLATE);
        shared.commit(".encordia/workflows/other.yaml", TEMPLATE);
        let trigger = |template: &str| {
            format!("version: 1\nwhen:\n  cron: \"0 3 * * *\"\ntemplate: {template}\n")
        };
        shared.commit(".encordia/triggers/good.yaml", &trigger("feature-spec"));
        shared.commit(".encordia/triggers/unselected.yaml", &trigger("other"));
        shared.commit(".encordia/triggers/local.yaml", &trigger("local"));
        let includes = format!(
            "{}    templates: [feature-spec]\n    triggers: [good, unselected, local]\n",
            includes_of(&shared)
        );
        let project = project("x", Some(&includes));
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = cache_in(cache_dir.path());
        cache.fetch(&shared.url(), "main").unwrap();

        let output = report_of(&project, &cache);

        assert!(
            output.contains("trigger good:\n  ok (cron, launches feature-spec)"),
            "{output}"
        );
        for name in ["unselected", "local"] {
            let block = output.split(&format!("trigger {name}:")).nth(1).unwrap();
            assert!(
                block
                    .lines()
                    .nth(1)
                    .unwrap()
                    .contains("is not a template of this repository"),
                "{name}: {output}"
            );
        }
        assert!(
            output.contains("3 trigger(s) checked, 2 invalid"),
            "{output}"
        );
    }

    #[test]
    fn a_local_trigger_may_launch_an_included_template() {
        let shared = SharedRepo::new();
        shared.commit(".encordia/workflows/feature-spec.yaml", TEMPLATE);
        let project = project("x", Some(&includes_taking(&shared, "feature-spec")));
        fs::create_dir_all(project.path().join(TRIGGERS_DIR)).unwrap();
        fs::write(
            project.path().join(TRIGGERS_DIR).join("mine.yaml"),
            "version: 1\nwhen:\n  cron: \"0 3 * * *\"\ntemplate: feature-spec\n",
        )
        .unwrap();
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = cache_in(cache_dir.path());
        cache.fetch(&shared.url(), "main").unwrap();

        let output = report_of(&project, &cache);

        assert!(
            output.contains("trigger mine:\n  ok (cron, launches feature-spec)"),
            "{output}"
        );
    }

    fn includes_taking(shared: &SharedRepo, templates: &str) -> String {
        format!("{}    templates: [{templates}]\n", includes_of(shared))
    }

    fn origins(reports: &[TemplateReport]) -> Vec<(String, TemplateOrigin)> {
        reports
            .iter()
            .map(|report| (report.name.clone(), report.origin.clone()))
            .collect()
    }

    #[test]
    fn an_included_template_is_listed_with_its_name_and_origin() {
        let shared = SharedRepo::new();
        let commit = shared.commit(".encordia/workflows/feature-spec.yaml", TEMPLATE);
        let project = project("x", Some(&includes_taking(&shared, "feature-spec")));
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = cache_in(cache_dir.path());
        cache.fetch(&shared.url(), "main").unwrap();

        let reports = read_templates_with_includes(project.path(), &cache).unwrap();

        assert_eq!(
            origins(&reports),
            vec![
                (
                    "feature-spec".to_string(),
                    TemplateOrigin::Included {
                        include: "team".to_string(),
                        commit
                    }
                ),
                ("local".to_string(), TemplateOrigin::Local),
            ]
        );
        assert!(reports[0].result.is_ok());
    }

    #[test]
    fn an_included_template_not_fetched_is_listed_as_such() {
        let shared = SharedRepo::new();
        let project = project("x", Some(&includes_taking(&shared, "feature-spec")));
        let cache_dir = tempfile::tempdir().unwrap();

        let reports =
            read_templates_with_includes(project.path(), &cache_in(cache_dir.path())).unwrap();

        assert_eq!(
            origins(&reports),
            vec![
                (
                    "feature-spec".to_string(),
                    TemplateOrigin::NotFetched {
                        include: "team".to_string()
                    }
                ),
                ("local".to_string(), TemplateOrigin::Local),
            ]
        );
        assert!(reports[0].result.is_err());
    }

    #[test]
    fn an_included_template_uses_only_the_skills_of_its_shared_repository() {
        let shared = SharedRepo::new();
        shared.commit(
            ".encordia/workflows/feature-spec.yaml",
            &format!("{TEMPLATE}    skills: [tdd]\n"),
        );
        let project = project("tdd", Some(&includes_taking(&shared, "feature-spec")));
        fs::create_dir_all(project.path().join(".agents/skills/tdd")).unwrap();
        fs::write(project.path().join(".agents/skills/tdd/SKILL.md"), "tdd").unwrap();
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = cache_in(cache_dir.path());
        cache.fetch(&shared.url(), "main").unwrap();

        let reports = read_templates_with_includes(project.path(), &cache).unwrap();

        let errors = reports[0].result.as_ref().unwrap_err();
        assert!(errors[0].message.contains("\"tdd\""), "{errors:?}");
    }

    #[test]
    fn a_selected_template_missing_from_the_shared_repository_is_a_check_error_at_its_line() {
        let shared = SharedRepo::new();
        shared.commit(".encordia/workflows/feature-spec.yaml", TEMPLATE);
        let project = project("x", Some(&includes_taking(&shared, "feature-spec, gone")));
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = cache_in(cache_dir.path());
        cache.fetch(&shared.url(), "main").unwrap();

        let output = report_of(&project, &cache);

        assert!(
            output.contains(
                "  line 6: include \"team\": the template \"gone\" is not in the Shared repository\n"
            ),
            "{output}"
        );
    }

    #[test]
    fn a_selected_trigger_missing_from_the_shared_repository_is_a_check_error_at_its_line() {
        let shared = SharedRepo::new();
        shared.commit(".encordia/workflows/feature-spec.yaml", TEMPLATE);
        let includes = format!(
            "{}    triggers: [gone]\n",
            includes_taking(&shared, "feature-spec")
        );
        let project = project("x", Some(&includes));
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = cache_in(cache_dir.path());
        cache.fetch(&shared.url(), "main").unwrap();

        let output = report_of(&project, &cache);

        assert!(
            output.contains(
                "  line 7: include \"team\": the trigger \"gone\" is not in the Shared repository\n"
            ),
            "{output}"
        );
    }

    #[test]
    fn a_name_taken_by_a_local_template_is_not_listed_twice() {
        let shared = SharedRepo::new();
        shared.commit(".encordia/workflows/local.yaml", TEMPLATE);
        let project = project("x", Some(&includes_taking(&shared, "local")));
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = cache_in(cache_dir.path());
        cache.fetch(&shared.url(), "main").unwrap();

        let reports = read_templates_with_includes(project.path(), &cache).unwrap();

        assert_eq!(
            origins(&reports),
            vec![("local".to_string(), TemplateOrigin::Local)]
        );
    }
}
