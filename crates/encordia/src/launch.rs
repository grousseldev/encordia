//! The shared launch path of a Workflow (milestone 10, spec #387, ticket
//! #388): the one function the Run box's route and, later, the trigger
//! manager call to start a Workflow of a project's template. It knows
//! nothing of HTTP: a refusal is a typed [`LaunchRefusal`], which the route
//! maps to a status and a body.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use encordia_core::pricing::PriceHistory;
use encordia_core::workflow::TemplateError;
use serde::Serialize;

use crate::archive::{self, IncludeUse, SessionSummary};
use crate::include_cache::IncludeCache;
use crate::trigger_store::NewFiring;
use crate::workflows::{self, Workflows};
use crate::{Source, project, template, terminal, workflow_worktree, worktree};

/// What the launch path needs of `serve`: the Archive to read the project
/// from, the Workflow engine, the Sources `serve` indexes and the directory
/// Workflow worktrees are created under.
#[derive(Clone)]
pub struct LaunchContext {
    pub db_path: Arc<PathBuf>,
    pub prices: Arc<PriceHistory>,
    pub workflows: Workflows,
    pub sources: Arc<Vec<Source>>,
    pub workflow_worktree_root: Arc<PathBuf>,
    /// The Include cache a launch resolves Shared skills in (ADR 0066).
    pub include_cache: IncludeCache,
}

/// One launch: the Run box's request, or a Trigger's.
#[derive(Debug)]
pub struct LaunchRequest {
    pub project_id: i64,
    pub template: String,
    pub name: Option<String>,
    pub place: LaunchPlace,
    /// The text of each step that declares an `input`, by step id.
    pub inputs: BTreeMap<String, String>,
    /// The text of each Workflow input the template declares, by input id
    /// (milestone 6i, ADR 0031).
    pub workflow_inputs: BTreeMap<String, String>,
    /// The Include commits to freeze, by alias: an Arming's (ADR 0068), so
    /// that nothing is resolved and nothing fetched. `None` resolves the Includes
    /// the template uses at launch (ADR 0066).
    pub includes: Option<BTreeMap<String, archive::FrozenInclude>>,
    /// The Firing of the Trigger this launch is for, written with the
    /// Workflow; `None` for the Run box.
    pub firing: Option<NewFiring>,
}

/// Where a launched Workflow runs.
#[derive(Debug)]
pub enum LaunchPlace {
    /// The project's root or one of its worktrees.
    Cwd(String),
    /// A new Workflow worktree (milestone 6j, ADR 0032), detached at the
    /// Start point whose `ref` this is.
    NewWorktree(String),
    /// A new Workflow worktree at the template's Start ref (ADR 0061), for
    /// a template with a `start_from` key and for it only.
    StartRef,
}

/// Where a new Workflow worktree starts: a Start point's `ref`, or a
/// template's `start_from` (substituted at launch).
enum WorktreeStart {
    Point(String),
    Ref(String),
}

/// Where the launch asked for a Workflow to run, before the template's
/// `start_from` is known.
enum PlaceKind {
    Existing,
    Point(String),
    StartRef,
}

/// How a place does not fit a template's Start ref (ADR 0061).
pub(crate) enum PlaceMisfit {
    /// The template has this `start_from` and a place was given.
    TakesNoPlace(String),
    /// The template has no `start_from` and no place was given.
    NeedsPlace,
}

/// Whether a place given or not fits the template's `start_from`: a template
/// with one takes no place, any other needs one. The launch and the Arming
/// both ask, each answering with its own refusal.
pub(crate) fn place_misfit(start_from: Option<&str>, place_given: bool) -> Option<PlaceMisfit> {
    match (start_from, place_given) {
        (Some(start_from), true) => Some(PlaceMisfit::TakesNoPlace(start_from.to_string())),
        (None, false) => Some(PlaceMisfit::NeedsPlace),
        _ => None,
    }
}

/// A Workflow that was recorded: its id and its directory (the one asked
/// for, or the new Workflow worktree).
#[derive(Debug, Serialize)]
pub struct LaunchedWorkflow {
    pub id: i64,
    pub cwd: String,
}

/// Why a Workflow was not launched. Nothing is written for any of them,
/// except that a `Failed` may come after the Workflow worktree was made and
/// removed again.
#[derive(Debug)]
pub enum LaunchRefusal {
    /// The project does not exist, or has no root.
    UnknownProject,
    /// The name is not a valid Session name.
    InvalidName(String),
    /// The directory is neither the project's root nor one of its worktrees.
    DirectoryNotAllowed,
    /// The directory the launch runs in does not exist.
    DirectoryGone(PathBuf),
    /// The project has no such template.
    UnknownTemplate,
    /// The template has errors: the message names it and lists them.
    InvalidTemplate(String),
    /// A step is on a Source `serve` does not index.
    UnindexedSources(String),
    /// A skill of a step is gone.
    SkillNotFound(String),
    /// A parallel step cannot run here (`git`, repository, working tree).
    ParallelRefused(String),
    /// The texts given do not match the template: one problem per line.
    InvalidInputs(String),
    /// The Start point is none of the project's Start points.
    UnknownStartPoint(String),
    /// The template has a Start ref and a place was given, or it has none
    /// and no place was given.
    PlaceMismatch(String),
    /// The Start ref is `<remote>/<branch>` and the fetch failed.
    FetchFailed(String),
    /// The Start ref resolves to no commit.
    UnknownRef(String),
    /// The project or the machine cannot give a Workflow worktree.
    WorktreeUnprocessable(String),
    /// The Start point is not clean, or the directory is taken.
    WorktreeConflict(String),
    /// Something broke that the caller cannot fix: a read, a `git` failure,
    /// the engine.
    Failed(anyhow::Error),
}

impl fmt::Display for LaunchRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LaunchRefusal::UnknownProject => f.write_str("unknown project"),
            LaunchRefusal::DirectoryNotAllowed => {
                f.write_str("cwd must be the project's root or one of its worktrees")
            }
            LaunchRefusal::DirectoryGone(dir) => {
                write!(f, "directory {} does not exist", dir.display())
            }
            LaunchRefusal::UnknownTemplate => f.write_str("unknown template"),
            LaunchRefusal::InvalidName(message)
            | LaunchRefusal::InvalidTemplate(message)
            | LaunchRefusal::UnindexedSources(message)
            | LaunchRefusal::SkillNotFound(message)
            | LaunchRefusal::ParallelRefused(message)
            | LaunchRefusal::InvalidInputs(message)
            | LaunchRefusal::UnknownStartPoint(message)
            | LaunchRefusal::PlaceMismatch(message)
            | LaunchRefusal::FetchFailed(message)
            | LaunchRefusal::UnknownRef(message)
            | LaunchRefusal::WorktreeUnprocessable(message)
            | LaunchRefusal::WorktreeConflict(message) => f.write_str(message),
            LaunchRefusal::Failed(err) => write!(f, "{err:#}"),
        }
    }
}

/// Records a Workflow of the project's template, frozen as it is now with
/// the text of each step that asks for one and of each Workflow input the
/// template declares, and starts its first steps (they go on by themselves,
/// see [`Workflows`]). The Run box's route and the trigger manager both call
/// it; each refusal is a [`LaunchRefusal`], and nothing is written before
/// the last one passed but the Workflow worktree asked for.
///
/// The checks, in this order: the name (a valid Session name); the project;
/// the directory (the project's root or one of its worktrees, or the root
/// for a Workflow worktree that does not exist yet, and it exists); the
/// template, re-read from the project's root and valid; the Sources indexed
/// ([`workflows::unindexed_steps`]); the skills, whose paths are resolved
/// here, once, from the project's root; a parallel step's needs
/// ([`workflows::parallel_refusal`]); the texts ([`workflows::invalid_inputs`]);
/// then, for a Workflow worktree, the Start points read again
/// ([`workflow_worktree::create`]). A failure between the worktree and the
/// Workflow's record removes the worktree again
/// ([`workflow_worktree::discard`]); once the Workflow is recorded nothing
/// removes it. An empty or absent name becomes `<template> <YYYY-MM-DD
/// HH:MM>` in local time.
pub async fn launch_workflow(
    context: &LaunchContext,
    request: LaunchRequest,
) -> Result<LaunchedWorkflow, LaunchRefusal> {
    let project_id = request.project_id;
    let name = terminal::validate_name(request.name.as_deref().unwrap_or(""))
        .map_err(LaunchRefusal::InvalidName)?;
    let (project, sessions) = read_project(context, project_id).await?;
    // The directory the checks run on: the one asked for, or the project's
    // root for a Workflow worktree that does not exist yet.
    let (cwd, place) = match request.place {
        LaunchPlace::Cwd(cwd) => (
            allowed_cwd(context, &project, sessions, &cwd).await?,
            PlaceKind::Existing,
        ),
        LaunchPlace::NewWorktree(from) => match project.root.as_deref() {
            Some(root) => (PathBuf::from(root), PlaceKind::Point(from)),
            None => return Err(LaunchRefusal::UnknownProject),
        },
        LaunchPlace::StartRef => match project.root.as_deref() {
            Some(root) => (PathBuf::from(root), PlaceKind::StartRef),
            None => return Err(LaunchRefusal::UnknownProject),
        },
    };
    let is_dir = {
        let cwd = cwd.clone();
        blocking(move || Ok(cwd.is_dir())).await?
    };
    if !is_dir {
        return Err(LaunchRefusal::DirectoryGone(cwd));
    }

    let Some(project_root) = project.root else {
        return Err(LaunchRefusal::UnknownProject);
    };
    // The Include commits the Workflow freezes: resolved (and fetched for a
    // branch ref) before the template is checked against the cache.
    let includes = match request.includes.clone() {
        Some(armed) => armed,
        None => {
            let root = PathBuf::from(&project_root);
            let template = request.template.clone();
            let cache = context.include_cache.clone();
            blocking(move || {
                Ok(template::freeze_includes(&root, &template, &cache)
                    .map_err(|err| format!("{err:#}")))
            })
            .await?
            .map_err(LaunchRefusal::FetchFailed)?
        }
    };
    let reports = {
        let root = PathBuf::from(&project_root);
        let cache = context.include_cache.clone();
        blocking(move || template::read_templates_with_includes(&root, &cache)).await?
    };
    let Some(report) = reports
        .into_iter()
        .find(|report| report.name == request.template)
    else {
        return Err(LaunchRefusal::UnknownTemplate);
    };
    let (steps, declared_inputs, start_from) = match report.result {
        Ok(template) => (template.steps, template.inputs, template.start_from),
        Err(errors) => {
            return Err(LaunchRefusal::InvalidTemplate(invalid_template_message(
                &report.name,
                &errors,
            )));
        }
    };
    if let Some(misfit) = place_misfit(start_from.as_deref(), !matches!(place, PlaceKind::StartRef))
    {
        return Err(LaunchRefusal::PlaceMismatch(match misfit {
            PlaceMisfit::TakesNoPlace(start_from) => format!(
                "the template starts from {start_from:?}: a launch takes no directory or start point"
            ),
            PlaceMisfit::NeedsPlace => {
                "the template has no start_from: a launch needs a directory or a start point"
                    .to_string()
            }
        }));
    }
    let new_worktree = match place {
        PlaceKind::Existing => None,
        PlaceKind::Point(from) => Some(WorktreeStart::Point(from)),
        PlaceKind::StartRef => start_from.map(|start_from| {
            WorktreeStart::Ref(encordia_core::workflow::substitute_inputs(
                &start_from,
                &request.workflow_inputs,
            ))
        }),
    };
    if let Some(message) = workflows::unindexed_steps(&steps, &context.sources) {
        return Err(LaunchRefusal::UnindexedSources(message));
    }
    let template_text = report
        .text
        .expect("a valid template was read from its file");
    let skill_paths = {
        let steps = steps.clone();
        let project_root = project_root.clone();
        let shared = shared_extractions(&context.include_cache, &includes);
        blocking(move || {
            Ok(workflows::checked_step_skill_paths(
                Path::new(&project_root),
                &steps,
                &shared,
            ))
        })
        .await?
    }
    .map_err(LaunchRefusal::SkillNotFound)?;
    let parallel_refusal = {
        let workflows = context.workflows.clone();
        let steps = steps.clone();
        let cwd = cwd.clone();
        let project_root = project_root.clone();
        blocking(move || Ok(workflows.parallel_refusal(&steps, &cwd, Path::new(&project_root))))
            .await?
    };
    if let Some(message) = parallel_refusal {
        return Err(LaunchRefusal::ParallelRefused(message));
    }
    if let Some(message) = workflows::invalid_inputs(
        &declared_inputs,
        &steps,
        &request.workflow_inputs,
        &request.inputs,
    ) {
        return Err(LaunchRefusal::InvalidInputs(message));
    }

    let name = name.unwrap_or_else(|| workflows::default_name(&report.name, chrono::Local::now()));
    // The last refusals, and the only writes before the Workflow's own: the
    // Workflow worktree, if one was asked for.
    let created = match new_worktree {
        Some(from) => {
            Some(create_workflow_worktree(context, project_id, &project_root, from).await?)
        }
        None => None,
    };
    let (cwd, start) = match &created {
        Some(worktree) => (
            worktree.dir.clone(),
            Some(archive::WorkflowStart::from(&worktree.start)),
        ),
        None => (cwd, None),
    };
    let cwd_text = cwd.to_string_lossy().into_owned();
    let launched = context
        .workflows
        .launch(workflows::LaunchWorkflow {
            workflow: archive::NewWorkflow {
                project_id,
                template_name: report.name,
                template_text,
                name,
                cwd: cwd_text.clone(),
                start,
                workflow_inputs: request.workflow_inputs,
                includes,
                steps: steps
                    .iter()
                    .map(|step| archive::NewWorkflowStep {
                        step_id: step.id.clone(),
                        source: workflows::source_name(step.source).to_string(),
                        input: request.inputs.get(&step.id).cloned(),
                    })
                    .collect(),
            },
            skill_paths,
            firing: request.firing,
        })
        .await;
    match launched {
        Ok(id) => Ok(LaunchedWorkflow { id, cwd: cwd_text }),
        Err(err) => {
            // Not recorded: the worktree this launch just made goes too.
            if let Some(worktree) = created {
                discard_workflow_worktree(context, &project_root, worktree).await;
            }
            Err(LaunchRefusal::Failed(err))
        }
    }
}

/// The extraction of each frozen Include, by alias.
fn shared_extractions(
    cache: &IncludeCache,
    includes: &BTreeMap<String, archive::FrozenInclude>,
) -> workflows::SharedExtractions {
    includes
        .iter()
        .flat_map(|(alias, frozen)| {
            let extraction = cache.extraction(&frozen.repository, &frozen.commit);
            let own = frozen
                .is_used_as(IncludeUse::Template)
                .then(|| (workflows::OWN_SKILLS.to_string(), extraction.clone()));
            [Some((alias.clone(), extraction)), own]
        })
        .flatten()
        .collect()
}

/// Runs `work` on a blocking thread, off the async runtime: a failure or a
/// panic is [`LaunchRefusal::Failed`].
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, LaunchRefusal> {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => Err(LaunchRefusal::Failed(err)),
        Err(join_err) => Err(LaunchRefusal::Failed(anyhow::anyhow!(join_err))),
    }
}

/// The project `project_id` and its sessions, in a fresh read-only
/// connection.
async fn read_project(
    context: &LaunchContext,
    project_id: i64,
) -> Result<(archive::ProjectSummary, Vec<SessionSummary>), LaunchRefusal> {
    let db_path = Arc::clone(&context.db_path);
    let prices = Arc::clone(&context.prices);
    let outcome = blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        archive::read_project(&conn, archive::ProjectKey::Id(project_id), &prices)
    })
    .await?;
    match outcome {
        archive::ProjectReadOutcome::Found { project, sessions } => Ok((project, sessions)),
        archive::ProjectReadOutcome::NotFound => Err(LaunchRefusal::UnknownProject),
    }
}

/// `cwd` when it is the project's root or one of its worktrees
/// ([`project::project_worktrees`]), as a Workflow may run there.
async fn allowed_cwd(
    context: &LaunchContext,
    project: &archive::ProjectSummary,
    sessions: Vec<SessionSummary>,
    cwd: &str,
) -> Result<PathBuf, LaunchRefusal> {
    let item_worktrees = context.workflows.worktree_root().to_path_buf();
    let root = project.root.clone().map(PathBuf::from);
    let worktrees = blocking(move || {
        Ok(project::project_worktrees(
            root.as_deref(),
            &sessions,
            &item_worktrees,
        ))
    })
    .await?;
    let cwd = PathBuf::from(cwd);
    if project::is_allowed_dir(project.root.as_deref(), &worktrees, &cwd) {
        Ok(cwd)
    } else {
        Err(LaunchRefusal::DirectoryNotAllowed)
    }
}

/// The message of the refusal for an invalid template: its name, then one
/// line per error, as `template check` prints them.
fn invalid_template_message(name: &str, errors: &[TemplateError]) -> String {
    let mut message = format!("template {name:?} is invalid");
    for error in errors {
        match error.line {
            Some(line) => message.push_str(&format!("\n  line {line}: {}", error.message)),
            None => message.push_str(&format!("\n  {}", error.message)),
        }
    }
    message
}

/// Creates the Workflow worktree of the project `project_id` rooted at
/// `project_root`, detached at the Start point `from`
/// ([`workflow_worktree::create`]) in the Workflow worktree root, on a
/// blocking thread.
async fn create_workflow_worktree(
    context: &LaunchContext,
    project_id: i64,
    project_root: &str,
    from: WorktreeStart,
) -> Result<workflow_worktree::WorkflowWorktree, LaunchRefusal> {
    let root = PathBuf::from(project_root);
    let git = context.workflows.git().clone();
    let worktree_root = context.workflow_worktree_root.as_ref().clone();
    let created = blocking(move || {
        let slug = workflow_worktree::slug(Utc::now())?;
        Ok(match from {
            WorktreeStart::Point(from) => workflow_worktree::create(
                &git,
                Some(&root),
                &worktree_root,
                project_id,
                &from,
                &slug,
            ),
            WorktreeStart::Ref(reference) => workflow_worktree::create_at_ref(
                &git,
                Some(&root),
                &worktree_root,
                project_id,
                &reference,
                &slug,
            ),
        })
    })
    .await?;
    created.map_err(|refusal| match refusal {
        workflow_worktree::Refusal::UnknownStart(message) => {
            LaunchRefusal::UnknownStartPoint(message)
        }
        workflow_worktree::Refusal::FetchFailed(message) => LaunchRefusal::FetchFailed(message),
        workflow_worktree::Refusal::UnknownRef(message) => LaunchRefusal::UnknownRef(message),
        workflow_worktree::Refusal::Shared(worktree::Refusal::Unprocessable(message)) => {
            LaunchRefusal::WorktreeUnprocessable(message)
        }
        workflow_worktree::Refusal::Shared(worktree::Refusal::Conflict(message)) => {
            LaunchRefusal::WorktreeConflict(message)
        }
        workflow_worktree::Refusal::Shared(worktree::Refusal::Failed(err)) => {
            LaunchRefusal::Failed(err)
        }
    })
}

/// Removes the Workflow worktree [`create_workflow_worktree`] just made for
/// a Workflow that was not recorded ([`workflow_worktree::discard`]), on a
/// blocking thread. Never fails: a removal that does not work is logged.
async fn discard_workflow_worktree(
    context: &LaunchContext,
    project_root: &str,
    worktree: workflow_worktree::WorkflowWorktree,
) {
    let root = PathBuf::from(project_root);
    let git = context.workflows.git().clone();
    let _ = blocking(move || {
        workflow_worktree::discard(&git, &root, &worktree);
        Ok(())
    })
    .await;
}
